//! Harmony for the Striso: scales, chord names, roman numerals and functions, key finding.
//! Notes are spelled: the Striso's columns are a line of fifths, so a key knows whether it is D#
//! or Eb. A tonal pitch class (tpc) is a position on the line of fifths with C = 0, G = 1,
//! F = -1, D = 2, Bb = -2, F# = 6; its pitch class is tpc * 7 mod 12.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

use striso_proto::protocol::FormatError;

pub fn pc_of(tpc: i32) -> i32 {
	(tpc * 7).rem_euclid(12)
}

const LETTERS: &[u8; 7] = b"FCGDAEB";

fn letter_tpc(l: &str) -> i32 {
	match l {
		"F" => -1,
		"C" => 0,
		"G" => 1,
		"D" => 2,
		"A" => 3,
		"E" => 4,
		_ => 5,
	}
}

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

/// An accidental of n sharps (n > 0) or flats: '♯', '𝄪', '♭♭' (ascii: '#', 'x', 'bb').
pub fn accidental_text(n: i32, ascii: bool) -> String {
	if n > 0 {
		if n == 2 {
			return if ascii { "x" } else { "\u{1D12A}" }.into();
		}
		return (if ascii { "#" } else { "♯" }).repeat(n as usize);
	}
	if n < 0 {
		return (if ascii { "b" } else { "♭" }).repeat((-n) as usize);
	}
	String::new()
}

/// The name of a spelled pitch class: 'C', 'F♯', 'B♭♭'.
pub fn tpc_name(tpc: i32) -> String {
	tpc_name_ascii(tpc, false)
}

pub fn tpc_name_ascii(tpc: i32, ascii: bool) -> String {
	let acc = ((tpc + 1) as f64 / 7.0).floor() as i32;
	format!("{}{}", LETTERS[(tpc + 1).rem_euclid(7) as usize] as char, accidental_text(acc, ascii))
}

/// A spelled note: tpc and (optional) MIDI number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SNote {
	pub tpc: i32,
	pub midi: Option<i32>,
}

impl SNote {
	pub fn new(tpc: i32, midi: Option<i32>) -> Self {
		Self { tpc, midi }
	}
}

impl fmt::Display for SNote {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{}{}", tpc_name(self.tpc), self.midi.map_or(String::new(), |m| m.to_string()))
	}
}

static NOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([A-G])((?:bb|b|#|x|♭|♯)*)(-?\d+)?$").expect("a valid regex"));

/// 'Bb4', 'F#3', 'Cx5', 'Eb' (octave optional).
pub fn parse_note(s: &str) -> Result<SNote, FormatError> {
	let bad = || FormatError(format!("bad note '{s}'"));
	let m = NOTE.captures(s.trim()).ok_or_else(bad)?;
	let mut acc = 0;
	for ch in m[2].chars() {
		acc += match ch {
			'#' | '♯' => 1,
			'x' => 2,
			_ => -1,
		};
	}
	let tpc = letter_tpc(&m[1]) + 7 * acc;
	let midi = match m.get(3) {
		None => None,
		Some(o) => Some(letter_pc(&m[1]) + acc + (o.as_str().parse::<i32>().map_err(|_| bad())? + 1) * 12),
	};
	Ok(SNote { tpc, midi })
}

/// Notes separated by spaces ('C4 E4 G4').
pub fn notes(s: &str) -> Result<Vec<SNote>, FormatError> {
	s.split_whitespace().map(parse_note).collect()
}

// ---------------------------------------------------------------------------------------------
// scales

const MAJOR: [i32; 7] = [0, 2, 4, -1, 1, 3, 5];
const NAT_MINOR: [i32; 7] = [0, 2, -3, -1, 1, -4, -2];

#[derive(Clone, Debug, PartialEq)]
pub struct ScaleDef {
	pub label: String,
	pub key: String,
	pub fifths: Option<Vec<i32>>,
	/// 'major' | 'minor' | None
	pub reference: Option<&'static str>,
	pub sig: i32,
	pub raise: bool,
	/// The 7-degree scale that numbers the chords of a scale that has not 7 notes (bebop, Barry
	/// Harris, pentatonics); None: major or natural minor by [`ScaleDef::reference`].
	pub parent: Option<Vec<i32>>,
	/// Barry Harris scales: the tones of the 6th (or 7th) chord; the others form the diminished
	/// seventh chord.
	pub chord_tones: Option<Vec<i32>>,
	pub chord_name: Option<String>,
	pub dim_name: Option<String>,
}

fn def(label: &str, key: &str, fifths: Option<&[i32]>, reference: Option<&'static str>, sig: i32, raise: bool) -> ScaleDef {
	ScaleDef {
		label: label.into(),
		key: key.into(),
		fifths: fifths.map(<[i32]>::to_vec),
		reference,
		sig,
		raise,
		parent: None,
		chord_tones: None,
		chord_name: None,
		dim_name: None,
	}
}

// line-of-fifths position of each major-scale degree above the tonic: 1 2 3 4 5 6 7
const DEGREE_FIFTHS: [i32; 7] = [0, 2, 4, -1, 1, 3, 5];

static DEGREE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(bb|b|##|#|x|n)?([1-7])$").expect("a valid regex"));

/// A degree formula as written by musicians ("1 2 b3 4 5 b6 7", "#4", "bb7", "n7" for a natural)
/// to line-of-fifths offsets from the tonic, in scale order.
pub fn formula_fifths(formula: &str) -> Result<Vec<i32>, FormatError> {
	let mut out = Vec::new();
	for t in formula.split_whitespace() {
		let m = DEGREE.captures(t).ok_or_else(|| FormatError(format!("bad scale degree \"{t}\" in \"{formula}\"")))?;
		let acc = match m.get(1).map(|a| a.as_str()) {
			Some("bb") => -2,
			Some("b") => -1,
			Some("#") => 1,
			Some("##") | Some("x") => 2,
			_ => 0,
		};
		let d: usize = m[2].parse().unwrap_or(1);
		out.push(DEGREE_FIFTHS[d - 1] + 7 * acc);
	}
	Ok(out)
}

fn f(formula: &str) -> Vec<i32> {
	formula_fifths(formula).expect("the built-in scales' formulas")
}

#[derive(Default)]
struct ScaleOpts {
	reference: Option<&'static str>,
	raise: bool,
	parent: Option<&'static str>,
	chord: Option<&'static str>,
	chord_name: Option<&'static str>,
	dim_name: Option<&'static str>,
}

/// A scale from its formula; the key signature centres the tonic spelling (fewest sharps/flats).
fn scale(label: &str, key: &str, formula: &str, o: ScaleOpts) -> ScaleDef {
	let fifths = f(formula);
	let mean = fifths.iter().sum::<i32>() as f64 / fifths.len() as f64;
	let third = if fifths.contains(&-3) && !fifths.contains(&4) {
		Some("minor")
	} else if fifths.contains(&4) {
		Some("major")
	} else {
		None
	};
	ScaleDef {
		label: label.into(),
		key: key.into(),
		reference: o.reference.or(third),
		sig: mean.round() as i32 - 2,
		raise: o.raise,
		parent: o.parent.map(f),
		chord_tones: o.chord.map(f),
		chord_name: o.chord_name.map(str::to_string),
		dim_name: o.dim_name.map(str::to_string),
		fifths: Some(fifths),
	}
}

const MIXOLYDIAN: &str = "1 2 3 4 5 6 b7";
const IONIAN: &str = "1 2 3 4 5 6 7";
const AEOLIAN: &str = "1 2 b3 4 5 b6 b7";

fn s(label: &str, key: &str, formula: &str) -> ScaleDef {
	scale(label, key, formula, ScaleOpts::default())
}

fn sr(label: &str, key: &str, formula: &str, reference: &'static str) -> ScaleDef {
	scale(label, key, formula, ScaleOpts { reference: Some(reference), ..Default::default() })
}

fn sp(label: &str, key: &str, formula: &str, parent: &'static str) -> ScaleDef {
	scale(label, key, formula, ScaleOpts { parent: Some(parent), ..Default::default() })
}

static SCALES: LazyLock<Vec<(&'static str, ScaleDef)>> = LazyLock::new(|| {
	vec![
		("off", def("Off", "", None, None, 0, false)),
		("major", def("Major", "major", Some(&MAJOR), Some("major"), 0, false)),
		("minor", def("Natural minor", "minor", Some(&NAT_MINOR), Some("minor"), -3, true)),
		("harmonic", def("Harmonic minor", "harmonic minor", Some(&[0, 2, -3, -1, 1, -4, 5]), Some("minor"), -3, true)),
		("melodic", def("Melodic minor", "melodic minor", Some(&[0, 2, -3, -1, 1, 3, 5]), Some("minor"), -3, true)),
		("dorian", def("Dorian", "dorian", Some(&[0, 2, -3, -1, 1, 3, -2]), Some("minor"), -2, false)),
		("phrygian", def("Phrygian", "phrygian", Some(&[0, -5, -3, -1, 1, -4, -2]), Some("minor"), -4, false)),
		("lydian", def("Lydian", "lydian", Some(&[0, 2, 4, 6, 1, 3, 5]), Some("major"), 1, false)),
		("mixolydian", def("Mixolydian", "mixolydian", Some(&[0, 2, 4, -1, 1, 3, -2]), Some("major"), -1, false)),
		("locrian", def("Locrian", "locrian", Some(&[0, -5, -3, -1, -6, -4, -2]), Some("minor"), -5, false)),
		("majpent", def("Major pentatonic", "major pentatonic", Some(&[0, 2, 4, 1, 3]), Some("major"), 0, false)),
		("minpent", def("Minor pentatonic", "minor pentatonic", Some(&[0, -3, -1, 1, -2]), Some("minor"), -3, true)),
		("blues", def("Minor blues", "blues", Some(&[0, -3, -1, -6, 1, -2]), Some("minor"), -3, true)),
		("whole", def("Whole tone", "whole tone", Some(&[0, 2, 4, 6, 8, 10]), None, 0, false)),
		("dimhw", def("Diminished (half-whole)", "half-whole diminished", Some(&[0, -5, -3, 4, 6, 1, 3, -2]), None, 0, false)),
		("dimwh", def("Diminished (whole-half)", "whole-half diminished", Some(&[0, 2, -3, -1, -6, -4, 3, 5]), None, 0, false)),
		// modes of major: aliases
		("ionian", def("Ionian (major)", "ionian", Some(&MAJOR), Some("major"), 0, false)),
		("aeolian", def("Aeolian (natural minor)", "aeolian", Some(&NAT_MINOR), Some("minor"), -3, true)),
		// melodic minor modes
		("dorianb2", s("Dorian ♭2 (Phrygian ♮6)", "dorian ♭2", "1 b2 b3 4 5 6 b7")),
		("lydaug", s("Lydian augmented", "lydian augmented", "1 2 3 #4 #5 6 7")),
		("lyddom", s("Lydian dominant", "lydian dominant", "1 2 3 #4 5 6 b7")),
		("mixob6", s("Mixolydian ♭6", "mixolydian ♭6", "1 2 3 4 5 b6 b7")),
		("locrian2", s("Locrian ♮2", "locrian ♮2", "1 2 b3 4 b5 b6 b7")),
		("altered", sr("Altered (super-Locrian)", "altered", "1 b2 b3 b4 b5 b6 b7", "major")),
		// harmonic minor modes
		("locrian6", s("Locrian ♮6", "locrian ♮6", "1 b2 b3 4 b5 6 b7")),
		("ionian5", s("Ionian ♯5", "ionian ♯5", "1 2 3 4 #5 6 7")),
		("dorian4", s("Dorian ♯4 (Ukrainian dorian)", "dorian ♯4", "1 2 b3 #4 5 6 b7")),
		("phrygdom", s("Phrygian dominant", "phrygian dominant", "1 b2 3 4 5 b6 b7")),
		("lydian2", s("Lydian ♯2", "lydian ♯2", "1 #2 3 #4 5 6 7")),
		("ultralocrian", sr("Ultralocrian", "ultralocrian", "1 b2 b3 b4 b5 b6 bb7", "minor")),
		// harmonic major and its modes
		("harmmajor", s("Harmonic major", "harmonic major", "1 2 3 4 5 b6 7")),
		("dorianb5", s("Dorian ♭5", "dorian ♭5", "1 2 b3 4 b5 6 b7")),
		("phrygianb4", sr("Phrygian ♭4", "phrygian ♭4", "1 b2 b3 b4 5 b6 b7", "minor")),
		("lydianb3", s("Lydian ♭3", "lydian ♭3", "1 2 b3 #4 5 6 7")),
		("mixob2", s("Mixolydian ♭2", "mixolydian ♭2", "1 b2 3 4 5 6 b7")),
		("lydaug2", s("Lydian augmented ♯2", "lydian augmented ♯2", "1 #2 3 #4 #5 6 7")),
		("locrianbb7", s("Locrian 𝄫7", "locrian 𝄫7", "1 b2 b3 4 b5 b6 bb7")),
		// double harmonic family
		("dblharm", s("Double harmonic (Byzantine, Arabic)", "double harmonic", "1 b2 3 4 5 b6 7")),
		("hungmin", s("Hungarian minor", "Hungarian minor", "1 2 b3 #4 5 b6 7")),
		("hungmaj", s("Hungarian major", "Hungarian major", "1 #2 3 #4 5 6 b7")),
		("neapmaj", s("Neapolitan major", "Neapolitan major", "1 b2 b3 4 5 6 7")),
		("neapmin", s("Neapolitan minor", "Neapolitan minor", "1 b2 b3 4 5 b6 7")),
		("persian", s("Persian", "Persian", "1 b2 3 4 b5 b6 7")),
		("enigmatic", s("Enigmatic", "enigmatic", "1 b2 3 #4 #5 #6 7")),
		// bebop: eight notes, chords numbered by the parent mode
		("bebopdom", sp("Dominant bebop", "dominant bebop", "1 2 3 4 5 6 b7 7", MIXOLYDIAN)),
		("bebopmaj", sp("Major bebop", "major bebop", "1 2 3 4 5 #5 6 7", IONIAN)),
		(
			"bebopdor",
			scale(
				"Dorian bebop",
				"dorian bebop",
				"1 2 b3 3 4 5 6 b7",
				ScaleOpts { reference: Some("minor"), parent: Some("1 2 b3 4 5 6 b7"), ..Default::default() },
			),
		),
		(
			"bebopmel",
			scale(
				"Melodic minor bebop",
				"melodic minor bebop",
				"1 2 b3 4 5 #5 6 7",
				ScaleOpts { reference: Some("minor"), raise: true, ..Default::default() },
			),
		),
		(
			"bebophar",
			scale(
				"Harmonic minor bebop",
				"harmonic minor bebop",
				"1 2 b3 4 5 b6 b7 7",
				ScaleOpts { reference: Some("minor"), raise: true, ..Default::default() },
			),
		),
		// Barry Harris: alternate tones belong to the sixth (or seventh) chord and to a diminished seventh
		(
			"bh6dim",
			scale(
				"Major 6th diminished",
				"major 6th diminished",
				"1 2 3 4 5 b6 6 7",
				ScaleOpts {
					parent: Some(IONIAN),
					chord: Some("1 3 5 6"),
					chord_name: Some("6"),
					dim_name: Some("°7"),
					..Default::default()
				},
			),
		),
		(
			"bhm6dim",
			scale(
				"Minor 6th diminished",
				"minor 6th diminished",
				"1 2 b3 4 5 b6 6 7",
				ScaleOpts {
					reference: Some("minor"),
					raise: true,
					chord: Some("1 b3 5 6"),
					chord_name: Some("m6"),
					dim_name: Some("°7"),
					..Default::default()
				},
			),
		),
		(
			"bh7dim",
			scale(
				"Dominant 7th diminished",
				"dominant 7th diminished",
				"1 2 3 4 5 b6 b7 7",
				ScaleOpts {
					parent: Some(MIXOLYDIAN),
					chord: Some("1 3 5 b7"),
					chord_name: Some("7"),
					dim_name: Some("°7"),
					..Default::default()
				},
			),
		),
		(
			"bh7b5dim",
			scale(
				"Dominant 7♭5 diminished",
				"dominant 7♭5 diminished",
				"1 2 3 4 b5 b6 b7 7",
				ScaleOpts {
					parent: Some(MIXOLYDIAN),
					chord: Some("1 3 b5 b7"),
					chord_name: Some("7♭5"),
					dim_name: Some("°7"),
					..Default::default()
				},
			),
		),
		// blues and pentatonics
		(
			"majblues",
			scale(
				"Major blues",
				"major blues",
				"1 2 b3 3 5 6",
				ScaleOpts { reference: Some("major"), parent: Some(IONIAN), ..Default::default() },
			),
		),
		(
			"combblues",
			scale(
				"Combined blues (major + minor)",
				"combined blues",
				"1 2 b3 3 4 b5 5 6 b7",
				ScaleOpts { reference: Some("major"), parent: Some(MIXOLYDIAN), ..Default::default() },
			),
		),
		("egyptian", sp("Egyptian (suspended pentatonic)", "Egyptian", "1 2 4 5 b7", MIXOLYDIAN)),
		("mangong", sp("Man gong", "man gong", "1 b3 4 b6 b7", AEOLIAN)),
		// Japanese and world
		("yo", sp("Yo (Ritusen)", "yo", "1 2 4 5 6", IONIAN)),
		("insen", sp("In-sen", "in-sen", "1 b2 4 5 b7", "1 b2 b3 4 5 b6 b7")),
		("hirajoshi", sp("Hirajoshi", "hirajoshi", "1 2 b3 5 b6", AEOLIAN)),
		("iwato", sp("Iwato", "iwato", "1 b2 4 b5 b7", "1 b2 b3 4 b5 b6 b7")),
		("kumoi", sp("Kumoi", "kumoi", "1 2 b3 5 6", "1 2 b3 4 5 6 b7")),
		("pelog", sp("Pelog (5-note 12-TET approximation)", "pelog", "1 b2 b3 5 b6", "1 b2 b3 4 5 b6 b7")),
		// symmetric
		(
			"augmented",
			scale(
				"Augmented (hexatonic)",
				"augmented",
				"1 b3 3 5 #5 7",
				ScaleOpts { reference: Some("major"), parent: Some(IONIAN), ..Default::default() },
			),
		),
		("tritone", sp("Tritone", "tritone", "1 b2 3 b5 5 b7", MIXOLYDIAN)),
		(
			"chromatic",
			scale(
				"Chromatic",
				"chromatic",
				"1 b2 2 b3 3 4 #4 5 b6 6 b7 7",
				ScaleOpts { reference: Some("major"), parent: Some(IONIAN), ..Default::default() },
			),
		),
		// others
		(
			"spanish8",
			scale(
				"Spanish 8-tone",
				"Spanish 8-tone",
				"1 b2 b3 3 4 5 b6 b7",
				ScaleOpts { reference: Some("major"), parent: Some("1 b2 3 4 5 b6 b7"), ..Default::default() },
			),
		),
		("prometheus", sp("Prometheus", "Prometheus", "1 2 3 #4 6 b7", "1 2 3 #4 5 6 b7")),
		("romanian", s("Romanian minor (= Dorian ♯4)", "Romanian minor", "1 2 b3 #4 5 6 b7")),
		("gypsy", s("Hungarian gypsy", "Hungarian gypsy", "1 2 b3 #4 5 b6 b7")),
		("flamenco", s("Flamenco (= Phrygian dominant)", "flamenco", "1 b2 3 4 5 b6 b7")),
	]
});

/// Every scale by id, in order. The first sixteen are the app's original
/// ones (unchanged spellings).
pub fn scales() -> &'static [(&'static str, ScaleDef)] {
	&SCALES
}

/// The scale `id`.
pub fn scale_def(id: &str) -> Option<&'static ScaleDef> {
	SCALES.iter().find(|(k, _)| *k == id).map(|(_, s)| s)
}

/// The scale picker's sections, in order (a scale may appear in more than one).
pub const SCALE_GROUPS: [(&str, &[&str]); 11] = [
	("Common", &["major", "minor", "dorian", "mixolydian", "blues", "majpent", "minpent"]),
	("Modes of major", &["ionian", "dorian", "phrygian", "lydian", "mixolydian", "aeolian", "locrian"]),
	("Melodic minor", &["melodic", "dorianb2", "lydaug", "lyddom", "mixob6", "locrian2", "altered"]),
	("Harmonic minor", &["harmonic", "locrian6", "ionian5", "dorian4", "phrygdom", "lydian2", "ultralocrian"]),
	("Harmonic major", &["harmmajor", "dorianb5", "phrygianb4", "lydianb3", "mixob2", "lydaug2", "locrianbb7"]),
	("Bebop", &["bebopdom", "bebopmaj", "bebopdor", "bebopmel", "bebophar"]),
	("Barry Harris", &["bh6dim", "bhm6dim", "bh7dim", "bh7b5dim"]),
	("Blues & pentatonic", &["majblues", "blues", "combblues", "majpent", "minpent", "egyptian", "mangong"]),
	("Japanese & world", &["yo", "insen", "hirajoshi", "iwato", "kumoi", "pelog"]),
	("Symmetric", &["whole", "dimhw", "dimwh", "augmented", "tritone", "chromatic"]),
	(
		"Exotic",
		&[
			"dblharm",
			"hungmin",
			"hungmaj",
			"neapmaj",
			"neapmin",
			"persian",
			"enigmatic",
			"spanish8",
			"prometheus",
			"romanian",
			"gypsy",
			"flamenco",
		],
	),
];

/// Every scale id once, 'off' first.
pub fn scale_order() -> Vec<&'static str> {
	SCALES.iter().map(|(k, _)| *k).collect()
}

/// The degree formula of a scale: "1 2 ♭3 4 5 ♭6 ♮7". Natural 6 and 7 get ♮ in scales
/// with a minor third.
pub fn scale_formula(id: &str) -> String {
	let Some(f) = scale_def(id).and_then(|s| s.fifths.as_ref()) else { return String::new() };
	let minor = f.contains(&-3);
	let deg_of = |x: i32| (x * 4).rem_euclid(7);
	let degs: Vec<i32> = f.iter().map(|&x| deg_of(x)).collect();
	f.iter()
		.map(|&x| {
			// the degree: the letter step above the tonic (line of fifths: 4 per step mod 7)
			let deg = deg_of(x);
			let acc = (x - DEGREE_FIFTHS[deg as usize]) / 7;
			let sign = if acc == 0 {
				if (minor && (deg == 5 || deg == 6)) || degs.iter().filter(|&&d| d == deg).count() > 1 {
					"♮".to_string()
				} else {
					String::new()
				}
			} else if acc > 0 {
				"♯".repeat(acc as usize)
			} else if acc == -2 {
				"𝄫".to_string()
			} else {
				"♭".repeat((-acc) as usize)
			};
			format!("{sign}{}", deg + 1)
		})
		.collect::<Vec<_>>()
		.join(" ")
}

/// The tonic spelling with the smaller key signature (Bb major, not A# major); flats on a tie.
pub fn spell_tonic(pc: i32, scale_type: &str) -> i32 {
	let sig = scale_def(scale_type).map_or(0, |s| s.sig);
	let t0 = (pc * 7).rem_euclid(12);
	let mut cands = [t0, t0 - 12];
	cands.sort_by(|a, b| {
		let c = (a + sig).abs() - (b + sig).abs();
		if c != 0 { c.cmp(&0) } else { ((a + sig) - (b + sig)).cmp(&0) }
	});
	cands[0]
}

#[derive(Clone, Debug, PartialEq)]
pub struct MusicKey {
	pub pc: i32,
	pub tonic: i32,
	/// the scale's id
	pub scale_type: String,
	pub name: String,
	/// 'major' | 'minor' | None
	pub reference: Option<&'static str>,
	pub raise: bool,
	pub tpcs: BTreeSet<i32>,
	pub pcs: BTreeSet<i32>,
	pub pool: BTreeSet<i32>,
	pub degree_fifths: Vec<i32>,
	pub degree_pcs: Vec<i32>,
	/// Barry Harris scales: the tones of the sixth/seventh chord (the rest is the diminished chord).
	pub chord_tpcs: Option<BTreeSet<i32>>,
}

pub fn make_key(pc: i32, scale_type: &str) -> Option<MusicKey> {
	let sc = scale_def(scale_type)?;
	let fifths = sc.fifths.as_ref()?;
	let tonic = spell_tonic(pc, scale_type);
	// the minor family reads against natural minor with the raised 6th and 7th also diatonic; modes
	// read against their own degrees
	let degree_fifths: Vec<i32> = if sc.raise {
		NAT_MINOR.to_vec()
	} else if fifths.len() == 7 {
		fifths.clone()
	} else {
		sc.parent.clone().unwrap_or_else(|| if sc.reference == Some("minor") { NAT_MINOR.to_vec() } else { MAJOR.to_vec() })
	};
	let degree_pcs: Vec<i32> = degree_fifths.iter().map(|f| pc_of(tonic + f)).collect();
	let mut pool: BTreeSet<i32> = degree_pcs.iter().copied().collect();
	if sc.raise {
		pool.insert(pc_of(tonic + 5));
		pool.insert(pc_of(tonic + 3));
	}
	for f in fifths {
		pool.insert(pc_of(tonic + f));
	}
	Some(MusicKey {
		pc: pc.rem_euclid(12),
		scale_type: scale_type.into(),
		tonic,
		reference: sc.reference,
		raise: sc.raise,
		tpcs: fifths.iter().map(|f| tonic + f).collect(),
		pcs: fifths.iter().map(|f| pc_of(tonic + f)).collect(),
		degree_fifths,
		degree_pcs,
		pool,
		name: format!("{} {}", tpc_name(tonic), sc.key),
		chord_tpcs: sc.chord_tones.as_ref().map(|c| c.iter().map(|f| tonic + f).collect()),
	})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyRelation {
	None,
	Root,
	InScale,
	RootEnharmonic,
	Enharmonic,
	Out,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BarryHarrisRole {
	Chord,
	Dim,
}

/// In a Barry Harris scale: does this spelled note belong to the chord or to the diminished chord?
pub fn barry_harris_role(key: Option<&MusicKey>, tpc: i32) -> Option<BarryHarrisRole> {
	let key = key?;
	let chord = key.chord_tpcs.as_ref()?;
	if !key.tpcs.contains(&tpc) {
		return None;
	}
	Some(if chord.contains(&tpc) { BarryHarrisRole::Chord } else { BarryHarrisRole::Dim })
}

/// "C6 (C E G A) + B°7 (B D F A♭)" for a Barry Harris scale, else None.
pub fn barry_harris_text(key: Option<&MusicKey>) -> Option<String> {
	let key = key?;
	let ct = key.chord_tpcs.as_ref()?;
	let sc = scale_def(&key.scale_type)?;
	let all: Vec<i32> = sc.fifths.as_ref()?.iter().map(|f| key.tonic + f).collect();
	let chord: Vec<i32> = all.iter().copied().filter(|t| ct.contains(t)).collect();
	let dim: Vec<i32> = all.iter().copied().filter(|t| !ct.contains(t)).collect();
	// the diminished chord, named from its tone a half step below the tonic (the leading tone)
	let lead = dim.iter().copied().find(|&t| (pc_of(t) - pc_of(key.tonic)).rem_euclid(12) == 11).or_else(|| dim.first().copied())?;
	let mut dim_order: Vec<i32> = std::iter::once(lead).chain(dim.iter().copied().filter(|&t| t != lead)).collect();
	dim_order.sort_by_key(|&t| (pc_of(t) - pc_of(lead)).rem_euclid(12));
	let names = |l: &[i32]| l.iter().map(|&t| tpc_name(t)).collect::<Vec<_>>().join(" ");
	Some(format!(
		"{}{} ({}) + {}{} ({})",
		tpc_name(key.tonic),
		sc.chord_name.as_deref().unwrap_or(""),
		names(&chord),
		tpc_name(lead),
		sc.dim_name.as_deref().unwrap_or(""),
		names(&dim_order)
	))
}

pub fn key_relation(key: Option<&MusicKey>, tpc: i32) -> KeyRelation {
	let Some(key) = key else { return KeyRelation::None };
	if tpc == key.tonic {
		return KeyRelation::Root;
	}
	if key.tpcs.contains(&tpc) {
		return KeyRelation::InScale;
	}
	if pc_of(tpc) == pc_of(key.tonic) {
		return KeyRelation::RootEnharmonic;
	}
	if key.pcs.contains(&pc_of(tpc)) {
		return KeyRelation::Enharmonic;
	}
	KeyRelation::Out
}

fn solfege_of(d: i32) -> Option<&'static str> {
	Some(match d {
		0 => "do",
		1 => "sol",
		2 => "re",
		3 => "la",
		4 => "mi",
		5 => "ti",
		-1 => "fa",
		-2 => "te",
		-3 => "me",
		-4 => "le",
		-5 => "ra",
		6 => "fi",
		7 => "di",
		8 => "si",
		9 => "ri",
		10 => "li",
		-6 => "se",
		_ => return None,
	})
}

pub fn degree_label(key: &MusicKey, tpc: i32) -> String {
	let d = tpc - key.tonic;
	let deg = (d * 4).rem_euclid(7) + 1;
	let acc = (d - MAJOR[(deg - 1) as usize]) / 7;
	format!("{}{deg}", accidental_text(acc, false))
}

pub fn solfege(key: &MusicKey, tpc: i32) -> String {
	solfege_of(tpc - key.tonic).map_or_else(|| degree_label(key, tpc), str::to_string)
}

/// A scale degree (1..7) and its accidental.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScaleDegree {
	pub deg: i32,
	pub acc: i32,
}

/// The scale degree (1..7) and its accidental of a spelled note in a key, by letter step above the
/// tonic: ♭3 and 3 are both degree 3.
pub fn scale_degree(key: &MusicKey, tpc: i32) -> ScaleDegree {
	let d = tpc - key.tonic;
	let deg = (d * 4).rem_euclid(7) + 1;
	ScaleDegree { deg, acc: (d - MAJOR[(deg - 1) as usize]) / 7 }
}

/// Tonal function families: tonic, subdominant, dominant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TonalFunction {
	Tonic,
	Subdominant,
	Dominant,
}

impl TonalFunction {
	pub fn name(self) -> &'static str {
		match self {
			TonalFunction::Tonic => "tonic",
			TonalFunction::Subdominant => "subdominant",
			TonalFunction::Dominant => "dominant",
		}
	}

	/// Its name as a label starts ("Tonic").
	pub fn title(self) -> &'static str {
		match self {
			TonalFunction::Tonic => "Tonic",
			TonalFunction::Subdominant => "Subdominant",
			TonalFunction::Dominant => "Dominant",
		}
	}

	/// Its letter: T, S, D.
	pub fn letter(self) -> &'static str {
		match self {
			TonalFunction::Tonic => "T",
			TonalFunction::Subdominant => "S",
			TonalFunction::Dominant => "D",
		}
	}
}

/// How a chord outside the key's scale relates to the key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChordTag {
	/// From the parallel minor (in major) or major (in minor).
	Borrowed,
	/// The dominant or leading-tone chord of a degree.
	Secondary,
	Chromatic,
}

/// The function of a scale degree: 1 3 6 tonic, 2 4 subdominant, 5 7 dominant. The seventh is the
/// one degree whose accidental matters: a lowered seventh (mixolydian, dorian, natural minor) has no
/// leading-tone pull and ♭VII is a subdominant chord, so it joins the subdominant family; the
/// natural or raised seventh (major, harmonic minor) is the leading tone, dominant.
pub fn function_of_degree(deg: i32, acc: i32) -> TonalFunction {
	if deg == 7 {
		return if acc < 0 { TonalFunction::Subdominant } else { TonalFunction::Dominant };
	}
	match deg {
		1 | 3 | 6 => TonalFunction::Tonic,
		2 | 4 => TonalFunction::Subdominant,
		_ => TonalFunction::Dominant,
	}
}

/// The function of a spelled scale note, None for notes outside the scale.
pub fn tonal_function(key: Option<&MusicKey>, tpc: i32) -> Option<TonalFunction> {
	let key = key?;
	if !key.tpcs.contains(&tpc) {
		return None;
	}
	let d = scale_degree(key, tpc);
	Some(function_of_degree(d.deg, d.acc))
}

/// A tone's place in a recognised chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ChordRole {
	Root,
	Third,
	Fifth,
	Seventh,
	Extension,
}

/// The role of a pitch class in a chord: root, third (a sus chord's 2 or 4 stands in for it),
/// fifth (perfect, diminished or augmented), seventh (major, minor or diminished), or an extension
/// (9, 11, 13, ♯11, ♭13, an added sixth). None when the pitch class is not in the chord.
pub fn chord_role(chord: &Harmony, pc: i32) -> Option<ChordRole> {
	if chord.kind != HarmonyKind::Chord {
		return None;
	}
	let root = chord.root?;
	let t = CHORD_TYPES.iter().find(|t| Some(t.id) == chord.chord_type.as_deref())?;
	let semi = (pc - pc_of(root)).rem_euclid(12);
	let tone = t.req.iter().chain(t.opt.iter()).copied().find(|t| t.0 == semi)?;
	if semi == 0 {
		return Some(ChordRole::Root);
	}
	if tone == M3 || tone == MI3 {
		return Some(ChordRole::Third);
	}
	if t.cls == ChordClass::Sus && (tone == P4 || tone == MA2) {
		return Some(ChordRole::Third);
	}
	if tone == P5 || tone == D5 || tone == A5 {
		return Some(ChordRole::Fifth);
	}
	if tone == MI7 || tone == MA7 || tone == D7 {
		return Some(ChordRole::Seventh);
	}
	Some(ChordRole::Extension)
}

// ---------------------------------------------------------------------------------------------
// chord types: tones as (semitones, fifths: the usual spelling) above the root

pub type Tone = (i32, i32);
const R: Tone = (0, 0);
const MI2: Tone = (1, -5);
const MA2: Tone = (2, 2);
const MI3: Tone = (3, -3);
const A2: Tone = (3, 9);
const M3: Tone = (4, 4);
const P4: Tone = (5, -1);
const A4: Tone = (6, 6);
const D5: Tone = (6, -6);
const P5: Tone = (7, 1);
const A5: Tone = (8, 8);
const MI6: Tone = (8, -4);
const MA6: Tone = (9, 3);
const D7: Tone = (9, -9);
const MI7: Tone = (10, -2);
const MA7: Tone = (11, 5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChordClass {
	Triad,
	Sus,
	Seventh,
	Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RomanStyle {
	pub upper: bool,
	pub maj: bool,
	pub mark: &'static str,
	pub suffix: &'static str,
}

const fn rs(upper: bool, mark: &'static str, maj: bool, suffix: &'static str) -> RomanStyle {
	RomanStyle { upper, maj, mark, suffix }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChordType {
	pub id: &'static str,
	pub sym: &'static str,
	pub cost: f64,
	pub cls: ChordClass,
	pub req: &'static [Tone],
	pub opt: &'static [Tone],
	pub roman: RomanStyle,
}

impl ChordType {
	pub fn symmetric(&self) -> bool {
		self.id == "dim7" || self.id == "aug"
	}
}

const fn ct(
	id: &'static str,
	sym: &'static str,
	cost: f64,
	cls: ChordClass,
	req: &'static [Tone],
	opt: &'static [Tone],
	roman: RomanStyle,
) -> ChordType {
	ChordType { id, sym, cost, cls, req, opt, roman }
}

use ChordClass::{Other, Seventh as Sev, Sus, Triad};

pub const CHORD_TYPES: [ChordType; 33] = [
	ct("maj", "", 0.0, Triad, &[R, M3, P5], &[], rs(true, "", false, "")),
	ct("min", "m", 0.0, Triad, &[R, MI3, P5], &[], rs(false, "", false, "")),
	ct("dim", "dim", 0.3, Triad, &[R, MI3, D5], &[], rs(false, "°", false, "")),
	ct("aug", "aug", 0.45, Triad, &[R, M3, A5], &[], rs(true, "+", false, "")),
	ct("sus4", "sus4", 0.8, Sus, &[R, P4, P5], &[], rs(true, "", false, "sus4")),
	ct("sus2", "sus2", 0.9, Sus, &[R, MA2, P5], &[], rs(true, "", false, "sus2")),
	ct("7", "7", 1.0, Sev, &[R, M3, MI7], &[P5], rs(true, "", false, "")),
	ct("maj7", "maj7", 1.1, Sev, &[R, M3, MA7], &[P5], rs(true, "", true, "")),
	ct("m7", "m7", 1.0, Sev, &[R, MI3, MI7], &[P5], rs(false, "", false, "")),
	ct("m7b5", "m7♭5", 1.15, Sev, &[R, MI3, D5, MI7], &[], rs(false, "ø", false, "")),
	ct("dim7", "dim7", 1.1, Sev, &[R, MI3, D5, D7], &[], rs(false, "°", false, "")),
	ct("mmaj7", "m(maj7)", 1.6, Sev, &[R, MI3, MA7], &[P5], rs(false, "", true, "")),
	ct("aug7", "7♯5", 1.5, Sev, &[R, M3, A5, MI7], &[], rs(true, "+", false, "")),
	ct("augmaj7", "maj7♯5", 1.8, Sev, &[R, M3, A5, MA7], &[], rs(true, "+", true, "")),
	ct("7b5", "7♭5", 1.7, Other, &[R, M3, D5, MI7], &[], rs(true, "", false, "7♭5")),
	ct("7sus4", "7sus4", 1.4, Other, &[R, P4, MI7], &[P5], rs(true, "", false, "7sus4")),
	ct("6", "6", 1.5, Other, &[R, M3, MA6], &[P5], rs(true, "", false, "add6")),
	ct("m6", "m6", 1.6, Other, &[R, MI3, MA6], &[P5], rs(false, "", false, "add6")),
	ct("add9", "add9", 1.6, Other, &[R, MA2, M3], &[P5], rs(true, "", false, "add9")),
	ct("madd9", "m(add9)", 1.8, Other, &[R, MA2, MI3], &[P5], rs(false, "", false, "add9")),
	ct("69", "6/9", 2.0, Other, &[R, MA2, M3, MA6], &[P5], rs(true, "", false, "6/9")),
	ct("9", "9", 1.6, Other, &[R, MA2, M3, MI7], &[P5], rs(true, "", false, "9")),
	ct("maj9", "maj9", 1.7, Other, &[R, MA2, M3, MA7], &[P5], rs(true, "", false, "maj9")),
	ct("m9", "m9", 1.7, Other, &[R, MA2, MI3, MI7], &[P5], rs(false, "", false, "9")),
	ct("7b9", "7♭9", 1.8, Other, &[R, MI2, M3, MI7], &[P5], rs(true, "", false, "7♭9")),
	ct("7#9", "7♯9", 1.8, Other, &[R, A2, M3, MI7], &[P5], rs(true, "", false, "7♯9")),
	ct("7#11", "7♯11", 2.0, Other, &[R, M3, A4, MI7], &[P5, MA2], rs(true, "", false, "7♯11")),
	ct("7b13", "7♭13", 2.1, Other, &[R, M3, P5, MI6, MI7], &[], rs(true, "", false, "7♭13")),
	ct("11", "11", 2.2, Other, &[R, P4, MI7], &[MA2, M3, P5], rs(true, "", false, "11")),
	ct("m11", "m11", 2.2, Other, &[R, MI3, P4, MI7], &[MA2, P5], rs(false, "", false, "11")),
	ct("13", "13", 2.0, Other, &[R, M3, MA6, MI7], &[P5, MA2], rs(true, "", false, "13")),
	ct("maj13", "maj13", 2.3, Other, &[R, M3, MA6, MA7], &[P5, MA2], rs(true, "", false, "maj13")),
	ct("m13", "m13", 2.4, Other, &[R, MI3, MA6, MI7], &[P5, MA2], rs(false, "", false, "13")),
];

const DOMINANT_TYPES: [&str; 7] = ["maj", "7", "9", "7b9", "7#9", "7b13", "13"];
const LEADING_TYPES: [&str; 3] = ["dim", "dim7", "m7b5"];
const INVERSION_TEXT: [&str; 4] = ["root position", "first inversion", "second inversion", "third inversion"];

// ---------------------------------------------------------------------------------------------
// intervals (two notes)

fn interval(d: i32) -> Option<(&'static str, &'static str)> {
	Some(match d {
		0 => ("P1", "unison"),
		1 => ("P5", "perfect fifth"),
		-1 => ("P4", "perfect fourth"),
		2 => ("M2", "major second"),
		-2 => ("m7", "minor seventh"),
		3 => ("M6", "major sixth"),
		-3 => ("m3", "minor third"),
		4 => ("M3", "major third"),
		-4 => ("m6", "minor sixth"),
		5 => ("M7", "major seventh"),
		-5 => ("m2", "minor second"),
		6 => ("A4", "tritone (augmented fourth)"),
		-6 => ("d5", "tritone (diminished fifth)"),
		7 => ("A1", "augmented unison"),
		-7 => ("d8", "diminished octave"),
		8 => ("A5", "augmented fifth"),
		-8 => ("d4", "diminished fourth"),
		9 => ("A2", "augmented second"),
		-9 => ("d7", "diminished seventh"),
		10 => ("A6", "augmented sixth"),
		-10 => ("d3", "diminished third"),
		11 => ("A3", "augmented third"),
		-11 => ("d6", "diminished sixth"),
		_ => return None,
	})
}

const INTERVALS12: [i32; 12] = [1, -5, 2, -3, 4, -1, 6, 1, -4, 3, -2, 5];

// ---------------------------------------------------------------------------------------------
// results

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HarmonyKind {
	Note,
	Interval,
	Chord,
	Cluster,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Roman {
	pub acc: i32,
	pub numeral: String,
	pub mark: String,
	pub maj: bool,
	pub figs: Vec<String>,
	pub suffix: String,
	pub applied: Option<String>,
	pub special: Option<String>,
}

impl Roman {
	pub fn text(&self) -> String {
		if let Some(s) = &self.special {
			return s.clone();
		}
		format!(
			"{}{}{}{}{}{}{}",
			accidental_text(self.acc, false),
			self.numeral,
			self.mark,
			if self.maj { "maj" } else { "" },
			self.figs.join("/"),
			self.suffix,
			self.applied.as_ref().map_or(String::new(), |a| format!("/{a}"))
		)
	}

	fn special(s: &str) -> Self {
		Self { special: Some(s.into()), ..Default::default() }
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Harmony {
	pub kind: HarmonyKind,
	pub name: String,
	pub long: String,
	pub notes: Vec<String>,
	// note
	pub degree: Option<String>,
	pub solfege_name: Option<String>,
	// interval
	pub interval: Option<String>,
	// chord
	pub root: Option<i32>,
	pub bass: Option<i32>,
	/// The chord type's id.
	pub chord_type: Option<String>,
	pub inversion: i32,
	pub pcs: Vec<i32>,
	pub alt: Option<String>,
	pub roman: Option<Roman>,
	pub func: Option<TonalFunction>,
	pub func_label: Option<String>,
	pub tag: Option<ChordTag>,
}

impl Harmony {
	fn new(kind: HarmonyKind, name: String, notes: Vec<String>) -> Self {
		Self {
			kind,
			name,
			long: String::new(),
			notes,
			degree: None,
			solfege_name: None,
			interval: None,
			root: None,
			bass: None,
			chord_type: None,
			inversion: 0,
			pcs: Vec::new(),
			alt: None,
			roman: None,
			func: None,
			func_label: None,
			tag: None,
		}
	}
}

// ---------------------------------------------------------------------------------------------
// analysis

/// The notes held, as analyze reads them: lowest first (by MIDI note, else in the order given).
struct Held {
	sorted: Vec<SNote>,
	bass: SNote,
	/// one spelling per pitch class: the bass's, else the lowest (in the order first met)
	by_pc: Vec<(i32, i32)>,
	/// their pitch classes, in that order
	pcs: Vec<i32>,
	/// every spelling held
	spelled: BTreeSet<i32>,
	/// their names, each once, lowest first
	note_names: Vec<String>,
}

impl Held {
	fn new(input: &[SNote]) -> Option<Held> {
		let mut indexed: Vec<(SNote, i32)> = input.iter().enumerate().map(|(i, n)| (*n, i as i32)).collect();
		indexed.sort_by_key(|(n, i)| n.midi.unwrap_or(*i));
		let sorted: Vec<SNote> = indexed.iter().map(|e| e.0).collect();
		let bass = *sorted.first()?;
		let mut by_pc: Vec<(i32, i32)> = Vec::new();
		for n in &sorted {
			if !by_pc.iter().any(|(pc, _)| *pc == pc_of(n.tpc)) {
				by_pc.push((pc_of(n.tpc), n.tpc));
			}
		}
		let mut note_names: Vec<String> = Vec::new();
		for n in &sorted {
			let s = tpc_name(n.tpc);
			if !note_names.contains(&s) {
				note_names.push(s);
			}
		}
		Some(Held {
			pcs: by_pc.iter().map(|(pc, _)| *pc).collect(),
			spelled: sorted.iter().map(|n| n.tpc).collect(),
			sorted,
			bass,
			by_pc,
			note_names,
		})
	}
}

/// One note (or one pitch class in octaves): its name, and its degree in the key.
fn note_of(h: Held, key: Option<&MusicKey>) -> Harmony {
	let mut r = Harmony::new(HarmonyKind::Note, tpc_name(h.bass.tpc), h.note_names);
	r.degree = key.map(|k| degree_label(k, h.bass.tpc));
	r.solfege_name = key.map(|k| solfege(k, h.bass.tpc));
	r
}

/// Two pitch classes: the interval over the bass (a fifth names its power chord).
fn interval_of(h: Held) -> Option<Harmony> {
	let bass = h.bass;
	let hi = *h.sorted.iter().find(|n| pc_of(n.tpc) != pc_of(bass.tpc))?;
	let mut d = hi.tpc - bass.tpc;
	if interval(d).is_none() {
		d = INTERVALS12[(pc_of(hi.tpc) - pc_of(bass.tpc)).rem_euclid(12) as usize];
	}
	let iv = interval(d)?;
	let compound = matches!((bass.midi, hi.midi), (Some(b), Some(h)) if h - b > 12);
	let name = if iv.0 == "P5" { format!("{}5", tpc_name(bass.tpc)) } else { iv.0.to_string() };
	let mut r = Harmony::new(HarmonyKind::Interval, name, h.note_names);
	r.interval = Some(iv.0.into());
	r.long = format!("{}{}", iv.1, if compound { " (compound)" } else { "" });
	Some(r)
}

/// What reading the held notes as chord type t on a root costs (lower reads better), or None when
/// t cannot hold them. rel: each held pitch class's spelling by its semitones over the root.
fn chord_cost(h: &Held, t: &ChordType, root: (i32, i32), rel: &BTreeMap<i32, i32>, key: Option<&MusicKey>) -> Option<f64> {
	let (root_pc, root_tpc) = root;
	let tones: Vec<Tone> = t.req.iter().chain(t.opt.iter()).copied().collect();
	let semis: BTreeSet<i32> = tones.iter().map(|t| t.0).collect();
	if !rel.keys().all(|k| semis.contains(k)) || !t.req.iter().all(|r| rel.contains_key(&r.0)) {
		return None;
	}
	let mut cost = t.cost + 0.35 * t.opt.iter().filter(|o| !rel.contains_key(&o.0)).count() as f64;
	if pc_of(h.bass.tpc) != root_pc {
		cost += 1.0;
	}
	// a spelling other than the chord's own
	let spell_weight = if t.symmetric() { 1.2 } else { 0.12 };
	let misspelled = rel.iter().filter(|(s, tpc)| tones.iter().find(|t| t.0 == **s).is_some_and(|tone| *tpc - root_tpc != tone.1)).count();
	cost += spell_weight * misspelled as f64;
	if let Some(key) = key {
		// with a key, an added-sixth chord off the tonic reads better as a seventh chord in
		// inversion (F A C D in C: ii6/5); on the tonic it stays a sixth chord (C6)
		if (t.id == "6" || t.id == "m6") && root_pc != pc_of(key.tonic) {
			cost += 0.6;
		}
		if !key.pool.contains(&root_pc) {
			cost += 0.25;
		}
		cost += 0.08 * h.pcs.iter().filter(|pc| !key.pool.contains(pc)).count() as f64;
	}
	Some(cost)
}

/// The cheapest reading of the held notes as a chord: every held pitch class as a candidate root,
/// every chord type (the first of equal costs). (type, root tpc, root pc)
fn best_chord(h: &Held, key: Option<&MusicKey>) -> Option<(&'static ChordType, i32, i32)> {
	let mut best: Option<(f64, &'static ChordType, i32, i32)> = None;
	for &(root_pc, root_tpc) in &h.by_pc {
		let rel: BTreeMap<i32, i32> = h.by_pc.iter().map(|(pc, tpc)| ((pc - root_pc).rem_euclid(12), *tpc)).collect();
		for t in &CHORD_TYPES {
			let Some(cost) = chord_cost(h, t, (root_pc, root_tpc), &rel, key) else { continue };
			if best.is_none_or(|b| cost < b.0 - 1e-9) {
				best = Some((cost, t, root_tpc, root_pc));
			}
		}
	}
	best.map(|(_, t, tpc, pc)| (t, tpc, pc))
}

/// The inversion of a chord whose bass is bass_rel semitones over its root: 0 root position, 1..3,
/// -1 a bass that is no inversion (a triad or a seventh chord's other tones, or another class).
fn inversion_of(t: &ChordType, bass_rel: i32) -> i32 {
	match bass_rel {
		0 => 0,
		_ if t.cls != ChordClass::Triad && t.cls != ChordClass::Seventh => -1,
		3 | 4 => 1,
		6..=8 => 2,
		9.. => 3,
		_ => -1,
	}
}

pub fn analyze(input: &[SNote], key: Option<&MusicKey>) -> Option<Harmony> {
	let h = Held::new(input)?;
	match h.pcs.len() {
		1 => return Some(note_of(h, key)),
		2 => return interval_of(h),
		_ => {}
	}
	let Some((t, root_tpc, root_pc)) = best_chord(&h, key) else {
		let mut r = Harmony::new(HarmonyKind::Cluster, "?".into(), h.note_names);
		r.long = "no common chord".into();
		return Some(r);
	};
	let bass = h.bass;
	let bass_rel = (pc_of(bass.tpc) - root_pc).rem_euclid(12);
	let inversion = inversion_of(t, bass_rel);
	let slash = if bass_rel != 0 { format!("/{}", tpc_name(bass.tpc)) } else { String::new() };
	let mut chord = Harmony::new(HarmonyKind::Chord, format!("{}{}{slash}", tpc_name(root_tpc), t.sym), h.note_names);
	chord.root = Some(root_tpc);
	chord.bass = Some(bass.tpc);
	chord.chord_type = Some(t.id.into());
	chord.inversion = inversion;
	chord.long = if inversion >= 0 { INVERSION_TEXT[inversion as usize].to_string() } else { format!("over {}", tpc_name(bass.tpc)) };
	chord.pcs = h.pcs;
	chord.alt = if t.id == "m7b5" { Some(format!("{}ø7{slash}", tpc_name(root_tpc))) } else { None };
	if let Some(key) = key {
		harmonize(&mut chord, t, key, &h.spelled);
	}
	Some(chord)
}

fn figures_of(t: &ChordType, inversion: i32) -> Vec<String> {
	let v: &[&str] = match t.cls {
		ChordClass::Triad => match inversion {
			1 => &["6"],
			2 => &["6", "4"],
			_ => &[],
		},
		ChordClass::Seventh => match inversion {
			1 => &["6", "5"],
			2 => &["4", "3"],
			3 => &["4", "2"],
			_ => &["7"],
		},
		_ => &[],
	};
	v.iter().map(|s| s.to_string()).collect()
}

const NUMERALS: [&str; 7] = ["I", "II", "III", "IV", "V", "VI", "VII"];

fn degree_of(key: &MusicKey, tpc: i32) -> ScaleDegree {
	let df = &key.degree_fifths;
	let minor = key.reference == Some("minor");
	let fix = |d: i32| {
		let deg = (d * 4).rem_euclid(7) + 1;
		let mut acc = (d - df[(deg - 1) as usize]) / 7;
		if minor && key.raise && deg == 7 && acc == 1 {
			acc = 0; // leading tone: vii°, not #vii°
		}
		ScaleDegree { deg, acc }
	};
	let mut d = tpc - key.tonic;
	if d > 9 {
		d -= 12;
	}
	if d < -9 {
		d += 12;
	}
	let mut r = fix(d);
	if r.acc.abs() > 1 {
		d = ((pc_of(tpc) - pc_of(key.tonic)).rem_euclid(12) * 7).rem_euclid(12);
		if d > 6 {
			d -= 12;
		}
		r = fix(d);
	}
	r
}

fn degree_of_in(df: &[i32], key: &MusicKey, tpc: i32) -> ScaleDegree {
	let mut d = tpc - key.tonic;
	if d > 9 {
		d -= 12;
	}
	if d < -9 {
		d += 12;
	}
	let deg = (d * 4).rem_euclid(7) + 1;
	ScaleDegree { deg, acc: (d - df[(deg - 1) as usize]) / 7 }
}

fn triad_quality_on(key: &MusicKey, deg: i32) -> &'static str {
	let p = &key.degree_pcs;
	let k = (deg - 1) as usize;
	if key.raise && deg == 5 {
		return "maj"; // harmonic minor V
	}
	let third = (p[(k + 2) % 7] - p[k]).rem_euclid(12);
	let fifth = (p[(k + 4) % 7] - p[k]).rem_euclid(12);
	match (third, fifth) {
		(4, 7) => "maj",
		(3, 7) => "min",
		(3, 6) => "dim",
		_ => "aug",
	}
}

/// A chord's function by its root's degree (a chord's, not a key colour's: function_of_degree).
fn degree_function(deg: i32) -> TonalFunction {
	match deg {
		1 | 3 | 6 => TonalFunction::Tonic,
		2 | 4 => TonalFunction::Subdominant,
		_ => TonalFunction::Dominant,
	}
}

fn harmonize(chord: &mut Harmony, t: &ChordType, key: &MusicKey, spelled: &BTreeSet<i32>) {
	let tonic_pc = pc_of(key.tonic);
	let rel = |pc: i32| (pc - tonic_pc).rem_euclid(12);
	let rel_set: BTreeSet<i32> = chord.pcs.iter().map(|&pc| rel(pc)).collect();
	let (Some(bass), Some(root)) = (chord.bass, chord.root) else { return };
	let bass_rel = rel(pc_of(bass));
	let root_pc = pc_of(root);
	let figs = figures_of(t, chord.inversion);
	let plain = |deg: i32, acc: i32| Roman {
		acc,
		numeral: if t.roman.upper { NUMERALS[(deg - 1) as usize].to_string() } else { NUMERALS[(deg - 1) as usize].to_lowercase() },
		mark: t.roman.mark.into(),
		maj: t.roman.maj && t.cls == ChordClass::Seventh,
		figs: figs.clone(),
		suffix: t.roman.suffix.into(),
		applied: None,
		special: None,
	};
	let out = |chord: &mut Harmony, roman: Roman, f: Option<TonalFunction>, label: Option<String>, tag: Option<ChordTag>| {
		chord.roman = Some(roman);
		chord.func = f;
		chord.func_label = label.or_else(|| f.map(|f| f.title().to_string()));
		chord.tag = tag;
	};
	let target_roman = |deg: i32| {
		let q = triad_quality_on(key, deg);
		let n =
			if q == "maj" || q == "aug" { NUMERALS[(deg - 1) as usize].to_string() } else { NUMERALS[(deg - 1) as usize].to_lowercase() };
		format!(
			"{n}{}",
			match q {
				"dim" => "°",
				"aug" => "+",
				_ => "",
			}
		)
	};

	// augmented sixths: on the lowered sixth, with the raised fourth spelled as such
	if bass_rel == 8 && rel_set.contains(&0) && rel_set.contains(&6) && spelled.contains(&(key.tonic + 6)) {
		let rest: Vec<i32> = rel_set.iter().copied().filter(|r| *r != 8 && *r != 0 && *r != 6).collect();
		let kind = if rest.is_empty() {
			Some("It")
		} else if rest == [2] {
			Some("Fr")
		} else if rest == [3] {
			Some("Ger")
		} else {
			None
		};
		if let Some(kind) = kind {
			chord.name = format!("{} {kind}+6", tpc_name(bass));
			chord.long = format!(
				"augmented sixth ({})",
				match kind {
					"It" => "Italian",
					"Fr" => "French",
					_ => "German",
				}
			);
			return out(
				chord,
				Roman::special(&format!("{kind}+6")),
				Some(TonalFunction::Subdominant),
				Some("Predominant (augmented sixth)".into()),
				Some(ChordTag::Chromatic),
			);
		}
	}
	// Neapolitan: major triad on the lowered second (spelled flat)
	if t.id == "maj" && rel(root_pc) == 1 && root - key.tonic == -5 {
		if chord.inversion == 1 {
			return out(
				chord,
				Roman::special("N6"),
				Some(TonalFunction::Subdominant),
				Some("Predominant (Neapolitan)".into()),
				Some(ChordTag::Chromatic),
			);
		}
		return out(
			chord,
			plain(2, -1),
			Some(TonalFunction::Subdominant),
			Some("Predominant (Neapolitan)".into()),
			Some(ChordTag::Chromatic),
		);
	}
	let dg = degree_of(key, root);
	let diatonic = chord.pcs.iter().all(|pc| key.pool.contains(pc));
	if diatonic {
		let f = if key.reference.is_some() { Some(degree_function(dg.deg)) } else { None };
		return out(chord, plain(dg.deg, dg.acc), f, None, None);
	}

	// modal mixture: everything from the parallel minor (in major) or major (in minor)
	let mixture = |chord: &mut Harmony| -> bool {
		let Some(reference) = key.reference else { return false };
		let par: &[i32] = if reference == "major" { &NAT_MINOR } else { &MAJOR };
		let parallel: BTreeSet<i32> = par.iter().map(|f| (pc_of(key.tonic + f) - tonic_pc).rem_euclid(12)).collect();
		if !rel_set.iter().all(|r| parallel.contains(r)) {
			return false;
		}
		let md = degree_of_in(&MAJOR, key, root);
		let f = if (md.deg == 6 || md.deg == 7) && reference == "major" { TonalFunction::Subdominant } else { degree_function(md.deg) };
		let from = if reference == "major" { "minor" } else { "major" };
		let label = format!("{} (borrowed from {from})", f.title());
		out(chord, plain(md.deg, if reference == "major" { md.acc } else { dg.acc }), Some(f), Some(label), Some(ChordTag::Borrowed));
		true
	};

	// a major tonic chord in minor is the borrowed (Picardy) I before it is V of iv
	if rel(root_pc) == 0 && mixture(chord) {
		return;
	}

	let target = |pc: i32| -> Option<i32> {
		if !key.degree_pcs.contains(&pc) || pc == tonic_pc {
			return None;
		}
		let t = key.degree_pcs.iter().position(|&p| p == pc)? as i32 + 1;
		if triad_quality_on(key, t) == "dim" { None } else { Some(t) }
	};

	if DOMINANT_TYPES.contains(&t.id) {
		// the dominant itself with altered tones (V7b9, V7#9 ...)
		if rel(root_pc) == 7 && key.reference.is_some() {
			return out(chord, plain(5, 0), Some(TonalFunction::Dominant), None, None);
		}
		if let Some(tg) = target((root_pc - 7).rem_euclid(12)) {
			let roman = Roman {
				numeral: "V".into(),
				figs: figs.clone(),
				suffix: if !t.roman.suffix.is_empty() && t.cls == ChordClass::Other { t.roman.suffix.into() } else { String::new() },
				applied: Some(target_roman(tg)),
				..Default::default()
			};
			return out(
				chord,
				roman,
				Some(TonalFunction::Dominant),
				Some(format!("Dominant of {}", target_roman(tg))),
				Some(ChordTag::Secondary),
			);
		}
	}
	if LEADING_TYPES.contains(&t.id)
		&& let Some(tg) = target((root_pc + 1).rem_euclid(12))
	{
		let roman = Roman {
			numeral: "vii".into(),
			mark: t.roman.mark.into(),
			figs: figs.clone(),
			applied: Some(target_roman(tg)),
			..Default::default()
		};
		return out(
			chord,
			roman,
			Some(TonalFunction::Dominant),
			Some(format!("Leading-tone chord of {}", target_roman(tg))),
			Some(ChordTag::Secondary),
		);
	}
	if mixture(chord) {
		return;
	}
	out(chord, plain(dg.deg, dg.acc), None, Some("Chromatic".into()), Some(ChordTag::Chromatic));
}

// ---------------------------------------------------------------------------------------------
// key finding: Krumhansl-Kessler profiles against a decaying pitch-class histogram

const KK_MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const KK_MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.6, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

fn correlation(a: &[f64], b: &[f64]) -> f64 {
	let n = a.len() as f64;
	let ma = a.iter().sum::<f64>() / n;
	let mb = b.iter().sum::<f64>() / n;
	let (mut num, mut da, mut db) = (0.0, 0.0, 0.0);
	for k in 0..a.len() {
		num += (a[k] - ma) * (b[k] - mb);
		da += (a[k] - ma) * (a[k] - ma);
		db += (b[k] - mb) * (b[k] - mb);
	}
	if da != 0.0 && db != 0.0 { num / (da * db).sqrt() } else { 0.0 }
}

#[derive(Clone, Debug, PartialEq)]
pub struct KeyEstimate {
	pub pc: i32,
	pub mode: String,
	pub score: f64,
	pub tonic: i32,
	pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KeyFinder {
	pub half_life: f64,
	pub hist: [f64; 12],
}

impl Default for KeyFinder {
	fn default() -> Self {
		Self::new(15.0)
	}
}

impl KeyFinder {
	pub fn new(half_life: f64) -> Self {
		Self { half_life, hist: [0.0; 12] }
	}

	/// weights: (pc, weight); dt in seconds.
	pub fn add(&mut self, weights: &[(i32, f64)], dt: f64) {
		let decay = 0.5f64.powf(dt / self.half_life);
		for h in &mut self.hist {
			*h *= decay;
		}
		for &(pc, w) in weights {
			self.hist[pc.rem_euclid(12) as usize] += w * dt;
		}
	}

	pub fn total(&self) -> f64 {
		self.hist.iter().sum()
	}

	pub fn estimate(&self) -> Option<KeyEstimate> {
		if self.total() <= 0.0 {
			return None;
		}
		let mut best: Option<(i32, &str, f64)> = None;
		for pc in 0..12_i32 {
			let rot: Vec<f64> = (0..12).map(|k| self.hist[(k + pc).rem_euclid(12) as usize]).collect();
			for (mode, prof) in [("major", &KK_MAJOR), ("minor", &KK_MINOR)] {
				let r = correlation(&rot, prof);
				if best.is_none_or(|b| r > b.2) {
					best = Some((pc, mode, r));
				}
			}
		}
		let (pc, mode, score) = best?;
		let tonic = spell_tonic(pc, mode);
		Some(KeyEstimate { pc, mode: mode.into(), score, tonic, name: format!("{} {mode}", tpc_name(tonic)) })
	}

	pub fn clear(&mut self) {
		self.hist = [0.0; 12];
	}
}
