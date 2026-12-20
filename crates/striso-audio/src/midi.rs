//! MIDI input for Virtual (ioquay's ioquay_midi.h, in the native library): the devices, the
//! backend interface the app's selection logic (MidiInputs) runs on, and a scriptable fake for
//! tests.
//!
//! The MIDI itself never passes through Rust: the native library hands the open inputs' messages,
//! on the MIDI driver's thread, to the sinks (striso_virtual's sv_midi_write, sv_ump_write). Rust
//! only picks the inputs, attaches the sink by its address and reads counters and the monitor.
use std::cell::{RefCell, RefMut};
use std::collections::{BTreeSet, HashMap};
use std::fmt;

/// ioquay_midi.h's error codes.
pub const MIDI_OK: i32 = 0;
pub const MIDI_ERR_NOT_FOUND: i32 = -2;
pub const MIDI_ERR_BAD_ARG: i32 = -10;
pub const MIDI_ERR_NOT_INITIALISED: i32 = -11;
pub const MIDI_ERR_IN_USE: i32 = -20;
pub const MIDI_ERR_OPEN: i32 = -21;
pub const MIDI_ERR_GONE: i32 = -22;
pub const MIDI_ERR_SYSTEM: i32 = -23;
pub const MIDI_ERR_FULL: i32 = -24;

/// A short text for a ioquay MIDI error code.
pub fn midi_error_text(code: i32) -> String {
	match code {
		MIDI_OK => "ok".into(),
		MIDI_ERR_NOT_FOUND => "not connected".into(),
		MIDI_ERR_BAD_ARG => "bad argument".into(),
		MIDI_ERR_NOT_INITIALISED => "MIDI is not started".into(),
		MIDI_ERR_IN_USE => "in use by another program".into(),
		MIDI_ERR_OPEN => "the system would not open it".into(),
		MIDI_ERR_GONE => "disconnected".into(),
		MIDI_ERR_SYSTEM => "the MIDI system did not start".into(),
		MIDI_ERR_FULL => "too many MIDI devices".into(),
		_ => format!("error {code}"),
	}
}

/// One input of the list (ioq_midi_device).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiDevice {
	pub name: String,
	/// Stable id: macOS the source's unique id, Windows the name (plus `#2`, `#3` for duplicates).
	pub id: String,
	pub open: bool,
	/// MIDI_OK or what happened last (MIDI_ERR_IN_USE, MIDI_ERR_OPEN, MIDI_ERR_GONE).
	pub error: i32,
	/// Channel messages it produced so far (wraps at 2^32).
	pub messages: i64,
	/// `sa_clock_us` of its last message, 0 none.
	pub last_us: i64,
	/// Stable number while the library is initialised: [`MidiEvent::device`].
	pub slot: i64,
	/// The system lists it now (a gone input that was open stays listed with false).
	pub present: bool,
	/// Made by `inject`, no system port.
	pub is_virtual: bool,
	/// The system's code of the last failure (MMRESULT, OSStatus).
	pub os_error: i64,
	/// 1: MIDI 1.0 (bytes, to the sink); 2: MIDI 2.0 (Universal MIDI Packets, to the UMP sink).
	pub protocol: i32,
	/// The physical port: two inputs with the same non-empty link are two views of one port
	/// (Windows: a MIDI 2.0 endpoint and the WinMM port Windows MIDI Services makes for it, by
	/// the service's own association; macOS: the source's entity). '' : none known.
	pub link: String,
}

impl MidiDevice {
	pub fn new(name: impl Into<String>, id: impl Into<String>) -> Self {
		Self {
			name: name.into(),
			id: id.into(),
			open: false,
			error: MIDI_OK,
			messages: 0,
			last_us: 0,
			slot: 0,
			present: true,
			is_virtual: false,
			os_error: 0,
			protocol: 1,
			link: String::new(),
		}
	}

	pub fn midi2(&self) -> bool {
		self.protocol == 2
	}
}

impl fmt::Display for MidiDevice {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"MidiDevice({} \"{}\"{}{}{}{}, error {}, {} msgs)",
			self.id,
			self.name,
			if self.midi2() { " MIDI 2.0" } else { "" },
			if self.open { " open" } else { "" },
			if self.present { "" } else { " gone" },
			if self.is_virtual { " virtual" } else { "" },
			self.error,
			self.messages
		)
	}
}

/// One channel message the sink got (ioq_midi_event).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiEvent {
	pub t_us: i64,
	/// The device's [`MidiDevice::slot`].
	pub device: i64,
	/// 2 or 3 bytes: status, data.
	pub bytes: Vec<u8>,
}

impl fmt::Display for MidiEvent {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let b: Vec<String> = self.bytes.iter().map(|b| format!("{b:02x}")).collect();
		write!(f, "MidiEvent({}, slot {}, {})", self.t_us, self.device, b.join(" "))
	}
}

/// The words of the UMP packet that starts with word `w` (by its message type).
pub fn ump_words(w: u32) -> usize {
	const N: [usize; 16] = [1, 1, 1, 2, 2, 4, 1, 1, 2, 2, 2, 3, 3, 4, 4, 4];
	N[((w >> 28) & 0xF) as usize]
}

/// What MidiInputs needs of the native MIDI input (NativeMidiBackend) or of a fake. Methods take
/// `&self`: an implementation keeps its own state.
pub trait MidiBackend {
	/// Sets up the system's MIDI (idempotent). false: not available.
	fn init(&self) -> bool;

	/// Closes everything, clears the sink, forgets the devices.
	fn shutdown(&self);

	/// Re-enumerates now; returns the list generation (bumps when the list changed).
	fn refresh(&self) -> i64;

	/// The list of the last refresh.
	fn devices(&self) -> Vec<MidiDevice>;

	/// Opens and starts that input: MIDI_OK or an error code.
	fn open(&self, id: &str) -> i32;
	fn close(&self, id: &str);
	fn close_all(&self);

	/// The sinks by address, called on the MIDI driver's thread with one user (the sv_board*):
	/// `midi1_fn` `int32_t (*)(void* user, const uint8_t* packets, int32_t n)` for MIDI 1.0 inputs
	/// (striso_virtual's sv_midi_write), `ump_fn` `int32_t (*)(void* user, const uint32_t* words,
	/// int32_t n)` for MIDI 2.0 inputs (sv_ump_write). 0: none. Returns only when no call to the
	/// previous sinks is still running (ioquay's ioq_midi_set_sinks).
	///
	/// # Safety
	/// Each address is such a function (or 0) and `user` a pointer it takes, valid until a later
	/// call has returned: the driver's thread calls them until then.
	unsafe fn set_sinks(&self, midi1_fn: usize, ump_fn: usize, user: usize);

	/// No sinks: [`MidiBackend::set_sinks`] of nothing.
	fn clear_sinks(&self) {
		// SAFETY: 0s are no sinks
		unsafe { self.set_sinks(0, 0, 0) }
	}

	/// Raw MIDI bytes through the parser, sink and monitor as the device with that id (an unknown
	/// id: a virtual device). Returns the channel messages produced, or an error code.
	fn inject(&self, id: &str, bytes: &[u8]) -> i32;

	/// Takes the monitor's events (oldest first).
	fn events(&self) -> Vec<MidiEvent>;

	/// The library's clock (`sa_clock_us`): [`MidiDevice::last_us`] and [`MidiEvent::t_us`] are on
	/// it.
	fn clock_us(&self) -> i64;

	/// UMP words, untouched, as the MIDI 2.0 input `id` (a test device when it is no system input).
	fn inject_ump(&self, id: &str, words: &[u32]) -> i32;

	/// Why there is no MIDI 2.0 here ('' when there is, or nothing to say).
	fn midi2_status(&self) -> String;
}

/// The native parser's rules (ioquay's midi.c, ioq_midi_parse), for the fake: one USB-MIDI packet
/// (cable 0) per channel message; running status; real-time, system common and SysEx dropped; a
/// note-on with velocity 0 kept.
#[derive(Clone, Debug, Default)]
pub struct MidiParser {
	status: u8,
	have: usize,
	need: usize,
	skip: usize,
	sysex: bool,
	data: [u8; 2],
}

impl MidiParser {
	pub fn new() -> Self {
		Self::default()
	}

	pub fn reset(&mut self) {
		*self = Self::default();
	}

	/// The packets (4 bytes each) of the complete messages in `bytes`.
	pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
		let mut out = Vec::new();
		for &b in bytes {
			if b >= 0xF8 {
				continue;
			}
			if b & 0x80 != 0 {
				self.have = 0;
				self.skip = 0;
				self.sysex = false;
				if b < 0xF0 {
					self.status = b;
					self.need = if b & 0xF0 == 0xC0 || b & 0xF0 == 0xD0 { 1 } else { 2 };
				} else {
					self.status = 0;
					match b {
						0xF0 => self.sysex = true,
						0xF1 | 0xF3 => self.skip = 1,
						0xF2 => self.skip = 2,
						_ => {}
					}
				}
				continue;
			}
			if self.sysex {
				continue;
			}
			if self.skip > 0 {
				self.skip -= 1;
				continue;
			}
			if self.status == 0 {
				continue;
			}
			self.data[self.have] = b;
			self.have += 1;
			if self.have < self.need {
				continue;
			}
			out.extend_from_slice(&[self.status >> 4, self.status, self.data[0], if self.need == 2 { self.data[1] } else { 0 }]);
			self.have = 0;
		}
		out
	}
}

struct FakeDev {
	id: String,
	name: String,
	link: String,
	present: bool,
	open: bool,
	is_virtual: bool,
	gone: bool,
	midi2: bool,
	error: i32,
	messages: i64,
	last_us: i64,
	slot: i64,
	parser: MidiParser,
}

impl FakeDev {
	fn new(id: &str, name: &str, slot: i64) -> Self {
		Self {
			id: id.into(),
			name: name.into(),
			link: String::new(),
			present: true,
			open: false,
			is_virtual: false,
			gone: false,
			midi2: false,
			error: MIDI_OK,
			messages: 0,
			last_us: 0,
			slot,
			parser: MidiParser::new(),
		}
	}

	fn view(&self) -> MidiDevice {
		MidiDevice {
			name: self.name.clone(),
			id: self.id.clone(),
			open: self.open,
			error: self.error,
			messages: self.messages,
			last_us: self.last_us,
			slot: self.slot,
			present: self.present,
			is_virtual: self.is_virtual,
			os_error: 0,
			protocol: if self.midi2 { 2 } else { 1 },
			link: self.link.clone(),
		}
	}
}

/// What a test sets and reads of the fake MIDI.
pub struct FakeMidiState {
	/// false: init fails (no MIDI system).
	pub available: bool,
	pub inited: bool,
	/// The clock in microseconds (clock_us); tests move it, or set `clock` (the fake runtime's).
	pub now_us: i64,
	pub clock: Option<Box<dyn Fn() -> i64>>,
	/// How many refreshes were asked (a stopped MidiInputs asks none).
	pub refreshes: i64,
	/// Ids whose open fails with MIDI_ERR_IN_USE; `open_errors` any other code.
	pub in_use: BTreeSet<String>,
	pub open_errors: HashMap<String, i32>,
	/// What the sink got, one entry per call (the packets, 4 bytes each).
	pub sink_calls: Vec<Vec<u8>>,
	/// What the UMP sink got (the words of each delivery), and a callback for each.
	pub ump_calls: Vec<Vec<u32>>,
	pub on_ump_sink: Option<crate::backend::Callback<[u32]>>,
	pub ump_sink_fn: usize,
	pub ump_sink_user: usize,
	/// MIDI 2.0 (UMP) inputs among the plugged ones (by id).
	pub midi2: BTreeSet<String>,
	pub midi2_why: String,
	pub on_sink: Option<crate::backend::Callback<[u8]>>,
	pub sink_fn: usize,
	pub sink_user: usize,
	/// Every open and close asked, in order ("open id", "close id").
	pub calls: Vec<String>,
	pub events_lost: i64,
	/// what is plugged now: id -> name (in plug order)
	system: Vec<(String, String)>,
	/// id -> link (the physical port) of what is plugged
	links: HashMap<String, String>,
	/// (in the order they were first seen)
	devs: Vec<FakeDev>,
	order: Vec<String>,
	events: Vec<MidiEvent>,
	gen_: i64,
	slots: i64,
}

impl FakeMidiState {
	fn dev(&self, id: &str) -> Option<&FakeDev> {
		self.devs.iter().find(|d| d.id == id)
	}

	fn dev_mut(&mut self, id: &str) -> Option<&mut FakeDev> {
		self.devs.iter_mut().find(|d| d.id == id)
	}

	fn dev_or_new(&mut self, id: &str, name: &str) -> &mut FakeDev {
		if self.dev(id).is_none() {
			let slot = self.slots;
			self.slots += 1;
			self.devs.push(FakeDev::new(id, name, slot));
		}
		self.dev_mut(id).expect("just made")
	}

	fn clock_us(&self) -> i64 {
		self.clock.as_ref().map_or(self.now_us, |c| c())
	}

	fn refresh(&mut self) -> i64 {
		self.refreshes += 1;
		let sig = |s: &FakeMidiState| -> String {
			s.order
				.iter()
				.map(|id| s.dev(id).map_or(format!("{id}/null/null"), |d| format!("{id}/{}/{}", d.present, d.name)))
				.collect::<Vec<_>>()
				.join("|")
		};
		let before = sig(self);
		if self.inited {
			for d in self.devs.iter_mut().filter(|d| !d.is_virtual) {
				d.present = false;
			}
			for (id, name) in self.system.clone() {
				let link = self.links.get(&id).cloned().unwrap_or_default();
				let d = self.dev_or_new(&id, &name);
				if d.is_virtual {
					continue;
				}
				d.name = name;
				d.link = link;
				d.present = true;
			}
			for d in self.devs.iter_mut() {
				if !d.is_virtual && !d.present && d.open {
					d.open = false;
					d.error = MIDI_ERR_GONE;
					d.gone = true;
				}
			}
		}
		let mut order = Vec::new();
		for (id, _) in &self.system {
			if self.dev(id).is_some_and(|d| !d.is_virtual && d.present) {
				order.push(id.clone());
			}
		}
		for d in &self.devs {
			if !d.is_virtual && !d.present && d.gone {
				order.push(d.id.clone());
			}
		}
		for d in &self.devs {
			if d.is_virtual {
				order.push(d.id.clone());
			}
		}
		self.order = order;
		if before != sig(self) {
			self.gen_ += 1;
		}
		self.gen_
	}

	fn remove_dev(&mut self, id: &str) {
		self.devs.retain(|d| d.id != id);
	}
}

/// A scriptable MidiBackend: devices are plugged and unplugged by the test, an open can fail ("in
/// use" or any code), and what would reach the native sink is parsed by [`MidiParser`] and handed
/// to `on_sink` (when a sink address is set), so a test sees the exact packets. Like the native
/// library, refresh is what notices a plug or an unplug.
pub struct FakeMidiBackend(RefCell<FakeMidiState>);

impl Default for FakeMidiBackend {
	fn default() -> Self {
		Self::new(true)
	}
}

impl FakeMidiBackend {
	pub const RING_SIZE: usize = 4096;

	pub fn new(available: bool) -> Self {
		Self(RefCell::new(FakeMidiState {
			available,
			inited: false,
			now_us: 1_000_000,
			clock: None,
			refreshes: 0,
			in_use: BTreeSet::new(),
			open_errors: HashMap::new(),
			sink_calls: Vec::new(),
			ump_calls: Vec::new(),
			on_ump_sink: None,
			ump_sink_fn: 0,
			ump_sink_user: 0,
			midi2: BTreeSet::new(),
			midi2_why: String::new(),
			on_sink: None,
			sink_fn: 0,
			sink_user: 0,
			calls: Vec::new(),
			events_lost: 0,
			system: Vec::new(),
			links: HashMap::new(),
			devs: Vec::new(),
			order: Vec::new(),
			events: Vec::new(),
			gen_: 0,
			slots: 0,
		}))
	}

	/// The script and what was recorded.
	pub fn s(&self) -> RefMut<'_, FakeMidiState> {
		self.0.borrow_mut()
	}

	/// A device appears (seen at the next refresh). `link`: its physical port, the same for two
	/// views of one port (a MIDI 2.0 endpoint and its WinMM port).
	pub fn plug(&self, id: &str, name: Option<&str>, link: &str) {
		let mut s = self.0.borrow_mut();
		let name = name.unwrap_or(id).to_string();
		match s.system.iter_mut().find(|(i, _)| i == id) {
			Some(e) => e.1 = name,
			None => s.system.push((id.to_string(), name)),
		}
		s.links.insert(id.to_string(), link.to_string());
	}

	/// It disappears (an open one is closed with MIDI_ERR_GONE at the next refresh).
	pub fn unplug(&self, id: &str) {
		let mut s = self.0.borrow_mut();
		s.system.retain(|(i, _)| i != id);
		s.links.remove(id);
	}

	/// The driver delivers `bytes` from that device: through the parser to the sink, when it is
	/// open.
	pub fn play(&self, id: &str, bytes: &[u8]) -> i32 {
		let open = self.0.borrow().dev(id).is_some_and(|d| d.open);
		if !open {
			return 0;
		}
		self.deliver(id, bytes)
	}

	fn deliver(&self, id: &str, bytes: &[u8]) -> i32 {
		let pk = {
			let mut s = self.0.borrow_mut();
			let now = s.clock_us();
			let s = &mut *s;
			let Some(d) = s.devs.iter_mut().find(|d| d.id == id) else { return 0 };
			let pk = d.parser.feed(bytes);
			let n = pk.len() / 4;
			if n == 0 {
				return 0;
			}
			let slot = d.slot;
			d.messages += n as i64;
			d.last_us = now;
			for i in 0..n {
				if s.events.len() >= Self::RING_SIZE {
					s.events_lost += 1;
					continue;
				}
				let cin = pk[4 * i];
				let len = if cin == 0xC || cin == 0xD { 2 } else { 3 };
				s.events.push(MidiEvent { t_us: now, device: slot, bytes: pk[4 * i + 1..4 * i + 1 + len].to_vec() });
			}
			if s.sink_fn == 0 {
				return n as i32;
			}
			s.sink_calls.push(pk.clone());
			pk
		};
		let cb = self.0.borrow_mut().on_sink.take();
		if let Some(f) = cb {
			f(&pk);
			let mut s = self.0.borrow_mut();
			if s.on_sink.is_none() {
				s.on_sink = Some(f);
			}
		}
		(pk.len() / 4) as i32
	}

	pub fn inited(&self) -> bool {
		self.0.borrow().inited
	}

	pub fn calls(&self) -> Vec<String> {
		self.0.borrow().calls.clone()
	}
}

impl MidiBackend for FakeMidiBackend {
	fn init(&self) -> bool {
		let mut s = self.0.borrow_mut();
		if !s.available {
			return false;
		}
		if !s.inited {
			s.inited = true;
			s.refresh();
		}
		true
	}

	fn shutdown(&self) {
		let mut s = self.0.borrow_mut();
		s.devs.clear();
		s.order.clear();
		s.events.clear();
		s.sink_fn = 0;
		s.sink_user = 0;
		s.inited = false;
		s.gen_ += 1;
	}

	fn refresh(&self) -> i64 {
		self.0.borrow_mut().refresh()
	}

	fn devices(&self) -> Vec<MidiDevice> {
		let mut s = self.0.borrow_mut();
		let order = s.order.clone();
		let midi2 = s.midi2.clone();
		let mut out = Vec::new();
		for id in order {
			if let Some(d) = s.dev_mut(&id) {
				d.midi2 = midi2.contains(&id);
				out.push(d.view());
			}
		}
		out
	}

	fn open(&self, id: &str) -> i32 {
		let mut s = self.0.borrow_mut();
		s.calls.push(format!("open {id}"));
		if s.dev(id).is_some_and(|d| d.is_virtual) {
			return MIDI_OK;
		}
		if !s.inited {
			return MIDI_ERR_NOT_INITIALISED;
		}
		s.refresh();
		let err = if s.in_use.contains(id) { MIDI_ERR_IN_USE } else { s.open_errors.get(id).copied().unwrap_or(MIDI_OK) };
		let Some(d) = s.dev_mut(id).filter(|d| d.present) else { return MIDI_ERR_NOT_FOUND };
		if d.open {
			return MIDI_OK;
		}
		if err != MIDI_OK {
			d.error = err;
			return err;
		}
		d.parser.reset();
		d.open = true;
		d.error = MIDI_OK;
		d.gone = false;
		MIDI_OK
	}

	fn close(&self, id: &str) {
		let mut s = self.0.borrow_mut();
		s.calls.push(format!("close {id}"));
		if !s.order.iter().any(|o| o == id) {
			return;
		}
		let Some(d) = s.dev_mut(id) else { return };
		if d.is_virtual || !d.present {
			s.remove_dev(id);
			s.refresh();
		} else {
			d.open = false;
			d.error = MIDI_OK;
			d.gone = false;
		}
	}

	fn close_all(&self) {
		let mut s = self.0.borrow_mut();
		s.calls.push("closeAll".into());
		s.devs.retain(|d| !(d.is_virtual || (!d.present && d.gone)));
		for d in s.devs.iter_mut() {
			d.open = false;
			d.error = MIDI_OK;
			d.gone = false;
		}
		s.refresh();
	}

	unsafe fn set_sinks(&self, midi1_fn: usize, ump_fn: usize, user: usize) {
		let mut s = self.0.borrow_mut();
		s.sink_fn = midi1_fn;
		s.sink_user = if midi1_fn == 0 { 0 } else { user };
		s.ump_sink_fn = ump_fn;
		s.ump_sink_user = if ump_fn == 0 { 0 } else { user };
	}

	fn inject(&self, id: &str, bytes: &[u8]) -> i32 {
		{
			let mut s = self.0.borrow_mut();
			if s.dev(id).is_none() {
				let d = s.dev_or_new(id, id);
				d.is_virtual = true;
				d.open = true;
				s.refresh();
			}
			if !s.dev(id).is_some_and(|d| d.open) {
				return 0;
			}
		}
		self.deliver(id, bytes)
	}

	fn events(&self) -> Vec<MidiEvent> {
		std::mem::take(&mut self.0.borrow_mut().events)
	}

	fn clock_us(&self) -> i64 {
		self.0.borrow().clock_us()
	}

	fn inject_ump(&self, id: &str, words: &[u32]) -> i32 {
		let cb = {
			let mut s = self.0.borrow_mut();
			s.midi2.insert(id.to_string());
			s.ump_calls.push(words.to_vec());
			s.on_ump_sink.take()
		};
		if let Some(f) = cb {
			f(words);
			let mut s = self.0.borrow_mut();
			if s.on_ump_sink.is_none() {
				s.on_ump_sink = Some(f);
			}
		}
		let mut packets = 0;
		let mut i = 0;
		while i < words.len() {
			i += ump_words(words[i]);
			packets += 1;
		}
		packets
	}

	fn midi2_status(&self) -> String {
		self.0.borrow().midi2_why.clone()
	}
}
