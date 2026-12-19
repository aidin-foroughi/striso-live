//! Key equalizer math: median, the factor suggestion, the live pressure trace.

pub fn median(xs: impl IntoIterator<Item = f64>) -> Option<f64> {
	let mut s: Vec<f64> = xs.into_iter().collect();
	if s.is_empty() {
		return None;
	}
	s.sort_by(|a, b| a.total_cmp(b));
	let m = s.len() >> 1;
	Some(if s.len() % 2 == 1 { s[m] } else { (s[m - 1] + s[m]) / 2.0 })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
	pub n: i32,
	/// The button id (-1: not given).
	pub id: i32,
	pub peak: f64,
	pub factor: f64,
	pub name: String,
}

impl Measured {
	/// A measured key by its key number (no button id, no name).
	pub fn new(n: i32, peak: f64, factor: f64) -> Self {
		Self { n, id: -1, peak, factor, name: String::new() }
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct FactorChange {
	pub key: Measured,
	pub to: f64,
	pub want: f64,
	pub clamped: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
	pub median: Option<f64>,
	pub changes: Vec<FactorChange>,
	pub used: usize,
	pub skipped: Vec<Measured>,
}

/// The limits of [`suggest_factors_with`] (the Dart's named arguments and their defaults).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SuggestLimits {
	pub lo: f64,
	pub hi: f64,
	pub min_keys: usize,
	pub min_peak: f64,
	pub max_peak: f64,
	pub min_change: f64,
}

impl Default for SuggestLimits {
	fn default() -> Self {
		Self { lo: 0.6, hi: 1.6, min_keys: 3, min_peak: 0.03, max_peak: 1.7, min_change: 0.005 }
	}
}

fn round3(x: f64) -> f64 {
	(x * 1000.0).round() / 1000.0
}

/// Factors that bring every measured key's peak to the median of the measured peaks. Pressure is
/// proportional to the factor (button_read.c: c_force = factory * factor), so the new factor is
/// factor * median / peak, clamped. Only measured keys change; peaks that are tiny or at the top
/// of the range are left out.
pub fn suggest_factors(measured: &[Measured]) -> Suggestion {
	suggest_factors_with(measured, SuggestLimits::default())
}

pub fn suggest_factors_with(measured: &[Measured], l: SuggestLimits) -> Suggestion {
	let (used, skipped): (Vec<Measured>, Vec<Measured>) =
		measured.iter().cloned().partition(|m| m.peak >= l.min_peak && m.peak <= l.max_peak);
	if used.len() < l.min_keys {
		return Suggestion { median: None, changes: Vec::new(), used: used.len(), skipped };
	}
	let med = median(used.iter().map(|m| m.peak)).unwrap_or(0.0);
	let mut changes = Vec::new();
	for m in &used {
		let want = m.factor * med / m.peak;
		let to = round3(want.clamp(l.lo, l.hi));
		if (to - m.factor).abs() >= l.min_change {
			changes.push(FactorChange { key: m.clone(), to, want, clamped: to != round3(want) });
		}
	}
	Suggestion { median: Some(med), changes, used: used.len(), skipped }
}

/// The last `window` of a key's pressure: (time ms, value), oldest first.
#[derive(Clone, Debug)]
pub struct PressureTrace {
	pub window: f64,
	pub size: usize,
	t: Vec<f64>,
	v: Vec<f64>,
	n: usize,
	head: usize,
}

impl Default for PressureTrace {
	fn default() -> Self {
		Self::new(2000.0, 512)
	}
}

impl PressureTrace {
	pub fn new(window: f64, size: usize) -> Self {
		Self { window, size, t: vec![0.0; size], v: vec![0.0; size], n: 0, head: 0 }
	}

	pub fn reset(&mut self) {
		self.n = 0;
		self.head = 0;
	}

	pub fn push(&mut self, t: f64, v: f64) {
		self.t[self.head] = t;
		self.v[self.head] = v;
		self.head = (self.head + 1) % self.size;
		if self.n < self.size {
			self.n += 1;
		}
	}

	pub fn points(&self, now: f64) -> Vec<(f64, f64)> {
		let mut out = Vec::new();
		for k in (1..=self.n).rev() {
			let i = (self.head + self.size - k) % self.size;
			if now - self.t[i] <= self.window {
				out.push((self.t[i], self.v[i]));
			}
		}
		out
	}

	pub fn max(&self, now: f64) -> f64 {
		self.points(now).iter().fold(0.0, |m, p| if p.1 > m { p.1 } else { m })
	}
}
