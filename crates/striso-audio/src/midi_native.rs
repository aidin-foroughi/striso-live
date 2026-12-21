//! The binding of ioquay's MIDI input (ioquay_midi.h), which the striso_audio library exports.
//! Uses the library StrisoAudioLib already loaded; a build without it (no ioq_midi_init) gives
//! None. The tests' sinks and source (ioquay_test.h) are in the test build of the library only
//! (striso_audio_testing): NativeMidiBackend::testing.
use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;

use crate::midi::{MIDI_OK, MidiBackend, MidiDevice, MidiEvent};
use crate::native::{StrisoAudioLib, c_str, c_string};
use crate::source::{Kept, MidiSinks};

/// ioquay_midi.h's IOQ_MIDI_API_VERSION this binding is built against.
pub const MIDI_API_VERSION: i32 = crate::ioq::IOQ_MIDI_API_VERSION;

/// The name of this app's MIDI client (CoreMIDI, Windows MIDI Services, the ALSA sequencer).
const CLIENT_NAME: &str = "Striso Live";

/// ioq_midi_device (808 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SaMidiDevice {
	pub name: [u8; 256],
	pub id: [u8; 256],
	pub open: i32,
	pub error: i32,
	pub messages: u32,
	pub slot: i32,
	pub last_us: i64,
	pub present: i32,
	pub is_virtual: i32,
	pub os_error: i32,
	pub protocol: i32,
	pub link: [u8; 256],
}

/// ioq_midi_event (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SaMidiEvent {
	pub t_us: i64,
	pub device: i32,
	pub len: u8,
	pub bytes: [u8; 3],
}

type Cs = *const std::ffi::c_char;

/// The native MIDI input. All calls are quick (no device I/O but open/close and the enumeration).
pub struct NativeMidiBackend {
	l: Rc<StrisoAudioLib>,
	init_: unsafe extern "C" fn(Cs) -> i32,
	shutdown_: unsafe extern "C" fn(),
	refresh_: unsafe extern "C" fn() -> u32,
	count_: unsafe extern "C" fn() -> i32,
	get_: unsafe extern "C" fn(i32, *mut SaMidiDevice) -> i32,
	open_: unsafe extern "C" fn(Cs) -> i32,
	close_: unsafe extern "C" fn(Cs) -> i32,
	close_all_: unsafe extern "C" fn(),
	set_sinks_: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void),
	/// the sinks given to ioq_midi_set_sinks, while the driver's thread may call them
	sinks: RefCell<Kept<dyn MidiSinks>>,
	inject_: unsafe extern "C" fn(Cs, *const u8, i32) -> i32,
	events_: unsafe extern "C" fn(*mut SaMidiEvent, i32) -> i32,
	events_lost_: unsafe extern "C" fn() -> u32,
	sink_lost_: unsafe extern "C" fn() -> u32,
	clock_: unsafe extern "C" fn() -> i64,
	inject_ump_: unsafe extern "C" fn(Cs, *const u32, i32) -> i32,
	midi2_status_: unsafe extern "C" fn(*mut u8, i32) -> i32,
}

/// Tests: ioquay's recording MIDI sinks and its MIDI 2.0 test source (ioquay_test.h), in the test
/// build of the library (striso_audio_testing).
pub struct MidiTesting {
	_l: Rc<StrisoAudioLib>,
	sink_read_: unsafe extern "C" fn(*mut u8, i32) -> i32,
	ump_sink_read_: unsafe extern "C" fn(*mut u32, i32) -> i32,
	ump_source_: unsafe extern "C" fn(*mut u8, i32) -> i32,
	ump_send_: unsafe extern "C" fn(*const u32, i32) -> i32,
	sink_: usize,
	ump_sink_: usize,
}

macro_rules! get {
	($lib:expr, $name:literal) => {
		// SAFETY: the symbol by its C name, given ioquay_midi.h's prototype; the library stays
		// loaded as long as the StrisoAudioLib (held here)
		*unsafe { $lib.get(concat!($name, "\0").as_bytes()) }.ok()?
	};
}

impl NativeMidiBackend {
	/// The MIDI input of an already loaded striso_audio, or None when that build has none (no
	/// ioq_midi_init) or its structs differ from this binding's.
	pub fn of(l: &Rc<StrisoAudioLib>) -> Option<Self> {
		let lib = l.library();
		let api: unsafe extern "C" fn() -> i32 = get!(lib, "ioq_midi_api_version");
		let sd: unsafe extern "C" fn() -> i32 = get!(lib, "ioq_midi_sizeof_device");
		let se: unsafe extern "C" fn() -> i32 = get!(lib, "ioq_midi_sizeof_event");
		let _: unsafe extern "C" fn(Cs) -> i32 = get!(lib, "ioq_midi_init");
		// SAFETY: plain C getters
		let (v, d, e) = unsafe { (api(), sd(), se()) };
		if v != MIDI_API_VERSION || d as usize != size_of::<SaMidiDevice>() || e as usize != size_of::<SaMidiEvent>() {
			return None;
		}
		Some(Self {
			l: l.clone(),
			init_: get!(lib, "ioq_midi_init"),
			shutdown_: get!(lib, "ioq_midi_shutdown"),
			refresh_: get!(lib, "ioq_midi_refresh"),
			count_: get!(lib, "ioq_midi_count"),
			get_: get!(lib, "ioq_midi_get"),
			open_: get!(lib, "ioq_midi_open"),
			close_: get!(lib, "ioq_midi_close"),
			close_all_: get!(lib, "ioq_midi_close_all"),
			set_sinks_: get!(lib, "ioq_midi_set_sinks"),
			sinks: RefCell::default(),
			inject_: get!(lib, "ioq_midi_inject"),
			events_: get!(lib, "ioq_midi_events"),
			events_lost_: get!(lib, "ioq_midi_events_lost"),
			sink_lost_: get!(lib, "ioq_midi_sink_lost"),
			clock_: get!(lib, "ioq_clock_us"),
			inject_ump_: get!(lib, "ioq_midi_inject_ump"),
			midi2_status_: get!(lib, "ioq_midi2_status"),
		})
	}

	/// The tests' sinks and source: Err (naming what is missing) for the library the app ships.
	pub fn testing(&self) -> Result<MidiTesting, String> {
		let lib = self.l.library();
		macro_rules! need {
			($name:literal) => {
				// SAFETY: the symbol by its C name, given ioquay_test.h's prototype; the library
				// stays loaded as long as the StrisoAudioLib (held by MidiTesting)
				*unsafe { lib.get(concat!($name, "\0").as_bytes()) }.map_err(|e| format!("{} (the test build has it): {e}", $name))?
			};
		}
		// SAFETY: data symbols: only their addresses are taken (sinks handed back to the library)
		let addr = |n: &str| unsafe { lib.get::<*mut c_void>(n.as_bytes()) }.map(|s| *s as usize).map_err(|e| format!("{n}: {e}"));
		Ok(MidiTesting {
			_l: self.l.clone(),
			sink_read_: need!("ioq_test_midi_sink_read"),
			ump_sink_read_: need!("ioq_test_ump_sink_read"),
			ump_source_: need!("ioq_test_ump_source"),
			ump_send_: need!("ioq_test_ump_send"),
			sink_: addr("ioq_test_midi_sink\0")?,
			ump_sink_: addr("ioq_test_ump_sink\0")?,
		})
	}

	/// The library it runs on.
	pub fn library(&self) -> &Rc<StrisoAudioLib> {
		&self.l
	}

	/// Monitor events dropped because the ring was full (since ioq_midi_init).
	pub fn events_lost(&self) -> i64 {
		// SAFETY: a plain C call
		unsafe { (self.events_lost_)() as i64 }
	}

	/// Packets the sink never took (its board's unsent MIDI stayed full past IOQ_MIDI_SINK_WAIT_MS:
	/// ioq_midi_sink_lost).
	pub fn sink_lost(&self) -> i64 {
		// SAFETY: a plain C call
		unsafe { (self.sink_lost_)() as i64 }
	}
}

/// [`MidiTesting::sinks`]: the library's test sinks, the library kept loaded with them.
struct TestSinks {
	_l: Rc<StrisoAudioLib>,
	midi1: usize,
	ump: usize,
}

// SAFETY: ioq_test_midi_sink and ioq_test_ump_sink (or none), which take any user pointer (they
// record what they get), in the library this value keeps loaded
unsafe impl MidiSinks for TestSinks {
	fn sinks(&self) -> (usize, usize, usize) {
		(self.midi1, self.ump, 0)
	}
}

impl MidiTesting {
	/// The test sinks for [`MidiBackend::set_sinks`]: ioq_test_midi_sink (`midi1`: records the
	/// packets it gets, all or none, as a board's receiver) and ioq_test_ump_sink (`ump`: records the
	/// words it gets).
	pub fn sinks(&self, midi1: bool, ump: bool) -> Rc<dyn MidiSinks> {
		Rc::new(TestSinks { _l: self._l.clone(), midi1: if midi1 { self.sink_ } else { 0 }, ump: if ump { self.ump_sink_ } else { 0 } })
	}

	/// Takes what ioq_test_midi_sink recorded (the packets, 4 bytes each).
	pub fn sink_read(&self) -> Vec<u8> {
		let mut b = vec![0u8; 65536];
		// SAFETY: the buffer is as large as said
		let n = unsafe { (self.sink_read_)(b.as_mut_ptr(), b.len() as i32) };
		b.truncate(n.max(0) as usize);
		b
	}

	/// Takes what ioq_test_ump_sink recorded.
	pub fn ump_sink_read(&self) -> Vec<u32> {
		let mut b = vec![0u32; 16384];
		// SAFETY: the buffer is as large as said
		let n = unsafe { (self.ump_sink_read_)(b.as_mut_ptr(), b.len() as i32) };
		b.truncate(n.max(0) as usize);
		b
	}

	/// A MIDI 2.0 source of the system this process sends into (macOS a CoreMIDI virtual source,
	/// Windows the Windows MIDI Services diagnostic loopback): the id of the input that receives
	/// it, or None when the system has none.
	pub fn ump_source(&self) -> Option<String> {
		let mut b = vec![0u8; 512];
		// SAFETY: the buffer is as large as said
		(unsafe { (self.ump_source_)(b.as_mut_ptr(), b.len() as i32) } == 0).then(|| c_str(&b))
	}

	/// Sends whole UMP words through ump_source's source.
	pub fn ump_send(&self, words: &[u32]) -> i32 {
		// SAFETY: words.len() words
		unsafe { (self.ump_send_)(words.as_ptr(), words.len() as i32) }
	}
}

impl MidiBackend for NativeMidiBackend {
	fn init(&self) -> bool {
		let c = c_string(CLIENT_NAME);
		// SAFETY: a NUL-terminated name
		unsafe { (self.init_)(c.as_ptr()) == MIDI_OK }
	}

	fn shutdown(&self) {
		// SAFETY: a plain C call
		unsafe { (self.shutdown_)() }
		// (ioq_midi_shutdown clears the sinks under the delivery's lock: none runs now)
		self.sinks.borrow_mut().after(None, true);
	}

	fn refresh(&self) -> i64 {
		// SAFETY: a plain C call
		unsafe { (self.refresh_)() as i64 }
	}

	fn devices(&self) -> Vec<MidiDevice> {
		// SAFETY: a plain C call
		let n = unsafe { (self.count_)() };
		let mut out = Vec::new();
		for i in 0..n {
			// SAFETY: plain data; zero is a valid value
			let mut d: SaMidiDevice = unsafe { std::mem::zeroed() };
			// SAFETY: d is a whole ioq_midi_device (its size checked)
			if unsafe { (self.get_)(i, &mut d) } != MIDI_OK {
				continue;
			}
			out.push(MidiDevice {
				name: c_str(&d.name),
				id: c_str(&d.id),
				open: d.open != 0,
				error: d.error,
				messages: d.messages as i64,
				last_us: d.last_us,
				slot: d.slot as i64,
				present: d.present != 0,
				is_virtual: d.is_virtual != 0,
				os_error: d.os_error as i64,
				protocol: if d.protocol == 2 { 2 } else { 1 },
				link: c_str(&d.link),
			});
		}
		out
	}

	fn open(&self, id: &str) -> i32 {
		let c = c_string(id);
		// SAFETY: a NUL-terminated id
		unsafe { (self.open_)(c.as_ptr()) }
	}

	fn close(&self, id: &str) {
		let c = c_string(id);
		// SAFETY: a NUL-terminated id
		unsafe { (self.close_)(c.as_ptr()) };
	}

	fn close_all(&self) {
		// SAFETY: a plain C call
		unsafe { (self.close_all_)() }
	}

	fn set_sinks(&self, sinks: Option<Rc<dyn MidiSinks>>) {
		let (midi1_fn, ump_fn, user) = sinks.as_ref().map_or((0, 0, 0), |s| s.sinks());
		// SAFETY: the sinks' functions (or 0) and their user (MidiSinks' promise), kept valid (in
		// self.sinks) until a later call has returned: it returns with no call to the previous
		// ones running
		unsafe { (self.set_sinks_)(midi1_fn as *mut c_void, ump_fn as *mut c_void, user as *mut c_void) }
		self.sinks.borrow_mut().after(sinks, true);
	}

	fn inject(&self, id: &str, bytes: &[u8]) -> i32 {
		let c = c_string(id);
		let b: &[u8] = if bytes.is_empty() { &[0] } else { bytes };
		// SAFETY: a NUL-terminated id and bytes.len() bytes
		unsafe { (self.inject_)(c.as_ptr(), b.as_ptr(), bytes.len() as i32) }
	}

	fn events(&self) -> Vec<MidiEvent> {
		const EV_MAX: usize = 512;
		let mut buf = vec![SaMidiEvent::default(); EV_MAX];
		let mut out = Vec::new();
		loop {
			// SAFETY: the buffer holds EV_MAX events
			let n = unsafe { (self.events_)(buf.as_mut_ptr(), EV_MAX as i32) };
			for e in &buf[..n.max(0) as usize] {
				let len = (e.len as usize).min(3);
				out.push(MidiEvent { t_us: e.t_us, device: e.device as i64, bytes: e.bytes[..len].to_vec() });
			}
			if (n as usize) < EV_MAX {
				break;
			}
		}
		out
	}

	fn clock_us(&self) -> i64 {
		// SAFETY: a plain C call
		unsafe { (self.clock_)() }
	}

	fn inject_ump(&self, id: &str, words: &[u32]) -> i32 {
		let c = c_string(id);
		let w: &[u32] = if words.is_empty() { &[0] } else { words };
		// SAFETY: a NUL-terminated id and words.len() words
		unsafe { (self.inject_ump_)(c.as_ptr(), w.as_ptr(), words.len() as i32) }
	}

	fn midi2_status(&self) -> String {
		let mut b = vec![0u8; 512];
		// SAFETY: the buffer is as large as said
		unsafe { (self.midi2_status_)(b.as_mut_ptr(), b.len() as i32) };
		c_str(&b)
	}
}
