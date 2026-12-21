//! Parameter model helpers: undo history, morph interpolation, mutation, user presets
//! (awva-preset/1). Parameters are matched by name, so presets and morph snapshots survive firmware
//! changes that reorder or add parameters.
use std::collections::{BTreeMap, HashSet};
use std::time::SystemTime;

use serde_json::{Map, Value, json};

use striso_proto::protocol::{Kind, Param, Target, conform_value};

/// Sound targets: 0 voice, 1 master effects.
pub const SOUND_TARGETS: [Target; 2] = [Target::Voice, Target::Fx];

// ---------------------------------------------------------------------------------------------
// snapshots: {voice, values: {target: {name: value}}}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
	pub voice: String,
	pub values: BTreeMap<Target, BTreeMap<String, f64>>,
	pub label: String,
}

impl Snapshot {
	pub fn new(voice: &str, values: BTreeMap<Target, BTreeMap<String, f64>>) -> Self {
		Self { voice: voice.into(), values, label: String::new() }
	}

	pub fn to_json(&self) -> Value {
		let values: Map<String, Value> = self
			.values
			.iter()
			.map(|(t, m)| (t.code().to_string(), Value::Object(m.iter().map(|(n, v)| (n.clone(), json!(v))).collect())))
			.collect();
		json!({"voice": self.voice, "label": self.label, "values": values})
	}

	/// None when it is not a snapshot's JSON.
	pub fn from_json(j: &Value) -> Option<Self> {
		let mut values = BTreeMap::new();
		for (k, v) in j.get("values")?.as_object()? {
			let m = v.as_object()?.iter().filter_map(|(n, x)| Some((n.clone(), x.as_f64()?))).collect();
			values.insert(Target::from_code(k.parse().ok()?)?, m);
		}
		Some(Self {
			voice: j.get("voice")?.as_str()?.to_string(),
			values,
			label: j.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
		})
	}
}

/// The sound now: every sound target's values by name.
pub fn snapshot(state: &BTreeMap<Target, Vec<Param>>, voice_name: &str) -> Snapshot {
	let values = SOUND_TARGETS
		.iter()
		.map(|t| (*t, state.get(t).map_or(BTreeMap::new(), |ps| ps.iter().map(|p| (p.name.clone(), p.value)).collect())))
		.collect();
	Snapshot::new(voice_name, values)
}

// ---------------------------------------------------------------------------------------------
// morph: corners at (0,0) (1,0) (0,1) (1,1) in pad units (u right, v down)

pub const CORNER_POS: [(f64, f64); 4] = [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)];

pub fn corner_weights(u: f64, v: f64, filled: &[bool]) -> [f64; 4] {
	let bil = [(1.0 - u) * (1.0 - v), u * (1.0 - v), (1.0 - u) * v, u * v];
	let mut w = [0.0; 4];
	let mut sum = 0.0;
	for k in 0..4 {
		if !filled.get(k).copied().unwrap_or(false) {
			continue;
		}
		// bilinear, plus a little inverse distance so missing corners never leave a hole
		let d2 = (u - CORNER_POS[k].0).powi(2) + (v - CORNER_POS[k].1).powi(2);
		w[k] = bil[k] + 1e-3 / (d2 + 1e-4);
		sum += w[k];
	}
	if sum > 0.0 {
		for x in &mut w {
			*x /= sum;
		}
	}
	w
}

/// Interpolated values for one target's parameters, for parameters present in every filled corner.
pub fn morph_values(params: &[Param], corners: &[Option<Snapshot>], weights: &[f64], target: Target) -> Vec<(Param, f64)> {
	let mut out = Vec::new();
	for p in params {
		let mut v = 0.0;
		let (mut ok, mut any) = (true, false);
		for k in 0..4 {
			let (Some(Some(c)), Some(&w)) = (corners.get(k), weights.get(k)) else { continue };
			if w == 0.0 {
				continue;
			}
			let Some(cv) = c.values.get(&target).and_then(|m| m.get(&p.name)) else {
				ok = false;
				break;
			};
			v += w * cv;
			any = true;
		}
		if ok && any {
			let x = if p.kind == Kind::OnOff { if v >= 0.5 { 1.0 } else { 0.0 } } else { v };
			out.push((p.clone(), conform_value(p, x)));
		}
	}
	out
}

// ---------------------------------------------------------------------------------------------
// mutate: small random moves within the ranges

/// A random source for [`mutate_values`] : xorshift64*, seeded.
#[derive(Clone, Debug)]
pub struct Random(u64);

impl Random {
	pub fn new(seed: u64) -> Self {
		// splitmix64 of the seed: never zero, well mixed
		let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
		z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
		z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
		Self((z ^ (z >> 31)) | 1)
	}

	/// Seeded from the clock.
	pub fn from_time() -> Self {
		Self::new(SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64))
	}

	fn next_u64(&mut self) -> u64 {
		let mut x = self.0;
		x ^= x >> 12;
		x ^= x << 25;
		x ^= x >> 27;
		self.0 = x;
		x.wrapping_mul(0x2545_F491_4F6C_DD1D)
	}

	/// In [0, 1).
	pub fn next_double(&mut self) -> f64 {
		(self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
	}

	pub fn next_bool(&mut self) -> bool {
		self.next_u64() >> 63 == 1
	}

	/// In [0, max).
	pub fn next_int(&mut self, max: u32) -> u32 {
		if max == 0 { 0 } else { (self.next_u64() % max as u64) as u32 }
	}
}

pub fn mutate_values(params: &[Param], amount: f64, random: &mut Random, locked: &HashSet<String>) -> Vec<(Param, f64)> {
	let gauss = |r: &mut Random| {
		let u = r.next_double().max(1e-9);
		let v = r.next_double();
		(-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
	};
	let mut out = Vec::new();
	for p in params {
		if locked.contains(&p.name) {
			continue;
		}
		let span = p.max - p.min;
		let mut v = p.value;
		if p.kind == Kind::Continuous {
			v += gauss(random) * amount * span * 0.5;
		} else if p.kind == Kind::Integer {
			if random.next_double() < amount {
				v += if random.next_double() < 0.5 { -1.0 } else { 1.0 };
			}
		} else if random.next_double() < amount / 3.0 {
			v = if v >= 0.5 { 0.0 } else { 1.0 };
		}
		v = conform_value(p, v);
		if v != p.value {
			out.push((p.clone(), v));
		}
	}
	out
}

// ---------------------------------------------------------------------------------------------
// undo history: entries are lists of changes {target, name, from, to}

#[derive(Clone, Debug, PartialEq)]
pub struct Change {
	pub target: Target,
	pub name: String,
	pub from: f64,
	pub to: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
	pub label: String,
	pub changes: Vec<Change>,
}

struct Open {
	label: String,
	key: Option<String>,
	/// in the order first recorded
	changes: Vec<(String, Change)>,
}

/// An undo or redo: its label and the changes to apply, (target, name, value).
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryStep {
	pub label: String,
	pub changes: Vec<(Target, String, f64)>,
}

pub struct History {
	pub limit: usize,
	undo: Vec<HistoryEntry>,
	redo: Vec<HistoryEntry>,
	open: Option<Open>,
}

impl Default for History {
	fn default() -> Self {
		Self::new(200)
	}
}

impl History {
	pub fn new(limit: usize) -> Self {
		Self { limit, undo: Vec::new(), redo: Vec::new(), open: None }
	}

	/// Start (or continue, for the same key) a transaction.
	pub fn begin(&mut self, label: &str, key: Option<&str>) {
		if let (Some(o), Some(k)) = (&self.open, key)
			&& o.key.as_deref() == Some(k)
		{
			return;
		}
		self.commit();
		self.open = Some(Open { label: label.into(), key: key.map(str::to_string), changes: Vec::new() });
	}

	pub fn record(&mut self, target: Target, name: &str, from: f64, to: f64) {
		if self.open.is_none() {
			self.begin("Edit", None);
		}
		let Some(o) = &mut self.open else { return };
		let k = format!("{}:{name}", target.code());
		if let Some((_, c)) = o.changes.iter_mut().find(|(key, _)| *key == k) {
			c.to = to;
		} else {
			o.changes.push((k, Change { target, name: name.into(), from, to }));
		}
	}

	pub fn commit(&mut self) {
		let Some(o) = self.open.take() else { return };
		let changes: Vec<Change> = o.changes.into_iter().map(|(_, c)| c).filter(|c| c.from != c.to).collect();
		if changes.is_empty() {
			return;
		}
		self.undo.push(HistoryEntry { label: o.label, changes });
		if self.undo.len() > self.limit {
			self.undo.remove(0);
		}
		self.redo.clear();
	}

	/// The changes to apply: (target, name, value).
	pub fn undo(&mut self) -> Option<HistoryStep> {
		self.commit();
		let e = self.undo.pop()?;
		let step = HistoryStep { label: e.label.clone(), changes: e.changes.iter().map(|c| (c.target, c.name.clone(), c.from)).collect() };
		self.redo.push(e);
		Some(step)
	}

	pub fn redo(&mut self) -> Option<HistoryStep> {
		self.commit();
		let e = self.redo.pop()?;
		let step = HistoryStep { label: e.label.clone(), changes: e.changes.iter().map(|c| (c.target, c.name.clone(), c.to)).collect() };
		self.undo.push(e);
		Some(step)
	}

	pub fn clear(&mut self) {
		self.open = None;
		self.undo.clear();
		self.redo.clear();
	}

	pub fn can_undo(&self) -> bool {
		!self.undo.is_empty() || self.open.as_ref().is_some_and(|o| !o.changes.is_empty())
	}

	pub fn can_redo(&self) -> bool {
		!self.redo.is_empty()
	}
}

// ---------------------------------------------------------------------------------------------
// user presets ("My sounds"): awva-preset/1, the one preset format of awva and the board

/// The format of a sound kept on this computer: awva's (awva/preset.h), as the board's presets.
pub const PRESET_FORMAT: &str = "awva-preset/1";

/// A parameter of a sound, by name (a preset survives firmware changes that reorder or add
/// parameters).
#[derive(Clone, Debug, PartialEq)]
pub struct PresetParam {
	pub name: String,
	pub value: f64,
}

/// awva's limits on a preset (awva/preset.h: its strings hold N-1 bytes, its reader refuses what
/// doesn't fit): the title, a parameter's name, the parameters of one target.
pub const PRESET_MAX_TITLE: usize = striso_proto::presets::PRESET_MAX_TITLE;
pub const PRESET_MAX_NAME: usize = 23;
pub const PRESET_MAX_PARAMS: usize = 96;

/// A sound the user keeps on this computer ("My sounds"): an awva-preset/1 file (the engine's id,
/// the title, the engine's parameters by name) with two keys of Striso Live's own, which other
/// readers skip: "fx", the board's effects by name, and "voice", the voice it was made from. What
/// else the file holds (awva's description, author, tags, heroes, modes; the engine's version and
/// params_hash) is kept as it was read and written back. One preset is one file, as awva reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
	pub name: String,
	pub voice: String,
	pub engine: String,
	pub params: Vec<PresetParam>,
	pub fx: Vec<PresetParam>,
	/// the file's other keys, and its engine object's, as read
	pub extra: Map<String, Value>,
	pub engine_extra: Map<String, Value>,
}

/// The keys a preset's own fields write.
const OWN_KEYS: [&str; 6] = ["format", "engine", "title", "params", "fx", "voice"];

impl Preset {
	/// Within awva's limits, or what is over them (a preset awva and the board would refuse is
	/// never written).
	pub fn check(&self) -> Result<(), String> {
		if self.engine.is_empty() {
			return Err("no engine".into());
		}
		let title = self.name.trim();
		if title.is_empty() {
			return Err("no title".into());
		}
		if title.len() > PRESET_MAX_TITLE {
			return Err(format!("the title is over {PRESET_MAX_TITLE} bytes"));
		}
		for (key, l) in [("params", &self.params), ("fx", &self.fx)] {
			if l.len() > PRESET_MAX_PARAMS {
				return Err(format!("{key}: more than {PRESET_MAX_PARAMS}"));
			}
			if let Some(p) = l.iter().find(|p| p.name.is_empty() || p.name.len() > PRESET_MAX_NAME) {
				return Err(format!("{key}: \"{}\" is not a name of 1 to {PRESET_MAX_NAME} bytes", p.name));
			}
		}
		Ok(())
	}

	pub fn to_json(&self) -> Value {
		// the board's values are float32: written with the fewest digits that read back as the same
		// float32 (as awva's writer does)
		let f32_digits = |v: f64| (v as f32).to_string().parse::<f64>().unwrap_or(0.0);
		let by_name = |l: &[PresetParam]| Value::Object(l.iter().map(|p| (p.name.clone(), json!(f32_digits(p.value)))).collect());
		let mut engine = self.engine_extra.clone();
		engine.insert("id".into(), json!(self.engine));
		let mut m = self.extra.clone();
		m.insert("format".into(), json!(PRESET_FORMAT));
		m.insert("engine".into(), Value::Object(engine));
		m.insert("title".into(), json!(self.name));
		m.insert("params".into(), by_name(&self.params));
		m.insert("fx".into(), by_name(&self.fx));
		m.insert("voice".into(), json!(self.voice));
		Value::Object(m)
	}

	/// The preset's file (one preset a file, awva's).
	pub fn to_file(&self) -> String {
		serde_json::to_string_pretty(&self.to_json()).unwrap_or_default()
	}

	/// The preset of an awva-preset/1 object, or what is wrong with it.
	pub fn from_json(p: &Value) -> Result<Self, String> {
		let Some(m) = p.as_object() else { return Err("not an object".into()) };
		if m.get("format").and_then(Value::as_str) != Some(PRESET_FORMAT) {
			return Err(format!("not an {PRESET_FORMAT} preset"));
		}
		let engine_obj = m.get("engine").and_then(Value::as_object).cloned().unwrap_or_default();
		let engine = engine_obj.get("id").and_then(Value::as_str).unwrap_or("").to_string();
		let name = m.get("title").and_then(Value::as_str).unwrap_or("").trim().to_string();
		let by_name = |key: &str, required: bool| -> Result<Vec<PresetParam>, String> {
			let Some(v) = m.get(key) else { return if required { Err(format!("no {key}")) } else { Ok(Vec::new()) } };
			let Some(o) = v.as_object() else { return Err(format!("{key} is not an object")) };
			o.iter()
				.map(|(k, v)| match v.as_f64().filter(|x| x.is_finite()) {
					Some(value) => Ok(PresetParam { name: k.clone(), value }),
					None => Err(format!("{key}: {k} is not a number")),
				})
				.collect()
		};
		if engine.is_empty() {
			return Err("no engine".into());
		}
		if name.is_empty() {
			return Err("no title".into());
		}
		let p = Self {
			voice: m.get("voice").and_then(Value::as_str).filter(|v| !v.is_empty()).unwrap_or(&engine).to_string(),
			params: by_name("params", true)?,
			fx: by_name("fx", false)?,
			extra: m.iter().filter(|(k, _)| !OWN_KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect(),
			engine_extra: engine_obj.into_iter().filter(|(k, _)| k != "id").collect(),
			name,
			engine,
		};
		p.check()?;
		Ok(p)
	}
}

/// The sound now as a preset (`voice_name`: the board's, `<engine id>:<preset>`), or why it can't
/// be one (over awva's limits).
pub fn make_preset(name: &str, voice_name: &str, state: &BTreeMap<Target, Vec<Param>>) -> Result<Preset, String> {
	let strip = |t: Target| -> Vec<PresetParam> {
		state.get(&t).map_or(Vec::new(), |l| l.iter().map(|p| PresetParam { name: p.name.clone(), value: p.value }).collect())
	};
	let p = Preset {
		name: name.trim().into(),
		voice: voice_name.into(),
		engine: voice_name.split(':').next().unwrap_or("").to_string(),
		params: strip(Target::Voice),
		fx: strip(Target::Fx),
		extra: Map::new(),
		engine_extra: Map::new(),
	};
	p.check()?;
	Ok(p)
}

/// The preset of a file: one awva-preset/1 object, or what is wrong with it.
pub fn parse_preset_file(text: &str) -> Result<Preset, String> {
	let data: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
	Preset::from_json(&data).map_err(|e| match data.get("title").and_then(Value::as_str) {
		Some(t) => format!("{t}: {e}"),
		None => e,
	})
}

/// A file name for a preset: its title with what a file name can't hold replaced.
pub fn preset_file_name(p: &Preset) -> String {
	let n: String = p.name.chars().map(|ch| if ch.is_alphanumeric() || " -_#".contains(ch) { ch } else { '_' }).collect();
	format!("{}.json", n.trim())
}

// ---------------------------------------------------------------------------------------------
// display

/// A value as every awva host shows it (awva_host::param::format_value: on/off, whole steps,
/// decimals by the range's span, never "-0.00").
pub fn format_value(min: f64, max: f64, kind: Kind, v: f64) -> String {
	awva_host::param::format_value(v, min, max, kind.code())
}

pub fn format_param(p: &Param, v: Option<f64>) -> String {
	format_value(p.min, p.max, p.kind, v.unwrap_or(p.value))
}
