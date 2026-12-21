//! A scriptable AudioBackend for tests: devices come and go, configure applies at once (or when
//! told), the input can be lost, macOS permission can be pending or denied. No audio, no files.
//!
//! The script lives in [`FakeState`] behind [`FakeAudioBackend::s`] (a test sets `fake.s().fail_open
//! = true`); the actions are methods.
use std::cell::{RefCell, RefMut};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use crate::backend::{AudioBackend, AudioConfig, AudioDevice, AudioErr, AudioEvent, AudioStatus, DevState, Ev, Mic, RecState, SA_ERR_BUSY};
use crate::source::{Kept, OutputSource};

/// What a test sets and reads of the fake.
pub struct FakeState {
	pub inputs: Vec<AudioDevice>,
	pub outputs: Vec<AudioDevice>,
	pub init_ok: bool,
	pub inited: bool,
	pub shutdown_called: bool,
	/// The input exists but will not open (busy, exclusive elsewhere).
	pub fail_open: bool,
	/// The output will not open.
	pub fail_output: bool,
	/// configure() is applied on the next [`FakeAudioBackend::apply`] instead of at once.
	pub manual_apply: bool,
	/// macOS: Mic::* (Mic::NA elsewhere).
	pub mic: i64,
	/// The smallest period each output (by name; '' the default) plays without dropouts: below
	/// it, every [`FakeAudioBackend::run`] brings a dropout (ring empty, the output's side).
	pub stable_from: HashMap<String, i64>,
	/// The smallest device buffer each output gives (its minimum period), by name.
	pub min_buffer: HashMap<String, i64>,
	/// Another program holds the output exclusively: exclusive requests open it shared.
	pub exclusive_busy: bool,
	/// The library's clock (us), moved on by run and advance.
	pub now_us: i64,
	pub event_log: Vec<AudioEvent>,
	pub mic_requested: bool,
	pub configs: Vec<AudioConfig>,
	pub record_paths: Vec<String>,
	pub enumerations: i64,
	pub record_stops: i64,
	pub gain: f64,
	pub documents: Option<String>,
	/// The attached source (sa_set_source), 0 when none; how often it was set.
	pub source_fn: usize,
	pub source_user: usize,
	pub source_sets: i64,
	/// The next this many sets find the output callback still in the previous source
	/// (SA_ERR_BUSY): it is detached, the new one not set.
	pub source_busy: i64,
	/// the sources set, kept as the native backend keeps them
	source: Kept<dyn OutputSource>,
	st: AudioStatus,
	pending: AudioConfig,
	gen_: i64,
	listed_in: Vec<AudioDevice>,
	listed_out: Vec<AudioDevice>,
}

pub struct FakeAudioBackend(RefCell<FakeState>);

impl Default for FakeAudioBackend {
	fn default() -> Self {
		Self::new(None, None)
	}
}

impl FakeAudioBackend {
	pub fn new(inputs: Option<Vec<AudioDevice>>, outputs: Option<Vec<AudioDevice>>) -> Self {
		Self(RefCell::new(FakeState {
			inputs: inputs.unwrap_or_else(|| vec![AudioDevice::new("Microphone (USB Audio)"), Self::striso()]),
			outputs: outputs
				.unwrap_or_else(|| vec![AudioDevice::new("Speakers (Realtek)").default_device(), AudioDevice::new("Headphones (USB)")]),
			init_ok: true,
			inited: false,
			shutdown_called: false,
			fail_open: false,
			fail_output: false,
			manual_apply: false,
			mic: Mic::NA,
			stable_from: HashMap::new(),
			min_buffer: HashMap::new(),
			exclusive_busy: false,
			now_us: 0,
			event_log: Vec::new(),
			mic_requested: false,
			configs: Vec::new(),
			record_paths: Vec::new(),
			enumerations: 0,
			record_stops: 0,
			gain: 0.0,
			documents: None,
			source_fn: 0,
			source_user: 0,
			source_sets: 0,
			source_busy: 0,
			source: Kept::default(),
			st: AudioStatus::default(),
			pending: AudioConfig::off(),
			gen_: 0,
			listed_in: Vec::new(),
			listed_out: Vec::new(),
		}))
	}

	/// The Striso's input as the system lists it.
	pub fn striso() -> AudioDevice {
		AudioDevice {
			is_striso: true,
			native_bits: 24,
			native_rate: 48000,
			native_channels: 2,
			..AudioDevice::new("Striso Synth (Striso Synth)")
		}
	}

	/// The script and what was recorded.
	pub fn s(&self) -> RefMut<'_, FakeState> {
		self.0.borrow_mut()
	}

	pub fn last(&self) -> AudioConfig {
		self.0.borrow().configs.last().cloned().unwrap_or_else(AudioConfig::off)
	}

	pub fn configs(&self) -> Vec<AudioConfig> {
		self.0.borrow().configs.clone()
	}

	fn event(s: &mut FakeState, kind: i64, a: i64, b: i64, c: i64) {
		let seq = s.event_log.len() as i64 + 1;
		let now = s.now_us;
		s.event_log.push(AudioEvent::new(seq, kind, now, a, b, c));
		s.st.event_seq = s.event_log.len() as i64;
		s.st.now_us = now;
	}

	pub fn advance(&self, d: Duration) {
		let mut s = self.0.borrow_mut();
		s.now_us += d.as_micros() as i64;
		s.st.now_us = s.now_us;
	}

	/// A dropout now: the ring empty (input late with `input`), counted like the native side.
	pub fn dropout(&self, input: bool) {
		let mut s = self.0.borrow_mut();
		Self::dropout_in(&mut s, input);
	}

	fn dropout_in(s: &mut FakeState, input: bool) {
		if s.st.playback != DevState::Running {
			return;
		}
		s.st.underruns += 1;
		Self::event(s, Ev::RING_EMPTY, 48, if input { 4200 } else { 300 }, input as i64);
	}

	/// The period the output runs at, or 0.
	pub fn running_period(&self) -> i64 {
		let s = self.0.borrow();
		if s.st.playback == DevState::Running { s.pending.period } else { 0 }
	}

	/// Applies the last configure (with manual_apply).
	pub fn apply(&self) {
		let mut s = self.0.borrow_mut();
		Self::apply_in(&mut s);
	}

	fn apply_in(s: &mut FakeState) {
		let c = s.pending.clone();
		let (mut cap, mut play) = (DevState::Closed, DevState::Closed);
		let (mut ce, mut pe) = (AudioErr::OK, AudioErr::OK);
		let out_there = c.output.is_empty() || s.outputs.iter().any(|d| d.name == c.output);
		if c.run && c.output_only {
			if s.fail_output || !out_there {
				play = DevState::Failed;
				pe = if out_there { AudioErr::OPEN_PLAYBACK } else { AudioErr::NOT_FOUND };
			} else {
				play = DevState::Running;
			}
		} else if c.run {
			let there = s.inputs.iter().any(|d| d.name == c.input);
			if !there {
				cap = DevState::Failed;
				ce = AudioErr::NOT_FOUND;
			} else if s.mic == Mic::UNDETERMINED || s.mic == Mic::DENIED || s.mic == Mic::RESTRICTED {
				if s.mic == Mic::UNDETERMINED {
					s.mic_requested = true;
				}
				cap = DevState::Failed;
				ce = AudioErr::PERMISSION;
			} else if s.fail_open {
				cap = DevState::Failed;
				ce = AudioErr::OPEN_CAPTURE;
			} else {
				cap = DevState::Running;
			}
			if cap == DevState::Running && c.monitor {
				if s.fail_output || !out_there {
					play = DevState::Failed;
					pe = if out_there { AudioErr::OPEN_PLAYBACK } else { AudioErr::NOT_FOUND };
				} else {
					play = DevState::Running;
				}
			}
		}
		let keep_rec = cap == DevState::Running && s.st.capture == DevState::Running && s.st.record == RecState::On;
		let cr = cap == DevState::Running;
		let pr = play == DevState::Running;
		let min_buf = s.min_buffer.get(&c.output).copied().unwrap_or(0);
		let busy = s.exclusive_busy;
		let gen_ = s.gen_;
		let st = &mut s.st;
		st.config_gen = gen_;
		st.capture = cap;
		st.capture_error = ce;
		st.capture_channels = 2;
		st.capture_rate = if cr { 48000 } else { 0 };
		st.capture_period = if cr { c.period } else { 0 };
		st.capture_buffer = if cr { if c.exclusive { c.period } else { 480 } } else { 0 };
		st.capture_bits = if cr { if c.exclusive { 24 } else { -32 } } else { 0 };
		st.capture_exclusive = cr && c.exclusive;
		st.playback = play;
		st.playback_exclusive = pr && c.exclusive_output && !busy;
		st.playback_excl_result = if pr && c.exclusive_output && busy { crate::EXCL_BUSY } else { 0 };
		st.playback_buffer = if pr { c.period.max(min_buf) } else { 0 };
		st.underruns = 0;
		st.in_ms = if pr { 0.5 } else { 0.0 };
		st.ring_ms = if pr { 2.0 } else { 0.0 };
		st.out_ms = if pr { c.period as f64 / 48.0 } else { 0.0 };
		st.playback_error = pe;
		st.playback_rate = if pr { 48000 } else { 0 };
		st.latency_ms = if pr { 2.5 + c.period as f64 / 48.0 } else { 0.0 };
		st.streaming = pr;
		let was_on = st.record == RecState::On;
		st.record_error = if keep_rec || was_on { AudioErr::OK } else { st.record_error };
		st.record = if keep_rec {
			RecState::On
		} else if was_on {
			RecState::Stopped
		} else {
			st.record
		};
	}

	/// The board went away: the input stops by itself (and is no longer listed).
	pub fn unplug(&self) {
		let mut s = self.0.borrow_mut();
		let name = Self::striso().name;
		s.inputs.retain(|d| d.name != name);
		Self::lose_in(&mut s);
	}

	pub fn plug(&self) {
		let mut s = self.0.borrow_mut();
		let st = Self::striso();
		if !s.inputs.iter().any(|d| d.name == st.name) {
			s.inputs.push(st);
		}
	}

	/// The running input stops by itself (a recording ends with it).
	pub fn lose(&self) {
		let mut s = self.0.borrow_mut();
		Self::lose_in(&mut s);
	}

	fn lose_in(s: &mut FakeState) {
		if s.st.capture != DevState::Running {
			return;
		}
		let rec = s.st.record == RecState::On;
		let st = &mut s.st;
		st.capture = DevState::Lost;
		st.capture_error = AudioErr::LOST;
		st.playback = DevState::Closed;
		st.streaming = false;
		if rec {
			st.record = RecState::Stopped;
			st.record_error = AudioErr::LOST;
		}
	}

	/// The output stops by itself.
	pub fn lose_output(&self) {
		let mut s = self.0.borrow_mut();
		s.st.playback = DevState::Lost;
		s.st.playback_error = AudioErr::LOST;
		s.st.streaming = false;
	}

	/// Input frames pass (levels, recording length); the clock moves on by them. Below the
	/// output's stable_from each call brings a dropout.
	pub fn run(&self, frames: i64, level: f64) {
		let mut s = self.0.borrow_mut();
		if s.st.capture != DevState::Running {
			return;
		}
		s.now_us += frames * 1_000_000 / 48000;
		let min = s.stable_from.get(&s.pending.output).copied();
		if let Some(m) = min
			&& s.st.playback == DevState::Running
			&& s.pending.period < m
		{
			Self::dropout_in(&mut s, false);
		}
		let now = s.now_us;
		let st = &mut s.st;
		st.now_us = now;
		st.level_l = level;
		st.level_r = level;
		st.capture_callbacks += frames / 128;
		if st.record == RecState::On {
			st.record_frames += frames;
		}
	}

	pub fn set_mic(&self, m: i64) {
		let mut s = self.0.borrow_mut();
		s.mic = m;
		s.st.mic_permission = m;
	}

	/// A device is open (the last configure runs one).
	pub fn any_open(&self) -> bool {
		let s = self.0.borrow();
		s.st.capture == DevState::Running || s.st.playback == DevState::Running
	}
}

impl AudioBackend for FakeAudioBackend {
	fn description(&self) -> String {
		"fake audio".into()
	}

	fn init(&self) -> bool {
		let mut s = self.0.borrow_mut();
		s.inited = s.init_ok;
		if s.inited {
			s.st.initialised = true;
			s.st.mic_permission = s.mic;
		}
		s.inited
	}

	fn shutdown(&self) {
		let mut s = self.0.borrow_mut();
		s.shutdown_called = true;
		s.inited = false;
	}

	fn request_devices(&self) {
		let mut s = self.0.borrow_mut();
		s.enumerations += 1;
		s.listed_in = s.inputs.clone();
		s.listed_out = s.outputs.clone();
		s.st.devices_gen += 1;
	}

	fn devices(&self, capture: bool) -> Vec<AudioDevice> {
		let s = self.0.borrow();
		if capture { s.listed_in.clone() } else { s.listed_out.clone() }
	}

	fn configure(&self, c: &AudioConfig) -> i64 {
		let mut s = self.0.borrow_mut();
		s.configs.push(c.clone());
		s.gen_ += 1;
		s.pending = c.clone();
		if !s.manual_apply {
			Self::apply_in(&mut s);
		}
		s.gen_
	}

	fn set_gain(&self, linear: f64) {
		let mut s = self.0.borrow_mut();
		s.gain = linear;
		s.st.gain = linear;
	}

	fn record_start(&self, path: &str) {
		let mut s = self.0.borrow_mut();
		s.record_paths.push(path.to_string());
		if s.st.capture != DevState::Running {
			s.st.record = RecState::Stopped;
			s.st.record_error = AudioErr::NOT_RUNNING;
			return;
		}
		s.st.record = RecState::On;
		s.st.record_error = AudioErr::OK;
		s.st.record_frames = 0;
		s.st.record_bits = if s.st.capture_bits == 24 { 24 } else { -32 };
	}

	fn record_stop(&self) {
		let mut s = self.0.borrow_mut();
		s.record_stops += 1;
		if s.st.record == RecState::On {
			s.st.record = RecState::Idle;
		}
	}

	fn status(&self) -> AudioStatus {
		self.0.borrow().st.clone()
	}

	fn events(&self, after_seq: i64) -> Vec<AudioEvent> {
		self.0.borrow().event_log.iter().filter(|e| e.seq > after_seq).cloned().collect()
	}

	fn documents_dir(&self) -> Option<String> {
		self.0.borrow().documents.clone()
	}

	fn request_mic(&self) {
		self.0.borrow_mut().mic_requested = true;
	}

	fn set_source(&self, src: Option<Rc<dyn OutputSource>>) -> i32 {
		let mut s = self.0.borrow_mut();
		s.source_sets += 1;
		if s.source_busy > 0 {
			s.source_busy -= 1;
			(s.source_fn, s.source_user) = (0, 0);
			s.source.after(src, false);
			return SA_ERR_BUSY;
		}
		(s.source_fn, s.source_user) = src.as_ref().map_or((0, 0), |x| x.source());
		s.source.after(src, true);
		0
	}
}
