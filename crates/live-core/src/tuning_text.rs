//! A tuning for people: its name as the board's settings layout gives it (StcX), the fine tune as a
//! reference pitch, and the quarter-tone notation of a pitch. The tuning itself is the board's
//! (striso_proto::tuning: the StcN reply).
use std::fmt;

use striso_proto::board_state::SettingsLayout;
use striso_proto::tuning::TuningInfo;

use crate::num_fmt::to_fixed;

/// A tuning's name and its short form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TuningName {
	pub name: String,
	pub short: String,
}

/// The tuning's name, as the board names it: the settings card's tuning `index` by its key in
/// the board's settings layout (StcX: the key that loads it, titled "Tuning 1: 31-TET", short
/// "31TET"; a tuning renamed in the configuration has that name); a changed generator (index -1)
/// is custom, with its values.
pub fn tuning_name(t: &TuningInfo, layout: &SettingsLayout) -> TuningName {
	if t.index >= 0 {
		for k in layout.keys.values() {
			if k.tuning() != Some(t.index) {
				continue;
			}
			let name = match k.title.find(": ") {
				Some(i) => k.title[i + 2..].to_string(),
				None => k.title.clone(),
			};
			return TuningName { name, short: k.short.clone() };
		}
	}
	if t.has_key_offsets() {
		return TuningName { name: "custom: per-key offsets".into(), short: "custom".into() };
	}
	let oct = if t.pure_octave() { String::new() } else { format!(", octave {} ¢", to_fixed(t.octave_cents(), 1)) };
	TuningName { name: format!("custom: fifth {} ¢{oct}", to_fixed(t.fifth_cents(), 1)), short: "custom".into() }
}

/// The fine tune as a reference pitch: "A = 432.0 Hz (−32 ¢)", or None when there is none.
pub fn reference_text(t: &TuningInfo) -> Option<String> {
	let c = t.offset_cents();
	if c.abs() < 0.5 {
		return None;
	}
	let hz = 440.0 * 2f64.powf(c / 1200.0);
	let sign = if c < 0.0 { '−' } else { '+' };
	Some(format!("A = {} Hz ({sign}{} ¢)", to_fixed(hz, if hz.abs() < 100.0 { 2 } else { 1 }), c.abs().round() as i64))
}

// ---------------------------------------------------------------------------------------------
// quarter-tone notation

const LETTERS: [&str; 7] = ["C", "D", "E", "F", "G", "A", "B"];

fn letter_pc(l: &str) -> Option<i32> {
	Some(match l {
		"C" => 0,
		"D" => 2,
		"E" => 4,
		"F" => 5,
		"G" => 7,
		"A" => 9,
		"B" => 11,
		_ => return None,
	})
}

/// Below this fraction of a quarter tone a deviation is not drawn (about 5 cents).
pub const QT_DRAW_THRESHOLD: f64 = 0.1;

/// A pitch named by its nearest quarter tone: letter, octave, the accidental as a continuous number
/// of quarter tones above the natural letter (positive sharp), and how it relates to 12-TET.
#[derive(Clone, Debug, PartialEq)]
pub struct QtLabel {
	pub letter: String,
	pub octave: i32,
	/// The accidental in quarter tones (continuous), e.g. 1.55 for 31-TET C♯ (one full stroke and a
	/// 55% stroke).
	pub qt: f64,
	/// The 12-TET deviation of the pitch from the spelled note it is drawn on, in cents.
	pub cents_from12: f64,
	/// True when the letter is not the key's spelled letter (the accidental would exceed ±3½ quarter tones).
	pub respelled: bool,
}

impl QtLabel {
	/// The nearest quarter tone (whole number of quarter tones).
	pub fn nearest(&self) -> i32 {
		self.qt.round() as i32
	}

	/// The remaining deviation as a fraction of a quarter tone, in [-0.5, 0.5].
	pub fn frac(&self) -> f64 {
		self.qt - self.nearest() as f64
	}

	/// The remaining deviation in cents, in [-25, 25].
	pub fn frac_cents(&self) -> f64 {
		self.frac() * 50.0
	}

	/// The accidental's name: 'half-sharp', 'sharp', 'sesquisharp', 'double sharp' and the flats.
	pub fn accidental_name(&self) -> String {
		Self::accidental_name_of(self.nearest())
	}

	/// 'C♯4', 'D half-flat 4' style name of the nearest quarter tone.
	pub fn name(&self) -> String {
		format!("{}{}{}", self.letter, Self::accidental_text(self.nearest()), self.octave)
	}

	pub fn accidental_name_of(n: i32) -> String {
		match n {
			0 => "natural".into(),
			1 => "half-sharp".into(),
			2 => "sharp".into(),
			3 => "sesquisharp".into(),
			4 => "double sharp".into(),
			-1 => "half-flat".into(),
			-2 => "flat".into(),
			-3 => "sesquiflat".into(),
			-4 => "double flat".into(),
			_ if n > 0 => format!("{n} quarter tones sharp"),
			_ => format!("{} quarter tones flat", -n),
		}
	}

	/// Compact text of a quarter-tone accidental (Unicode where it exists, words otherwise).
	pub fn accidental_text(n: i32) -> String {
		match n {
			0 => String::new(),
			1 => "\u{1D132}".into(), // quarter tone sharp
			2 => "♯".into(),
			3 => "\u{1D130}♯".into(), // sharp up + sharp, the common text stand-in
			4 => "\u{1D12A}".into(),
			-1 => "\u{1D133}".into(), // quarter tone flat
			-2 => "♭".into(),
			-3 => "\u{1D133}♭".into(),
			-4 => "𝄫".into(),
			_ => Self::accidental_name_of(n),
		}
	}
}

impl fmt::Display for QtLabel {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let fr = self.frac();
		write!(
			f,
			"{}{}{} {}{} qt",
			self.letter,
			Self::accidental_text(self.nearest()),
			self.octave,
			if fr >= 0.0 { "+" } else { "" },
			to_fixed(fr, 2)
		)
	}
}

/// Names `pitch` (MIDI-like semitones) on `letter`: the accidental is the distance to the natural
/// letter nearest the pitch, in quarter tones. `nominal_midi`: the spelled note's 12-TET pitch, for
/// the cents readout (default: the natural plus the rounded accidental). Letters are respelled only
/// when the accidental would pass ±3½ quarter tones (5-TET, 7-TET).
pub fn quarter_tone_label(pitch: f64, letter: &str, nominal_midi: Option<i32>) -> QtLabel {
	let on = |l: &str, respelled: bool| -> QtLabel {
		let pc = letter_pc(l).unwrap_or(0) as f64;
		let k = ((pitch - pc) / 12.0).round();
		let natural = pc + 12.0 * k;
		let qt = (pitch - natural) * 2.0;
		let nominal = nominal_midi.map_or(natural + (qt / 2.0).round(), |n| n as f64);
		QtLabel { letter: l.to_string(), octave: k as i32 - 1, qt, cents_from12: (pitch - nominal) * 100.0, respelled }
	};
	let first = on(letter, false);
	if first.qt.abs() <= 3.6 {
		return first;
	}
	let mut best = first.clone();
	for l in LETTERS {
		let c = on(l, true);
		if c.qt.abs() < best.qt.abs() - 1e-9 {
			best = c;
		}
	}
	QtLabel { cents_from12: first.cents_from12, respelled: true, ..best }
}

/// Signed cents, rounded: '+16', '−23', '0'.
pub fn cents_text(cents: f64, decimals: usize) -> String {
	let r = to_fixed(cents.abs(), decimals);
	if r.parse::<f64>().is_ok_and(|v| v == 0.0) {
		return "0".into();
	}
	format!("{}{r}", if cents < 0.0 { '−' } else { '+' })
}
