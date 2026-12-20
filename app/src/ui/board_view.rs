//! The instrument (DESIGN.md 4.1 and 5): a dark plate with slightly lighter discs at rest, light
//! while playing. Scale shows in rims and label strength, never fills; pressure is a warm fill
//! from the tilt point with a halo; one thrown ring per strike. Overlays: the key equalizer and
//! the settings keys. The keys are the board's own (its key layout, StcG); before any board has
//! reported there are none, only the plate.
//!
//! The whole board is painted each frame from the controller's state (GPUI keeps the shaped
//! labels between frames); [`BoardAnim`] smooths what the board reports (pressure up in ~16 ms,
//! down in ~110 ms, tilt in ~30 ms) and says when anything still moves, so the app's frame loop
//! runs at 60 Hz only while something does.
use std::f32::consts::PI;
use std::rc::Rc;
use std::time::Instant;

use gpui::prelude::*;
use gpui::{
	AnyElement, App, Bounds, Context, CursorStyle, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Window, canvas, div,
};
use striso_proto::harmony::{
	BarryHarrisRole, ChordRole, Harmony, HarmonyKind, KeyRelation, MusicKey, TonalFunction, barry_harris_role, chord_role, degree_label,
	key_relation, pc_of, scale_degree, solfege, tonal_function,
};
use striso_proto::layout::{ControlButton, ControlFunction, ControlShape, Face, KeyInfo, KeyLayout, Plate};
use striso_proto::live_state::LiveState;
use striso_proto::protocol::Target;
use striso_proto::tuning::cents_text;

use super::accidentals::draw_qt_label;
use super::paint::{P, Painter, fade, lerp, lighter};
use super::{Drag, DragMove, Screen};
use crate::controller::{AppController, KeyColour, Names, St};
use crate::theme::{self, alpha, c};

/// The smoothed key display state, advanced once per painted frame; where the board was drawn,
/// and the key or control held by the pointer.
pub struct BoardAnim {
	pub dp: Vec<f32>,
	pub dx: Vec<f32>,
	pub dy: Vec<f32>,
	last: Option<Instant>,
	/// something moved in the last frame (keys fading, strikes, the sweep, a pulse)
	pub busy: bool,
	/// where the board's canvas was drawn last
	pub bounds: Option<Bounds<Pixels>>,
	pub pointer: Option<Held>,
	/// the time the last frame's paint took (µs; the tests read it)
	pub paint_us: u128,
}

/// A key (or control) held down by the pointer: since when, its tilt.
#[derive(Clone, Copy, Debug)]
pub struct Held {
	pub key: Option<i32>,
	pub control: Option<i32>,
	pub t0: f64,
	pub x: f32,
	pub y: f32,
}

impl Default for BoardAnim {
	fn default() -> Self {
		Self { dp: Vec::new(), dx: Vec::new(), dy: Vec::new(), last: None, busy: true, bounds: None, pointer: None, paint_us: 0 }
	}
}

/// The board's place in its bounds: millimetres to pixels, its plate centred, 8 px in.
#[derive(Clone, Copy, Debug)]
pub struct Geo {
	pub s: f32,
	pub ox: f32,
	pub oy: f32,
}

impl Geo {
	pub fn of(b: Bounds<Pixels>, plate: &Plate) -> Self {
		let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
		let (pw, ph) = ((plate.x1 - plate.x0) as f32, (plate.y1 - plate.y0) as f32);
		let pad = 8.0;
		let s = ((w - 2.0 * pad) / pw).min((h - 2.0 * pad) / ph).max(0.01);
		let ox = f32::from(b.origin.x) + w / 2.0 - ((plate.x0 + plate.x1) as f32 / 2.0) * s;
		let oy = f32::from(b.origin.y) + h / 2.0 + ((plate.y0 + plate.y1) as f32 / 2.0) * s;
		Self { s, ox, oy }
	}
	pub fn px(&self, x: f64) -> f32 {
		self.ox + x as f32 * self.s
	}
	pub fn py(&self, y: f64) -> f32 {
		self.oy - y as f32 * self.s
	}
	pub fn at(&self, x: f64, y: f64) -> P {
		(self.px(x), self.py(y))
	}
}

/// A key or a control under a point of the board, with the point's offset from the key's centre
/// in key radii.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
	pub key: Option<i32>,
	pub control: Option<i32>,
	pub dx: f32,
	pub dy: f32,
}

pub fn hit(layout: Option<&KeyLayout>, b: Bounds<Pixels>, p: Point<Pixels>) -> Option<Hit> {
	let layout = layout?;
	let g = Geo::of(b, &layout.face.plate);
	let x = ((f32::from(p.x) - g.ox) / g.s) as f64;
	let y = (-(f32::from(p.y) - g.oy) / g.s) as f64;
	let kr = layout.face.key_radius;
	for k in &layout.board_keys {
		let (dx, dy) = (x - k.x, y - k.y);
		if dx * dx + dy * dy <= kr * kr * 1.1 {
			return Some(Hit { key: Some(k.id), control: None, dx: (dx / kr) as f32, dy: (dy / kr) as f32 });
		}
	}
	for c in &layout.face.controls {
		if ((x - c.x).powi(2) + (y - c.y).powi(2)).sqrt() < 7.0 {
			return Some(Hit { key: None, control: Some(c.id), dx: 0.0, dy: 0.0 });
		}
	}
	None
}

/// The centre of key `id` on a board drawn in `b` (the tests click it).
pub fn key_center(layout: &KeyLayout, b: Bounds<Pixels>, id: i32) -> Option<P> {
	let k = layout.board_keys.iter().find(|k| k.id == id)?;
	Some(Geo::of(b, &layout.face.plate).at(k.x, k.y))
}

fn heat(p: f32, a: f32) -> Hsla {
	alpha(theme::heat(p), a.clamp(0.0, 1.0))
}

/// text1 at an opacity
fn t(a: f32) -> Hsla {
	theme::t(a)
}

/// The look of a key at rest.
#[derive(Clone, Copy)]
struct Look {
	rim: Option<Hsla>,
	rim_w: f32,
	label: Hsla,
	dash: bool,
}

/// What the painter needs from the screen for one frame.
pub struct Frame {
	pub layout: Option<KeyLayout>,
	pub key: Option<MusicKey>,
	pub names: Names,
	pub colour: KeyColour,
	pub held_chord: Option<Harmony>,
	pub hover: i32,
	pub hover_control: i32,
	pub hoverable: bool,
	pub overlays: bool,
	pub label_scale: f32,
	pub reduced: bool,
}

impl Screen {
	/// The board, dimmed while nothing plays (45%) or saving (60%), with the invite over it.
	/// `overlays`: Setup's key equalizer and settings keys; `label_scale`: bigger labels (stage).
	pub fn board_stage(&mut self, overlays: bool, label_scale: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let saving = self.ctl.st().saving;
		let opacity = if saving {
			0.6
		} else if self.ctl.connected() {
			1.0
		} else {
			0.45
		};
		let board = self.board_view(overlays, label_scale, window, cx);
		let mut stack = div().size_full().relative().child(div().absolute().size_full().opacity(opacity).child(board));
		if !saving {
			stack = stack.child(div().absolute().size_full().child(self.invite_card(window, cx)));
		}
		stack.into_any_element()
	}

	/// The board's canvas and its pointer: hover, a click selects (the key equalizer, the settings
	/// keys) or plays by hand (Virtual), a held key swells.
	pub fn board_view(&mut self, overlays: bool, label_scale: f32, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		// what moved last frame keeps the frame loop at 60 Hz
		let anim = self.play.board.clone();
		self.play.animating = anim.borrow().busy || anim.borrow().pointer.is_some();
		let ctl = self.ctl.clone();
		let clickable = self.board_clickable(overlays);
		let (key, names, colour) = {
			let st = self.ctl.st();
			(st.current_key.clone(), st.names, st.colour)
		};
		let frame = Frame {
			layout: self.ctl.key_layout(),
			key,
			names,
			colour,
			held_chord: held_chord(&self.ctl),
			hover: self.play.hover,
			hover_control: self.play.hover_control,
			hoverable: overlays || self.ctl.playable(),
			overlays,
			label_scale,
			reduced: self.ctl.options.reduced_motion,
		};
		let a2 = anim.clone();
		let board = canvas(
			|_, _, _| (),
			move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
				let t0 = Instant::now();
				let mut an = a2.borrow_mut();
				an.bounds = Some(b);
				let mut p = Painter { window, cx };
				paint_board(&mut p, &ctl, &frame, &mut an, b);
				an.paint_us = t0.elapsed().as_micros();
			},
		)
		.size_full();
		div()
			.id("board")
			.size_full()
			.when(clickable, |el| el.cursor(CursorStyle::PointingHand))
			.on_mouse_move(cx.listener(move |s: &mut Screen, e: &MouseMoveEvent, _, cx| s.board_hover(e.position, cx)))
			.on_hover(cx.listener(|s: &mut Screen, on: &bool, _, cx| {
				if !*on && (s.play.hover >= 0 || s.play.hover_control >= 0) {
					s.play.hover = -1;
					s.play.hover_control = -1;
					cx.notify();
				}
			}))
			.on_mouse_down(
				MouseButton::Left,
				cx.listener(move |s: &mut Screen, e: &MouseDownEvent, window, cx| s.board_down(e.position, overlays, window, cx)),
			)
			.child(board)
			.into_any_element()
	}

	/// The pointer is on something a click does: a key played by hand or the key equalizer, a
	/// switch key in the settings overlay, a control button.
	fn board_clickable(&self, overlays: bool) -> bool {
		if self.play.hover_control >= 0 {
			return self.ctl.playable() || overlays;
		}
		if self.play.hover < 0 {
			return false;
		}
		if overlays && self.ctl.st().settings_on {
			let sw = self.ctl.st().settings_layout.get(self.play.hover).is_some_and(|f| f.switchable);
			return sw && self.ctl.can_send();
		}
		self.ctl.playable() || overlays
	}

	/// The pointer at `at` over the board: the key or control under it (the hover readout follows).
	pub fn board_hover(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
		let Some(b) = self.play.board.borrow().bounds else { return };
		let layout = self.ctl.key_layout();
		let h = hit(layout.as_ref(), b, at);
		let (hk, hc) = (h.and_then(|h| h.key).unwrap_or(-1), h.and_then(|h| h.control).unwrap_or(-1));
		if hk != self.play.hover || hc != self.play.hover_control {
			self.play.hover = hk;
			self.play.hover_control = hc;
			cx.notify();
		}
		let mut an = self.play.board.borrow_mut();
		if let (Some(p), Some(h)) = (an.pointer.as_mut(), h)
			&& p.key.is_some()
			&& h.key == p.key
		{
			p.x = h.dx.clamp(-1.0, 1.0);
			p.y = h.dy.clamp(-1.0, 1.0);
		}
	}

	fn board_down(&mut self, at: Point<Pixels>, overlays: bool, window: &mut Window, cx: &mut Context<Self>) {
		let Some(b) = self.play.board.borrow().bounds else { return };
		let layout = self.ctl.key_layout();
		let h = hit(layout.as_ref(), b, at);
		if let Some(k) = h.and_then(|h| h.key)
			&& self.ctl.board_select(k, overlays)
		{
			cx.notify();
			return;
		}
		cx.notify();
		let (Some(h), Some(board)) = (h, self.ctl.play_board()) else { return };
		if !self.ctl.playable() {
			return;
		}
		let now = self.ctl.clock_ms();
		if let Some(k) = h.key {
			self.play.board.borrow_mut().pointer = Some(Held { key: Some(k), control: None, t0: now, x: h.dx, y: h.dy });
			board.press(k, 0.3, h.dx as f64, h.dy as f64, 0.7);
		} else if let Some(c) = h.control {
			self.play.board.borrow_mut().pointer = Some(Held { key: None, control: Some(c), t0: now, x: 0.0, y: 0.0 });
			board.control(c, true);
		}
		self.play.animating = true;
		let on_move: DragMove = Rc::new(|s, at, _, _, cx| s.board_hover(at, cx));
		let on_up: DragMove = Rc::new(|s, _, _, _, cx| {
			let held = s.play.board.borrow_mut().pointer.take();
			if let (Some(p), Some(board)) = (held, s.ctl.play_board()) {
				if let Some(k) = p.key {
					board.release(k, 0.25);
				} else if let Some(c) = p.control {
					board.control(c, false);
				}
			}
			cx.notify();
		});
		self.start_drag(Drag::Pointer { on_move, on_up }, at, window, cx);
	}
}

/// The chord held right now, when it is one (the chord colouring follows it).
pub fn held_chord(ctl: &AppController) -> Option<Harmony> {
	let h = ctl.harmony();
	let a = h.shown.as_ref()?;
	(!h.released && a.kind == HarmonyKind::Chord).then(|| a.clone())
}

/// The degree colour (1..7) of a spelled note in a key, else None.
pub fn degree_colour(key: Option<&MusicKey>, tpc: i32) -> Option<u32> {
	let key = key?;
	if !key.tpcs.contains(&tpc) {
		return None;
	}
	theme::DEGREES.get((scale_degree(key, tpc).deg - 1).max(0) as usize).copied()
}

pub fn chord_colour(r: ChordRole) -> u32 {
	match r {
		ChordRole::Root => theme::CHORD_ROOT,
		ChordRole::Third => theme::CHORD_THIRD,
		ChordRole::Fifth => theme::CHORD_FIFTH,
		ChordRole::Seventh => theme::CHORD_SEVENTH,
		ChordRole::Extension => theme::CHORD_EXTENSION,
	}
}

pub fn function_colour(f: TonalFunction) -> u32 {
	match f {
		TonalFunction::Tonic => theme::FUNCTION_TONIC,
		TonalFunction::Subdominant => theme::FUNCTION_SUBDOMINANT,
		TonalFunction::Dominant => theme::FUNCTION_DOMINANT,
	}
}

/// The rim colour of a key under the colour mode (None: the plain look). Colour goes in rims
/// only; the pressure fill stays the hero (DESIGN.md 5). Non-scale keys stay neutral, and the
/// colouring follows the spelled degrees, not the pitch.
fn colour_of(f: &Frame, tpc: i32) -> Option<u32> {
	let key = f.key.as_ref();
	match f.colour {
		KeyColour::Off => None,
		KeyColour::Chord => match &f.held_chord {
			Some(chord) => chord_role(chord, pc_of(tpc)).map(chord_colour),
			None => degree_colour(key, tpc),
		},
		KeyColour::Degree => degree_colour(key, tpc),
		KeyColour::Function => tonal_function(key, tpc).map(function_colour),
	}
}

fn base_look(f: &Frame, k: &KeyInfo, tpc: i32) -> Look {
	let Some(key) = f.key.as_ref() else {
		return Look { rim: None, rim_w: 0.0, label: t(if k.natural() { 0.70 } else { 0.42 }), dash: false };
	};
	let bh = barry_harris_role(Some(key), tpc);
	match key_relation(Some(key), tpc) {
		KeyRelation::Root => Look { rim: Some(c(theme::ACCENT)), rim_w: 1.5, label: c(theme::ACCENT), dash: false },
		KeyRelation::RootEnharmonic => {
			Look { rim: Some(alpha(theme::ACCENT, 0.5)), rim_w: 1.5, label: alpha(theme::ACCENT, 0.7), dash: false }
		}
		// Barry Harris: the sixth chord's tones solid, the diminished chord's dashed
		KeyRelation::InScale if bh == Some(BarryHarrisRole::Chord) => Look { rim: Some(t(0.42)), rim_w: 1.2, label: t(0.95), dash: false },
		KeyRelation::InScale if bh == Some(BarryHarrisRole::Dim) => Look { rim: Some(t(0.24)), rim_w: 1.0, label: t(0.68), dash: true },
		KeyRelation::InScale => Look { rim: Some(t(0.18)), rim_w: 1.0, label: t(0.85), dash: false },
		KeyRelation::Enharmonic => Look { rim: Some(t(0.09)), rim_w: 1.0, label: t(0.6), dash: false },
		_ => Look { rim: None, rim_w: 0.0, label: t(0.28), dash: false },
	}
}

fn look(f: &Frame, layout: &KeyLayout, k: &KeyInfo, fifths: i32) -> Look {
	let tpc = layout.key_tpc(k.id, fifths).unwrap_or(0);
	let base = base_look(f, k, tpc);
	let Some(col) = colour_of(f, tpc) else { return base };
	// a coloured rim replaces the grey one; the root keeps its accent; Barry Harris keeps its dashes
	let root = f.key.as_ref().is_some_and(|key| tpc == key.tonic) && f.colour != KeyColour::Chord;
	let chord = f.colour == KeyColour::Chord && f.held_chord.is_some();
	Look {
		rim: Some(if root { c(theme::ACCENT) } else { alpha(col, if chord { 0.95 } else { 0.8 }) }),
		rim_w: 1.5,
		label: base.label,
		dash: base.dash,
	}
}

/// Where a key's label goes: the board's size, the transposition.
struct LabelCtx<'a> {
	ctl: &'a AppController,
	f: &'a Frame,
	layout: &'a KeyLayout,
	board_width: f32,
	transpose: i32,
	fifths: i32,
}

/// One frame of the board as the board reports it (StcG; nothing before any board has): the
/// plate, the pitch axis, the keys at rest, the overlays, the controls, then what moves.
pub fn paint_board(p: &mut Painter, ctl: &AppController, f: &Frame, an: &mut BoardAnim, b: Bounds<Pixels>) {
	let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
	let Some(layout) = f.layout.as_ref() else {
		an.busy = false;
		return;
	};
	if w <= 0.0 || h <= 0.0 {
		return;
	}
	let face = &layout.face;
	let g = Geo::of(b, &face.plate);
	let r = face.key_radius as f32 * g.s;
	let now = ctl.clock_ms();
	let dt = an.last.map_or(16.0, |t| (t.elapsed().as_secs_f64() * 1000.0).min(100.0)) as f32;
	an.last = Some(Instant::now());
	press_held(ctl, an, now);

	let live = ctl.live();
	let board_width = paint_plate(p, &g, layout, live.transpose);
	let busy = smooth(an, f, layout, &live, dt, now);
	let (wave_t, led_pulse_t) = {
		let st = ctl.st();
		(st.wave_t, st.led_pulse_t)
	};
	let sweep_age = (now - wave_t) as f32;
	let pulse_age = (now - led_pulse_t) as f32;
	an.busy = busy || sweep_age < theme::SWEEP_MS as f32 + 400.0 || pulse_age < 800.0;

	let lc = LabelCtx { ctl, f, layout, board_width, transpose: live.transpose, fifths: live.transpose_fifths };
	paint_at_rest(p, &lc, &g, r);
	paint_moving(p, &lc, an, &live, &g, r, now, sweep_age);
	paint_controls_lit(p, f, face, &live, &g, now);
	paint_led(p, ctl, face, &g, pulse_age);
}

/// A key held with the pointer swells with time (it presses the playable board).
fn press_held(ctl: &AppController, an: &BoardAnim, now: f64) {
	if let (Some(held), Some(board)) = (an.pointer, ctl.play_board())
		&& let Some(k) = held.key
	{
		let secs = (now - held.t0) / 1000.0;
		let pres = (0.3 + 0.65 * (1.0 - (-secs * 1.6).exp())).min(0.95);
		board.press(k, pres, held.x as f64, held.y as f64, 0.0);
	}
}

/// The plate and the pitch axis (C labels at the right plate edge, no lines). Returns the plate's
/// width on screen.
fn paint_plate(p: &mut Painter, g: &Geo, layout: &KeyLayout, transpose: i32) -> f32 {
	let (face, s) = (&layout.face, g.s);
	let plate = &face.plate;
	let (x0, y0, x1, y1) = (g.px(plate.x0), g.py(plate.y1), g.px(plate.x1), g.py(plate.y0));
	p.rrect(x0, y0, x1, y1, plate.radius as f32 * s, c(theme::BOARD_PLATE));
	let mut midi = 24;
	while midi <= 108 {
		let y = g.py(((midi - layout.start_note - transpose) as f64) * face.octave / 12.0);
		if y >= y0 + 6.0 * s && y <= y1 - 4.0 * s {
			p.text(&format!("C{}", midi / 12 - 1), (x1 - 2.0 * s, y), theme::MICRO.size, c(theme::TEXT3), 500, 1, 0);
		}
		midi += 12;
	}
	s * (plate.x1 - plate.x0) as f32
}

/// The smoothing of each key's pressure and tilt toward the board's (fast up, slower down). True
/// while something moves: a key, a strike, a control, the pointer or the hover.
fn smooth(an: &mut BoardAnim, f: &Frame, layout: &KeyLayout, live: &LiveState, dt: f32, now: f64) -> bool {
	let n = layout.buttons.max(0) as usize;
	if an.dp.len() != n {
		an.dp = vec![0.0; n];
		an.dx = vec![0.0; n];
		an.dy = vec![0.0; n];
	}
	let (k_up, k_down) = if f.reduced { (1.0, 1.0) } else { (1.0 - (-dt / 16.0).exp(), 1.0 - (-dt / 110.0).exp()) };
	let k_xy = 1.0 - (-dt / 30.0).exp();
	let mut busy = f.hover >= 0 || an.pointer.is_some();
	for k in &layout.board_keys {
		let id = k.id as usize;
		if id >= n || id >= live.pres.len() {
			continue;
		}
		let target = live.pres[id].min(1.0);
		let d = an.dp[id];
		an.dp[id] = d + (target - d) * if target > d { k_up } else { k_down };
		if an.dp[id] < 0.002 && target == 0.0 {
			an.dp[id] = 0.0;
		}
		an.dx[id] += (live.x[id] - an.dx[id]) * k_xy;
		an.dy[id] += (live.y[id] - an.dy[id]) * k_xy;
		if an.dp[id] > 0.0 || now - live.strike_t[id] < 450.0 {
			busy = true;
		}
	}
	for i in layout.face.controls.iter().map(|b| b.id as usize).filter(|&i| i < live.controls.len()) {
		if live.controls[i] == 1 || now - live.control_t[i] < 300.0 {
			busy = true;
		}
	}
	busy
}

/// The keys at rest (their colour, rim and label), the overlays (the key equalizer, the settings)
/// and the controls unlit.
fn paint_at_rest(p: &mut Painter, lc: &LabelCtx, g: &Geo, r: f32) {
	let (ctl, f, layout) = (lc.ctl, lc.f, lc.layout);
	let s = g.s;
	let keys = layout.board_keys.as_slice();
	for k in keys {
		let (cx, cy) = g.at(k.x, k.y);
		p.disc(cx, cy, r, c(if k.natural() { theme::BOARD_NATURAL } else { theme::BOARD_ACCIDENTAL }));
		let l = look(f, layout, k, lc.fifths);
		if let Some(rim) = l.rim {
			if l.dash {
				p.dashed_circle(cx, cy, r - l.rim_w / 2.0, l.rim_w, rim, s * 1.1, s * 0.9);
			} else {
				p.circle(cx, cy, r - l.rim_w / 2.0, l.rim_w, rim);
			}
		}
		label(p, lc, k, cx, cy, r, l.label);
	}
	let (eq_on, settings_on) = {
		let st = ctl.st();
		(st.eq_on, st.settings_on)
	};
	if f.overlays && eq_on && !settings_on && !ctl.params(Target::Keys).is_empty() {
		draw_eq(p, ctl, &ctl.st(), keys, g, r);
	}
	if f.overlays && settings_on {
		draw_settings(p, ctl, layout, g, r);
	}
	for b in &layout.face.controls {
		control(p, g, b, 0.0);
	}
}

/// What moves on the keys: the pressure's heat and halo (halos only while at most 20 keys are lit),
/// the tilt point, the strike's ring, the connect sweep, the hover.
#[allow(clippy::too_many_arguments)] // (one frame's state, each its own)
fn paint_moving(p: &mut Painter, lc: &LabelCtx, an: &BoardAnim, live: &LiveState, g: &Geo, r: f32, now: f64, sweep_age: f32) {
	let (f, layout) = (lc.f, lc.layout);
	let keys = layout.board_keys.as_slice();
	let lit = keys.iter().filter(|k| an.dp.get(k.id as usize).is_some_and(|d| *d > 0.0)).count();
	let halos = lit <= 20;
	let sweep = theme::SWEEP_MS as f32;
	for k in keys {
		let id = k.id as usize;
		if id >= an.dp.len() || id >= live.pres.len() {
			continue;
		}
		let (cx, cy) = g.at(k.x, k.y);
		let pr = an.dp[id];
		let (tx, ty) = (an.dx[id].clamp(-1.0, 1.0), an.dy[id].clamp(-1.0, 1.0));
		let s_age = (now - live.strike_t[id]) as f32;
		// the connect sweep: label brightness ripples left to right once
		let mut wv = 0.0f32;
		if !f.reduced && sweep_age < sweep + 300.0 {
			let tt = (sweep_age - ((k.x as f32 + 90.0) / 180.0) * sweep) / 300.0;
			wv = if tt > 0.0 && tt < 1.0 { (tt * PI).sin() } else { 0.0 };
		}
		let hovered = k.id == f.hover && f.hoverable;
		if pr <= 0.0 && s_age > 450.0 && wv <= 0.0 && !hovered {
			continue;
		}
		if hovered && pr <= 0.0 {
			let base = c(if k.natural() { theme::BOARD_NATURAL } else { theme::BOARD_ACCIDENTAL });
			p.disc(cx, cy, r, lighter(base, 0.04));
			p.circle(cx, cy, r - 0.5, 1.0, c(theme::TEXT2));
			let l = look(f, layout, k, lc.fifths);
			label(p, lc, k, cx, cy, r, l.label);
		}
		if pr > 0.0 {
			let (gx, gy) = (cx + tx * r * 0.4, cy - ty * r * 0.4);
			if halos {
				let halo = r * (1.0 + 0.6 * pr.sqrt());
				p.glow(gx, gy, r * 0.6, halo, &[heat(pr, 0.25 * pr), heat(pr, 0.0)]);
			}
			heat_fill(p, cx, cy, r, gx, gy, pr);
			p.circle(cx, cy, r - 0.75, 1.5, heat(pr, 1.0));
			let col = if pr < 0.35 { c(theme::TEXT1) } else { alpha(theme::ACCENT_INK, 0.85) };
			label(p, lc, k, cx, cy, r, col);
			// tilt: a dot at the tilt point
			p.disc(gx, gy, 1.5, alpha(theme::BOARD_TILT_DOT, 0.9));
		} else if wv > 0.0 {
			label(p, lc, k, cx, cy, r, alpha(theme::TEXT1, 0.4 + 0.6 * wv));
		}
		if s_age < 450.0 && !f.reduced {
			strike_ring(p, cx, cy, r, s_age / 450.0, live.strike_a[id].clamp(0.0, 1.0));
		}
		if k.id == f.hover && pr > 0.0 && f.hoverable {
			p.circle(cx, cy, r + 1.5, 1.0, c(theme::TEXT2));
		}
	}
}

/// A strike: one ring thrown out, scaled by velocity `a`, at `tt` (0..1) of its time.
fn strike_ring(p: &mut Painter, cx: f32, cy: f32, r: f32, tt: f32, a: f32) {
	let e = 1.0 - (1.0 - tt).powi(3);
	let rad = r * (1.0 + (0.5 + 0.6 * a) * e);
	let width = 2.5 * a * (1.0 - tt);
	if width > 0.05 {
		p.circle(cx, cy, rad, width, alpha(theme::BOARD_STRIKE, 0.9 * a * (1.0 - tt)));
	}
}

/// The control buttons lit while pressed (and fading for 300 ms after), and the hovered one.
fn paint_controls_lit(p: &mut Painter, f: &Frame, face: &Face, live: &LiveState, g: &Geo, now: f64) {
	for b in face.controls.iter().filter(|b| (b.id as usize) < live.controls.len()) {
		let i = b.id as usize;
		let on = live.controls[i] == 1;
		let age = (now - live.control_t[i]) as f32;
		let glow = if on { 1.0 } else { (1.0 - age / 300.0).max(0.0) };
		if glow > 0.0 {
			control(p, g, b, glow);
		}
		if b.id == f.hover_control && f.hoverable {
			let (bx, by) = g.at(b.x, b.y);
			p.circle(bx, by, 7.4 * g.s, 1.0, c(theme::TEXT2));
		}
	}
}

/// The indicator LED; it pulses accent when the app presses a settings key for the board.
fn paint_led(p: &mut Painter, ctl: &AppController, face: &Face, g: &Geo, pulse_age: f32) {
	let pulse = (1.0 - pulse_age / 700.0).clamp(0.0, 1.0);
	let led = if ctl.led_on() { lerp(c(theme::OK), c(theme::ACCENT), pulse) } else { c(theme::BOARD_LED_OFF) };
	let (lx, ly) = g.at(face.led.x, face.led.y);
	if pulse > 0.0 {
		p.disc(lx, ly, 3.0 + 5.0 * pulse, alpha(theme::ACCENT, 0.35 * pulse));
	}
	p.disc(lx, ly, 3.0, led);
}

/// The pressure fill: a radial gradient from the tilt point (heat at 1.2 p, at p, at p and 35 %,
/// over the key's own colour), as opaque concentric discs inside the key (so nothing compounds);
/// the key's edge in the gradient's colour there.
fn heat_fill(p: &mut Painter, cx: f32, cy: f32, r: f32, gx: f32, gy: f32, pr: f32) {
	let fr = r * (0.5 + 1.2 * pr.sqrt());
	let a = 0.25 + 0.75 * pr;
	let base = c(theme::BOARD_NATURAL);
	let over = |h: u32, a: f32| lerp(base, c(h), a.clamp(0.0, 1.0));
	let (c0, c1, c2) = (over(theme::heat((pr * 1.2).min(1.0)), a), over(theme::heat(pr), a * 0.85), over(theme::heat(pr), a * 0.35));
	let at = |f: f32| -> Hsla {
		let f = f.clamp(0.0, 1.0);
		if f <= 0.6 { lerp(c0, c1, f / 0.6) } else { lerp(c1, c2, (f - 0.6) / 0.4) }
	};
	let off = ((gx - cx).powi(2) + (gy - cy).powi(2)).sqrt();
	// the key's edge, seen from the tilt point: the gradient where the key's rim mostly is
	p.disc(cx, cy, r, at((r + off * 0.5) / fr));
	let inner = (r - off).min(fr).max(0.0);
	let steps = 14;
	for i in (1..=steps).rev() {
		let rr = inner * i as f32 / steps as f32;
		p.disc(gx, gy, rr, at(rr / fr));
	}
}

fn label(p: &mut Painter, lc: &LabelCtx, k: &KeyInfo, cx: f32, cy: f32, r: f32, col: Hsla) {
	let f = lc.f;
	let mut mode = f.names;
	if mode == Names::Off {
		return;
	}
	// under 700 px the octave digits go
	if mode == Names::Octave && lc.board_width < 700.0 {
		mode = Names::Letters;
	}
	let big = (r * 0.72 * f.label_scale).max(11.0).round();
	let small = (r * 0.4 * f.label_scale).max(9.0).round();
	if let Some(key) = &f.key
		&& matches!(mode, Names::Degrees | Names::Solfege)
	{
		let tpc = lc.layout.key_tpc(k.id, lc.fifths).unwrap_or(0);
		let text = if mode == Names::Degrees { degree_label(key, tpc) } else { solfege(key, tpc) };
		let size = if text.chars().count() > 2 { (big * 0.85).max(11.0) } else { big };
		p.text(&text, (cx, cy), size, col, 500, 0, 0);
		return;
	}
	if mode == Names::Pitch {
		// the pitch the board plays, named by its nearest quarter tone, the rest in the accidental
		if let Some(q) = lc.ctl.qt_label(k.id) {
			draw_qt_label(p, &q, (cx, cy), big, col, if lc.board_width < 700.0 { None } else { Some(small) }, Some(2.0 * r - 3.0));
		}
		return;
	}
	let Some(n) = lc.layout.note_name(k.id, lc.transpose, lc.fifths) else { return };
	if mode == Names::Cents {
		// the spelled name small on top, the cents from 12-TET under it
		let cents = lc.ctl.qt_label(k.id).map(|q| cents_text(q.cents_from12, 0)).unwrap_or_default();
		p.text(&n.text, (cx, cy - r * 0.34), small, fade(col, 0.8), 500, 0, 0);
		let size = if cents.chars().count() > 3 { (big * 0.8).max(11.0) } else { big * 0.9 };
		p.text(&cents, (cx, cy + r * 0.2), size, col, 500, 0, 0);
		return;
	}
	if mode != Names::Octave {
		p.text(&n.text, (cx, cy), big, col, 500, 0, 0);
		return;
	}
	let w = p.text_width(&n.text, big, 500);
	let left = cx - (w + 2.0 + small * 0.6) / 2.0;
	p.text(&n.text, (left, cy), big, col, 500, -1, 0);
	// the octave digit, baseline-aligned, 2 px right of the name
	p.text(&n.octave.to_string(), (left + w + 2.0, cy + big * 0.36), small, col, 500, -1, 1);
}

/// The key equalizer: per key the factor as a tint (warm > 1, demo blue < 1) and its value, the
/// last press's peak as an arc against the median of the measured keys.
fn draw_eq(p: &mut Painter, ctl: &AppController, st: &St, keys: &[KeyInfo], g: &Geo, r: f32) {
	let med = st.eq_median;
	for k in keys {
		let (cx, cy) = g.at(k.x, k.y);
		if let Some(f) = ctl.key_param(k.id).map(|q| q.value) {
			let l2 = (f.ln() / std::f64::consts::LN_2).abs();
			if l2 > 0.004 {
				let a = 0.5 * (1.6 * l2).min(1.0);
				p.disc(cx, cy, r, alpha(if f > 1.0 { theme::BOARD_HEAT_MID } else { theme::DEMO }, a as f32));
			}
			if (f - 1.0).abs() > 0.0005 {
				p.text(&format!("×{f:.2}"), (cx, cy + r * 0.6), theme::SMALL.size, c(theme::TEXT1), 500, 0, 0);
			}
		}
		let pk = ctl.last_peak_of(k.id);
		if pk > 0.0 {
			let dev = med.map_or(0.0, |m| pk / m - 1.0);
			let col = if dev.abs() < 0.08 {
				theme::OK
			} else if dev < 0.0 {
				theme::DEMO
			} else {
				theme::BOARD_HEAT_MID
			};
			let frac = med.map_or(pk.min(1.0), |m| (pk / (2.0 * m)).min(1.0)) as f32;
			p.arc(cx, cy, r + 2.0, -PI / 2.0, frac * PI * 2.0, 2.0, c(col), true);
			let text = if pk >= 1.7 { "max".to_string() } else { format!("{pk:.2}") };
			p.text(&text, (cx, cy - r * 0.58), theme::SMALL.size, c(col), 500, 0, 0);
		}
		if k.id == st.eq_selected {
			p.circle(cx, cy, r + 3.0, 2.0, c(theme::ACCENT));
		}
	}
}

/// at most `n` characters, else `n - 1` and an ellipsis
pub fn cut(s: &str, n: usize) -> String {
	if s.chars().count() > n { format!("{}…", s.chars().take(n - 1).collect::<String>()) } else { s.to_string() }
}

/// What each key does with the Settings button held.
fn draw_settings(p: &mut Painter, ctl: &AppController, layout: &KeyLayout, g: &Geo, r: f32) {
	let keys = layout.board_keys.as_slice();
	let s = g.s;
	let voices = ctl.settings_voices();
	let tuning_short = ctl.tuning_short();
	let st = ctl.st();
	let selected = st.settings_selected;
	let board_tuning = st.board_state.as_ref().and_then(|b| b.tuning());
	for k in keys {
		let (cx, cy) = g.at(k.x, k.y);
		let f = st.settings_layout.get(k.id);
		// a voice key the layout leaves out: free (a dashed hairline and +), or its engine isn't
		// loaded (a quiet rim and the engine's id)
		let slot = if f.is_none() { st.voice_keys.get(k.id) } else { None };
		if let Some(slot) = slot.filter(|s| s.empty() || s.missing()) {
			p.disc(cx, cy, r, c(theme::BOARD_NATURAL));
			if slot.empty() {
				p.dashed_circle(cx, cy, r - 0.75, 1.0, c(theme::HAIRLINE), s * 1.2, s * 0.8);
				p.text("+", (cx, cy), (r * 0.58).max(10.0).round(), c(theme::TEXT3), 400, 0, 0);
			} else {
				p.circle(cx, cy, r - 0.75, 1.0, c(theme::TEXT3));
				let id = cut(slot.engine.as_deref().unwrap_or(""), 7);
				p.text(&id, (cx, cy), (r * 0.36).max(9.0).round(), c(theme::TEXT3), 400, 0, 0);
			}
			if k.id == selected {
				p.circle(cx, cy, r + 3.0, 2.0, c(theme::ACCENT));
			}
			continue;
		}
		let Some(f) = f else {
			p.disc(cx, cy, r + 0.5, alpha(theme::BG0, 0.78));
			continue;
		};
		let v = f.engine.as_ref().and_then(|e| voices.get(e));
		let col = match (&f.engine, f.danger) {
			(Some(e), _) => theme::engine_color(e, None),
			(None, true) => theme::ERROR,
			(None, false) => theme::opaque(f.group.colour() as u32),
		};
		// the tuning the board plays now, named from its values when it reports them
		let current_tuning = f.tuning().is_some() && board_tuning == f.tuning();
		p.disc(cx, cy, r, c(theme::BOARD_NATURAL));
		if v.is_some_and(|v| v.current) || current_tuning {
			p.disc(cx, cy, r, alpha(col, 0.15));
		}
		// switch keys (clickable) get the full rim; dial keys, set from the app's own controls, a quiet one
		let strong = f.switchable || f.danger;
		let rim = if v.is_some_and(|v| v.count == 0) {
			alpha(col, 0.3)
		} else if strong {
			c(col)
		} else {
			alpha(col, 0.55)
		};
		let rw = if strong { 1.5 } else { 1.0 };
		if f.uncertain {
			p.dashed_circle(cx, cy, r - 0.75, rw, rim, s * 1.2, s * 0.8);
		} else {
			p.circle(cx, cy, r - 0.75, rw, rim);
		}
		if k.id == selected {
			p.circle(cx, cy, r + 3.0, 2.0, c(theme::ACCENT));
		}
		let text =
			format!("{}{}", if current_tuning { tuning_short.as_str() } else { f.short.as_str() }, if f.uncertain { "?" } else { "" });
		let n = text.chars().count();
		let k_size = if n > 5 {
			0.4
		} else if n > 3 {
			0.48
		} else {
			0.58
		};
		let size = (r * k_size).max(10.0).round();
		let col_t = c(if f.danger { theme::ERROR } else { theme::TEXT1 });
		p.text(&text, (cx, cy - if v.is_some() { r * 0.16 } else { 0.0 }), size, col_t, 500, 0, 0);
		if let Some(v) = v {
			let sub = if v.count == 0 {
				"not here".to_string()
			} else if v.current && !v.preset.is_empty() {
				v.preset.clone()
			} else if v.count > 1 {
				format!("{} presets", v.count)
			} else {
				String::new()
			};
			p.text(
				&cut(&sub, 11),
				(cx, cy + r * 0.38),
				(r * 0.3).max(9.0).round(),
				c(if v.count > 0 { theme::TEXT2 } else { theme::TEXT3 }),
				400,
				0,
				0,
			);
		}
	}
	// the button to hold
	if let Some(set) = layout.face.with_function(ControlFunction::Settings) {
		let (sx, sy) = g.at(set.x, set.y);
		p.circle(sx, sy, 8.5 * s, 1.5, c(theme::ACCENT));
		p.text("hold", (sx, sy + 9.5 * s), theme::MICRO.size, c(theme::ACCENT), 500, 0, -1);
	}
}

/// a quadratic Bezier from `a` through control `q` to `b`, flattened (`a` not included)
fn quad(a: P, q: P, b: P) -> Vec<P> {
	(1..=12)
		.map(|i| {
			let t = i as f32 / 12.0;
			let u = 1.0 - t;
			(u * u * a.0 + 2.0 * u * t * q.0 + t * t * b.0, u * u * a.1 + 2.0 * u * t * q.1 + t * t * b.1)
		})
		.collect()
}

/// A control button: outline text1 @ 30%; lit: accent fill @ 35% and accent outline.
fn control(p: &mut Painter, g: &Geo, b: &ControlButton, lit: f32) {
	let s = g.s;
	let (cx, cy) = g.at(b.x, b.y);
	let r = 5.2 * s;
	let line = lerp(t(0.3), c(theme::ACCENT), lit);
	match b.shape {
		ControlShape::Ring => {
			if lit > 0.0 {
				p.disc(cx, cy, r * 1.15, alpha(theme::ACCENT, 0.35 * lit));
			}
			p.circle(cx, cy, r * 1.15, 1.0, line);
		}
		ControlShape::Square => {
			if lit > 0.0 {
				p.rrect(cx - r, cy - r, cx + r, cy + r, r * 0.3, alpha(theme::ACCENT, 0.35 * lit));
			}
			p.rrect_stroke(cx - r, cy - r, cx + r, cy + r, r * 0.3, 1.0, line);
		}
		ControlShape::Up | ControlShape::Down => {
			let d = if b.shape == ControlShape::Up { 1.0 } else { -1.0 };
			let tip = (cx, cy - d * r * 1.25);
			let right = (cx + r * 1.2, cy + d * r * 0.8);
			let left = (cx - r * 1.2, cy + d * r * 0.8);
			let mut pts = vec![tip];
			pts.extend(quad(tip, (cx + r * 1.1, cy - d * r * 0.2), right));
			pts.push(left);
			pts.extend(quad(left, (cx - r * 1.1, cy - d * r * 0.2), tip));
			if lit > 0.0 {
				p.fill(&pts, alpha(theme::ACCENT, 0.35 * lit));
			}
			p.polyline(&pts, 1.0, line, false);
		}
	}
}

/// The motion sensor's smoothed ball.
#[derive(Default)]
pub struct MotionAnim {
	bx: f32,
	by: f32,
	last: Option<Instant>,
}

impl Screen {
	/// The motion sensor (Setup): a tilt disc and three rotation bars with the g reading.
	pub fn motion_view(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let anim = self.play.motion.clone();
		canvas(
			|_, _, _| (),
			move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
				let mut an = anim.borrow_mut();
				let m = ctl.live().motion;
				let has = ctl.clock_ms() - m.t < 1500.0;
				let dt = an.last.map_or(16.0, |t| (t.elapsed().as_secs_f64() * 1000.0).min(100.0)) as f32;
				an.last = Some(Instant::now());
				let a = (m.ax * m.ax + m.ay * m.ay + m.az * m.az).sqrt().max(0.05);
				let tx = if has { ((m.ax / a) * 2.0).clamp(-1.0, 1.0) as f32 } else { 0.0 };
				let ty = if has { ((m.ay / a) * 2.0).clamp(-1.0, 1.0) as f32 } else { 0.0 };
				let k = 1.0 - (-dt / 40.0).exp();
				an.bx += (tx - an.bx) * k;
				an.by += (ty - an.by) * k;
				let mut p = Painter { window, cx };
				let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
				let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
				let rr = h / 2.0 - 2.0;
				let (cx0, cy0) = (ox + rr + 2.0, oy + h / 2.0);
				p.disc(cx0, cy0, rr, c(theme::BG2));
				p.circle(cx0, cy0, rr * 0.5, 1.0, c(theme::BG3));
				p.disc(cx0 + an.bx * rr * 0.85, cy0 - an.by * rr * 0.85, 5.0, c(if has { theme::TEXT1 } else { theme::TEXT3 }));
				let x0 = cx0 + rr + theme::L;
				let bw = ox + w - x0;
				for (i, ax) in ["x", "y", "z"].iter().enumerate() {
					let y = oy + 10.0 + i as f32 * 18.0;
					p.text(&format!("rot {ax}"), (x0, y), theme::SMALL.size, c(theme::TEXT3), 400, -1, 0);
					let (bx0, bw2) = (x0 + 40.0, (bw - 40.0).max(10.0));
					p.rrect(bx0, y - 2.0, bx0 + bw2, y + 2.0, 2.0, c(theme::BG3));
					let gv = [m.gx, m.gy, m.gz][i];
					let v = if has { (gv * 4.0).clamp(-1.0, 1.0) as f32 } else { 0.0 };
					let mid = bx0 + bw2 / 2.0;
					p.rrect(mid.min(mid + v * bw2 / 2.0), y - 2.0, mid.max(mid + v * bw2 / 2.0), y + 2.0, 2.0, c(theme::TEXT1));
				}
				let gtext = if has { format!("{:.2} g", m.abs) } else { "no data".to_string() };
				p.text(
					&gtext,
					(x0, oy + 10.0 + 3.0 * 18.0),
					theme::SMALL.size,
					c(if has { theme::TEXT2 } else { theme::TEXT3 }),
					400,
					-1,
					0,
				);
			},
		)
		.size_full()
		.into_any_element()
	}
}
