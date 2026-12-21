//! The board's side of Through PC: while it plays, the board's own USB audio counters every 2 s
//! (console StcU; they reset on every call), so a dropout can be told apart (on the board, in the
//! computer's input, in its output), and the board's ring target (Stct) as ThroughPc wants it
//! (Auto or the chosen one). The first reply after starting only sets the baseline (it counts
//! since whenever U was last asked). A reply that did not come (counters or target) is flagged in
//! the log once and asked again at the next poll: a board busy for a moment is not a board without
//! the command.
//!
//! Shared by the app (its controller, over its StrisoClient) and the bench (crates/striso-bench,
//! over its console), so both run the same policy.
use std::cell::Cell;
use std::time::Duration;

use futures::future::LocalBoxFuture;
use striso_proto::rt::Rt;
use striso_proto::usb_audio_stats::UsbAudioStats;

use crate::backend::Callback;
use crate::through_pc::{BoardAudioStats, ThroughPc};

/// The board's counters as ThroughPc takes them.
pub fn board_audio_stats_of(s: &UsbAudioStats) -> BoardAudioStats {
	BoardAudioStats {
		sent: s.sent,
		missed: s.missed,
		underruns: s.underruns,
		overruns: s.overruns,
		primes: s.primes,
		ring_filtered: s.ring_filtered.map(|v| v as f64),
		ring_min: s.ring_min,
		ring_max: s.ring_max,
		ring_target: s.ring_target,
		streaming: s.streaming,
		host_skipped: s.host_skipped,
		not_ready: s.not_ready,
	}
}

/// StcU: the counters since the last call, or None (no reply).
pub type GetStats = Box<dyn Fn() -> LocalBoxFuture<'static, Option<UsbAudioStats>>>;
/// Stct: sets the ring target; the target the board reports, or None (no reply).
pub type SetTarget = Box<dyn Fn(i64) -> LocalBoxFuture<'static, Option<i64>>>;

pub struct BoardAudioLink {
	pub audio: ThroughPc,
	pub get_stats: GetStats,
	pub set_target: SetTarget,
	/// Still the same connection (false: a poll does nothing more; ends `run`).
	pub alive: Box<dyn Fn() -> bool>,
	/// Skip this round (connecting, saving to the board).
	pub paused: Box<dyn Fn() -> bool>,
	pub log: Callback<str>,
	/// Called after the board took a new target.
	pub on_target: Option<Box<dyn Fn()>>,
	/// Every reply, after the baseline (the bench keeps them).
	pub on_stats: Option<Callback<UsbAudioStats>>,
	pub every: Duration,
	/// The board's ring target as last set (it forgets it at a restart: a new link).
	pub target_set: Cell<Option<i64>>,
	/// A target was not answered (logged once).
	pub target_missed: Cell<bool>,
	/// The counters were not answered (logged once, until they are again).
	pub stats_missed: Cell<bool>,
	/// The next reply is the baseline.
	baseline: Cell<bool>,
	/// A poll is under way (a slow reply is not asked twice).
	polling: Cell<bool>,
	pub rt: Rt,
}

impl BoardAudioLink {
	/// A link with the defaults (every 2 s, never paused, no callbacks).
	pub fn new(
		rt: Rt,
		audio: ThroughPc,
		get_stats: GetStats,
		set_target: SetTarget,
		alive: Box<dyn Fn() -> bool>,
		log: Callback<str>,
	) -> Self {
		Self {
			audio,
			get_stats,
			set_target,
			alive,
			paused: Box::new(|| false),
			log,
			on_target: None,
			on_stats: None,
			every: Duration::from_secs(2),
			target_set: Cell::new(None),
			target_missed: Cell::new(false),
			stats_missed: Cell::new(false),
			baseline: Cell::new(true),
			polling: Cell::new(false),
			rt,
		}
	}

	async fn set_target_now(&self) {
		let want = self.audio.board_target_wanted();
		if Some(want) == self.target_set.get() {
			return;
		}
		let v = (self.set_target)(want).await;
		if !(self.alive)() {
			return;
		}
		match v {
			None => {
				if !self.target_missed.replace(true) {
					(self.log)("the board did not answer the USB audio ring target (Stct): asked again at the next poll");
				}
			}
			Some(v) => {
				self.audio.set_board_target_known(true);
				self.target_set.set(Some(v));
				(self.log)(&format!("board USB audio ring target: {v} frames ({:.2} ms)", v as f64 / 48.0));
				if let Some(f) = &self.on_target {
					f();
				}
			}
		}
	}

	/// Polls every `every` until `alive` says no (the bench; the app polls from its session's timer).
	pub async fn run(&self) {
		while (self.alive)() {
			self.rt.sleep(self.every).await;
			self.poll().await;
		}
	}

	/// One round: the counters (the first after Through PC starts: the baseline), then the target.
	pub async fn poll(&self) {
		if !(self.alive)() || (self.paused)() || self.polling.replace(true) {
			return;
		}
		self.poll_once().await;
		self.polling.set(false);
	}

	async fn poll_once(&self) {
		if !self.audio.playing() {
			self.baseline.set(true);
			return;
		}
		let s = (self.get_stats)().await;
		if !(self.alive)() {
			return;
		}
		let Some(s) = s else {
			if !self.stats_missed.replace(true) {
				(self.log)("the board did not report its USB audio counters (StcU): asked again at the next poll");
			}
			return;
		};
		// (StcU's counters reset at every reply: the one after a miss holds what happened meanwhile,
		// counted; only the first after Through PC starts is the baseline)
		if self.stats_missed.replace(false) {
			(self.log)("the board reports its USB audio counters again");
		}
		if self.baseline.replace(false) {
			let t = s.ring_target.map_or("?".to_string(), |t| t.to_string());
			(self.log)(&format!("board USB audio: ring target {t} frames"));
			if s.drops() > 0 {
				(self.log)(&format!(
					"board USB audio before this: {} underruns, {} host-skipped frames (not counted)",
					s.underruns.unwrap_or(0),
					s.host_skipped.unwrap_or(0)
				));
			}
			self.set_target_now().await;
			return;
		}
		if let Some(f) = &self.on_stats {
			f(&s);
		}
		self.audio.board_stats(board_audio_stats_of(&s));
		self.set_target_now().await;
	}
}
