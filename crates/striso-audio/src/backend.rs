//! What the "Through PC" engine needs from the native audio library, as plain Rust: device lists,
//! the wanted state, the status. [`crate::native::NativeAudioBackend`] is striso_audio loaded at run
//! time; [`crate::fake::FakeAudioBackend`] is a scriptable one for tests. Every call returns at once:
//! the native side opens and closes devices on its own thread.
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

/// How a device is connected (SA_TRANSPORT_*).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AudioTransport {
	#[default]
	Unknown,
	Usb,
	Bluetooth,
	Builtin,
	Hdmi,
	Virtual,
	Thunderbolt,
	Pci,
}

impl AudioTransport {
	pub fn of(v: i32) -> Self {
		match v {
			1 => Self::Usb,
			2 => Self::Bluetooth,
			3 => Self::Builtin,
			4 => Self::Hdmi,
			5 => Self::Virtual,
			6 => Self::Thunderbolt,
			7 => Self::Pci,
			_ => Self::Unknown,
		}
	}
}

/// One input or output device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
	pub name: String,
	/// Stable across reboots and renames: the WASAPI endpoint id (Windows), the device UID (macOS);
	/// the name where the system has none.
	pub id: String,
	pub transport: AudioTransport,
	/// Windows: the device's minimum and default period in frames (0: unknown).
	pub dev_min: i64,
	pub dev_default: i64,
	pub is_default: bool,
	/// Identified as the Striso by its USB VID/PID (where the system tells).
	pub is_striso: bool,
	/// 16, 24, 32 (integer), -32 (float) or 0 (unknown); inputs only.
	pub native_bits: i64,
	pub native_rate: i64,
	pub native_channels: i64,
}

static BT_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)bluetooth|airpods|\bbt\b|hands-free|a2dp").expect("regex"));
static BT_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)BTHENUM|BTHLEDevice|BTHLE[#\\]").expect("regex"));

impl AudioDevice {
	/// A device by its name (its id the name), the rest unknown.
	pub fn new(name: impl Into<String>) -> Self {
		let name = name.into();
		Self {
			id: name.clone(),
			name,
			transport: AudioTransport::Unknown,
			dev_min: 0,
			dev_default: 0,
			is_default: false,
			is_striso: false,
			native_bits: 0,
			native_rate: 0,
			native_channels: 0,
		}
	}

	pub fn with_id(mut self, id: impl Into<String>) -> Self {
		self.id = id.into();
		self
	}

	pub fn default_device(mut self) -> Self {
		self.is_default = true;
		self
	}

	pub fn striso(mut self) -> Self {
		self.is_striso = true;
		self
	}

	pub fn with_transport(mut self, t: AudioTransport) -> Self {
		self.transport = t;
		self
	}

	/// Bluetooth adds 200-300 ms: by the system's word (Windows: the endpoint's device under
	/// BTHENUM, BTHLEDevice or BTHHFENUM; macOS: its transport type), or by the name where it says
	/// nothing.
	pub fn is_bluetooth(&self) -> bool {
		self.transport == AudioTransport::Bluetooth
			|| (self.transport == AudioTransport::Unknown && BT_NAME.is_match(&self.name))
			|| BT_ID.is_match(&self.id)
	}
}

impl fmt::Display for AudioDevice {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"AudioDevice({}{}{})",
			self.name,
			if self.is_default { ", default" } else { "" },
			if self.is_striso { ", Striso" } else { "" }
		)
	}
}

/// The wanted state of the native side (sa_configure).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AudioConfig {
	pub run: bool,
	/// Exact input name ('' would mean: the native side looks for the Striso itself).
	pub input: String,
	/// Exact output name, '' for the system default.
	pub output: String,
	pub period: i64,
	/// Play the input to the output (Through PC); false: input only (meters, recording).
	pub monitor: bool,
	/// Windows: try the input in exclusive mode first.
	pub exclusive: bool,
	/// Windows: try the output in exclusive mode first (other programs cannot play to it meanwhile).
	pub exclusive_output: bool,
	/// The output alone, no input: it plays silence (measurements of the output).
	pub output_only: bool,
}

impl Default for AudioConfig {
	fn default() -> Self {
		Self {
			run: false,
			input: String::new(),
			output: String::new(),
			period: 128,
			monitor: false,
			exclusive: true,
			exclusive_output: false,
			output_only: false,
		}
	}
}

impl AudioConfig {
	/// Everything closed.
	pub fn off() -> Self {
		Self::default()
	}

	/// Running, the rest the defaults (a struct update fills in the rest).
	pub fn run() -> Self {
		Self { run: true, ..Self::default() }
	}
}

impl fmt::Display for AudioConfig {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"AudioConfig({}, in \"{}\", out \"{}\", {}, {}{}{}{})",
			if self.run { "run" } else { "off" },
			self.input,
			if self.output.is_empty() { "default" } else { &self.output },
			self.period,
			if self.monitor { "monitor" } else { "input only" },
			if self.exclusive { ", exclusive input" } else { "" },
			if self.exclusive_output { ", exclusive output" } else { "" },
			if self.output_only { ", output only" } else { "" }
		)
	}
}

/// Device states (SA_DEV_*).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DevState {
	#[default]
	Closed,
	Running,
	Lost,
	Failed,
}

impl DevState {
	pub fn of(v: i32) -> Self {
		match v {
			0 => Self::Closed,
			1 => Self::Running,
			2 => Self::Lost,
			_ => Self::Failed,
		}
	}
}

/// Recording states (SA_REC_*).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RecState {
	#[default]
	Idle,
	On,
	Stopped,
}

impl RecState {
	pub fn of(v: i32) -> Self {
		match v {
			0 => Self::Idle,
			1 => Self::On,
			_ => Self::Stopped,
		}
	}
}

/// Error codes (SA_ERR_*).
pub struct AudioErr;

impl AudioErr {
	pub const OK: i64 = 0;
	pub const NO_CONTEXT: i64 = -1;
	pub const NOT_FOUND: i64 = -2;
	pub const OPEN_CAPTURE: i64 = -3;
	pub const OPEN_PLAYBACK: i64 = -4;
	pub const PERMISSION: i64 = -5;
	pub const LOST: i64 = -6;
	pub const FILE: i64 = -7;
	pub const FILE_FULL: i64 = -8;
	pub const NOT_RUNNING: i64 = -9;
	pub const BAD_ARG: i64 = -10;
	pub const NOT_INITIALISED: i64 = -11;

	pub fn text(e: i64) -> String {
		match e {
			Self::OK => "ok".into(),
			Self::NO_CONTEXT => "the audio system did not start".into(),
			Self::NOT_FOUND => "not found".into(),
			Self::OPEN_CAPTURE => "the input would not open".into(),
			Self::OPEN_PLAYBACK => "the output would not open".into(),
			Self::PERMISSION => "audio input is not allowed".into(),
			Self::LOST => "the device went away".into(),
			Self::FILE => "the file could not be written".into(),
			Self::FILE_FULL => "the file reached its 4 GB limit".into(),
			Self::NOT_RUNNING => "the input is not running".into(),
			Self::BAD_ARG => "bad argument".into(),
			Self::NOT_INITIALISED => "not initialised".into(),
			_ => format!("error {e}"),
		}
	}
}

/// macOS audio input permission (SA_MIC_*).
pub struct Mic;

impl Mic {
	pub const NA: i64 = -1;
	pub const UNDETERMINED: i64 = 0;
	pub const RESTRICTED: i64 = 1;
	pub const DENIED: i64 = 2;
	pub const AUTHORIZED: i64 = 3;
}

/// A status' `playback_excl_result` when another program holds the output (ioquay.h's
/// IOQ_EXCL_BUSY, which striso_audio passes on).
pub const EXCL_BUSY: i64 = -1003;

/// A snapshot of sa_status.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioStatus {
	pub initialised: bool,
	pub config_gen: i64,
	pub devices_gen: i64,
	pub capture: DevState,
	pub capture_error: i64,
	pub capture_result: i64,
	pub capture_rate: i64,
	pub capture_channels: i64,
	pub capture_period: i64,
	pub capture_bits: i64,
	pub capture_callbacks: i64,
	pub capture_exclusive: bool,
	pub playback: DevState,
	pub playback_exclusive: bool,
	pub playback_error: i64,
	pub playback_result: i64,
	pub playback_rate: i64,
	pub playback_period: i64,
	pub playback_periods: i64,
	pub playback_callbacks: i64,
	pub level_l: f64,
	pub level_r: f64,
	pub level_out: f64,
	pub gain: f64,
	pub latency_ms: f64,
	pub ring_ms: f64,
	pub target_ms: f64,
	pub drift_ppm: f64,
	pub underruns: i64,
	pub overruns: i64,
	pub resyncs: i64,
	pub streaming: bool,
	pub record: RecState,
	pub record_error: i64,
	pub record_bits: i64,
	pub record_frames: i64,
	pub record_dropped: i64,
	pub mic_permission: i64,

	// device-reported buffers and latencies, the breakdown, dropouts by cause, timing
	pub capture_buffer: i64,
	pub capture_dev_min: i64,
	pub capture_dev_default: i64,
	pub capture_stream_latency: i64,
	pub capture_excl_result: i64,
	pub playback_buffer: i64,
	pub playback_dev_min: i64,
	pub playback_dev_default: i64,
	pub playback_stream_latency: i64,
	pub playback_excl_result: i64,
	pub playback_transport: AudioTransport,
	pub in_ms: f64,
	pub out_ms: f64,
	pub margin_ms: f64,
	pub in_late: i64,
	pub out_late: i64,
	pub out_glitches: i64,
	pub servo_limits: i64,
	pub retargets: i64,
	pub events_lost: i64,
	pub cap_nominal_us: i64,
	pub cap_max_gap_us: i64,
	pub cap_recent_gap_us: i64,
	pub cap_burst: i64,
	pub cap_burst_max: i64,
	pub play_nominal_us: i64,
	pub play_max_gap_us: i64,
	pub play_recent_gap_us: i64,
	pub play_burst: i64,
	pub play_burst_max: i64,

	/// The library's clock (us since it started): the events' times are on it.
	pub now_us: i64,
	pub event_seq: i64,

	/// RtFlags of the device threads and the control thread.
	pub rt_capture: i64,
	pub rt_playback: i64,
	pub rt_control: i64,
	pub timer_1ms: bool,
	pub power_throttling_off: bool,

	// measurements (NativeAudioBackend::probe)
	/// Input buffers the system flagged as discontinuous (WASAPI): input-side glitches.
	pub cap_discontinuities: i64,
	/// Silence guard on: output samples that were not 0 (each was forced to 0).
	pub silence_violations: i64,
	pub probe_lost: i64,
	pub probe_on: bool,
	pub silence_guard: bool,
	/// While probing: CPU time of the device threads, and the time inside this library's callbacks
	/// (us, wrap at 2^32).
	pub cpu_capture_us: i64,
	pub cpu_playback_us: i64,
	pub busy_capture_us: i64,
	pub busy_playback_us: i64,
	/// The output reports where it plays (Windows IAudioClock; Core Audio presentation times).
	pub playback_clock: bool,
	/// The output volume the library applies: an exclusive output's system volume (Windows applies
	/// it to a shared output only), 0 muted; 1 otherwise.
	pub playback_volume: f64,
}

impl Default for AudioStatus {
	fn default() -> Self {
		Self {
			initialised: false,
			config_gen: 0,
			devices_gen: 0,
			capture: DevState::Closed,
			capture_error: 0,
			capture_result: 0,
			capture_rate: 0,
			capture_channels: 0,
			capture_period: 0,
			capture_bits: 0,
			capture_callbacks: 0,
			capture_exclusive: false,
			playback: DevState::Closed,
			playback_exclusive: false,
			playback_error: 0,
			playback_result: 0,
			playback_rate: 0,
			playback_period: 0,
			playback_periods: 0,
			playback_callbacks: 0,
			level_l: 0.0,
			level_r: 0.0,
			level_out: 0.0,
			gain: 0.0,
			latency_ms: 0.0,
			ring_ms: 0.0,
			target_ms: 0.0,
			drift_ppm: 0.0,
			underruns: 0,
			overruns: 0,
			resyncs: 0,
			streaming: false,
			record: RecState::Idle,
			record_error: 0,
			record_bits: 0,
			record_frames: 0,
			record_dropped: 0,
			mic_permission: Mic::NA,
			capture_buffer: 0,
			capture_dev_min: 0,
			capture_dev_default: 0,
			capture_stream_latency: 0,
			capture_excl_result: 0,
			playback_buffer: 0,
			playback_dev_min: 0,
			playback_dev_default: 0,
			playback_stream_latency: 0,
			playback_excl_result: 0,
			playback_transport: AudioTransport::Unknown,
			in_ms: 0.0,
			out_ms: 0.0,
			margin_ms: 0.0,
			in_late: 0,
			out_late: 0,
			out_glitches: 0,
			servo_limits: 0,
			retargets: 0,
			events_lost: 0,
			cap_nominal_us: 0,
			cap_max_gap_us: 0,
			cap_recent_gap_us: 0,
			cap_burst: 0,
			cap_burst_max: 0,
			play_nominal_us: 0,
			play_max_gap_us: 0,
			play_recent_gap_us: 0,
			play_burst: 0,
			play_burst_max: 0,
			now_us: 0,
			event_seq: 0,
			rt_capture: 0,
			rt_playback: 0,
			rt_control: 0,
			timer_1ms: false,
			power_throttling_off: false,
			cap_discontinuities: 0,
			silence_violations: 0,
			probe_lost: 0,
			probe_on: false,
			silence_guard: false,
			cpu_capture_us: 0,
			cpu_playback_us: 0,
			busy_capture_us: 0,
			busy_playback_us: 0,
			playback_clock: false,
			playback_volume: 1.0,
		}
	}
}

impl AudioStatus {
	/// Nothing open (the status before the library ran).
	pub fn idle() -> Self {
		Self::default()
	}

	/// Dropouts the listener hears: the ring empty, the output device late beyond its buffer,
	/// input dropped on a full ring, cut-backs after a stall.
	pub fn dropouts(&self) -> i64 {
		self.underruns + self.out_glitches + self.overruns + self.resyncs
	}
}

/// sa_status.rt_* flags.
pub struct RtFlags;

impl RtFlags {
	pub const MMCSS: i64 = 1;
	pub const CRITICAL: i64 = 2;
	pub const TIME_CRITICAL: i64 = 4;
	pub const HAL: i64 = 8;

	pub fn text(f: i64) -> String {
		if f == 0 {
			return "normal priority".into();
		}
		let mut parts = Vec::new();
		if f & Self::HAL != 0 {
			parts.push("Core Audio real-time IO thread".to_string());
		}
		if f & Self::MMCSS != 0 {
			parts.push(format!("MMCSS Pro Audio{}", if f & Self::CRITICAL != 0 { " (critical)" } else { "" }));
		}
		if f & Self::TIME_CRITICAL != 0 {
			parts.push("time critical".into());
		}
		parts.join(", ")
	}
}

/// SA_EV_*
pub struct Ev;

impl Ev {
	pub const IN_LATE: i64 = 1;
	pub const IN_OVERRUN: i64 = 2;
	pub const RING_EMPTY: i64 = 3;
	pub const OUT_LATE: i64 = 4;
	pub const RESYNC: i64 = 5;
	pub const SERVO_LIMIT: i64 = 6;
	pub const TARGET: i64 = 7;
	pub const STREAM: i64 = 8;
	pub const OPEN: i64 = 9;
	pub const RT: i64 = 10;
}

/// One entry of the native event log, with its cause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioEvent {
	pub seq: i64,
	pub kind: i64,
	/// Microseconds on the library's clock (AudioStatus::now_us).
	pub t_us: i64,
	pub a: i64,
	pub b: i64,
	pub c: i64,
}

fn ms(us: i64) -> String {
	format!("{:.1}", us as f64 / 1000.0)
}

impl AudioEvent {
	pub fn new(seq: i64, kind: i64, t_us: i64, a: i64, b: i64, c: i64) -> Self {
		Self { seq, kind, t_us, a, b, c }
	}

	/// What the listener hears as a dropout.
	pub fn is_dropout(&self) -> bool {
		self.kind == Ev::RING_EMPTY || self.kind == Ev::IN_OVERRUN || self.kind == Ev::RESYNC || (self.kind == Ev::OUT_LATE && self.c != 0)
	}

	/// Which side caused a dropout: the input (late, or dropped on a full ring) or the output
	/// (late, or took more than the ring held).
	pub fn input_side(&self) -> bool {
		self.kind == Ev::IN_OVERRUN || (self.kind == Ev::RING_EMPTY && self.c != 0)
	}

	/// For the log: "dropout: ring empty (input late, its last block 4.2 ms ago)".
	pub fn text(&self) -> String {
		let (a, b, c) = (self.a, self.b, self.c);
		match self.kind {
			Ev::IN_LATE => format!("input late: {} ms between blocks (typical {} ms), {c} frames left in the ring", ms(a), ms(b)),
			Ev::IN_OVERRUN => format!("dropout: ring full, {a} input frames dropped"),
			Ev::RING_EMPTY => {
				if c != 0 {
					format!("dropout: ring empty (input late, its last block {} ms ago), {a} frames short", ms(b))
				} else {
					format!("dropout: ring empty (output took more than the ring held, the input on time), {a} frames short")
				}
			}
			Ev::OUT_LATE => {
				if c != 0 {
					format!(
						"dropout: output late, {} ms between wake-ups (typical {} ms): more than the device buffer bridges",
						ms(a),
						ms(b)
					)
				} else {
					format!("output late: {} ms between wake-ups (typical {} ms), within the device buffer", ms(a), ms(b))
				}
			}
			Ev::RESYNC => format!("dropout: the ring was too full after a stall, {a} frames cut"),
			Ev::SERVO_LIMIT => format!(
				"drift servo at its limit ({}{a} ppm; the ring {} frames {} its target)",
				if a > 0 { "+" } else { "" },
				b.abs(),
				if b >= 0 { "over" } else { "under" }
			),
			Ev::TARGET => format!("ring target {}: {b} -> {a} frames", if c != 0 { "tighter" } else { "looser" }),
			Ev::STREAM => format!("playing: ring target {a} frames"),
			Ev::OPEN => format!(
				"{} open: {b} frames per wake-up{}",
				if a != 0 { "input" } else { "output" },
				if c != 0 { ", exclusive" } else { ", shared" }
			),
			Ev::RT => format!("{} thread: {}", if a != 0 { "input" } else { "output" }, RtFlags::text(b)),
			_ => format!("event {} ({a}, {b}, {c})", self.kind),
		}
	}
}

/// What ThroughPc needs of the native library (or of a fake). Methods take `&self`: an
/// implementation keeps its own state (the native side, or a fake's `RefCell`).
pub trait AudioBackend {
	/// "striso_audio 1, miniaudio 0.11.25" (for the log).
	fn description(&self) -> String;

	/// Starts the native side (no device is opened). False when the audio system did not start.
	fn init(&self) -> bool;
	fn shutdown(&self);

	/// Asks for a fresh device list; status().devices_gen goes up when it is there.
	fn request_devices(&self);
	fn devices(&self, capture: bool) -> Vec<AudioDevice>;

	/// Returns the generation status().config_gen reaches once applied.
	fn configure(&self, c: &AudioConfig) -> i64;
	fn set_gain(&self, linear: f64);
	fn record_start(&self, path: &str);
	fn record_stop(&self);
	fn status(&self) -> AudioStatus;

	/// The native event log after `after_seq`, oldest first.
	fn events(&self, after_seq: i64) -> Vec<AudioEvent>;

	/// The user's Documents folder, or None.
	fn documents_dir(&self) -> Option<String>;

	/// macOS: the audio input permission prompt.
	fn request_mic(&self);

	/// The output's own source for the output alone (sa_set_source): an sa_source_fn and its user
	/// pointer as addresses, 0 and 0 to detach ([`AudioBackend::clear_source`]). Returns 0 once the
	/// output callback is no longer in the previous source; [`SA_ERR_BUSY`] when the callback was
	/// still inside it after 500 ms (the previous source detached, the new one not set).
	///
	/// # Safety
	/// `fn_addr` is an `sa_source_fn` (or 0) and `user` a pointer it takes, both valid until a later
	/// call has returned 0: the output's thread calls the function with the pointer until then.
	unsafe fn set_source(&self, fn_addr: usize, user: usize) -> i32;

	/// No source: [`AudioBackend::set_source`] of nothing.
	fn clear_source(&self) -> i32 {
		// SAFETY: 0 and 0 are no source
		unsafe { self.set_source(0, 0) }
	}
}

/// striso_audio.h's SA_ERR_BUSY: [`AudioBackend::set_source`] found the output callback still in
/// the previous source.
pub const SA_ERR_BUSY: i32 = -12;

/// A callback with a value (the log's line, the prefs to store, a sink's packets).
pub type Callback<T> = Box<dyn Fn(&T)>;
