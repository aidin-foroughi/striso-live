//! Live instrument state from the key stream: per key pressure, velocity and tilt, strikes and
//! releases, peaks, control buttons, motion sensor and a best-effort transposition from the octave
//! buttons.
use crate::layout::KeyLayout;
use crate::protocol::{ACC_PER_G, FULL_SCALE, GYRO_FULL, Src};

/// Pressure hysteresis for showing a key as pressed (full scale 1): the board also streams frames
/// for untouched keys (hundreds per second), so noise near zero must not light a key.
pub const ON_LEVEL: f64 = 0.004;
pub const OFF_LEVEL: f64 = 0.001;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
	pub ax: f64,
	pub ay: f64,
	pub az: f64,
	pub abs: f64,
	pub gx: f64,
	pub gy: f64,
	pub gz: f64,
	pub t: f64,
}

impl Default for Motion {
	fn default() -> Self {
		Self { ax: 0.0, ay: 0.0, az: 1.0, abs: 1.0, gx: 0.0, gy: 0.0, gz: 0.0, t: -1e9 }
	}
}

/// A key's press or release: its button id and the time (ms).
pub type KeyListener = Box<dyn FnMut(i32, f64)>;
/// A control button: its id, down now, down before.
pub type ControlListener = Box<dyn FnMut(i32, bool, bool)>;

pub struct LiveState {
	// per button id, sized by the board's key layout (no layout yet: no keys)
	/// shown pressure: 0 unless the key is on
	pub pres: Vec<f32>,
	/// pressure as received
	pub raw: Vec<f32>,
	pub down: Vec<u8>,
	pub on_t: Vec<f64>,
	/// highest pressure of the press in progress
	pub peak: Vec<f32>,
	/// highest pressure of the last finished press
	pub last_peak: Vec<f32>,
	pub last_peak_t: Vec<f64>,
	pub vpres: Vec<f32>,
	pub x: Vec<f32>,
	pub y: Vec<f32>,
	pub strike_t: Vec<f64>,
	pub strike_a: Vec<f32>,
	pub release_t: Vec<f64>,
	pub release_a: Vec<f32>,
	layout: Option<KeyLayout>,

	pub controls: [u8; 16],
	pub control_t: [f64; 16],
	pub motion: Motion,
	/// semitones
	pub transpose: i32,
	/// spelling shift on the line of fifths (a semitone up is 5 fifths down)
	pub transpose_fifths: i32,
	pub messages: u64,
	pub rate: f64,
	rate_count: u64,
	rate_t: f64,
	pub press_listeners: Vec<KeyListener>,
	pub release_listeners: Vec<KeyListener>,
	pub control_listeners: Vec<ControlListener>,
}

impl Default for LiveState {
	fn default() -> Self {
		Self::new(None)
	}
}

impl LiveState {
	pub fn new(layout: Option<KeyLayout>) -> Self {
		let mut s = Self {
			pres: Vec::new(),
			raw: Vec::new(),
			down: Vec::new(),
			on_t: Vec::new(),
			peak: Vec::new(),
			last_peak: Vec::new(),
			last_peak_t: Vec::new(),
			vpres: Vec::new(),
			x: Vec::new(),
			y: Vec::new(),
			strike_t: Vec::new(),
			strike_a: Vec::new(),
			release_t: Vec::new(),
			release_a: Vec::new(),
			layout: None,
			controls: [0; 16],
			control_t: [-1e9; 16],
			motion: Motion::default(),
			transpose: 0,
			transpose_fifths: 0,
			messages: 0,
			rate: 0.0,
			rate_count: 0,
			rate_t: 0.0,
			press_listeners: Vec::new(),
			release_listeners: Vec::new(),
			control_listeners: Vec::new(),
		};
		s.set_layout(layout);
		s
	}

	/// The board's keys as it reports them (StcG); None until a board (or the last one, remembered)
	/// has. Key messages for buttons beyond its button count are dropped.
	pub fn layout(&self) -> Option<&KeyLayout> {
		self.layout.as_ref()
	}

	pub fn set_layout(&mut self, l: Option<KeyLayout>) {
		let n = l.as_ref().map_or(0, |l| l.buttons.max(0) as usize);
		self.layout = l;
		if n == self.pres.len() {
			return;
		}
		self.pres = vec![0.0; n];
		self.raw = vec![0.0; n];
		self.down = vec![0; n];
		self.on_t = vec![-1e9; n];
		self.peak = vec![0.0; n];
		self.last_peak = vec![0.0; n];
		self.last_peak_t = vec![-1e9; n];
		self.vpres = vec![0.0; n];
		self.x = vec![0.0; n];
		self.y = vec![0.0; n];
		self.strike_t = vec![-1e9; n];
		self.strike_a = vec![0.0; n];
		self.release_t = vec![-1e9; n];
		self.release_a = vec![0.0; n];
	}

	pub fn clear(&mut self) {
		self.pres.fill(0.0);
		self.raw.fill(0.0);
		self.down.fill(0);
		self.vpres.fill(0.0);
		self.x.fill(0.0);
		self.y.fill(0.0);
		self.controls = [0; 16];
	}

	/// Every stream message; `v` holds 14 bit ints (a reused array), `n` of them count. `now` in
	/// milliseconds.
	pub fn apply(&mut self, src: i32, id: i32, v: &[i32], n: usize, now: f64) {
		self.messages += 1;
		self.rate_count += 1;
		let fs = FULL_SCALE as f64;
		if src == Src::DIS && n == 4 && id >= 0 && (id as usize) < self.pres.len() && v.len() >= 4 {
			let i = id as usize;
			// older firmware sent pressure / 2^11 unclamped, so 1.0 and more wrapped to negative
			let pv = if v[0] < -2048 { v[0] + 16384 } else { v[0] };
			let r = pv as f64 / fs;
			let vp = v[1] as f64 / fs;
			let was = self.down[i] == 1;
			let on = if was { r > OFF_LEVEL } else { r >= ON_LEVEL };
			self.raw[i] = r as f32;
			if on && r > self.peak[i] as f64 {
				self.peak[i] = r as f32;
			}
			if on && !was {
				self.on_t[i] = now;
				for f in &mut self.press_listeners {
					f(id, now);
				}
				self.strike_t[i] = now;
				self.strike_a[i] = vp.max(0.15) as f32;
			} else if on && vp > 0.25 && vp > self.vpres[i] as f64 + 0.15 && now - self.strike_t[i] > 90.0 {
				// a new strike while held
				self.strike_t[i] = now;
				self.strike_a[i] = vp as f32;
			} else if !on && was {
				self.last_peak[i] = self.peak[i];
				self.last_peak_t[i] = now;
				self.peak[i] = 0.0;
				for f in &mut self.release_listeners {
					f(id, now);
				}
				self.release_t[i] = now;
				self.release_a[i] = (-vp).clamp(0.1, 1.0) as f32;
			}
			self.down[i] = u8::from(on);
			self.pres[i] = if on { r as f32 } else { 0.0 };
			self.vpres[i] = if on || was { vp as f32 } else { 0.0 };
			self.x[i] = if on { (v[2] as f64 / fs) as f32 } else { 0.0 };
			self.y[i] = if on { (v[3] as f64 / fs) as f32 } else { 0.0 };
		} else if src == Src::CONTROL && n >= 1 && (0..16).contains(&id) && !v.is_empty() {
			let i = id as usize;
			let is_down = v[0] != 0;
			let before = self.controls[i] == 1;
			self.controls[i] = u8::from(is_down);
			self.control_t[i] = now;
			for f in &mut self.control_listeners {
				f(id, is_down, before);
			}
		} else if src == Src::ACCEL && n == 7 && v.len() >= 7 {
			let a = ACC_PER_G as f64;
			let g = GYRO_FULL as f64;
			self.motion = Motion {
				ax: v[0] as f64 / a,
				ay: v[1] as f64 / a,
				az: v[2] as f64 / a,
				abs: v[3] as f64 / a,
				gx: v[4] as f64 / g,
				gy: v[5] as f64 / g,
				gz: v[6] as f64 / g,
				t: now,
			};
		}
	}

	/// The transposition as the board reports it (StcY transpose, in semitones): the labels follow
	/// it. A semitone moves the spelling 5 fifths down (D -> Eb -> E), as the firmware's semitone
	/// step is 3 octaves less 5 fifths; kept in a sane range.
	pub fn set_transpose(&mut self, semitones: i32) {
		self.transpose = semitones;
		let mut f = -5 * semitones.rem_euclid(12);
		while f > 5 {
			f -= 12;
		}
		while f < -6 {
			f += 12;
		}
		self.transpose_fifths = f;
	}

	pub fn reset_transpose(&mut self) {
		self.transpose = 0;
		self.transpose_fifths = 0;
	}

	pub fn tick_rate(&mut self, now: f64) {
		if now - self.rate_t >= 500.0 {
			let dt = if now - self.rate_t == 0.0 { 1.0 } else { now - self.rate_t };
			self.rate = self.rate_count as f64 * 1000.0 / dt;
			self.rate_count = 0;
			self.rate_t = now;
		}
	}

	pub fn active_count(&self) -> usize {
		self.down.iter().map(|&d| d as usize).sum()
	}
}
