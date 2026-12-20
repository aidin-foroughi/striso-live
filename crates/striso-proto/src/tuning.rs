//! The board's tuning: the `StcN` reply (what every key actually plays). No tuning table here: the
//! firmware has them. (Its name and the quarter-tone notation of a pitch, for people, are Striso
//! Live's: live_core::tuning_text.)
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

use crate::layout::KeyLayout;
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

	/// The octave is 1200 cents (within 0.05).
	pub fn pure_octave(&self) -> bool {
		(self.octave_cents() - 1200.0).abs() < OCTAVE_TOL
	}

	/// Plain 12-TET at A440 with no offset: the spelled names say it all.
	pub fn is_plain12(&self) -> bool {
		(self.fifth_cents() - 700.0).abs() < FIFTH_TOL && self.pure_octave() && self.offset_cents().abs() < 0.5 && !self.has_key_offsets()
	}

	/// Per-key offsets beyond the generators (just intonation), as the board reports them.
	pub fn has_key_offsets(&self) -> bool {
		self.key_offsets.values().any(|o| o.abs() * 100.0 > 0.5)
	}
}

impl fmt::Display for TuningInfo {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "TuningInfo(index {}, {} keys, offset {:.1} ¢)", self.index, self.notes.len(), self.offset_cents())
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
