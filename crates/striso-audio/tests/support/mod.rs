//! What the tests share: the native library (found, or built once), a scratch folder, and the
//! Through PC rig on the fake backend and a fake clock.
#![allow(dead_code)]
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Mutex;

use chrono::{Local, TimeZone};
use std::time::Duration;
use striso_audio::{AudioPrefs, AutoTiming, FakeAudioBackend, ThroughPc, ThroughPcOptions, Time};

/// The repository's root (crates/striso-audio/../..).
pub fn root() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("the repository")
}

/// The library's file name: the one the app ships (striso_audio), or its test build
/// (striso_audio_testing)
pub fn file_name(stem: &str) -> String {
	if cfg!(windows) {
		format!("{stem}.dll")
	} else if cfg!(target_os = "macos") {
		format!("lib{stem}.dylib")
	} else {
		format!("lib{stem}.so")
	}
}

/// Where a development build of the library's test build is.
fn built() -> Vec<PathBuf> {
	let r = root();
	let dir = if cfg!(windows) {
		r.join("build/striso_audio/Release")
	} else if cfg!(target_os = "macos") {
		r.join("native/striso_audio/build/macos")
	} else {
		r.join("build/striso_audio")
	};
	vec![dir.join(file_name("striso_audio_testing"))]
}

static BUILD: Mutex<()> = Mutex::new(());

/// The native library's test build (striso_audio_testing): STRISO_AUDIO_LIB, else a development
/// build, else built now (cmake at -j 4; macOS: native/striso_audio/build_macos.sh). None (the test
/// skips, saying why) when it cannot be had. It runs on miniaudio's null backend in the tests: no
/// real device is opened. The library the app ships is beside it (shipped_lib).
pub fn lib() -> Option<String> {
	if let Ok(p) = std::env::var("STRISO_AUDIO_LIB")
		&& !p.is_empty()
	{
		return Some(p);
	}
	let _g = BUILD.lock().unwrap_or_else(|e| e.into_inner());
	if let Some(p) = built().into_iter().find(|p| p.exists()) {
		return Some(p.to_string_lossy().into_owned());
	}
	let r = root();
	let ok = if cfg!(target_os = "macos") {
		Command::new("sh").arg(r.join("native/striso_audio/build_macos.sh")).status().is_ok_and(|s| s.success())
	} else {
		let b = r.join("build/striso_audio");
		Command::new("cmake")
			.args(["-S"])
			.arg(r.join("native/striso_audio"))
			.arg("-B")
			.arg(&b)
			.arg("-DCMAKE_BUILD_TYPE=Release")
			.status()
			.is_ok_and(|s| s.success())
			&& Command::new("cmake").arg("--build").arg(&b).args(["--config", "Release", "-j", "4"]).status().is_ok_and(|s| s.success())
	};
	if !ok {
		eprintln!("striso_audio could not be built (cmake); set STRISO_AUDIO_LIB");
		return None;
	}
	built().into_iter().find(|p| p.exists()).map(|p| p.to_string_lossy().into_owned())
}

/// The library the app ships (striso_audio), beside the test build lib() found; None when it is not
/// there.
pub fn shipped_lib() -> Option<String> {
	let t = PathBuf::from(lib()?);
	let p = t.parent()?.join(file_name("striso_audio"));
	p.exists().then(|| p.to_string_lossy().into_owned())
}

/// A fresh scratch folder (removed by the caller).
pub fn scratch(name: &str) -> PathBuf {
	static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
	let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
	let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
	let d = std::env::temp_dir().join(format!("{name}-{}-{n}-{nanos}", std::process::id()));
	std::fs::create_dir_all(&d).expect("a scratch folder");
	d
}

/// A fake clock's start: that wall time (now on the monotonic clock).
pub fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Time {
	Time::starting_at(Local.with_ymd_and_hms(y, mo, d, h, mi, s).single().expect("a local time"))
}

/// Through PC on the fake backend and a fake clock.
pub struct Rig {
	pub fake: Rc<FakeAudioBackend>,
	pub pc: ThroughPc,
	pub now: Rc<Cell<Time>>,
	pub board: Rc<Cell<bool>>,
	pub saved: Rc<RefCell<Vec<AudioPrefs>>>,
	pub logs: Rc<RefCell<Vec<String>>>,
	pub warns: Rc<RefCell<Vec<String>>>,
	pub dir: PathBuf,
}

pub struct RigOptions {
	pub prefs: AudioPrefs,
	pub windows: bool,
	pub timing: AutoTiming,
}

impl Default for RigOptions {
	fn default() -> Self {
		Self { prefs: AudioPrefs::default(), windows: true, timing: AutoTiming::default() }
	}
}

impl Rig {
	pub fn new(prefs: AudioPrefs) -> Self {
		Self::with(RigOptions { prefs, ..RigOptions::default() }, |_| {})
	}

	pub fn with(o: RigOptions, setup: impl FnOnce(&FakeAudioBackend)) -> Self {
		let fake = Rc::new(FakeAudioBackend::default());
		setup(&fake);
		let dir = scratch("striso_audio_test");
		let now = Rc::new(Cell::new(at(2026, 10, 23, 14, 2, 11)));
		let board = Rc::new(Cell::new(true));
		let saved = Rc::new(RefCell::new(Vec::new()));
		let logs = Rc::new(RefCell::new(Vec::new()));
		let warns = Rc::new(RefCell::new(Vec::new()));
		let rec = dir.join("Striso Live Recordings").to_string_lossy().into_owned();
		let (n, b, s, l, w) = (now.clone(), board.clone(), saved.clone(), logs.clone(), warns.clone());
		let pc = ThroughPc::new(ThroughPcOptions {
			backend: Some(fake.clone()),
			prefs: o.prefs,
			board_on_usb: Some(Box::new(move || b.get())),
			on_prefs: Some(Box::new(move |p: &AudioPrefs| s.borrow_mut().push(p.clone()))),
			log: Some(Box::new(move |x: &str| l.borrow_mut().push(x.to_string()))),
			warn: Some(Box::new(move |x: &str| w.borrow_mut().push(x.to_string()))),
			clock: Some(Box::new(move || n.get())),
			recordings_dir: Some(Box::new(move || rec.clone())),
			windows: Some(o.windows),
			auto_timing: o.timing,
			..ThroughPcOptions::default()
		});
		Self { fake, pc, now, board, saved, logs, warns, dir }
	}

	fn step(&self) {
		self.now.set(self.now.get() + Duration::from_millis(50));
	}

	/// Plays for `seconds`: 50 ms ticks, the input at `level` (0: quiet) moving the fake's clock.
	pub fn play(&self, seconds: f64, level: f64) {
		let mut t = 0.0;
		while t < seconds * 1000.0 {
			self.step();
			self.fake.run(2400, level);
			self.pc.tick();
			t += 50.0;
		}
	}

	/// Ticks every 50 ms for `ms`.
	pub fn run(&self, ms: i64) {
		let mut t = 0;
		while t < ms {
			self.step();
			self.pc.tick();
			t += 50;
		}
	}

	pub fn last_saved(&self) -> AudioPrefs {
		self.saved.borrow().last().cloned().expect("prefs saved")
	}

	pub fn logs_with(&self, s: &str) -> usize {
		self.logs.borrow().iter().filter(|l| l.contains(s)).count()
	}
}

impl Drop for Rig {
	fn drop(&mut self) {
		self.pc.dispose();
		let _ = std::fs::remove_dir_all(&self.dir);
	}
}
