//! The session: drives the state machine, opens the mode's Board, keeps it (lost, reboot,
//! reconnect) and ends everything on Disconnect (docs/architecture.md). The domain logic above it
//! (voices, parameters, tuning) gets the board through [`SessionHost`] and never touches USB, the
//! virtual library or the timers here.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use futures::future::LocalBoxFuture;
use striso_proto::rt::{Rt, Subscription, Task};
use striso_proto::{Transport, UsbError, UsbErrorCode};

use super::board::{Board, StrisoBoard};
use super::machine::{FailEv, FailKind, IdleWhy, Mode, RebootWhy, SessionEvent, SessionMachine, SessionState};
use super::resources::{Res, Resources};
use crate::store::{Store, named};

/// What a USB probe found: whether a Striso is on USB, and where.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Probe {
	pub present: bool,
	pub at: String,
}

/// USB as the app sees it (nusb in the app, a fake in tests).
pub trait UsbBackend {
	fn probe(&self) -> LocalBoxFuture<'static, Result<Probe, String>>;
	fn transport(&self) -> Rc<dyn Transport>;
	fn dispose(&self) -> LocalBoxFuture<'static, ()>;
}

/// Where the virtual Striso comes from (the striso_virtual library). It keeps one instrument across
/// a reboot (Save, a reset) and lets it go on [`VirtualRuntime::stop`].
pub trait VirtualRuntime {
	/// A Board for the instrument: the running one again (after a reboot), else a new one. A
	/// [`VirtualError`] when the library is missing or refused.
	fn open(&self) -> LocalBoxFuture<'static, Result<Rc<dyn Board>, VirtualError>>;

	/// The instrument may restart by itself (a reset): true once it is back on its USB.
	fn wait_back(&self) -> LocalBoxFuture<'static, bool>;

	/// The instrument and everything it holds (its output source, MIDI) go.
	fn stop(&self) -> LocalBoxFuture<'static, ()>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualError(pub String);

impl fmt::Display for VirtualError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.0)
	}
}

/// What the session asks of the app.
pub trait SessionHost {
	fn note(&self, text: &str, error: bool);
	fn say(&self, text: &str, info: bool);
	fn clear_banner(&self);

	/// The board answers: read what the UI needs (version, capabilities, voices). None when it may
	/// go live, else why not.
	fn board_up(&self, board: Rc<dyn Board>, current: Rc<dyn Fn() -> bool>) -> LocalBoxFuture<'static, Option<FailEv>>;

	/// The board is live: start what keeps the UI in step (the host's pollers go through
	/// [`Session::every`]).
	fn board_live(&self, board: Rc<dyn Board>);

	/// The board is gone (any reason): forget everything it said.
	fn board_down(&self);

	/// The state changed.
	fn session_changed(&self);

	/// What runs changed (the status shows it; nothing to route).
	fn resources_changed(&self);
}

pub const RECONNECT_DELAY: Duration = Duration::from_millis(4000);
const BUSY_RETRY: Duration = Duration::from_millis(3000);
const BUSY_WINDOW: Duration = Duration::from_millis(30000);
const VIRTUAL_KEY: &str = "virtualOn";

/// What the user left the Striso as: connected (it connects by itself when it appears) or off
/// (Disconnect: it stays away until connected by hand). Kept in the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbIntent {
	Connected,
	Off,
}

named!(UsbIntent { Connected = "connected", Off = "off" });

impl UsbIntent {
	const KEY: &str = "usbIntent";

	/// As the settings keep it; None: never chosen.
	pub fn load(store: &Store) -> Option<Self> {
		Self::from_name(&store.get_str(Self::KEY)?)
	}

	pub fn store(self, store: &Store) {
		store.set(Self::KEY, self.name());
	}
}

#[derive(Default)]
struct Inner {
	board: Option<Rc<dyn Board>>,
	last_present: Option<bool>,
	presence: Option<Task<()>>,
	due: Option<Task<()>>,
	busy_until: Option<Duration>,
	timers: BTreeMap<String, Task<()>>,
	polling: bool,
	disposed: bool,
	/// a new one for every board
	generation: u64,
	/// why the last connect of a reboot did not get the board (the reboot's failure when it ends)
	reboot_fail: Option<FailEv>,
	closed: Option<Subscription>,
}

pub struct Session {
	pub machine: SessionMachine,
	pub resources: Rc<Resources>,
	host: Weak<dyn SessionHost>,
	pub store: Rc<Store>,
	pub usb: Option<Rc<dyn UsbBackend>>,
	pub virtual_rt: Option<Rc<dyn VirtualRuntime>>,
	rt: Rt,
	me: Weak<Session>,
	inner: RefCell<Inner>,
	_subs: Vec<Subscription>,
}

/// One connect: its mode, whether it is quiet (a reconnect: a missing or busy board waits
/// instead of failing), the reboot it comes back from, and its generation (a newer connect or a
/// teardown makes it stale).
struct Attempt {
	mode: Mode,
	quiet: bool,
	reboot: Option<RebootWhy>,
	generation: u64,
}

/// Why a connect did not go live.
enum NotLive {
	/// Nothing more to do: the attempt is stale, or the machine has moved on (lost, waiting).
	Quietly,
	/// It failed (a reboot's connect goes back to the reboot instead).
	Failed(FailEv),
}

impl NotLive {
	fn fail(kind: FailKind, message: impl Into<String>) -> Self {
		NotLive::Failed(FailEv::new(kind, message))
	}
}

impl Session {
	pub fn new(
		rt: Rt,
		host: Weak<dyn SessionHost>,
		store: Rc<Store>,
		usb: Option<Rc<dyn UsbBackend>>,
		virtual_rt: Option<Rc<dyn VirtualRuntime>>,
	) -> Rc<Self> {
		Rc::new_cyclic(|me: &Weak<Session>| {
			let machine = SessionMachine::default();
			let resources = Rc::new(Resources::new());
			let w = me.clone();
			let s1 = machine.listen(move |t| {
				let Some(s) = w.upgrade() else { return };
				let Some(h) = s.host.upgrade() else { return };
				if !t.accepted {
					h.note(&format!("session: refused {}", t.refused.as_deref().unwrap_or("")), false);
					return;
				}
				if t.from != t.to {
					h.note(&format!("session: {} -> {}", t.from, t.to), false);
				}
				s.schedule_presence();
				h.session_changed();
			});
			let hw = host.clone();
			let s2 = resources.changed.listen(move |_| {
				if let Some(h) = hw.upgrade() {
					h.resources_changed();
				}
			});
			Session {
				machine,
				resources,
				host,
				store,
				usb,
				virtual_rt,
				rt,
				me: me.clone(),
				inner: RefCell::new(Inner::default()),
				_subs: vec![s1, s2],
			}
		})
	}

	fn host(&self) -> Option<Rc<dyn SessionHost>> {
		self.host.upgrade()
	}

	fn me(&self) -> Rc<Session> {
		self.me.upgrade().expect("the session")
	}

	fn note(&self, t: &str, error: bool) {
		if let Some(h) = self.host() {
			h.note(t, error);
		}
	}

	pub fn state(&self) -> SessionState {
		self.machine.state()
	}

	pub fn board(&self) -> Option<Rc<dyn Board>> {
		self.inner.borrow().board.clone()
	}

	/// The console of the board being connected or live.
	pub fn client(&self) -> Option<Rc<striso_proto::client::StrisoClient>> {
		self.board().map(|b| b.client())
	}

	pub fn mode(&self) -> Option<Mode> {
		self.state().mode()
	}

	/// A Striso is on USB, from the last probe (None: never probed).
	pub fn last_present(&self) -> Option<bool> {
		self.inner.borrow().last_present
	}

	/// What the user left the Striso as; None: never chosen.
	pub fn intent(&self) -> Option<UsbIntent> {
		UsbIntent::load(&self.store)
	}

	fn set_intent(&self, v: UsbIntent) {
		v.store(&self.store);
	}

	pub fn virtual_wanted(&self) -> bool {
		self.store.get_bool(VIRTUAL_KEY).unwrap_or(false)
	}

	pub fn waiting(&self) -> bool {
		self.state().is_waiting()
	}

	fn disposed(&self) -> bool {
		self.inner.borrow().disposed
	}

	// ------------------------------------------------------------------------------------- start

	/// At start: Virtual again when it was left on, else the Striso when it is on USB, unless the
	/// user let go of it (Disconnect) the last time.
	pub async fn start(&self, virtual_first: bool) {
		// whether a Striso is there, whatever plays first: the presence poll goes from it
		let p = self.usb.is_some() && self.probe().await;
		if self.usb.is_some() {
			self.inner.borrow_mut().last_present = Some(p);
		}
		if virtual_first || (self.virtual_wanted() && self.virtual_rt.is_some()) {
			self.connect(Mode::Virtual, false).await;
			return;
		}
		if self.usb.is_none() {
			return;
		}
		if !self.state().is_idle() {
			return; // something started meanwhile (a click)
		}
		let intent = self.intent();
		if p && intent != Some(UsbIntent::Off) {
			self.note("Striso found at start: connecting", false);
			let me = self.me();
			self.rt
				.spawn(async move {
					me.connect(Mode::Striso, true).await;
				})
				.detach();
			return;
		}
		if intent == Some(UsbIntent::Off) {
			self.machine.on(SessionEvent::Disconnect(IdleWhy::User)); // the status says how to come back
		}
		self.schedule_presence();
		if let Some(h) = self.host() {
			h.session_changed();
		}
	}

	async fn probe(&self) -> bool {
		let Some(u) = self.usb.clone() else { return false };
		match u.probe().await {
			Ok(p) => p.present,
			Err(e) => {
				self.note(&format!("USB: {e}"), true);
				false
			}
		}
	}

	// ----------------------------------------------------------------------------- presence poll

	/// The presence poll runs only while nothing plays and it serves something: a Striso that
	/// appears connects by itself (docs/flows.md 4). Never after Disconnect (the user let go of the
	/// board), never while a session runs.
	fn wants_presence(&self) -> bool {
		if self.disposed() || self.usb.is_none() {
			return false;
		}
		match self.state() {
			SessionState::Idle { why: IdleWhy::User | IdleWhy::ModeSwitch, .. } => return false,
			SessionState::Idle { .. } | SessionState::Failed { .. } => {}
			_ => return false,
		}
		self.intent() != Some(UsbIntent::Off)
	}

	fn schedule_presence(&self) {
		let want = self.wants_presence();
		let has = self.inner.borrow().presence.is_some();
		if want && !has {
			let w = self.me.clone();
			let t = self.rt.periodic(Duration::from_secs(1), move || {
				if let Some(s) = w.upgrade() {
					let s2 = s.clone();
					s.rt.spawn(async move { s2.poll().await }).detach();
				}
			});
			self.inner.borrow_mut().presence = Some(t);
			self.resources.up(Res::PRESENCE, "every 1 s");
		} else if !want && has {
			let t = self.inner.borrow_mut().presence.take();
			drop(t);
			self.resources.down(Res::PRESENCE);
		}
	}

	async fn poll(&self) {
		if self.inner.borrow().polling || !self.wants_presence() {
			return;
		}
		self.inner.borrow_mut().polling = true;
		let p = self.probe().await;
		let was = {
			let mut i = self.inner.borrow_mut();
			i.polling = false;
			i.last_present.replace(p)
		};
		if was != Some(p)
			&& let Some(h) = self.host()
		{
			h.session_changed();
		}
		if !self.wants_presence() {
			return;
		}
		if p && was != Some(true) {
			self.wait("Striso plugged in", RECONNECT_DELAY);
		}
	}

	/// A connect of the Striso is due after `after` (Waiting).
	fn wait(&self, why: &str, after: Duration) {
		let now = self.rt.now();
		{
			let mut i = self.inner.borrow_mut();
			i.due = None;
			if i.busy_until.is_none() {
				i.busy_until = Some(now + after + BUSY_WINDOW);
			}
		}
		if !self.machine.on(SessionEvent::Wait { mode: Mode::Striso, why: why.into(), at: now + after }).accepted {
			return;
		}
		self.note(&format!("{why}: connecting in {} s", after.as_millis() as f64 / 1000.0), false);
		self.resources.up(Res::RECONNECT, why);
		let w = self.me.clone();
		let t = self.rt.timer(after, move || {
			let Some(s) = w.upgrade() else { return };
			if let Some(t) = s.inner.borrow_mut().due.take() {
				t.detach();
			}
			s.resources.down(Res::RECONNECT);
			if s.state().is_waiting() {
				let s2 = s.clone();
				s.rt.spawn(async move {
					s2.connect(Mode::Striso, true).await;
				})
				.detach();
			}
		});
		self.inner.borrow_mut().due = Some(t);
	}

	fn cancel_due(&self) {
		let t = self.inner.borrow_mut().due.take();
		drop(t);
		self.resources.down(Res::RECONNECT);
	}

	// ----------------------------------------------------------------------------------- connect

	/// The session's generation is still `g` (no other board, not disposed).
	fn is_current(&self, g: u64) -> bool {
		let i = self.inner.borrow();
		i.generation == g && !i.disposed
	}

	/// Connects `m`; another mode running is ended first (a full teardown). Returns true when live.
	pub async fn connect(&self, m: Mode, quiet: bool) -> bool {
		let s = self.state();
		if s.is_connecting() {
			return false;
		}
		if s.live() && s.mode() == Some(m) {
			return true;
		}
		let Some(a) = self.start_attempt(m, quiet, &s).await else { return false };
		let live = match self.open_board(&a).await {
			Ok(b) => self.bring_live(&a, b).await,
			Err(e) => Err(e),
		};
		match live {
			Ok(()) => true,
			Err(NotLive::Quietly) => false,
			// a newer connect or a teardown has the session now: what this one found is its own
			Err(NotLive::Failed(_)) if !self.is_current(a.generation) => false,
			Err(NotLive::Failed(f)) => match a.reboot {
				// a reboot's connect that does not get the board yet stays in the reboot (the one
				// that waits for the board tries again, or fails it with this reason)
				Some(why) => {
					self.inner.borrow_mut().reboot_fail = Some(f);
					self.machine.on(SessionEvent::Reboot(why));
					false
				}
				None => self.fail_mode(a.mode, f).await,
			},
		}
	}

	/// The connect's start: another mode ended, the machine in Connecting, a new generation. None
	/// when the machine refuses it.
	async fn start_attempt(&self, mode: Mode, quiet: bool, s: &SessionState) -> Option<Attempt> {
		if s.live() || matches!(s, SessionState::Rebooting { mode: r, .. } if *r != mode) {
			self.disconnect(IdleWhy::ModeSwitch).await;
		}
		if !quiet {
			self.inner.borrow_mut().busy_until = None;
		}
		let reboot = match s {
			SessionState::Rebooting { why, .. } => Some(*why),
			_ => None,
		};
		if !self.machine.on(SessionEvent::Connect { mode, quiet }).accepted {
			return None;
		}
		self.cancel_due();
		if let Some(h) = self.host() {
			h.clear_banner();
		}
		let generation = {
			let mut i = self.inner.borrow_mut();
			i.generation += 1;
			i.generation
		};
		Some(Attempt { mode, quiet, reboot, generation })
	}

	/// The mode's board, its console open.
	async fn open_board(&self, a: &Attempt) -> Result<Rc<dyn Board>, NotLive> {
		let b = match a.mode {
			Mode::Striso => self.find_striso(a).await?,
			Mode::Virtual => self.start_virtual(a).await?,
		};
		self.open_console(a, &b).await?;
		Ok(b)
	}

	async fn find_striso(&self, a: &Attempt) -> Result<Rc<dyn Board>, NotLive> {
		let Some(usb) = self.usb.clone() else {
			return Err(NotLive::fail(FailKind::NoUsb, "USB is switched off in this run (--no-usb). Play the virtual Striso instead."));
		};
		self.machine.on(SessionEvent::Step("looking for the Striso".into()));
		let present = self.probe().await;
		if !self.is_current(a.generation) {
			return Err(NotLive::Quietly);
		}
		self.inner.borrow_mut().last_present = Some(present);
		if !present {
			if a.quiet && a.reboot.is_none() {
				self.machine.on(SessionEvent::Lost { unplugged: true, note: None });
				return Err(NotLive::Quietly);
			}
			return Err(NotLive::fail(FailKind::NotFound, "No Striso on USB."));
		}
		Ok(Rc::new(StrisoBoard::new(&self.rt, usb.transport())))
	}

	async fn start_virtual(&self, a: &Attempt) -> Result<Rc<dyn Board>, NotLive> {
		let Some(v) = self.virtual_rt.clone() else {
			return Err(NotLive::fail(FailKind::Library, "The virtual Striso is not available in this run."));
		};
		self.machine.on(SessionEvent::Step("starting the virtual Striso".into()));
		let opened = v.open().await;
		if !self.is_current(a.generation) {
			// a newer Virtual connect plays the instrument; anything else ended it already
			if opened.is_ok() && self.state().mode() != Some(Mode::Virtual) {
				v.stop().await;
			}
			return Err(NotLive::Quietly);
		}
		opened.map_err(|e| NotLive::fail(FailKind::Library, e.0))
	}

	/// Opens the board's console. A busy board on a quiet connect is tried again later (Waiting),
	/// while the busy window lasts.
	async fn open_console(&self, a: &Attempt, b: &Rc<dyn Board>) -> Result<(), NotLive> {
		self.machine.on(SessionEvent::Step("opening".into()));
		if let Err(e) = b.open().await {
			if !self.is_current(a.generation) {
				return Err(NotLive::Quietly);
			}
			let busy = matches!(e.code, UsbErrorCode::Busy | UsbErrorCode::Denied);
			if busy && a.reboot.is_some() {
				return Err(NotLive::fail(FailKind::Busy, e.message));
			}
			let busy_until = self.inner.borrow().busy_until;
			if busy && a.quiet && busy_until.is_some_and(|u| self.rt.now() + BUSY_RETRY < u) {
				self.note(&format!("board busy: {e}"), false);
				self.wait("Board busy (being updated?)", BUSY_RETRY);
				return Err(NotLive::Quietly);
			}
			self.inner.borrow_mut().busy_until = None;
			let kind = if busy {
				FailKind::Busy
			} else if e.code == UsbErrorCode::NoDriver {
				FailKind::NoDriver
			} else {
				FailKind::Other
			};
			return Err(NotLive::fail(kind, e.message));
		}
		self.inner.borrow_mut().busy_until = None;
		if !self.is_current(a.generation) {
			b.close().await;
			return Err(NotLive::Quietly);
		}
		Ok(())
	}

	/// The open board becomes the session's: watched for its loss, read by the host, then live.
	async fn bring_live(&self, a: &Attempt, b: Rc<dyn Board>) -> Result<(), NotLive> {
		let old = self.inner.borrow_mut().board.replace(b.clone());
		if let Some(o) = old.filter(|o| !Rc::ptr_eq(o, &b)) {
			o.close().await;
		}
		self.resources.up(Res::CONSOLE, &b.label());
		{
			let w = self.me.clone();
			let wb = Rc::downgrade(&b);
			let sub = b.client().closed.listen(move |reason: &Option<UsbError>| {
				if let (Some(s), Some(b)) = (w.upgrade(), wb.upgrade()) {
					s.on_closed(&b, reason.clone());
				}
			});
			self.inner.borrow_mut().closed = Some(sub);
		}

		self.machine.on(SessionEvent::Step("reading the board".into()));
		let generation = a.generation;
		let f = match self.host() {
			None => None,
			Some(h) => {
				let w = self.me.clone();
				let wb = Rc::downgrade(&b);
				let current: Rc<dyn Fn() -> bool> = Rc::new(move || {
					let (Some(s), Some(b)) = (w.upgrade(), wb.upgrade()) else { return false };
					s.is_current(generation) && s.board().is_some_and(|x| Rc::ptr_eq(&x, &b))
				});
				h.board_up(b.clone(), current).await
			}
		};
		if !self.is_current(generation) || !self.board().is_some_and(|x| Rc::ptr_eq(&x, &b)) {
			return Err(NotLive::Quietly);
		}
		if f.is_some() || !b.client().is_open() {
			self.end().await;
			return Err(NotLive::Failed(f.unwrap_or_else(|| FailEv::new(FailKind::Other, "The board went away while connecting."))));
		}
		if !self.machine.on(SessionEvent::Ready).accepted {
			// the machine moved on (lost, failed): the board is let go of, not kept without a session
			self.end().await;
			if a.mode == Mode::Virtual && self.state().mode() != Some(Mode::Virtual) {
				self.stop_virtual().await;
			}
			return Err(NotLive::Quietly);
		}
		if a.mode == Mode::Striso {
			self.set_intent(UsbIntent::Connected);
			self.inner.borrow_mut().last_present = Some(true);
		}
		self.store.set(VIRTUAL_KEY, a.mode == Mode::Virtual);
		if let Some(h) = self.host() {
			h.board_live(b);
		}
		Ok(())
	}

	/// The session failed: the state carries the kind and the message; the host shows the problem
	/// and its fix from the state (docs/flows.md 7).
	fn fail(&self, f: FailEv) -> bool {
		self.machine.on(SessionEvent::Fail(f));
		false
	}

	/// [`Session::fail`] of a connect of `mode`: a failed Virtual holds no instrument (nothing
	/// renders behind a failure, and the next build chosen starts from none).
	async fn fail_mode(&self, mode: Mode, f: FailEv) -> bool {
		if mode == Mode::Virtual {
			self.stop_virtual().await;
		}
		self.fail(f)
	}

	/// The virtual instrument and what it holds go.
	async fn stop_virtual(&self) {
		if let Some(v) = self.virtual_rt.clone() {
			v.stop().await;
		}
		self.resources.down(Res::VIRTUAL_BOARD);
	}

	// -------------------------------------------------------------------------------- disconnect

	/// Ends the whole session: the console, the stream, every poller, the virtual instrument and its
	/// sound. `why` User (Disconnect): the Striso stays away until it is connected again by hand;
	/// Stopped (Stop, Virtual): nothing plays, the Striso's standing is untouched.
	pub async fn disconnect(&self, why: IdleWhy) {
		if why == IdleWhy::User {
			let s = self.state();
			if s.mode() == Some(Mode::Striso) || s.is_waiting() {
				self.set_intent(UsbIntent::Off);
			}
			self.store.set(VIRTUAL_KEY, false);
		} else if why == IdleWhy::Stopped {
			self.store.set(VIRTUAL_KEY, false);
		}
		self.cancel_due();
		{
			let mut i = self.inner.borrow_mut();
			i.busy_until = None;
			i.generation += 1;
		}
		self.machine.on(SessionEvent::Disconnect(why));
		self.end().await;
		self.stop_virtual().await;
		if let Some(h) = self.host() {
			h.session_changed();
		}
	}

	/// Lets go of the board: pollers, the console. The state is the caller's.
	async fn end(&self) {
		let (timers, b, closed) = {
			let mut i = self.inner.borrow_mut();
			(std::mem::take(&mut i.timers), i.board.take(), i.closed.take())
		};
		for n in timers.keys() {
			self.resources.down(n);
		}
		drop(timers);
		drop(closed);
		if let Some(h) = self.host() {
			h.board_down();
		}
		if let Some(b) = b {
			b.close().await;
		}
		self.resources.down(Res::CONSOLE);
		self.resources.down(Res::STREAM);
	}

	fn on_closed(&self, b: &Rc<dyn Board>, reason: Option<UsbError>) {
		let Some(reason) = reason else { return };
		if !self.board().is_some_and(|x| Rc::ptr_eq(&x, b)) {
			return;
		}
		let s = self.state();
		let me = self.me();
		self.rt.spawn(async move { me.end().await }).detach();
		if s.is_rebooting() {
			return; // expected
		}
		let unplugged = reason.code == UsbErrorCode::Unplugged;
		let auto = b.caps().usb && self.intent() == Some(UsbIntent::Connected);
		if b.caps().usb {
			if unplugged {
				self.inner.borrow_mut().last_present = Some(false);
			}
			self.machine.on(SessionEvent::Lost { unplugged, note: Some(reason.message.clone()) });
			let h = self.host();
			if unplugged {
				if let Some(h) = h {
					h.say(
						if auto {
							"The Striso was unplugged. It reconnects by itself a few seconds after it is back."
						} else {
							"The Striso was unplugged."
						},
						true,
					);
				}
			} else {
				if let Some(h) = h {
					h.say(&reason.message, false);
				}
				if auto {
					self.wait("connection lost", RECONNECT_DELAY);
				}
			}
		} else {
			// a board on this computer restarted (a reset): it comes back by itself
			self.inner.borrow_mut().reboot_fail = None;
			self.machine.on(SessionEvent::Reboot(RebootWhy::Reset));
			let me = self.me();
			self.rt
				.spawn(async move {
					me.come_back_virtual().await;
				})
				.detach();
		}
	}

	/// The virtual instrument back after its restart, connected again: true when live. Nobody tries
	/// again after it: when it does not come back or does not answer, the session fails (never left
	/// in Rebooting).
	async fn come_back_virtual(&self) -> bool {
		let back = match self.virtual_rt.clone() {
			Some(v) => v.wait_back().await,
			None => false,
		};
		if !self.state().is_rebooting() {
			return false;
		}
		if back && self.connect(Mode::Virtual, true).await {
			return true;
		}
		if !self.state().is_rebooting() {
			return false;
		}
		let why = if back {
			"The virtual Striso did not answer after its restart."
		} else {
			"The virtual Striso did not come back after its restart."
		};
		self.fail_mode(Mode::Virtual, FailEv::new(FailKind::Other, why)).await
	}

	// ------------------------------------------------------------------------------------ reboots

	/// The board goes away on purpose (Save to Striso): the session goes to Rebooting, then sends
	/// `send`, the command that sends the board away (from Rebooting: the board may leave as soon as
	/// it has the command, before its write is done; the write may fail as it goes, 1 s at most),
	/// and lets go of the console; [`Session::come_back`] connects again.
	/// False, and nothing done, when it can't: the session is not live, or the command can't go
	/// (the console has closed).
	pub async fn begin_reboot(&self, why: RebootWhy, send: Option<Vec<u8>>) -> bool {
		if send.is_some() && !self.client().is_some_and(|c| c.is_open()) {
			return false;
		}
		if !self.machine.on(SessionEvent::Reboot(why)).accepted {
			return false;
		}
		self.inner.borrow_mut().reboot_fail = None;
		self.cancel_due();
		self.inner.borrow_mut().generation += 1;
		if let (Some(bytes), Some(c)) = (send, self.client()) {
			let _ = self.rt.timeout(Duration::from_secs(1), c.send(bytes)).await;
		}
		self.end().await;
		true
	}

	/// After a reboot: the same mode again (the Striso: up to 40 s for it to be back on USB).
	pub async fn come_back(&self) -> bool {
		let s = self.state();
		let SessionState::Rebooting { mode, .. } = s else { return false };
		if mode == Mode::Virtual {
			return self.come_back_virtual().await;
		}
		let t0 = self.rt.now();
		while self.rt.now() - t0 < Duration::from_secs(40) && !self.disposed() && self.state().is_rebooting() {
			if self.usb.is_some() && self.probe().await {
				if self.connect(Mode::Striso, true).await {
					return true;
				}
				if !self.state().is_rebooting() {
					return false;
				}
			} else {
				// not on USB now: what an earlier connect found is about a board that left
				self.inner.borrow_mut().reboot_fail = None;
			}
			self.rt.sleep(Duration::from_millis(1500)).await;
		}
		if self.state().is_rebooting() {
			// why its last connect did not get it (busy: another program has it), else it is not back
			let why = self.inner.borrow_mut().reboot_fail.take();
			self.fail(why.unwrap_or_else(|| FailEv::new(FailKind::NotBack, "Saved, but the Striso did not come back.")));
		}
		false
	}

	// ----------------------------------------------------------------------------------- pollers

	/// A periodic job of this board's session, named for the resources: it ends with the session.
	pub fn every(&self, name: &str, d: Duration, f: impl FnMut() + 'static, what: &str) {
		let t = self.rt.periodic(d, f);
		let old = self.inner.borrow_mut().timers.insert(name.to_string(), t);
		drop(old);
		self.resources.up(name, &if what.is_empty() { format!("every {} ms", d.as_millis()) } else { what.to_string() });
	}

	/// The board's stream (StcS), once the host has read the board: the session's resource, ended
	/// with the board.
	pub fn start_stream(&self, c: &striso_proto::client::StrisoClient) {
		c.start_stream();
		self.resources.up(Res::STREAM, "StcS");
	}

	pub fn stop_every(&self, name: &str) {
		let t = self.inner.borrow_mut().timers.remove(name);
		drop(t);
		self.resources.down(name);
	}

	pub fn runs(&self, name: &str) -> bool {
		self.inner.borrow().timers.contains_key(name)
	}

	// ----------------------------------------------------------------------------------- the end

	pub async fn dispose(&self) {
		let p = {
			let mut i = self.inner.borrow_mut();
			i.disposed = true;
			i.generation += 1;
			i.presence.take()
		};
		self.cancel_due();
		drop(p);
		self.resources.down(Res::PRESENCE);
		self.end().await;
		if let Some(v) = self.virtual_rt.clone() {
			v.stop().await;
		}
	}
}
