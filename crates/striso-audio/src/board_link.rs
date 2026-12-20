//! The board's side of Through PC: while it plays, the board's own USB audio counters every 2 s
//! (console StcU; they reset on every call), so a dropout can be told apart (on the board, in the
//! computer's input, in its output), and the board's ring target (Stct) as ThroughPc wants it
//! (Auto or the chosen one). The first reply after starting only sets the baseline (it counts
//! since whenever U was last asked). A target the board did not answer is asked again at the next
//! poll.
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
	/// Still the same connection (false ends the loop).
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

	/// Runs until `alive` says no or the board stops answering (3 misses).
	pub async fn run(&self) {
		let mut misses = 0;
		let mut baseline = true;
		while (self.alive)() && misses < 3 {
			self.rt.sleep(self.every).await;
			if !(self.alive)() || (self.paused)() {
				continue;
			}
			if !self.audio.playing() {
				baseline = true;
				continue;
			}
			let s = (self.get_stats)().await;
			if !(self.alive)() {
				return;
			}
			let Some(s) = s else {
				misses += 1;
				if misses == 3 {
					(self.log)("the board does not report its USB audio counters (StcU): board-side dropouts are not counted");
				}
				continue;
			};
			misses = 0;
			if baseline {
				baseline = false;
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
				continue;
			}
			if let Some(f) = &self.on_stats {
				f(&s);
			}
			self.audio.board_stats(board_audio_stats_of(&s));
			self.set_target_now().await;
		}
	}
}
