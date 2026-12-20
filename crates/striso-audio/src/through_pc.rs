//! "Through PC": the Striso's USB audio input played through the computer, and recorded to WAV.
//! A state machine over an AudioBackend, ticked about 20 times a second: it finds the Striso's
//! input, asks the native side for the wanted state, reads the status (levels, latency,
//! dropouts), and comes back by itself after an unplug or a restart of the board. No audio passes
//! through Rust.
//!
//! The buffer is Auto by default (auto_buffer.rs): safe at first, tighter while it plays cleanly,
//! one step back at a dropout, remembered per output. Every dropout the native side reports comes
//! with its cause and time (the event log) and is counted by side: the board (its own counters,
//! polled over the console by the app), the input (late, or dropped on a full ring), the output.
//!
//! [`ThroughPc`] is a handle (cheap to clone) over the state machine, [`ThroughCore`]: what the
//! machine says to the world (listeners, the log, the prefs to store, a warning) goes out after
//! each call, never while the state is borrowed, so a listener may call back in.
use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::rc::{Rc, Weak};
use std::time::Duration;

use chrono::{Local, TimeDelta};
use serde_json::{Map, Value, json};
use striso_proto::rt::{Rt, Signal, Subscription, Task};

use crate::auto_buffer::{AutoBuffer, AutoMemory, AutoTiming, BoardBuffer, Time};
use crate::backend::{
	AudioBackend, AudioConfig, AudioDevice, AudioErr, AudioEvent, AudioStatus, AudioTransport, DevState, Ev, Mic, RecState, SA_ERR_BUSY,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThroughState {
	/// No audio library, or the audio system did not start.
	Unavailable,
	/// Neither Through PC nor a recording is on.
	Off,
	/// Looking for the Striso's input (not seen since this started).
	Searching,
	/// The board is on USB but shows no audio input: its firmware predates USB audio.
	NoUsbAudio,
	/// The input was there and is gone (unplugged, the board restarting), or the chosen one is not
	/// connected: waiting for it.
	Missing,
	/// macOS is asking the user about audio input.
	Permission,
	/// macOS does not allow audio input for the app.
	Denied,
	/// Asked the native side; not open yet.
	Starting,
	/// The input is open (and, with Through PC on, playing to the output).
	Running,
	/// The input is there but would not open; retried.
	Failed,
}

/// What the audio engine is for (the app's session decides; docs/architecture.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AudioRoute {
	/// Nothing: no device open, no timer.
	Off,
	/// The Striso's USB audio input: Through PC (to the output when on) and Record.
	Input,
	/// The output alone, playing the attached native source (the virtual Striso).
	Source,
}

impl AudioRoute {
	pub fn name(self) -> &'static str {
		match self {
			Self::Off => "off",
			Self::Input => "input",
			Self::Source => "source",
		}
	}
}

/// The persisted choices.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioPrefs {
	pub through: bool,
	/// Exact input name; None: the Striso, found by itself.
	pub input: Option<String>,
	/// Exact output name; None: the system default.
	pub output: Option<String>,
	/// Frames per device period, or [`AudioPrefs::AUTO`] (0).
	pub period: i64,
	pub gain_db: f64,
	/// Windows: the input in exclusive mode first (lower latency, the device's own 24 bit).
	pub exclusive: bool,
	/// Windows, an opt-in: the output in exclusive mode when it is wired (not Bluetooth), falling
	/// back to shared when another program holds it. Off (the default): always shared.
	pub exclusive_output: bool,
	/// The one-time note on exclusive output (it takes the output from other programs; Striso Live
	/// applies the system volume itself) was shown.
	pub exclusive_output_noted: bool,
	/// What Auto learned, per output (AutoMemory as JSON, by [`ThroughCore::output_key`]), and for
	/// the board's own buffer ([`BoardBuffer::MEMORY_KEY`]).
	pub auto_memory: HashMap<String, AutoMemory>,
	/// The board's USB audio ring target (Stct, frames), or [`AudioPrefs::AUTO`].
	pub board_buffer: i64,
}

impl Default for AudioPrefs {
	fn default() -> Self {
		Self {
			through: false,
			input: None,
			output: None,
			period: Self::AUTO,
			gain_db: -6.0,
			exclusive: true,
			exclusive_output: false,
			exclusive_output_noted: false,
			auto_memory: HashMap::new(),
			board_buffer: Self::AUTO,
		}
	}
}

impl AudioPrefs {
	/// Their key in the app's settings file (striso_proto::app_home).
	pub const STORE_KEY: &str = "audio";
	pub const BOARD_BUFFERS: [i64; 4] = [72, 96, 120, 144];
	pub const AUTO: i64 = 0;
	pub const PERIODS: [i64; 4] = [64, 128, 256, 512];
	pub const MIN_DB: f64 = -40.0;
	pub const MAX_DB: f64 = 6.0;

	/// The settings' version: 2 made Auto and exclusive output the defaults; 3 turned exclusive
	/// input back on once (it had been switched off, leaving the input shared: 7 ms bursts and a
	/// ring sized for them, about 6 ms more latency); 4 made the output shared (exclusive output,
	/// the default until then, bypassed the Windows volume and overdrove a user's speakers),
	/// exclusive an opt-in.
	pub const VERSION: i64 = 4;

	fn version_of(j: &Map<String, Value>) -> i64 {
		j.get("v").and_then(Value::as_f64).map_or(1, |v| v as i64)
	}

	/// The note for the log when [`AudioPrefs::from_json`] repaired `j` (exclusive input back on,
	/// the output shared), else None.
	pub fn repair_note(j: &Value) -> Option<String> {
		let j = j.as_object()?;
		let v = Self::version_of(j);
		let mut notes = Vec::new();
		if v < 3 && j.get("exclusive") == Some(&Value::Bool(false)) {
			notes.push("exclusive input was off; turned back on once (the shared input added about 6 ms)");
		}
		if v < 4 && j.get("exclusiveOutput") != Some(&Value::Bool(false)) {
			notes.push("the output is shared now (exclusive output was the default; it is an opt-in from now on)");
		}
		if notes.is_empty() { None } else { Some(format!("audio settings: {}", notes.join("; "))) }
	}

	pub fn is_auto(&self) -> bool {
		self.period == Self::AUTO
	}

	pub fn to_json(&self) -> Value {
		let mut m = Map::new();
		m.insert("v".into(), json!(Self::VERSION));
		m.insert("through".into(), json!(self.through));
		if let Some(i) = &self.input {
			m.insert("input".into(), json!(i));
		}
		if let Some(o) = &self.output {
			m.insert("output".into(), json!(o));
		}
		m.insert("period".into(), json!(self.period));
		m.insert("gainDb".into(), json!(self.gain_db));
		m.insert("exclusive".into(), json!(self.exclusive));
		m.insert("exclusiveOutput".into(), json!(self.exclusive_output));
		if self.exclusive_output_noted {
			m.insert("exclusiveOutputNoted".into(), json!(true));
		}
		if !self.auto_memory.is_empty() {
			let mut keys: Vec<&String> = self.auto_memory.keys().collect();
			keys.sort();
			let a: Map<String, Value> = keys.into_iter().map(|k| (k.clone(), self.auto_memory[k].to_json())).collect();
			m.insert("auto".into(), Value::Object(a));
		}
		m.insert("boardBuffer".into(), json!(self.board_buffer));
		Value::Object(m)
	}

	pub fn from_json(j: &Value) -> AudioPrefs {
		let Some(j) = j.as_object() else { return AudioPrefs::default() };
		let v = Self::version_of(j);
		let p = j.get("period").and_then(Value::as_f64).map_or(Self::AUTO, |p| p as i64);
		let g = j.get("gainDb").and_then(Value::as_f64).unwrap_or(-6.0);
		let mut mem = HashMap::new();
		if let Some(a) = j.get("auto").and_then(Value::as_object) {
			for (k, e) in a {
				mem.insert(k.clone(), AutoMemory::from_json(e));
			}
		}
		let name = |k: &str| j.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
		AudioPrefs {
			through: j.get("through") == Some(&Value::Bool(true)),
			input: name("input"),
			output: name("output"),
			// settings from before Auto: Auto (the old fixed size dropped out; Auto finds the best)
			period: if v < 2 {
				Self::AUTO
			} else if p == Self::AUTO || Self::PERIODS.contains(&p) {
				p
			} else {
				Self::AUTO
			},
			gain_db: if g.is_finite() { g.clamp(Self::MIN_DB, Self::MAX_DB) } else { -6.0 },
			// before 3: on, whatever was stored (see repair_note); from 3 the choice stands
			exclusive: if v < 3 { true } else { j.get("exclusive") != Some(&Value::Bool(false)) },
			// before 4 exclusive was the default, so what was stored is no choice: shared
			// (repair_note); from 4 exclusive is what the user turned on
			exclusive_output: v >= 4 && j.get("exclusiveOutput") == Some(&Value::Bool(true)),
			exclusive_output_noted: j.get("exclusiveOutputNoted") == Some(&Value::Bool(true)),
			auto_memory: mem,
			board_buffer: match j.get("boardBuffer").and_then(Value::as_f64).map(|b| b as i64) {
				Some(b) if (49..=256).contains(&b) => b,
				_ => Self::AUTO,
			},
		}
	}
}

/// The board's own counters (console StcU), as the app parsed them; None fields: not reported.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardAudioStats {
	pub sent: Option<i64>,
	pub missed: Option<i64>,
	pub underruns: Option<i64>,
	pub overruns: Option<i64>,
	pub primes: Option<i64>,
	/// The host skipped a frame (a 1 ms gap); a packet was not ready at its frame.
	pub host_skipped: Option<i64>,
	pub not_ready: Option<i64>,
	/// The board's ring before each packet (frames): filtered level, and min..max since the last poll.
	pub ring_filtered: Option<f64>,
	pub ring_min: Option<i64>,
	pub ring_max: Option<i64>,
	pub ring_target: Option<i64>,
	pub streaming: Option<bool>,
}

impl BoardAudioStats {
	/// Dropouts on the board's side since the last poll: its ring ran dry, the host skipped a
	/// frame, a packet was not ready at its frame.
	pub fn drops(&self) -> i64 {
		self.underruns.unwrap_or(0) + self.host_skipped.unwrap_or(0) + self.not_ready.unwrap_or(0)
	}
}

/// The Striso's input among `inputs`: by USB VID/PID where the system says, else by name.
/// `chosen` (an exact name) overrides; None when that one is not there.
pub fn pick_input<'a>(inputs: &'a [AudioDevice], chosen: Option<&str>) -> Option<&'a AudioDevice> {
	if let Some(c) = chosen {
		return inputs.iter().find(|d| d.name == c);
	}
	inputs
		.iter()
		.find(|d| d.is_striso)
		.or_else(|| inputs.iter().find(|d| d.name.to_lowercase().contains("striso synth")))
		.or_else(|| inputs.iter().find(|d| d.name.to_lowercase().contains("striso")))
}

/// dB to the native gain (the bottom of the range is silence).
pub fn gain_of(db: f64) -> f64 {
	if db <= AudioPrefs::MIN_DB { 0.0 } else { 10f64.powf(db / 20.0) }
}

/// "Striso 2026-10-23 14.02.11.wav" (no colons: Windows).
pub fn recording_name(t: Time) -> String {
	format!("Striso {}.wav", t.format("%Y-%m-%d %H.%M.%S"))
}

/// Tone of the status line, for its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tone {
	Quiet,
	Ok,
	Busy,
	Problem,
}

/// Where a dropout happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DropSide {
	Board,
	Input,
	Output,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Dropout {
	pub at: Time,
	pub side: DropSide,
	pub why: String,
}

/// The one line a Bluetooth output gets (Setup › Audio, and under the header while it plays).
pub const BLUETOOTH_NOTICE: &str = "Bluetooth output adds ~200–300 ms; pick a wired output for playing";

/// The latency through the computer, by part (ms).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Breakdown {
	pub input: f64,
	pub ring: f64,
	pub output: f64,
	pub usb: f64,
	/// The USB part is the board's ring as it reported it (else its target, an estimate).
	pub usb_measured: bool,
}

impl Breakdown {
	pub fn total(&self) -> f64 {
		self.input + self.ring + self.output + self.usb
	}
}

/// What ThroughPc is made with.
pub struct ThroughPcOptions {
	pub backend: Option<Rc<dyn AudioBackend>>,
	pub prefs: AudioPrefs,
	pub board_on_usb: Option<Box<dyn Fn() -> bool>>,
	pub on_prefs: Option<crate::backend::Callback<AudioPrefs>>,
	pub log: Option<crate::backend::Callback<str>>,
	/// A warning for the user (a toast), as opposed to `log`.
	pub warn: Option<crate::backend::Callback<str>>,
	pub clock: Option<Box<dyn Fn() -> Time>>,
	/// The folder recordings go to (created when needed).
	pub recordings_dir: Option<Box<dyn Fn() -> String>>,
	pub tick_every: Duration,
	/// Windows semantics (exclusive mode) apply; false on macOS. None: this OS's.
	pub windows: Option<bool>,
	pub auto_timing: AutoTiming,
	pub route: AudioRoute,
	/// Where [`ThroughPc::start`]'s timer runs (None: no timer; the caller ticks).
	pub rt: Option<Rt>,
}

impl Default for ThroughPcOptions {
	fn default() -> Self {
		Self {
			backend: None,
			prefs: AudioPrefs::default(),
			board_on_usb: None,
			on_prefs: None,
			log: None,
			warn: None,
			clock: None,
			recordings_dir: None,
			tick_every: Duration::from_millis(50),
			windows: None,
			auto_timing: AutoTiming::default(),
			route: AudioRoute::Input,
			rt: None,
		}
	}
}

/// What the machine says to the world, sent after each call.
enum Effect {
	Notify,
	Levels,
	Log(String),
	Prefs(AudioPrefs),
	Warn(String),
}

/// The state machine. Read it through [`ThroughPc::core`]; change it through [`ThroughPc`].
pub struct ThroughCore {
	pub backend: Option<Rc<dyn AudioBackend>>,
	board_on_usb: Box<dyn Fn() -> bool>,
	now_fn: Box<dyn Fn() -> Time>,
	recordings_dir: Option<Box<dyn Fn() -> String>>,
	pub tick_every: Duration,
	/// Windows semantics (exclusive mode) apply; false on macOS.
	pub windows: bool,
	pub auto_buffer: AutoBuffer,
	pub board_buffer: BoardBuffer,
	/// The board has reported its ring target (Stct) since it was asked.
	pub board_target_known: bool,

	prefs: AudioPrefs,
	route: AudioRoute,
	pub state: ThroughState,
	pub message: String,
	pub tone: Tone,
	/// Output trouble while the input runs (None: none).
	pub output_note: Option<String>,
	/// A quiet remark about the output (shared because another program holds it; Bluetooth).
	pub output_hint: Option<String>,
	pub st: AudioStatus,
	pub inputs: Vec<AudioDevice>,
	pub outputs: Vec<AudioDevice>,

	// recording
	pub recording_path: Option<String>,
	pub last_recording: Option<String>,
	pub record_note: Option<String>,
	rec_wanted: bool,
	rec_seen_on: bool,
	rec_stopping: bool,
	rec_asked_at: Option<Time>,

	// dropouts
	pub dropouts: Vec<Dropout>,
	ev_seq: i64,
	/// Output-side dropouts so far: the only ones a larger output buffer can help (Auto's counter).
	out_drops: i64,
	pub board: Option<BoardAudioStats>,
	pub board_drops_total: i64,
	board_at: Option<Time>,
	summary_at: Option<Time>,

	inited: bool,
	init_failed: bool,
	disposed: bool,
	started: bool,
	watch_devices: bool,
	ever_ran: bool,
	have_devices: bool,
	dev_gen_seen: i64,
	gen_: i64,
	enum_pending: bool,
	enum_asked_at: Option<Time>,
	devices_at: Option<Time>,
	sent_at: Option<Time>,
	trouble_at: Option<Time>,
	board_since: Option<Time>,
	sent: AudioConfig,
	sent_gain: f64,
	want_resend: bool,
	last_logged: String,
	effects: Vec<Effect>,
}

/// MA_BUSY: another program holds the device.
const MA_BUSY: i64 = -17;
/// SA_EXCL_NO_VOLUME: the output's system volume could not be read (exclusive would bypass it).
const EXCL_NO_VOLUME: i64 = -1000;

/// The one-time warning, when exclusive output is turned on or first plays.
pub const EXCLUSIVE_OUTPUT_NOTE: &str = "Exclusive output: Striso Live has the output to itself (other programs cannot play to it) and applies the Windows volume itself. Check the level before you play loud.";

fn ms(d: i64) -> TimeDelta {
	TimeDelta::milliseconds(d)
}

impl ThroughCore {
	pub fn prefs(&self) -> &AudioPrefs {
		&self.prefs
	}

	pub fn route(&self) -> AudioRoute {
		self.route
	}

	pub fn now(&self) -> Time {
		(self.now_fn)()
	}

	pub fn available(&self) -> bool {
		self.backend.is_some() && !self.init_failed
	}

	pub fn recording(&self) -> bool {
		self.recording_path.is_some()
	}

	pub fn through(&self) -> bool {
		self.prefs.through
	}

	/// Seconds recorded so far.
	pub fn record_seconds(&self) -> f64 {
		self.st.record_frames as f64 / if self.st.capture_rate > 0 { self.st.capture_rate as f64 } else { 48000.0 }
	}

	/// The output plays: the input through it (Through PC), or the source.
	pub fn playing(&self) -> bool {
		self.state == ThroughState::Running
			&& self.st.playback == DevState::Running
			&& (self.route == AudioRoute::Source || self.prefs.through)
	}

	/// A device is open (or asked to be).
	pub fn devices_open(&self) -> bool {
		self.sent.run
	}

	/// Input peak 0..1 (both channels).
	pub fn level(&self) -> f64 {
		self.st.level_l.max(self.st.level_r)
	}

	/// The period in use: Auto's choice, or the manual one.
	pub fn period(&self) -> i64 {
		if self.prefs.is_auto() { self.auto_buffer.current } else { self.prefs.period }
	}

	fn log(&mut self, s: impl Into<String>) {
		self.effects.push(Effect::Log(s.into()));
	}

	fn notify(&mut self) {
		self.effects.push(Effect::Notify);
	}

	fn ping_levels(&mut self) {
		self.effects.push(Effect::Levels);
	}

	/// Something needs the tick: a route with work, a picker watching devices, a recording, or
	/// devices still to close.
	fn needs_ticks(&self) -> bool {
		self.wanted() || self.watch_devices || self.recording() || self.sent.run
	}

	fn wanted(&self) -> bool {
		match self.route {
			AudioRoute::Off => false,
			AudioRoute::Input => self.prefs.through || self.rec_wanted || self.recording(),
			AudioRoute::Source => true,
		}
	}

	fn ensure_init(&mut self) -> bool {
		let Some(b) = self.backend.clone() else { return false };
		if self.init_failed {
			return false;
		}
		if self.inited {
			return true;
		}
		self.inited = b.init();
		if !self.inited {
			self.init_failed = true;
			self.log(format!("audio: the audio system did not start ({})", b.description()));
			self.set_state(ThroughState::Unavailable, Some("The computer’s audio system did not start."));
			return false;
		}
		self.log(format!("audio: {}", b.description()));
		true
	}

	/// What the engine is for. Off closes every device (a recording ends) and lets the timer stop.
	pub fn set_route(&mut self, r: AudioRoute) {
		if r == self.route {
			return;
		}
		self.route = r;
		if r != AudioRoute::Input {
			self.rec_wanted = false;
			if self.recording() && !self.rec_stopping {
				self.rec_stopping = true;
				if let Some(b) = &self.backend {
					b.record_stop();
				}
			}
		}
		self.log(format!("audio: route {}", r.name()));
		self.notify();
		self.tick();
	}

	/// The native source the output plays in the source route (sa_set_source: `fn_addr` and its
	/// `user` pointer as addresses; 0, 0 detaches). Returns once the output callback has left the
	/// previous source, so its owner may go right after: a callback still inside it after the
	/// library's wait is waited for again, never left running in a source its owner frees. False
	/// when it cannot be set (no engine).
	///
	/// # Safety
	/// As [`AudioBackend::set_source`]: the function and its pointer valid until the source is
	/// cleared or set again.
	pub unsafe fn set_source(&mut self, fn_addr: usize, user: usize) -> bool {
		let Some(b) = self.backend.clone() else { return false };
		if !self.ensure_init() {
			return false;
		}
		loop {
			// SAFETY: the caller's promise
			match unsafe { b.set_source(fn_addr, user) } {
				SA_ERR_BUSY => self.log("audio: the output callback is still in the previous source after 500 ms: waiting for it"),
				r => return r == 0,
			}
		}
	}

	/// No source: [`ThroughCore::set_source`] of nothing.
	pub fn clear_source(&mut self) -> bool {
		// SAFETY: 0 and 0 are no source
		unsafe { self.set_source(0, 0) }
	}

	fn dispose(&mut self) {
		if self.disposed {
			return;
		}
		self.disposed = true;
		if let Some(b) = self.backend.clone()
			&& self.inited
		{
			if self.recording() {
				b.record_stop();
			}
			b.shutdown(); // finishes a recording's file, closes the devices
		}
		self.inited = false;
	}

	// ---------------------------------------------------------------------------------- choices

	fn set_prefs(&mut self, p: AudioPrefs) {
		if p == self.prefs {
			return;
		}
		self.prefs = p.clone();
		self.effects.push(Effect::Prefs(p));
		self.notify();
		self.tick();
	}

	pub fn set_through(&mut self, on: bool) {
		self.set_prefs(AudioPrefs { through: on, ..self.prefs.clone() });
	}

	pub fn set_input(&mut self, name: Option<String>) {
		self.set_prefs(AudioPrefs { input: name, ..self.prefs.clone() });
	}

	pub fn set_output(&mut self, name: Option<String>) {
		self.set_prefs(AudioPrefs { output: name, ..self.prefs.clone() });
	}

	/// Frames per period, or [`AudioPrefs::AUTO`].
	pub fn set_period(&mut self, frames: i64) {
		self.set_prefs(AudioPrefs { period: frames, ..self.prefs.clone() });
	}

	pub fn set_exclusive(&mut self, on: bool) {
		self.set_prefs(AudioPrefs { exclusive: on, ..self.prefs.clone() });
	}

	pub fn set_exclusive_output(&mut self, on: bool) {
		self.set_prefs(AudioPrefs { exclusive_output: on, ..self.prefs.clone() });
		if on {
			self.note_exclusive_output();
		}
	}

	fn note_exclusive_output(&mut self) {
		if self.prefs.exclusive_output_noted {
			return;
		}
		self.set_prefs(AudioPrefs { exclusive_output_noted: true, ..self.prefs.clone() });
		self.log("audio: the exclusive output note shown once");
		self.effects.push(Effect::Warn(EXCLUSIVE_OUTPUT_NOTE.into()));
	}

	pub fn set_gain_db(&mut self, db: f64) {
		self.set_prefs(AudioPrefs { gain_db: db.clamp(AudioPrefs::MIN_DB, AudioPrefs::MAX_DB), ..self.prefs.clone() });
	}

	/// The device lists stay fresh while a picker shows them (from the next tick).
	pub fn watch_devices(&mut self, on: bool) {
		self.watch_devices = on;
		if on {
			self.enum_asked_at = None;
		}
	}

	pub fn start_recording(&mut self) {
		if self.recording() || self.rec_wanted || self.backend.is_none() {
			return;
		}
		if self.route != AudioRoute::Input {
			self.record_note = Some("Record takes the Striso’s own sound: connect the Striso.".into());
			self.notify();
			return;
		}
		self.rec_wanted = true;
		self.record_note = None;
		self.notify();
		self.tick();
	}

	pub fn stop_recording(&mut self) {
		if !self.recording() {
			self.rec_wanted = false;
			self.notify();
			return;
		}
		if self.rec_stopping {
			return;
		}
		self.rec_stopping = true;
		if let Some(b) = &self.backend {
			b.record_stop();
		}
		self.notify();
	}

	// ---------------------------------------------------------------------------------- outputs

	/// The output that plays: the chosen one when it is connected, else the default.
	pub fn output_device(&self) -> Option<&AudioDevice> {
		if let Some(o) = &self.prefs.output
			&& let Some(d) = self.outputs.iter().find(|d| &d.name == o)
		{
			return Some(d);
		}
		self.outputs.iter().find(|d| d.is_default)
	}

	/// Bluetooth: by the open output's transport, else by the device list.
	pub fn output_bluetooth(&self) -> bool {
		(self.playing() && self.st.playback_transport == AudioTransport::Bluetooth)
			|| self.output_device().is_some_and(|d| d.is_bluetooth())
	}

	/// Exclusive output is asked for: Windows, the setting on, and a wired output.
	pub fn want_exclusive_output(&self) -> bool {
		self.windows && self.prefs.exclusive_output && !self.output_bluetooth()
	}

	/// Auto's memory is per output and share mode.
	pub fn output_key(&self) -> String {
		let dev =
			self.output_device().map(|d| d.id.clone()).unwrap_or_else(|| self.prefs.output.clone().unwrap_or_else(|| "default".into()));
		format!("{dev}|{}", if self.want_exclusive_output() { "exclusive" } else { "shared" })
	}

	// ---------------------------------------------------------------------------------- the tick

	pub fn tick(&mut self) {
		if self.disposed {
			return;
		}
		let Some(b) = self.backend.clone() else { return };
		let t = self.now();
		let want = self.wanted();
		if !want && !self.watch_devices && !self.inited {
			self.set_state(ThroughState::Off, None);
			return;
		}
		if !self.ensure_init() {
			return;
		}
		self.st = b.status();
		if self.st.playback_exclusive && self.st.playback == DevState::Running {
			self.note_exclusive_output();
		}
		let devices_changed = self.devices_tick(t, want);
		self.events_tick(t);

		let g = gain_of(self.prefs.gain_db);
		if g != self.sent_gain {
			b.set_gain(g);
			self.sent_gain = g;
		}

		if !want {
			if self.sent.run {
				self.send(AudioConfig::off(), t);
			}
			self.set_state(ThroughState::Off, None);
			if devices_changed {
				self.notify();
			}
			self.ping_levels();
			self.record_tick(t); // a recording the route stopped ends here
			return;
		}

		let applied = self.st.config_gen - self.gen_ >= 0 && self.sent.run;
		if self.route == AudioRoute::Source {
			if self.prefs.is_auto() && self.have_devices {
				self.auto_tick(t, applied);
			}
			self.keep_source(t, applied);
			self.describe(applied);
			self.summary_tick(t);
			if devices_changed {
				self.notify();
			}
			self.ping_levels();
			return;
		}
		// the input: open it, or keep looking
		let running = applied && self.st.capture == DevState::Running;
		if self.prefs.is_auto() && self.have_devices {
			self.auto_tick(t, applied);
		}
		if !running {
			self.seek_input(t, applied);
		} else {
			self.ever_ran = true;
			self.board_since = None;
			self.want_resend = false;
			self.set_state(ThroughState::Running, None);
			self.keep_output(t);
		}
		self.record_tick(t);
		self.describe(applied);
		self.summary_tick(t);
		if devices_changed {
			self.notify();
		}
		self.ping_levels();
	}

	fn auto_tick(&mut self, t: Time, applied: bool) {
		let key = self.output_key();
		let mem = self.prefs.auto_memory.get(&key).copied().unwrap_or(AutoMemory::NONE);
		let before = self.auto_buffer.current;
		let playing_now = applied
			&& self.sent.period == self.auto_buffer.current
			&& self.playing()
			&& (self.route == AudioRoute::Source || self.st.streaming);
		// exclusive mode never goes below the device's minimum period
		let device_min = if self.want_exclusive_output() {
			if self.st.playback_dev_min > 0 { self.st.playback_dev_min } else { self.output_device().map_or(0, |d| d.dev_min) }
		} else {
			0
		};
		let (drops, level, buffer) = (self.out_drops, self.level(), self.st.playback_buffer);
		let s = self.auto_buffer.step(t, &key, &mem, playing_now, drops, level, buffer, device_min);
		if let Some(n) = s.note {
			self.log(format!("audio: {n}"));
		}
		if let Some(r) = s.remember
			&& r != mem
		{
			let mut m = self.prefs.auto_memory.clone();
			m.insert(key, r);
			self.set_prefs(AudioPrefs { auto_memory: m, ..self.prefs.clone() });
		}
		if self.auto_buffer.current != before {
			self.notify();
		}
	}

	/// Enumeration: on request while looking for the input or while a picker is open.
	fn devices_tick(&mut self, t: Time, want: bool) -> bool {
		let Some(b) = self.backend.clone() else { return false };
		let mut changed = false;
		if self.st.devices_gen != self.dev_gen_seen {
			if self.dev_gen_seen != -1 || self.enum_pending {
				self.inputs = b.devices(true);
				self.outputs = b.devices(false);
				self.have_devices = true;
				self.devices_at = Some(t);
				changed = true;
			}
			self.dev_gen_seen = self.st.devices_gen;
			self.enum_pending = false;
		}
		let running = if self.route == AudioRoute::Source { self.st.playback } else { self.st.capture } == DevState::Running;
		let looking = want && !(running && self.st.config_gen - self.gen_ >= 0);
		let every = if looking { ms(1500) } else { ms(3000) };
		if self.enum_pending && self.enum_asked_at.is_none_or(|a| t - a > ms(3000)) {
			self.enum_pending = false;
		}
		if !self.enum_pending && (looking || self.watch_devices || !self.have_devices) && self.enum_asked_at.is_none_or(|a| t - a >= every)
		{
			b.request_devices();
			self.enum_pending = true;
			self.enum_asked_at = Some(t);
		}
		changed
	}

	// ---------------------------------------------------------------------------------- events

	/// The event's wall-clock time (the native clock against now).
	fn ev_time(&self, now: Time, e: &AudioEvent) -> Time {
		if self.st.now_us > 0 && e.t_us <= self.st.now_us { now - TimeDelta::microseconds(self.st.now_us - e.t_us) } else { now }
	}

	/// "14:02:11.250"
	pub fn clock(t: Time) -> String {
		t.format("%H:%M:%S%.3f").to_string()
	}

	fn events_tick(&mut self, t: Time) {
		if self.st.event_seq == self.ev_seq {
			return;
		}
		let Some(b) = self.backend.clone() else { return };
		let evs = b.events(self.ev_seq);
		if evs.is_empty() {
			return;
		}
		let (mut logged, mut more) = (0, 0);
		for e in &evs {
			self.ev_seq = e.seq;
			let at = self.ev_time(t, e);
			if e.is_dropout() {
				self.dropouts.push(Dropout { at, side: if e.input_side() { DropSide::Input } else { DropSide::Output }, why: e.text() });
				if !e.input_side() {
					self.out_drops += 1;
				}
			}
			// late wake-ups within the buffer and target moves are frequent and harmless: the
			// summary has them; every dropout and everything else is logged with its cause
			let quiet = (e.kind == Ev::OUT_LATE && e.c == 0) || e.kind == Ev::IN_LATE || e.kind == Ev::TARGET;
			if quiet && !e.is_dropout() {
				continue;
			}
			if logged < 20 {
				self.log(format!("audio: {} {}", Self::clock(at), e.text()));
				logged += 1;
			} else {
				more += 1;
			}
		}
		if more > 0 {
			self.log(format!("audio: ({more} more events)"));
		}
		self.prune_dropouts(t);
	}

	fn prune_dropouts(&mut self, t: Time) {
		let cut = t - TimeDelta::minutes(10);
		self.dropouts.retain(|d| d.at >= cut);
	}

	/// The board's counters since the last poll (the app polls StcU every 2 s while this plays).
	pub fn board_stats(&mut self, s: BoardAudioStats) {
		let t = self.now();
		self.board = Some(s.clone());
		self.board_at = Some(t);
		if self.prefs.board_buffer == AudioPrefs::AUTO && self.board_target_known {
			let mem = self.prefs.auto_memory.get(BoardBuffer::MEMORY_KEY).copied().unwrap_or(AutoMemory::NONE);
			let playing = self.playing() && s.streaming.unwrap_or(true);
			let step = self.board_buffer.step(t, &mem, playing, s.underruns.unwrap_or(0));
			if let Some(n) = step.note {
				self.log(format!("audio: {n}"));
			}
			if let Some(r) = step.remember
				&& r != mem
			{
				let mut m = self.prefs.auto_memory.clone();
				m.insert(BoardBuffer::MEMORY_KEY.into(), r);
				self.set_prefs(AudioPrefs { auto_memory: m, ..self.prefs.clone() });
			}
		}
		let n = s.drops();
		if n > 0 {
			self.board_drops_total += n;
			let plural = |k: i64, one: &str, many: &str| if k == 1 { one.to_string() } else { many.to_string() };
			let mut why = Vec::new();
			if let Some(u) = s.underruns.filter(|&u| u > 0) {
				why.push(format!("{u} underrun{} (its ring ran dry)", plural(u, "", "s")));
			}
			if let Some(h) = s.host_skipped.filter(|&h| h > 0) {
				why.push(format!("{h} frame{} the host skipped (1 ms gaps)", plural(h, "", "s")));
			}
			if let Some(r) = s.not_ready.filter(|&r| r > 0) {
				why.push(format!("{r} packet{} not ready at its frame", plural(r, "", "s")));
			}
			let why = why.join(", ");
			for _ in 0..n.min(50) {
				self.dropouts.push(Dropout { at: t, side: DropSide::Board, why: format!("board: {why}") });
			}
			let o = |v: Option<i64>| v.map_or("?".to_string(), |v| v.to_string());
			self.log(format!(
				"audio: {} dropout on the board: {why} (its ring {}..{} frames before packets, target {})",
				Self::clock(t),
				o(s.ring_min),
				o(s.ring_max),
				o(s.ring_target)
			));
			self.prune_dropouts(t);
			self.notify();
		} else if let Some(m) = s.missed.filter(|&m| m > 0) {
			self.log(format!("audio: board: {m} packets the host did not fetch in time (sent again, no samples lost)"));
		}
	}

	/// The board's ring target the app should set (Stct): Auto's, or the chosen one.
	pub fn board_target_wanted(&self) -> i64 {
		if self.prefs.board_buffer == AudioPrefs::AUTO { self.board_buffer.current } else { self.prefs.board_buffer }
	}

	pub fn set_board_buffer(&mut self, frames: i64) {
		self.set_prefs(AudioPrefs { board_buffer: frames, ..self.prefs.clone() });
	}

	/// Dropouts in the last minute, by side (every side listed).
	pub fn dropouts_last_minute(&self) -> HashMap<DropSide, i64> {
		let t = self.now() - TimeDelta::minutes(1);
		let mut out: HashMap<DropSide, i64> = [DropSide::Board, DropSide::Input, DropSide::Output].into_iter().map(|s| (s, 0)).collect();
		for d in &self.dropouts {
			if d.at >= t {
				*out.entry(d.side).or_insert(0) += 1;
			}
		}
		out
	}

	/// Once a minute while playing: the timing behind the numbers, for the log.
	fn summary_tick(&mut self, t: Time) {
		if !self.playing() {
			return;
		}
		if self.summary_at.is_some_and(|s| t - s < TimeDelta::minutes(1)) {
			return;
		}
		if self.summary_at.is_some() {
			let m = self.dropouts_last_minute();
			let st = &self.st;
			let line = format!(
				"audio: last minute: dropouts board {} · input {} · output {}; input every {:.2} ms (longest {:.2}, {} late), output every {:.2} ms (longest {:.2}, {} late); ring {:.1} ms of target {:.1}, servo {:.0} ppm; {} frames{}",
				m[&DropSide::Board],
				m[&DropSide::Input],
				m[&DropSide::Output],
				st.cap_nominal_us as f64 / 1000.0,
				st.cap_recent_gap_us as f64 / 1000.0,
				st.in_late,
				st.play_nominal_us as f64 / 1000.0,
				st.play_recent_gap_us as f64 / 1000.0,
				st.out_late,
				st.ring_ms,
				st.target_ms,
				st.drift_ppm,
				self.period(),
				if self.prefs.is_auto() { " (auto)" } else { "" }
			);
			self.log(line);
		}
		self.summary_at = Some(t);
	}

	/// The latency through the computer by part: input (its wake-up interval and what the system
	/// reports), ring (the passthrough's ring and resampler), output (its buffer and what the
	/// system reports), USB (the board's ring before each 1 ms packet, plus the packet).
	pub fn breakdown(&self) -> Breakdown {
		let b = self.board.as_ref();
		let measured =
			b.is_some_and(|b| b.ring_filtered.is_some()) && self.board_at.is_some_and(|at| self.now() - at < TimeDelta::seconds(10));
		// a sample waits in the board's ring about its level before a packet less half a packet,
		// then the packet waits for the next fetch (1 ms) and crosses the bus (0.23 ms):
		// doc/usb_audio.md
		let level = if measured {
			b.and_then(|b| b.ring_filtered).unwrap_or(0.0)
		} else {
			b.and_then(|b| b.ring_target).unwrap_or(BoardBuffer::START) as f64
		};
		let ring = (level - 24.0).max(0.0) / 48.0;
		Breakdown { input: self.st.in_ms, ring: self.st.ring_ms, output: self.st.out_ms, usb: ring + 1.23, usb_measured: measured }
	}

	// ---------------------------------------------------------------------------------- devices

	fn output_name(&self) -> String {
		let Some(o) = &self.prefs.output else { return String::new() };
		if self.have_devices && !self.outputs.iter().any(|d| &d.name == o) {
			return String::new(); // not connected: the default
		}
		o.clone()
	}

	fn config(&self, input: &str) -> AudioConfig {
		AudioConfig {
			run: true,
			input: input.to_string(),
			output: self.output_name(),
			period: self.period(),
			monitor: self.prefs.through,
			exclusive: self.prefs.exclusive,
			exclusive_output: self.want_exclusive_output(),
			output_only: false,
		}
	}

	fn send(&mut self, c: AudioConfig, t: Time) {
		let Some(b) = self.backend.clone() else { return };
		self.gen_ = b.configure(&c);
		self.log(format!("audio: {c}"));
		self.sent = c;
		self.sent_at = Some(t);
		self.want_resend = false;
	}

	fn since(at: Option<Time>, t: Time, d: TimeDelta) -> bool {
		at.is_none_or(|a| t - a > d)
	}

	fn seek_input(&mut self, t: Time, applied: bool) {
		if !self.have_devices {
			self.set_state(ThroughState::Searching, None);
			return;
		}
		// what the native side said about the last request
		if applied && self.sent.run {
			let e = self.st.capture_error;
			if self.st.capture == DevState::Lost {
				if !self.want_resend {
					self.trouble_at = Some(t);
				}
				self.want_resend = true;
				self.ever_ran = true;
			} else if self.st.capture == DevState::Failed {
				if !self.want_resend {
					self.trouble_at = Some(t);
				}
				self.want_resend = true;
				if e == AudioErr::PERMISSION {
					let m = self.st.mic_permission;
					self.set_state(if m == Mic::UNDETERMINED { ThroughState::Permission } else { ThroughState::Denied }, None);
					if m != Mic::AUTHORIZED {
						return;
					}
				}
			}
		}
		let dev = pick_input(&self.inputs, self.prefs.input.as_deref()).map(|d| d.name.clone());
		let Some(dev) = dev else {
			if self.prefs.input.is_none() && (self.board_on_usb)() {
				let since = *self.board_since.get_or_insert(t);
				// Windows needs a moment to add the audio endpoint after the board appears
				let settled = t - since > ms(6000) && self.devices_at > Some(since + ms(5000));
				if settled {
					self.set_state(ThroughState::NoUsbAudio, None);
					return;
				}
			} else {
				self.board_since = None;
			}
			let s = if self.ever_ran || self.prefs.input.is_some() { ThroughState::Missing } else { ThroughState::Searching };
			self.set_state(s, None);
			return;
		};
		self.board_since = None;
		if self.st.mic_permission == Mic::DENIED || self.st.mic_permission == Mic::RESTRICTED {
			self.set_state(ThroughState::Denied, None);
			return;
		}
		let c = self.config(&dev);
		if c != self.sent || !applied {
			if c != self.sent {
				self.send(c, t);
			}
			self.set_state(ThroughState::Starting, None);
			return;
		}
		// same request, failed or lost: again once the device is listed after the trouble (a
		// replug), or every 3 s when it is there but would not open
		let listed_since = self.devices_at > self.trouble_at;
		let busy = self.st.capture == DevState::Failed && self.st.capture_error == AudioErr::OPEN_CAPTURE;
		let permission = self.st.capture == DevState::Failed && self.st.capture_error == AudioErr::PERMISSION;
		if self.want_resend
			&& ((busy && Self::since(self.sent_at, t, ms(3000)))
				|| (permission && self.st.mic_permission == Mic::AUTHORIZED)
				|| (!busy && !permission && listed_since && Self::since(self.sent_at, t, ms(800))))
		{
			self.send(c, t);
			self.set_state(ThroughState::Starting, None);
			return;
		}
		if busy {
			self.set_state(ThroughState::Failed, None);
		} else if permission {
			// state set above
		} else if self.st.capture == DevState::Lost || self.st.capture_error == AudioErr::NOT_FOUND {
			self.set_state(ThroughState::Missing, None);
		} else if self.st.capture == DevState::Failed {
			self.set_state(ThroughState::Failed, None);
		} else {
			self.set_state(ThroughState::Starting, None);
		}
	}

	fn source_config(&self) -> AudioConfig {
		AudioConfig {
			run: true,
			input: String::new(),
			output: self.output_name(),
			period: self.period(),
			monitor: false,
			exclusive: false,
			exclusive_output: self.want_exclusive_output(),
			output_only: true,
		}
	}

	/// The source route: the output alone; open it, follow the choices, retry it when it fails.
	fn keep_source(&mut self, t: Time, applied: bool) {
		let c = self.source_config();
		if c != self.sent {
			self.send(c, t);
			self.set_state(ThroughState::Starting, None);
			return;
		}
		if !applied {
			self.set_state(ThroughState::Starting, None);
			return;
		}
		if self.st.playback == DevState::Running {
			self.ever_ran = true;
			self.set_state(ThroughState::Running, None);
		} else if self.st.playback == DevState::Failed || self.st.playback == DevState::Lost {
			self.set_state(ThroughState::Failed, None);
			if Self::since(self.sent_at, t, ms(2000)) {
				self.send(c, t);
			}
		} else {
			self.set_state(ThroughState::Starting, None);
		}
	}

	/// With the input running: follow output choices, retry an output that failed or went away.
	fn keep_output(&mut self, t: Time) {
		let input = self.sent.input.clone();
		let c = self.config(&input);
		if c != self.sent {
			self.send(c, t);
			return;
		}
		if self.prefs.through
			&& (self.st.playback == DevState::Failed || self.st.playback == DevState::Lost)
			&& Self::since(self.sent_at, t, ms(2000))
		{
			self.send(c, t);
		}
	}

	fn record_tick(&mut self, t: Time) {
		let Some(b) = self.backend.clone() else { return };
		let running = self.st.capture == DevState::Running && self.st.config_gen - self.gen_ >= 0;
		if self.rec_wanted && !self.recording() && running {
			let path = self.new_recording_path();
			self.rec_wanted = false;
			let Some(path) = path else {
				self.record_note = Some("No folder to record into.".into());
				self.notify();
				return;
			};
			b.record_start(&path);
			self.log(format!("audio: recording to {path}"));
			self.recording_path = Some(path);
			self.rec_asked_at = Some(t);
			self.rec_seen_on = false;
			self.rec_stopping = false;
			self.notify();
			return;
		}
		let Some(path) = self.recording_path.clone() else { return };
		if self.st.record == RecState::On {
			self.rec_seen_on = true;
			return;
		}
		// stopped (asked, or by itself), or never started
		if !self.rec_seen_on && !self.rec_stopping && self.rec_asked_at.is_some_and(|a| t - a < ms(2000)) {
			return;
		}
		self.recording_path = None;
		self.rec_stopping = false;
		if self.st.record_frames > 0 {
			self.last_recording = Some(path);
		}
		if self.st.record == RecState::Stopped && self.st.record_error != AudioErr::OK {
			self.record_note = Some(if self.st.record_error == AudioErr::LOST {
				"The recording stopped: the Striso’s audio went away.".into()
			} else {
				format!("The recording stopped: {}.", AudioErr::text(self.st.record_error))
			});
		} else if !self.rec_seen_on {
			self.record_note = Some("The recording did not start.".into());
		}
		let err = if self.st.record_error != 0 { format!(", {}", AudioErr::text(self.st.record_error)) } else { String::new() };
		self.log(format!("audio: recording ended ({} frames{err})", self.st.record_frames));
		self.notify();
	}

	fn new_recording_path(&mut self) -> Option<String> {
		let dir = match &self.recordings_dir {
			Some(f) => Some(f()),
			None => self.default_dir(),
		}?;
		if let Err(e) = std::fs::create_dir_all(&dir) {
			self.log(format!("audio: cannot create {dir}: {e}"));
			return None;
		}
		let sep = std::path::MAIN_SEPARATOR;
		let base = recording_name(self.now());
		let mut p = format!("{dir}{sep}{base}");
		let mut i = 2;
		while Path::new(&p).exists() && i < 100 {
			p = format!("{dir}{sep}{} ({i}).wav", &base[..base.len() - 4]);
			i += 1;
		}
		Some(p)
	}

	fn default_dir(&self) -> Option<String> {
		let docs = self
			.backend
			.as_ref()
			.and_then(|b| b.documents_dir())
			.or_else(|| std::env::var("HOME").ok())
			.or_else(|| std::env::var("USERPROFILE").ok())?;
		Some(format!("{docs}{}Striso Live Recordings", std::path::MAIN_SEPARATOR))
	}

	// ---------------------------------------------------------------------------------- words

	fn set_state(&mut self, s: ThroughState, msg: Option<&str>) {
		let changed = s != self.state || msg.is_some_and(|m| m != self.message);
		self.state = s;
		if let Some(m) = msg {
			self.message = m.to_string();
		}
		if changed {
			if msg.is_none() {
				self.describe(false);
			}
			self.notify();
		}
	}

	pub fn bits_text(b: i64) -> &'static str {
		match b {
			16 => "16-bit",
			24 => "24-bit",
			32 => "32-bit",
			-32 => "float",
			_ => "",
		}
	}

	/// Why an output asked exclusive plays shared.
	fn shared_why(&self) -> String {
		match self.st.playback_excl_result {
			MA_BUSY => "Shared output: another program holds it exclusively.".into(),
			EXCL_NO_VOLUME => "Shared output: its Windows volume could not be read, so it would play at full level exclusively.".into(),
			_ => "Shared output: it would not open exclusively.".into(),
		}
	}

	fn describe(&mut self, _applied: bool) {
		let m: String;
		let tn: Tone;
		let mut out: Option<String> = None;
		let mut hint: Option<String> = None;
		let custom = self.prefs.input.clone();
		if self.route == AudioRoute::Source && self.state != ThroughState::Unavailable {
			match self.state {
				ThroughState::Running => {
					m = format!("Playing the virtual Striso · {} output", if self.st.playback_exclusive { "exclusive" } else { "shared" });
					tn = Tone::Ok;
					if self.sent.exclusive_output && !self.st.playback_exclusive {
						hint = Some(self.shared_why());
					}
				}
				ThroughState::Failed => {
					m = if self.st.playback == DevState::Lost {
						"The output went away: trying again.".into()
					} else {
						"The output would not open: trying again.".into()
					};
					out = Some(m.clone());
					tn = Tone::Problem;
				}
				_ => {
					m = "Opening the output…".into();
					tn = Tone::Busy;
				}
			}
			if let Some(o) = &self.prefs.output
				&& self.have_devices
				&& !self.outputs.iter().any(|d| &d.name == o)
			{
				out.get_or_insert_with(|| format!("“{o}” is not connected: playing to the default output."));
			}
			if self.output_bluetooth() {
				hint = Some(BLUETOOTH_NOTICE.into());
			}
			self.finish_describe(m, tn, out, hint);
			return;
		}
		match self.state {
			ThroughState::Unavailable => {
				m = if self.backend.is_none() {
					"The audio engine is missing from this build.".into()
				} else {
					"The computer’s audio system did not start.".into()
				};
				tn = Tone::Problem;
			}
			ThroughState::Off => {
				m = if self.prefs.through && self.route == AudioRoute::Off {
					"Through PC is on: it plays while the Striso is connected.".into()
				} else {
					"Off. Turn on Through PC to hear the Striso on this computer.".into()
				};
				tn = Tone::Quiet;
			}
			ThroughState::Searching => {
				m = if (self.board_on_usb)() || !self.have_devices {
					"Looking for the Striso’s audio input…".into()
				} else {
					"Looking for the Striso’s audio input: plug in the Striso.".into()
				};
				tn = Tone::Busy;
			}
			ThroughState::NoUsbAudio => {
				m = "This Striso’s firmware has no USB audio: update the firmware to hear it through the computer.".into();
				tn = Tone::Quiet;
			}
			ThroughState::Missing => {
				m = match &custom {
					Some(c) => format!("“{c}” is not connected."),
					None => "The Striso’s audio input is gone (unplugged or restarting). It comes back by itself.".into(),
				};
				tn = Tone::Problem;
			}
			ThroughState::Permission => {
				m = "macOS is asking whether Striso Live may use the Striso’s audio input.".into();
				tn = Tone::Busy;
			}
			ThroughState::Denied => {
				m = "macOS does not let Striso Live use audio input: allow it in System Settings › Privacy & Security › Microphone.".into();
				tn = Tone::Problem;
			}
			ThroughState::Starting => {
				m = "Opening the Striso’s audio input…".into();
				tn = Tone::Busy;
			}
			ThroughState::Failed => {
				m = format!("The Striso’s audio input would not open (error {}). Trying again.", self.st.capture_result);
				tn = Tone::Problem;
			}
			ThroughState::Running => {
				let st = &self.st;
				let mut fmt_parts = Vec::new();
				if st.capture_rate > 0 {
					let khz = st.capture_rate as f64 / 1000.0;
					fmt_parts.push(if st.capture_rate % 1000 == 0 { format!("{khz:.0} kHz") } else { format!("{khz:.1} kHz") });
				}
				let bits = Self::bits_text(st.capture_bits);
				if !bits.is_empty() {
					fmt_parts.push(bits.to_string());
				}
				if st.capture_exclusive {
					fmt_parts.push("exclusive".into());
				}
				let f = fmt_parts.join(" · ");
				let mut tone;
				let line;
				if self.prefs.through {
					line = format!("Playing through the computer · {f}");
					tone = if st.playback == DevState::Running { Tone::Ok } else { Tone::Busy };
					if st.playback == DevState::Failed || st.playback == DevState::Lost {
						out = Some(if st.playback == DevState::Lost {
							"The output went away: trying again.".into()
						} else {
							"The output would not open: trying again.".into()
						});
						tone = Tone::Problem;
					}
					if st.playback == DevState::Running && self.sent.exclusive_output && !st.playback_exclusive {
						hint = Some(self.shared_why());
					}
				} else {
					line = format!("Listening to the input (Through PC is off) · {f}");
					tone = Tone::Ok;
				}
				m = line;
				tn = tone;
				if self.prefs.through
					&& let Some(o) = &self.prefs.output
					&& self.have_devices
					&& !self.outputs.iter().any(|d| &d.name == o)
				{
					out.get_or_insert_with(|| format!("“{o}” is not connected: playing to the default output."));
				}
			}
		}
		if self.prefs.through && self.output_bluetooth() {
			hint = Some(BLUETOOTH_NOTICE.into());
		}
		self.finish_describe(m, tn, out, hint);
	}

	fn finish_describe(&mut self, m: String, tn: Tone, out: Option<String>, hint: Option<String>) {
		self.output_note = out;
		let changed = m != self.message || tn != self.tone || hint != self.output_hint;
		self.message = m.clone();
		self.tone = tn;
		self.output_hint = hint.clone();
		if changed {
			if m != self.last_logged && self.state != ThroughState::Running && self.state != ThroughState::Off {
				self.last_logged = m.clone();
				self.log(format!("audio: {m}"));
			}
			if let Some(h) = hint
				&& h.starts_with("Shared")
			{
				self.log(format!("audio: {h}"));
			}
			self.notify();
		}
	}

	/// What the system granted (not the toggles): "Input: exclusive, 24-bit, 144 frames (3.0 ms) ·
	/// Output: exclusive, 144 frames (3.0 ms)"; a mode asked for and not granted says so. Empty
	/// while the input is not running.
	pub fn granted_line(&self) -> String {
		if self.state != ThroughState::Running {
			return String::new();
		}
		let st = &self.st;
		let ms_of = |frames: i64, rate: i64| format!("{:.1}", frames as f64 / if rate > 0 { rate as f64 } else { 48000.0 } * 1000.0);
		if self.route == AudioRoute::Source {
			return format!(
				"Output: {}{}, {} frames ({} ms)",
				if st.playback_exclusive { "exclusive" } else { "shared" },
				if self.sent.exclusive_output && !st.playback_exclusive { " (exclusive not granted)" } else { "" },
				st.playback_buffer,
				ms_of(st.playback_buffer, st.playback_rate)
			);
		}
		let part = |side: &str, excl: bool, asked: bool, bits: i64, frames: i64, rate: i64| {
			let b = Self::bits_text(bits);
			format!(
				"{side}: {}{}{}, {frames} frames ({} ms)",
				if excl { "exclusive" } else { "shared" },
				if asked && !excl { " (exclusive not granted)" } else { "" },
				if b.is_empty() { String::new() } else { format!(", {b}") },
				ms_of(frames, rate)
			)
		};
		let inp =
			part("Input", st.capture_exclusive, self.windows && self.sent.exclusive, st.capture_bits, st.capture_buffer, st.capture_rate);
		if !self.prefs.through || st.playback != DevState::Running {
			return inp;
		}
		format!("{inp} · {}", part("Output", st.playback_exclusive, self.sent.exclusive_output, 0, st.playback_buffer, st.playback_rate))
	}

	/// The dropouts in the last minute, all sides: "dropouts: N in the last minute".
	pub fn dropout_line(&self) -> String {
		let d: i64 = self.dropouts_last_minute().values().sum();
		if d == 0 { "no dropouts in the last minute".into() } else { format!("dropouts: {d} in the last minute") }
	}

	/// The live remarks under the status (the 20 Hz rebuild): the output's mode, frames a
	/// recording lost. (Latency and dropouts have their own rows.)
	pub fn live_line(&self) -> String {
		if self.state != ThroughState::Running {
			return String::new();
		}
		let mut parts = Vec::new();
		if (self.prefs.through || self.route == AudioRoute::Source) && self.st.playback == DevState::Running && self.st.playback_exclusive {
			parts.push("exclusive output".to_string());
		}
		if self.st.record_dropped > 0 {
			parts.push(format!("{} frames lost in the recording", self.st.record_dropped));
		}
		parts.join(" · ")
	}
}

struct Inner {
	core: RefCell<ThroughCore>,
	changed: Signal<()>,
	levels: Signal<()>,
	on_prefs: Option<crate::backend::Callback<AudioPrefs>>,
	log: Option<crate::backend::Callback<str>>,
	warn: Option<crate::backend::Callback<str>>,
	rt: Option<Rt>,
	timer: RefCell<Option<Task<()>>>,
}

/// The Through PC engine (a handle: clones share it).
#[derive(Clone)]
pub struct ThroughPc(Rc<Inner>);

impl fmt::Debug for ThroughPc {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "ThroughPc({:?})", self.0.core.borrow().state)
	}
}

impl ThroughPc {
	pub fn new(o: ThroughPcOptions) -> Self {
		let windows = o.windows.unwrap_or(cfg!(windows));
		let core = ThroughCore {
			state: if o.backend.is_none() { ThroughState::Unavailable } else { ThroughState::Off },
			backend: o.backend,
			board_on_usb: o.board_on_usb.unwrap_or_else(|| Box::new(|| false)),
			now_fn: o.clock.unwrap_or_else(|| Box::new(Local::now)),
			recordings_dir: o.recordings_dir,
			tick_every: o.tick_every,
			windows,
			auto_buffer: AutoBuffer::new(o.auto_timing),
			board_buffer: BoardBuffer::default(),
			board_target_known: false,
			prefs: o.prefs,
			route: o.route,
			message: String::new(),
			tone: Tone::Quiet,
			output_note: None,
			output_hint: None,
			st: AudioStatus::idle(),
			inputs: Vec::new(),
			outputs: Vec::new(),
			recording_path: None,
			last_recording: None,
			record_note: None,
			rec_wanted: false,
			rec_seen_on: false,
			rec_stopping: false,
			rec_asked_at: None,
			dropouts: Vec::new(),
			ev_seq: 0,
			out_drops: 0,
			board: None,
			board_drops_total: 0,
			board_at: None,
			summary_at: None,
			inited: false,
			init_failed: false,
			disposed: false,
			started: false,
			watch_devices: false,
			ever_ran: false,
			have_devices: false,
			dev_gen_seen: -1,
			gen_: 0,
			enum_pending: false,
			enum_asked_at: None,
			devices_at: None,
			sent_at: None,
			trouble_at: None,
			board_since: None,
			sent: AudioConfig::off(),
			sent_gain: -1.0,
			want_resend: false,
			last_logged: String::new(),
			effects: Vec::new(),
		};
		let pc = Self(Rc::new(Inner {
			core: RefCell::new(core),
			changed: Signal::new(),
			levels: Signal::new(),
			on_prefs: o.on_prefs,
			log: o.log,
			warn: o.warn,
			rt: o.rt,
			timer: RefCell::new(None),
		}));
		pc.run(|c| c.describe(false));
		// (the constructor tells no one: no listener yet)
		pc
	}

	/// The state machine, to read (never held across a call that changes it).
	pub fn core(&self) -> Ref<'_, ThroughCore> {
		self.0.core.borrow()
	}

	/// Runs `f` on the machine, then sends what it said and starts or stops the timer.
	fn run<R>(&self, f: impl FnOnce(&mut ThroughCore) -> R) -> R {
		let r = f(&mut self.0.core.borrow_mut());
		self.flush();
		r
	}

	fn flush(&self) {
		loop {
			let effects = std::mem::take(&mut self.0.core.borrow_mut().effects);
			if effects.is_empty() {
				break;
			}
			for e in effects {
				match e {
					Effect::Notify => self.0.changed.ping(),
					Effect::Levels => self.0.levels.ping(),
					Effect::Log(s) => {
						if let Some(l) = &self.0.log {
							l(&s);
						}
					}
					Effect::Prefs(p) => {
						if let Some(f) = &self.0.on_prefs {
							f(&p);
						}
					}
					Effect::Warn(s) => {
						if let Some(w) = &self.0.warn {
							w(&s);
						}
					}
				}
			}
		}
		self.ensure_timer();
	}

	/// The timer runs only while something needs it (after [`ThroughPc::start`]).
	fn ensure_timer(&self) {
		let want = {
			let c = self.0.core.borrow();
			c.started && !c.disposed && c.backend.is_some() && c.needs_ticks()
		};
		let mut t = self.0.timer.borrow_mut();
		if want {
			if t.is_none()
				&& let Some(rt) = &self.0.rt
			{
				let weak: Weak<Inner> = Rc::downgrade(&self.0);
				let every = self.0.core.borrow().tick_every;
				*t = Some(rt.periodic(every, move || {
					if let Some(i) = weak.upgrade() {
						ThroughPc(i).tick();
					}
				}));
			}
		} else if let Some(task) = t.take() {
			// (dropped after the borrow: a periodic task may be the one running this)
			drop(t);
			drop(task);
		}
	}

	/// Calls `f` after every change of the state, the choices or the words.
	pub fn add_listener(&self, f: impl Fn(&()) + 'static) -> Subscription {
		self.0.changed.listen(f)
	}

	/// Calls `f` on every tick while something runs (meters).
	pub fn add_level_listener(&self, f: impl Fn(&()) + 'static) -> Subscription {
		self.0.levels.listen(f)
	}

	/// Starts ticking (the app; tests call [`ThroughPc::tick`] themselves).
	pub fn start(&self) {
		let go = {
			let mut c = self.0.core.borrow_mut();
			if c.backend.is_none() || c.started {
				false
			} else {
				c.started = true;
				true
			}
		};
		if go {
			self.run(|c| c.tick());
		}
	}

	pub fn dispose(&self) {
		self.run(|c| c.dispose());
		self.0.timer.borrow_mut().take();
	}

	pub fn tick(&self) {
		self.run(|c| c.tick());
	}

	/// The tick timer runs (tests).
	pub fn ticking(&self) -> bool {
		self.0.timer.borrow().is_some()
	}

	pub fn set_route(&self, r: AudioRoute) {
		self.run(|c| c.set_route(r));
	}

	/// [`ThroughCore::set_source`].
	///
	/// # Safety
	/// As [`AudioBackend::set_source`].
	pub unsafe fn set_source(&self, fn_addr: usize, user: usize) -> bool {
		// SAFETY: the caller's promise
		self.run(|c| unsafe { c.set_source(fn_addr, user) })
	}

	/// [`ThroughCore::clear_source`].
	pub fn clear_source(&self) -> bool {
		self.run(|c| c.clear_source())
	}

	pub fn set_through(&self, on: bool) {
		self.run(|c| c.set_through(on));
	}

	pub fn set_input(&self, name: Option<&str>) {
		self.run(|c| c.set_input(name.map(str::to_string)));
	}

	pub fn set_output(&self, name: Option<&str>) {
		self.run(|c| c.set_output(name.map(str::to_string)));
	}

	pub fn set_period(&self, frames: i64) {
		self.run(|c| c.set_period(frames));
	}

	pub fn set_exclusive(&self, on: bool) {
		self.run(|c| c.set_exclusive(on));
	}

	pub fn set_exclusive_output(&self, on: bool) {
		self.run(|c| c.set_exclusive_output(on));
	}

	pub fn set_gain_db(&self, db: f64) {
		self.run(|c| c.set_gain_db(db));
	}

	pub fn watch_devices(&self, on: bool) {
		self.run(|c| c.watch_devices(on));
	}

	pub fn start_recording(&self) {
		self.run(|c| c.start_recording());
	}

	pub fn stop_recording(&self) {
		self.run(|c| c.stop_recording());
	}

	pub fn board_stats(&self, s: BoardAudioStats) {
		self.run(|c| c.board_stats(s));
	}

	pub fn set_board_buffer(&self, frames: i64) {
		self.run(|c| c.set_board_buffer(frames));
	}

	/// The board has reported its ring target (Stct): the board link says so once it answered.
	pub fn set_board_target_known(&self, v: bool) {
		self.0.core.borrow_mut().board_target_known = v;
	}

	// what the app and the tests read most (the rest: core())

	pub fn state(&self) -> ThroughState {
		self.core().state
	}

	pub fn message(&self) -> String {
		self.core().message.clone()
	}

	pub fn tone(&self) -> Tone {
		self.core().tone
	}

	pub fn st(&self) -> AudioStatus {
		self.core().st.clone()
	}

	pub fn prefs(&self) -> AudioPrefs {
		self.core().prefs.clone()
	}

	pub fn route(&self) -> AudioRoute {
		self.core().route
	}

	pub fn playing(&self) -> bool {
		self.core().playing()
	}

	pub fn through(&self) -> bool {
		self.core().through()
	}

	pub fn recording(&self) -> bool {
		self.core().recording()
	}

	pub fn available(&self) -> bool {
		self.core().available()
	}

	pub fn period(&self) -> i64 {
		self.core().period()
	}

	pub fn level(&self) -> f64 {
		self.core().level()
	}

	pub fn board_target_wanted(&self) -> i64 {
		self.core().board_target_wanted()
	}

	pub fn board_target_known(&self) -> bool {
		self.core().board_target_known
	}

	pub fn granted_line(&self) -> String {
		self.core().granted_line()
	}

	pub fn dropout_line(&self) -> String {
		self.core().dropout_line()
	}

	pub fn live_line(&self) -> String {
		self.core().live_line()
	}

	pub fn breakdown(&self) -> Breakdown {
		self.core().breakdown()
	}

	pub fn dropouts_last_minute(&self) -> HashMap<DropSide, i64> {
		self.core().dropouts_last_minute()
	}

	pub fn output_note(&self) -> Option<String> {
		self.core().output_note.clone()
	}

	pub fn output_hint(&self) -> Option<String> {
		self.core().output_hint.clone()
	}

	pub fn record_note(&self) -> Option<String> {
		self.core().record_note.clone()
	}

	pub fn recording_path(&self) -> Option<String> {
		self.core().recording_path.clone()
	}

	pub fn last_recording(&self) -> Option<String> {
		self.core().last_recording.clone()
	}

	pub fn record_seconds(&self) -> f64 {
		self.core().record_seconds()
	}
}
