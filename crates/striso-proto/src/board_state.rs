//! What the board reports about itself, read-only (the firmware is the source of truth; the app
//! keeps no model of its own): the settings-key layout (StcX) and the state in one line (StcY)
//! with its change counter (Stcy). Formats: the firmware's synth_control.cpp
//! (synth_settings_keys_print, synth_state_print).
use regex::Regex;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use crate::protocol::num;

static X_LINE: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"^X (\d+) (\w+) (\w+) (-|\d+) (\S+) (\S+) (\S+) ([^|]*)\|([^|]*)\|(.*)$").expect("a valid regex"));
static X_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^X keys (\d+)$").expect("a valid regex"));

/// A settings key's group (StcX's group word).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SettingsGroup {
	/// "midi": the MIDI modes
	MidiMode,
	Layout,
	/// "sens": the sensitivities
	Sensitivity,
	Voice,
	Tuning,
	/// "preset": the settings presets
	Preset,
	/// "midi2": MIDI's other settings
	Midi,
	System,
}

impl SettingsGroup {
	/// The firmware's word for it (synth_settings_keys_print).
	pub fn from_word(word: &str) -> Option<SettingsGroup> {
		Some(match word {
			"midi" => SettingsGroup::MidiMode,
			"layout" => SettingsGroup::Layout,
			"sens" => SettingsGroup::Sensitivity,
			"voice" => SettingsGroup::Voice,
			"tuning" => SettingsGroup::Tuning,
			"preset" => SettingsGroup::Preset,
			"midi2" => SettingsGroup::Midi,
			"system" => SettingsGroup::System,
			_ => return None,
		})
	}
}

/// What a settings key does with Settings held (StcX).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyKind {
	/// A press switches to it (a MIDI mode, a tuning, a voice...).
	Switch,
	/// Tilting it steps a value (a sensitivity, the volume...).
	Dial,
	/// A press does something once (Reset, Send cfg, Panic).
	Action,
}

impl KeyKind {
	pub fn from_word(word: &str) -> Option<KeyKind> {
		match word {
			"switch" => Some(KeyKind::Switch),
			"dial" => Some(KeyKind::Dial),
			"action" => Some(KeyKind::Action),
			_ => None,
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsKey {
	pub group: SettingsGroup,
	pub short: String,
	pub title: String,
	pub knob: Option<String>,
	pub engine: Option<String>,
	/// config_voice(engine, r, g, b)
	pub led: Option<[i32; 3]>,
	pub danger: bool,
	pub kind: KeyKind,
	/// A switch the app may press over USB (StcK): MIDI modes, tunings, settings presets, voices,
	/// Panic. Dial keys (sensitivities, volume...) are set from the app's own controls instead, and
	/// the firmware refuses Reset and Send cfg.
	pub switchable: bool,
	/// What the key loads (StcX): a tuning key its tuning (0..8), a preset key its settings preset
	/// (1..8); None for the others.
	pub number: Option<i32>,
}

impl SettingsKey {
	/// A switch key with these words and nothing else (the other fields are set as needed).
	pub fn new(group: SettingsGroup, short: &str, title: &str) -> Self {
		Self {
			group,
			short: short.into(),
			title: title.into(),
			knob: None,
			engine: None,
			led: None,
			danger: false,
			kind: KeyKind::Switch,
			switchable: false,
			number: None,
		}
	}

	/// The settings card's tuning this key loads (0..8), as the board says (StcX), or None.
	pub fn tuning(&self) -> Option<i32> {
		if self.group == SettingsGroup::Tuning { self.number } else { None }
	}
}

/// The settings-key layout as the board lists it: key id -> what it does with Settings held.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsLayout {
	pub keys: BTreeMap<i32, SettingsKey>,
}

impl SettingsLayout {
	pub fn new(keys: BTreeMap<i32, SettingsKey>) -> Self {
		Self { keys }
	}

	pub fn empty() -> Self {
		Self::default()
	}

	pub fn is_empty(&self) -> bool {
		self.keys.is_empty()
	}

	/// The key `id`.
	pub fn get(&self, id: i32) -> Option<&SettingsKey> {
		self.keys.get(&id)
	}

	/// The voice key of `engine` (StcK presses it like the instrument does), or None.
	pub fn voice_key_of(&self, engine: &str) -> Option<i32> {
		self.keys.iter().find(|(_, k)| k.engine.as_deref() == Some(engine)).map(|(id, _)| *id)
	}

	/// Voice keys in key order: (key id, engine, led rgb).
	pub fn voice_keys(&self) -> Vec<(i32, String, [i32; 3])> {
		self.keys.iter().filter_map(|(id, k)| k.engine.as_ref().map(|e| (*id, e.clone(), k.led.unwrap_or([255, 255, 255])))).collect()
	}
}

/// The StcX reply (its lines, "X keys n", n key lines, "X end"); None when it is not a whole one
/// (a line it can't read, a count that does not match).
pub fn parse_settings_layout<S: AsRef<str>>(lines: &[S]) -> Option<SettingsLayout> {
	let mut n: Option<usize> = None;
	let mut keys = BTreeMap::new();
	let mut ended = false;
	for raw in lines {
		let l = raw.as_ref().trim();
		if let Some(h) = X_HEAD.captures(l) {
			n = num(&h[1]);
			continue;
		}
		if l == "X end" {
			ended = true;
			break;
		}
		let m = X_LINE.captures(l)?;
		let id = num::<i32>(&m[1])?;
		// a kind or a group this app does not know: not a whole reply
		let kind = KeyKind::from_word(&m[2])?;
		let group = SettingsGroup::from_word(&m[3])?;
		let number = num::<i32>(&m[4]);
		let engine = if &m[5] == "-" { None } else { Some(m[5].to_string()) };
		let led_hex = &m[6];
		let flags = if &m[7] == "-" { "" } else { &m[7] };
		let mut led = None;
		if led_hex != "-"
			&& led_hex.len() == 6
			&& let Ok(v) = i32::from_str_radix(led_hex, 16)
		{
			led = Some([(v >> 16) & 255, (v >> 8) & 255, v & 255]);
		}
		let knob = m[10].trim();
		let mut k = SettingsKey::new(group, m[8].trim(), m[9].trim());
		k.number = number;
		k.knob = if knob.is_empty() { None } else { Some(knob.to_string()) };
		k.engine = engine;
		k.led = led;
		k.danger = flags.contains('d');
		k.switchable = flags.contains('k');
		k.kind = kind;
		if keys.insert(id, k).is_some() {
			return None;
		}
	}
	if n != Some(keys.len()) || !ended {
		return None;
	}
	Some(SettingsLayout { keys })
}

/// The StcY line: the board's state now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardState {
	pub counter: i64,
	pub fields: BTreeMap<String, String>,
}

impl BoardState {
	pub fn new(counter: i64, fields: BTreeMap<String, String>) -> Self {
		Self { counter, fields }
	}

	fn int(&self, k: &str) -> Option<i32> {
		self.fields.get(k)?.parse().ok()
	}
	fn number(&self, k: &str) -> Option<f64> {
		self.fields.get(k)?.parse().ok()
	}
	fn flag(&self, k: &str) -> bool {
		self.fields.get(k).is_some_and(|v| v == "1")
	}

	pub fn voice(&self) -> Option<i32> {
		self.int("voice")
	}

	/// 'mpe', 'poly' or 'midimono'.
	pub fn midi(&self) -> Option<&str> {
		self.fields.get("midi").map(String::as_str)
	}

	/// The settings key of the MIDI mode in use (StcY midikey=): the StcX key that switches to it.
	pub fn midi_key(&self) -> Option<i32> {
		self.int("midikey")
	}
	pub fn channel(&self) -> Option<i32> {
		self.int("ch")
	}
	pub fn voices(&self) -> Option<i32> {
		self.int("voices")
	}
	pub fn bend(&self) -> Option<i32> {
		self.int("bend")
	}

	/// The settings card's tuning (0..8), -1 after a MIDI fifth.
	pub fn tuning(&self) -> Option<i32> {
		self.int("tuning")
	}

	/// The transposition's spelling as the firmware spells it: how far it moved the note names on
	/// the line of fifths (D = 0; a semitone up -5, D -> Eb; kept in -6..5).
	pub fn spell(&self) -> Option<i32> {
		self.int("spell")
	}
	pub fn fine_cents(&self) -> Option<f64> {
		self.number("fine")
	}

	/// The transposition in semitones (a semitone of a non-12 tuning is not 1.0).
	pub fn transpose(&self) -> Option<f64> {
		self.number("transpose")
	}
	pub fn pres(&self) -> Option<f64> {
		self.number("pres")
	}
	pub fn velo(&self) -> Option<f64> {
		self.number("velo")
	}
	pub fn tilt(&self) -> Option<f64> {
		self.number("tilt")
	}
	pub fn bend_sens(&self) -> Option<f64> {
		self.number("bendsens")
	}
	pub fn threshold(&self) -> Option<f64> {
		self.number("thres")
	}
	pub fn volume(&self) -> Option<i32> {
		self.int("vol")
	}
	pub fn sustain(&self) -> Option<f64> {
		self.number("sustain")
	}
	pub fn rate(&self) -> Option<i32> {
		self.int("rate")
	}
	pub fn settings_held(&self) -> bool {
		self.flag("alt")
	}
	pub fn portamento(&self) -> bool {
		self.flag("porta")
	}
	pub fn flipped(&self) -> bool {
		self.flag("flip")
	}

	/// The indicator led, 0xRRGGBB.
	pub fn led(&self) -> Option<i32> {
		i32::from_str_radix(self.fields.get("led")?, 16).ok()
	}

	/// up2, up, down, down2: 0 off, 1 dim, 2 on.
	pub fn updown(&self) -> Vec<i32> {
		self.fields.get("updown").map_or(Vec::new(), |s| s.chars().map(|c| c.to_digit(10).map_or(0, |d| d as i32)).collect())
	}
}

impl fmt::Display for BoardState {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "BoardState({}, {:?})", self.counter, self.fields)
	}
}

static Y_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^Y (\d+)((?: \w+=\S*)*)\s*$").expect("a valid regex"));
static Y_COUNT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^y (\d+)\s*$").expect("a valid regex"));

pub fn parse_board_state(line: &str) -> Option<BoardState> {
	let m = Y_LINE.captures(line.trim())?;
	let mut f = BTreeMap::new();
	for kv in m[2].trim().split(' ') {
		if let Some(i) = kv.find('=')
			&& i > 0
		{
			f.insert(kv[..i].to_string(), kv[i + 1..].to_string());
		}
	}
	Some(BoardState { counter: num(&m[1])?, fields: f })
}

pub fn parse_change_count(line: &str) -> Option<i64> {
	let m = Y_COUNT.captures(line.trim())?;
	num(&m[1])
}

/// The hero knobs of the current voice as the firmware names them (StcH): the voice parameters in
/// display order (the preset's own list, else its engine's) and the effect amounts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeroKnobs {
	pub voice: i32,
	pub params: Vec<String>,
	pub fx: Vec<String>,
}

impl fmt::Display for HeroKnobs {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "HeroKnobs({}: {} | {})", self.voice, self.params.join(" "), self.fx.join(" "))
	}
}

static H_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^H (\d+)((?: [^\s|]+)*) \|((?: [^\s|]+)*)\s*$").expect("a valid regex"));

/// `H <voice index> <name>... | <fx name>...`; None when it is not one.
pub fn parse_heroes(line: &str) -> Option<HeroKnobs> {
	let m = H_LINE.captures(line.trim())?;
	let words = |s: Option<regex::Match>| -> Vec<String> {
		let t = s.map_or("", |m| m.as_str()).trim();
		if t.is_empty() { Vec::new() } else { t.split(' ').map(str::to_string).collect() }
	};
	Some(HeroKnobs { voice: num(&m[1])?, params: words(m.get(2)), fx: words(m.get(3)) })
}
