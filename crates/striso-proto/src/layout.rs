//! The Striso's keys as the firmware reports them (console StcG), and the app's picture of the
//! board around them (the DCompose geometry of utils/dcompose.py, the control buttons, the plate).
//!
//! The StcG reply, lines ending in CRLF:
//!   layout <keys> <buttons> <start note> flip=<0|1>
//!   <n> <button> <c0> <c1> <name>        one line per key, n = key number 0..keys-1
//!   layout end
//! button: the button id (0..buttons-1) the live key stream reports; a button no key line names is
//! not on the board. c0/c1: the physical coordinates, octaves and fifths from the key at 0 0. The
//! start note is the MIDI note of 0 0 in 12-TET (62 = D4), so a key's 12-TET pitch is
//! 12 * c0 + 7 * c1 above it. name: the firmware's 3 character key name (the one StcN uses). flip:
//! the board's flipdir; the keys stay where they are, so the picture ignores it.
use std::collections::{BTreeMap, HashMap};
use std::fmt;

use crate::protocol::{num, re};

/// One key of the board, as StcG reports it, with its place in the picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInfo {
	/// The firmware's key number (0..60): the order of StcN and the per-key sensitivity list.
	pub n: i32,
	/// The button id the key stream reports.
	pub id: i32,
	/// Octaves and fifths from the key at 0 0.
	pub c0: i32,
	pub c1: i32,
	/// The firmware's key name, e.g. 'F_1', 'Gb1', 'D_3'.
	pub name: String,
}

impl KeyInfo {
	/// Semitones above the start note in 12-TET.
	pub fn pitch(&self) -> i32 {
		12 * self.c0 + 7 * self.c1
	}

	/// A natural (no accidental in its spelling).
	pub fn natural(&self) -> bool {
		spell(self.c1).acc == 0
	}

	/// The key's centre in mm, y up, origin at the key at 0 0.
	pub fn x(&self) -> f64 {
		self.c1 as f64 * MM_PER_COLUMN
	}
	pub fn y(&self) -> f64 {
		self.pitch() as f64 * MM_PER_SEMITONE
	}
}

/// The board's keys as the firmware reports them (StcG).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyLayout {
	/// The keys by key number.
	pub keys: Vec<KeyInfo>,
	/// Button ids are 0..buttons-1.
	pub buttons: i32,
	/// The MIDI note of the key at 0 0 in 12-TET.
	pub start_note: i32,
	/// The board's flipdir (the keys stay where they are).
	pub flip: bool,
	/// The reply as the board sent it (kept to show the picture before the board reports again).
	pub lines: Vec<String>,
	/// The keys in button id order, and their ids.
	pub board_keys: Vec<KeyInfo>,
	pub key_ids: Vec<i32>,
	by_id: HashMap<i32, usize>,
}

impl KeyLayout {
	/// The key on button `id`, or None when the board has no key there (the Dart's `operator []`).
	pub fn get(&self, id: i32) -> Option<&KeyInfo> {
		self.by_id.get(&id).map(|&n| &self.keys[n])
	}

	/// The key on button `id` (the Dart threw when there is none; here: None).
	pub fn key_info(&self, id: i32) -> Option<&KeyInfo> {
		self.get(id)
	}

	/// The firmware's key number of button `id`, or None.
	pub fn key_number_of(&self, id: i32) -> Option<i32> {
		self.get(id).map(|k| k.n)
	}

	/// Semitones above [`KeyLayout::start_note`] (12-TET); None for a button with no key.
	pub fn pitch_of(&self, id: i32) -> Option<i32> {
		self.get(id).map(KeyInfo::pitch)
	}

	/// Spelled pitch of a key on the line of fifths with C = 0 (harmony tpc), for a spelling shift.
	pub fn key_tpc(&self, id: i32, fifths: i32) -> Option<i32> {
		self.get(id).map(|k| k.c1 + 2 + fifths)
	}

	/// Note name with scientific octave for a transposition (semitones) and spelling shift.
	pub fn note_name(&self, id: i32, transpose: i32, fifths: i32) -> Option<NoteName> {
		let k = self.get(id)?;
		let s = spell(k.c1 + fifths);
		let midi = self.start_note + k.pitch() + transpose;
		let natural = midi - s.acc;
		let octave = ((natural - letter_pc(&s.letter)) as f64 / 12.0).round() as i32 - 1;
		let text = format!("{}{}", s.letter, s.accidental);
		Some(NoteName { letter: s.letter, accidental: s.accidental, acc: s.acc, midi, octave, full: format!("{text}{octave}"), text })
	}
}

impl fmt::Display for KeyLayout {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(
			f,
			"KeyLayout({} keys, {} buttons, start note {}{})",
			self.keys.len(),
			self.buttons,
			self.start_note,
			if self.flip { ", flipped" } else { "" }
		)
	}
}

re!(HEADER, r"^layout (\d+) (\d+) (\d+) flip=([01])$");
re!(KEY_LINE, r"^(\d+) (\d+) (-?\d+) (-?\d+) (\S+)$");
const END: &str = "layout end";

/// The reply's first line.
pub fn is_key_layout_header(line: &str) -> bool {
	HEADER.is_match(line.trim())
}

/// A key line of the reply.
pub fn is_key_layout_key(line: &str) -> bool {
	KEY_LINE.is_match(line.trim())
}

/// The reply's last line.
pub fn is_key_layout_end(line: &str) -> bool {
	line.trim() == END
}

/// The reply to StcG, or None unless it is all there: the header, a line for every key (numbers
/// 0..keys-1, each button once and below the button count) and the end.
pub fn parse_key_layout<S: AsRef<str>>(lines: &[S]) -> Option<KeyLayout> {
	let mut kept = Vec::new();
	let mut head: Option<(i32, i32, i32, bool)> = None;
	let mut keys: BTreeMap<i32, KeyInfo> = BTreeMap::new();
	let mut ids: HashMap<i32, i32> = HashMap::new();
	let mut ended = false;
	for raw in lines {
		let line = raw.as_ref().trim();
		if line.is_empty() {
			continue;
		}
		let Some(_) = head else {
			if let Some(h) = HEADER.captures(line) {
				head = Some((num(&h[1])?, num(&h[2])?, num(&h[3])?, &h[4] == "1"));
				kept.push(line.to_string());
			}
			continue;
		};
		if line == END {
			kept.push(line.to_string());
			ended = true;
			break;
		}
		let m = KEY_LINE.captures(line)?;
		let k = KeyInfo { n: num(&m[1])?, id: num(&m[2])?, c0: num(&m[3])?, c1: num(&m[4])?, name: m[5].to_string() };
		if keys.contains_key(&k.n) || ids.contains_key(&k.id) {
			return None;
		}
		ids.insert(k.id, k.n);
		keys.insert(k.n, k);
		kept.push(line.to_string());
	}
	let (count, buttons, start_note, flip) = head?;
	if !ended || keys.len() != count as usize || ids.keys().any(|&id| id >= buttons) {
		return None;
	}
	let mut by_n = Vec::with_capacity(count as usize);
	for n in 0..count {
		by_n.push(keys.remove(&n)?);
	}
	let by_id: HashMap<i32, usize> = by_n.iter().enumerate().map(|(i, k)| (k.id, i)).collect();
	let mut board_keys = by_n.clone();
	board_keys.sort_by_key(|k| k.id);
	let key_ids = board_keys.iter().map(|k| k.id).collect();
	Some(KeyLayout { keys: by_n, buttons, start_note, flip, lines: kept, board_keys, key_ids, by_id })
}

/// geometry in millimetres (dcompose.get_default: 8.5 mm per column, octave = 4.5356 columns)
pub const MM_PER_COLUMN: f64 = 8.5;
pub const MM_PER_SEMITONE: f64 = (4.5356 * 8.5) / 12.0;
pub const KEY_RADIUS: f64 = 7.0;

const LETTERS: [&str; 7] = ["F", "C", "G", "D", "A", "E", "B"];
const ACCIDENTALS: [&str; 5] = ["♭♭", "♭", "", "♯", "\u{1D12A}"];

fn letter_pc(l: &str) -> i32 {
	match l {
		"C" => 0,
		"D" => 2,
		"E" => 4,
		"F" => 5,
		"G" => 7,
		"A" => 9,
		_ => 11,
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spelling {
	pub letter: String,
	pub acc: i32,
	pub accidental: String,
}

/// Note spelling from the position on the line of fifths relative to D (dcompose.latin).
pub fn spell(c1v: i32) -> Spelling {
	let acc = (c1v as f64 / 7.0).round() as i32;
	let li = (c1v - acc * 7 + 3).clamp(0, 6) as usize;
	let ai = (acc + 2).clamp(0, 4) as usize;
	Spelling { letter: LETTERS[li].to_string(), acc, accidental: ACCIDENTALS[ai].to_string() }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteName {
	pub letter: String,
	pub accidental: String,
	pub text: String,
	pub full: String,
	pub acc: i32,
	pub midi: i32,
	pub octave: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlShape {
	Ring,
	Up,
	Down,
	Square,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlButton {
	pub id: i32,
	pub name: &'static str,
	pub shape: ControlShape,
	pub x: f64,
	pub y: f64,
}

/// Control buttons and the LED at the left, from doc/strisoboard-reference.png (mm, same frame).
pub const CONTROLS: [ControlButton; 4] = [
	ControlButton { id: 0, name: "Glissando", shape: ControlShape::Ring, x: -89.0, y: 31.9 },
	ControlButton { id: 1, name: "Octave up", shape: ControlShape::Up, x: -89.0, y: 1.0 },
	ControlButton { id: 2, name: "Octave down", shape: ControlShape::Down, x: -89.0, y: -14.0 },
	ControlButton { id: 3, name: "Settings", shape: ControlShape::Square, x: -89.0, y: -46.0 },
];

/// A point in the picture (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
	pub x: f64,
	pub y: f64,
}

pub const LED_POSITION: Point = Point { x: -89.0, y: 53.0 };

/// The plate outline that holds everything (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plate {
	pub x0: f64,
	pub x1: f64,
	pub y0: f64,
	pub y1: f64,
	pub radius: f64,
}

pub const PLATE: Plate = Plate { x0: -104.0, x1: 79.0, y0: -80.0, y1: 80.0, radius: 9.0 };
