//! The virtual Striso is loaded at run time (the app ships no firmware): a library loaded and
//! unloaded twice in one process, two builds side by side and switched, a file that is not a
//! striso_virtual library or has another C API refused with a clear message.
mod support;

use std::time::Duration;

use striso_proto::Transport;
use striso_proto::protocol::Cmd;
use striso_proto::rt::RealRuntime;
use striso_proto::transport::WRITE_TIMEOUT;
use striso_virtual::{BoardOptions, LoadFailureKind, SV_API_VERSION, StrisoVirtualLib, VirtualBoard, VirtualBoardTransport};
use support::TempDir;

fn found() -> Option<String> {
	StrisoVirtualLib::load(None).ok().map(|l| l.path().to_string())
}

/// The library copied into `<tmp>/<name>/`.
fn copy(tmp: &TempDir, lib: &str, name: &str) -> String {
	let d = tmp.path().join(name);
	std::fs::create_dir_all(&d).expect("a build folder");
	let to = d.join(std::path::Path::new(lib).file_name().expect("a file name"));
	std::fs::copy(lib, &to).expect("the library copied");
	to.display().to_string()
}

/// Boots a board on the library at `path`, reads its version over the console, disposes it.
fn boot_once(path: &str) -> String {
	let real = RealRuntime::new();
	let rt = real.rt();
	let b = VirtualBoard::new(BoardOptions { lib_path: Some(path.into()), ..Default::default() }).expect("a board");
	b.start_realtime(0);
	let t = VirtualBoardTransport::new(b.clone(), rt.clone());
	let got = real.block_on(async {
		t.open().await.expect("open");
		let mut data = t.take_data();
		t.write(Cmd::version(), WRITE_TIMEOUT).await.expect("the version asked");
		rt.sleep(Duration::from_millis(300)).await;
		let mut got = Vec::new();
		while let Ok(Some(b)) = data.try_recv().map(Some) {
			got.extend(b);
		}
		t.close().await;
		got
	});
	b.dispose();
	String::from_utf8_lossy(&got).into_owned()
}

#[test]
fn load_boot_unload_twice_in_one_process_each_load_a_fresh_instance() {
	let _g = support::serial();
	need_library!();
	let tmp = TempDir::new("sv_lib");
	let p = copy(&tmp, &found().expect("the library"), "a");
	for _ in 0..2 {
		let l = StrisoVirtualLib::load(Some(&p)).expect("loads");
		assert!(StrisoVirtualLib::is_loaded(&p));
		assert!(boot_once(&p).contains(&l.firmware_version()));
		drop(l);
		StrisoVirtualLib::unload(&p);
		assert!(!StrisoVirtualLib::is_loaded(&p));
	}
}

#[test]
fn two_builds_side_by_side_then_switched() {
	let _g = support::serial();
	need_library!();
	let tmp = TempDir::new("sv_lib");
	let lib = found().expect("the library");
	let (a, b) = (copy(&tmp, &lib, "build-a"), copy(&tmp, &lib, "build-b"));
	let la = StrisoVirtualLib::load(Some(&a)).expect("a loads");
	let lb = StrisoVirtualLib::load(Some(&b)).expect("b loads");
	assert_ne!(la.path(), lb.path());
	assert!(boot_once(&a).contains(&la.firmware_version()));
	assert!(boot_once(&b).contains(&lb.firmware_version()));
	drop(la);
	StrisoVirtualLib::unload(&a);
	assert!(boot_once(&b).contains(&lb.firmware_version()), "b keeps running after a is gone");
	drop(lb);
	StrisoVirtualLib::unload(&b);
}

#[test]
fn a_missing_file_a_file_that_is_no_library_another_library_clear_errors() {
	let _g = support::serial();
	need_library!();
	let tmp = TempDir::new("sv_lib");
	let e = StrisoVirtualLib::load(Some(&tmp.file("nothing.dll"))).expect_err("refused");
	assert!(e.message.contains("not found"), "{e}");
	assert_eq!(e.kind, LoadFailureKind::NotFound);
	let junk = tmp.file("junk.dll");
	std::fs::write(&junk, "not a library").expect("written");
	let e = StrisoVirtualLib::load(Some(&junk)).expect_err("refused");
	assert!(e.message.contains("could not be loaded"), "{e}");
	if let Ok(audio) = std::env::var("STRISO_AUDIO_LIB")
		&& std::path::Path::new(&audio).is_file()
	{
		let e = StrisoVirtualLib::load(Some(&audio)).expect_err("refused");
		assert!(e.message.contains("not a striso_virtual library"), "{e}");
		assert_eq!(e.kind, LoadFailureKind::NotLibrary);
	}
}

/// A build of the firmware before MIDI 2.0 (C API 1): $STRISO_VIRTUAL_API1_LIB.
#[test]
fn a_library_of_c_api_1_is_refused_with_what_to_do() {
	let _g = support::serial();
	let Some(old) = std::env::var("STRISO_VIRTUAL_API1_LIB").ok().filter(|p| std::path::Path::new(p).is_file()) else {
		eprintln!("skipped: no STRISO_VIRTUAL_API1_LIB");
		return;
	};
	let e = StrisoVirtualLib::load(Some(&old)).expect_err("refused");
	assert!(e.message.contains("its C API is version 1, this app speaks version 2: use a firmware build for this app"), "{e}");
	assert_eq!((e.kind, e.api), (LoadFailureKind::ApiMismatch, Some(1)));
}

#[test]
fn another_c_api_version_is_refused_with_what_to_do() {
	assert_eq!(StrisoVirtualLib::api_mismatch(SV_API_VERSION), None);
	assert!(StrisoVirtualLib::api_mismatch(SV_API_VERSION + 1).expect("refused").contains("use a firmware build for this app"));
}

#[test]
fn a_missing_cpp_runtime_says_what_to_install() {
	assert_eq!(StrisoVirtualLib::missing_runtime_with(false, |_| false), None, "not on Windows");
	assert_eq!(StrisoVirtualLib::missing_runtime_with(true, |_| true), None);
	let one = StrisoVirtualLib::missing_runtime_with(true, |n| n != "MSVCP140_ATOMIC_WAIT.dll").expect("missing");
	assert!(one.contains("(MSVCP140_ATOMIC_WAIT.dll is missing)"), "{one}");
	assert!(one.contains("https://aka.ms/vs/17/release/vc_redist.x64.exe"));
	let two = StrisoVirtualLib::missing_runtime_with(true, |n| !n.starts_with("VCRUNTIME")).expect("missing");
	assert!(two.contains("VCRUNTIME140.dll, VCRUNTIME140_1.dll are missing"), "{two}");
}

#[test]
fn probe_tells_the_api_and_firmware_without_keeping_it() {
	let _g = support::serial();
	need_library!();
	let tmp = TempDir::new("sv_lib");
	let p = copy(&tmp, &found().expect("the library"), "probed");
	let (api, fw) = StrisoVirtualLib::probe(&p).expect("probed");
	assert_eq!(api, SV_API_VERSION);
	assert!(!fw.is_empty());
	assert!(!StrisoVirtualLib::is_loaded(&p), "not kept loaded");
	let e = StrisoVirtualLib::probe(&tmp.file("nothing.dll")).expect_err("refused");
	assert_eq!(e.kind, LoadFailureKind::NotFound);
}

/// A board disposed while a native caller holds it (the output's callback, the MIDI inputs): its
/// handles answer as a disposed board at once, and the holder's calls still have a board until the
/// hold goes (it is destroyed then).
#[test]
fn a_board_disposed_while_held_stays_for_the_holder_until_it_lets_go() {
	let _g = support::serial();
	need_library!();
	let b = VirtualBoard::boot().expect("a board");
	b.start_realtime(0);
	let h = b.hold().expect("a hold on a live board");
	b.dispose();
	assert!(b.disposed() && b.hold().is_none(), "the handles: disposed at once");
	assert!(b.render(16).is_err());
	type SourceFn = unsafe extern "C" fn(*mut std::ffi::c_void, *mut f32, i32, i32) -> i32;
	// SAFETY: sv_audio_source with its board, which the hold keeps
	let f: SourceFn = unsafe { std::mem::transmute(h.audio_source()) };
	let mut out = vec![0f32; 2 * 256];
	// SAFETY: out has room for 256 stereo frames
	let n = unsafe { f(h.board(), out.as_mut_ptr(), 256, 48000) };
	assert!(n >= 0, "the held board still answers its source ({n})");
	drop(h);
}
