//! The voice keys as the firmware reports them (Stca, src/synth/voice_keys.hpp): which engine is on
//! each voice key, by the engine's id, and whether the voice list has it; then the config edits that
//! would keep the keys as they are now (Save to Striso writes them as they are). The app shows this
//! and changes it with StcA; it decides nothing about it itself.
//!
//!   a slots <n>
//!   a <key> <state> <colour|-> <engine|-> <preset|-> <first|-> <count|-> <at|-> <factory|->
//!   a set <config key> <value> | a blank <config key> | a default <config key>
//!   a end
use std::fmt;

use crate::protocol::{num, re};

/// One voice key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceKeySlot {
	/// The settings key.
	pub key: i32,
	/// ok, preset (the preset it names isn't the engine's: it starts on the first), missing (its
	/// engine isn't in the voice list: the key shows that and plays nothing), empty.
	pub state: String,
	/// The engine's colour (0xRRGGBB), None unless it plays.
	pub colour: Option<i32>,
	/// The engine's id, None when the key has none.
	pub engine: Option<String>,
	/// The preset it names, None: the engine's first.
	pub preset: Option<String>,
	/// The engine's voice entries (Stcv) and the one the key selects now; None unless it plays.
	pub first: Option<i32>,
	pub count: Option<i32>,
	pub at: Option<i32>,
	/// The key's engine in the board's defaults, None: none.
	pub factory: Option<String>,
}

impl VoiceKeySlot {
	pub fn plays(&self) -> bool {
		self.state == "ok" || self.state == "preset"
	}
	pub fn missing(&self) -> bool {
		self.state == "missing"
	}
	pub fn empty(&self) -> bool {
		self.state == "empty"
	}

	/// The key holds what the defaults give it (engine and preset).
	pub fn is_factory(&self) -> bool {
		self.engine == self.factory && self.preset.is_none()
	}
}

impl fmt::Display for VoiceKeySlot {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let s = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
		let i = |v: &Option<i32>| v.map_or("-".to_string(), |x| x.to_string());
		let colour = self.colour.map_or("-".to_string(), |c| format!("{c:06x}"));
		write!(
			f,
			"a {} {} {} {} {} {} {} {} {}",
			self.key,
			self.state,
			colour,
			s(&self.engine),
			s(&self.preset),
			i(&self.first),
			i(&self.count),
			i(&self.at),
			s(&self.factory)
		)
	}
}

/// A config edit the board lists for a save: set (write the value), blank (write a blank value),
/// default (drop the user's record).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigEdit {
	pub kind: String,
	pub key: String,
	pub value: String,
}

impl fmt::Display for ConfigEdit {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		if self.kind == "set" {
			write!(f, "a {} {} {}", self.kind, self.key, self.value)
		} else {
			write!(f, "a {} {}", self.kind, self.key)
		}
	}
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceKeys {
	pub slots: Vec<VoiceKeySlot>,
	pub edits: Vec<ConfigEdit>,
}

impl VoiceKeys {
	pub fn empty() -> Self {
		Self::default()
	}

	/// The slot of settings key `key` (the Dart's `operator []`).
	pub fn get(&self, key: i32) -> Option<&VoiceKeySlot> {
		self.slots.iter().find(|s| s.key == key)
	}

	/// The keys an engine is on, in key order.
	pub fn keys_of(&self, engine: &str) -> Vec<i32> {
		let mut k: Vec<i32> = self.slots.iter().filter(|s| s.engine.as_deref() == Some(engine)).map(|s| s.key).collect();
		k.sort();
		k
	}

	/// Nothing to write for a save (the settings already hold the keys).
	pub fn saved(&self) -> bool {
		self.edits.is_empty()
	}
}

re!(HEAD, r"^a slots (\d+)$");
re!(SLOT, r"^a (\d+) (ok|preset|missing|empty|\w+) (\S+) (\S+) (\S+) (\S+) (\S+) (\S+) (\S+)$");
re!(EDIT, r"^a (set|blank|default) (\S+)(?: (\S+))?$");

/// The Stca reply's lines; None when it is not a whole one.
pub fn parse_voice_keys<S: AsRef<str>>(lines: &[S]) -> Option<VoiceKeys> {
	let mut n: Option<usize> = None;
	let mut slots = Vec::new();
	let mut edits = Vec::new();
	let mut ended = false;
	let s = |v: &str| if v == "-" { None } else { Some(v.to_string()) };
	let i = |v: &str| if v == "-" { None } else { v.parse::<i32>().ok() };
	for raw in lines {
		let l = raw.as_ref().trim();
		if let Some(h) = HEAD.captures(l) {
			n = Some(num(&h[1])?);
			continue;
		}
		if l == "a end" {
			ended = true;
			break;
		}
		if let Some(e) = EDIT.captures(l) {
			edits.push(ConfigEdit {
				kind: e[1].to_string(),
				key: e[2].to_string(),
				value: e.get(3).map_or(String::new(), |m| m.as_str().to_string()),
			});
			continue;
		}
		let Some(m) = SLOT.captures(l) else { continue };
		slots.push(VoiceKeySlot {
			key: num(&m[1])?,
			state: m[2].to_string(),
			colour: if &m[3] == "-" { None } else { i32::from_str_radix(&m[3], 16).ok() },
			engine: s(&m[4]),
			preset: s(&m[5]),
			first: i(&m[6]),
			count: i(&m[7]),
			at: i(&m[8]),
			factory: s(&m[9]),
		});
	}
	if n != Some(slots.len()) || !ended {
		return None;
	}
	Some(VoiceKeys { slots, edits })
}

/// StcA's reply: `A ok <key> <engine|-> <preset|->` or `A err <why> <key>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceKeyReply {
	pub ok: bool,
	pub key: i32,
	pub engine: Option<String>,
	pub preset: Option<String>,
	pub why: Option<String>,
}

re!(A_OK, r"^A ok (\d+) (\S+) (\S+)$");
re!(A_ERR, r"^A err (\S+) (\d+)$");

pub fn parse_voice_key_reply(line: &str) -> Option<VoiceKeyReply> {
	let l = line.trim();
	if let Some(o) = A_OK.captures(l) {
		let s = |v: &str| if v == "-" { None } else { Some(v.to_string()) };
		return Some(VoiceKeyReply { ok: true, key: num(&o[1])?, engine: s(&o[2]), preset: s(&o[3]), why: None });
	}
	let e = A_ERR.captures(l)?;
	Some(VoiceKeyReply { ok: false, key: num(&e[2])?, engine: None, preset: None, why: Some(e[1].to_string()) })
}

/// StcA's entry for "no engine".
pub const VOICE_KEY_CLEAR: i32 = 0xFFFF;
/// StcA's entry for "the key's factory engine".
pub const VOICE_KEY_FACTORY: i32 = 0xFFFE;
