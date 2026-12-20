//! The tests' helpers: where the firmware source is (its cross-checks), the firmware's console
//! replies recorded from the virtual board (tests/fixtures/*.txt), and a transport that answers
//! nothing.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::FutureExt;
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use striso_proto::rt::Completer;
use striso_proto::{KeyLayout, Transport, UsbError, parse_key_layout};

// ---------------------------------------------------------------------------------------------
// the firmware source
//
// The firmware is its own repository. The tests that compare against it look for it in
// $STRISO_FW_DIR, else in ../striso-control-firmware next to this repository, else in the
// project's checkout, and skip with a message saying so when it is not there.
//
// Two layouts are understood: the flat one (voice_*.h, fx.h, synth_control.cpp at the root) and
// the split one (dsp/include/striso_dsp/ for the DSP headers, src/synth/ for synth_control.cpp);
// tools/ is at the root in both.

/// The striso-live repository root (crates/striso-proto/../..).
pub fn repo_root() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The firmware checkout that was asked for (it may not exist).
pub fn firmware_path() -> PathBuf {
	if let Ok(env) = std::env::var("STRISO_FW_DIR")
		&& !env.is_empty()
	{
		return PathBuf::from(env);
	}
	let next = repo_root().join("../striso-control-firmware");
	if next.exists() {
		return next;
	}
	PathBuf::from(r"D:\clients\sorbet\projects\striso\striso-control-firmware")
}

/// Where a source file may live, relative to the checkout: flat, then the split layout.
pub const FIRMWARE_SOURCE_DIRS: [&str; 5] = ["", "dsp/include/striso_dsp", "src/synth", "src", "dsp/include"];

/// A firmware source file by its name (voice_brass.h, fx.h, synth_control.cpp) in either
/// layout, or None when this checkout has none.
pub fn firmware_file(name: &str, dir: Option<&Path>) -> Option<PathBuf> {
	let d = dir.map_or_else(firmware_path, Path::to_path_buf);
	FIRMWARE_SOURCE_DIRS.iter().map(|sub| if sub.is_empty() { d.join(name) } else { d.join(sub).join(name) }).find(|f| f.exists())
}

/// The firmware checkout, when it holds the firmware source (synth_control.cpp, in either layout).
pub fn firmware_dir() -> Option<PathBuf> {
	let d = firmware_path();
	firmware_file("synth_control.cpp", Some(&d)).map(|_| d)
}

/// The skip reason for tests that need the firmware source.
pub fn firmware_missing() -> String {
	format!(
		"firmware source not found at {}: set STRISO_FW_DIR to a striso-control-firmware checkout, or check it out next to striso-live",
		firmware_path().display()
	)
}

// ---------------------------------------------------------------------------------------------
// the recorded replies: `#` header lines (the firmware they came from), then sections
// `[name] > command` followed by the board's reply lines

pub struct Fixture {
	/// The firmware the replies came from (its version line).
	pub firmware: String,
	pub sections: BTreeMap<String, Vec<String>>,
}

impl Fixture {
	/// The reply lines of section `name`.
	pub fn get(&self, name: &str) -> Vec<String> {
		self.sections.get(name).unwrap_or_else(|| panic!("no section [{name}] in the fixture")).clone()
	}
}

pub fn read_fixture(file: &str) -> Fixture {
	let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(file);
	let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
	let mut firmware = String::new();
	let mut sections: BTreeMap<String, Vec<String>> = BTreeMap::new();
	let mut cur: Option<String> = None;
	for l in text.lines() {
		if l.starts_with('[')
			&& let Some(end) = l.find("] > ")
		{
			let name = l[1..end].to_string();
			sections.insert(name.clone(), Vec::new());
			cur = Some(name);
		} else if let Some(c) = &cur {
			sections.get_mut(c).expect("the section").push(l.to_string());
		} else if let Some(f) = l.strip_prefix("# firmware: ") {
			firmware = f.to_string();
		}
	}
	assert!(!firmware.is_empty(), "{file} names no firmware");
	Fixture { firmware, sections }
}

/// The board's key layout as the firmware reports it (StcG, tests/fixtures/key_layout.txt).
pub fn fixture_key_layout() -> KeyLayout {
	parse_key_layout(&read_fixture("key_layout.txt").get("G")).expect("the fixture's layout")
}

// ---------------------------------------------------------------------------------------------
// A transport for the cases the real board (and the virtual one) can't show: a firmware without a
// command (it never answers it: an older StcN, StcK, StcT or Stco) and a connection that goes
// away under a pending command. It takes every write and answers nothing; `unplug` ends it like a
// cable pulled. No state and no firmware logic: the client's tests against a board run on the
// virtual board (crates/striso-virtual).

pub struct SilentTransport {
	tx: RefCell<Option<mpsc::UnboundedSender<Vec<u8>>>>,
	rx: RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
	lost: Completer<UsbError>,
	/// how often it was closed
	pub closes: std::cell::Cell<u32>,
}

impl Default for SilentTransport {
	fn default() -> Self {
		let (tx, rx) = mpsc::unbounded();
		Self { tx: RefCell::new(Some(tx)), rx: RefCell::new(Some(rx)), lost: Completer::new(), closes: Default::default() }
	}
}

impl SilentTransport {
	pub fn unplug(&self) {
		self.lost.complete(UsbError::unplugged());
	}
}

impl Transport for SilentTransport {
	fn label(&self) -> String {
		"silent".into()
	}
	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.rx.borrow_mut().take().expect("the data, taken once")
	}
	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		self.lost.wait()
	}
	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		async { Ok(()) }.boxed_local()
	}
	fn write(&self, _bytes: Vec<u8>, _timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		async { Ok(()) }.boxed_local()
	}
	fn close(&self) -> LocalBoxFuture<'static, ()> {
		self.closes.set(self.closes.get() + 1);
		let _ = self.tx.borrow_mut().take();
		async {}.boxed_local()
	}
}
