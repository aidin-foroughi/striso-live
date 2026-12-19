//! Morph pad model: up to four captured sounds in the corners of an XY pad. The puck's position
//! blends every parameter between them (bilinear; integer and on/off parameters snap). The puck
//! follows the hand, an orbit, or the instrument's tilt.
use serde_json::{Value, json};
use striso_proto::params::{CORNER_POS, Snapshot, corner_weights};

pub const CORNER_COLORS: [u32; 4] = [0xF4D27A, 0xFF8A65, 0x8FDCEC, 0xB9A3FF];
pub const CORNER_LETTERS: [&str; 4] = ["A", "B", "C", "D"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphMode {
	Hand,
	Orbit,
	Tilt,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Corner {
	pub snap: Snapshot,
	pub name: String,
	pub at: i64,
}

impl Corner {
	pub fn voice(&self) -> &str {
		&self.snap.voice
	}

	pub fn to_json(&self) -> Value {
		let mut j = self.snap.to_json();
		if let Some(m) = j.as_object_mut() {
			m.insert("name".into(), self.name.clone().into());
			m.insert("at".into(), self.at.into());
		}
		j
	}

	pub fn from_json(j: &Value) -> Option<Corner> {
		let m = j.as_object()?;
		let snap = Snapshot::from_json(j)?;
		Some(Corner {
			snap,
			name: m.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
			at: m.get("at").and_then(Value::as_f64).map(|x| x as i64).unwrap_or(0),
		})
	}
}

/// The puck's motion source: the instrument's tilt (ax, ay, |a|) and whether it is fresh.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MorphMotion {
	pub ax: f64,
	pub ay: f64,
	pub abs: f64,
	pub fresh: bool,
}

/// The host side: capture the current sound, apply blended values, the current voice, motion.
pub trait MorphHost {
	fn morph_capture(&self) -> Option<Snapshot>;
	fn morph_apply(&self, weights: Option<&[f64]>, corners: Option<&[Option<Snapshot>]>, phase: &str, key: Option<&str>);
	fn morph_voice(&self) -> String;
	fn morph_motion(&self) -> MorphMotion;
	fn morph_save(&self, voice: &str, state: Value);
	/// milliseconds on the host's clock
	fn morph_now(&self) -> f64;
}

pub struct MorphModel {
	pub corners: [Option<Corner>; 4],
	pub u: f64,
	pub v: f64,
	pub tu: f64,
	pub tv: f64,
	pub mode: MorphMode,
	pub speed: f64,
	pub phase: f64,
	pub trail: Vec<(f64, f64)>,
	pub dragging: bool,
	pub dirty: bool,
	pub include_fx: bool,
	pending_end: bool,
	pub weights: [f64; 4],
	key_end_at: f64,
}

impl Default for MorphModel {
	fn default() -> Self {
		Self {
			corners: [None, None, None, None],
			u: 0.5,
			v: 0.5,
			tu: 0.5,
			tv: 0.5,
			mode: MorphMode::Hand,
			speed: 0.3,
			phase: 0.0,
			trail: Vec::new(),
			dragging: false,
			dirty: true,
			include_fx: true,
			pending_end: false,
			weights: [0.0; 4],
			key_end_at: -1.0,
		}
	}
}

impl MorphModel {
	pub fn filled(&self, voice: &str) -> [bool; 4] {
		std::array::from_fn(|i| self.corners[i].as_ref().is_some_and(|c| c.voice() == voice))
	}

	pub fn ready(&self, voice: &str) -> bool {
		self.filled(voice).iter().filter(|x| **x).count() >= 2
	}

	pub fn hint(&self, voice: &str) -> &'static str {
		match self.filled(voice).iter().filter(|x| **x).count() {
			n if n >= 2 => "Drag the puck to blend the corners.",
			1 => "Capture one more corner to start morphing.",
			_ => "Capture the current sound into two or more corners, change it in between.",
		}
	}

	pub fn load(&mut self, c: Option<[Option<Corner>; 4]>, pos: Option<(f64, f64)>) {
		self.corners = c.unwrap_or_default();
		if let Some((u, v)) = pos {
			self.u = u;
			self.tu = u;
			self.v = v;
			self.tv = v;
		}
		self.dirty = true;
	}

	pub fn set_mode(&mut self, m: MorphMode) {
		self.mode = m;
		self.dirty = true;
	}

	pub fn capture(&mut self, host: &dyn MorphHost, k: usize) {
		let Some(snap) = host.morph_capture() else { return };
		let name = if snap.label.is_empty() { CORNER_LETTERS[k].to_string() } else { snap.label.clone() };
		let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
		self.corners[k] = Some(Corner { snap, name, at });
		self.save(host);
		self.dirty = true;
	}

	pub fn clear(&mut self, host: &dyn MorphHost, k: usize) {
		self.corners[k] = None;
		self.save(host);
		self.dirty = true;
	}

	fn save(&self, host: &dyn MorphHost) {
		let corners: Vec<Value> = self.corners.iter().map(|c| c.as_ref().map_or(Value::Null, Corner::to_json)).collect();
		host.morph_save(&host.morph_voice(), json!({"corners": corners, "pos": [self.u, self.v]}));
	}

	// pointer and keys ---------------------------------------------------------------------------

	pub fn drag_start(&mut self, host: &dyn MorphHost, pu: f64, pv: f64) {
		if !self.ready(&host.morph_voice()) {
			return;
		}
		self.set_mode(MorphMode::Hand);
		self.dragging = true;
		self.tu = pu.clamp(0.0, 1.0);
		self.tv = pv.clamp(0.0, 1.0);
		host.morph_apply(None, None, "begin", None);
	}

	pub fn drag_move(&mut self, pu: f64, pv: f64) {
		if !self.dragging {
			return;
		}
		self.tu = pu.clamp(0.0, 1.0);
		self.tv = pv.clamp(0.0, 1.0);
	}

	pub fn drag_end(&mut self, host: &dyn MorphHost) {
		if !self.dragging {
			return;
		}
		self.dragging = false;
		self.pending_end = true;
		self.save(host);
	}

	pub fn nudge(&mut self, host: &dyn MorphHost, du: f64, dv: f64) {
		if !self.ready(&host.morph_voice()) {
			return;
		}
		self.set_mode(MorphMode::Hand);
		self.tu = (self.tu + du).clamp(0.0, 1.0);
		self.tv = (self.tv + dv).clamp(0.0, 1.0);
		host.morph_apply(None, None, "begin", Some("morph-keys"));
		self.key_end_at = host.morph_now() + 600.0;
	}

	pub fn go_corner(&mut self, host: &dyn MorphHost, k: usize) {
		if !self.filled(&host.morph_voice())[k] {
			return self.capture(host, k);
		}
		self.set_mode(MorphMode::Hand);
		self.tu = CORNER_POS[k].0;
		self.tv = CORNER_POS[k].1;
		host.morph_apply(None, None, "begin", Some(&format!("corner-{k}")));
		self.pending_end = true;
	}

	/// One animation frame; returns true when the pad should repaint.
	pub fn frame(&mut self, host: &dyn MorphHost, _now: f64, dt: f64) -> bool {
		if self.key_end_at >= 0.0 && host.morph_now() >= self.key_end_at {
			self.key_end_at = -1.0;
			self.pending_end = true;
			self.save(host);
		}
		let voice = host.morph_voice();
		let is_ready = self.ready(&voice);
		let mut moving = false;
		if is_ready && self.mode == MorphMode::Orbit {
			self.phase += (dt / 1000.0) * self.speed;
			let a = self.phase * std::f64::consts::PI * 2.0;
			self.tu = 0.5 + 0.46 * a.sin();
			self.tv = 0.5 + 0.46 * (a * 1.5 + 0.7).sin();
		} else if is_ready && self.mode == MorphMode::Tilt {
			let m = host.morph_motion();
			if m.fresh {
				let a = m.abs.max(0.1);
				self.tu = (0.5 + (m.ax / a) * 1.6).clamp(0.0, 1.0);
				self.tv = (0.5 - (m.ay / a) * 1.6).clamp(0.0, 1.0);
			}
		}
		let k = 1.0 - (-dt / if self.mode == MorphMode::Hand { 45.0 } else { 90.0 }).exp();
		let (du, dv) = (self.tu - self.u, self.tv - self.v);
		if du.abs() > 1e-4 || dv.abs() > 1e-4 {
			self.u += du * k;
			self.v += dv * k;
			moving = true;
		} else if self.u != self.tu || self.v != self.tv {
			self.u = self.tu;
			self.v = self.tv;
			moving = true;
		}
		if is_ready && moving {
			let f = self.filled(&voice);
			self.weights = corner_weights(self.u, self.v, &f);
			let snaps: Vec<Option<Snapshot>> =
				(0..4).map(|i| if f[i] { self.corners[i].as_ref().map(|c| c.snap.clone()) } else { None }).collect();
			host.morph_apply(Some(&self.weights), Some(&snaps), if self.mode == MorphMode::Hand { "change" } else { "auto" }, None);
		}
		if self.pending_end && !moving {
			self.pending_end = false;
			host.morph_apply(None, None, "end", None);
		}
		self.trail.push((self.u, self.v));
		if self.trail.len() > 36 {
			self.trail.remove(0);
		}
		if !moving && !self.dirty && !self.dragging {
			return false;
		}
		self.dirty = false;
		true
	}
}
