//! Summary statistics for the report: min, median, p95, max, mean (nearest-rank percentiles on the
//! sorted values; the median of an even count is the mean of the middle two).
use std::fmt;

use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
	pub n: usize,
	pub min: f64,
	pub median: f64,
	pub p95: f64,
	pub max: f64,
	pub mean: f64,
}

impl Stats {
	pub fn of(values: impl IntoIterator<Item = f64>) -> Option<Stats> {
		let mut v: Vec<f64> = values.into_iter().filter(|e| e.is_finite()).collect();
		v.sort_by(|a, b| a.total_cmp(b));
		if v.is_empty() {
			return None;
		}
		let n = v.len();
		let med = if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
		Some(Stats { n, min: v[0], median: med, p95: Self::percentile(&v, 95.0), max: v[n - 1], mean: v.iter().sum::<f64>() / n as f64 })
	}

	/// Nearest rank on sorted values.
	pub fn percentile(sorted: &[f64], p: f64) -> f64 {
		if sorted.is_empty() {
			return f64::NAN;
		}
		let rank = (p / 100.0 * sorted.len() as f64).ceil() as i64;
		sorted[(rank - 1).clamp(0, sorted.len() as i64 - 1) as usize]
	}

	pub fn to_json(&self) -> Map<String, Value> {
		let mut m = Map::new();
		m.insert("n".into(), json!(self.n));
		for (k, v) in [("min", self.min), ("median", self.median), ("p95", self.p95), ("max", self.max), ("mean", self.mean)] {
			m.insert(k.into(), json!(r3(v)));
		}
		m
	}
}

/// Rounded to three decimals (the report's numbers).
pub fn r3(x: f64) -> f64 {
	(x * 1000.0).round() / 1000.0
}

impl fmt::Display for Stats {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "min {:.2} / median {:.2} / p95 {:.2} / max {:.2} (n {})", self.min, self.median, self.p95, self.max, self.n)
	}
}

/// The median of `v` (NaN when empty).
pub fn median(v: impl IntoIterator<Item = f64>) -> f64 {
	Stats::of(v).map_or(f64::NAN, |s| s.median)
}

/// The statistics of `v` as JSON, or null.
pub fn st(v: impl IntoIterator<Item = f64>) -> Value {
	Stats::of(v).map_or(Value::Null, |s| Value::Object(s.to_json()))
}

/// `{"how": how, ...the statistics}` (the statistics left out when there are none).
pub fn how(how: &str, v: impl IntoIterator<Item = f64>) -> Value {
	let mut m = Map::new();
	m.insert("how".into(), json!(how));
	if let Some(s) = Stats::of(v) {
		m.extend(s.to_json());
	}
	Value::Object(m)
}
