//! A virtual Striso board: the firmware's own code (striso-control-firmware's striso_virtual) on
//! the PC. See striso_virtual.h for what runs and how; this is its Rust face.
//!
//! A [`VirtualBoard`] is a cheap handle (clones share the one board): the app's thread, the
//! transport's reader thread and the tests may all call it. Every call goes through the board's
//! lock here (the library serialises them too), so a board disposed on one thread is never used
//! by another: after [`VirtualBoard::dispose`] the calls answer as a board off the bus would
//! (detached, no bytes, writes refused) and the renders fail.
//!
//! The native threads that call the library themselves, without that lock (the audio output's
//! callback: sv_audio_source; the MIDI driver's thread: sv_midi_write, sv_ump_write), take a
//! [`BoardHold`]: while one lives the native board is not destroyed. A dispose ends the board for
//! every handle at once and destroys it when the last hold goes.
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use striso_proto::protocol::Src;
use striso_proto::rt::Rt;

use crate::bindings::{
	LoadFailure, SV_EBUSY, SV_FLASH_SIZE, SV_USB_ATTACHED, SV_USB_BOOTLOADER, SV_USB_DETACHED, StrisoVirtualLib, SvLeds, SvOptions,
	SvState, c_path, cstr,
};
use crate::transport::{write_all, write_pieces};

/// The LEDs as the board drives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualLeds {
	/// The indicator's colour as last set (0..255 each), and its PWM duty now (shows blinks).
	pub rgb: [i32; 3],
	pub pwm: [i32; 3],
	/// up2, up, down, down2: [`crate::SV_LED_OFF`], [`crate::SV_LED_DIM`], [`crate::SV_LED_ON`].
	pub updown: [i32; 4],
	pub led1: bool,
}

impl VirtualLeds {
	pub fn rgb_hex(&self) -> u32 {
		((self.rgb[0] as u32) << 16) | ((self.rgb[1] as u32) << 8) | self.rgb[2] as u32
	}
}

/// What the board's state says (sv_get_state).
#[derive(Clone, Debug, PartialEq)]
pub struct VirtualState {
	pub usb: i32,
	pub voice: i32,
	pub voices: i32,
	pub midi_mode: i32,
	pub resets: i32,
	pub blocks: i32,
	pub to_block: i32,
	pub underruns: u32,
	pub streaming: bool,
	pub volume: f32,
	/// The voices' controls the engine got last block: note, pres, vpres, but_x, but_y.
	pub controls: Vec<[f32; 5]>,
	pub globals: [f32; 8],
}

/// How a board boots.
#[derive(Clone, Debug)]
pub struct BoardOptions {
	/// The config area to start with (from [`VirtualBoard::flash`] of an earlier board), else erased
	/// (the firmware's defaults).
	pub flash: Option<Vec<u8>>,
	/// Where the bootloader's update drive appears (default: a temporary directory).
	pub drive_dir: Option<String>,
	pub port_key_held: bool,
	pub serial: u32,
	/// Virtual time the boot runs for (power on); 0 or less: none.
	pub boot_ms: i32,
	/// The library (default: [`StrisoVirtualLib::load`]'s search).
	pub lib_path: Option<String>,
	/// The file that keeps the engine-module slots (sv_options.module_store); None: a temporary
	/// copy of the build's factory store (the board's install: every awva engine a module,
	/// crate::factory), deleted with the board; a build without one: a temporary empty store.
	pub module_store: Option<String>,
	/// With `module_store` None: start on empty slots instead (strisy alone: a board whose engines
	/// are not installed).
	pub empty_slots: bool,
}

impl Default for BoardOptions {
	fn default() -> Self {
		Self {
			flash: None,
			drive_dir: None,
			port_key_held: false,
			serial: 1,
			boot_ms: 1000,
			lib_path: None,
			module_store: None,
			empty_slots: false,
		}
	}
}

/// Why a board did not boot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoardError {
	/// The library could not be used.
	Load(LoadFailure),
	/// sv_create refused (its sv_last_error).
	Create(String),
}

impl std::fmt::Display for BoardError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Load(l) => write!(f, "{l}"),
			Self::Create(m) => write!(f, "sv_create: {m}"),
		}
	}
}

impl std::error::Error for BoardError {}

/// The native board: destroyed when the handles have let go of it (a dispose, or the last handle
/// gone) and no [`BoardHold`] holds it.
struct Native {
	lib: Arc<StrisoVirtualLib>,
	b: *mut c_void,
	/// the temporary copy of the factory store this board runs on (deleted with it)
	temp_store: Option<std::path::PathBuf>,
}

// SAFETY: the handles call the board only under their lock; the holds' callers are the library's
// own thread-safe entry points (sv_audio_source, sv_midi_write, sv_ump_write: "calls may come
// from any thread"); the board is destroyed only when no one holds it.
unsafe impl Send for Native {}
unsafe impl Sync for Native {}

impl Drop for Native {
	fn drop(&mut self) {
		// SAFETY: the board is ours and no one holds it any more (the last share is going)
		unsafe { (self.lib.f.destroy)(self.b) };
		if let Some(t) = &self.temp_store {
			let _ = std::fs::remove_file(t);
		}
	}
}

struct Inner {
	lib: Arc<StrisoVirtualLib>,
	/// None once disposed
	b: Mutex<Option<Arc<Native>>>,
	realtime: AtomicBool,
}

/// The board held for a native caller of the library that calls it without the handles' lock: the
/// audio output's callback (sv_audio_source) and the MIDI driver's thread (sv_midi_write,
/// sv_ump_write), each with the board as its user pointer. While a hold lives the board is not
/// destroyed ([`VirtualBoard::dispose`] destroys it when the last hold goes). From
/// [`VirtualBoard::hold`].
pub struct BoardHold(Arc<Native>);

impl BoardHold {
	/// The native sv_board*, valid while this hold lives.
	pub fn board(&self) -> *mut c_void {
		self.0.b
	}

	/// The address of sv_audio_source: an audio callback for striso_audio's sa_set_source, with
	/// [`BoardHold::board`] as its user pointer.
	pub fn audio_source(&self) -> *mut c_void {
		self.0.lib.f.audio_source
	}

	/// The address of sv_midi_write (the board's USB-MIDI input): a MIDI 1.0 sink for ioquay's
	/// ioq_midi_set_sinks, with [`BoardHold::board`] as its user pointer.
	pub fn midi_sink(&self) -> *mut c_void {
		self.0.lib.f.midi_sink
	}

	/// The address of sv_ump_write (the board's MIDI 2.0 input): the UMP sink for ioquay's
	/// ioq_midi_set_sinks, with [`BoardHold::board`] as its user pointer.
	pub fn ump_sink(&self) -> *mut c_void {
		self.0.lib.f.ump_sink
	}
}

/// A virtual Striso board (see the module's doc).
#[derive(Clone)]
pub struct VirtualBoard(Arc<Inner>);

impl VirtualBoard {
	/// Boots a board (power on, `boot_ms` of virtual time).
	pub fn new(o: BoardOptions) -> Result<Self, BoardError> {
		let lib = StrisoVirtualLib::load(o.lib_path.as_deref()).map_err(BoardError::Load)?;
		Self::on(lib, o)
	}

	/// A board with every default ([`BoardOptions::default`]).
	pub fn boot() -> Result<Self, BoardError> {
		Self::new(BoardOptions::default())
	}

	/// Boots a board on a library already loaded (`o.lib_path` is not looked at).
	pub fn on(lib: Arc<StrisoVirtualLib>, o: BoardOptions) -> Result<Self, BoardError> {
		let drive = o.drive_dir.as_deref().and_then(c_path);
		// no store given: a copy of the factory store (the board's install), for this board
		let mut temp_store = None;
		let mut module_store = o.module_store.clone();
		if module_store.is_none()
			&& !o.empty_slots
			&& let Some(f) = crate::factory::factory_store(std::path::Path::new(lib.path()))
		{
			static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
			let n = N.fetch_add(1, Ordering::Relaxed);
			let t = std::env::temp_dir().join(format!("striso_virtual_store_{}_{n}.bin", std::process::id()));
			if crate::factory::sparse_copy(&f, &t).is_ok() {
				module_store = Some(t.to_string_lossy().into_owned());
				temp_store = Some(t);
			}
		}
		let store = module_store.as_deref().and_then(c_path);
		let opts = SvOptions {
			size: std::mem::size_of::<SvOptions>() as u32,
			flash: o.flash.as_ref().map_or(std::ptr::null(), |f| f.as_ptr()),
			flash_len: o.flash.as_ref().map_or(0, |f| f.len() as u32),
			drive_dir: drive.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
			port_key_held: o.port_key_held as i32,
			serial: o.serial,
			boot_ms: if o.boot_ms <= 0 { -1 } else { o.boot_ms },
			bank2: std::ptr::null(),
			bank2_len: 0,
			module_store: store.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
		};
		// SAFETY: the options and what they point to live for the call (sv_create copies them)
		let b = unsafe { (lib.f.create)(&opts) };
		if b.is_null() {
			if let Some(t) = &temp_store {
				let _ = std::fs::remove_file(t);
			}
			return Err(BoardError::Create(lib.last_error()));
		}
		let native = Arc::new(Native { lib: lib.clone(), b, temp_store });
		Ok(Self(Arc::new(Inner { lib, b: Mutex::new(Some(native)), realtime: AtomicBool::new(false) })))
	}

	pub fn lib(&self) -> &Arc<StrisoVirtualLib> {
		&self.0.lib
	}

	fn h(&self) -> MutexGuard<'_, Option<Arc<Native>>> {
		self.0.b.lock().unwrap_or_else(|e| e.into_inner())
	}

	/// A call on the board, or `none` when it is disposed.
	fn with<T>(&self, none: T, f: impl FnOnce(&crate::bindings::Fns, *mut c_void) -> T) -> T {
		let h = self.h();
		match h.as_ref() {
			None => none,
			Some(n) => f(&self.0.lib.f, n.b),
		}
	}

	pub fn disposed(&self) -> bool {
		self.h().is_none()
	}

	/// The board held for a native caller (see [`BoardHold`]); None once disposed.
	pub fn hold(&self) -> Option<BoardHold> {
		self.h().as_ref().map(|n| BoardHold(n.clone()))
	}

	/// Ends the board for every handle now: their calls answer as a board off the bus would. The
	/// native board (its real-time thread with it) is destroyed now, or when the last
	/// [`BoardHold`] goes. Idempotent.
	pub fn dispose(&self) {
		let n = self.h().take();
		self.0.realtime.store(false, Ordering::Relaxed);
		drop(n); // (outside the lock: no handle's call is on it, and none can start)
	}

	pub fn firmware_version(&self) -> String {
		self.0.lib.firmware_version()
	}

	// --- time and audio ------------------------------------------------------------------------------

	/// Runs `frames` of virtual time; the USB audio (interleaved stereo, the board's samples / 2^31).
	/// An error while the board runs in real time ([`VirtualBoard::start_realtime`]: stop it first).
	pub fn render(&self, frames: usize) -> Result<Vec<f32>, String> {
		let mut out = vec![0f32; frames * 2];
		let mut done = 0;
		while done < frames {
			let n = (frames - done).min(48000);
			let r = self.with(None, |f, b| {
				// SAFETY: out has room for n stereo frames from 2 * done
				Some(unsafe { (f.render)(b, out[2 * done..].as_mut_ptr(), n as i32) })
			});
			match r {
				None => return Err("the virtual board is disposed".into()),
				Some(SV_EBUSY) => return Err("the board runs in real time".into()),
				Some(r) if r < 0 => return Err(format!("sv_render: {r}")),
				_ => {}
			}
			done += n;
		}
		Ok(out)
	}

	/// The engine's mono output (before the effects and the volume) for `frames`.
	pub fn render_engine(&self, frames: usize) -> Result<Vec<f32>, String> {
		let mut out = vec![0f32; frames];
		let r = self.with(None, |f, b| {
			// SAFETY: out has room for frames mono samples; the other taps are not asked for
			Some(unsafe { (f.render_taps)(b, frames as i32, std::ptr::null_mut(), out.as_mut_ptr(), std::ptr::null_mut()) })
		});
		match r {
			None => Err("the virtual board is disposed".into()),
			Some(r) if r < 0 => Err(format!("sv_render_taps: {r}")),
			_ => Ok(out),
		}
	}

	pub fn advance_ms(&self, ms: i32) -> Result<(), String> {
		// SAFETY: a plain call on a valid board
		match self.with(None, |f, b| Some(unsafe { (f.advance_ms)(b, ms) })) {
			None => Err("the virtual board is disposed".into()),
			Some(SV_EBUSY) => Err("the board runs in real time".into()),
			Some(r) if r < 0 => Err(format!("sv_advance_ms: {r}")),
			_ => Ok(()),
		}
	}

	pub fn time_frames(&self) -> u64 {
		// SAFETY: a plain call on a valid board
		self.with(0, |f, b| unsafe { (f.time_frames)(b) })
	}

	/// A library thread runs the board with the wall clock; its audio collects for
	/// [`VirtualBoard::read_audio`] (`fifo_frames` 0: 1 s).
	pub fn start_realtime(&self, fifo_frames: i32) {
		// SAFETY: a plain call on a valid board
		self.with((), |f, b| unsafe {
			(f.realtime_start)(b, fifo_frames);
		});
		self.0.realtime.store(true, Ordering::Relaxed);
	}

	pub fn stop_realtime(&self) {
		// SAFETY: a plain call on a valid board
		self.with((), |f, b| unsafe {
			(f.realtime_stop)(b);
		});
		self.0.realtime.store(false, Ordering::Relaxed);
	}

	pub fn realtime(&self) -> bool {
		self.0.realtime.load(Ordering::Relaxed)
	}

	/// Up to `max_frames` (at most 48000) of the real-time audio (interleaved stereo).
	pub fn read_audio(&self, max_frames: usize) -> Vec<f32> {
		let max = max_frames.min(48000);
		let mut out = vec![0f32; 2 * max];
		// SAFETY: out has room for max stereo frames
		let n = self.with(0, |f, b| unsafe { (f.read_audio)(b, out.as_mut_ptr(), max as i32) });
		out.truncate(2 * n.max(0) as usize);
		out
	}

	// --- USB ------------------------------------------------------------------------------------------

	pub fn usb_state(&self) -> i32 {
		// SAFETY: a plain call on a valid board
		self.with(SV_USB_DETACHED, |f, b| unsafe { (f.usb_state)(b) })
	}

	pub fn attached(&self) -> bool {
		self.usb_state() == SV_USB_ATTACHED
	}

	pub fn in_bootloader(&self) -> bool {
		self.usb_state() == SV_USB_BOOTLOADER
	}

	pub fn usb_generation(&self) -> u32 {
		// SAFETY: a plain call on a valid board
		self.with(0, |f, b| unsafe { (f.usb_generation)(b) })
	}

	/// Bytes to the board's console from `from`, in pieces of 64 KB; sv_console_write takes a piece
	/// whole or not at all (0: its buffer cannot hold it now). Returns how far it got (bytes.len():
	/// all of it; less: the piece there was not taken, write the rest later), -1 when the board is
	/// not attached.
	pub fn console_write(&self, bytes: &[u8], from: usize) -> isize {
		write_pieces(
			bytes,
			from,
			|off, n| {
				// SAFETY: bytes[off..off + n] is in range (write_pieces' contract)
				self.with(-2, |f, b| unsafe { (f.console_write)(b, bytes[off..].as_ptr(), n as i32) })
			},
			65536,
		)
	}

	/// The bytes of [`VirtualBoard::console_write`] the board has not taken yet: a host's write is
	/// done when this is 0 (the board takes them as its console reads; its flash erases hold the
	/// console). None when not attached.
	pub fn console_unsent(&self) -> Option<usize> {
		// SAFETY: a plain call on a valid board
		let n = self.with(-2, |f, b| unsafe { (f.console_unsent)(b) });
		usize::try_from(n).ok()
	}

	/// Drops the bytes the board has not taken yet, as a host cancels a transfer at its timeout;
	/// how many. None when not attached.
	pub fn console_cancel(&self) -> Option<usize> {
		// SAFETY: a plain call on a valid board
		let n = self.with(-2, |f, b| unsafe { (f.console_cancel)(b) });
		usize::try_from(n).ok()
	}

	/// What the board sent since the last read (empty when nothing, None when not attached).
	pub fn console_read(&self) -> Option<Vec<u8>> {
		let mut out = Vec::new();
		let mut buf = vec![0u8; 65536];
		loop {
			// SAFETY: buf has room for 65536 bytes
			let n = self.with(-2, |f, b| unsafe { (f.console_read)(b, buf.as_mut_ptr(), 65536) });
			if n < 0 {
				return if out.is_empty() { None } else { Some(out) };
			}
			if n == 0 {
				break;
			}
			out.extend_from_slice(&buf[..n as usize]);
			if n < 65536 {
				break;
			}
		}
		Some(out)
	}

	/// USB-MIDI packets (4 bytes each: cable/CIN, then the message) into the board's USB MIDI in, as
	/// a host sends them, from `from`, in pieces of 64 KB; sv_midi_write takes a piece whole or not
	/// at all (0: the host's buffer cannot hold it now, the board has not read it yet). Returns how
	/// far it got (packets.len(): all of it), -1 when the board is not attached. (The app's MIDI
	/// inputs call sv_midi_write from the driver's thread; this is the same input for tests.)
	pub fn midi_write_from(&self, packets: &[u8], from: usize) -> isize {
		write_pieces(
			packets,
			from,
			|off, n| {
				// SAFETY: packets[off..off + n] is in range (write_pieces' contract)
				self.with(-2, |f, b| unsafe { (f.midi_write)(b, packets[off..].as_ptr(), n as i32) })
			},
			65536,
		)
	}

	/// [`VirtualBoard::midi_write_from`] at once: true when every packet was taken (false: not
	/// attached, or the host's buffer was full: [`VirtualBoard::midi_write_all`] waits for it).
	pub fn midi_write(&self, packets: &[u8]) -> bool {
		self.midi_write_from(packets, 0) == packets.len() as isize
	}

	/// Every packet, a piece the board can't take now written again as it reads them (write_all, as
	/// the console's writes): nothing dropped. Ok(false): the board is not attached; no progress for
	/// `stall` is an error. The board must be running (start_realtime, or rendered meanwhile).
	pub async fn midi_write_all(&self, rt: &Rt, packets: &[u8], stall: Duration, retry: Duration) -> Result<bool, String> {
		write_all(rt, |from| self.midi_write_from(packets, from), packets.len(), stall, retry).await
	}

	/// Universal MIDI Packets (32-bit words, whole packets) into the board's MIDI 2.0 input
	/// (sv_ump_write): MIDI 2.0 channel voice messages play the synth in their resolution. Returns
	/// the words taken (n), or < 0 (SV_EBUSY: its queue is full, SV_ENODEV: not attached).
	pub fn ump_write(&self, words: &[u32]) -> i32 {
		assert!(words.len() * 4 <= 65536, "at most 16384 words at a time");
		// SAFETY: words lives for the call
		self.with(-2, |f, b| unsafe { (f.ump_write)(b, words.as_ptr(), words.len() as i32) })
	}

	/// The board's USB MIDI out: 4-byte USB-MIDI packets.
	pub fn midi_read(&self) -> Vec<u8> {
		let mut buf = vec![0u8; 65536];
		// SAFETY: buf has room for 65536 bytes
		let n = self.with(-2, |f, b| unsafe { (f.midi_read)(b, buf.as_mut_ptr(), 65536) });
		buf.truncate(n.max(0) as usize);
		buf
	}

	// --- injection --------------------------------------------------------------------------------------

	/// A key message as the key scanner sends it (the firmware's key_scanner: `{ID_DIS, button,
	/// pres, velo, x, y}`), into the firmware's message queue as the scanner's would go:
	/// - `id`: the button, 0..67 (the key layout's ids, StcG);
	/// - `pres`: the pressure, 8191 = 1.0 (a hard press goes past it: the synth gets it all, the
	///   stream saturates); 0 releases the key;
	/// - `velo`: the pressure's rate of change, in the same steps (a strike is large and positive);
	/// - `x`, `y`: where on the key the press is, across and along it, signed, 8191 = 1.0.
	///
	/// The board runs it at its next step: in real time ([`VirtualBoard::start_realtime`]) at once,
	/// else in the next [`VirtualBoard::render`] or [`VirtualBoard::advance_ms`].
	pub fn inject_key(&self, id: i32, pres: i32, velo: i32, x: i32, y: i32) {
		self.inject_key_from(Src::Dis, id, pres, velo, x, y);
	}

	/// [`VirtualBoard::inject_key`] from another source than the key scanner (`src`).
	pub fn inject_key_from(&self, src: Src, id: i32, pres: i32, velo: i32, x: i32, y: i32) {
		// SAFETY: a plain call on a valid board
		self.with((), |f, b| unsafe {
			(f.inject_key)(b, src as i32, id, pres, velo, x, y);
		});
	}

	/// An aux control (IDC_*: 0 portamento, 1 octave up, 2 octave down, 3 settings, 11 pedal...).
	pub fn inject_control(&self, id: i32, value: i32) {
		// SAFETY: a plain call on a valid board
		self.with((), |f, b| unsafe {
			(f.inject_control)(b, id, value);
		});
	}

	/// The motion sensor's raw reading: gyro x y z, accel x y z (+-2 g, +-500 dps full scale).
	pub fn inject_motion(&self, raw: [i16; 6]) {
		// SAFETY: raw is 6 values, as the call reads
		self.with((), |f, b| unsafe {
			(f.inject_motion)(b, raw.as_ptr());
		});
	}

	/// Engine-level controls, bypassing the keys: voice `v`'s note, pres, vpres, but_x, but_y, or
	/// with v = -1 the 8 globals (acc_abs, acc_x, acc_y, acc_z, rot_x, rot_y, rot_z, pedal).
	pub fn set_engine_controls(&self, v: i32, values: &[f32]) {
		let mut p = [0f32; 8];
		for (d, s) in p.iter_mut().zip(values) {
			*d = *s;
		}
		// SAFETY: p holds 8 values, the most the call reads
		self.with((), |f, b| unsafe {
			(f.set_engine_controls)(b, v, p.as_ptr());
		});
	}

	/// synth_select_voice(n) between blocks (the console's voice command does the same).
	pub fn select_voice(&self, n: i32) -> bool {
		// SAFETY: a plain call on a valid board
		self.with(-2, |f, b| unsafe { (f.select_voice)(b, n) }) == 0
	}

	// --- state ------------------------------------------------------------------------------------------

	pub fn leds(&self) -> VirtualLeds {
		let mut l = SvLeds::default();
		// SAFETY: l is an sv_leds
		self.with((), |f, b| unsafe {
			(f.get_leds)(b, &mut l);
		});
		VirtualLeds { rgb: l.rgb, pwm: l.pwm, updown: l.updown, led1: l.led1 != 0 }
	}

	pub fn state(&self) -> VirtualState {
		let mut s = SvState { size: std::mem::size_of::<SvState>() as u32, ..Default::default() };
		// SAFETY: s is an sv_state with its size set
		self.with((), |f, b| unsafe {
			(f.get_state)(b, &mut s);
		});
		VirtualState {
			usb: s.usb,
			voice: s.voice,
			voices: s.voices,
			midi_mode: s.midi_mode,
			resets: s.resets,
			blocks: s.blocks,
			to_block: s.to_block,
			underruns: s.underruns,
			streaming: s.streaming != 0,
			volume: s.volume,
			controls: s.controls.to_vec(),
			globals: s.globals,
		}
	}

	/// The config area as the board has it (keep it to boot a board with the same settings).
	pub fn flash(&self) -> Vec<u8> {
		let mut buf = vec![0u8; SV_FLASH_SIZE];
		// SAFETY: buf has room for SV_FLASH_SIZE bytes
		let n = self.with(0, |f, b| unsafe { (f.get_flash)(b, buf.as_mut_ptr(), SV_FLASH_SIZE as i32) });
		buf.truncate(n.max(0) as usize);
		buf
	}

	/// The bootloader's update drive (a directory) while [`VirtualBoard::in_bootloader`], else None.
	pub fn drive_path(&self) -> Option<String> {
		let mut buf = vec![0 as c_char; 4096];
		// SAFETY: buf has room for 4096 chars
		let n = self.with(0, |f, b| unsafe { (f.drive_path)(b, buf.as_mut_ptr(), 4096) });
		if n <= 0 {
			return None;
		}
		// SAFETY: the library wrote a NUL-terminated path into buf
		Some(unsafe { cstr(buf.as_ptr()) })
	}

	pub fn test_hook(&self, what: i32, arg: i32) -> i32 {
		// SAFETY: a plain call on a valid board
		self.with(-2, |f, b| unsafe { (f.test)(b, what, arg) })
	}
}
