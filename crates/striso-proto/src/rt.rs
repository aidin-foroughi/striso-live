//! The single-threaded async world the protocol, the session and the app's controller run in: one
//! thread, futures that interleave at their awaits, timers.
//!
//! A [`Runtime`] gives three things: the time, a sleep, and a place to run a future. [`Rt`] is the
//! handle everyone holds, with on top of them:
//! - [`Rt::spawn`]: a [`Task`], cancelled when dropped, or detached;
//! - [`Rt::timer`] and [`Rt::periodic`]: a call after a time, or every so often;
//! - [`Rt::timeout`]: a future given up after a time;
//! - [`Rt::blocking`]: work that blocks (file I/O), run away from this thread.
//!
//! And two kinds of value: [`Signal`] (a broadcast you `listen` to), [`Completer`] (one value,
//! awaited by any number of futures).
//!
//! The runtimes:
//! - the app's: GPUI's foreground executor and its timers (app/src/gpui_rt.rs);
//! - [`ManualRuntime`]: fake time for tests: nothing really waits, [`ManualRuntime::advance`]
//!   moves the clock and fires what is due, [`ManualRuntime::block_on`] drives a future to its end,
//!   jumping the clock from timer to timer;
//! - [`RealRuntime`]: real time on the thread that calls [`RealRuntime::block_on`] (the CLI tools, the
//!   tests on the virtual board).
//!
//! Nothing here is `Send`: state is `Rc<RefCell<..>>`, and a borrow never lives across an await.
//! Other threads (USB, the virtual board, audio) reach this world through channels
//! (`futures::channel::mpsc`), whose wakers bring the runtime's thread back.
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use futures::channel::oneshot;
use futures::executor::{LocalPool, LocalSpawner};
use futures::future::{AbortHandle, Abortable, Either, LocalBoxFuture};
use futures::task::LocalSpawnExt;
use futures::{FutureExt, pin_mut};

/// What a runtime gives: the time, a sleep, a place to run futures. Everything else is [`Rt`]'s.
pub trait Runtime {
	/// Time since the runtime started (monotonic; fake in [`ManualRuntime`]).
	fn now(&self) -> Duration;
	/// Completes once `d` has passed on this runtime's clock.
	fn sleep(&self, d: Duration) -> LocalBoxFuture<'static, ()>;
	/// Runs `f` on this runtime's thread, to its end (nothing cancels it here: [`Rt::spawn`] does).
	fn spawn_detached(&self, f: LocalBoxFuture<'static, ()>);
	/// Runs `f`, work that blocks (file I/O, a drive that may hang), away from this thread
	/// ([`ManualRuntime`]: at once, here, so the tests stay on one thread).
	fn spawn_blocking(&self, f: Box<dyn FnOnce() + Send>);
}

/// The runtime handle the code holds (cheap to clone).
#[derive(Clone)]
pub struct Rt(Rc<dyn Runtime>);

impl Rt {
	pub fn new(r: impl Runtime + 'static) -> Self {
		Self(Rc::new(r))
	}

	pub fn from_rc(r: Rc<dyn Runtime>) -> Self {
		Self(r)
	}

	/// Time since the runtime started.
	pub fn now(&self) -> Duration {
		self.0.now()
	}

	/// [`Rt::now`] in whole milliseconds.
	pub fn now_ms(&self) -> i64 {
		self.0.now().as_millis() as i64
	}

	/// Completes after `d`.
	pub fn sleep(&self, d: Duration) -> LocalBoxFuture<'static, ()> {
		self.0.sleep(d)
	}

	/// Runs `f` on this thread. The [`Task`] cancels it when dropped (at its next await), unless
	/// [`Task::detach`]ed; awaiting the task gives its output.
	pub fn spawn<T: 'static>(&self, f: impl Future<Output = T> + 'static) -> Task<T> {
		let (abort, reg) = AbortHandle::new_pair();
		let (tx, rx) = oneshot::channel();
		let done = Rc::new(Cell::new(false));
		let d = done.clone();
		let fut = Abortable::new(f, reg).map(move |r| {
			d.set(true);
			if let Ok(v) = r {
				let _ = tx.send(v);
			}
		});
		self.0.spawn_detached(fut.boxed_local());
		Task { abort: Some(abort), rx, done }
	}

	/// `f`'s output, `f` run away from this thread ([`Runtime::spawn_blocking`]): this thread goes on
	/// while it blocks.
	pub fn blocking<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> LocalBoxFuture<'static, T> {
		let (tx, rx) = oneshot::channel();
		self.0.spawn_blocking(Box::new(move || {
			let _ = tx.send(f());
		}));
		async move { rx.await.expect("the blocking work ran to its end") }.boxed_local()
	}

	/// Calls `f` once after `d`; dropping the task cancels it.
	pub fn timer(&self, d: Duration, f: impl FnOnce() + 'static) -> Task<()> {
		let s = self.sleep(d);
		self.spawn(async move {
			s.await;
			f();
		})
	}

	/// Calls `f` every `d`, the first time after `d` ; dropping the task
	/// stops it.
	pub fn periodic(&self, d: Duration, mut f: impl FnMut() + 'static) -> Task<()> {
		let rt = self.clone();
		self.spawn(async move {
			let start = rt.now();
			let mut n: u32 = 1;
			loop {
				// on the schedule, not after each call
				let due = start + d * n;
				let now = rt.now();
				rt.sleep(due.saturating_sub(now)).await;
				f();
				n += 1;
			}
		})
	}

	/// `f`'s output, or None when it takes longer than `d` (`f` is dropped then).
	pub async fn timeout<T>(&self, d: Duration, f: impl Future<Output = T>) -> Option<T> {
		let s = self.sleep(d);
		pin_mut!(f);
		match futures::future::select(f, s).await {
			Either::Left((v, _)) => Some(v),
			Either::Right(_) => None,
		}
	}
}

/// A future running on an [`Rt`]: dropped, it is cancelled (at its next await); awaited, it gives
/// the future's output.
#[must_use = "a dropped Task is cancelled: keep it, await it, or detach() it"]
pub struct Task<T> {
	abort: Option<AbortHandle>,
	rx: oneshot::Receiver<T>,
	done: Rc<Cell<bool>>,
}

impl<T> Task<T> {
	/// Lets it run to its end with no one holding it.
	pub fn detach(mut self) {
		self.abort = None;
	}

	/// Stops it now (as dropping it does).
	pub fn cancel(self) {}

	/// Still running.
	pub fn is_active(&self) -> bool {
		!self.done.get() && self.abort.as_ref().is_none_or(|a| !a.is_aborted())
	}
}

impl<T> Drop for Task<T> {
	fn drop(&mut self) {
		if let Some(a) = self.abort.take() {
			a.abort();
		}
	}
}

impl<T> Future for Task<T> {
	type Output = T;
	fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
		match self.rx.poll_unpin(cx) {
			Poll::Ready(Ok(v)) => Poll::Ready(v),
			// cancelled: never completes (a holder cannot cancel what it awaits)
			Poll::Ready(Err(_)) | Poll::Pending => Poll::Pending,
		}
	}
}

// ------------------------------------------------------------------------------------------------
// Signal and Completer

type Listener<T> = Rc<dyn Fn(&T)>;

struct SignalInner<T> {
	next: u64,
	listeners: Vec<(u64, Listener<T>)>,
}

/// A broadcast of values to whoever listens (or a
/// `ChangeNotifier` as a `Signal<()>`). Listeners are called in the order they listened, at once,
/// on this thread; one that listens or stops while a value goes out takes effect from the next.
pub struct Signal<T: 'static>(Rc<RefCell<SignalInner<T>>>);

impl<T: 'static> Clone for Signal<T> {
	fn clone(&self) -> Self {
		Self(self.0.clone())
	}
}

impl<T: 'static> Default for Signal<T> {
	fn default() -> Self {
		Self(Rc::new(RefCell::new(SignalInner { next: 0, listeners: Vec::new() })))
	}
}

impl<T: 'static> Signal<T> {
	pub fn new() -> Self {
		Self::default()
	}

	/// Calls `f` with every value from now on, until the [`Subscription`] is dropped (or for ever:
	/// [`Subscription::detach`]).
	pub fn listen(&self, f: impl Fn(&T) + 'static) -> Subscription {
		let mut s = self.0.borrow_mut();
		let id = s.next;
		s.next += 1;
		s.listeners.push((id, Rc::new(f)));
		let weak: Weak<RefCell<SignalInner<T>>> = Rc::downgrade(&self.0);
		Subscription(Some(Box::new(move || {
			if let Some(s) = weak.upgrade() {
				s.borrow_mut().listeners.retain(|(i, _)| *i != id);
			}
		})))
	}

	/// Sends `v` to every listener.
	pub fn emit(&self, v: &T) {
		let ls: Vec<Listener<T>> = self.0.borrow().listeners.iter().map(|(_, l)| l.clone()).collect();
		for l in ls {
			l(v);
		}
	}

	pub fn has_listeners(&self) -> bool {
		!self.0.borrow().listeners.is_empty()
	}

	/// The next value sent.
	pub fn next(&self) -> impl Future<Output = T> + 'static
	where
		T: Clone,
	{
		let c = Completer::new();
		let c2 = c.clone();
		let sub = self.listen(move |v: &T| c2.complete(v.clone()));
		async move {
			let v = c.wait().await;
			drop(sub);
			v
		}
	}
}

impl Signal<()> {
	/// A `ChangeNotifier`'s `notifyListeners`.
	pub fn ping(&self) {
		self.emit(&());
	}
}

/// A listener on a [`Signal`]: dropping it stops it.
#[must_use = "a dropped Subscription stops listening: keep it, or detach() it"]
pub struct Subscription(Option<Box<dyn FnOnce()>>);

impl Subscription {
	/// Keeps listening for ever.
	pub fn detach(mut self) {
		self.0 = None;
	}
}

impl Drop for Subscription {
	fn drop(&mut self) {
		if let Some(f) = self.0.take() {
			f();
		}
	}
}

struct CompleterInner<T> {
	value: Option<T>,
	wakers: Vec<Waker>,
}

/// One value, set once, that any number of futures await.
pub struct Completer<T: Clone>(Rc<RefCell<CompleterInner<T>>>);

impl<T: Clone> Clone for Completer<T> {
	fn clone(&self) -> Self {
		Self(self.0.clone())
	}
}

impl<T: Clone> Default for Completer<T> {
	fn default() -> Self {
		Self(Rc::new(RefCell::new(CompleterInner { value: None, wakers: Vec::new() })))
	}
}

impl<T: Clone + 'static> Completer<T> {
	pub fn new() -> Self {
		Self::default()
	}

	/// Sets the value, once: later calls are ignored.
	pub fn complete(&self, v: T) {
		let wakers = {
			let mut s = self.0.borrow_mut();
			if s.value.is_some() {
				return;
			}
			s.value = Some(v);
			std::mem::take(&mut s.wakers)
		};
		for w in wakers {
			w.wake();
		}
	}

	pub fn is_completed(&self) -> bool {
		self.0.borrow().value.is_some()
	}

	/// The value, if set.
	pub fn get(&self) -> Option<T> {
		self.0.borrow().value.clone()
	}

	/// The value, when it is set.
	pub fn wait(&self) -> LocalBoxFuture<'static, T> {
		let inner = self.0.clone();
		futures::future::poll_fn(move |cx| {
			let mut s = inner.borrow_mut();
			if let Some(v) = &s.value {
				return Poll::Ready(v.clone());
			}
			if !s.wakers.iter().any(|w| w.will_wake(cx.waker())) {
				s.wakers.push(cx.waker().clone());
			}
			Poll::Pending
		})
		.boxed_local()
	}
}

// ------------------------------------------------------------------------------------------------
// ManualRuntime: fake time for tests

struct Sleeper {
	fired: Cell<bool>,
	waker: RefCell<Option<Waker>>,
}

struct ManualInner {
	pool: RefCell<LocalPool>,
	spawner: LocalSpawner,
	now: Cell<Duration>,
	/// (deadline, order of creation) -> who waits
	timers: RefCell<BTreeMap<(Duration, u64), Rc<Sleeper>>>,
	seq: Cell<u64>,
}

/// Fake time for tests. Nothing waits for real: [`ManualRuntime::advance`]
/// moves the clock and runs what becomes due, in order; [`ManualRuntime::block_on`] drives one future
/// to its end, jumping the clock to each next timer while nothing else can run.
///
/// It runs only what is woken on this thread: a test that needs another thread's bytes (a virtual
/// board) uses [`RealRuntime`].
#[derive(Clone)]
pub struct ManualRuntime(Rc<ManualInner>);

impl Default for ManualRuntime {
	fn default() -> Self {
		Self::new()
	}
}

impl ManualRuntime {
	pub fn new() -> Self {
		let pool = LocalPool::new();
		let spawner = pool.spawner();
		Self(Rc::new(ManualInner {
			pool: RefCell::new(pool),
			spawner,
			now: Cell::new(Duration::ZERO),
			timers: RefCell::new(BTreeMap::new()),
			seq: Cell::new(0),
		}))
	}

	/// The [`Rt`] handle of this runtime.
	pub fn rt(&self) -> Rt {
		Rt::new(self.clone())
	}

	/// Runs every task that can run now, without moving the clock.
	pub fn run_until_stalled(&self) {
		self.0.pool.borrow_mut().run_until_stalled();
	}

	/// Moves the clock `d` forward, running what becomes due in the order it becomes due, and
	/// everything that can run after it.
	pub fn advance(&self, d: Duration) {
		let target = self.0.now.get() + d;
		loop {
			self.run_until_stalled();
			if !self.fire_next(Some(target)) {
				break;
			}
		}
		self.0.now.set(target);
		self.run_until_stalled();
	}

	/// [`ManualRuntime::advance`] in milliseconds.
	pub fn advance_ms(&self, ms: u64) {
		self.advance(Duration::from_millis(ms));
	}

	/// Drives `f` to its end: runs what can run, and while `f` is not done jumps the clock to the
	/// next timer. Panics when `f` can never finish (nothing to run, no timer left).
	pub fn block_on<T: 'static>(&self, f: impl Future<Output = T> + 'static) -> T {
		let out = Rc::new(RefCell::new(None));
		let o = out.clone();
		self.0
			.spawner
			.spawn_local(async move {
				let v = f.await;
				*o.borrow_mut() = Some(v);
			})
			.expect("the manual runtime's pool");
		loop {
			self.run_until_stalled();
			if let Some(v) = out.borrow_mut().take() {
				return v;
			}
			assert!(self.fire_next(None), "ManualRuntime::block_on: the future waits for something that never comes (no timer left)");
		}
	}

	/// Whether any timer is set.
	pub fn has_timers(&self) -> bool {
		!self.0.timers.borrow().is_empty()
	}

	/// How many timers are set.
	pub fn pending_timers(&self) -> usize {
		self.0.timers.borrow().len()
	}

	/// Fires the earliest timer (at or before `until`), moving the clock to it. False: none.
	fn fire_next(&self, until: Option<Duration>) -> bool {
		let next = {
			let mut t = self.0.timers.borrow_mut();
			let Some((&key, _)) = t.iter().next() else { return false };
			if until.is_some_and(|u| key.0 > u) {
				return false;
			}
			t.remove(&key).map(|s| (key.0, s))
		};
		let Some((at, s)) = next else { return false };
		if at > self.0.now.get() {
			self.0.now.set(at);
		}
		s.fired.set(true);
		if let Some(w) = s.waker.borrow_mut().take() {
			w.wake();
		}
		true
	}
}

impl Runtime for ManualRuntime {
	fn now(&self) -> Duration {
		self.0.now.get()
	}

	fn sleep(&self, d: Duration) -> LocalBoxFuture<'static, ()> {
		let s = Rc::new(Sleeper { fired: Cell::new(false), waker: RefCell::new(None) });
		let seq = self.0.seq.get();
		self.0.seq.set(seq + 1);
		let key = (self.0.now.get() + d, seq);
		self.0.timers.borrow_mut().insert(key, s.clone());
		let inner = Rc::downgrade(&self.0);
		let guard = TimerGuard { inner, key, sleeper: s.clone() };
		futures::future::poll_fn(move |cx| {
			let _ = &guard;
			if s.fired.get() {
				return Poll::Ready(());
			}
			*s.waker.borrow_mut() = Some(cx.waker().clone());
			Poll::Pending
		})
		.boxed_local()
	}

	fn spawn_detached(&self, f: LocalBoxFuture<'static, ()>) {
		self.0.spawner.spawn_local(f).expect("the manual runtime's pool");
	}

	fn spawn_blocking(&self, f: Box<dyn FnOnce() + Send>) {
		f();
	}
}

/// A sleep dropped before it fired takes its timer away (a cancelled timer is not pending).
struct TimerGuard {
	inner: Weak<ManualInner>,
	key: (Duration, u64),
	sleeper: Rc<Sleeper>,
}

impl Drop for TimerGuard {
	fn drop(&mut self) {
		if self.sleeper.fired.get() {
			return;
		}
		if let Some(i) = self.inner.upgrade()
			&& let Ok(mut t) = i.timers.try_borrow_mut()
		{
			t.remove(&self.key);
		}
	}
}

// ------------------------------------------------------------------------------------------------
// RealRuntime: real time on this thread

struct RealInner {
	pool: RefCell<LocalPool>,
	spawner: LocalSpawner,
	start: Instant,
}

/// Real time, on the thread that calls [`RealRuntime::block_on`] (the tools and the tests on the
/// virtual board). Tasks spawned run while a `block_on` runs.
#[derive(Clone)]
pub struct RealRuntime(Rc<RealInner>);

impl Default for RealRuntime {
	fn default() -> Self {
		Self::new()
	}
}

impl RealRuntime {
	pub fn new() -> Self {
		let pool = LocalPool::new();
		let spawner = pool.spawner();
		Self(Rc::new(RealInner { pool: RefCell::new(pool), spawner, start: Instant::now() }))
	}

	pub fn rt(&self) -> Rt {
		Rt::new(self.clone())
	}

	/// Runs `f` (and every task spawned) on this thread until `f` is done.
	pub fn block_on<T>(&self, f: impl Future<Output = T>) -> T {
		self.0.pool.borrow_mut().run_until(f)
	}

	/// Runs every task that can run now.
	pub fn run_until_stalled(&self) {
		self.0.pool.borrow_mut().run_until_stalled();
	}
}

impl Runtime for RealRuntime {
	fn now(&self) -> Duration {
		self.0.start.elapsed()
	}

	fn sleep(&self, d: Duration) -> LocalBoxFuture<'static, ()> {
		futures_timer::Delay::new(d).boxed_local()
	}

	fn spawn_detached(&self, f: LocalBoxFuture<'static, ()>) {
		self.0.spawner.spawn_local(f).expect("the runtime's pool");
	}

	fn spawn_blocking(&self, f: Box<dyn FnOnce() + Send>) {
		std::thread::Builder::new().name("rt-blocking".into()).spawn(f).expect("a thread for blocking work");
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn timers_fire_in_order_and_cancel_when_dropped() {
		let m = ManualRuntime::new();
		let rt = m.rt();
		let log = Rc::new(RefCell::new(Vec::new()));
		let l = log.clone();
		let _a = rt.timer(Duration::from_millis(30), move || l.borrow_mut().push("a"));
		let l = log.clone();
		let _b = rt.timer(Duration::from_millis(10), move || l.borrow_mut().push("b"));
		let l = log.clone();
		let c = rt.timer(Duration::from_millis(20), move || l.borrow_mut().push("c"));
		m.run_until_stalled();
		assert_eq!(m.pending_timers(), 3);
		drop(c);
		m.advance_ms(25);
		assert_eq!(*log.borrow(), vec!["b"]);
		assert_eq!(m.now(), Duration::from_millis(25));
		m.advance_ms(10);
		assert_eq!(*log.borrow(), vec!["b", "a"]);
		assert!(!m.has_timers());
	}

	#[test]
	fn periodic_keeps_its_schedule() {
		let m = ManualRuntime::new();
		let rt = m.rt();
		let n = Rc::new(Cell::new(0));
		let k = n.clone();
		let t = rt.periodic(Duration::from_millis(100), move || k.set(k.get() + 1));
		m.advance_ms(350);
		assert_eq!(n.get(), 3);
		assert!(t.is_active());
		drop(t);
		m.advance_ms(1000);
		assert_eq!(n.get(), 3);
		assert!(!m.has_timers());
	}

	#[test]
	fn run_jumps_the_clock_and_timeout_gives_up() {
		let m = ManualRuntime::new();
		let rt = m.rt();
		let r = rt.clone();
		let v = m.block_on(async move {
			r.sleep(Duration::from_secs(5)).await;
			let late = r.timeout(Duration::from_millis(100), r.sleep(Duration::from_secs(1))).await;
			let soon = r.timeout(Duration::from_millis(100), async { 7 }).await;
			(late, soon)
		});
		assert_eq!(v, (None, Some(7)));
		assert_eq!(m.now(), Duration::from_millis(5100));
	}

	#[test]
	fn signals_and_completers() {
		let m = ManualRuntime::new();
		let rt = m.rt();
		let s: Signal<i32> = Signal::new();
		let got = Rc::new(RefCell::new(Vec::new()));
		let g = got.clone();
		let sub = s.listen(move |v| g.borrow_mut().push(*v));
		s.emit(&1);
		drop(sub);
		s.emit(&2);
		assert_eq!(*got.borrow(), vec![1]);
		let next = s.next();
		let s2 = s.clone();
		let _t = rt.timer(Duration::from_millis(5), move || s2.emit(&9));
		assert_eq!(m.block_on(next), 9);
		let c: Completer<&str> = Completer::new();
		let (a, b) = (c.wait(), c.wait());
		c.complete("x");
		c.complete("y");
		assert_eq!(m.block_on(async move { (a.await, b.await) }), ("x", "x"));
	}

	/// Blocking work (Save's drive scan and writes: a hung network drive blocks for seconds) runs
	/// away from the runtime's thread, which goes on meanwhile.
	#[test]
	fn blocking_work_runs_away_from_this_thread_which_goes_on() {
		let real = RealRuntime::new();
		let rt = real.rt();
		let here = std::thread::current().id();
		let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
		let ticked = Rc::new(Cell::new(false));
		let t = ticked.clone();
		let r = rt.clone();
		let ticker = rt.spawn(async move {
			r.sleep(Duration::from_millis(5)).await;
			t.set(true);
			let _ = go_tx.send(());
		});
		let (there, ticked_meanwhile) = real.block_on(rt.blocking(move || {
			let ok = go_rx.recv_timeout(Duration::from_secs(5)).is_ok();
			(std::thread::current().id(), ok)
		}));
		assert_ne!(there, here);
		assert!(ticked_meanwhile && ticked.get(), "the runtime ran its timer while the work blocked");
		drop(ticker);
	}

	#[test]
	fn a_task_gives_its_output_and_stops_when_dropped() {
		let m = ManualRuntime::new();
		let rt = m.rt();
		let r = rt.clone();
		let t = rt.spawn(async move {
			r.sleep(Duration::from_millis(10)).await;
			42
		});
		assert_eq!(m.block_on(t), 42);
		let hit = Rc::new(Cell::new(false));
		let h = hit.clone();
		let r = rt.clone();
		let t = rt.spawn(async move {
			r.sleep(Duration::from_millis(10)).await;
			h.set(true);
		});
		m.advance_ms(5);
		drop(t);
		m.advance_ms(10);
		assert!(!hit.get());
	}
}
