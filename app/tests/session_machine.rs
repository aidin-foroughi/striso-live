//! Every transition of the session's state machine (docs/architecture.md), the refused ones too.
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use striso_live::session::*;

const AT: Duration = Duration::from_secs(12 * 3600);

fn go(s: &SessionState, e: SessionEvent) -> SessionState {
	SessionMachine::next(s, &e).unwrap_or_else(|| s.clone())
}

fn refused(s: &SessionState, e: SessionEvent) -> bool {
	SessionMachine::next(s, &e).is_none()
}

fn idle() -> SessionState {
	SessionState::idle(IdleWhy::Start)
}

fn connecting(m: Mode, step: &str, quiet: bool) -> SessionState {
	SessionState::Connecting { mode: m, step: step.into(), quiet }
}

fn live(m: Mode) -> SessionState {
	SessionState::Live { mode: m }
}

fn waiting(why: &str) -> SessionState {
	SessionState::Waiting { mode: Mode::Striso, why: why.into(), at: AT }
}

fn failed(k: FailKind, msg: &str) -> SessionState {
	SessionState::Failed { mode: Mode::Striso, kind: k, message: msg.into() }
}

fn rebooting(m: Mode, why: RebootWhy) -> SessionState {
	SessionState::Rebooting { mode: m, why }
}

fn wait_ev(why: &str) -> SessionEvent {
	SessionEvent::Wait { mode: Mode::Striso, why: why.into(), at: AT }
}

fn lost() -> SessionEvent {
	SessionEvent::Lost { unplugged: true, note: None }
}

fn fail(k: FailKind, m: &str) -> SessionEvent {
	SessionEvent::Fail(FailEv::new(k, m))
}

const ALL_KINDS: [FailKind; 8] = [
	FailKind::Busy,
	FailKind::NoDriver,
	FailKind::NotFound,
	FailKind::NotBack,
	FailKind::NeedsUpdate,
	FailKind::Library,
	FailKind::NoUsb,
	FailKind::Other,
];

#[test]
fn connect_idle_failed_and_waiting_connect_in_either_mode() {
	for from in
		[idle(), SessionState::idle(IdleWhy::User), SessionState::idle(IdleWhy::Unplugged), failed(FailKind::Busy, "busy"), waiting("back")]
	{
		for m in [Mode::Striso, Mode::Virtual] {
			let s = go(&from, SessionEvent::connect(m));
			assert!(s.is_connecting(), "{from}");
			assert_eq!(s.mode(), Some(m));
		}
	}
}

#[test]
fn connect_a_quiet_connect_stays_quiet_through_its_steps() {
	let s = go(&idle(), SessionEvent::Connect { mode: Mode::Striso, quiet: true });
	let s = go(&s, SessionEvent::Step("version".into()));
	assert_eq!(s, connecting(Mode::Striso, "version", true));
}

#[test]
fn connect_connecting_or_live_refuses_another_connect() {
	assert!(refused(&connecting(Mode::Striso, "x", false), SessionEvent::connect(Mode::Virtual)));
	assert!(refused(&live(Mode::Striso), SessionEvent::connect(Mode::Virtual)));
	assert!(refused(&live(Mode::Virtual), SessionEvent::connect(Mode::Virtual)));
}

#[test]
fn connect_ready_makes_it_live_ready_anywhere_else_is_refused() {
	assert_eq!(go(&connecting(Mode::Virtual, "x", false), SessionEvent::Ready), live(Mode::Virtual));
	for s in [idle(), live(Mode::Striso), rebooting(Mode::Striso, RebootWhy::Save), waiting("w")] {
		assert!(refused(&s, SessionEvent::Ready), "{s}");
	}
}

#[test]
fn connect_steps_only_while_connecting() {
	assert!(refused(&idle(), SessionEvent::Step("x".into())));
	assert!(refused(&live(Mode::Striso), SessionEvent::Step("x".into())));
}

#[test]
fn errors_a_failed_connect_is_failed_with_its_kind() {
	for k in ALL_KINDS {
		let s = go(&connecting(Mode::Striso, "x", false), fail(k, "why"));
		assert_eq!(s, failed(k, "why"));
	}
}

#[test]
fn errors_needs_a_firmware_update_then_a_connect_again_works() {
	let s = go(&connecting(Mode::Striso, "capabilities", false), fail(FailKind::NeedsUpdate, "This Striso needs a firmware update"));
	assert!(s.is_failed());
	assert!(go(&s, SessionEvent::connect(Mode::Striso)).is_connecting());
}

#[test]
fn errors_a_fail_while_live_and_while_rebooting() {
	assert!(go(&live(Mode::Striso), fail(FailKind::Other, "x")).is_failed());
	assert!(go(&rebooting(Mode::Striso, RebootWhy::Save), fail(FailKind::NotFound, "gone")).is_failed());
}

#[test]
fn errors_fail_while_idle_or_waiting_is_refused() {
	assert!(refused(&idle(), fail(FailKind::Other, "x")));
	assert!(refused(&waiting("w"), fail(FailKind::Other, "x")));
}

#[test]
fn errors_busy_during_a_quiet_connect_waits_a_loud_one_fails() {
	let s = go(&connecting(Mode::Striso, "open", true), wait_ev("busy"));
	assert!(matches!(s, SessionState::Waiting { at, .. } if at == AT));
	assert!(refused(&connecting(Mode::Striso, "open", false), wait_ev("busy")));
}

#[test]
fn lost_while_live_or_connecting_is_idle_unplugged_or_lost() {
	assert_eq!(go(&live(Mode::Striso), lost()), SessionState::idle(IdleWhy::Unplugged));
	assert_eq!(
		go(&live(Mode::Striso), SessionEvent::Lost { unplugged: false, note: Some("I/O".into()) }),
		SessionState::Idle { why: IdleWhy::Lost, note: Some("I/O".into()) }
	);
	assert!(go(&connecting(Mode::Virtual, "x", false), lost()).is_idle());
	assert!(go(&live(Mode::Striso), lost()).lost());
}

#[test]
fn lost_unplugged_while_a_reconnect_waits_is_idle() {
	assert!(go(&waiting("w"), lost()).is_idle());
}

#[test]
fn lost_a_reboot_expects_lost_then_comes_back_through_connecting() {
	let s = go(&live(Mode::Striso), SessionEvent::Reboot(RebootWhy::Save));
	assert_eq!(s, rebooting(Mode::Striso, RebootWhy::Save));
	assert_eq!(go(&s, lost()), s);
	let s = go(&s, SessionEvent::connect(Mode::Striso));
	assert!(matches!(s, SessionState::Connecting { quiet: true, .. }));
	assert!(go(&s, SessionEvent::Ready).live());
}

#[test]
fn lost_a_reboot_comes_back_only_in_its_own_mode() {
	assert!(refused(&rebooting(Mode::Striso, RebootWhy::Save), SessionEvent::connect(Mode::Virtual)));
}

#[test]
fn lost_reboot_while_idle_is_refused() {
	assert!(refused(&idle(), SessionEvent::Reboot(RebootWhy::Save)));
}

#[test]
fn lost_while_idle_or_failed_is_refused() {
	assert!(refused(&idle(), lost()));
	assert!(refused(&failed(FailKind::Busy, "x"), lost()));
}

#[test]
fn waiting_a_board_back_while_idle_or_failed_waits_until_due() {
	assert!(go(&SessionState::idle(IdleWhy::Unplugged), wait_ev("back")).is_waiting());
	assert!(go(&failed(FailKind::Busy, "x"), wait_ev("retry")).is_waiting());
	assert!(refused(&live(Mode::Striso), wait_ev("x")));
}

#[test]
fn waiting_disconnect_from_every_state_ends_in_idle_with_its_reason() {
	for s in [
		idle(),
		waiting("w"),
		connecting(Mode::Striso, "x", false),
		live(Mode::Striso),
		live(Mode::Virtual),
		rebooting(Mode::Virtual, RebootWhy::Save),
		failed(FailKind::Busy, "x"),
	] {
		assert_eq!(go(&s, SessionEvent::Disconnect(IdleWhy::User)), SessionState::idle(IdleWhy::User), "{s}");
		assert_eq!(go(&s, SessionEvent::Disconnect(IdleWhy::ModeSwitch)), SessionState::idle(IdleWhy::ModeSwitch));
	}
}

#[test]
fn the_machine_applies_notifies_and_leaves_the_state_on_a_refused_event() {
	let m = SessionMachine::default();
	let seen = Rc::new(RefCell::new(Vec::new()));
	let s = seen.clone();
	let _sub = m.listen(move |t| s.borrow_mut().push(t.clone()));
	assert!(!m.on(SessionEvent::Ready).accepted);
	assert!(m.state().is_idle());
	m.on(SessionEvent::connect(Mode::Virtual));
	m.on(SessionEvent::Ready);
	assert!(m.state().live());
	m.on(SessionEvent::Disconnect(IdleWhy::User));
	assert!(m.state().is_idle());
	let seen = seen.borrow();
	assert_eq!(seen.iter().map(|t| t.accepted).collect::<Vec<_>>(), vec![false, true, true, true]);
	assert!(seen[0].refused.as_deref().unwrap().contains("ReadyEv"));
}
