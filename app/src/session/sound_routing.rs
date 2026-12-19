//! Where the sound goes in each session state (docs/architecture.md, Sound and routing):
//!   Live(Striso)                 the Striso's USB audio input (Through PC as the user chose, Record)
//!   Virtual (connecting to live) the output alone, the virtual board rendering in its callback;
//!                                the chosen MIDI inputs into the board's own USB-MIDI input
//!   anything else                nothing open
//! The virtual board's clock never depends on the output: it renders in the output's callback
//! while the output runs, and on its own real-time thread whenever it does not (the status then
//! says "No sound: ...").
//! MIDI 1.0 inputs give their bytes to sv_midi_write, MIDI 2.0 inputs their Universal MIDI Packets
//! to sv_ump_write, both untouched, from the driver's thread.
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use striso_audio::{AudioRoute, DevState, MidiInputs, ThroughPc, ThroughState};
use striso_proto::rt::{Rt, Task};

use super::machine::{Mode, SessionState};
use super::resources::{Res, Resources};
use crate::virtual_support::VirtualSound;

#[derive(Default)]
struct Inner {
	v: Option<Rc<dyn VirtualSound>>,
	clock: Option<Task<()>>,
	last_frames: u64,
	last_move: Duration,
	retry_at: Duration,
	/// why there is no sound (the virtual board on its own clock)
	silent: Option<String>,
	midi_on: bool,
}

pub struct SoundRouting {
	pub audio: ThroughPc,
	resources: Rc<Resources>,
	midi: Option<MidiInputs>,
	log: Box<dyn Fn(&str)>,
	/// How often the clock is checked, and how long the board may stand still in the output's
	/// callback before it gets its own clock back.
	every: Duration,
	stall: Duration,
	rt: Rt,
	me: Weak<SoundRouting>,
	inner: RefCell<Inner>,
}

impl SoundRouting {
	pub fn new(rt: Rt, audio: ThroughPc, resources: Rc<Resources>, midi: Option<MidiInputs>, log: impl Fn(&str) + 'static) -> Rc<Self> {
		Self::with_timing(rt, audio, resources, midi, log, Duration::from_millis(100), Duration::from_millis(300))
	}

	pub fn with_timing(
		rt: Rt,
		audio: ThroughPc,
		resources: Rc<Resources>,
		midi: Option<MidiInputs>,
		log: impl Fn(&str) + 'static,
		every: Duration,
		stall: Duration,
	) -> Rc<Self> {
		Rc::new_cyclic(|me| Self {
			audio,
			resources,
			midi,
			log: Box::new(log),
			every,
			stall,
			rt,
			me: me.clone(),
			inner: RefCell::new(Inner::default()),
		})
	}

	/// Why the virtual board makes no sound now (None: it plays, or there is none).
	pub fn silent_why(&self) -> Option<String> {
		let i = self.inner.borrow();
		i.v.as_ref()?;
		if let Some(s) = &i.silent {
			return Some(s.clone());
		}
		if self.audio.playing() { None } else { Some(self.waiting_why()) }
	}

	fn waiting_why(&self) -> String {
		if self.audio.core().backend.is_none() {
			return "audio is off in this run".into();
		}
		if self.audio.state() == ThroughState::Unavailable {
			return "the computer’s audio system did not start".into();
		}
		self.audio.output_note().unwrap_or_else(|| "opening the output…".into())
	}

	/// The route for `s`.
	pub fn route_for(s: &SessionState) -> AudioRoute {
		let m = s.mode();
		if m == Some(Mode::Virtual) && (s.is_connecting() || s.live() || s.is_rebooting()) {
			return AudioRoute::Source;
		}
		if m == Some(Mode::Striso) && s.live() {
			return AudioRoute::Input;
		}
		AudioRoute::Off
	}

	/// Follows the session: call on every change of the state or the instrument.
	pub fn apply(&self, s: &SessionState, v: Option<Rc<dyn VirtualSound>>) {
		let r = Self::route_for(s);
		let v = if r != AudioRoute::Source { None } else { v };
		let same = match (&self.inner.borrow().v, &v) {
			(None, None) => true,
			(Some(a), Some(b)) => Rc::ptr_eq(a, b),
			_ => false,
		};
		if !same {
			self.swap(v.clone());
		}
		self.audio.set_route(r);
		// MIDI inputs open while Virtual is live (into the board's own USB-MIDI input)
		let midi_wanted = r == AudioRoute::Source && s.live();
		let changed = {
			let mut i = self.inner.borrow_mut();
			let c = midi_wanted != i.midi_on;
			i.midi_on = midi_wanted;
			c
		};
		if changed && let Some(m) = &self.midi {
			if midi_wanted {
				if let Some(v) = &v {
					m.set_sinks(v.midi_fn(), v.ump_fn(), v.midi_user());
				}
				m.start();
			} else {
				m.stop();
				m.set_sinks(0, 0, 0);
			}
		}
		self.resources_now();
	}

	fn swap(&self, v: Option<Rc<dyn VirtualSound>>) {
		let (old, midi_on) = {
			let mut i = self.inner.borrow_mut();
			i.clock = None;
			(i.v.take(), i.midi_on)
		};
		if let Some(old) = old {
			// the callback leaves the old board before this returns; it keeps its own clock meanwhile
			self.audio.set_source(0, 0);
			if old.alive() {
				old.start_realtime();
			}
			if midi_on && let Some(m) = &self.midi {
				m.set_sinks(0, 0, 0);
			}
		}
		self.inner.borrow_mut().silent = None;
		let Some(v) = v else { return };
		self.inner.borrow_mut().v = Some(v.clone());
		v.start_realtime(); // until the output runs
		if !self.audio.set_source(v.source_fn(), v.source_user()) {
			let why = if self.audio.core().backend.is_none() {
				"audio is off in this run"
			} else {
				"the audio engine cannot play the virtual Striso"
			};
			self.inner.borrow_mut().silent = Some(why.into());
		}
		if midi_on && let Some(m) = &self.midi {
			m.set_sinks(v.midi_fn(), v.ump_fn(), v.midi_user());
		}
		let w = self.me.clone();
		let clock = self.rt.periodic(self.every, move || {
			if let Some(s) = w.upgrade() {
				s.check_clock();
			}
		});
		let mut i = self.inner.borrow_mut();
		i.last_frames = v.time_frames();
		i.last_move = self.rt.now();
		i.clock = Some(clock);
	}

	/// The board's clock: the output's callback while the output plays, else its own thread.
	pub fn check_clock(&self) {
		let Some(v) = self.inner.borrow().v.clone() else { return };
		if !v.alive() {
			return;
		}
		let t = self.rt.now();
		let f = v.time_frames();
		{
			let mut i = self.inner.borrow_mut();
			if f != i.last_frames {
				i.last_frames = f;
				i.last_move = t;
			}
		}
		if v.realtime() {
			let (retry_at, silent) = {
				let i = self.inner.borrow();
				(i.retry_at, i.silent.is_some())
			};
			if self.audio.playing() && t >= retry_at && !silent {
				v.stop_realtime(); // the output renders it from now on
				self.inner.borrow_mut().last_move = t;
				(self.log)("virtual sound: the output plays the virtual board");
				self.resources_now();
			}
		} else if t.saturating_sub(self.inner.borrow().last_move) > self.stall {
			v.start_realtime(); // never a stopped board
			self.inner.borrow_mut().retry_at = t + Duration::from_secs(3);
			(self.log)("virtual sound: the output stopped rendering the board; it runs on its own clock (no sound)");
			self.resources_now();
		}
	}

	/// The board renders in the output's callback (it is heard).
	pub fn heard(&self) -> bool {
		self.inner.borrow().v.as_ref().is_some_and(|v| !v.realtime())
	}

	fn resources_now(&self) {
		let st = self.audio.st();
		let (open, out_name) = {
			let c = self.audio.core();
			(c.devices_open(), c.output_device().map(|d| d.name.clone()))
		};
		let (has_v, midi_on) = {
			let i = self.inner.borrow();
			(i.v.is_some(), i.midi_on)
		};
		let heard = self.heard();
		self.resources.set(
			Res::AUDIO_OUTPUT,
			open && st.playback == DevState::Running,
			&out_name.unwrap_or_else(|| "default output".into()),
		);
		self.resources.set(Res::AUDIO_INPUT, open && st.capture == DevState::Running, "the Striso’s USB audio");
		self.resources.set(Res::AUDIO_ENGINE, open || self.audio.ticking(), self.audio.route().name());
		self.resources.set(
			Res::VIRTUAL_BOARD,
			has_v,
			if !has_v {
				""
			} else if heard {
				"in the output’s callback"
			} else {
				"on its own clock"
			},
		);
		self.resources.set(Res::MIDI, midi_on, "inputs");
	}

	/// The audio engine reported something (its listener): keep the resources true.
	pub fn audio_changed(&self) {
		self.resources_now();
	}

	pub fn dispose(&self) {
		let (had_v, midi_on) = {
			let mut i = self.inner.borrow_mut();
			i.clock = None;
			let had = i.v.take().is_some();
			let m = std::mem::replace(&mut i.midi_on, false);
			(had, m)
		};
		if had_v {
			self.audio.set_source(0, 0);
		}
		if midi_on && let Some(m) = &self.midi {
			m.stop();
			m.set_sinks(0, 0, 0);
		}
	}
}
