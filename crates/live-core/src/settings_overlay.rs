//! The settings mode (the Settings button held) as the overlay draws it. What every key does comes
//! from the board itself (StcX: striso_proto::board_state), and what the control buttons do with
//! Settings held too (StcG: striso_proto::layout); this file only has the overlay's words for the
//! groups, their rim colours, and the how-to lines. Keys are button ids, as the key stream's.
use striso_proto::board_state::{SettingsGroup, SettingsKey};

pub const HOW_TO_SETTINGS: [&str; 3] = [
	"Hold the square Settings button (bottom left) and press a key: the key does its setting instead of playing.",
	"While still holding the key, tilt it forward or back to step the value, or circle the tilt like a knob. The up/down leds show the value.",
	"Release the key, then the Settings button. Changes last until the Striso is switched off; settings presets 1 to 8 load stored settings.",
];

/// The overlay's rim colour for a group's keys (0xRRGGBB).
pub fn group_colour(g: SettingsGroup) -> i32 {
	match g {
		SettingsGroup::MidiMode | SettingsGroup::Layout | SettingsGroup::Midi => 0x8fdcec,
		SettingsGroup::Sensitivity => 0xf4d27a,
		SettingsGroup::Voice => 0xffffff,
		SettingsGroup::Tuning => 0xb9a3ff,
		SettingsGroup::Preset => 0x8fe3a4,
		SettingsGroup::System => 0xff8a65,
	}
}

/// A settings key in words: its title, the knob, the key.
pub fn describe(k: &SettingsKey, id: i32) -> Vec<String> {
	let mut out = vec![k.title.clone()];
	if let Some(knob) = &k.knob {
		out.push(format!("tilt or circle the key: {knob}"));
	}
	out.push(format!("key {id}"));
	out
}

/// The led colour at full brightness, 0xRRGGBB.
pub fn led_color(rgb: &[i32]) -> i32 {
	let m = rgb.iter().copied().max().unwrap_or(0);
	let s = if m < 1 { 1 } else { m } as f64;
	let c = |v: i32| (v as f64 / s * 255.0).round() as i32;
	let g = |k: usize| rgb.get(k).copied().unwrap_or(0);
	(c(g(0)) << 16) | (c(g(1)) << 8) | c(g(2))
}
