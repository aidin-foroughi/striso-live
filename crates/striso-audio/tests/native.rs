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
	let (fails, report) = l.testing().expect("the test build of the library").run_selftest(&dir.to_string_lossy());
	println!("{report}");
	let _ = std::fs::remove_dir_all(&dir);
	assert_eq!(fails, 0, "{report}");
}

#[test]
fn the_library_the_app_ships_loads_with_its_midi_and_has_nothing_of_the_test_build() {
	let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
	let Some(lib) = support::shipped_lib() else { return eprintln!("skipped: no striso_audio beside the test build") };
	let l = std::rc::Rc::new(StrisoAudioLib::load(Some(&lib)).expect("the shipped library"));
	let e = l.testing().err().expect("no test functions in the shipped library");
	assert!(e.contains("sa_test_late_buffers"), "{e}");
	let m = NativeMidiBackend::of(&l).expect("its MIDI");
	assert!(m.testing().is_err(), "no MIDI test sinks in the shipped library");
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
fn a_take_survives_auto_during_silence_and_includes_the_next_note_before_switching_routes() {
	let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
	let Some(lib) = support::lib() else { return };
	let b = Rc::new(NativeAudioBackend::try_load(Some(&lib), BACKEND_NULL).expect("the library"));
	let dir = support::scratch("striso_audio_auto_take");
	let folder = dir.to_string_lossy().into_owned();
	let pc = ThroughPc::new(ThroughPcOptions {
		backend: Some(b.clone()),
		prefs: AudioPrefs { through: true, input: Some("NULL Capture Device".into()), ..AudioPrefs::default() },
		recordings_dir: Some(Box::new(move || folder.clone())),
		auto_timing: AutoTiming {
			grace: Duration::from_millis(100),
			tighten: Duration::from_millis(400),
			quiet_for: Duration::from_millis(100),
			..AutoTiming::default()
		},
		..ThroughPcOptions::default()
	});
	let wait = |condition: &dyn Fn() -> bool| {
		let end = Instant::now() + Duration::from_secs(10);
		while !condition() {
			assert!(Instant::now() < end, "timeout during recording, state {:?}", pc.st().record);
			sleep(Duration::from_millis(20));
			pc.tick();
		}
	};
	wait(&|| pc.st().streaming);
	pc.start_recording();
	wait(&|| pc.st().record == RecState::On && pc.st().record_frames >= 4800);
	let path = pc.recording_path().unwrap();
	let size = || std::fs::metadata(&path).unwrap().len();
	let early = size();
	let period = pc.period();
	let wait_for_frames = |frames| {
		wait(&|| {
			assert!(pc.recording() && pc.st().record == RecState::On);
			assert_eq!(pc.period(), period);
			pc.st().record_frames >= frames
		});
	};
	wait_for_frames(57600); // 1.2 s of silence, well past the shortened tightening interval
	let quiet = size();
	assert!(quiet > early);
	let testing = b.library().testing().expect("the test build of the library");
	testing.input(440.0, 0.4);
	wait_for_frames(pc.st().record_frames + 12000);
	pc.set_route(AudioRoute::Source);
	wait(&|| !pc.recording());
	testing.input(0.0, 0.0);
	assert_eq!(pc.last_recording().as_deref(), Some(path.as_str()));
	assert_eq!(pc.record_note(), None);
	pc.dispose();
	let wav = std::fs::read(&path).unwrap();
	assert!(wav.len() as u64 > quiet);
	assert!(wav[1024..4096].iter().all(|&b| b == 0), "silent start");
	assert!(wav[wav.len() - 4096..].iter().any(|&b| b != 0), "note recorded after the silence");
	let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn exclusive_output_the_library_applies_the_system_volume_shared_windows_does() {
	let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
	let Some(lib) = support::lib() else { return };
	let b = NativeAudioBackend::try_load(Some(&lib), BACKEND_NULL).expect("the library");
	assert!(b.init());
	b.library().testing().expect("the test build of the library").output_volume(0.3);
	let mut gen_ = b.configure(&AudioConfig { run: true, exclusive_output: true, output_only: true, ..AudioConfig::default() });
	let mut s = until(&b, |s| s.config_gen >= gen_ && s.playback == DevState::Running && s.playback_volume < 1.0);
	assert!((s.playback_volume - 0.3).abs() < 1e-6);
	b.library().testing().expect("the test build of the library").output_volume(0.0);
	s = until(&b, |s| s.playback_volume == 0.0);
	assert_eq!(s.playback_volume, 0.0, "muted, or the slider at 0");
	gen_ = b.configure(&AudioConfig { run: true, output_only: true, ..AudioConfig::default() });
	s = until(&b, |s| s.config_gen >= gen_ && s.playback == DevState::Running && s.playback_volume == 1.0);
	assert_eq!(s.playback_volume, 1.0, "shared: the Windows mixer applies the volume");
	gen_ = b.configure(&AudioConfig::off());
	s = until(&b, |s| s.config_gen >= gen_);
	assert_eq!(s.playback_volume, 1.0);
	b.library().testing().expect("the test build of the library").output_volume(-1.0);
	b.shutdown();
}

/// Auto on the real library and its threads: the size Auto picks is the one the library opens, and
/// the library's dropouts (late output wake-ups, made by its test hook) reach Auto, which backs off
/// and remembers the size that failed. Nothing here waits for a clean stretch of real time, so a
/// busy machine cannot fail it: its own late wake-ups only add dropouts, and every check holds with
/// more of them. (Tightening after clean playing is the policy's, on fake time: auto_buffer.rs.)
#[test]
fn auto_on_the_null_backend_opens_at_the_remembered_size_backs_off_on_the_library_s_dropouts() {
	let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
	let Some(lib) = support::lib() else { return };
	let b = Rc::new(NativeAudioBackend::try_load(Some(&lib), BACKEND_NULL).expect("the library"));
	let input = AudioPrefs { through: true, input: Some("NULL Capture Device".into()), ..AudioPrefs::default() };
	let timing = AutoTiming {
		tighten: Duration::from_secs(3600),
		remember: Duration::from_secs(3600),
		grace: Duration::from_millis(300),
		backoff_wait: Duration::from_millis(200),
		..AutoTiming::default()
	};
	let open = |prefs: AudioPrefs, logs: Rc<RefCell<Vec<String>>>, saved: Rc<RefCell<Option<AudioPrefs>>>| {
		ThroughPc::new(ThroughPcOptions {
			backend: Some(b.clone()),
			prefs,
			log: Some(Box::new(move |s: &str| logs.borrow_mut().push(s.to_string()))),
			on_prefs: Some(Box::new(move |p: &AudioPrefs| *saved.borrow_mut() = Some(p.clone()))),
			windows: Some(false),
			auto_timing: timing,
			..ThroughPcOptions::default()
		})
	};
	// ticks until `ok` holds (10 s at most)
	let until_pc = |pc: &ThroughPc, what: &str, logs: &Rc<RefCell<Vec<String>>>, ok: &dyn Fn(&ThroughPc) -> bool| {
		let end = Instant::now() + Duration::from_secs(10);
		while !ok(pc) {
			assert!(Instant::now() < end, "waited 10 s for {what}\n{}", logs.borrow().join("\n"));
			sleep(Duration::from_millis(20));
			pc.tick();
		}
	};
	let streaming = |pc: &ThroughPc| pc.core().st.streaming;

	// the null output's key, from a first run
	let logs = Rc::new(RefCell::new(Vec::new()));
	let pc = open(input.clone(), logs.clone(), Rc::new(RefCell::new(None)));
	until_pc(&pc, "the first run streams", &logs, &streaming);
	let key = pc.core().output_key();
	pc.dispose();

	// 64 frames remembered as stable for it: Auto opens the library at 64
	let logs = Rc::new(RefCell::new(Vec::new()));
	let saved = Rc::new(RefCell::new(None::<AudioPrefs>));
	let mut prefs = input;
	prefs.auto_memory.insert(key.clone(), AutoMemory { stable: Some(64), ..AutoMemory::NONE });
	let pc = open(prefs, logs.clone(), saved.clone());
	until_pc(&pc, "the run at 64 streams", &logs, &streaming);
	let sizes: Vec<String> = logs
		.borrow()
		.iter()
		.filter(|l| l.starts_with("audio: AudioConfig(run"))
		.filter_map(|l| l.split("\", ").nth(2).and_then(|r| r.split(',').next()).map(str::to_string))
		.collect();
	assert_eq!(sizes.first().map(String::as_str), Some("64"), "{}", logs.borrow().join("\n"));

	// every 5th output buffer 25 ms late: more than the 10 ms the null device bridges
	let testing = b.library().testing().expect("the test build of the library");
	testing.late_buffers(25000, 5, true);
	let failed =
		|saved: &Rc<RefCell<Option<AudioPrefs>>>| saved.borrow().as_ref().and_then(|p| p.auto_memory.get(&key).and_then(|m| m.failed));
	until_pc(&pc, "Auto to back off", &logs, &|pc| pc.period() > 64 && failed(&saved).is_some());
	testing.late_buffers(0, 0, false);
	let all = logs.borrow().join("\n");
	println!("{all}");
	assert!(all.contains("dropout: output late"), "the library's dropout, logged with its cause\n{all}");
	assert!(all.contains("backing off"), "{all}");
	assert!(pc.dropouts_last_minute().get(&DropSide::Output).copied().unwrap_or(0) > 0, "counted on the output's side\n{all}");
	assert!(failed(&saved).is_some_and(|f| f >= 64), "the size that failed remembered\n{all}");
	pc.dispose();
}
