//! The board's tuning: the `StcN` reply (what every key actually plays), its name as the board's
//! settings layout gives it (StcX), and the quarter-tone notation of a pitch. No tuning table here:
//! the firmware has them.
//!
//! Firmware (synth_control.cpp): a key's pitch in semitones is
//!   note = start_note_offset + tuning_note_offset[key] + notegen0 * coord0 + notegen1 * coord1 + note_offset
//! with notegen0 the octave (12.0 in 12-TET), notegen1 the fifth (7.0), note_offset the fine tune
//! (the tuning's own offset plus the knob on the tuning keys, 1/32 semitone per step) and per-key
//! offsets for just intonation. load_tuning(n) reads fT<n>fifth, fT<n>oct, fT<n>off and the 61
//! per-key cents from the configuration.
//!
//! The N reply (floats as 8 hex digits of their IEEE bits, like 'g' and 'k'):
//!   tuning <cur_tuning> <fifth> <octave> <offset> <color> <base> <count>
//!   <n> <name> <pitch> <key_offset>      (61 lines, n = key number 0..60, put_button_name names)
//! cur_tuning is load_tuning's index (0 = 12-TET, -1 after the fifth was changed on the settings
//! key); fifth/octave/offset are notegen1/notegen0/note_offset in semitones, offset including the
//! fine tune; color is %06x; base is start_note_offset (the transposition, 62 = D); pitch is what
//! the key plays if pressed now (MIDI-like semitones, before bend); key_offset the key's own tuning
//! offset (0 unless the tuning has per-key offsets, like Just). The reply is read as the firmware
//! writes it, or not at all: a header and exactly `count` key lines, in order.
use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

use crate::board_state::SettingsLayout;
use crate::layout::KeyLayout;
use crate::num_fmt::to_fixed;
use crate::protocol::{hex_to_float, num};

/// cents
const FIFTH_TOL: f64 = 0.02;
const OCTAVE_TOL: f64 = 0.05;

/// The tuning as the board reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TuningInfo {
	/// cur_tuning: 0..8 a settings-card tuning, -1 a changed generator (custom).
	pub index: i32,
	/// Generators in semitones (notegen1, notegen0) and the global offset (note_offset).
	pub fifth: f64,
	pub octave: f64,
	pub offset: f64,
	/// The tuning's colour, 0xRRGGBB.
	pub color: i32,
	/// Key number (0..count) to the pitch it plays, MIDI-like semitones (69 = A440).
	pub notes: BTreeMap<i32, f64>,
	/// Key number to the key's own tuning offset (semitones).
	pub key_offsets: BTreeMap<i32, f64>,
	/// start_note_offset: the transposition (62 = D4 in the middle).
	pub base: f64,
}

/// A tuning's name and its short form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TuningName {
	pub name: String,
	pub short: String,
}

impl TuningInfo {
	/// A tuning of generators alone (no keys, no colour, base 0).
	pub fn new(index: i32, fifth: f64, octave: f64, offset: f64) -> Self {
		Self { index, fifth, octave, offset, ..Default::default() }
	}

	pub fn fifth_cents(&self) -> f64 {
		self.fifth * 100.0
	}
	pub fn octave_cents(&self) -> f64 {
		self.octave * 100.0
	}
	pub fn offset_cents(&self) -> f64 {
		self.offset * 100.0
	}

	/// The pitch of the key on button `id` (None when the reply lacked it): StcN gives it per key
	/// number, the board's key layout says which button that is.
	pub fn pitch_of_button(&self, layout: &KeyLayout, id: i32) -> Option<f64> {
		self.notes.get(&layout.key_number_of(id)?).copied()
	}

	/// Plain 12-TET at A440 with no offset: the spelled names say it all.
	pub fn is_plain12(&self) -> bool {
		(self.fifth_cents() - 700.0).abs() < FIFTH_TOL
			&& (self.octave_cents() - 1200.0).abs() < OCTAVE_TOL
			&& self.offset_cents().abs() < 0.5
			&& !self.has_key_offsets()
	}

	/// Per-key offsets beyond the generators (just intonation), as the board reports them.
	pub fn has_key_offsets(&self) -> bool {
		self.key_offsets.values().any(|o| o.abs() * 100.0 > 0.5)
	}

	/// The tuning's name, as the board names it: the settings card's tuning `index` by its key in
	/// the board's settings layout (StcX: the key that loads it, titled "Tuning 1: 31-TET", short
	/// "31TET"; a tuning renamed in the configuration has that name); a changed generator (index -1)
	/// is custom, with its values.
	pub fn name_in(&self, layout: &SettingsLayout) -> TuningName {
		if self.index >= 0 {
			for k in layout.keys.values() {
				if k.tuning() != Some(self.index) {
					continue;
				}
				let name = match k.title.find(": ") {
					Some(i) => k.title[i + 2..].to_string(),
					None => k.title.clone(),
				};
				return TuningName { name, short: k.short.clone() };
			}
		}
		if self.has_key_offsets() {
			return TuningName { name: "custom: per-key offsets".into(), short: "custom".into() };
		}
		let oct = if (self.octave_cents() - 1200.0).abs() < OCTAVE_TOL {
			String::new()
		} else {
			format!(", octave {} ¢", to_fixed(self.octave_cents(), 1))
		};
		TuningName { name: format!("custom: fifth {} ¢{oct}", to_fixed(self.fifth_cents(), 1)), short: "custom".into() }
	}

	/// The fine tune as a reference pitch: "A = 432.0 Hz (−32 ¢)", or None when there is none.
	pub fn reference_text(&self) -> Option<String> {
		let c = self.offset_cents();
		if c.abs() < 0.5 {
			return None;
		}
		let hz = 440.0 * 2f64.powf(c / 1200.0);
		let sign = if c < 0.0 { '−' } else { '+' };
		Some(format!("A = {} Hz ({sign}{} ¢)", to_fixed(hz, if hz.abs() < 100.0 { 2 } else { 1 }), c.abs().round() as i64))
	}
}

impl fmt::Display for TuningInfo {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "TuningInfo(index {}, {} keys, offset {} ¢)", self.index, self.notes.len(), to_fixed(self.offset_cents(), 1))
	}
}

/// The reply's first line, `tuning <index> <fifth> <octave> <offset> <color> <base> <count>`.
pub static TUNING_HEADER_LINE: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"^tuning (-?\d+) ([0-9a-fA-F]{8}) ([0-9a-fA-F]{8}) ([0-9a-fA-F]{8}) ([0-9a-fA-F]{6}) ([0-9a-fA-F]{8}) (\d+)$")
		.expect("a valid regex")
});

/// A key line, `<n> <name> <pitch> <key_offset>`.
pub static TUNING_KEY_LINE: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"^(\d+) (\S+) ([0-9a-fA-F]{8}) ([0-9a-fA-F]{8})$").expect("a valid regex"));

/// A float as the firmware prints it (8 hex digits of its bits), finite.
fn bits(s: &str) -> Option<f64> {
	hex_to_float(s).ok().filter(|v| v.is_finite())
}

/// The key count a tuning reply's header gives (how many key lines follow).
pub fn tuning_key_count(header: &str) -> Option<usize> {
	TUNING_HEADER_LINE.captures(header.trim()).and_then(|h| h[7].parse().ok())
}

/// The reply to StcN: its header and exactly the `count` key lines it announces, key 0 first. None
/// for anything else (a firmware without N answers nothing; a reply cut short or garbled is not a
/// tuning).
pub fn parse_tuning_reply<S: AsRef<str>>(lines: &[S]) -> Option<TuningInfo> {
	let (head, keys) = lines.split_first()?;
	let h = TUNING_HEADER_LINE.captures(head.as_ref().trim())?;
	let count: usize = h[7].parse().ok()?;
	if keys.len() != count {
		return None;
	}
	let mut t = TuningInfo {
		index: num(&h[1])?,
		fifth: bits(&h[2])?,
		octave: bits(&h[3])?,
		offset: bits(&h[4])?,
		color: i32::from_str_radix(&h[5], 16).ok()?,
		base: bits(&h[6])?,
		..Default::default()
	};
	for (n, l) in keys.iter().enumerate() {
		let k = TUNING_KEY_LINE.captures(l.as_ref().trim())?;
		if num::<usize>(&k[1])? != n {
			return None;
		}
		t.notes.insert(n as i32, bits(&k[3])?);
		t.key_offsets.insert(n as i32, bits(&k[4])?);
	}
	Some(t)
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
