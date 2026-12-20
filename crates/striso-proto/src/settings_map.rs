//! The settings mode (the Settings button held) as the overlay draws it. What every key does comes
//! from the board itself (StcX: board_state.rs), and what the control buttons do with Settings held
//! too (StcG: layout.rs); this file only has the overlay's words for the groups, their rim colours,
//! and the how-to lines. Keys are button ids, as the key stream's.

pub const HOW_TO_SETTINGS: [&str; 3] = [
	"Hold the square Settings button (bottom left) and press a key: the key does its setting instead of playing.",
	"While still holding the key, tilt it forward or back to step the value, or circle the tilt like a knob. The up/down leds show the value.",
	"Release the key, then the Settings button. Changes last until the Striso is switched off; settings presets 1 to 8 load stored settings.",
];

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

	/// The overlay's rim colour for its keys (0xRRGGBB).
	pub fn colour(self) -> i32 {
		match self {
			SettingsGroup::MidiMode | SettingsGroup::Layout | SettingsGroup::Midi => 0x8fdcec,
			SettingsGroup::Sensitivity => 0xf4d27a,
			SettingsGroup::Voice => 0xffffff,
			SettingsGroup::Tuning => 0xb9a3ff,
			SettingsGroup::Preset => 0x8fe3a4,
			SettingsGroup::System => 0xff8a65,
		}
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
	pub detail: Option<String>,
	pub engine: Option<String>,
	/// config_voice(engine, r, g, b)
	pub led: Option<[i32; 3]>,
	pub uncertain: bool,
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
			detail: None,
			engine: None,
			led: None,
			uncertain: false,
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

	/// The full description: title (and '?'), the knob, the detail, the key.
	pub fn describe(&self, id: i32) -> Vec<String> {
		let mut out = vec![format!("{}{}", self.title, if self.uncertain { " (?)" } else { "" })];
		if let Some(k) = &self.knob {
			out.push(format!("tilt or circle the key: {k}"));
		}
		if let Some(d) = &self.detail {
			out.push(d.clone());
		}
		out.push(format!("key {id}"));
		out
	}
}

/// The led colour at full brightness, 0xRRGGBB.
pub fn led_color(rgb: &[i32]) -> i32 {
	let m = rgb.iter().copied().max().unwrap_or(0);
	let s = if m < 1 { 1 } else { m } as f64;
	let c = |v: i32| (v as f64 / s * 255.0).round() as i32;
	let g = |k: usize| rgb.get(k).copied().unwrap_or(0);
	(c(g(0)) << 16) | (c(g(1)) << 8) | c(g(2))
}
