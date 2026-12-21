//! Where the sound goes in each session state (docs/architecture.md, Sound and routing):
//!   Live(Striso)                 the Striso's USB audio input (Through PC as the user chose, Record)
//!   Virtual (connecting to live) the output alone, the virtual board rendering in its callback;
//!                                the chosen MIDI inputs into the board's own USB-MIDI input
//!   anything else                nothing open
//! The virtual board's clock never depends on the output: it runs on its own thread (striso_virtual's
//! real time), which renders a buffer ahead of the output while the output plays it (its callback,
//! sv_audio_source, takes no lock and allocates nothing, and its calls pace the board), and keeps
//! the wall clock while it does not (the status then says "No sound: ...").
//! MIDI 1.0 inputs give their bytes to sv_midi_write, MIDI 2.0 inputs their Universal MIDI Packets
//! to sv_ump_write, both untouched, from the driver's thread.
//! The output and the MIDI inputs get the board as a hold (striso_virtual's BoardHold): while they
//! have it, the board is not destroyed, whatever stops it.
use std::cell::RefCell;
use std::rc::Rc;

use striso_audio::{AudioRoute, DevState, MidiInputs, ThroughPc, ThroughState};

use striso_virtual::BoardHold;

use super::machine::{Mode, SessionState};
use super::resources::{Res, Resources};
use crate::virtual_support::VirtualSound;

#[derive(Default)]
struct Inner {
	v: Option<Rc<dyn VirtualSound>>,
	/// its board, held for the output and the MIDI inputs (None: it has stopped)
	hold: Option<Rc<BoardHold>>,
	/// why there is no sound (the output can't play the virtual board)
	silent: Option<String>,
	midi_on: bool,
}

pub struct SoundRouting {
	pub audio: ThroughPc,
	resources: Rc<Resources>,
	midi: Option<MidiInputs>,
	inner: RefCell<Inner>,
}

impl SoundRouting {
	pub fn new(audio: ThroughPc, resources: Rc<Resources>, midi: Option<MidiInputs>) -> Rc<Self> {
		Rc::new(Self { audio, resources, midi, inner: RefCell::new(Inner::default()) })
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
				if let Some(h) = self.inner.borrow().hold.clone() {
					m.set_sinks(Some(h));
				}
				m.start();
			} else {
				m.stop();
				m.set_sinks(None);
			}
		}
		self.resources_now();
	}

	fn swap(&self, v: Option<Rc<dyn VirtualSound>>) {
		let (old, midi_on) = {
			let mut i = self.inner.borrow_mut();
			i.hold = None;
			(i.v.take(), i.midi_on)
		};
		if old.is_some() {
			// the callback leaves the old board before this returns (it keeps its own clock)
			self.audio.set_source(None);
			if midi_on && let Some(m) = &self.midi {
				m.set_sinks(None);
			}
		}
		self.inner.borrow_mut().silent = None;
		let Some(v) = v else { return };
		let hold = v.hold().map(Rc::new);
		{
			let mut i = self.inner.borrow_mut();
			i.v = Some(v);
			i.hold = hold.clone();
		}
		let Some(h) = hold else {
			self.inner.borrow_mut().silent = Some("the virtual Striso has stopped".into());
			return;
		};
		if !self.audio.set_source(Some(h.clone())) {
			let why = if self.audio.core().backend.is_none() {
				"audio is off in this run"
			} else {
				"the audio engine cannot play the virtual Striso"
			};
			self.inner.borrow_mut().silent = Some(why.into());
		}
		if midi_on && let Some(m) = &self.midi {
			m.set_sinks(Some(h));
		}
	}

	/// The board is heard: the output plays it.
	pub fn heard(&self) -> bool {
		let i = self.inner.borrow();
		i.v.is_some() && i.silent.is_none() && self.audio.playing()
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
				"paced by the output"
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
			i.hold = None;
			let had = i.v.take().is_some();
			let m = std::mem::replace(&mut i.midi_on, false);
			(had, m)
		};
		if had_v {
			self.audio.set_source(None);
		}
		if midi_on && let Some(m) = &self.midi {
			m.stop();
			m.set_sinks(None);
		}
	}
}
