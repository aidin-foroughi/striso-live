//! The session's states and every transition between them, in one place (docs/architecture.md).
//! No I/O: the Session drives it and acts on what it allows.
use std::cell::RefCell;
use std::fmt;
use std::time::Duration;

use striso_proto::rt::{Signal, Subscription};

/// Striso: the hardware over its USB console. Virtual: the firmware as a soft instrument on the
/// computer (no USB session with any board).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
	Striso,
	Virtual,
}

impl Mode {
	pub fn name(self) -> &'static str {
		match self {
			Mode::Striso => "striso",
			Mode::Virtual => "virtual",
		}
	}
}

/// Why the session is idle: never connected; the user let go of the Striso (Disconnect: it stays
/// away); the user stopped Virtual (a Striso plugged in from now on connects by itself); unplugged;
/// the connection was lost; one mode ended for the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IdleWhy {
	Start,
	User,
	Stopped,
	Unplugged,
	Lost,
	ModeSwitch,
}

impl IdleWhy {
	pub fn name(self) -> &'static str {
		match self {
			IdleWhy::Start => "start",
			IdleWhy::User => "user",
			IdleWhy::Stopped => "stopped",
			IdleWhy::Unplugged => "unplugged",
			IdleWhy::Lost => "lost",
			IdleWhy::ModeSwitch => "modeSwitch",
		}
	}
}

/// Why the board goes away on purpose (and comes back by itself).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RebootWhy {
	/// Save: the Striso restarts into its bootloader, the settings are written to its drive.
	Save,
	/// A board on this computer (Virtual) restarted by itself.
	Reset,
}

impl RebootWhy {
	pub fn name(self) -> &'static str {
		match self {
			RebootWhy::Save => "save",
			RebootWhy::Reset => "reset",
		}
	}
}

/// What failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FailKind {
	Busy,
	NoDriver,
	NotFound,
	/// Saved, but the Striso did not come back on USB in time.
	NotBack,
	NeedsUpdate,
	Library,
	NoUsb,
	Other,
}

impl FailKind {
	pub fn name(self) -> &'static str {
		match self {
			FailKind::Busy => "busy",
			FailKind::NoDriver => "noDriver",
			FailKind::NotFound => "notFound",
			FailKind::NotBack => "notBack",
			FailKind::NeedsUpdate => "needsUpdate",
			FailKind::Library => "library",
			FailKind::NoUsb => "noUsb",
			FailKind::Other => "other",
		}
	}
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionState {
	Idle {
		why: IdleWhy,
		note: Option<String>,
	},
	/// A connect is due at `at` (a Striso came back; or it was busy and is tried again).
	Waiting {
		mode: Mode,
		why: String,
		at: Duration,
	},
	Connecting {
		mode: Mode,
		step: String,
		/// A quiet connect (at start, a reconnect): a busy board waits instead of failing loudly.
		quiet: bool,
	},
	Live {
		mode: Mode,
	},
	/// The board goes away on purpose (Save, a reset) and comes back by itself.
	Rebooting {
		mode: Mode,
		why: RebootWhy,
	},
	Failed {
		mode: Mode,
		kind: FailKind,
		message: String,
	},
}

impl Default for SessionState {
	fn default() -> Self {
		SessionState::idle(IdleWhy::Start)
	}
}

impl SessionState {
	pub fn idle(why: IdleWhy) -> Self {
		SessionState::Idle { why, note: None }
	}

	/// The mode the state is about (None when idle).
	pub fn mode(&self) -> Option<Mode> {
		match self {
			SessionState::Idle { .. } => None,
			SessionState::Waiting { mode, .. }
			| SessionState::Connecting { mode, .. }
			| SessionState::Live { mode }
			| SessionState::Rebooting { mode, .. }
			| SessionState::Failed { mode, .. } => Some(*mode),
		}
	}

	pub fn live(&self) -> bool {
		matches!(self, SessionState::Live { .. })
	}

	pub fn is_idle(&self) -> bool {
		matches!(self, SessionState::Idle { .. })
	}
	pub fn is_waiting(&self) -> bool {
		matches!(self, SessionState::Waiting { .. })
	}
	pub fn is_connecting(&self) -> bool {
		matches!(self, SessionState::Connecting { .. })
	}
	pub fn is_rebooting(&self) -> bool {
		matches!(self, SessionState::Rebooting { .. })
	}
	pub fn is_failed(&self) -> bool {
		matches!(self, SessionState::Failed { .. })
	}

	/// Idle because the connection went (unplugged or lost), not ended by the user.
	pub fn lost(&self) -> bool {
		matches!(self, SessionState::Idle { why: IdleWhy::Unplugged | IdleWhy::Lost, .. })
	}

	/// The kind of state (the log's words).
	pub fn kind_name(&self) -> &'static str {
		match self {
			SessionState::Idle { .. } => "Idle",
			SessionState::Waiting { .. } => "Waiting",
			SessionState::Connecting { .. } => "Connecting",
			SessionState::Live { .. } => "Live",
			SessionState::Rebooting { .. } => "Rebooting",
			SessionState::Failed { .. } => "Failed",
		}
	}
}

impl fmt::Display for SessionState {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			SessionState::Idle { why, note } => match note {
				Some(n) => write!(f, "Idle({}: {n})", why.name()),
				None => write!(f, "Idle({})", why.name()),
			},
			SessionState::Waiting { mode, why, .. } => write!(f, "Waiting({}, {why})", mode.name()),
			SessionState::Connecting { mode, step, .. } => write!(f, "Connecting({}, {step})", mode.name()),
			SessionState::Live { mode } => write!(f, "Live({})", mode.name()),
			SessionState::Rebooting { mode, why } => write!(f, "Rebooting({}, {})", mode.name(), why.name()),
			SessionState::Failed { mode, kind, message } => write!(f, "Failed({}, {}: {message})", mode.name(), kind.name()),
		}
	}
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionEvent {
	/// The user (or the app at start) wants `mode` now.
	Connect {
		mode: Mode,
		quiet: bool,
	},
	/// The board was found while idle (or busy): connect at `at`.
	Wait {
		mode: Mode,
		why: String,
		at: Duration,
	},
	/// A step of the connect (for the status).
	Step(String),
	/// The board answers and has what the app needs.
	Ready,
	Fail(FailEv),
	/// The connection went away without being asked to (unplugged or an I/O error).
	Lost {
		unplugged: bool,
		note: Option<String>,
	},
	Reboot(RebootWhy),
	/// The user's Disconnect (or a mode switch, or quitting).
	Disconnect(IdleWhy),
}

impl SessionEvent {
	pub fn connect(mode: Mode) -> Self {
		SessionEvent::Connect { mode, quiet: false }
	}

	/// The event's name (the refusals' words).
	pub fn type_name(&self) -> &'static str {
		match self {
			SessionEvent::Connect { .. } => "ConnectEv",
			SessionEvent::Wait { .. } => "WaitEv",
			SessionEvent::Step(_) => "StepEv",
			SessionEvent::Ready => "ReadyEv",
			SessionEvent::Fail(_) => "FailEv",
			SessionEvent::Lost { .. } => "LostEv",
			SessionEvent::Reboot(_) => "RebootEv",
			SessionEvent::Disconnect(_) => "DisconnectEv",
		}
	}
}

/// A failure: its kind and the message.
#[derive(Clone, Debug, PartialEq)]
pub struct FailEv {
	pub kind: FailKind,
	pub message: String,
}

impl FailEv {
	pub fn new(kind: FailKind, message: impl Into<String>) -> Self {
		Self { kind, message: message.into() }
	}
}

impl From<FailEv> for SessionEvent {
	fn from(f: FailEv) -> Self {
		SessionEvent::Fail(f)
	}
}

/// The result of an event: the new state, or why it was refused.
#[derive(Clone, Debug)]
pub struct Transition {
	pub from: SessionState,
	pub to: SessionState,
	pub event: SessionEvent,
	pub accepted: bool,
	pub refused: Option<String>,
}

pub struct SessionMachine {
	state: RefCell<SessionState>,
	transitions: Signal<Transition>,
}

impl Default for SessionMachine {
	fn default() -> Self {
		Self::new(SessionState::default())
	}
}

impl SessionMachine {
	pub fn new(state: SessionState) -> Self {
		Self { state: RefCell::new(state), transitions: Signal::new() }
	}

	pub fn state(&self) -> SessionState {
		self.state.borrow().clone()
	}

	/// Every transition, the refused ones too.
	pub fn listen(&self, f: impl Fn(&Transition) + 'static) -> Subscription {
		self.transitions.listen(f)
	}

	/// What `e` does in `s`: the next state, or None when it is refused.
	pub fn next(s: &SessionState, e: &SessionEvent) -> Option<SessionState> {
		use SessionEvent as E;
		use SessionState as S;
		match (s, e) {
			// connect: from anything that is not already connecting or live in that mode
			(S::Idle { .. } | S::Failed { .. } | S::Waiting { .. }, E::Connect { mode, quiet }) => {
				Some(S::Connecting { mode: *mode, step: "starting".into(), quiet: *quiet })
			}
			(S::Rebooting { mode: m, .. }, E::Connect { mode, .. }) if m == mode => {
				Some(S::Connecting { mode: *mode, step: "coming back".into(), quiet: true })
			}
			(S::Idle { .. } | S::Failed { .. }, E::Wait { mode, why, at }) => Some(S::Waiting { mode: *mode, why: why.clone(), at: *at }),
			// a busy board during a quiet connect waits for the next try
			(S::Connecting { mode, quiet: true, .. }, E::Wait { mode: m, why, at }) if m == mode => {
				Some(S::Waiting { mode: *mode, why: why.clone(), at: *at })
			}
			(S::Connecting { mode, quiet, .. }, E::Step(step)) => Some(S::Connecting { mode: *mode, step: step.clone(), quiet: *quiet }),
			(S::Connecting { mode, .. }, E::Ready) => Some(S::Live { mode: *mode }),
			(S::Connecting { mode, .. } | S::Rebooting { mode, .. } | S::Live { mode }, E::Fail(f)) => {
				Some(S::Failed { mode: *mode, kind: f.kind, message: f.message.clone() })
			}
			(S::Connecting { .. } | S::Live { .. } | S::Waiting { .. }, E::Lost { unplugged, note }) => {
				Some(S::Idle { why: if *unplugged { IdleWhy::Unplugged } else { IdleWhy::Lost }, note: note.clone() })
			}
			// expected: the board restarts
			(S::Rebooting { .. }, E::Lost { .. }) => Some(s.clone()),
			(S::Live { mode } | S::Connecting { mode, .. }, E::Reboot(why)) => Some(S::Rebooting { mode: *mode, why: *why }),
			(_, E::Disconnect(why)) => Some(S::idle(*why)),
			_ => None,
		}
	}

	/// Applies `e`; returns the transition (refused ones leave the state as it is).
	pub fn on(&self, e: SessionEvent) -> Transition {
		let from = self.state();
		let to = Self::next(&from, &e);
		let t = match to {
			None => Transition { refused: Some(format!("{} in {from}", e.type_name())), to: from.clone(), from, event: e, accepted: false },
			Some(to) => {
				*self.state.borrow_mut() = to.clone();
				Transition { from, to, event: e, accepted: true, refused: None }
			}
		};
		self.transitions.emit(&t);
		t
	}
}
