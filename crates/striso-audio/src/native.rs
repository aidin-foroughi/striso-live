//! striso_audio (native/striso_audio) loaded at run time. Thin: every function returns at once
//! (the library's own control thread opens the devices), so the calls run on the caller's thread.
//! Names follow striso_audio.h.
use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::backend::{AudioBackend, AudioConfig, AudioDevice, AudioEvent, AudioStatus, AudioTransport, DevState, RecState};
use crate::source::{Kept, OutputSource};

const API_VERSION: i32 = 4;

/// sa_device
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SaDevice {
	pub name: [u8; 256],
	pub id: [u8; 256],
	pub is_default: i32,
	pub is_striso: i32,
	pub native_bits: i32,
	pub native_rate: i32,
	pub native_channels: i32,
	pub transport: i32,
	pub dev_min: i32,
	pub dev_default: i32,
}

/// sa_event
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SaEvent {
	pub seq: u32,
	pub kind: i32,
	pub t_lo: u32,
	pub t_hi: u32,
	pub a: i32,
	pub b: i32,
	pub c: i32,
}

/// sa_status
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SaStatus {
	pub api_version: i32,
	pub initialised: i32,
	pub backend: i32,
	pub config_gen: u32,
	pub devices_gen: u32,
	pub now_lo: u32,
	pub now_hi: u32,
	pub event_seq: u32,
	pub events_lost: u32,

	pub capture_state: i32,
	pub capture_error: i32,
	pub capture_result: i32,
	pub capture_rate: i32,
	pub capture_channels: i32,
	pub capture_period: i32,
	pub capture_buffer: i32,
	pub capture_exclusive: i32,
	pub capture_excl_result: i32,
	pub capture_bits: i32,
	pub capture_dev_min: i32,
	pub capture_dev_default: i32,
	pub capture_stream_latency: i32,
	pub capture_callbacks: u32,
	pub cap_nominal_us: u32,
	pub cap_max_gap_us: u32,
	pub cap_recent_gap_us: u32,
	pub cap_burst: u32,
	pub cap_burst_max: u32,
	pub cap_discontinuities: u32,
	pub rt_capture: i32,
	pub mic_permission: i32,

	pub playback_state: i32,
	pub playback_error: i32,
	pub playback_result: i32,
	pub playback_rate: i32,
	pub playback_period: i32,
	pub playback_periods: i32,
	pub playback_buffer: i32,
	pub playback_exclusive: i32,
	pub playback_excl_result: i32,
	pub playback_dev_min: i32,
	pub playback_dev_default: i32,
	pub playback_stream_latency: i32,
	pub playback_transport: i32,
	pub playback_clock: i32,
	pub playback_volume: f32,
	pub playback_callbacks: u32,
	pub play_nominal_us: u32,
	pub play_max_gap_us: u32,
	pub play_recent_gap_us: u32,
	pub play_burst: u32,
	pub play_burst_max: u32,
	pub rt_playback: i32,

	pub level_l: f32,
	pub level_r: f32,
	pub level_out: f32,
	pub gain: f32,
	pub streaming: i32,
	pub latency_ms: f32,
	pub in_ms: f32,
	pub ring_ms: f32,
	pub out_ms: f32,
	pub target_ms: f32,
	pub margin_ms: f32,
	pub drift_ppm: f32,

	pub underruns: u32,
	pub overruns: u32,
	pub resyncs: u32,
	pub in_late: u32,
	pub out_late: u32,
	pub out_glitches: u32,
	pub servo_limits: u32,
	pub retargets: u32,

	pub record_state: i32,
	pub record_error: i32,
	pub record_bits: i32,
	pub record_frames: u32,
	pub record_dropped: u32,

	pub rt_control: i32,
	pub timer_1ms: i32,
	pub power_throttling_off: i32,

	pub probe_on: i32,
	pub probe_lost: u32,
	pub silence_guard: i32,
	pub silence_violations: u32,
	pub cpu_capture_us: u32,
	pub cpu_playback_us: u32,
	pub busy_capture_us: u32,
	pub busy_playback_us: u32,
}

/// sa_mark: a timing mark of a device callback (see striso_audio.h).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SaMark {
	pub kind: i32,
	pub n: i32,
	pub session: i32,
	pub flags: i32,
	pub frame: i64,
	pub t_us: i64,
	pub dev_pos: i64,
	pub dev_us: i64,
	pub busy_us: i32,
	pub pad: i32,
}

/// The directory of this executable.
fn exe_dir() -> Option<PathBuf> {
	std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))
}

/// Where to look for the library: `explicit`, STRISO_AUDIO_LIB, next to the executable (Windows,
/// Linux), the app bundle's Frameworks (macOS), a development build in the repository.
pub fn striso_audio_candidates(explicit: Option<&str>) -> Vec<String> {
	let mut out = Vec::new();
	if let Some(e) = explicit {
		out.push(e.to_string());
	}
	if let Ok(env) = std::env::var("STRISO_AUDIO_LIB")
		&& !env.is_empty()
	{
		out.push(env);
	}
	let exe = exe_dir();
	let at = |name: &str| exe.as_ref().map(|d| d.join(name).to_string_lossy().into_owned());
	if cfg!(windows) {
		out.extend(at("striso_audio.dll"));
		out.push("striso_audio.dll".into());
	} else if cfg!(target_os = "macos") {
		if let Some(contents) = exe.as_ref().and_then(|d| d.parent()) {
			out.push(contents.join("Frameworks/libstriso_audio.dylib").to_string_lossy().into_owned());
		}
		out.extend(at("libstriso_audio.dylib"));
		out.push("native/striso_audio/build/macos/libstriso_audio.dylib".into());
	} else {
		out.extend(at("libstriso_audio.so"));
		out.extend(at("lib/libstriso_audio.so"));
		out.push("libstriso_audio.so".into());
	}
	out
}

/// A NUL-terminated byte array as text (lossy UTF-8).
pub(crate) fn c_str(a: &[u8]) -> String {
	let end = a.iter().position(|&b| b == 0).unwrap_or(a.len());
	String::from_utf8_lossy(&a[..end]).into_owned()
}

/// A string for C (an interior NUL cuts it there).
pub(crate) fn c_string(s: &str) -> CString {
	let cut = s.split('\0').next().unwrap_or("");
	CString::new(cut).unwrap_or_default()
}

macro_rules! sym {
	($lib:expr, $name:literal) => {
		// SAFETY: the symbol is looked up by its C name and given the C prototype of striso_audio.h
		// (or ioquay_midi.h); the library stays loaded as long as the StrisoAudioLib that holds it
		*unsafe { $lib.get(concat!($name, "\0").as_bytes()) }.map_err(|e| format!("{}: {e}", $name))?
	};
}

/// The loaded library and its functions (the C prototypes of striso_audio.h).
pub struct StrisoAudioLib {
	pub path: String,
	lib: libloading::Library,
	pub api_version: unsafe extern "C" fn() -> i32,
	pub miniaudio_version: unsafe extern "C" fn() -> *const c_char,
	pub sizeof_status: unsafe extern "C" fn() -> i32,
	pub sizeof_device: unsafe extern "C" fn() -> i32,
	pub sizeof_event: unsafe extern "C" fn() -> i32,
	pub sizeof_mark: unsafe extern "C" fn() -> i32,
	pub clock_us: unsafe extern "C" fn() -> i64,
	pub probe: unsafe extern "C" fn(i32),
	pub probe_audio: unsafe extern "C" fn(i32, *mut f32, i32, *mut i64, *mut i32) -> i32,
	pub probe_marks: unsafe extern "C" fn(*mut SaMark, i32) -> i32,
	pub silence_guard: unsafe extern "C" fn(i32),
	pub output_busy: unsafe extern "C" fn(*const c_char) -> i32,
	pub get_events: unsafe extern "C" fn(u32, *mut SaEvent, i32) -> i32,
	pub init: unsafe extern "C" fn(i32) -> i32,
	pub shutdown: unsafe extern "C" fn(),
	pub enumerate: unsafe extern "C" fn(),
	pub device_count: unsafe extern "C" fn(i32) -> i32,
	pub device_get: unsafe extern "C" fn(i32, i32, *mut SaDevice) -> i32,
	pub configure: unsafe extern "C" fn(i32, *const c_char, *const c_char, i32, i32, i32) -> u32,
	pub set_gain: unsafe extern "C" fn(f32),
	pub record_start: unsafe extern "C" fn(*const c_char),
	pub record_stop: unsafe extern "C" fn(),
	pub get_status: unsafe extern "C" fn(*mut SaStatus),
	pub documents_dir: unsafe extern "C" fn(*mut c_char, i32) -> i32,
	pub request_mic: unsafe extern "C" fn(),
	/// sa_set_source: 0, or SA_ERR_BUSY (the output callback still in the previous source).
	pub set_source: unsafe extern "C" fn(*mut c_void, *mut c_void) -> i32,
}

/// Tests: the test build of the library (striso_audio_testing: striso_audio_test.h), what the tests
/// drive and the self-test. The library the app ships has none of it (StrisoAudioLib::testing is
/// Err).
pub struct StrisoAudioTesting<'a> {
	_lib: &'a StrisoAudioLib,
	late_buffers: unsafe extern "C" fn(i32, i32, i32),
	output_volume: unsafe extern "C" fn(f32),
	input: unsafe extern "C" fn(f32, f32),
	selftest: unsafe extern "C" fn(*const c_char, *mut c_char, i32) -> i32,
}

impl StrisoAudioLib {
	fn open(path: &str) -> Result<Self, String> {
		// SAFETY: loading a library runs its initialisers; striso_audio's are plain C (no side
		// effects but its statics)
		let lib = unsafe { libloading::Library::new(path) }.map_err(|e| e.to_string())?;
		Ok(Self {
			path: path.to_string(),
			api_version: sym!(lib, "sa_api_version"),
			miniaudio_version: sym!(lib, "sa_miniaudio_version"),
			sizeof_status: sym!(lib, "sa_sizeof_status"),
			sizeof_device: sym!(lib, "sa_sizeof_device"),
			sizeof_event: sym!(lib, "sa_sizeof_event"),
			sizeof_mark: sym!(lib, "sa_sizeof_mark"),
			clock_us: sym!(lib, "sa_clock_us"),
			probe: sym!(lib, "sa_probe"),
			probe_audio: sym!(lib, "sa_probe_audio"),
			probe_marks: sym!(lib, "sa_probe_marks"),
			silence_guard: sym!(lib, "sa_silence_guard"),
			output_busy: sym!(lib, "sa_output_busy"),
			get_events: sym!(lib, "sa_get_events"),
			init: sym!(lib, "sa_init"),
			shutdown: sym!(lib, "sa_shutdown"),
			enumerate: sym!(lib, "sa_enumerate"),
			device_count: sym!(lib, "sa_device_count"),
			device_get: sym!(lib, "sa_device_get"),
			configure: sym!(lib, "sa_configure"),
			set_gain: sym!(lib, "sa_set_gain"),
			record_start: sym!(lib, "sa_record_start"),
			record_stop: sym!(lib, "sa_record_stop"),
			get_status: sym!(lib, "sa_get_status"),
			documents_dir: sym!(lib, "sa_documents_dir"),
			request_mic: sym!(lib, "sa_request_mic"),
			set_source: sym!(lib, "sa_set_source"),
			lib,
		})
	}

	/// Opens the first library that loads and matches this binding; Err with what was tried.
	pub fn load(explicit: Option<&str>) -> Result<Self, String> {
		let mut tried = Vec::new();
		for p in striso_audio_candidates(explicit) {
			if (p.contains(std::path::MAIN_SEPARATOR) || p.contains('/')) && !Path::new(&p).exists() {
				tried.push(format!("{p} (missing)"));
				continue;
			}
			match Self::open(&p) {
				Ok(l) => {
					// SAFETY: plain C getters of the library
					let (v, ss, sd, se, sm) =
						unsafe { ((l.api_version)(), (l.sizeof_status)(), (l.sizeof_device)(), (l.sizeof_event)(), (l.sizeof_mark)()) };
					let want = (size_of::<SaStatus>(), size_of::<SaDevice>(), size_of::<SaEvent>(), size_of::<SaMark>());
					if v != API_VERSION || (ss as usize, sd as usize, se as usize, sm as usize) != want {
						tried.push(format!(
							"{p} (api {v}, status {ss} bytes, device {sd} bytes, event {se} bytes, mark {sm} bytes; this app expects api {API_VERSION}, {} {} {} {})",
							want.0, want.1, want.2, want.3
						));
						continue;
					}
					return Ok(l);
				}
				Err(e) => tried.push(format!("{p} ({e})")),
			}
		}
		Err(format!("striso_audio could not be loaded: {}", tried.join("; ")))
	}

	/// The library itself (the MIDI binding and the tests look symbols up in it).
	pub fn library(&self) -> &libloading::Library {
		&self.lib
	}

	/// The version of miniaudio inside.
	pub fn miniaudio(&self) -> String {
		// SAFETY: a static NUL-terminated string of the library
		unsafe { CStr::from_ptr((self.miniaudio_version)()) }.to_string_lossy().into_owned()
	}

	/// What the tests drive: Err (naming what is missing) for the library the app ships.
	pub fn testing(&self) -> Result<StrisoAudioTesting<'_>, String> {
		let lib = &self.lib;
		let t = || -> Result<StrisoAudioTesting<'_>, String> {
			Ok(StrisoAudioTesting {
				_lib: self,
				late_buffers: sym!(lib, "sa_test_late_buffers"),
				output_volume: sym!(lib, "sa_test_output_volume"),
				input: sym!(lib, "sa_test_input"),
				selftest: sym!(lib, "sa_selftest"),
			})
		};
		t().map_err(|e| format!("{e} (the library's test build, striso_audio_testing, has it)"))
	}
}

impl StrisoAudioTesting<'_> {
	/// Runs the native self-test (null backend; no real device). Returns (failures, report).
	pub fn run_selftest(&self, dir: &str) -> (i32, String) {
		let d = c_string(dir);
		let mut buf = vec![0u8; 65536];
		// SAFETY: dir is NUL-terminated; the report buffer is as large as said
		let n = unsafe { (self.selftest)(d.as_ptr(), buf.as_mut_ptr().cast(), buf.len() as i32) };
		(n, c_str(&buf))
	}

	/// The null backend: every every_n-th buffer of the input (and with output, of the output)
	/// late_us late, the whole buffer (sa_test_late_buffers); 0 off.
	pub fn late_buffers(&self, late_us: i32, every_n: i32, output: bool) {
		// SAFETY: a plain C call
		unsafe { (self.late_buffers)(late_us, every_n, output as i32) }
	}

	/// The null backend: an output asked exclusive plays as an exclusive one whose system volume
	/// is `volume` (sa_test_output_volume); negative: off.
	pub fn output_volume(&self, volume: f64) {
		// SAFETY: a plain C call
		unsafe { (self.output_volume)(volume as f32) }
	}

	/// The null backend: the input a sine of hz at amplitude (sa_test_input); hz 0: silence.
	pub fn input(&self, hz: f32, amplitude: f32) {
		// SAFETY: a plain C call
		unsafe { (self.input)(hz, amplitude) }
	}
}

/// SA_BACKEND_*
pub const BACKEND_SYSTEM: i32 = 0;
pub const BACKEND_NULL: i32 = 1;

/// SA_MARK_*
pub struct MarkKind;

impl MarkKind {
	pub const CAP_PACKET: i64 = 1;
	pub const CAP_CALLBACK: i64 = 2;
	pub const PLAY_CALLBACK: i64 = 3;
}

/// A timing mark of a device callback (sa_mark): see striso_audio.h. Times on
/// [`NativeAudioBackend::clock_us`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeMark {
	pub kind: i64,
	pub n: i64,
	pub session: i64,
	pub flags: i64,
	pub frame: i64,
	pub t_us: i64,
	pub dev_pos: i64,
	pub dev_us: i64,
	pub busy_us: i64,
}

/// A tap's audio since the last read: stereo interleaved, its first device frame and session.
#[derive(Clone, Debug)]
pub struct ProbeAudio {
	pub samples: Vec<f32>,
	pub first_frame: i64,
	pub session: i64,
}

pub struct NativeAudioBackend {
	l: Rc<StrisoAudioLib>,
	pub backend: i32,
	inited: Cell<bool>,
	/// the sources given to sa_set_source, while the output may call them
	source: RefCell<Kept<dyn OutputSource>>,
}

impl NativeAudioBackend {
	pub fn new(l: Rc<StrisoAudioLib>, backend: i32) -> Self {
		Self { l, backend, inited: Cell::new(false), source: RefCell::default() }
	}

	/// The library next to the app, or the reason it did not load.
	pub fn try_load(explicit: Option<&str>, backend: i32) -> Result<Self, String> {
		StrisoAudioLib::load(explicit).map(|l| Self::new(Rc::new(l), backend))
	}

	pub fn path(&self) -> &str {
		&self.l.path
	}

	/// The library this backend runs on (for the MIDI binding and the virtual board's source).
	pub fn library(&self) -> &Rc<StrisoAudioLib> {
		&self.l
	}

	// ---- measurements (the bench, never the app) ----

	/// The library's clock (us): QueryPerformanceCounter on Windows, mach_absolute_time on macOS.
	pub fn clock_us(&self) -> i64 {
		// SAFETY: a plain C call
		unsafe { (self.l.clock_us)() }
	}

	/// Timing marks and the taps (input as it arrives, output before its gain, output as the
	/// device gets it).
	pub fn probe(&self, on: bool) {
		// SAFETY: a plain C call
		unsafe { (self.l.probe)(on as i32) }
	}

	/// Every output sample forced to 0 and any that was not counted (status().silence_violations).
	pub fn silence_guard(&self, on: bool) {
		// SAFETY: a plain C call
		unsafe { (self.l.silence_guard)(on as i32) }
	}

	/// Windows: other programs' active sessions on `output` ('' default): 0 none, -1 unknown.
	pub fn output_busy(&self, output: &str) -> i32 {
		let o = c_string(output);
		// SAFETY: a NUL-terminated string
		unsafe { (self.l.output_busy)(o.as_ptr()) }
	}

	/// All of tap `which` (0 input, 1 output before the gain, 2 the device's) since the last read.
	/// None when there is nothing.
	pub fn probe_audio(&self, which: i32) -> Option<ProbeAudio> {
		const TAP_MAX: usize = 16384;
		let mut tap = vec![0f32; TAP_MAX * 2];
		let mut out = Vec::new();
		let mut first: Option<i64> = None;
		let mut session = 0i64;
		for _ in 0..64 {
			let (mut f, mut s) = (0i64, 0i32);
			// SAFETY: the buffer holds TAP_MAX stereo frames; f and s are written by the call
			let n = unsafe { (self.l.probe_audio)(which, tap.as_mut_ptr(), TAP_MAX as i32, &mut f, &mut s) };
			if n <= 0 {
				break;
			}
			first.get_or_insert(f);
			session = s as i64;
			out.extend_from_slice(&tap[..n as usize * 2]);
			if (n as usize) < TAP_MAX {
				break;
			}
		}
		first.map(|first_frame| ProbeAudio { samples: out, first_frame, session })
	}

	/// The timing marks since the last read.
	pub fn probe_marks(&self) -> Vec<ProbeMark> {
		const MARK_MAX: usize = 4096;
		let mut buf = vec![SaMark::default(); MARK_MAX];
		let mut out = Vec::new();
		for _ in 0..64 {
			// SAFETY: the buffer holds MARK_MAX marks
			let n = unsafe { (self.l.probe_marks)(buf.as_mut_ptr(), MARK_MAX as i32) };
			for m in &buf[..n.max(0) as usize] {
				out.push(ProbeMark {
					kind: m.kind as i64,
					n: m.n as i64,
					session: m.session as i64,
					flags: m.flags as i64,
					frame: m.frame,
					t_us: m.t_us,
					dev_pos: m.dev_pos,
					dev_us: m.dev_us,
					busy_us: m.busy_us as i64,
				});
			}
			if (n as usize) < MARK_MAX {
				break;
			}
		}
		out
	}
}

fn status_of(s: &SaStatus) -> AudioStatus {
	AudioStatus {
		initialised: s.initialised != 0,
		config_gen: s.config_gen as i64,
		devices_gen: s.devices_gen as i64,
		capture: DevState::of(s.capture_state),
		capture_error: s.capture_error as i64,
		capture_result: s.capture_result as i64,
		capture_rate: s.capture_rate as i64,
		capture_channels: s.capture_channels as i64,
		capture_period: s.capture_period as i64,
		capture_bits: s.capture_bits as i64,
		capture_callbacks: s.capture_callbacks as i64,
		capture_exclusive: s.capture_exclusive != 0,
		playback: DevState::of(s.playback_state),
		playback_error: s.playback_error as i64,
		playback_result: s.playback_result as i64,
		playback_rate: s.playback_rate as i64,
		playback_period: s.playback_period as i64,
		playback_periods: s.playback_periods as i64,
		playback_callbacks: s.playback_callbacks as i64,
		playback_exclusive: s.playback_exclusive != 0,
		level_l: s.level_l as f64,
		level_r: s.level_r as f64,
		level_out: s.level_out as f64,
		gain: s.gain as f64,
		latency_ms: s.latency_ms as f64,
		ring_ms: s.ring_ms as f64,
		target_ms: s.target_ms as f64,
		drift_ppm: s.drift_ppm as f64,
		underruns: s.underruns as i64,
		overruns: s.overruns as i64,
		resyncs: s.resyncs as i64,
		streaming: s.streaming != 0,
		record: RecState::of(s.record_state),
		record_error: s.record_error as i64,
		record_bits: s.record_bits as i64,
		record_frames: s.record_frames as i64,
		record_dropped: s.record_dropped as i64,
		mic_permission: s.mic_permission as i64,
		capture_buffer: s.capture_buffer as i64,
		capture_dev_min: s.capture_dev_min as i64,
		capture_dev_default: s.capture_dev_default as i64,
		capture_stream_latency: s.capture_stream_latency as i64,
		capture_excl_result: s.capture_excl_result as i64,
		playback_buffer: s.playback_buffer as i64,
		playback_dev_min: s.playback_dev_min as i64,
		playback_dev_default: s.playback_dev_default as i64,
		playback_stream_latency: s.playback_stream_latency as i64,
		playback_excl_result: s.playback_excl_result as i64,
		playback_transport: AudioTransport::of(s.playback_transport),
		in_ms: s.in_ms as f64,
		out_ms: s.out_ms as f64,
		margin_ms: s.margin_ms as f64,
		in_late: s.in_late as i64,
		out_late: s.out_late as i64,
		out_glitches: s.out_glitches as i64,
		servo_limits: s.servo_limits as i64,
		retargets: s.retargets as i64,
		events_lost: s.events_lost as i64,
		cap_nominal_us: s.cap_nominal_us as i64,
		cap_max_gap_us: s.cap_max_gap_us as i64,
		cap_recent_gap_us: s.cap_recent_gap_us as i64,
		cap_burst: s.cap_burst as i64,
		cap_burst_max: s.cap_burst_max as i64,
		play_nominal_us: s.play_nominal_us as i64,
		play_max_gap_us: s.play_max_gap_us as i64,
		play_recent_gap_us: s.play_recent_gap_us as i64,
		play_burst: s.play_burst as i64,
		play_burst_max: s.play_burst_max as i64,
		now_us: ((s.now_hi as i64) << 32) + s.now_lo as i64,
		event_seq: s.event_seq as i64,
		rt_capture: s.rt_capture as i64,
		rt_playback: s.rt_playback as i64,
		rt_control: s.rt_control as i64,
		timer_1ms: s.timer_1ms != 0,
		power_throttling_off: s.power_throttling_off != 0,
		cap_discontinuities: s.cap_discontinuities as i64,
		silence_violations: s.silence_violations as i64,
		probe_lost: s.probe_lost as i64,
		probe_on: s.probe_on != 0,
		silence_guard: s.silence_guard != 0,
		cpu_capture_us: s.cpu_capture_us as i64,
		cpu_playback_us: s.cpu_playback_us as i64,
		busy_capture_us: s.busy_capture_us as i64,
		busy_playback_us: s.busy_playback_us as i64,
		playback_clock: s.playback_clock != 0,
		playback_volume: s.playback_volume as f64,
	}
}

impl AudioBackend for NativeAudioBackend {
	fn description(&self) -> String {
		// SAFETY: a plain C call
		let v = unsafe { (self.l.api_version)() };
		format!("striso_audio {v}, miniaudio {} ({})", self.l.miniaudio(), self.l.path)
	}

	fn init(&self) -> bool {
		if self.inited.get() {
			return true;
		}
		// SAFETY: a plain C call
		self.inited.set(unsafe { (self.l.init)(self.backend) } == 0);
		self.inited.get()
	}

	fn shutdown(&self) {
		if !self.inited.get() {
			return;
		}
		// SAFETY: a plain C call
		unsafe { (self.l.shutdown)() };
		self.inited.set(false);
		// the output's thread has ended: the source is detached at once (sa_shutdown leaves it set)
		self.set_source(None);
	}

	fn request_devices(&self) {
		// SAFETY: a plain C call
		unsafe { (self.l.enumerate)() }
	}

	fn devices(&self, capture: bool) -> Vec<AudioDevice> {
		let c = capture as i32;
		// SAFETY: a plain C call
		let n = unsafe { (self.l.device_count)(c) };
		let mut out = Vec::new();
		for i in 0..n {
			// SAFETY: SaDevice is plain data; zero is a valid value of it
			let mut d: SaDevice = unsafe { std::mem::zeroed() };
			// SAFETY: d is a whole sa_device
			if unsafe { (self.l.device_get)(c, i, &mut d) } != 0 {
				continue;
			}
			out.push(AudioDevice {
				name: c_str(&d.name),
				id: c_str(&d.id),
				transport: AudioTransport::of(d.transport),
				dev_min: d.dev_min as i64,
				dev_default: d.dev_default as i64,
				is_default: d.is_default != 0,
				is_striso: d.is_striso != 0,
				native_bits: d.native_bits as i64,
				native_rate: d.native_rate as i64,
				native_channels: d.native_channels as i64,
			});
		}
		out
	}

	fn configure(&self, c: &AudioConfig) -> i64 {
		let i = c_string(&c.input);
		let o = c_string(&c.output);
		let excl = (c.exclusive as i32) | ((c.exclusive_output as i32) << 1) | ((c.output_only as i32) << 2);
		// SAFETY: NUL-terminated strings, kept alive over the call
		unsafe { (self.l.configure)(c.run as i32, i.as_ptr(), o.as_ptr(), c.period as i32, c.monitor as i32, excl) as i64 }
	}

	fn set_gain(&self, linear: f64) {
		// SAFETY: a plain C call
		unsafe { (self.l.set_gain)(linear as f32) }
	}

	fn record_start(&self, path: &str) {
		let p = c_string(path);
		// SAFETY: a NUL-terminated UTF-8 path
		unsafe { (self.l.record_start)(p.as_ptr()) }
	}

	fn record_stop(&self) {
		// SAFETY: a plain C call
		unsafe { (self.l.record_stop)() }
	}

	fn status(&self) -> AudioStatus {
		let mut s = SaStatus::default();
		// SAFETY: s is a whole sa_status (its size checked at load)
		unsafe { (self.l.get_status)(&mut s) };
		status_of(&s)
	}

	fn events(&self, after_seq: i64) -> Vec<AudioEvent> {
		const EV_MAX: usize = 128;
		let mut buf = [SaEvent::default(); EV_MAX];
		let mut out = Vec::new();
		let mut after = after_seq as u32;
		for _ in 0..8 {
			// SAFETY: the buffer holds EV_MAX events
			let n = unsafe { (self.l.get_events)(after, buf.as_mut_ptr(), EV_MAX as i32) };
			for e in &buf[..n.max(0) as usize] {
				out.push(AudioEvent::new(
					e.seq as i64,
					e.kind as i64,
					((e.t_hi as i64) << 32) + e.t_lo as i64,
					e.a as i64,
					e.b as i64,
					e.c as i64,
				));
				after = e.seq;
			}
			if (n as usize) < EV_MAX {
				break;
			}
		}
		out
	}

	fn documents_dir(&self) -> Option<String> {
		let mut buf = vec![0u8; 4096];
		// SAFETY: the buffer is as large as said
		let n = unsafe { (self.l.documents_dir)(buf.as_mut_ptr().cast(), buf.len() as i32) };
		if n > 0 { Some(String::from_utf8_lossy(&buf[..n as usize]).into_owned()) } else { None }
	}

	fn request_mic(&self) {
		// SAFETY: a plain C call
		unsafe { (self.l.request_mic)() }
	}

	fn set_source(&self, src: Option<Rc<dyn OutputSource>>) -> i32 {
		let (f, user) = src.as_ref().map_or((0, 0), |s| s.source());
		// SAFETY: an sa_source_fn and its pointer (OutputSource's promise) or none, kept valid (in
		// self.source) until a later call has returned with the callback out of them
		let r = unsafe { (self.l.set_source)(f as *mut c_void, user as *mut c_void) };
		self.source.borrow_mut().after(src, r == 0);
		r
	}
}
