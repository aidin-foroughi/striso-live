//! The app's tests on the virtual Striso: the firmware's own code (striso_virtual), as Virtual or as
//! the USB Striso. The library is $STRISO_VIRTUAL_LIB; a test without it says so and passes
//! (skipped). Fake time for the app (rt::ManualRuntime) that never runs ahead of real time nor of
//! the boards' own clocks, real time for the boards (their own threads): [`Rig::pass`].
#![allow(dead_code)]
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::FutureExt;
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use striso_audio::{FakeAudioBackend, FakeMidiBackend};
use striso_live::controller::{AppController, AppDeps, AppOptions};
use striso_live::session::session::{Probe, UsbBackend, UsbIntent};
use striso_live::store::Store;
use striso_proto::protocol::Target;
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

/// A virtual board on its own clock, every engine of the build's factory store installed.
pub fn start_board(lib: &std::path::Path) -> VirtualBoard {
	start_board_with(lib, false)
}

/// A virtual board on its own clock; `empty_slots`: none of its engine modules installed (strisy
/// alone, the other engines' keys dark).
pub fn start_board_with(lib: &std::path::Path, empty_slots: bool) -> VirtualBoard {
	let b = VirtualBoard::new(BoardOptions { lib_path: Some(lib.to_string_lossy().into_owned()), empty_slots, ..BoardOptions::default() })
		.expect("a virtual board");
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
	/// commands answered with these lines instead of reaching the board (a reply the firmware the
	/// board runs does not give); the map may change while it plays
	pub answers: Rc<RefCell<HashMap<char, Vec<String>>>>,
}

impl VirtualUsb {
	pub fn new(board: VirtualBoard, rt: Rt) -> Rc<Self> {
		Rc::new(Self {
			board,
			rt,
			present: Cell::new(true),
			transports: RefCell::new(Vec::new()),
			probes: Cell::new(0),
			busy: Cell::new(0),
			answers: Rc::new(RefCell::new(HashMap::new())),
		})
	}

	/// Transports open now.
	pub fn open(&self) -> usize {
		self.transports.borrow().iter().filter(|t| t.is_open()).count()
	}

	/// Transports made (connects tried past a busy board).
	pub fn opened(&self) -> usize {
		self.transports.borrow().len()
	}

	pub fn answer(&self, cmd: char, lines: &[&str]) {
		self.answers.borrow_mut().insert(cmd, lines.iter().map(|l| l.to_string()).collect());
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
		Rc::new(CannedTransport::new(t, self.answers.clone(), self.rt.clone()))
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
	fn write(&self, _: Vec<u8>, _timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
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
	/// one app at a time in a test process: an app switching builds lets go of a library (the
	/// process's) another test's board may run on, as the one app the real process has never meets
	_one: std::sync::MutexGuard<'static, ()>,
}

static ONE_APP: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
	/// what the user left the Striso as (overrides `disconnected`)
	pub intent: Option<UsbIntent>,
	/// a scripted console on USB instead of the virtual board
	pub scripted: Option<Rc<ScriptedUsb>>,
	/// these settings (the next start of an app)
	pub store: Option<Rc<Store>>,
	/// the virtual board on USB starts unplugged
	pub absent: bool,
	/// the boards' engine slots empty (the Striso on USB and Virtual): strisy alone
	pub empty_slots: bool,
}

impl Default for RigOptions {
	fn default() -> Self {
		Self {
			usb: false,
			disconnected: true,
			through: false,
			on_disk: false,
			options: AppOptions::default(),
			intent: None,
			scripted: None,
			store: None,
			absent: false,
			empty_slots: false,
		}
	}
}

impl Rig {
	pub fn new(lib: PathBuf, o: RigOptions) -> Self {
		let one = ONE_APP.lock().unwrap_or_else(|e| e.into_inner());
		let m = ManualRuntime::new();
		let rt = m.rt();
		let tmp = tempfile::tempdir().expect("a temp dir");
		let store = o
			.store
			.clone()
			.unwrap_or_else(|| Rc::new(if o.on_disk { Store::open(tmp.path().join("settings.json")) } else { Store::memory() }));
		if let Some(i) = o.intent {
			i.store(&store);
		} else if o.disconnected && o.store.is_none() {
			UsbIntent::Off.store(&store);
		}
		let board = o.usb.then(|| start_board_with(&lib, o.empty_slots));
		let usb = board.as_ref().map(|b| VirtualUsb::new(b.clone(), rt.clone()));
		if let Some(u) = &usb {
			u.present.set(!o.absent);
		}
		let audio = Rc::new(FakeAudioBackend::new(None, None));
		let midi = Rc::new(FakeMidiBackend::new(true));
		let mut options = o.options;
		options.virtual_lib = Some(lib.clone());
		options.no_usb = !o.usb && o.scripted.is_none();
		let mut d = AppDeps::new(rt.clone(), options, store.clone());
		d.usb = match &o.scripted {
			Some(s) => Some(s.clone() as Rc<dyn UsbBackend>),
			None => usb.clone().map(|u| u as Rc<dyn UsbBackend>),
		};
		d.audio_backend = Some(audio.clone());
		d.midi_backend = Some(midi.clone());
		d.backup_dir = Some(tmp.path().join("backups"));
		d.random = Some(live_core::params::Random::new(7));
		let ctl = AppController::new(d);
		ctl.virtual_rt.factory.set(!o.empty_slots);
		if o.through {
			ctl.audio.set_through(true);
		}
		Self { m, rt, lib, board, usb, audio, midi, store, ctl, tmp, _one: one }
	}

	/// The boards running now (in real time, the firmware running: not in its bootloader), each by
	/// its native board with its clock (ms of board time).
	fn board_clocks(&self) -> Vec<(usize, u64)> {
		let app = self.ctl.virtual_rt.instrument().map(|i| i.board.clone());
		self.board
			.iter()
			.cloned()
			.chain(app)
			.filter(|b| b.realtime() && !b.in_bootloader())
			.filter_map(|b| Some((b.hold()?.board() as usize, b.time_frames() / 48)))
			.collect()
	}

	/// `ms` of the app's fake time (at most `step` a step), never ahead of real time nor of a
	/// running board's own clock: the client's reply timeouts and the app's waits are on the fake
	/// clock, and the boards answer on theirs, which a loaded machine holds back (their threads not
	/// run). So a timeout passes only once the board has had that time to answer, however loaded
	/// the machine. A board whose clock stands still for 10 s of real time (stopped, reset) is
	/// followed no more in this pass.
	pub fn pass_step(&self, ms: u64, step: u64) {
		struct Followed {
			board: usize,
			/// its clock and fake time when this pass first saw it
			at: u64,
			t: u64,
			/// its clock last, and when that last moved
			last: u64,
			moved: Instant,
		}
		let real = Instant::now();
		let mut t = 0u64;
		let mut followed: Vec<Followed> = Vec::new();
		let mut dropped: Vec<usize> = Vec::new();
		while t < ms {
			std::thread::sleep(Duration::from_millis((step / 4).max(1)));
			let clocks = self.board_clocks();
			// a board gone, or whose clock went back (a reset), is seen afresh
			followed.retain(|f| clocks.iter().any(|&(b, c)| b == f.board && c >= f.last));
			for &(b, c) in &clocks {
				if dropped.contains(&b) {
					continue;
				}
				match followed.iter_mut().find(|f| f.board == b) {
					Some(f) if c > f.last => (f.last, f.moved) = (c, Instant::now()),
					Some(f) if f.moved.elapsed() > Duration::from_secs(10) => dropped.push(b),
					Some(_) => {}
					None => followed.push(Followed { board: b, at: c, t, last: c, moved: Instant::now() }),
				}
			}
			followed.retain(|f| !dropped.contains(&f.board));
			let mut d = step.min(ms - t).min((real.elapsed().as_millis() as u64).saturating_sub(t));
			for f in &followed {
				d = d.min((f.t + (f.last - f.at)).saturating_sub(t));
			}
			if d == 0 {
				continue;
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
			self.ctl.dot() == striso_live::controller::Dot::Virtual
				&& !self.ctl.st().lists_loading
				&& !self.ctl.params(Target::Keys).is_empty()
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

/// The command a write is ("StcV" -> 'V'), or None for anything else.
pub fn command_of(bytes: &[u8]) -> Option<char> {
	(bytes.len() == 4 && &bytes[..3] == b"Stc").then(|| bytes[3] as char)
}

fn lines_of(lines: &[String]) -> Vec<u8> {
	lines.iter().map(|l| format!("{l}\r\n")).collect::<String>().into_bytes()
}

/// The virtual board's console, but the commands in `answers` are answered with those lines
/// instead of reaching the board.
pub struct CannedTransport {
	board: Rc<VirtualBoardTransport>,
	answers: Rc<RefCell<HashMap<char, Vec<String>>>>,
	rt: Rt,
	tx: mpsc::UnboundedSender<Vec<u8>>,
	rx: RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
	forward: Rc<RefCell<Option<striso_proto::rt::Task<()>>>>,
}

impl CannedTransport {
	pub fn new(board: Rc<VirtualBoardTransport>, answers: Rc<RefCell<HashMap<char, Vec<String>>>>, rt: Rt) -> Self {
		let (tx, rx) = mpsc::unbounded();
		Self { board, answers, rt, tx, rx: RefCell::new(Some(rx)), forward: Rc::new(RefCell::new(None)) }
	}
}

impl Transport for CannedTransport {
	fn label(&self) -> String {
		self.board.label()
	}
	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.rx.borrow_mut().take().expect("taken once")
	}
	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		self.board.lost()
	}
	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let (b, tx, rt, slot) = (self.board.clone(), self.tx.clone(), self.rt.clone(), self.forward.clone());
		async move {
			b.open().await?;
			let mut data = b.take_data();
			let t = rt.spawn(async move {
				use futures::StreamExt;
				while let Some(x) = data.next().await {
					if tx.unbounded_send(x).is_err() {
						break;
					}
				}
			});
			*slot.borrow_mut() = Some(t);
			Ok(())
		}
		.boxed_local()
	}
	fn write(&self, bytes: Vec<u8>, timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		if let Some(c) = command_of(&bytes)
			&& let Some(a) = self.answers.borrow().get(&c)
		{
			let _ = self.tx.unbounded_send(lines_of(a));
			return futures::future::ready(Ok(())).boxed_local();
		}
		self.board.write(bytes, timeout)
	}
	fn close(&self) -> LocalBoxFuture<'static, ()> {
		self.forward.borrow_mut().take();
		self.board.close()
	}
}

/// A console that answers only with `answers` (command -> its lines) and is silent otherwise, as a
/// firmware that does not know a command is: an old firmware.
pub struct ScriptedTransport {
	answers: HashMap<char, Vec<String>>,
	tx: mpsc::UnboundedSender<Vec<u8>>,
	rx: RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
}

impl Transport for ScriptedTransport {
	fn label(&self) -> String {
		"scripted".into()
	}
	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.rx.borrow_mut().take().expect("taken once")
	}
	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		futures::future::pending().boxed_local()
	}
	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		futures::future::ready(Ok(())).boxed_local()
	}
	fn write(&self, bytes: Vec<u8>, _timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		if let Some(a) = command_of(&bytes).and_then(|c| self.answers.get(&c)) {
			let _ = self.tx.unbounded_send(lines_of(a));
		}
		futures::future::ready(Ok(())).boxed_local()
	}
	fn close(&self) -> LocalBoxFuture<'static, ()> {
		futures::future::ready(()).boxed_local()
	}
}

/// A Striso on USB whose console is a [`ScriptedTransport`].
pub struct ScriptedUsb(pub HashMap<char, Vec<String>>);

impl ScriptedUsb {
	pub fn new(answers: &[(char, &[&str])]) -> Rc<Self> {
		Rc::new(Self(answers.iter().map(|(c, l)| (*c, l.iter().map(|x| x.to_string()).collect())).collect()))
	}
}

impl UsbBackend for ScriptedUsb {
	fn probe(&self) -> LocalBoxFuture<'static, Result<Probe, String>> {
		futures::future::ready(Ok(Probe { present: true, at: "scripted".into() })).boxed_local()
	}
	fn transport(&self) -> Rc<dyn Transport> {
		let (tx, rx) = mpsc::unbounded();
		Rc::new(ScriptedTransport { answers: self.0.clone(), tx, rx: RefCell::new(Some(rx)) })
	}
	fn dispose(&self) -> LocalBoxFuture<'static, ()> {
		futures::future::ready(()).boxed_local()
	}
}
