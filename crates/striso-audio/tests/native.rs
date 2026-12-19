//! The native library itself: its self-test (passthrough math, drift servo, resampler, WAV writer,
//! a null-backend session) and the binding through a session on miniaudio's null backend. Opens
//! no real audio device. The library: STRISO_AUDIO_LIB, else the development build (built at
//! the first test when it is not there: support::lib).
mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;
use std::thread::sleep;
use std::time::{Duration, Instant};

use chrono::TimeDelta;
use striso_audio::*;

/// One test at a time: the library is one per process (sa_init is global).
static ONE: Mutex<()> = Mutex::new(());

fn until(b: &NativeAudioBackend, ok: impl Fn(&AudioStatus) -> bool) -> AudioStatus {
	for _ in 0..400 {
		let s = b.status();
		if ok(&s) {
			return s;
		}
		sleep(Duration::from_millis(10));
	}
	b.status()
}

#[test]
fn native_self_test_passes() {
	let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
	let Some(lib) = support::lib() else { return };
	let l = StrisoAudioLib::load(Some(&lib)).expect("the library");
	let dir = support::scratch("striso_audio_selftest");
	let (fails, report) = l.run_selftest(&dir.to_string_lossy());
	println!("{report}");
	let _ = std::fs::remove_dir_all(&dir);
	assert_eq!(fails, 0, "{report}");
}

#[test]
fn the_binding_a_session_on_the_null_backend() {
	let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
	let Some(lib) = support::lib() else { return };
	let b = NativeAudioBackend::try_load(Some(&lib), BACKEND_NULL).expect("the library");
	assert!(b.init());
	let g0 = b.status().devices_gen;
	b.request_devices();
	until(&b, |s| s.devices_gen != g0);
	let ins = b.devices(true);
	let outs = b.devices(false);
	assert!(ins.iter().any(|d| d.name == "NULL Capture Device"));
	assert!(outs.iter().any(|d| d.name == "NULL Playback Device"));
	b.set_gain(0.25);
	let gen_ =
		b.configure(&AudioConfig { run: true, input: "NULL Capture Device".into(), period: 256, monitor: true, ..AudioConfig::default() });
	let mut s = until(&b, |s| s.config_gen >= gen_ && s.capture == DevState::Running && s.playback == DevState::Running);
	assert_eq!(s.capture, DevState::Running);
	assert_eq!(s.capture_rate, 48000);
	assert_eq!(s.gain, 0.25);
	s = until(&b, |s| s.streaming);
	assert!(s.streaming);
	assert!(s.latency_ms > 0.0);

	let dir = support::scratch("striso_audio_ffi");
	let path = dir.join("take ü.wav");
	b.record_start(&path.to_string_lossy());
	until(&b, |s| s.record == RecState::On);
	sleep(Duration::from_millis(300));
	b.record_stop();
	s = until(&b, |s| s.record != RecState::On);
	assert_eq!(s.record, RecState::Idle);
	assert!(s.record_frames > 4800);
	assert!(path.exists(), "UTF-8 file names");
	let bytes = std::fs::read(&path).expect("the file");
	assert_eq!(&bytes[0..4], b"RIFF");
	assert_eq!(&bytes[8..12], b"WAVE");

	// the event log: both devices opened, streaming started; ids and the breakdown
	let evs = b.events(0);
	assert!(evs.iter().any(|e| e.kind == Ev::OPEN));
	assert!(evs.iter().any(|e| e.kind == Ev::STREAM));
	assert!(!ins[0].id.is_empty());
	assert!((s.latency_ms - (s.in_ms + s.ring_ms + s.out_ms)).abs() < 0.01);

	let g2 = b.configure(&AudioConfig::off());
	s = until(&b, |s| s.config_gen >= g2);
	assert_eq!(s.capture, DevState::Closed);
	assert!(b.documents_dir().is_some());
	b.shutdown();
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn exclusive_output_the_library_applies_the_system_volume_shared_windows_does() {
	let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
	let Some(lib) = support::lib() else { return };
	let b = NativeAudioBackend::try_load(Some(&lib), BACKEND_NULL).expect("the library");
	assert!(b.init());
	b.test_output_volume(0.3);
	let mut gen_ = b.configure(&AudioConfig { run: true, exclusive_output: true, output_only: true, ..AudioConfig::default() });
	let mut s = until(&b, |s| s.config_gen >= gen_ && s.playback == DevState::Running && s.playback_volume < 1.0);
	assert!((s.playback_volume - 0.3).abs() < 1e-6);
	b.test_output_volume(0.0);
	s = until(&b, |s| s.playback_volume == 0.0);
	assert_eq!(s.playback_volume, 0.0, "muted, or the slider at 0");
	gen_ = b.configure(&AudioConfig { run: true, output_only: true, ..AudioConfig::default() });
	s = until(&b, |s| s.config_gen >= gen_ && s.playback == DevState::Running && s.playback_volume == 1.0);
	assert_eq!(s.playback_volume, 1.0, "shared: the Windows mixer applies the volume");
	gen_ = b.configure(&AudioConfig::off());
	s = until(&b, |s| s.config_gen >= gen_);
	assert_eq!(s.playback_volume, 1.0);
	b.test_output_volume(-1.0);
	b.shutdown();
}

/// Auto on the real library and its threads (the null backend wakes about every 10 ms, so its
/// periods differ little; what matters here: it tightens without a dropout on a clean system, and
/// backs off when the output's wake-ups come late beyond what the buffer bridges). A CI runner's
/// null playback device wakes late on its own (busy VMs), so "a clean system" does not hold there:
/// skipped on GitHub; the Mac mini and this PC run it.
#[test]
fn auto_on_the_null_backend_tightens_cleanly_backs_off_under_late_callbacks() {
	let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
	if std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true") {
		println!("skipped: a CI runner is no clean system for the null device");
		return;
	}
	let Some(lib) = support::lib() else { return };
	let b = Rc::new(NativeAudioBackend::try_load(Some(&lib), BACKEND_NULL).expect("the library"));
	let logs = Rc::new(RefCell::new(Vec::<String>::new()));
	let saved = Rc::new(RefCell::new(None::<AudioPrefs>));
	let (l, sv) = (logs.clone(), saved.clone());
	let pc = ThroughPc::new(ThroughPcOptions {
		backend: Some(b.clone()),
		prefs: AudioPrefs { through: true, input: Some("NULL Capture Device".into()), ..AudioPrefs::default() },
		log: Some(Box::new(move |s: &str| l.borrow_mut().push(s.to_string()))),
		on_prefs: Some(Box::new(move |p: &AudioPrefs| *sv.borrow_mut() = Some(p.clone()))),
		windows: Some(false),
		auto_timing: AutoTiming {
			tighten: TimeDelta::seconds(2),
			remember: TimeDelta::seconds(4),
			grace: TimeDelta::milliseconds(800),
			backoff_wait: TimeDelta::milliseconds(500),
			..AutoTiming::default()
		},
		..ThroughPcOptions::default()
	});
	let run = |seconds: f64| {
		let end = Instant::now() + Duration::from_secs_f64(seconds);
		while Instant::now() < end {
			sleep(Duration::from_millis(50));
			pc.tick();
		}
	};
	run(13.0);
	let sizes: Vec<String> = logs
		.borrow()
		.iter()
		.filter(|l| l.starts_with("audio: AudioConfig(run"))
		.filter_map(|l| l.split("\", ").nth(2).and_then(|r| r.split(',').next()).map(str::to_string))
		.collect();
	let all = logs.borrow().join("\n");
	assert_eq!(sizes.first().map(String::as_str), Some("256"), "{all}");
	assert!(sizes.iter().any(|s| s == "64"), "tightened all the way on a clean system\n{all}");
	// miniaudio's null playback device sometimes takes an outsized burst right after a start (its
	// timer, not a real device: macOS, and any machine loaded with the other CI jobs at once)
	// (Linux: the CI runs it in a container without real-time scheduling, next to other jobs: its
	// dropouts there are the container's, so only the tightening and its memory are checked)
	let drops: i64 = pc.dropouts_last_minute().values().sum();
	assert!(drops <= 1 || cfg!(target_os = "linux"), "at most one (the null device's) dropout while tightening\n{all}");
	assert!(saved.borrow().as_ref().is_some_and(|p| p.auto_memory.values().any(|m| m.stable.is_some())), "a size remembered as stable");

	// every 10th output wake-up 1-25 ms late: more than the 10 ms the null device bridges
	b.test_jitter(25000, 10, true);
	run(4.0);
	b.test_jitter(0, 0, false);
	let all = logs.borrow().join("\n");
	assert!(all.contains("dropout: output late"), "{all}");
	assert!(all.contains("backing off"), "{all}");
	assert!(saved.borrow().as_ref().is_some_and(|p| p.auto_memory.values().any(|m| m.failed.is_some())));
	assert!(pc.period() > 64);
	pc.dispose();
}
