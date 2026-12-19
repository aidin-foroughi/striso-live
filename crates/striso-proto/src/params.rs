//! Parameter model helpers: undo history, morph interpolation, mutation, user presets (JSON) and the
//! C export. Parameters are matched by name, so presets and morph snapshots survive firmware changes
//! that reorder or add parameters.
use std::collections::{BTreeMap, HashSet};
use std::time::SystemTime;

use serde_json::{Map, Value, json};

use crate::civil::Civil;
use crate::num_fmt::{double_to_string, to_fixed, to_precision};
use crate::protocol::{Kind, Param, Target, conform_value, re, to_float32};

/// Sound targets: 0 voice, 1 master effects.
pub const SOUND_TARGETS: [i32; 2] = [Target::VOICE, Target::FX];

// ---------------------------------------------------------------------------------------------
// snapshots: {voice, values: {target: {name: value}}}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
	pub voice: String,
	pub values: BTreeMap<i32, BTreeMap<String, f64>>,
	pub label: String,
}

impl Snapshot {
	pub fn new(voice: &str, values: BTreeMap<i32, BTreeMap<String, f64>>) -> Self {
		Self { voice: voice.into(), values, label: String::new() }
	}

	pub fn to_json(&self) -> Value {
		let values: Map<String, Value> = self
			.values
			.iter()
			.map(|(t, m)| (t.to_string(), Value::Object(m.iter().map(|(n, v)| (n.clone(), json!(v))).collect())))
			.collect();
		json!({"voice": self.voice, "label": self.label, "values": values})
	}

	/// None when it is not a snapshot's JSON.
	pub fn from_json(j: &Value) -> Option<Self> {
		let mut values = BTreeMap::new();
		for (k, v) in j.get("values")?.as_object()? {
			let m = v.as_object()?.iter().filter_map(|(n, x)| Some((n.clone(), x.as_f64()?))).collect();
			values.insert(k.parse().ok()?, m);
		}
		Some(Self {
			voice: j.get("voice")?.as_str()?.to_string(),
			values,
			label: j.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
		})
	}
}

/// The sound now: every sound target's values by name.
pub fn snapshot(state: &BTreeMap<i32, Vec<Param>>, voice_name: &str) -> Snapshot {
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
pub fn morph_values(params: &[Param], corners: &[Option<Snapshot>], weights: &[f64], target: i32) -> Vec<(Param, f64)> {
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
			let x = if p.kind == Kind::ON_OFF { if v >= 0.5 { 1.0 } else { 0.0 } } else { v };
			out.push((p.clone(), conform_value(p, x)));
		}
	}
	out
}

// ---------------------------------------------------------------------------------------------
// mutate: small random moves within the ranges

/// A random source for [`mutate_values`] (the Dart's `math.Random`): xorshift64*, seeded.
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

	/// Seeded from the clock (the Dart's `math.Random()`).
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
		if p.kind == Kind::CONTINUOUS {
			v += gauss(random) * amount * span * 0.5;
		} else if p.kind == Kind::INTEGER {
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
	pub target: i32,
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
	pub changes: Vec<(i32, String, f64)>,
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

	pub fn record(&mut self, target: i32, name: &str, from: f64, to: f64) {
		if self.open.is_none() {
			self.begin("Edit", None);
		}
		let Some(o) = &mut self.open else { return };
		let k = format!("{target}:{name}");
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
// user presets

pub const PRESET_FORMAT: &str = "striso-live-preset";
pub const COLLECTION_FORMAT: &str = "striso-live-presets";

#[derive(Clone, Debug, PartialEq)]
pub struct PresetParam {
	pub index: i32,
	pub name: String,
	pub group: String,
	pub value: f64,
	pub min: f64,
	pub max: f64,
	pub kind: i32,
}

impl PresetParam {
	pub fn to_json(&self) -> Value {
		json!({"index": self.index, "name": self.name, "group": self.group, "value": self.value, "min": self.min, "max": self.max, "kind": self.kind})
	}

	/// None when the entry has no name or value.
	pub fn from_json(j: &Value) -> Option<Self> {
		Some(Self {
			index: j.get("index").and_then(Value::as_f64).map_or(0, |x| x as i32),
			name: j.get("name")?.as_str()?.to_string(),
			group: j.get("group").and_then(Value::as_str).unwrap_or("").to_string(),
			value: j.get("value")?.as_f64()?,
			min: j.get("min").and_then(Value::as_f64).unwrap_or(0.0),
			max: j.get("max").and_then(Value::as_f64).unwrap_or(1.0),
			kind: j.get("kind").and_then(Value::as_f64).map_or(0, |x| x as i32),
		})
	}
}

/// A sound the user keeps on this computer ("My sounds").
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
	pub name: String,
	pub voice: String,
	pub engine: String,
	pub created: String,
	pub params: Vec<PresetParam>,
	pub fx: Vec<PresetParam>,
}

impl Preset {
	pub fn to_json(&self) -> Value {
		json!({
			"format": PRESET_FORMAT,
			"version": 1,
			"name": self.name,
			"voice": self.voice,
			"engine": self.engine,
			"created": self.created,
			"params": self.params.iter().map(PresetParam::to_json).collect::<Vec<_>>(),
			"fx": self.fx.iter().map(PresetParam::to_json).collect::<Vec<_>>(),
		})
	}
}

/// The sound now as a preset; `now`: its creation time (None: now).
pub fn make_preset(name: &str, voice_name: &str, state: &BTreeMap<i32, Vec<Param>>, now: Option<SystemTime>) -> Preset {
	let strip = |t: i32| -> Vec<PresetParam> {
		state.get(&t).map_or(Vec::new(), |l| {
			l.iter()
				.map(|p| PresetParam {
					index: p.index,
					name: p.name.clone(),
					group: p.group.clone(),
					value: p.value,
					min: p.min,
					max: p.max,
					kind: p.kind,
				})
				.collect()
		})
	};
	Preset {
		name: name.into(),
		voice: voice_name.into(),
		engine: voice_name.split(':').next().unwrap_or("").to_string(),
		created: Civil::from_system_time(now.unwrap_or_else(SystemTime::now)).iso8601(),
		params: strip(Target::VOICE),
		fx: strip(Target::FX),
	}
}

/// What is wrong with a preset's JSON, or None.
pub fn validate_preset(p: &Value) -> Option<String> {
	let Some(m) = p.as_object() else { return Some("not an object".into()) };
	if m.get("name").and_then(Value::as_str).is_none_or(|n| n.trim().is_empty()) {
		return Some("missing name".into());
	}
	if m.get("voice").and_then(Value::as_str).is_none_or(str::is_empty) {
		return Some("missing voice".into());
	}
	for key in ["params", "fx"] {
		let Some(l) = m.get(key).and_then(Value::as_array) else { return Some(format!("missing {key}")) };
		for q in l {
			let ok = q.get("name").is_some_and(Value::is_string) && q.get("value").and_then(Value::as_f64).is_some_and(f64::is_finite);
			if !ok {
				return Some(format!("bad entry in {key}"));
			}
		}
	}
	None
}

/// The valid presets of a file, and the errors.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedPresets {
	pub presets: Vec<Preset>,
	pub errors: Vec<String>,
}

/// One preset or a collection; returns the valid presets and the errors.
pub fn parse_preset_file(text: &str) -> ParsedPresets {
	let data: Value = match serde_json::from_str(text) {
		Ok(d) => d,
		Err(e) => return ParsedPresets { presets: Vec::new(), errors: vec![format!("not JSON: {e}")] },
	};
	let list: Vec<Value> = match &data {
		Value::Array(a) => a.clone(),
		Value::Object(m) if m.get("format").and_then(Value::as_str) == Some(COLLECTION_FORMAT) => {
			m.get("presets").and_then(Value::as_array).cloned().unwrap_or_default()
		}
		_ => vec![data.clone()],
	};
	let mut out = ParsedPresets::default();
	for p in &list {
		if let Some(err) = validate_preset(p) {
			let name = p.as_object().map_or("preset".to_string(), |m| match m.get("name") {
				Some(Value::String(s)) => s.clone(),
				Some(Value::Null) | None => "preset".into(),
				Some(v) => v.to_string(),
			});
			out.errors.push(format!("{name}: {err}"));
			continue;
		}
		let voice = p["voice"].as_str().unwrap_or_default().to_string();
		let list = |k: &str| p[k].as_array().map_or(Vec::new(), |l| l.iter().filter_map(PresetParam::from_json).collect());
		out.presets.push(Preset {
			name: p["name"].as_str().unwrap_or_default().to_string(),
			engine: p
				.get("engine")
				.and_then(Value::as_str)
				.map_or_else(|| voice.split(':').next().unwrap_or("").to_string(), str::to_string),
			created: p.get("created").and_then(Value::as_str).unwrap_or("").to_string(),
			params: list("params"),
			fx: list("fx"),
			voice,
		});
	}
	out
}

pub fn collection_json(presets: &[Preset]) -> String {
	let v = json!({
		"format": COLLECTION_FORMAT,
		"version": 1,
		"exported": Civil::now().iso8601(),
		"presets": presets.iter().map(Preset::to_json).collect::<Vec<_>>(),
	});
	serde_json::to_string_pretty(&v).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// C export: arrays in EngineParams index order, one value per line with its name

/// The shortest decimal that rounds to the same float32, with a C float suffix.
pub fn c_float(x: f64) -> String {
	let v = to_float32(x);
	if !v.is_finite() {
		return "0.0f".into();
	}
	let mut s = double_to_string(v);
	for d in 1..=9 {
		let Ok(t) = to_precision(v, d).parse::<f64>() else { continue };
		if to_float32(t) == v {
			s = shortest(t);
			break;
		}
	}
	if !s.contains(['.', 'e', 'E']) {
		s += ".0";
	}
	format!("{s}f")
}

/// like JS String(number): 0.1, 46, 1e-7 (Dart's double.toString follows the same algorithm,
/// except that it writes integral values as 46.0)
fn shortest(t: f64) -> String {
	if t == t.trunc() && t.abs() < 1e21 { format!("{}", t as i64) } else { double_to_string(t) }
}

re!(NON_IDENT, r"[^a-z0-9]+");
re!(EDGE_UNDERSCORES, r"^_+|_+$");

pub fn c_ident(name: &str) -> String {
	let lower = name.to_lowercase();
	let id = NON_IDENT.replace_all(&lower, "_");
	let mut id = EDGE_UNDERSCORES.replace_all(&id, "").into_owned();
	if id.starts_with(|c: char| c.is_ascii_digit()) {
		id = format!("p_{id}");
	}
	if id.is_empty() { "preset".into() } else { id }
}

pub fn preset_to_c(preset: &Preset) -> String {
	let id = c_ident(&preset.name);
	let engine = &preset.engine;
	let date = if preset.created.len() >= 10 { &preset.created[..10] } else { "" };
	let mut lines = vec![
		format!("// Striso Live preset \"{}\" for {engine} (made from {}), {date}", preset.name.replace('"', "'"), preset.voice)
			.trim_end()
			.to_string(),
		format!("// Values in strisy::EngineParams<{engine}::Engine> index order; apply each with"),
		"//   *strisy::EngineParams<E>::ptr(e, i) = v; strisy::EngineParams<E>::changed(e, i);".to_string(),
	];
	let mut block = |list: &[PresetParam], arr: String, label: &str| {
		let mut sorted = list.to_vec();
		sorted.sort_by_key(|p| p.index);
		if sorted.is_empty() {
			lines.push(format!("// (no {label} parameters)"));
			return;
		}
		let w = sorted.iter().map(|p| c_float(p.value).chars().count()).chain([4]).max().unwrap_or(4) + 1;
		lines.push(format!("static const float {arr}[{}] = {{", sorted.len()));
		let mut group: Option<&str> = None;
		for p in &sorted {
			if group != Some(p.group.as_str()) {
				group = Some(p.group.as_str());
				lines.push(format!("\t// {}", p.group));
			}
			let v = format!("{},", c_float(p.value));
			lines.push(format!("\t{v:<width$}// {:>2} {}", p.index, p.name, width = w + 1));
		}
		lines.push("};".into());
	};
	block(&preset.params, format!("preset_{id}_{}", c_ident(engine)), "voice");
	block(&preset.fx, format!("preset_{id}_fx"), "effects");
	format!("{}\n", lines.join("\n"))
}

// ---------------------------------------------------------------------------------------------
// display

pub fn format_value(min: f64, max: f64, kind: i32, v: f64) -> String {
	if kind == Kind::ON_OFF {
		return if v >= 0.5 { "on" } else { "off" }.into();
	}
	if kind == Kind::INTEGER {
		return format!("{}", v.round() as i64);
	}
	let (a, span) = (v.abs(), (max - min).abs());
	let mut d = if span >= 100.0 {
		0
	} else if span >= 10.0 {
		1
	} else if span >= 1.0 {
		2
	} else {
		3
	};
	if a >= 1000.0 {
		d = 0;
	}
	let s = to_fixed(v, d);
	re!(NEG_ZERO, r"^-0(\.0*)?$");
	if NEG_ZERO.is_match(&s) { s[1..].to_string() } else { s }
}

pub fn format_param(p: &Param, v: Option<f64>) -> String {
	format_value(p.min, p.max, p.kind, v.unwrap_or(p.value))
}
