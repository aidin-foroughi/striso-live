//! The board's side of Through PC on fake time: the first reply is the baseline, later ones reach
//! ThroughPc, the ring target goes to the board (asked again when it did not answer), counters that
//! did not come are flagged once and asked again.
mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use futures::FutureExt;
use striso_audio::*;
use striso_proto::rt::ManualRuntime;
use striso_proto::usb_audio_stats::UsbAudioStats;

#[test]
fn the_baseline_then_the_counters_and_the_target() {
	let r = support::Rig::new(AudioPrefs { through: true, period: 128, ..AudioPrefs::default() });
	r.run(300);
	assert!(r.pc.playing());
	let m = ManualRuntime::new();
	let alive = Rc::new(Cell::new(true));
	let targets = Rc::new(RefCell::new(Vec::new()));
	let logs = Rc::new(RefCell::new(Vec::<String>::new()));
	let (t, l, a) = (targets.clone(), logs.clone(), alive.clone());
	let underruns = Rc::new(Cell::new(0i64));
	let u = underruns.clone();
	let link = Rc::new(BoardAudioLink::new(
		m.rt(),
		r.pc.clone(),
		Box::new(move || {
			let s = UsbAudioStats { underruns: Some(u.get()), ring_target: Some(96), streaming: Some(true), ..UsbAudioStats::default() };
			async move { Some(s) }.boxed_local()
		}),
		Box::new(move |v| {
			t.borrow_mut().push(v);
			async move { Some(v) }.boxed_local()
		}),
		Box::new(move || a.get()),
		Box::new(move |s: &str| l.borrow_mut().push(s.to_string())),
	));
	let l2 = link.clone();
	let task = m.rt().spawn(async move { l2.run().await });
	m.advance_ms(2000);
	assert!(logs.borrow().iter().any(|l| l.contains("ring target 96")), "{:?}", logs.borrow());
	assert_eq!(*targets.borrow(), vec![96], "the target set once");
	assert!(r.pc.board_target_known());
	assert_eq!(r.pc.dropouts_last_minute()[&DropSide::Board], 0, "the baseline is not counted");
	underruns.set(2);
	m.advance_ms(2000);
	assert_eq!(r.pc.dropouts_last_minute()[&DropSide::Board], 2);
	assert_eq!(*targets.borrow(), vec![96, 112], "an underrun: Auto one step up, sent to the board");
	alive.set(false);
	m.advance_ms(2000);
	m.block_on(task);
}

/// Counters that did not come (the console busy, or a firmware without StcU) are flagged once and
/// asked again at every poll; once they come, the first after Through PC started is the baseline,
/// and one after a miss later on is counted (StcU resets at every reply: it holds the underruns of
/// the time the board was too busy to answer).
#[test]
fn counters_not_answered_are_flagged_and_asked_again() {
	let r = support::Rig::new(AudioPrefs { through: true, period: 128, ..AudioPrefs::default() });
	r.run(300);
	let m = ManualRuntime::new();
	let asked = Rc::new(Cell::new(0));
	let answers = Rc::new(Cell::new(false));
	let (a, ans) = (asked.clone(), answers.clone());
	let logs = Rc::new(RefCell::new(Vec::<String>::new()));
	let l = logs.clone();
	let link = Rc::new(BoardAudioLink::new(
		m.rt(),
		r.pc.clone(),
		Box::new(move || {
			a.set(a.get() + 1);
			let s = UsbAudioStats { underruns: Some(5), ring_target: Some(96), streaming: Some(true), ..UsbAudioStats::default() };
			let s = ans.get().then_some(s);
			async move { s }.boxed_local()
		}),
		Box::new(|v| async move { Some(v) }.boxed_local()),
		Box::new(|| true),
		Box::new(move |s: &str| l.borrow_mut().push(s.to_string())),
	));
	let l2 = link.clone();
	let _task = m.rt().spawn(async move { l2.run().await });
	m.advance_ms(10_000);
	assert_eq!(asked.get(), 5, "asked at every poll");
	assert_eq!(logs.borrow().iter().filter(|l| l.contains("did not report its USB audio counters")).count(), 1, "flagged once");
	answers.set(true);
	m.advance_ms(2000);
	assert!(r.pc.board_target_known(), "the baseline, then the target");
	assert_eq!(r.pc.dropouts_last_minute()[&DropSide::Board], 0, "the first answer is the baseline");
	m.advance_ms(2000);
	assert_eq!(r.pc.dropouts_last_minute()[&DropSide::Board], 5);
	answers.set(false);
	m.advance_ms(2000);
	assert_eq!(r.pc.dropouts_last_minute()[&DropSide::Board], 5, "a miss counts nothing");
	answers.set(true);
	m.advance_ms(2000);
	assert_eq!(r.pc.dropouts_last_minute()[&DropSide::Board], 10, "the reply after a miss is counted, not a baseline");
}

/// A Stct reply that did not come in time (the console busy for 400 ms) is not a board without
/// Stct: the target is asked again at the next poll, and set once the board answers.
#[test]
fn a_target_not_answered_once_is_asked_again() {
	let r = support::Rig::new(AudioPrefs { through: true, period: 128, ..AudioPrefs::default() });
	r.run(300);
	let m = ManualRuntime::new();
	let asks = Rc::new(Cell::new(0));
	let a = asks.clone();
	let link = Rc::new(BoardAudioLink::new(
		m.rt(),
		r.pc.clone(),
		Box::new(|| {
			let s = UsbAudioStats { underruns: Some(0), ring_target: Some(96), streaming: Some(true), ..UsbAudioStats::default() };
			async move { Some(s) }.boxed_local()
		}),
		Box::new(move |v| {
			a.set(a.get() + 1);
			let answered = a.get() > 1;
			async move { answered.then_some(v) }.boxed_local()
		}),
		Box::new(|| true),
		Box::new(|_: &str| {}),
	));
	let l2 = link.clone();
	let _task = m.rt().spawn(async move { l2.run().await });
	m.advance_ms(2000);
	assert_eq!(asks.get(), 1);
	assert!(!r.pc.board_target_known());
	m.advance_ms(2000);
	assert_eq!(asks.get(), 2, "asked again");
	assert!(r.pc.board_target_known());
	assert_eq!(link.target_set.get(), Some(96));
}
