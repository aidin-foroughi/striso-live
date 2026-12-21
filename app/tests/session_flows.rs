//! The session's flows on fakes (fake time, no board, no library): an attempt that a newer one or a
//! teardown made stale, a failed Virtual, Virtual's restart, the presence poll, a save whose board
//! went away. The flows on the virtual board: tests/controller.rs and tests/disconnect.rs.
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use futures::FutureExt;
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use striso_live::session::board::{Board, BoardCapabilities, close_client};
use striso_live::session::session::{Probe, Session, SessionHost, UsbBackend, VirtualError, VirtualRuntime};
use striso_live::session::{FailEv, FailKind, IdleWhy, Mode, RebootWhy, SessionState};
use striso_live::store::Store;
use striso_proto::client::StrisoClient;
use striso_proto::rt::{Completer, ManualRuntime, Rt};
use striso_proto::{Transport, UsbError, UsbErrorCode};

/// A console that takes every write and answers nothing; `unplug` ends it.
#[derive(Default)]
struct Quiet {
	/// its open's refusal (another program holds the console)
	refuse: Option<UsbErrorCode>,
	tx: RefCell<Option<mpsc::UnboundedSender<Vec<u8>>>>,
	rx: RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
	lost: Completer<UsbError>,
}

impl Quiet {
	fn new() -> Rc<Self> {
		Self::refusing(None)
	}

	fn refusing(refuse: Option<UsbErrorCode>) -> Rc<Self> {
		let (tx, rx) = mpsc::unbounded();
		Rc::new(Self { refuse, tx: RefCell::new(Some(tx)), rx: RefCell::new(Some(rx)), lost: Completer::new() })
	}
}

impl Transport for Quiet {
	fn label(&self) -> String {
		"quiet".into()
	}
	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.rx.borrow_mut().take().expect("taken once")
	}
	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		self.lost.wait()
	}
	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let r = match self.refuse {
			Some(code) => Err(UsbError::new(code, "the console is held by another program")),
			None => Ok(()),
		};
		async move { r }.boxed_local()
	}
	fn write(&self, _: Vec<u8>, _: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		async { Ok(()) }.boxed_local()
	}
	fn close(&self) -> LocalBoxFuture<'static, ()> {
		self.tx.borrow_mut().take();
		async {}.boxed_local()
	}
}

/// Virtual's board as the session sees it.
struct FakeBoard {
	rt: Rt,
	t: Rc<Quiet>,
	client: Rc<StrisoClient>,
}

impl FakeBoard {
	fn new(rt: &Rt) -> Rc<Self> {
		let t = Quiet::new();
		Rc::new(Self { rt: rt.clone(), client: StrisoClient::new(t.clone(), rt.clone()), t })
	}
}

impl Board for FakeBoard {
	fn mode(&self) -> Mode {
		Mode::Virtual
	}
	fn caps(&self) -> &'static BoardCapabilities {
		&BoardCapabilities::VIRTUAL
	}
	fn label(&self) -> String {
		"fake".into()
	}
	fn client(&self) -> Rc<StrisoClient> {
		self.client.clone()
	}
	fn close(&self) -> LocalBoxFuture<'static, ()> {
		close_client(&self.rt, self.client.clone())
	}
}

/// The virtual instrument: its open takes `open_ms`, then gives a board or `fail_open`'s error.
struct FakeVirtual {
	rt: Rt,
	running: Cell<bool>,
	open_ms: Cell<u64>,
	fail_open: RefCell<Option<String>>,
	boards: RefCell<Vec<Rc<FakeBoard>>>,
}

impl FakeVirtual {
	fn new(rt: &Rt) -> Rc<Self> {
		Rc::new(Self {
			rt: rt.clone(),
			running: Cell::new(false),
			open_ms: Cell::new(1),
			fail_open: RefCell::default(),
			boards: RefCell::default(),
		})
	}
}

struct VirtualOf(Rc<FakeVirtual>);

impl VirtualRuntime for VirtualOf {
	fn open(&self) -> LocalBoxFuture<'static, Result<Rc<dyn Board>, VirtualError>> {
		let v = self.0.clone();
		let (d, fail) = (Duration::from_millis(v.open_ms.get()), v.fail_open.borrow().clone());
		async move {
			v.running.set(true);
			v.rt.sleep(d).await;
			if let Some(e) = fail {
				return Err(VirtualError(e));
			}
			let b = FakeBoard::new(&v.rt);
			v.boards.borrow_mut().push(b.clone());
			Ok(b as Rc<dyn Board>)
		}
		.boxed_local()
	}
	fn wait_back(&self) -> LocalBoxFuture<'static, bool> {
		async { true }.boxed_local()
	}
	fn stop(&self) -> LocalBoxFuture<'static, ()> {
		self.0.running.set(false);
		async {}.boxed_local()
	}
}

/// USB with a Striso there or not; its console answers nothing, or refuses to open (`refuse`).
struct FakeUsb {
	present: Cell<bool>,
	refuse: Cell<Option<UsbErrorCode>>,
}

impl UsbBackend for FakeUsb {
	fn probe(&self) -> LocalBoxFuture<'static, Result<Probe, String>> {
		let p = self.present.get();
		async move { Ok(Probe { present: p, at: String::new() }) }.boxed_local()
	}
	fn transport(&self) -> Rc<dyn Transport> {
		Quiet::refusing(self.refuse.get())
	}
	fn dispose(&self) -> LocalBoxFuture<'static, ()> {
		async {}.boxed_local()
	}
}

/// The app: a board is up unless `refuse` says why not.
#[derive(Default)]
struct Host {
	refuse: RefCell<Option<FailEv>>,
}

impl SessionHost for Host {
	fn note(&self, _: &str, _: bool) {}
	fn say(&self, _: &str, _: bool) {}
	fn clear_banner(&self) {}
	fn board_up(&self, _: Rc<dyn Board>, _: Rc<dyn Fn() -> bool>) -> LocalBoxFuture<'static, Option<FailEv>> {
		let r = self.refuse.borrow().clone();
		async move { r }.boxed_local()
	}
	fn board_live(&self, _: Rc<dyn Board>) {}
	fn board_down(&self) {}
	fn session_changed(&self) {}
	fn resources_changed(&self) {}
}

struct Rig {
	m: ManualRuntime,
	host: Rc<Host>,
	v: Rc<FakeVirtual>,
	usb: Rc<FakeUsb>,
	s: Rc<Session>,
}

impl Rig {
	fn new() -> Self {
		let m = ManualRuntime::new();
		let rt = m.rt();
		let host = Rc::new(Host::default());
		let v = FakeVirtual::new(&rt);
		let usb = Rc::new(FakeUsb { present: Cell::new(false), refuse: Cell::new(None) });
		let h: Weak<dyn SessionHost> = Rc::downgrade(&(host.clone() as Rc<dyn SessionHost>));
		let s = Session::new(
			rt,
			h,
			Rc::new(Store::memory()),
			Some(usb.clone() as Rc<dyn UsbBackend>),
			Some(Rc::new(VirtualOf(v.clone())) as Rc<dyn VirtualRuntime>),
		);
		Self { m, host, v, usb, s }
	}

	fn spawn_connect(&self, mode: Mode) {
		let s = self.s.clone();
		self.m.rt().spawn(async move { s.connect(mode, false).await }).detach();
	}

	fn state(&self) -> SessionState {
		self.s.state()
	}
}

fn needs_update() -> FailEv {
	FailEv::new(FailKind::NeedsUpdate, "This build is too old for Striso Live")
}

/// A Virtual connect still starting its instrument when the user asked again (a second click): its
/// late failure is not the newer attempt's, which plays.
#[test]
fn a_stale_virtual_attempt_s_failure_does_not_fail_the_newer_one() {
	let r = Rig::new();
	r.v.open_ms.set(100);
	*r.v.fail_open.borrow_mut() = Some("The virtual Striso did not start.".into());
	r.spawn_connect(Mode::Virtual);
	r.m.advance_ms(10);
	let s = r.s.clone();
	r.m.block_on(async move { s.disconnect(IdleWhy::ModeSwitch).await });
	*r.v.fail_open.borrow_mut() = None;
	r.v.open_ms.set(1);
	r.spawn_connect(Mode::Virtual);
	r.m.advance_ms(500);
	assert_eq!(r.state(), SessionState::Live { mode: Mode::Virtual });
	assert!(r.v.running.get());
}

/// A Virtual that fails once its board is up (a build too old) holds no instrument: nothing renders
/// behind the failure, and the next build starts from none.
#[test]
fn a_failed_virtual_holds_no_instrument() {
	let r = Rig::new();
	*r.host.refuse.borrow_mut() = Some(needs_update());
	r.spawn_connect(Mode::Virtual);
	r.m.advance_ms(500);
	assert!(matches!(r.state(), SessionState::Failed { mode: Mode::Virtual, kind: FailKind::NeedsUpdate, .. }), "{:?}", r.state());
	assert!(!r.v.running.get(), "the instrument stopped");
}

/// Virtual restarted by itself (a reset) and back, but not answering: nobody tries again, so the
/// session fails instead of staying in Rebooting with no way out.
#[test]
fn virtual_back_from_a_reset_but_not_answering_fails_not_rebooting_for_ever() {
	let r = Rig::new();
	r.spawn_connect(Mode::Virtual);
	r.m.advance_ms(500);
	assert_eq!(r.state(), SessionState::Live { mode: Mode::Virtual });
	*r.host.refuse.borrow_mut() = Some(needs_update());
	let b = r.v.boards.borrow()[0].clone();
	b.t.lost.complete(UsbError::new(striso_proto::UsbErrorCode::Io, "reset"));
	r.m.advance_ms(5000);
	assert!(matches!(r.state(), SessionState::Failed { mode: Mode::Virtual, .. }), "{:?}", r.state());
	assert!(!r.v.running.get());
}

/// The app started on Virtual, a Striso plugged in meanwhile: once Virtual stops, it connects by
/// itself, as when the app started without Virtual.
#[test]
fn a_striso_plugged_in_while_virtual_played_from_the_start_connects_once_virtual_stops() {
	let r = Rig::new();
	let s = r.s.clone();
	r.m.block_on(async move { s.start(true).await });
	assert_eq!(r.state(), SessionState::Live { mode: Mode::Virtual });
	r.usb.present.set(true);
	let s = r.s.clone();
	r.m.block_on(async move { s.disconnect(IdleWhy::Stopped).await });
	r.m.advance_ms(1500);
	assert!(matches!(r.state(), SessionState::Waiting { mode: Mode::Striso, .. }), "{:?}", r.state());
}

/// Virtual failed at start (no build): the presence poll still runs, and a Striso plugged in
/// connects.
#[test]
fn a_striso_plugged_in_after_virtual_failed_connects() {
	let r = Rig::new();
	*r.v.fail_open.borrow_mut() = Some("No firmware build is chosen for Virtual.".into());
	let s = r.s.clone();
	r.m.block_on(async move { s.start(true).await });
	assert!(matches!(r.state(), SessionState::Failed { mode: Mode::Virtual, .. }), "{:?}", r.state());
	r.usb.present.set(true);
	r.m.advance_ms(1500);
	assert!(matches!(r.state(), SessionState::Waiting { mode: Mode::Striso, .. }), "{:?}", r.state());
}

/// Save sends the board away only when there is a board to send: one gone meanwhile is not a
/// reboot (the save would wait 30 s for a drive that never comes).
#[test]
fn a_reboot_without_a_live_board_is_refused_and_changes_nothing() {
	let r = Rig::new();
	let s = r.s.clone();
	let sent = r.m.block_on(async move { s.begin_reboot(RebootWhy::Save, Some(b"StcB".to_vec())).await });
	assert!(!sent);
	assert!(matches!(r.state(), SessionState::Idle { .. }), "{:?}", r.state());
	r.spawn_connect(Mode::Virtual);
	r.m.advance_ms(500);
	let b = r.v.boards.borrow()[0].clone();
	b.t.lost.complete(UsbError::unplugged());
	r.m.advance_ms(1);
	let s = r.s.clone();
	assert!(!r.m.block_on(async move { s.begin_reboot(RebootWhy::Save, Some(b"StcB".to_vec())).await }), "its console closed");
}

/// Saved, and the Striso is back on USB but another program holds its console: the save fails with
/// that (busy: close the other program), not with "did not come back".
#[test]
fn a_striso_back_from_a_save_but_held_by_another_program_fails_busy() {
	let r = Rig::new();
	r.usb.present.set(true);
	r.spawn_connect(Mode::Striso);
	r.m.advance_ms(500);
	assert_eq!(r.state(), SessionState::Live { mode: Mode::Striso });
	let s = r.s.clone();
	assert!(r.m.block_on(async move { s.begin_reboot(RebootWhy::Save, None).await }));
	r.usb.refuse.set(Some(UsbErrorCode::Busy));
	let s = r.s.clone();
	r.m.rt().spawn(async move { s.come_back().await }).detach();
	r.m.advance_ms(45_000);
	assert!(matches!(r.state(), SessionState::Failed { mode: Mode::Striso, kind: FailKind::Busy, .. }), "{:?}", r.state());
}

/// Busy once, then unplugged for the rest of the wait: the failure is "did not come back", not the
/// busy of a board that has left since.
#[test]
fn a_striso_busy_then_unplugged_after_a_save_fails_not_back() {
	let r = Rig::new();
	r.usb.present.set(true);
	r.spawn_connect(Mode::Striso);
	r.m.advance_ms(500);
	let s = r.s.clone();
	assert!(r.m.block_on(async move { s.begin_reboot(RebootWhy::Save, None).await }));
	r.usb.refuse.set(Some(UsbErrorCode::Busy));
	let s = r.s.clone();
	r.m.rt().spawn(async move { s.come_back().await }).detach();
	r.m.advance_ms(3_000);
	r.usb.present.set(false);
	r.m.advance_ms(45_000);
	assert!(matches!(r.state(), SessionState::Failed { mode: Mode::Striso, kind: FailKind::NotBack, .. }), "{:?}", r.state());
}

/// Saved, and the Striso never came back: that failure, with its own kind.
#[test]
fn a_striso_not_back_from_a_save_fails_not_back() {
	let r = Rig::new();
	r.usb.present.set(true);
	r.spawn_connect(Mode::Striso);
	r.m.advance_ms(500);
	let s = r.s.clone();
	assert!(r.m.block_on(async move { s.begin_reboot(RebootWhy::Save, None).await }));
	r.usb.present.set(false);
	let s = r.s.clone();
	r.m.rt().spawn(async move { s.come_back().await }).detach();
	r.m.advance_ms(45_000);
	assert!(matches!(r.state(), SessionState::Failed { mode: Mode::Striso, kind: FailKind::NotBack, .. }), "{:?}", r.state());
}
