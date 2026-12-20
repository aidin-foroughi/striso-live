//! The settings mode (the Settings button held) as the overlay draws it. What every key does comes
//! from the board itself (StcX: board_state.rs), and what the control buttons do with Settings held
//! too (StcG: layout.rs); this file only has the overlay's words for the groups, their rim colours,
//! and the how-to lines. Keys are button ids, as the key stream's.

pub const HOW_TO_SETTINGS: [&str; 3] = [
	"Hold the square Settings button (bottom left) and press a key: the key does its setting instead of playing.",
	"While still holding the key, tilt it forward or back to step the value, or circle the tilt like a knob. The up/down leds show the value.",
	"Release the key, then the Settings button. Changes last until the Striso is switched off; settings presets 1 to 8 load stored settings.",
];

pub struct SettingsGroup;
impl SettingsGroup {
	pub const MIDI: &str = "MIDI mode";
	pub const LAYOUT: &str = "Layout";
	pub const SENS: &str = "Sensitivity";
	pub const VOICE: &str = "Voice";
	pub const TUNING: &str = "Tuning";
	pub const PRESET: &str = "Settings preset";
	pub const MIDI2: &str = "MIDI";
	pub const SYSTEM: &str = "System";
	pub const ORDER: [&str; 8] = [Self::MIDI, Self::LAYOUT, Self::SENS, Self::VOICE, Self::TUNING, Self::PRESET, Self::MIDI2, Self::SYSTEM];
}

/// Rim colours of the groups (0xRRGGBB).
pub const GROUP_COLORS: [(&str, i32); 8] = [
	(SettingsGroup::MIDI, 0x8fdcec),
	(SettingsGroup::LAYOUT, 0x8fdcec),
	(SettingsGroup::SENS, 0xf4d27a),
	(SettingsGroup::VOICE, 0xffffff),
	(SettingsGroup::TUNING, 0xb9a3ff),
	(SettingsGroup::PRESET, 0x8fe3a4),
	(SettingsGroup::MIDI2, 0x8fdcec),
	(SettingsGroup::SYSTEM, 0xff8a65),
];

/// A group's rim colour (0xRRGGBB), or None for a group the overlay does not know.
pub fn group_color(group: &str) -> Option<i32> {
	GROUP_COLORS.iter().find(|(g, _)| *g == group).map(|(_, c)| *c)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsKey {
	pub group: String,
	pub short: String,
	pub title: String,
	pub knob: Option<String>,
	pub detail: Option<String>,
	pub engine: Option<String>,
	/// config_voice(engine, r, g, b)
	pub led: Option<[i32; 3]>,
	pub uncertain: bool,
	pub danger: bool,
	/// 'switch', 'dial' or 'action' (StcX).
	pub kind: String,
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
	pub fn new(group: &str, short: &str, title: &str) -> Self {
		Self {
			group: group.into(),
			short: short.into(),
			title: title.into(),
			knob: None,
			detail: None,
			engine: None,
			led: None,
			uncertain: false,
			danger: false,
			kind: "switch".into(),
			switchable: false,
			number: None,
		}
	}

	/// The settings card's tuning this key loads (0..8), as the board says (StcX), or None.
	pub fn tuning(&self) -> Option<i32> {
		if self.group == SettingsGroup::TUNING { self.number } else { None }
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
