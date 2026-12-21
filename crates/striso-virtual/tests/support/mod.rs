//! A virtual board running by itself with striso_proto's client on its console, for the client's
//! tests: what the firmware answers is what they expect. The library is $STRISO_VIRTUAL_LIB (a
//! firmware build's striso_virtual: ci/virtual.sh's, or a firmware checkout's
//! build/host-virtual/virtual/); they skip (say so and pass) when it is not set, and fail when it
//! is set to a library that is not there or does not load.
//!
//! The tests of one file share the libraries of one process (a library unloaded in one would be
//! gone for the others): each takes [`serial`] first, so they run one at a time.
#![allow(dead_code)]

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use striso_proto::rt::Rt;
use striso_virtual::StrisoVirtualLib;

/// One test at a time in this process.
pub fn serial() -> MutexGuard<'static, ()> {
	static M: Mutex<()> = Mutex::new(());
	M.lock().unwrap_or_else(|e| e.into_inner())
}

/// $STRISO_VIRTUAL_LIB, when set.
pub fn library_path() -> Option<String> {
	std::env::var("STRISO_VIRTUAL_LIB").ok().filter(|s| !s.is_empty())
}

/// The library's path (after [`need_library!`]).
pub fn library() -> String {
	library_path().expect("STRISO_VIRTUAL_LIB")
}

/// Why the tests skip: STRISO_VIRTUAL_LIB is not set (None: it is). One that is set but missing or
/// not loading fails the test: a broken build never passes as skipped.
pub fn library_missing() -> Option<String> {
	let Some(p) = library_path() else { return Some("STRISO_VIRTUAL_LIB is not set".into()) };
	if let Err(e) = StrisoVirtualLib::load(&p) {
		panic!("STRISO_VIRTUAL_LIB={p} does not load: {e}");
	}
	None
}

/// Skips the test (returns from it) when the library is not there.
#[macro_export]
macro_rules! need_library {
	() => {
		if let Some(why) = support::library_missing() {
			eprintln!("skipped: {why}");
			return;
		}
	};
}

/// An engine package with this PC's image by its engine's id (`<id>.awvapkg`): from
/// $STRISO_PACKAGE_DIR, or the firmware build's test packages; None when there is none.
pub fn test_package(id: &str) -> Option<String> {
	let mut dirs = Vec::new();
	if let Ok(d) = std::env::var("STRISO_PACKAGE_DIR") {
		dirs.push(d);
	}
	if let Ok(fw) = std::env::var("STRISO_FW_DIR") {
		for b in ["host-virtual", "host"] {
			dirs.push(format!("{fw}/build/{b}/virtual/tests/packages"));
		}
	}
	if let Ok(lib) = std::env::var("STRISO_VIRTUAL_LIB")
		&& let Some(p) = Path::new(&lib).parent()
	{
		dirs.push(format!("{}/tests/packages", p.display()));
	}
	for d in dirs {
		let f = Path::new(&d).join(format!("{id}.awvapkg"));
		if f.is_file() {
			return std::path::absolute(&f).ok().map(|p| p.display().to_string());
		}
	}
	None
}

/// A board-only package (no image for this PC), if the firmware build made any.
pub fn arm_package(id: &str) -> Option<String> {
	let mut dirs = Vec::new();
	if let Ok(d) = std::env::var("STRISO_ARM_PACKAGE_DIR") {
		dirs.push(d);
	}
	if let Ok(fw) = std::env::var("STRISO_FW_DIR") {
		dirs.push(format!("{fw}/build/firmware/modules"));
	}
	dirs.into_iter().map(|d| Path::new(&d).join(format!("{id}.awvapkg"))).find(|f| f.is_file()).map(|f| f.display().to_string())
}

pub async fn sleep(rt: &Rt, ms: u64) {
	rt.sleep(Duration::from_millis(ms)).await;
}

/// Waits for `cond`, polling every 5 ms; panics after `timeout`.
pub async fn until(rt: &Rt, cond: impl Fn() -> bool, timeout: Duration) {
	let t0 = rt.now();
	while !cond() {
		assert!(rt.now() - t0 <= timeout, "condition not met in {timeout:?}");
		sleep(rt, 5).await;
	}
}

/// [`until`] with 10 s.
pub async fn until10(rt: &Rt, cond: impl Fn() -> bool) {
	until(rt, cond, Duration::from_secs(10)).await;
}

/// A temporary directory, deleted when dropped (Windows may hold an unloaded DLL's file a moment:
/// then it stays).
pub struct TempDir(pub std::path::PathBuf);

impl TempDir {
	pub fn new(prefix: &str) -> Self {
		use std::sync::atomic::{AtomicU32, Ordering};
		static N: AtomicU32 = AtomicU32::new(0);
		let p = std::env::temp_dir().join(format!("{prefix}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
		std::fs::create_dir_all(&p).expect("a temporary directory");
		Self(p)
	}

	pub fn path(&self) -> &Path {
		&self.0
	}

	pub fn file(&self, name: &str) -> String {
		self.0.join(name).display().to_string()
	}
}

impl Drop for TempDir {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.0);
	}
}

use std::future::Future;
use std::rc::Rc;

use striso_proto::client::StrisoClient;
use striso_proto::rt::RealRuntime;
use striso_virtual::{BoardOptions, VirtualBoard, VirtualBoardTransport};

/// Runs a test's body on a real-time runtime (this thread).
pub fn run<F: Future<Output = ()>>(body: impl FnOnce(Rt) -> F) {
	let real = RealRuntime::new();
	let rt = real.rt();
	real.block_on(body(rt));
}

/// A client on a board's console (the board must run: start_realtime).
pub async fn connect(rt: &Rt, b: &VirtualBoard) -> Rc<StrisoClient> {
	let c = StrisoClient::new(Rc::new(VirtualBoardTransport::new(b.clone(), rt.clone())), rt.clone());
	c.connect().await.expect("the client connects");
	c
}

/// A board with the factory settings, running in real time, and the client connected to it. The
/// board goes when the [`Booted`] does (passed or not: a board left running would outlive its
/// library).
pub struct Booted {
	pub b: VirtualBoard,
	pub c: Rc<StrisoClient>,
}

impl Drop for Booted {
	fn drop(&mut self) {
		self.b.dispose();
	}
}

/// A board on `module_store` (None: a copy of the build's factory store, every engine installed).
pub async fn boot(rt: &Rt, module_store: Option<String>) -> Booted {
	boot_with(rt, BoardOptions { module_store, ..Default::default() }).await
}

/// A board whose engine slots are empty: strisy alone, the other engines' keys dark.
pub async fn boot_empty(rt: &Rt) -> Booted {
	boot_with(rt, BoardOptions { empty_slots: true, ..Default::default() }).await
}

pub async fn boot_with(rt: &Rt, o: BoardOptions) -> Booted {
	let b = VirtualBoard::new(&library(), o).expect("a board");
	b.start_realtime(0);
	let c = connect(rt, &b).await;
	Booted { b, c }
}

/// The client off, the board gone.
pub async fn shut_down(s: Booted) {
	s.c.disconnect().await;
	s.b.dispose();
}

/// What a signal sends from now on, collected.
pub fn collect<T: Clone + 'static>(s: &striso_proto::rt::Signal<T>) -> (Rc<std::cell::RefCell<Vec<T>>>, striso_proto::rt::Subscription) {
	let got = Rc::new(std::cell::RefCell::new(Vec::new()));
	let g = got.clone();
	let sub = s.listen(move |v: &T| g.borrow_mut().push(v.clone()));
	(got, sub)
}
