//! The measurements. Each runs the app's own audio engine (striso_audio, the native library) and
//! its Through PC state machine (ThroughPc, BoardAudioLink), with the probe on: the native
//! callbacks' timing marks and taps, plus the board's console (the latency marker). Nothing here
//! makes a sound: every real output is opened only to play digital silence, the native silence
//! guard forces every output sample to 0 and counts any that was not, and a run fails if one was.
//!
//! Every number in a result says how it was obtained:
//!   measured   from clocks and the audio itself (the marker, the devices' own timestamps)
//!   reported   what a device or the board says about itself (a stream latency, a ring level)
//!   estimated  a model where nothing better is available (named in the result)
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::Local;
use futures::FutureExt;
use serde_json::{Map, Value, json};
use striso_audio::{
	AudioBackend, AudioConfig, AudioDevice, AudioPrefs, AudioStatus, AudioTransport, AutoBuffer, AutoMemory, BoardAudioLink, DevState,
	DropSide, NativeAudioBackend, ThroughPc, ThroughPcOptions, ThroughState, gain_of,
};
use striso_proto::rt::{Rt, Task};
use striso_proto::usb_audio_stats::UsbAudioStats;

use crate::console::{BoardConsole, Exchange, MarkerReply};
use crate::marker::{Find, MarkerHit, channel_of, find_marker};
use crate::report::TIME_FORMAT;
use crate::stats::{how, median, r3, st};
use crate::timing::{CaptureTimeline, PlayTimeline};

/// A real output stays open at most this long per run (the brief: 30 s of silence).
pub const MAX_OUTPUT_SECONDS: f64 = 30.0;

pub struct BenchEnv {
	pub audio: Rc<NativeAudioBackend>,
	pub board: Option<Rc<dyn BoardConsole>>,
	/// The null backend and a simulated board: deterministic, no hardware.
	pub sim: bool,
	/// The user's audio settings (read only: never written back).
	pub prefs: AudioPrefs,
	pub log: Rc<dyn Fn(&str)>,
	pub rt: Rt,
}

impl BenchEnv {
	pub fn clock(&self) -> i64 {
		self.audio.clock_us()
	}

	async fn sleep(&self, ms: u64) {
		self.rt.sleep(Duration::from_millis(ms)).await;
	}

	/// Polls `ok` every 20 ms for at most `ms`.
	async fn until(&self, ok: impl Fn() -> bool, ms: u128) -> bool {
		let t = Instant::now();
		while !ok() {
			if t.elapsed().as_millis() > ms {
				return false;
			}
			self.sleep(20).await;
		}
		true
	}
}

fn ms_of(us: f64) -> f64 {
	us / 1000.0
}

/// The board's buffer before a packet as the app reckons it (through_pc.rs, Breakdown): a sample
/// waits about its level less half a packet, then the packet is armed for the next frame (1 ms)
/// and crosses the bus (0.23 ms). Reported (the level is the board's own).
pub fn board_part_ms(level: f64) -> f64 {
	(level - 24.0).max(0.0) / 48.0 + 1.23
}

fn transport_name(t: AudioTransport) -> &'static str {
	match t {
		AudioTransport::Unknown => "unknown",
		AudioTransport::Usb => "usb",
		AudioTransport::Bluetooth => "bluetooth",
		AudioTransport::Builtin => "builtin",
		AudioTransport::Hdmi => "hdmi",
		AudioTransport::Virtual => "virtual",
		AudioTransport::Thunderbolt => "thunderbolt",
		AudioTransport::Pci => "pci",
	}
}

fn side_name(s: DropSide) -> &'static str {
	match s {
		DropSide::Board => "board",
		DropSide::Input => "input",
		DropSide::Output => "output",
	}
}

/// One channel of a tap, in chunks, by device frame (trimmed as a long run goes on).
#[derive(Default)]
pub struct TapStore {
	chunks: Vec<(i64, Vec<f32>)>,
}

impl TapStore {
	pub fn first(&self) -> Option<i64> {
		self.chunks.first().map(|c| c.0)
	}

	pub fn end(&self) -> i64 {
		self.chunks.last().map_or(0, |c| c.0 + c.1.len() as i64)
	}

	pub fn clear(&mut self) {
		self.chunks.clear();
	}

	pub fn add(&mut self, frame: i64, x: Vec<f32>) {
		self.chunks.push((frame, x));
	}

	/// Frames [from, to) (zeros where nothing is kept).
	pub fn slice(&self, from: i64, to: i64) -> Vec<f32> {
		let mut out = vec![0f32; (to - from).max(0) as usize];
		for (f, x) in &self.chunks {
			let lo = from.max(*f);
			let hi = to.min(f + x.len() as i64);
			for i in lo..hi {
				out[(i - from) as usize] = x[(i - f) as usize];
			}
		}
		out
	}

	pub fn trim_before(&mut self, frame: i64) {
		self.chunks.retain(|c| c.0 + c.1.len() as i64 >= frame);
	}
}

/// Collects the probe's taps and marks while a run goes on (every 20 ms).
pub struct ProbeCollector {
	audio: Rc<NativeAudioBackend>,
	pub cap: RefCell<CaptureTimeline>,
	pub play: RefCell<PlayTimeline>,
	/// The right channel (the marker's) of each tap: input [0], output before its gain [1].
	pub taps: RefCell<[TapStore; 2]>,
	tap_session: RefCell<[i64; 2]>,
	timer: RefCell<Option<Task<()>>>,
}

impl ProbeCollector {
	pub fn new(audio: Rc<NativeAudioBackend>, in_rate: f64, out_rate: f64) -> Rc<Self> {
		Rc::new(Self {
			audio,
			cap: RefCell::new(CaptureTimeline::new(in_rate)),
			play: RefCell::new(PlayTimeline::new(out_rate)),
			taps: RefCell::new([TapStore::default(), TapStore::default()]),
			tap_session: RefCell::new([-1, -1]),
			timer: RefCell::new(None),
		})
	}

	pub fn start(self: &Rc<Self>, rt: &Rt) {
		self.audio.probe(true);
		let me = Rc::downgrade(self);
		*self.timer.borrow_mut() = Some(rt.periodic(Duration::from_millis(20), move || {
			if let Some(p) = me.upgrade() {
				p.drain();
			}
		}));
	}

	pub fn drain(&self) {
		let marks = self.audio.probe_marks();
		self.cap.borrow_mut().add(&marks);
		self.play.borrow_mut().add(&marks);
		for k in 0..2 {
			let Some(a) = self.audio.probe_audio(k as i32) else { continue };
			let mut taps = self.taps.borrow_mut();
			let mut ses = self.tap_session.borrow_mut();
			if a.session != ses[k] {
				ses[k] = a.session;
				taps[k].clear();
			}
			taps[k].add(a.first_frame, channel_of(&a.samples, 1));
		}
	}

	pub fn stop(&self) {
		self.timer.borrow_mut().take();
		self.drain();
		self.audio.probe(false);
	}

	/// The marker in tap `k` between device frames `from` and `to`.
	pub fn find(&self, k: usize, from: i64, to: i64) -> Option<(f64, MarkerHit)> {
		let x = self.taps.borrow()[k].slice(from, to);
		find_marker(&x, Find::default()).map(|h| (from as f64 + h.at, h))
	}
}

/// The console's one-way time (us): half of each echo's round trip less what the board held it.
/// Returns (one-way us, round trips ms, transits ms).
pub async fn console_latency(rt: &Rt, b: &dyn BoardConsole, n: usize) -> (f64, Vec<f64>, Vec<f64>) {
	let (mut rtt, mut transit) = (Vec::new(), Vec::new());
	for _ in 0..n {
		let e = b.echo().await;
		if let Some(held) = e.reply {
			rtt.push(ms_of(e.rtt_us() as f64));
			transit.push(ms_of((e.rtt_us() - held) as f64));
		}
		rt.sleep(Duration::from_millis(7)).await;
	}
	let owd = if transit.is_empty() { f64::NAN } else { median(transit.iter().copied()) * 1000.0 / 2.0 };
	(owd, rtt, transit)
}

fn capture_info(s: &AudioStatus) -> Map<String, Value> {
	let v = json!({
		"exclusive": s.capture_exclusive,
		"bits": s.capture_bits,
		"rate": s.capture_rate,
		"buffer_frames": s.capture_buffer,
		"device_min_frames": s.capture_dev_min,
		"stream_latency_frames_reported": s.capture_stream_latency,
	});
	v.as_object().cloned().unwrap_or_default()
}

fn board_stats_json(s: Option<&UsbAudioStats>) -> Value {
	match s {
		None => json!({"available": false}),
		Some(s) => json!({
			"available": true,
			"streaming": s.streaming,
			"sent": s.sent,
			"missed": s.missed,
			"host_skipped": s.host_skipped,
			"underruns": s.underruns,
			"overruns": s.overruns,
			"not_ready": s.not_ready,
			"ring_target": s.ring_target,
			"ring_filtered": s.ring_filtered,
			"ring_min": s.ring_min,
			"ring_max": s.ring_max,
			"rate_hz": s.rate_hz,
			"sof_late": s.sof_late,
			"blocks_lost": s.blocks_lost,
			"cpu_percent": s.cpu_percent,
		}),
	}
}

fn obj(v: Value) -> Map<String, Value> {
	match v {
		Value::Object(m) => m,
		_ => Map::new(),
	}
}

// ------------------------------------------------------------------------------------- usb-in

/// One marker: everything measured about it.
#[derive(Clone, Debug)]
pub struct UsbInTrial {
	pub sent_us: i64,
	pub written_us: i64,
	pub reply_us: i64,
	pub reply: MarkerReply,
	pub frame: Option<f64>,
	pub score: Option<f64>,
	pub cb_us: Option<f64>,
	pub dev_us: Option<f64>,
	pub owd_us: f64,
}

impl UsbInTrial {
	/// The marker's packet on the bus, on the host's clock: the command reached the board one
	/// console transit after it was sent, and the board measured the rest.
	pub fn bus_us(&self) -> f64 {
		self.sent_us as f64 + self.owd_us + self.reply.bus_us.unwrap_or(0) as f64
	}

	pub fn found(&self) -> bool {
		self.frame.is_some() && self.cb_us.is_some()
	}

	/// Bus to the app's capture callback.
	pub fn usb_in_ms(&self) -> Option<f64> {
		if self.found() { self.cb_us.map(|cb| ms_of(cb - self.bus_us())) } else { None }
	}

	pub fn bus_to_device_ms(&self) -> Option<f64> {
		self.dev_us.map(|d| ms_of(d - self.bus_us()))
	}

	pub fn device_to_callback_ms(&self) -> Option<f64> {
		match (self.dev_us, self.cb_us) {
			(Some(d), Some(c)) => Some(ms_of(c - d)),
			_ => None,
		}
	}
}

/// The usb-in analysis (pure: also fed by the simulation and the tests).
pub fn usb_in_summary(trials: &[UsbInTrial], rtt_ms: &[f64], transit_ms: &[f64], owd_us: f64) -> Value {
	let sent: Vec<&UsbInTrial> = trials.iter().filter(|t| t.reply.sent()).collect();
	let found: Vec<&UsbInTrial> = sent.iter().copied().filter(|t| t.found()).collect();
	let lat: Vec<f64> = found.iter().filter_map(|t| t.usb_in_ms()).collect();
	let levels: Vec<f64> = sent.iter().map(|t| t.reply.level.unwrap_or(0) as f64).collect();
	let score_min = found.iter().filter_map(|t| t.score).reduce(f64::min).map(r3);
	json!({
		"markers": {
			"asked": trials.len(),
			"sent": sent.len(),
			"found": found.len(),
			"lost": trials.iter().filter(|t| t.reply.status == "lost").count(),
			"not_streaming": trials.iter().filter(|t| t.reply.status == "not streaming").count(),
			"score_min": score_min,
		},
		"console": {
			"echoes": rtt_ms.len(),
			"rtt_ms": st(rtt_ms.iter().copied()),
			"transit_ms": st(transit_ms.iter().copied()),
			"one_way_ms": if owd_us.is_finite() { json!(r3(owd_us / 1000.0)) } else { Value::Null },
		},
		"usb_in_ms": how("measured: the marker packet on the bus (command sent + console one-way + the board's own time from the command to the marker's IN transfer) to the start of the app's capture callback that carried it", lat),
		"bus_to_device_timestamp_ms": how("measured: to the input driver's own time of that frame (WASAPI QPC position, Core Audio host time)", found.iter().filter_map(|t| t.bus_to_device_ms())),
		"device_timestamp_to_callback_ms": how("measured on the host clock alone (no console uncertainty)", found.iter().filter_map(|t| t.device_to_callback_ms())),
		"board_command_to_bus_ms": how("measured by the board (DWT): OUT packet of the command to the marker's IN transfer", sent.iter().map(|t| t.reply.bus_us.unwrap_or(0) as f64 / 1000.0)),
		"board_ring_level_frames": how("reported by the board: its ring before the marker's packet", levels.iter().copied()),
		"board_part_ms": how("reported: a synth sample's wait in the board's ring ((level - 24) / 48) + 1.23 ms packet and bus (doc/usb_audio.md)", levels.iter().map(|&l| board_part_ms(l))),
		"synth_to_app_ms": how("board part (reported) + usb_in (measured), per marker", found.iter().filter_map(|t| t.usb_in_ms().map(|u| board_part_ms(t.reply.level.unwrap_or(0) as f64) + u))),
	})
}

/// A scratch folder (removed by the caller).
fn scratch() -> std::path::PathBuf {
	let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
	let d = std::env::temp_dir().join(format!("striso_bench_{}_{nanos}", std::process::id()));
	let _ = std::fs::create_dir_all(&d);
	d
}

/// Opens the Striso's input as the app does (ThroughPc, Through PC off), exclusive or shared,
/// and sends `n` markers.
pub async fn run_usb_in(env: &BenchEnv, exclusive: bool, n: usize) -> Value {
	let Some(b) = env.board.clone() else { return json!({"skipped": "no board console"}) };
	// Through PC off: the app opens the input alone for a recording (into a scratch folder, deleted)
	let tmp = scratch();
	let dir = tmp.to_string_lossy().into_owned();
	let log = env.log.clone();
	let pc = ThroughPc::new(ThroughPcOptions {
		backend: Some(env.audio.clone()),
		prefs: AudioPrefs { through: false, exclusive, ..env.prefs.clone() },
		log: Some(Box::new(move |s: &str| log(&format!("  {s}")))),
		recordings_dir: Some(Box::new(move || dir.clone())),
		rt: Some(env.rt.clone()),
		..ThroughPcOptions::default()
	});
	pc.start();
	pc.start_recording();
	let ok = env.until(|| pc.state() == ThroughState::Running && pc.st().capture_rate > 0, 10000).await;
	if !ok {
		let why = pc.message();
		pc.dispose();
		let _ = std::fs::remove_dir_all(&tmp);
		return json!({"skipped": format!("the Striso input did not open: {why}")});
	}
	let st0 = pc.st();
	let probe = ProbeCollector::new(env.audio.clone(), st0.capture_rate as f64, 48000.0);
	probe.start(&env.rt);
	env.sleep(400).await;
	let before = b.usb_stats().await;
	let (owd, rtt, transit) = console_latency(&env.rt, b.as_ref(), 20).await;
	let mut exchanges = Vec::new();
	for i in 0..n as u64 {
		exchanges.push(b.marker().await);
		env.sleep(40 + (i * 7) % 23).await; // spread over the frame phase
	}
	env.sleep(300).await;
	probe.stop();
	let after = b.usb_stats().await;
	let st = pc.st();
	pc.stop_recording();
	env.sleep(200).await;
	pc.dispose();
	let _ = std::fs::remove_dir_all(&tmp);
	let mut out = Vec::new();
	for e in exchanges {
		let r = e.reply.clone().unwrap_or_else(|| MarkerReply::status_only(0, "no reply"));
		let (mut frame, mut score, mut cb, mut dev) = (None, None, None, None);
		if r.sent()
			&& let Some(from) = probe.cap.borrow().frame_at(e.sent_us)
			&& let Some((f, h)) = probe.find(0, from, from + (0.25 * st0.capture_rate as f64).round() as i64)
		{
			frame = Some(f);
			score = Some(h.score);
			cb = probe.cap.borrow().callback_us(f).map(|v| v as f64);
			dev = probe.cap.borrow().device_us(f);
		}
		out.push(UsbInTrial {
			sent_us: e.sent_us,
			written_us: e.written_us,
			reply_us: e.reply_us,
			reply: r,
			frame,
			score,
			cb_us: cb,
			dev_us: dev,
			owd_us: owd,
		});
	}
	let mut m = Map::new();
	m.insert("mode".into(), json!(if exclusive { "exclusive" } else { "shared" }));
	let mut cap = capture_info(&st);
	cap.insert("exclusive_asked".into(), json!(exclusive));
	m.insert("capture".into(), Value::Object(cap));
	m.extend(obj(usb_in_summary(&out, &rtt, &transit, owd)));
	m.insert("input_discontinuities".into(), json!(probe.cap.borrow().discontinuities()));
	m.insert("probe_lost".into(), json!(st.probe_lost));
	m.insert("board_before".into(), board_stats_json(before.as_ref()));
	m.insert("board_during".into(), board_stats_json(after.as_ref()));
	Value::Object(m)
}

// ------------------------------------------------------------------------------------- out

pub fn output_name_of(outs: &[AudioDevice], chosen: Option<&str>) -> String {
	match chosen {
		Some(c) if outs.iter().any(|d| d.name == c) => c.to_string(),
		_ => outs.iter().find(|d| d.is_default).map_or(String::new(), |d| d.name.clone()),
	}
}

async fn devices(env: &BenchEnv) -> Vec<AudioDevice> {
	let a = &env.audio;
	let g = a.status().devices_gen;
	a.request_devices();
	env.until(|| a.status().devices_gen != g, 5000).await;
	a.devices(false)
}

/// Opens the output alone and plays silence (the guard on) for `seconds`: its latency by its own
/// clock, per share mode and buffer size. `periods`: frames, or 0 for Auto (what the app's Auto
/// starts this output at).
pub async fn run_out(env: &BenchEnv, modes: &[bool], periods: &[i64], seconds: f64) -> Result<Value, String> {
	let a = env.audio.clone();
	a.silence_guard(true);
	if !a.init() {
		return Ok(json!({"skipped": "the audio system did not start"}));
	}
	let outs = devices(env).await;
	let name = output_name_of(&outs, env.prefs.output.as_deref());
	let dev = outs.iter().find(|d| d.name == name).cloned();
	let busy = a.output_busy(&name);
	let mut results = Vec::new();
	let mut notes = Vec::new();
	let mut open_seconds = 0.0;
	for &excl in modes {
		if excl && !cfg!(windows) && !env.sim {
			notes.push("exclusive mode is Windows only".to_string());
			continue;
		}
		if excl && busy > 0 {
			notes.push(format!(
				"exclusive skipped: {busy} other program{} playing to \"{name}\" (never taken from them); measured shared only",
				if busy == 1 { "" } else { "s" }
			));
			continue;
		}
		for &p0 in periods {
			if open_seconds + seconds > MAX_OUTPUT_SECONDS {
				notes.push(format!("stopped: the output was open {open_seconds:.1} s (at most {MAX_OUTPUT_SECONDS} s per run)"));
				break;
			}
			let mut p = p0;
			if p0 == 0 {
				let mut ab = AutoBuffer::default();
				let key = format!(
					"{}|{}",
					dev.as_ref().map_or("default".to_string(), |d| d.id.clone()),
					if excl { "exclusive" } else { "shared" }
				);
				let mem = env.prefs.auto_memory.get(&key).copied().unwrap_or(AutoMemory::NONE);
				ab.step(Local::now(), &key, &mem, false, 0, 0.0, 0, if excl { dev.as_ref().map_or(0, |d| d.dev_min) } else { 0 });
				p = ab.current;
			}
			if !a.status().silence_guard {
				return Err("the silence guard is off: refusing to open an output".into());
			}
			let gen_ = a.configure(&AudioConfig {
				run: true,
				output: name.clone(),
				period: p,
				exclusive_output: excl,
				output_only: true,
				..AudioConfig::default()
			});
			let opened = env.until(|| a.status().config_gen - gen_ >= 0 && a.status().playback != DevState::Closed, 5000).await;
			let s0 = a.status();
			if !opened || s0.playback != DevState::Running {
				results.push(json!({"exclusive_asked": excl, "period_asked": p, "auto": p0 == 0, "error": format!("the output did not open ({})", s0.playback_result)}));
				continue;
			}
			let probe = ProbeCollector::new(a.clone(), 48000.0, s0.playback_rate as f64);
			probe.start(&env.rt);
			let t = Instant::now();
			env.sleep((seconds * 1000.0).round() as u64).await;
			probe.stop();
			let s = a.status();
			a.configure(&AudioConfig::off());
			env.until(|| a.status().playback == DevState::Closed, 3000).await;
			open_seconds += t.elapsed().as_secs_f64();
			let play = probe.play.borrow();
			let lat = play.first_frame_latencies();
			let rate = if s.playback_rate > 0 { s.playback_rate } else { 48000 } as f64;
			let reported_dev = s.playback_stream_latency as f64 / rate * 1000.0;
			let mean = if play.callbacks.is_empty() {
				0.0
			} else {
				play.callbacks.iter().map(|m| m.n as f64).sum::<f64>() / play.callbacks.len() as f64 / 2.0 / rate * 1000.0
			};
			if s.silence_violations != 0 {
				return Err(format!("silence guard: {} non-zero output samples were forced to 0", s.silence_violations));
			}
			let mac = cfg!(target_os = "macos");
			let mut m = Map::new();
			m.insert("exclusive_asked".into(), json!(excl));
			m.insert("exclusive".into(), json!(s.playback_exclusive));
			if excl && !s.playback_exclusive {
				let why = if s.playback_excl_result == striso_audio::EXCL_BUSY {
					"another program holds it exclusively".to_string()
				} else {
					format!("it would not open exclusively ({})", s.playback_excl_result)
				};
				m.insert("shared_because".into(), json!(why));
			}
			m.insert("period_asked".into(), json!(p));
			m.insert("auto".into(), json!(p0 == 0));
			m.insert("rate".into(), json!(rate as i64));
			m.insert("buffer_frames".into(), json!(s.playback_buffer));
			m.insert("device_min_frames".into(), json!(s.playback_dev_min));
			m.insert("callback_frames".into(), st(play.callbacks.iter().map(|m| m.n as f64)));
			m.insert("callbacks".into(), json!(play.callbacks.len()));
			let how_lat = if mac {
				"measured: callback to Core Audio's presentation time of its first frame"
			} else {
				"measured: callback to when its first frame plays, by the output's own clock (IAudioClock position and its QPC time)"
			};
			m.insert("first_frame_latency_ms".into(), how(how_lat, lat.iter().copied()));
			m.insert(
				"mean_sample_latency_ms".into(),
				if lat.is_empty() {
					Value::Null
				} else {
					json!(r3(median(lat.iter().copied()) + mean + if mac { reported_dev } else { 0.0 }))
				},
			);
			m.insert("reported_stream_latency_ms".into(), json!(r3(reported_dev)));
			m.insert("reported_out_ms".into(), json!(r3(s.out_ms)));
			if mac {
				m.insert(
					"note".into(),
					json!("macOS: mean_sample_latency adds the reported device + stream + safety latency (after presentation)"),
				);
			}
			m.insert("clock".into(), json!(s.playback_clock));
			m.insert("silence_violations".into(), json!(s.silence_violations));
			m.insert("cpu_playback_busy_percent".into(), Value::Null);
			results.push(Value::Object(m));
		}
	}
	a.shutdown();
	Ok(json!({
		"output": name,
		"transport": dev.map(|d| transport_name(d.transport)),
		"other_programs_playing": busy,
		"configs": results,
		"output_open_s": r3(open_seconds),
		"notes": notes,
	}))
}

// ------------------------------------------------------------------------------------- through

struct Cpu {
	wall: i64,
	cpu_cap: i64,
	cpu_play: i64,
	busy_cap: i64,
	busy_play: i64,
}

impl Cpu {
	fn new(wall: i64, s: &AudioStatus) -> Self {
		Self { wall, cpu_cap: s.cpu_capture_us, cpu_play: s.cpu_playback_us, busy_cap: s.busy_capture_us, busy_play: s.busy_playback_us }
	}

	fn pct(a: i64, b: i64, wall: i64) -> f64 {
		if wall <= 0 { 0.0 } else { r3(((b - a) & 0xFFFF_FFFF) as f64 / wall as f64 * 100.0) }
	}

	fn to(&self, e: &Cpu) -> Value {
		let w = e.wall - self.wall;
		json!({
			"how": "measured: CPU time of each device thread (GetThreadTimes; thread CPU clock on macOS, coarse on Windows: 15.6 ms ticks) and time inside this library's callbacks, over the run",
			"capture_thread_percent": Self::pct(self.cpu_cap, e.cpu_cap, w),
			"playback_thread_percent": Self::pct(self.cpu_play, e.cpu_play, w),
			"capture_callbacks_percent": Self::pct(self.busy_cap, e.busy_cap, w),
			"playback_callbacks_percent": Self::pct(self.busy_play, e.busy_play, w),
		})
	}
}

/// The markers followed through the whole path: bus -> input -> ring -> output -> plays.
#[derive(Default)]
struct Follow {
	pending: Vec<Exchange<MarkerReply>>,
	/// what the app showed (Setup > Audio) when each marker was sent
	shown: Vec<(i64, f64)>,
	e2e: Vec<f64>,
	in_part: Vec<f64>,
	ring_part: Vec<f64>,
	out_part: Vec<f64>,
	levels: Vec<f64>,
	shown_diff: Vec<f64>,
	found: usize,
	found_out: usize,
}

impl Follow {
	fn follow(&mut self, e: &Exchange<MarkerReply>, probe: &ProbeCollector, owd: f64, in_rate: f64, out_rate: f64) {
		let Some(r) = e.reply.as_ref().filter(|r| r.sent()) else { return };
		let bus = e.sent_us as f64 + owd + r.bus_us.unwrap_or(0) as f64;
		let Some(from) = probe.cap.borrow().frame_at(e.sent_us) else { return };
		let Some((fi, _)) = probe.find(0, from, from + (0.25 * in_rate).round() as i64) else { return };
		self.found += 1;
		let cb = probe.cap.borrow().callback_us(fi);
		// the output frame that carried it (the output tap, before the gain)
		let ofrom = probe.play.borrow().callbacks.iter().find(|m| m.t_us >= e.sent_us).map(|m| m.frame);
		let fo = ofrom.and_then(|of| probe.find(1, of, of + (0.4 * out_rate).round() as i64));
		let (Some((fo, _)), Some(cb)) = (fo, cb) else { return };
		let play = probe.play.borrow();
		let ocb = play.callbacks.iter().find(|m| m.frame as f64 <= fo && fo < (m.frame + m.n) as f64).map(|m| m.t_us);
		let (Some(pl), Some(ocb)) = (play.play_us(fo), ocb) else { return };
		self.found_out += 1;
		let level = r.level.unwrap_or(0) as f64;
		self.levels.push(level);
		self.in_part.push(ms_of(cb as f64 - bus));
		self.ring_part.push(ms_of((ocb - cb) as f64));
		self.out_part.push(ms_of(pl - ocb as f64));
		let e2e = board_part_ms(level) + ms_of(pl - bus);
		self.e2e.push(e2e);
		if let Some(&(_, sh)) = self.shown.iter().find(|(s, _)| *s == e.sent_us)
			&& sh > 0.0
		{
			self.shown_diff.push(sh - e2e);
		}
	}

	fn settle(&mut self, all: bool, now: i64, probe: &ProbeCollector, owd: f64, in_rate: f64, out_rate: f64) {
		while !self.pending.is_empty() && (all || now - self.pending[0].sent_us > 800000) {
			let e = self.pending.remove(0);
			self.follow(&e, probe, owd, in_rate, out_rate);
		}
		// a long run keeps the last few seconds of audio only
		if self.pending.is_empty() {
			let mut taps = probe.taps.borrow_mut();
			for (k, t) in taps.iter_mut().enumerate() {
				let keep = (5.0 * if k == 0 { in_rate } else { out_rate }).round() as i64;
				if t.end() > keep {
					let end = t.end();
					t.trim_before(end - keep);
				}
			}
			let mut play = probe.play.borrow_mut();
			if play.callbacks.len() > 20000 {
				let cut = play.callbacks.len() - 4000;
				play.callbacks.drain(..cut);
			}
		}
	}
}

/// Through PC as the app runs it (Auto buffer, the user's exclusive settings, the board's Auto
/// buffer through BoardAudioLink) with the output gain at 0 and the silence guard on, for
/// `seconds`, a marker every `marker_every` s followed through to the output. `board_targets`: a
/// fixed sequence of board ring targets instead of Auto, each for `seconds` (the Stct sweep).
pub async fn run_through(
	env: &BenchEnv,
	seconds: f64,
	marker_every: f64,
	board_targets: Option<&[i64]>,
	label: &str,
) -> Result<Value, String> {
	let a = env.audio.clone();
	let b = env.board.clone();
	a.silence_guard(true);
	// never take an output another program is playing to
	if !a.init() {
		return Ok(json!({"skipped": "the audio system did not start"}));
	}
	let outs = devices(env).await;
	let name = output_name_of(&outs, env.prefs.output.as_deref());
	let busy = a.output_busy(&name);
	let excl_out = env.prefs.exclusive_output && busy <= 0;
	let mut notes = Vec::new();
	if env.prefs.exclusive_output && busy > 0 {
		notes.push(format!("exclusive output not used: {busy} other program{} playing to \"{name}\"", if busy == 1 { "" } else { "s" }));
	}
	let log_lines = Rc::new(RefCell::new(Vec::<String>::new()));
	let (ll, lg) = (log_lines.clone(), env.log.clone());
	let pc = ThroughPc::new(ThroughPcOptions {
		backend: Some(a.clone()),
		prefs: AudioPrefs {
			through: true,
			gain_db: AudioPrefs::MIN_DB,
			exclusive_output: excl_out,
			board_buffer: board_targets.and_then(|t| t.first().copied()).unwrap_or(env.prefs.board_buffer),
			..env.prefs.clone()
		},
		log: Some(Box::new(move |s: &str| {
			ll.borrow_mut().push(s.to_string());
			lg(&format!("  {s}"));
		})),
		rt: Some(env.rt.clone()),
		..ThroughPcOptions::default()
	});
	if gain_of(pc.prefs().gain_db) != 0.0 {
		return Err("through: the gain is not 0".into());
	}
	let running = Rc::new(Cell::new(true));
	let board_stats: Rc<RefCell<Vec<(i64, UsbAudioStats)>>> = Rc::new(RefCell::new(Vec::new()));
	pc.start();
	let ok = env.until(|| pc.playing() && pc.st().streaming, 15000).await;
	if !ok {
		let why = format!("{} {}", pc.message(), pc.output_note().unwrap_or_default());
		pc.dispose();
		return Ok(json!({"skipped": format!("Through PC did not start: {why}")}));
	}
	if !a.status().silence_guard || a.status().gain != 0.0 {
		pc.dispose();
		return Err("through: the silence guard is off or the gain is not 0".into());
	}
	let mut link_task = None;
	let mut link: Option<Rc<BoardAudioLink>> = None;
	if let Some(b) = b.clone() {
		let (b1, b2, r, lg, bs, p) = (b.clone(), b.clone(), running.clone(), env.log.clone(), board_stats.clone(), pc.clone());
		let mut l = BoardAudioLink::new(
			env.rt.clone(),
			pc.clone(),
			Box::new(move || {
				let b = b1.clone();
				async move { b.usb_stats().await }.boxed_local()
			}),
			Box::new(move |v| {
				let b = b2.clone();
				async move { b.set_target(v).await }.boxed_local()
			}),
			Box::new(move || r.get()),
			Box::new(move |s: &str| lg(&format!("  {s}"))),
		);
		l.on_stats = Some(Box::new(move |s: &UsbAudioStats| bs.borrow_mut().push((p.board_target_wanted(), s.clone()))));
		let l = Rc::new(l);
		let l2 = l.clone();
		link_task = Some(env.rt.spawn(async move { l2.run().await }));
		link = Some(l);
	}
	let st0 = pc.st();
	let (in_rate, out_rate) = (st0.capture_rate as f64, st0.playback_rate as f64);
	let probe = ProbeCollector::new(a.clone(), in_rate, out_rate);
	probe.start(&env.rt);
	let c0 = Cpu::new(a.clock_us(), &a.status());
	let mut markers = 0usize;
	let owd = match &b {
		None => f64::NAN,
		Some(b) => console_latency(&env.rt, b.as_ref(), 10).await.0,
	};
	let mut fl = Follow::default();
	let targets: Vec<i64> = board_targets.map_or(vec![0], <[i64]>::to_vec);
	let mut per_target = Vec::new();
	for &tgt in &targets {
		if board_targets.is_some() {
			pc.set_board_buffer(tgt);
			env.sleep(4500).await; // the link sets it at its next poll; the change itself may prime once
		}
		let from = board_stats.borrow().len();
		let t = Instant::now();
		let mut next_mark = 0.5;
		while t.elapsed().as_secs_f64() < seconds {
			if let Some(b) = &b
				&& marker_every > 0.0
				&& t.elapsed().as_secs_f64() >= next_mark
			{
				let e = b.marker().await;
				markers += 1;
				fl.shown.push((e.sent_us, pc.breakdown().total()));
				fl.pending.push(e);
				next_mark += marker_every;
			}
			env.sleep(25).await;
			fl.settle(false, a.clock_us(), &probe, owd, in_rate, out_rate);
		}
		if board_targets.is_some() {
			let bs = board_stats.borrow();
			let win: Vec<&UsbAudioStats> = bs[from..].iter().filter(|e| e.0 == tgt).map(|e| &e.1).collect();
			per_target.push(json!({
				"target": tgt,
				"polls": win.len(),
				"underruns": win.iter().map(|s| s.underruns.unwrap_or(0)).sum::<i64>(),
				"host_skipped": win.iter().map(|s| s.host_skipped.unwrap_or(0)).sum::<i64>(),
				"not_ready": win.iter().map(|s| s.not_ready.unwrap_or(0)).sum::<i64>(),
				"ring_min": win.iter().map(|s| s.ring_min.unwrap_or(999)).min(),
				"synth_blocks_lost_since_boot": win.last().and_then(|s| s.blocks_lost),
			}));
		}
	}
	env.sleep(900).await;
	probe.drain();
	fl.settle(true, a.clock_us(), &probe, owd, in_rate, out_rate);
	probe.stop();
	let c1 = Cpu::new(a.clock_us(), &a.status());
	let st = pc.st();
	let (period, auto, board_wanted) = (pc.period(), pc.prefs().is_auto(), pc.board_target_wanted());
	let bd = pc.breakdown();
	let core = pc.core();
	let drops: Map<String, Value> = [DropSide::Board, DropSide::Input, DropSide::Output]
		.into_iter()
		.map(|s| (side_name(s).to_string(), json!(core.dropouts.iter().filter(|d| d.side == s).count())))
		.collect();
	let drop_list: Vec<Value> = core
		.dropouts
		.iter()
		.take(100)
		.map(|d| json!({"at": d.at.format(TIME_FORMAT).to_string(), "side": side_name(d.side), "why": d.why}))
		.collect();
	drop(core);
	running.set(false);
	pc.dispose();
	drop(link_task);
	if st.silence_violations != 0 {
		return Err(format!("silence guard: {} non-zero output samples were forced to 0", st.silence_violations));
	}
	let bs = board_stats.borrow();
	let log = log_lines.borrow();
	let mut m = Map::new();
	m.insert("label".into(), json!(label));
	m.insert("seconds".into(), json!(seconds * targets.len() as f64));
	m.insert("output".into(), json!(name));
	m.insert("exclusive_output_asked".into(), json!(excl_out));
	m.insert("capture".into(), Value::Object(capture_info(&st)));
	m.insert(
		"playback".into(),
		json!({"exclusive": st.playback_exclusive, "rate": st.playback_rate, "buffer_frames": st.playback_buffer, "clock": st.playback_clock}),
	);
	m.insert(
		"auto".into(),
		json!({"buffer_auto": auto, "period_frames": period, "board_target_frames": board_wanted, "board_target_set": link.as_ref().and_then(|l| l.target_set.get())}),
	);
	m.insert("markers".into(), json!({"asked": markers, "found_in_input": fl.found, "followed_to_output": fl.found_out}));
	m.insert(
		"end_to_end_ms".into(),
		how(
			"board part (reported: ring level) + measured: marker on the bus to when its output frame plays by the output's clock",
			fl.e2e.iter().copied(),
		),
	);
	m.insert(
		"parts_ms".into(),
		json!({
			"board": how("reported (ring level)", fl.levels.iter().map(|&l| board_part_ms(l))),
			"usb_in": how("measured: bus to the capture callback", fl.in_part.iter().copied()),
			"ring": how("measured: capture callback to the playback callback that took the marker", fl.ring_part.iter().copied()),
			"out": how("measured: playback callback to when that frame plays (output clock)", fl.out_part.iter().copied()),
		}),
	);
	m.insert(
		"app_shown_minus_measured_ms".into(),
		how(
			"the total the app showed when each marker was sent, minus the measured end to end of that marker",
			fl.shown_diff.iter().copied(),
		),
	);
	m.insert(
		"app_breakdown_ms".into(),
		json!({"how": "what the app shows (Setup > Audio): reported and modelled", "input": r3(bd.input), "ring": r3(bd.ring), "output": r3(bd.output), "usb": r3(bd.usb), "usb_measured": bd.usb_measured, "total": r3(bd.total())}),
	);
	m.insert(
		"dropouts".into(),
		json!({
			"board": drops["board"],
			"input": drops["input"],
			"output": drops["output"],
			"input_discontinuities_reported": st.cap_discontinuities,
			"native": {"underruns": st.underruns, "overruns": st.overruns, "resyncs": st.resyncs, "out_glitches": st.out_glitches, "in_late": st.in_late, "out_late": st.out_late},
			"events": drop_list,
		}),
	);
	m.insert("board_polls".into(), json!(bs.len()));
	m.insert("board_underruns".into(), json!(bs.iter().map(|e| e.1.underruns.unwrap_or(0)).sum::<i64>()));
	m.insert("board_host_skipped".into(), json!(bs.iter().map(|e| e.1.host_skipped.unwrap_or(0)).sum::<i64>()));
	m.insert("board_blocks_lost_since_boot".into(), json!(bs.last().and_then(|e| e.1.blocks_lost)));
	if board_targets.is_some() {
		m.insert("targets".into(), Value::Array(per_target));
	}
	m.insert("cpu".into(), c0.to(&c1));
	m.insert("silence_violations".into(), json!(st.silence_violations));
	m.insert("gain".into(), json!(st.gain));
	m.insert(
		"level_in_peak_hint".into(),
		json!(format!(
			"the board was {} at the end",
			if st.level_l > 0.001 || st.level_r > 0.001 { "playing (input not silent: someone may be playing)" } else { "silent" }
		)),
	);
	m.insert("notes".into(), json!(notes));
	let tail: Vec<&String> = if log.len() > 30 { log[log.len() - 30..].iter().collect() } else { log.iter().collect() };
	m.insert("log_tail".into(), json!(tail));
	Ok(Value::Object(m))
}
