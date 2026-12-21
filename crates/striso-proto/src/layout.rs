//! The Striso's keys and face as the firmware reports them (console StcG): the keys, where they
//! and the control buttons, the led and the plate are, and what each control button does.
//!
//! The StcG reply, lines ending in CRLF:
//!   layout <keys> <buttons> <start note> flip=<0|1>
//!   <n> <button> <c0> <c1> <name>        one line per key, n = key number 0..keys-1
//!   grid <column> <octave> <key radius>
//!   plate <x0> <y0> <x1> <y1> <radius>
//!   led <x> <y>
//!   control <id> <shape> <x> <y> <function> <name>|<alone>|<with Settings>   per control button
//!   both <id> <id> <name>|<alone>|<with Settings>                            the octave buttons at once
//!   layout end
//! button: the button id (0..buttons-1) the live key stream reports; a button no key line names is
//! not on the board. c0/c1: the physical coordinates, octaves and fifths from the key at 0 0. The
//! start note is the MIDI note of 0 0 in 12-TET (62 = D4), so a key's 12-TET pitch is
//! 12 * c0 + 7 * c1 above it. name: the firmware's 3 character key name (the one StcN uses). flip:
//! the board's flipdir; the keys stay where they are, so the picture ignores it (what the octave
//! buttons do follows it). The face is in micrometres, x right, y up, the origin the key at 0 0: a
//! key is at x = column * c1, y = octave * (12 c0 + 7 c1) / 12. shape: ring, up, down, square;
//! function: what the button does on this board (glissando, octave_up, octave_down, settings,
//! sustain), its words for people after it.
use regex::Regex;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::LazyLock;

use crate::protocol::num;

/// One key of the board, as StcG reports it, with its place in the picture.
#[derive(Clone, Debug, PartialEq)]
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
	/// Its centre in mm, y up, origin at the key at 0 0 (the board's grid).
	pub x: f64,
	pub y: f64,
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
}

/// What a control button does on this board (StcG's function word).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlFunction {
	Glissando,
	OctaveUp,
	OctaveDown,
	Settings,
	Sustain,
}

impl ControlFunction {
	fn of(word: &str) -> Option<Self> {
		Some(match word {
			"glissando" => Self::Glissando,
			"octave_up" => Self::OctaveUp,
			"octave_down" => Self::OctaveDown,
			"settings" => Self::Settings,
			"sustain" => Self::Sustain,
			_ => return None,
		})
	}
}

/// What a control button (or the two octave buttons at once) does, in the firmware's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlWords {
	pub name: String,
	/// What it does alone.
	pub alone: String,
	/// What it does with the Settings button held ("-": nothing else).
	pub with_settings: String,
}

/// A control button of the board, as StcG reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlButton {
	/// The id the key stream reports it with.
	pub id: i32,
	pub shape: ControlShape,
	/// Its centre in mm.
	pub x: f64,
	pub y: f64,
	pub function: ControlFunction,
	pub words: ControlWords,
}

/// A point of the face (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
	pub x: f64,
	pub y: f64,
}

/// The plate outline that holds everything (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plate {
	pub x0: f64,
	pub x1: f64,
	pub y0: f64,
	pub y1: f64,
	pub radius: f64,
}

/// The board's face as StcG reports it: the keys' grid, the plate, the led, the control buttons.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
	/// mm a column across, mm an octave up, a key's radius.
	pub column: f64,
	pub octave: f64,
	pub key_radius: f64,
	pub plate: Plate,
	pub led: Point,
	pub controls: Vec<ControlButton>,
	/// The two octave buttons at once.
	pub both: ControlWords,
}

impl Face {
	/// The control button the key stream calls `id`.
	pub fn control(&self, id: i32) -> Option<&ControlButton> {
		self.controls.iter().find(|c| c.id == id)
	}

	/// The control button that does `f` on this board.
	pub fn with_function(&self, f: ControlFunction) -> Option<&ControlButton> {
		self.controls.iter().find(|c| c.function == f)
	}
}

/// The board's keys and face as the firmware reports them (StcG).
#[derive(Clone, Debug, PartialEq)]
pub struct KeyLayout {
	/// The keys by key number.
	pub keys: Vec<KeyInfo>,
	/// Button ids are 0..buttons-1.
	pub buttons: i32,
	/// The MIDI note of the key at 0 0 in 12-TET.
	pub start_note: i32,
	/// The board's flipdir (the keys stay where they are).
	pub flip: bool,
	/// Where the keys, the control buttons, the led and the plate are, what the buttons do.
	pub face: Face,
	/// The reply as the board sent it (kept to show the picture before the board reports again).
	pub lines: Vec<String>,
	/// The keys in button id order, and their ids.
	pub board_keys: Vec<KeyInfo>,
	pub key_ids: Vec<i32>,
	by_id: HashMap<i32, usize>,
}

impl KeyLayout {
	/// The key on button `id`, or None when the board has no key there.
	pub fn get(&self, id: i32) -> Option<&KeyInfo> {
		self.by_id.get(&id).map(|&n| &self.keys[n])
	}

	/// The key on button `id`, or None.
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

static HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^layout (\d+) (\d+) (\d+) flip=([01])$").expect("a valid regex"));
static KEY_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+) (\d+) (-?\d+) (-?\d+) (\S+)$").expect("a valid regex"));
static GRID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^grid (\d+) (\d+) (\d+)$").expect("a valid regex"));
static PLATE_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^plate (-?\d+) (-?\d+) (-?\d+) (-?\d+) (\d+)$").expect("a valid regex"));
static LED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^led (-?\d+) (-?\d+)$").expect("a valid regex"));
static CONTROL: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"^control (\d+) (ring|up|down|square) (-?\d+) (-?\d+) (\w+) ([^|]*)\|([^|]*)\|(.*)$").expect("a valid regex")
});
static BOTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^both (\d+) (\d+) ([^|]*)\|([^|]*)\|(.*)$").expect("a valid regex"));
const END: &str = "layout end";

/// micrometres (as StcG reports the face) to mm
fn mm(um: &str) -> Option<f64> {
	Some(num::<i64>(um)? as f64 / 1000.0)
}

fn words(name: &str, alone: &str, with: &str) -> ControlWords {
	ControlWords { name: name.trim().to_string(), alone: alone.trim().to_string(), with_settings: with.trim().to_string() }
}

/// The reply's first line.
pub fn is_key_layout_header(line: &str) -> bool {
	HEADER.is_match(line.trim())
}

/// A line of the reply's body: a key, or a part of the face.
pub fn is_key_layout_line(line: &str) -> bool {
	let l = line.trim();
	[&*KEY_LINE, &*GRID, &*PLATE_LINE, &*LED, &*CONTROL, &*BOTH].iter().any(|r| r.is_match(l))
}

/// The reply's last line.
pub fn is_key_layout_end(line: &str) -> bool {
	line.trim() == END
}

/// The reply to StcG, or None unless it is all there: the header, a line for every key (numbers
/// 0..keys-1, each button once and below the button count), the face (the grid, the plate, the led,
/// every control button and the octave buttons at once) and the end.
pub fn parse_key_layout<S: AsRef<str>>(lines: &[S]) -> Option<KeyLayout> {
	let mut kept = Vec::new();
	let mut head: Option<(i32, i32, i32, bool)> = None;
	let mut keys: BTreeMap<i32, (i32, i32, i32, String)> = BTreeMap::new();
	let mut ids: HashMap<i32, i32> = HashMap::new();
	let (mut grid, mut plate, mut led, mut both) = (None, None, None, None);
	let mut controls: Vec<ControlButton> = Vec::new();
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
		if let Some(m) = KEY_LINE.captures(line) {
			let (n, id): (i32, i32) = (num(&m[1])?, num(&m[2])?);
			if keys.contains_key(&n) || ids.contains_key(&id) {
				return None;
			}
			ids.insert(id, n);
			// a key's octaves and fifths from D4 are small numbers: a byte each (no pitch arithmetic
			// on them can overflow)
			let (c0, c1) = (i32::from(num::<i8>(&m[3])?), i32::from(num::<i8>(&m[4])?));
			keys.insert(n, (id, c0, c1, m[5].to_string()));
		} else if let Some(m) = GRID.captures(line) {
			grid = Some((mm(&m[1])?, mm(&m[2])?, mm(&m[3])?));
		} else if let Some(m) = PLATE_LINE.captures(line) {
			plate = Some(Plate { x0: mm(&m[1])?, y0: mm(&m[2])?, x1: mm(&m[3])?, y1: mm(&m[4])?, radius: mm(&m[5])? });
		} else if let Some(m) = LED.captures(line) {
			led = Some(Point { x: mm(&m[1])?, y: mm(&m[2])? });
		} else if let Some(m) = CONTROL.captures(line) {
			let shape = match &m[2] {
				"ring" => ControlShape::Ring,
				"up" => ControlShape::Up,
				"down" => ControlShape::Down,
				_ => ControlShape::Square,
			};
			controls.push(ControlButton {
				id: num(&m[1])?,
				shape,
				x: mm(&m[3])?,
				y: mm(&m[4])?,
				function: ControlFunction::of(&m[5])?,
				words: words(&m[6], &m[7], &m[8]),
			});
		} else {
			let m = BOTH.captures(line)?;
			both = Some(words(&m[3], &m[4], &m[5]));
		}
		kept.push(line.to_string());
	}
	let (count, buttons, start_note, flip) = head?;
	let ((column, octave, key_radius), plate, led, both) = (grid?, plate?, led?, both?);
	if !ended || keys.len() != count as usize || ids.keys().any(|&id| id >= buttons) || controls.is_empty() {
		return None;
	}
	let mut by_n = Vec::with_capacity(count as usize);
	for n in 0..count {
		let (id, c0, c1, name) = keys.remove(&n)?;
		let (x, y) = (c1 as f64 * column, (12 * c0 + 7 * c1) as f64 * octave / 12.0);
		by_n.push(KeyInfo { n, id, c0, c1, name, x, y });
	}
	let by_id: HashMap<i32, usize> = by_n.iter().enumerate().map(|(i, k)| (k.id, i)).collect();
	let mut board_keys = by_n.clone();
	board_keys.sort_by_key(|k| k.id);
	let key_ids = board_keys.iter().map(|k| k.id).collect();
	let face = Face { column, octave, key_radius, plate, led, controls, both };
	Some(KeyLayout { keys: by_n, buttons, start_note, flip, face, lines: kept, board_keys, key_ids, by_id })
}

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
