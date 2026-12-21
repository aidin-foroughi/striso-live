//! Auto buffering for Through PC: start safe, tighten while it plays cleanly, back off one step at
//! the first dropout, and remember per output device what worked. Pure logic on a clock; ThroughPc
//! feeds it the status every tick and applies the period it asks for.
//!
//! The steps are the device periods of the native side (64, 128, 256, 512 frames). Every change
//! reopens the devices (a short silence), so Auto changes only at a quiet moment of the input
//! (except backing off after a dropout, which waits at most a few seconds), and never tightens
//! below a size that dropped out on this device, nor below the device's own minimum (a smaller
//! request that gives the same device buffer).
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone};
use serde_json::{Map, Value, json};

/// The wall clock, local: what the logs and file names show, and what is kept across runs.
pub type Wall = chrono::DateTime<Local>;

/// A point in time: on the monotonic clock, which every interval is measured on (a step of the
/// wall clock, e.g. NTP, never makes one negative or long), with the wall clock's reading at the
/// same moment, for what is shown or kept across runs. A clock advances both together. Equal and
/// ordered by the monotonic clock alone.
#[derive(Clone, Copy, Debug)]
pub struct Time {
	mono: Instant,
	wall: Wall,
}

impl Time {
	/// Now, on both clocks.
	pub fn now() -> Self {
		Self { mono: Instant::now(), wall: Local::now() }
	}

	/// A clock that starts at `wall` (now on the monotonic clock): tests' fake clocks.
	pub fn starting_at(wall: Wall) -> Self {
		Self { mono: Instant::now(), wall }
	}

	/// The wall clock's reading (display, and what is kept across runs).
	pub fn wall(&self) -> Wall {
		self.wall
	}

	/// `d` before this, or None when that is before the monotonic clock's start.
	pub fn checked_sub(&self, d: Duration) -> Option<Self> {
		let wall = self.wall - chrono::TimeDelta::from_std(d).ok()?;
		Some(Self { mono: self.mono.checked_sub(d)?, wall })
	}
}

impl PartialEq for Time {
	fn eq(&self, other: &Self) -> bool {
		self.mono == other.mono
	}
}

impl Eq for Time {}

impl PartialOrd for Time {
	fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
		Some(self.cmp(other))
	}
}

impl Ord for Time {
	/// By the monotonic clock.
	fn cmp(&self, other: &Self) -> std::cmp::Ordering {
		self.mono.cmp(&other.mono)
	}
}

/// The time from `earlier` to this one, on the monotonic clock (zero when `earlier` is later).
impl std::ops::Sub for Time {
	type Output = Duration;
	fn sub(self, earlier: Time) -> Duration {
		self.mono.saturating_duration_since(earlier.mono)
	}
}

impl std::ops::Add<Duration> for Time {
	type Output = Time;
	fn add(self, d: Duration) -> Time {
		Time { mono: self.mono + d, wall: self.wall + chrono::TimeDelta::from_std(d).expect("a duration of this program's run") }
	}
}

impl std::ops::AddAssign<Duration> for Time {
	fn add_assign(&mut self, d: Duration) {
		*self = *self + d;
	}
}

fn secs(s: u64) -> Duration {
	Duration::from_secs(s)
}
fn mins(m: u64) -> Duration {
	Duration::from_secs(60 * m)
}
fn days(d: u64) -> Duration {
	Duration::from_secs(86_400 * d)
}

/// How long ago `at` was on the wall clock (a failure kept across runs), at `now`. One the wall
/// clock says is still to come (the clock was set back, or the file came from another computer)
/// can't be aged: it counts as old, so a ban never outlasts its time however far ahead it is dated.
fn wall_age(now: Time, at: Wall) -> Duration {
	(now.wall - at).to_std().unwrap_or(Duration::MAX)
}

/// What Auto learned about one output (in one share mode).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoMemory {
	/// The smallest period that played a while without a dropout.
	pub stable: Option<i64>,
	/// The largest period that dropped out: Auto stays above it (until `failed_at` is old).
	pub failed: Option<i64>,
	pub failed_at: Option<Wall>,
	/// The device gives no smaller buffer below this period (its minimum): no point going lower.
	pub floor: Option<i64>,
}

impl AutoMemory {
	pub const NONE: AutoMemory = AutoMemory { stable: None, failed: None, failed_at: None, floor: None };

	pub fn to_json(&self) -> Value {
		let mut m = Map::new();
		if let Some(s) = self.stable {
			m.insert("stable".into(), json!(s));
		}
		if let Some(f) = self.failed {
			m.insert("failed".into(), json!(f));
		}
		if let Some(t) = self.failed_at {
			m.insert("failedAt".into(), json!(t.timestamp_millis()));
		}
		if let Some(f) = self.floor {
			m.insert("floor".into(), json!(f));
		}
		Value::Object(m)
	}

	pub fn from_json(j: &Value) -> AutoMemory {
		let Some(j) = j.as_object() else { return Self::NONE };
		let size = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|&v| v > 0.0 && v <= 4096.0).map(|v| v as i64);
		let fa = j.get("failedAt").and_then(Value::as_f64).and_then(|ms| Local.timestamp_millis_opt(ms as i64).single());
		AutoMemory { stable: size(j.get("stable")), failed: size(j.get("failed")), failed_at: fa, floor: size(j.get("floor")) }
	}
}

impl std::fmt::Display for AutoMemory {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		let o = |v: Option<i64>| v.map_or("null".to_string(), |v| v.to_string());
		write!(f, "AutoMemory(stable {}, failed {}, floor {})", o(self.stable), o(self.failed), o(self.floor))
	}
}

#[derive(Clone, Copy, Debug)]
pub struct AutoTiming {
	/// Clean playing at one size before trying the next smaller one.
	pub tighten: Duration,
	/// Clean playing before a size is remembered as stable for the device.
	pub remember: Duration,
	/// Ignored after (re)opening: priming.
	pub grace: Duration,
	/// The input below this level counts as quiet (a change then is not heard).
	pub quiet_level: f64,
	pub quiet_for: Duration,
	/// Backing off waits for a quiet moment at most this long.
	pub backoff_wait: Duration,
	/// A size that dropped out is tried again after this long.
	pub retry_failed: Duration,
}

impl Default for AutoTiming {
	fn default() -> Self {
		Self {
			tighten: secs(20),
			remember: secs(60),
			grace: secs(2),
			quiet_level: 0.003, // -50 dBFS
			quiet_for: Duration::from_millis(800),
			backoff_wait: secs(3),
			retry_failed: days(7),
		}
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct AutoStep {
	pub period: i64,
	/// The memory changed: save it.
	pub remember: Option<AutoMemory>,
	/// For the log.
	pub note: Option<String>,
}

impl AutoStep {
	fn at(period: i64) -> Self {
		Self { period, remember: None, note: None }
	}
}

/// Auto for the board's own USB audio ring (console Stct, UAC2 firmware): the smallest target that
/// keeps the board at 0 underruns. A change is live on the board (no reopen, nothing to hear), so
/// it needs no quiet moment; it is not saved on the board, so the app sets it on every connection.
#[derive(Clone, Debug)]
pub struct BoardBuffer {
	pub tighten: Duration,
	pub remember: Duration,
	pub retry_failed: Duration,
	pub current: i64,
	started: bool,
	since: Option<Time>,
}

impl Default for BoardBuffer {
	fn default() -> Self {
		Self::new(secs(30), mins(2), days(7))
	}
}

impl BoardBuffer {
	pub const LADDER: [i64; 8] = [64, 72, 80, 88, 96, 112, 128, 144];

	/// The firmware's own default.
	pub const START: i64 = 96;
	pub const MEMORY_KEY: &str = "striso board";

	pub fn new(tighten: Duration, remember: Duration, retry_failed: Duration) -> Self {
		Self { tighten, remember, retry_failed, current: Self::START, started: false, since: None }
	}

	fn index(p: i64) -> Option<usize> {
		Self::LADDER.iter().position(|&x| x == p)
	}

	fn allowed(&self, size: i64, m: &AutoMemory, now: Time) -> bool {
		match m.failed {
			None => true,
			Some(f) if size > f => true,
			Some(_) => m.failed_at.is_some_and(|at| wall_age(now, at) >= self.retry_failed),
		}
	}

	/// Every board poll. `underruns`: the board's underruns since the last poll (only these
	/// depend on its target: host-skipped frames and late packets do not).
	pub fn step(&mut self, now: Time, mem: &AutoMemory, playing: bool, underruns: i64) -> AutoStep {
		let last = *Self::LADDER.last().expect("a ladder");
		if !self.started {
			self.started = true;
			let mut p = match mem.stable {
				Some(s) if Self::LADDER.contains(&s) => s,
				_ => Self::START,
			};
			while !self.allowed(p, mem, now) && p < last {
				p = Self::LADDER[Self::index(p).expect("on the ladder") + 1];
			}
			self.current = p;
		}
		if !playing {
			self.since = None;
			return AutoStep::at(self.current);
		}
		let since = *self.since.get_or_insert(now);
		if underruns > 0 {
			let mut m = AutoMemory { failed: Some(mem.failed.unwrap_or(0).max(self.current)), failed_at: Some(now.wall()), ..*mem };
			if mem.stable.is_some_and(|s| s <= self.current) {
				m.stable = None;
			}
			let from = self.current;
			if let Some(i) = Self::index(self.current)
				&& i < Self::LADDER.len() - 1
			{
				self.current = Self::LADDER[i + 1];
			}
			self.since = Some(now);
			let note = format!(
				"board buffer: {underruns} underrun{} at {from} frames{}",
				if underruns == 1 { "" } else { "s" },
				if self.current != from { format!(": {}", self.current) } else { String::new() }
			);
			return AutoStep { period: self.current, remember: Some(m), note: Some(note) };
		}
		let clean = now - since;
		let mut remember = None;
		if clean >= self.remember && mem.stable != Some(self.current) {
			remember = Some(AutoMemory { stable: Some(self.current), ..*mem });
		}
		if let Some(i) = Self::index(self.current)
			&& clean >= self.tighten
			&& i > 0
			&& self.allowed(Self::LADDER[i - 1], remember.as_ref().unwrap_or(mem), now)
		{
			let from = self.current;
			self.current = Self::LADDER[i - 1];
			self.since = Some(now);
			let note = format!("board buffer: {} s without an underrun at {from} frames: {}", clean.as_secs(), self.current);
			return AutoStep { period: self.current, remember, note: Some(note) };
		}
		AutoStep { period: self.current, remember, note: None }
	}
}

#[derive(Clone, Debug)]
pub struct AutoBuffer {
	pub timing: AutoTiming,
	pub key: Option<String>,
	pub current: i64,
	// the run at the current size
	since: Option<Time>,
	drop_base: i64,
	graced: bool,
	quiet_since: Option<Time>,
	// a change waiting for a quiet moment
	pub pending: Option<i64>,
	pending_backoff: bool,
	pending_at: Option<Time>,
	// the last tightening, to find the device's minimum
	tightened_from: Option<i64>,
	buffer_before: Option<i64>,
	/// The device's minimum period (frames, 0 unknown): every size below it gives that minimum, so
	/// only the largest of them is worth trying.
	pub device_min: i64,
}

impl Default for AutoBuffer {
	fn default() -> Self {
		Self::new(AutoTiming::default())
	}
}

impl AutoBuffer {
	pub const LADDER: [i64; 4] = [64, 128, 256, 512];

	/// Where Auto starts on an output it knows nothing about.
	pub const SAFE: i64 = 256;

	pub fn new(timing: AutoTiming) -> Self {
		Self {
			timing,
			key: None,
			current: Self::SAFE,
			since: None,
			drop_base: 0,
			graced: false,
			quiet_since: None,
			pending: None,
			pending_backoff: false,
			pending_at: None,
			tightened_from: None,
			buffer_before: None,
			device_min: 0,
		}
	}

	/// Where Auto stands, for the UI: "tightening", "backing off" or "".
	pub fn phase(&self) -> &'static str {
		match self.pending {
			None => "",
			Some(_) if self.pending_backoff => "backing off",
			Some(_) => "tightening",
		}
	}

	/// Clean playing at the current size so far.
	pub fn clean_for(&self, now: Time) -> Duration {
		match self.since {
			Some(s) if self.graced => now - s,
			_ => Duration::ZERO,
		}
	}

	fn index(p: i64) -> Option<usize> {
		Self::LADDER.iter().position(|&x| x == p)
	}

	fn up(p: i64) -> i64 {
		// (a size off the ladder: the first step)
		let i = Self::index(p).map_or(0, |i| i + 1);
		Self::LADDER[i.min(Self::LADDER.len() - 1)]
	}

	pub fn floor_of(device_min: i64) -> i64 {
		if device_min <= Self::LADDER[0] {
			return 0;
		}
		Self::LADDER.iter().rev().find(|&&p| p <= device_min).copied().unwrap_or(0)
	}

	fn allowed(&self, size: i64, m: &AutoMemory, now: Time) -> bool {
		if m.floor.is_some_and(|f| size < f) {
			return false;
		}
		let df = Self::floor_of(self.device_min);
		if df > 0 && size < df {
			return false;
		}
		match m.failed {
			None => true,
			Some(f) if size > f => true,
			Some(_) => m.failed_at.is_some_and(|at| wall_age(now, at) >= self.timing.retry_failed),
		}
	}

	fn start(&self, m: &AutoMemory, now: Time) -> i64 {
		let mut p = m.stable.unwrap_or(Self::SAFE);
		if !Self::LADDER.contains(&p) {
			p = Self::SAFE;
		}
		while !self.allowed(p, m, now) && p < Self::LADDER[Self::LADDER.len() - 1] {
			p = Self::up(p);
		}
		p
	}

	fn reset(&mut self) {
		self.since = None;
		self.graced = false;
		self.pending = None;
		self.pending_backoff = false;
		self.tightened_from = None;
		self.buffer_before = None;
	}

	/// One tick. `key`: the output (and its share mode); `mem`: what is remembered for it;
	/// `playing`: the output plays the input at `current` (the native side applied it);
	/// `dropouts`: the native dropout counter (it restarts with each opening); `level`: the input
	/// peak 0..1; `device_buffer`: the output's frames per wake-up as the device took them.
	#[allow(clippy::too_many_arguments)]
	pub fn step(
		&mut self,
		now: Time,
		key: &str,
		mem: &AutoMemory,
		playing: bool,
		dropouts: i64,
		level: f64,
		device_buffer: i64,
		device_min: i64,
	) -> AutoStep {
		self.device_min = device_min;
		if self.key.as_deref() != Some(key) {
			self.key = Some(key.to_string());
			self.reset();
			self.current = self.start(mem, now);
			let note =
				format!("auto: {} frames for this output{}", self.current, if mem.stable.is_some() { " (stable before)" } else { "" });
			return AutoStep { period: self.current, remember: None, note: Some(note) };
		}
		if level < self.timing.quiet_level {
			self.quiet_since.get_or_insert(now);
		} else {
			self.quiet_since = None;
		}
		let quiet = self.quiet_since.is_some_and(|q| now - q >= self.timing.quiet_for);
		if !playing {
			// opening, or a reopen after a change: the run starts again once it plays
			if self.pending.is_none() {
				self.since = None;
				self.graced = false;
			}
			return AutoStep::at(self.current);
		}
		if self.since.is_none() {
			self.since = Some(now);
			self.graced = false;
			self.drop_base = dropouts;
		}
		if !self.graced {
			if now - self.since.expect("set") < self.timing.grace {
				self.drop_base = dropouts; // priming
				return AutoStep::at(self.current);
			}
			self.graced = true;
			self.since = Some(now);
			self.drop_base = dropouts;
			// a tightening that gave the same device buffer: the device's minimum
			let (from, before) = (self.tightened_from.take(), self.buffer_before.take());
			if let (Some(from), Some(before)) = (from, before)
				&& device_buffer > 0
				&& device_buffer >= before
			{
				let m = AutoMemory { floor: Some(from), ..*mem };
				self.pending = Some(from);
				self.pending_backoff = false;
				self.pending_at = Some(now);
				let note =
					format!("auto: {} frames gives the same device buffer ({device_buffer}) as {from}: the device minimum", self.current);
				return AutoStep { period: self.current, remember: Some(m), note: Some(note) };
			}
		}
		if dropouts < self.drop_base {
			self.drop_base = dropouts; // the counter restarted
		}
		if dropouts > self.drop_base {
			let n = dropouts - self.drop_base;
			self.drop_base = dropouts;
			self.since = Some(now);
			let mut m = AutoMemory { failed: Some(mem.failed.unwrap_or(0).max(self.current)), failed_at: Some(now.wall()), ..*mem };
			if mem.stable.is_some_and(|s| s <= self.current) {
				m.stable = None;
			}
			let s = if n == 1 { "" } else { "s" };
			if self.current < Self::LADDER[Self::LADDER.len() - 1] {
				let p = Self::up(self.current);
				self.pending = Some(p);
				self.pending_backoff = true;
				self.pending_at = Some(now);
				let note = format!("auto: {n} dropout{s} at {} frames: backing off to {p}", self.current);
				return AutoStep { period: self.current, remember: Some(m), note: Some(note) };
			}
			let note = format!("auto: {n} dropout{s} at {} frames (the largest)", self.current);
			return AutoStep { period: self.current, remember: Some(m), note: Some(note) };
		}
		if let Some(p) = self.pending {
			let waited = now - self.pending_at.unwrap_or(now);
			if quiet || (self.pending_backoff && waited >= self.timing.backoff_wait) {
				let from = self.current;
				self.current = p;
				let why = if self.pending_backoff {
					"backed off"
				} else if self.current < from {
					"tighter"
				} else {
					"back"
				};
				self.pending = None;
				self.pending_backoff = false;
				self.since = None;
				self.graced = false;
				return AutoStep {
					period: self.current,
					remember: None,
					note: Some(format!("auto: {from} -> {} frames ({why})", self.current)),
				};
			}
			return AutoStep::at(self.current);
		}
		let clean = now - self.since.expect("set");
		let mut remember = None;
		if clean >= self.timing.remember && mem.stable != Some(self.current) {
			remember = Some(AutoMemory { stable: Some(self.current), ..*mem });
		}
		if let Some(i) = Self::index(self.current)
			&& clean >= self.timing.tighten
			&& i > 0
		{
			let lower = Self::LADDER[i - 1];
			let m = remember.unwrap_or(*mem);
			if self.allowed(lower, &m, now) {
				self.pending = Some(lower);
				self.pending_backoff = false;
				self.pending_at = Some(now);
				self.tightened_from = Some(self.current);
				self.buffer_before = Some(device_buffer);
				let note = format!("auto: {} s clean at {} frames: trying {lower} at the next quiet moment", clean.as_secs(), self.current);
				return AutoStep { period: self.current, remember, note: Some(note) };
			}
		}
		let note = remember.map(|_| format!("auto: {} frames stable on this output", self.current));
		AutoStep { period: self.current, remember, note }
	}
}
