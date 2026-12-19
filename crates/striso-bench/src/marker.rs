//! The firmware's USB audio latency marker (console Stcl1, usb_audio_core.h ua_mark_pn): 32 chips
//! of a 5-bit maximal-length sequence (x^5 + x^3 + 1) plus one, at -20 dBFS (0.1 of full scale),
//! over the right channel of one packet. Found by normalised correlation, so it is found in any
//! audio the synth plays on the left and before it on the right, exactly (score 1) in a bit-exact
//! capture and slightly smeared (score ~0.9+) after the passthrough's resampler.
use std::f64::consts::PI;
use std::fmt;
use std::sync::LazyLock;

/// usb_audio_core.h, ua_mark_pn (the firmware cross-check test compares them).
pub const MARK_PN: [i32; 32] =
	[1, -1, -1, -1, -1, 1, -1, -1, 1, -1, 1, 1, -1, -1, 1, 1, 1, 1, 1, -1, -1, -1, 1, 1, -1, 1, 1, 1, -1, 1, -1, 1];
pub const MARK_AMP: f64 = 0.1;
pub const MARK_FRAMES: usize = 32;

/// The 5-bit LFSR the firmware's table came from (x^5 + x^3 + 1, seed 00001), plus a final +1.
pub fn mark_pn_from_lfsr() -> Vec<i32> {
	let mut s = [0, 0, 0, 0, 1];
	let mut out = Vec::new();
	for _ in 0..31 {
		out.push(if s[4] == 1 { 1 } else { -1 });
		let nb = s[4] ^ s[2];
		s = [nb, s[0], s[1], s[2], s[3]];
	}
	out.push(1);
	out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkerHit {
	/// Where the marker's first chip is, in frames from the start of the searched channel
	/// (fractional: parabolic interpolation of the correlation peak).
	pub at: f64,
	/// Normalised correlation, -1..1 (1: exactly the marker, at any level).
	pub score: f64,
	/// The marker's level as found (0.1 when untouched).
	pub amplitude: f64,
}

impl fmt::Display for MarkerHit {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "MarkerHit(at {:.2}, score {:.3}, amp {:.3})", self.at, self.score, self.amplitude)
	}
}

/// One channel of interleaved stereo.
pub fn channel_of(stereo: &[f32], channel: usize) -> Vec<f32> {
	stereo.as_chunks::<2>().0.iter().map(|f| f[channel]).collect()
}

/// Where and how [`find_marker`] looks.
#[derive(Clone, Copy, Debug)]
pub struct Find {
	pub from: usize,
	pub to: Option<usize>,
	pub min_score: f64,
	pub min_amp: f64,
	pub max_amp: f64,
	pub fractional: bool,
}

impl Default for Find {
	fn default() -> Self {
		Self { from: 0, to: None, min_score: 0.85, min_amp: 0.05, max_amp: 0.2, fractional: true }
	}
}

/// The best marker in x[from, to) whose normalised correlation is at least min_score and whose
/// level is within [min_amp, max_amp] (so a quiet stretch of noise or a loud chord does not
/// pass), or None.
pub fn find_marker(x: &[f32], o: Find) -> Option<MarkerHit> {
	let end = o.to.unwrap_or(x.len()).min(x.len()) as i64 - MARK_FRAMES as i64;
	let corr = |i: usize| -> f64 { (0..MARK_FRAMES).map(|k| MARK_PN[k] as f64 * x[i + k] as f64).sum() };
	let mut best: i64 = -1;
	let mut best_score = o.min_score;
	let mut i = o.from as i64;
	while i <= end {
		let iu = i as usize;
		// cheap gate: the first chip is about +amp
		let c = corr(iu);
		if c > 0.0 {
			let e: f64 = (0..MARK_FRAMES).map(|k| x[iu + k] as f64 * x[iu + k] as f64).sum();
			if e > 0.0 {
				let score = c / (MARK_FRAMES as f64 * e).sqrt();
				let amp = c / MARK_FRAMES as f64;
				if score > best_score && amp >= o.min_amp && amp <= o.max_amp {
					best_score = score;
					best = i;
				}
			}
		}
		i += 1;
	}
	if best < 0 {
		return if o.fractional { find_fractional(x, o.from as i64, end, o.min_score, o.min_amp, o.max_amp) } else { None };
	}
	let b = best as usize;
	let c0 = corr(b);
	let mut at = best as f64;
	if best > 0 && best < end {
		let (cm, cp) = (corr(b - 1), corr(b + 1));
		let d = cm - 2.0 * c0 + cp;
		if d < 0.0 {
			at += (0.5 * (cm - cp) / d).clamp(-0.5, 0.5);
		}
	}
	Some(MarkerHit { at, score: best_score, amplitude: c0 / MARK_FRAMES as f64 })
}

/// The marker as a band-limited signal delayed by a fraction of a frame (0 <= frac < 1): what a
/// resampler makes of it (windowed sinc, cutoff 0.94 of Nyquist like the passthrough's). Index j
/// of a template is frame j - PAD relative to the first chip.
const PAD: usize = 12;
const FRAC_STEPS: usize = 8;

static TEMPLATES: LazyLock<Vec<Vec<f64>>> = LazyLock::new(|| {
	(0..FRAC_STEPS)
		.map(|s| {
			let f = s as f64 / FRAC_STEPS as f64;
			(0..MARK_FRAMES + 2 * PAD)
				.map(|j| {
					let mut acc = 0.0;
					for (k, &pn) in MARK_PN.iter().enumerate() {
						let d = j as f64 - PAD as f64 - k as f64 - f;
						let sinc = if d == 0.0 { 0.94 } else { (PI * 0.94 * d).sin() / (PI * d) };
						let w = if d.abs() >= PAD as f64 { 0.0 } else { 0.5 + 0.5 * (PI * d / PAD as f64).cos() };
						acc += pn as f64 * sinc * w;
					}
					acc * MARK_AMP / 0.94
				})
				.collect()
		})
		.collect()
});

fn find_fractional(x: &[f32], from: i64, end: i64, min_score: f64, min_amp: f64, max_amp: f64) -> Option<MarkerHit> {
	let mut best = None;
	let mut best_score = min_score;
	for (s, t) in TEMPLATES.iter().enumerate() {
		let tt: f64 = t.iter().map(|v| v * v).sum();
		let mut i = from.max(PAD as i64);
		while i <= end && i as usize + MARK_FRAMES + PAD <= x.len() {
			let base = i as usize - PAD;
			let (mut c, mut e) = (0.0, 0.0);
			for (j, tj) in t.iter().enumerate() {
				let v = x[base + j] as f64;
				c += tj * v;
				e += v * v;
			}
			if c > 0.0 && e > 0.0 {
				let score = c / (tt * e).sqrt();
				let amp = c / tt * MARK_AMP;
				if score > best_score && amp >= min_amp && amp <= max_amp {
					best_score = score;
					best = Some(MarkerHit { at: i as f64 + s as f64 / FRAC_STEPS as f64, score, amplitude: amp });
				}
			}
			i += 1;
		}
	}
	best
}

/// Writes the marker over channel `channel` of stereo x at frame `at` (the simulated board,
/// tests).
pub fn write_marker(stereo: &mut [f32], at: usize, channel: usize, amp: f64) {
	for (k, &pn) in MARK_PN.iter().enumerate() {
		let i = 2 * (at + k) + channel;
		if i < stereo.len() {
			stereo[i] = (pn as f64 * amp) as f32;
		}
	}
}
