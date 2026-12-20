//! Which MIDI inputs play Virtual: the user's choice (a set of device ids, persisted by the
//! caller), kept open while started: refreshed every second, a chosen input opened when it is
//! there and reopened when it comes back after an unplug, a status per input for the picker and
//! the activity for its pip. Pure Rust over MidiBackend (no UI); the MIDI itself goes from the
//! driver to the sink in the native library and never through here.
//!
//! [`MidiInputs`] is a handle (clones share it); what it says (listeners, the log, the choice to
//! store) goes out after each call, never while its state is borrowed.
use std::cell::{Ref, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use serde_json::{Map, Value, json};
use striso_proto::rt::{Rt, Signal, Subscription, Task};

use crate::midi::{MIDI_ERR_IN_USE, MIDI_ERR_SYSTEM, MIDI_OK, MidiBackend, MidiDevice, MidiEvent, midi_error_text};

/// What an input is doing, for the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MidiInputState {
	/// not chosen
	Off,
	/// chosen and open: playing
	Open,
	/// chosen, not plugged in (or gone)
	NotConnected,
	/// chosen, held by another program (Windows)
	InUse,
	/// chosen, would not open (see [`MidiInputStatus::text`])
	Error,
	/// chosen, MIDI not started (stopped, or no MIDI system)
	Stopped,
}

impl MidiInputState {
	pub fn name(self) -> &'static str {
		match self {
			Self::Off => "off",
			Self::Open => "open",
			Self::NotConnected => "notConnected",
			Self::InUse => "inUse",
			Self::Error => "error",
			Self::Stopped => "stopped",
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiInputStatus {
	pub id: String,
	pub name: String,
	pub chosen: bool,
	/// The system lists it now.
	pub present: bool,
	pub is_virtual: bool,
	pub state: MidiInputState,
	/// "open", "not connected", "in use by another program", "off", or the error.
	pub text: String,
	/// Channel messages in the last second.
	pub activity: i64,
	/// A MIDI 2.0 input: its Universal MIDI Packets go, untouched, to the UMP sink.
	pub midi2: bool,
}

impl fmt::Display for MidiInputStatus {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "MidiInputStatus({} \"{}\" {}: {}, {}/s)", self.id, self.name, self.state.name(), self.text, self.activity)
	}
}

/// What MidiInputs is made with.
pub struct MidiInputsOptions {
	pub chosen: Vec<String>,
	pub names: HashMap<String, String>,
	/// Called with [`MidiInputs::to_json`] whenever the choice changes (the caller stores it).
	pub on_prefs: Option<crate::backend::Callback<Value>>,
	/// How often it refreshes while started.
	pub interval: Duration,
	/// Where the refresh timer runs (None: no timer; the caller ticks).
	pub rt: Option<Rt>,
	pub log: Option<crate::backend::Callback<str>>,
}

impl Default for MidiInputsOptions {
	fn default() -> Self {
		Self { chosen: Vec::new(), names: HashMap::new(), on_prefs: None, interval: Duration::from_secs(1), rt: None, log: None }
	}
}

enum Effect {
	Notify,
	Prefs(Value),
	Log(String),
}

/// The state: read it through [`MidiInputs::core`].
pub struct MidiInputsCore {
	pub backend: Rc<dyn MidiBackend>,
	chosen: BTreeSet<String>,
	/// last known names of chosen ids (shown while unplugged)
	names: HashMap<String, String>,
	/// the physical port each id was last seen with
	link_of: HashMap<String, String>,
	/// the last open's result per chosen id
	result: HashMap<String, i32>,
	samples: Vec<(i64, HashMap<String, i64>)>,
	activity: HashMap<String, i64>,
	pub recent: Vec<MidiEvent>,
	running: bool,
	available: bool,
	list: Vec<MidiDevice>,
	gen_: i64,
	sig: String,
	effects: Vec<Effect>,
}

impl MidiInputsCore {
	pub const RECENT_MAX: usize = 256;

	fn notify(&mut self) {
		self.effects.push(Effect::Notify);
	}

	fn log(&mut self, s: String) {
		self.effects.push(Effect::Log(s));
	}

	fn prefs_changed(&mut self) {
		let j = self.to_json();
		self.effects.push(Effect::Prefs(j));
	}

	/// `{"inputs": [{"id": ..., "name": ...}, ...]}`, sorted by id.
	pub fn to_json(&self) -> Value {
		let list: Vec<Value> = self
			.chosen
			.iter()
			.map(|id| {
				let mut m = Map::new();
				m.insert("id".into(), json!(id));
				if let Some(n) = self.names.get(id) {
					m.insert("name".into(), json!(n));
				}
				Value::Object(m)
			})
			.collect();
		json!({ "inputs": list })
	}

	pub fn chosen(&self) -> &BTreeSet<String> {
		&self.chosen
	}

	pub fn running(&self) -> bool {
		self.running
	}

	/// false after start() found no MIDI system.
	pub fn available(&self) -> bool {
		self.available
	}

	fn find(&self, id: &str) -> Option<&MidiDevice> {
		self.list.iter().find(|d| d.id == id)
	}

	fn start(&mut self) -> bool {
		if self.running {
			return true;
		}
		self.available = self.backend.init();
		if !self.available {
			self.log("midi: the MIDI system did not start".into());
			self.notify();
			return false;
		}
		self.running = true;
		self.samples.clear();
		self.tick();
		true
	}

	fn stop(&mut self) {
		if !self.running {
			return;
		}
		self.running = false;
		self.backend.close_all();
		self.list = self.backend.devices();
		self.result.clear();
		self.samples.clear();
		self.activity.clear();
		self.sig.clear();
		self.notify();
	}

	fn select(&mut self, id: &str, on: bool) {
		let id = self.canon(id);
		let changed = if on { self.chosen.insert(id.clone()) } else { self.chosen.remove(&id) };
		if !changed {
			return;
		}
		let d = self.find(&id).cloned();
		if on && let Some(d) = &d {
			self.names.insert(id.clone(), d.name.clone());
		}
		if !on {
			self.names.remove(&id);
			self.result.remove(&id);
		}
		self.prefs_changed();
		if self.running {
			if !on
				&& let Some(d) = &d
				&& d.open
				&& !d.is_virtual
			{
				self.backend.close(&id);
				self.log(format!("midi: closed {}", d.name));
			}
			self.tick();
		} else {
			self.notify();
		}
	}

	/// Two inputs that are two views of one physical port (the same non-empty
	/// [`MidiDevice::link`]: a MIDI 2.0 endpoint and the WinMM port the service makes for it)
	/// count as one device: the MIDI 2.0 view is the one listed, chosen and opened (full
	/// resolution in midi2 mode, the same notes in MPE), the other stays hidden and closed, so no
	/// note arrives twice. Only a MIDI 2.0 view makes them one: two MIDI 1.0 inputs of one link (on
	/// macOS, two ports of one entity: a multi-port interface) are two inputs. The id that stands
	/// for `id`'s device now: a MIDI 2.0 view of it when one is present; when `id` itself is gone,
	/// a view of it that is there (the 2.0 view went: its 1.0 port); else itself.
	fn canon(&self, id: &str) -> String {
		let d = self.find(id);
		if d.is_some_and(|d| d.present && d.midi2()) {
			return id.to_string();
		}
		let link = match d {
			Some(d) if !d.link.is_empty() => Some(d.link.clone()),
			_ => self.link_of.get(id).cloned(),
		};
		let Some(link) = link.filter(|l| !l.is_empty()) else { return id.to_string() };
		let mut any: Option<&str> = None;
		for x in &self.list {
			if x.link != link || !x.present {
				continue;
			}
			if x.midi2() {
				return x.id.clone();
			}
			any.get_or_insert(&x.id);
		}
		if d.is_some_and(|d| d.present) { id.to_string() } else { any.unwrap_or(id).to_string() }
	}

	fn hidden(&self, d: &MidiDevice) -> bool {
		!d.link.is_empty() && self.canon(&d.id) != d.id
	}

	/// A chosen id whose device now has a better view: the choice follows the device.
	fn follow_views(&mut self) {
		let mut changed = false;
		for id in self.chosen.clone() {
			let c = self.canon(&id);
			if c == id {
				continue;
			}
			self.chosen.remove(&id);
			self.chosen.insert(c.clone());
			let name = self.find(&c).map(|d| d.name.clone()).or_else(|| self.names.get(&id).cloned()).unwrap_or_else(|| c.clone());
			self.names.insert(c.clone(), name.clone());
			self.names.remove(&id);
			self.result.remove(&id);
			let other = self.find(&id).map_or(id.clone(), |d| d.name.clone());
			self.log(format!("midi: {name} is the same device as {other}: one input"));
			changed = true;
		}
		if changed {
			self.prefs_changed();
		}
	}

	/// One refresh: notice plugs and unplugs, open what is chosen and there, read the activity.
	pub fn tick(&mut self) {
		if !self.running {
			return;
		}
		self.gen_ = self.backend.refresh();
		self.list = self.backend.devices();
		for d in &self.list {
			if !d.link.is_empty() {
				self.link_of.insert(d.id.clone(), d.link.clone());
			}
		}
		self.follow_views();
		let mut again = false;
		for id in self.chosen.clone() {
			let Some(d) = self.find(&id).cloned() else { continue };
			if !d.present || d.open {
				continue;
			}
			let r = self.backend.open(&id);
			let before = self.result.insert(id.clone(), r);
			if r == MIDI_OK {
				self.log(format!("midi: opened {}", d.name));
			} else if before != Some(r) {
				self.log(format!("midi: {}: {}", d.name, midi_error_text(r)));
			}
			again = true;
		}
		for d in self.list.clone() {
			if d.open && !d.is_virtual && !self.chosen.contains(&d.id) {
				self.backend.close(&d.id);
				again = true;
			}
			if self.chosen.contains(&d.id) && d.present {
				self.names.insert(d.id.clone(), d.name.clone());
			}
		}
		if again {
			self.list = self.backend.devices();
		}
		self.poll_now();
		let sig = self.signature();
		if sig != self.sig {
			self.sig = sig;
			self.notify();
		}
	}

	/// Reads the counters and the monitor (cheap; a UI may call it more often than the tick for a
	/// livelier pip). Returns true when the activity changed.
	pub fn poll(&mut self) -> bool {
		if !self.running {
			return false;
		}
		self.list = self.backend.devices();
		let before = self.activity.clone();
		self.poll_now();
		let changed = self.activity != before;
		if changed {
			self.sig = self.signature();
			self.notify();
		}
		changed
	}

	fn poll_now(&mut self) {
		let now = self.backend.clock_us();
		let ev = self.backend.events();
		self.recent.extend(ev);
		if self.recent.len() > Self::RECENT_MAX {
			let cut = self.recent.len() - Self::RECENT_MAX;
			self.recent.drain(..cut);
		}
		self.samples.push((now, self.list.iter().map(|d| (d.id.clone(), d.messages)).collect()));
		// keep one sample at least a second old as the baseline
		while self.samples.len() > 2 && now - self.samples[1].0 >= 1_000_000 {
			self.samples.remove(0);
		}
		let only = self.samples.len() == 1;
		let base = &self.samples[0].1;
		self.activity.clear();
		for d in &self.list {
			let recent_msg = d.last_us != 0 && now - d.last_us < 1_000_000;
			let a = match base.get(&d.id) {
				Some(b) if recent_msg && !only => (d.messages - b) & 0xFFFF_FFFF,
				_ => 0,
			};
			self.activity.insert(d.id.clone(), a);
		}
	}

	fn signature(&self) -> String {
		let mut parts = vec![self.gen_.to_string()];
		for s in self.devices() {
			parts.push(format!("{}:{}:{}:{}", s.id, s.state as u8, s.text, s.activity));
		}
		parts.join("|")
	}

	/// Channel messages in the last second from that input (0 when unknown).
	pub fn activity_of(&self, id: &str) -> i64 {
		self.activity.get(id).copied().unwrap_or(0)
	}

	/// Channel messages in the last second, all chosen inputs.
	pub fn activity(&self) -> i64 {
		self.chosen.iter().map(|id| self.activity_of(id)).sum()
	}

	/// Per input (the listed ones and the chosen ones that are not there), for the picker. A
	/// device with two views is listed once, as its MIDI 2.0 view.
	pub fn devices(&self) -> Vec<MidiInputStatus> {
		let mut out = Vec::new();
		for d in &self.list {
			if self.hidden(d) {
				continue;
			}
			out.push(self.status_of(&d.id, Some(d)));
		}
		for id in &self.chosen {
			if self.find(id).is_none() {
				out.push(self.status_of(id, None));
			}
		}
		out
	}

	/// The status of one id (chosen or listed), or None.
	pub fn status(&self, id: &str) -> Option<MidiInputStatus> {
		let d = self.find(id);
		if d.is_none() && !self.chosen.contains(id) {
			return None;
		}
		Some(self.status_of(id, d))
	}

	fn status_of(&self, id: &str, d: Option<&MidiDevice>) -> MidiInputStatus {
		let chosen = self.chosen.contains(id);
		let name = d.map(|d| d.name.clone()).or_else(|| self.names.get(id).cloned()).unwrap_or_else(|| id.to_string());
		let present = d.is_some_and(|d| d.present);
		let err = self.result.get(id).copied().or(d.map(|d| d.error)).unwrap_or(MIDI_OK);
		let (st, text) = if !chosen {
			// a virtual input (inject) is open without being chosen
			if d.is_some_and(|d| d.open && d.is_virtual) {
				(MidiInputState::Open, "open".into())
			} else {
				(MidiInputState::Off, "off".into())
			}
		} else if !self.running {
			(MidiInputState::Stopped, if self.available { "MIDI is off".into() } else { midi_error_text(MIDI_ERR_SYSTEM) })
		} else if d.is_some_and(|d| d.open) {
			(MidiInputState::Open, "open".into())
		} else if d.is_none() || !present {
			(MidiInputState::NotConnected, "not connected".into())
		} else if err == MIDI_ERR_IN_USE {
			(MidiInputState::InUse, midi_error_text(MIDI_ERR_IN_USE))
		} else if err != MIDI_OK {
			(MidiInputState::Error, midi_error_text(err))
		} else {
			(MidiInputState::Error, "closed".into())
		};
		MidiInputStatus {
			id: id.to_string(),
			name,
			chosen,
			present,
			is_virtual: d.is_some_and(|d| d.is_virtual),
			state: st,
			text,
			activity: self.activity_of(id),
			midi2: d.is_some_and(|d| d.midi2()),
		}
	}
}

struct Inner {
	core: RefCell<MidiInputsCore>,
	changed: Signal<()>,
	on_prefs: Option<crate::backend::Callback<Value>>,
	log: Option<crate::backend::Callback<str>>,
	interval: Duration,
	rt: Option<Rt>,
	timer: RefCell<Option<Task<()>>>,
}

/// The MIDI inputs that play Virtual (a handle: clones share it).
#[derive(Clone)]
pub struct MidiInputs(Rc<Inner>);

impl MidiInputs {
	pub fn new(backend: Rc<dyn MidiBackend>, o: MidiInputsOptions) -> Self {
		Self(Rc::new(Inner {
			core: RefCell::new(MidiInputsCore {
				backend,
				chosen: o.chosen.into_iter().collect(),
				names: o.names,
				link_of: HashMap::new(),
				result: HashMap::new(),
				samples: Vec::new(),
				activity: HashMap::new(),
				recent: Vec::new(),
				running: false,
				available: true,
				list: Vec::new(),
				gen_: -1,
				sig: String::new(),
				effects: Vec::new(),
			}),
			changed: Signal::new(),
			on_prefs: o.on_prefs,
			log: o.log,
			interval: o.interval,
			rt: o.rt,
			timer: RefCell::new(None),
		}))
	}

	/// From what [`MidiInputs::to_json`] wrote (also accepts a plain list of ids).
	pub fn from_json(backend: Rc<dyn MidiBackend>, json: &Value, mut o: MidiInputsOptions) -> Self {
		let (ids, names) = Self::parse_json(json);
		o.chosen = ids.into_iter().collect();
		o.names = names;
		Self::new(backend, o)
	}

	/// The chosen ids and their names from to_json's map, or a plain list of ids.
	pub fn parse_json(json: &Value) -> (BTreeSet<String>, HashMap<String, String>) {
		let mut ids = BTreeSet::new();
		let mut names = HashMap::new();
		let list = match json {
			Value::Object(m) => m.get("inputs"),
			v => Some(v),
		};
		if let Some(Value::Array(list)) = list {
			for e in list {
				match e {
					Value::String(s) => {
						ids.insert(s.clone());
					}
					Value::Object(m) => {
						if let Some(id) = m.get("id").and_then(Value::as_str) {
							ids.insert(id.to_string());
							if let Some(n) = m.get("name").and_then(Value::as_str) {
								names.insert(id.to_string(), n.to_string());
							}
						}
					}
					_ => {}
				}
			}
		}
		(ids, names)
	}

	/// The state, to read (never held across a call that changes it).
	pub fn core(&self) -> Ref<'_, MidiInputsCore> {
		self.0.core.borrow()
	}

	fn run<R>(&self, f: impl FnOnce(&mut MidiInputsCore) -> R) -> R {
		let r = f(&mut self.0.core.borrow_mut());
		loop {
			let effects = std::mem::take(&mut self.0.core.borrow_mut().effects);
			if effects.is_empty() {
				break;
			}
			for e in effects {
				match e {
					Effect::Notify => self.0.changed.ping(),
					Effect::Prefs(j) => {
						if let Some(f) = &self.0.on_prefs {
							f(&j);
						}
					}
					Effect::Log(s) => {
						if let Some(l) = &self.0.log {
							l(&s);
						}
					}
				}
			}
		}
		r
	}

	/// Listeners run after every change of the choice, the statuses or the activity.
	pub fn add_listener(&self, f: impl Fn(&()) + 'static) -> Subscription {
		self.0.changed.listen(f)
	}

	/// Sets up MIDI, opens the chosen inputs that are there, and refreshes every interval. false:
	/// no MIDI system (nothing runs).
	pub fn start(&self) -> bool {
		if self.core().running {
			return true;
		}
		let ok = self.run(|c| c.start());
		if ok && let Some(rt) = &self.0.rt {
			let weak: Weak<Inner> = Rc::downgrade(&self.0);
			*self.0.timer.borrow_mut() = Some(rt.periodic(self.0.interval, move || {
				if let Some(i) = weak.upgrade() {
					MidiInputs(i).tick();
				}
			}));
		}
		ok
	}

	/// Closes every input and stops the timer (nothing runs while stopped).
	pub fn stop(&self) {
		let t = self.0.timer.borrow_mut().take();
		drop(t);
		self.run(|c| c.stop());
	}

	/// stop(), then the backend's shutdown (closes everything, clears the sink).
	pub fn dispose(&self) {
		self.stop();
		self.core().backend.shutdown();
	}

	/// Chooses or drops an input (either view of a device chooses the device); while started it
	/// opens or closes at once.
	pub fn select(&self, id: &str, on: bool) {
		self.run(|c| c.select(id, on));
	}

	/// The native sinks (striso_virtual's sv_midi_write for MIDI 1.0 inputs, sv_ump_write for MIDI
	/// 2.0 ones, and their board), by address; 0 detaches (returns once no call to the previous
	/// ones runs).
	///
	/// # Safety
	/// As [`MidiBackend::set_sinks`]: the functions and their board valid until the sinks are
	/// cleared ([`MidiInputs::clear_sinks`]) or set again.
	pub unsafe fn set_sinks(&self, midi1_fn: usize, ump_fn: usize, user: usize) {
		let b = self.core().backend.clone();
		// SAFETY: the caller's promise
		unsafe { b.set_sinks(midi1_fn, ump_fn, user) };
	}

	/// No sinks (returns once no call to the previous ones runs).
	pub fn clear_sinks(&self) {
		let b = self.core().backend.clone();
		b.clear_sinks();
	}

	/// Why there is no MIDI 2.0 on this system ('' when there is).
	pub fn midi2_status(&self) -> String {
		let b = self.core().backend.clone();
		b.midi2_status()
	}

	pub fn tick(&self) {
		self.run(|c| c.tick());
	}

	pub fn poll(&self) -> bool {
		self.run(|c| c.poll())
	}

	pub fn to_json(&self) -> Value {
		self.core().to_json()
	}

	pub fn chosen(&self) -> BTreeSet<String> {
		self.core().chosen.clone()
	}

	pub fn running(&self) -> bool {
		self.core().running
	}

	pub fn available(&self) -> bool {
		self.core().available
	}

	pub fn devices(&self) -> Vec<MidiInputStatus> {
		self.core().devices()
	}

	pub fn status(&self, id: &str) -> Option<MidiInputStatus> {
		self.core().status(id)
	}

	pub fn activity_of(&self, id: &str) -> i64 {
		self.core().activity_of(id)
	}

	pub fn activity(&self) -> i64 {
		self.core().activity()
	}

	pub fn recent(&self) -> Vec<MidiEvent> {
		self.core().recent.clone()
	}
}
