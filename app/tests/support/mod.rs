//! The app's tests on the virtual Striso: the firmware's own code (striso_virtual), as Virtual or as
//! the USB Striso. The library is $STRISO_VIRTUAL_LIB; a test without it says so and passes
//! (skipped). Fake time for the app (rt::ManualRuntime) that never runs ahead of real time, real
//! time for the board (its own threads): [`Rig::pass`]. (test/support/virtual.dart and app2.dart)
#![allow(dead_code)]
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::FutureExt;
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use striso_audio::{FakeAudioBackend, FakeMidiBackend};
use striso_live::controller::{AppController, AppDeps, AppOptions};
use striso_live::session::session::{Probe, UsbBackend};
use striso_live::store::Store;
use striso_proto::rt::{ManualRuntime, Rt};
use striso_proto::{Transport, UsbError};
use striso_virtual::{BoardOptions, VirtualBoard, VirtualBoardTransport};

/// sv_test: the board resets (a power cycle; its flash stays); a module slot marked faulted.
pub const SV_TEST_RESET: i32 = 3;
pub const SV_TEST_MODULE_FAULT: i32 = 8;

/// The striso_virtual library the tests run ($STRISO_VIRTUAL_LIB), or None.
pub fn virtual_lib() -> Option<PathBuf> {
	std::env::var("STRISO_VIRTUAL_LIB").ok().filter(|s| !s.is_empty()).map(PathBuf::from).filter(|p| p.exists())
}

/// The library, or None after saying the test is skipped.
pub fn need_virtual(test: &str) -> Option<PathBuf> {
	let l = virtual_lib();
	if l.is_none() {
		eprintln!("{test}: skipped: striso_virtual not built (set STRISO_VIRTUAL_LIB)");
	}
	l
}

/// A virtual board on its own clock.
pub fn start_board(lib: &std::path::Path) -> VirtualBoard {
	let b = VirtualBoard::new(BoardOptions { lib_path: Some(lib.to_string_lossy().into_owned()), ..BoardOptions::default() }).expect("a virtual board");
	b.start_realtime(0);
	b
}

/// USB whose Striso is a virtual board; counts what is open.
pub struct VirtualUsb {
	pub board: VirtualBoard,
	pub rt: Rt,
	pub present: Cell<bool>,
	pub transports: RefCell<Vec<Rc<VirtualBoardTransport>>>,
	pub probes: Cell<u32>,
	/// the next opens that find the board busy (another program holds it)
	pub busy: Cell<u32>,
}

impl VirtualUsb {
	pub fn new(board: VirtualBoard, rt: Rt) -> Rc<Self> {
		Rc::new(Self { board, rt, present: Cell::new(true), transports: RefCell::new(Vec::new()), probes: Cell::new(0), busy: Cell::new(0) })
	}

	/// Transports open now.
	pub fn open(&self) -> usize {
		self.transports.borrow().iter().filter(|t| t.is_open()).count()
	}
}

impl UsbBackend for VirtualUsb {
	fn probe(&self) -> LocalBoxFuture<'static, Result<Probe, String>> {
		self.probes.set(self.probes.get() + 1);
		let present = self.present.get() && self.board.attached();
		futures::future::ready(Ok(Probe { present, at: "virtual".into() })).boxed_local()
	}

	fn transport(&self) -> Rc<dyn Transport> {
		if self.busy.get() > 0 {
			self.busy.set(self.busy.get() - 1);
			return Rc::new(BusyTransport::default());
		}
		let t = Rc::new(VirtualBoardTransport::new(self.board.clone(), self.rt.clone()));
		self.transports.borrow_mut().push(t.clone());
		t
	}

	fn dispose(&self) -> LocalBoxFuture<'static, ()> {
		futures::future::ready(()).boxed_local()
	}
}

/// The cable pulled: USB says no Striso, and the board leaves the bus (it restarts, so its
/// console's session ends; its flash stays).
pub fn pull_cable(usb: &VirtualUsb) {
	usb.present.set(false);
	usb.board.test_hook(SV_TEST_RESET, 0);
}

/// A Striso another program holds: it will not open.
#[derive(Default)]
pub struct BusyTransport {
	data: RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
}

impl Transport for BusyTransport {
	fn label(&self) -> String {
		"busy".into()
	}
	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.data.borrow_mut().take().unwrap_or_else(|| mpsc::unbounded().1)
	}
	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		futures::future::pending().boxed_local()
	}
	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		futures::future::ready(Err(UsbError::busy())).boxed_local()
	}
	fn write(&self, _: Vec<u8>) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		futures::future::ready(Ok(())).boxed_local()
	}
	fn close(&self) -> LocalBoxFuture<'static, ()> {
		futures::future::ready(()).boxed_local()
	}
}

/// The app on fake time with a virtual board (as the USB Striso, as Virtual, or both), fake audio
/// and MIDI.
pub struct Rig {
	pub m: ManualRuntime,
	pub rt: Rt,
	pub lib: PathBuf,
	pub board: Option<VirtualBoard>,
	pub usb: Option<Rc<VirtualUsb>>,
	pub audio: Rc<FakeAudioBackend>,
	pub midi: Rc<FakeMidiBackend>,
	pub store: Rc<Store>,
	pub ctl: Rc<AppController>,
	pub tmp: tempfile::TempDir,
}

pub struct RigOptions {
	/// a Striso on USB (the virtual board)
	pub usb: bool,
	/// the user let go of the Striso the last time (so start does not connect it)
	pub disconnected: bool,
	/// Through PC on
	pub through: bool,
	/// the settings in a file (the firmware and engine folders, Virtual's flash) instead of memory
	pub on_disk: bool,
	pub options: AppOptions,
}

impl Default for RigOptions {
	fn default() -> Self {
		Self { usb: false, disconnected: true, through: false, on_disk: false, options: AppOptions::default() }
	}
}

impl Rig {
	pub fn new(lib: PathBuf, o: RigOptions) -> Self {
		let m = ManualRuntime::new();
		let rt = m.rt();
		let tmp = tempfile::tempdir().expect("a temp dir");
		let store = Rc::new(if o.on_disk { Store::open(tmp.path().join("settings.json")) } else { Store::memory() });
		if o.disconnected {
			store.set("usbIntent", "off");
		}
		let board = o.usb.then(|| start_board(&lib));
		let usb = board.as_ref().map(|b| VirtualUsb::new(b.clone(), rt.clone()));
		let audio = Rc::new(FakeAudioBackend::new(None, None));
		let midi = Rc::new(FakeMidiBackend::new(true));
		let mut options = o.options;
		options.virtual_lib = Some(lib.clone());
		options.no_usb = !o.usb;
		let mut d = AppDeps::new(rt.clone(), options, store.clone());
		d.usb = usb.clone().map(|u| u as Rc<dyn UsbBackend>);
		d.audio_backend = Some(audio.clone());
		d.midi_backend = Some(midi.clone());
		d.backup_dir = Some(tmp.path().join("backups"));
		d.random = Some(striso_proto::params::Random::new(7));
		let ctl = AppController::new(d);
		if o.through {
			ctl.audio.set_through(true);
		}
		Self { m, rt, lib, board, usb, audio, midi, store, ctl, tmp }
	}

	/// `ms` of the app's fake time, never ahead of real time (at most `step` a step): the client's
	/// reply timeouts are on the fake clock and the boards answer on the wall clock. Virtual's
	/// board, while the output holds its clock, is rendered as the output's callback would: as much
	/// of it as fake time moves.
	pub fn pass_step(&self, ms: u64, step: u64) {
		let real = Instant::now();
		let mut t = 0u64;
		while t < ms {
			std::thread::sleep(Duration::from_millis((step / 4).max(1)));
			let d = step.min(ms - t).min((real.elapsed().as_millis() as u64).saturating_sub(t));
			if d == 0 {
				continue;
			}
			if let Some(i) = self.ctl.virtual_rt.instrument()
				&& !i.board.disposed()
				&& !i.board.realtime()
			{
				let _ = i.board.render((48 * d) as usize);
			}
			self.m.advance_ms(d);
			t += d;
		}
	}

	pub fn pass(&self, ms: u64) {
		self.pass_step(ms, 20);
	}

	/// [`Rig::pass`] until `cond`, at most `ms` of fake time.
	pub fn until(&self, what: &str, ms: u64, cond: impl Fn() -> bool) {
		let mut t = 0;
		while t < ms && !cond() {
			self.pass(20);
			t += 20;
		}
		assert!(cond(), "{what}: not met in {ms} ms (state {})", self.ctl.state());
	}

	/// Runs a future of the controller to its end while time passes (at most `ms`).
	pub fn run<T: 'static>(&self, ms: u64, f: impl std::future::Future<Output = T> + 'static) -> T {
		let out = Rc::new(RefCell::new(None));
		let o = out.clone();
		self.rt
			.spawn(async move {
				*o.borrow_mut() = Some(f.await);
			})
			.detach();
		self.m.run_until_stalled();
		self.until("the call ends", ms, || out.borrow().is_some());
		out.borrow_mut().take().expect("its result")
	}

	/// Starts the app (what was left on).
	pub fn start(&self) {
		let c = self.ctl.clone();
		self.rt.spawn(async move { c.start().await }).detach();
		self.m.run_until_stalled();
	}

	/// Calls an async action of the controller without waiting for it.
	pub fn act<F: std::future::Future<Output = ()> + 'static>(&self, f: impl FnOnce(Rc<AppController>) -> F) {
		let fut = f(self.ctl.clone());
		self.rt.spawn(fut).detach();
		self.m.run_until_stalled();
	}

	/// Live, the lists read.
	pub fn live(&self) {
		self.until("live with the lists read", 15000, || self.ctl.state().live() && !self.ctl.st().lists_loading);
	}

	/// Virtual plays, its lists read.
	pub fn play_virtual(&self) {
		self.act(|c| async move {
			c.play_virtual().await;
		});
		self.until("Virtual plays", 15000, || {
			self.ctl.dot() == striso_live::controller::Dot::Virtual && !self.ctl.st().lists_loading && !self.ctl.params(3).is_empty()
		});
	}

	/// The Striso connects (the virtual board on USB), its lists read.
	pub fn connect_striso(&self) {
		self.act(|c| async move { c.user_connect().await });
		self.live();
	}

	/// Disconnect, then every poller's last round and the toasts.
	pub fn disconnect(&self) {
		self.act(|c| async move { c.user_disconnect().await });
		self.pass(1000);
		self.m.advance(Duration::from_secs(7));
	}

	/// Ends the session, lets the timers run out, disposes the controller.
	pub fn finish(self) {
		self.act(|c| async move { c.end_session().await });
		self.pass(500);
		self.m.advance(Duration::from_secs(10));
		self.ctl.dispose();
		self.m.advance(Duration::from_secs(1));
		if let Some(b) = &self.board {
			b.dispose();
		}
	}
}
