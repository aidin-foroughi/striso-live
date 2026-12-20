//! The board's side of Through PC on fake time: the first reply is the baseline, later ones reach
//! ThroughPc, the ring target goes to the board (asked again when it did not answer), a board without
//! StcU is not asked again.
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

#[test]
fn a_board_without_stcu_is_not_asked_again() {
	let r = support::Rig::new(AudioPrefs { through: true, period: 128, ..AudioPrefs::default() });
	r.run(300);
	let m = ManualRuntime::new();
	let asked = Rc::new(Cell::new(0));
	let a = asked.clone();
	let logs = Rc::new(RefCell::new(Vec::<String>::new()));
	let l = logs.clone();
	let link = Rc::new(BoardAudioLink::new(
		m.rt(),
		r.pc.clone(),
		Box::new(move || {
			a.set(a.get() + 1);
			async { None }.boxed_local()
		}),
		Box::new(|_| async { None }.boxed_local()),
		Box::new(|| true),
		Box::new(move |s: &str| l.borrow_mut().push(s.to_string())),
	));
	let l2 = link.clone();
	m.block_on(async move { l2.run().await });
	assert_eq!(asked.get(), 3, "three misses, then no more");
	assert!(logs.borrow().iter().any(|l| l.contains("does not report its USB audio counters")));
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
