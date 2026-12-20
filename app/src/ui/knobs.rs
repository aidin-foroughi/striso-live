//! A parameter's controls (DESIGN.md 4.2): the knob and the on/off toggle. Drag up/down (Shift:
//! fine), the wheel, the arrow keys (Page Up/Down: ten steps; Home, End; Delete: back to the
//! board's value); a double click resets to the value read from the board; Alt+click locks against
//! Mutate. The label shows the name, led by the parameter's icon; while hovered, dragged or focused
//! it shows the value. An accent dot marks an edit; a hollow one a value sent and not yet read
//! back. The tooltip leads with the parameter's label and hover text (Stcw).
use std::f32::consts::PI;
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
	AnyElement, App, Bounds, Context, CursorStyle, ElementId, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, Pixels, Point, Role,
	ScrollEvent, SharedString, Window, canvas, div, px,
};
use striso_proto::params::format_param;
use striso_proto::protocol::{Kind, Param, Target, conform_value};

use super::controls::{Keys, pip, tip};
use super::icons::{self, Icon};
use super::paint::Painter;
use super::{Act, Drag, Screen};
use crate::theme::{self, alpha, c, text};

/// a parameter's name for people: its underscores as spaces
pub fn pretty_name(n: &str) -> String {
	n.replace('_', " ")
}

/// A parameter's tooltip lines: its label and hover text (the board's words) when it has them, then
/// `rest`.
pub fn param_tip(label: &str, hover: &str, rest: &str) -> String {
	[label, hover, rest].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("\n")
}

/// A knob's drag in progress: the unconformed value it has reached, whether the edit began.
#[derive(Clone, Debug)]
pub struct KnobDrag {
	pub t: Target,
	pub name: String,
	pub raw: f64,
	pub began: bool,
	pub last: Point<Pixels>,
	pub moved: bool,
	/// the effect's on/off this knob depends on (a tap without a drag switches it on)
	pub enable: Option<String>,
}

fn span(p: &Param) -> f64 {
	if p.max - p.min == 0.0 { 1.0 } else { p.max - p.min }
}

fn knob_id(t: Target, index: i32) -> SharedString {
	SharedString::from(format!("knob-{}-{index}", t.code()))
}

impl Screen {
	/// The edit of a wheel or key step ends 700 ms after the last one (one undo entry).
	fn knob_soon_end(&mut self, t: Target, name: &str, cx: &mut Context<Self>) {
		let ctl = self.ctl.clone();
		let name = name.to_string();
		self.sound.knob_end = Some(cx.spawn(async move |_, cx| {
			cx.background_executor().timer(Duration::from_millis(700)).await;
			if let Some(p) = ctl.find_param(t, &name) {
				ctl.on_edit(t, &name, p.value, "end", None, None);
			}
		}));
	}

	/// one wheel step (`dir` in steps, `fine`: a tenth of one), conformed
	fn knob_step(&mut self, t: Target, name: &str, dir: f64, fine: bool, cx: &mut Context<Self>) {
		let Some(p) = self.ctl.find_param(t, name) else { return };
		let step = if p.kind == Kind::Integer { 1.0 } else { span(&p) / if fine { 1000.0 } else { 100.0 } };
		self.knob_set(t, &p, p.value + dir * step, "wheel", cx);
	}

	fn knob_set(&mut self, t: Target, p: &Param, v: f64, key: &str, cx: &mut Context<Self>) {
		let v = conform_value(p, v);
		if v == p.value {
			return;
		}
		self.ctl.on_edit(t, &p.name, v, "begin", Some(&format!("Change {}", p.name)), Some(&format!("{key}:{}:{}", t.code(), p.index)));
		self.knob_soon_end(t, &p.name, cx);
		cx.notify();
	}

	/// A knob for parameter `p` of target `t`, `size` px; `enable`: the effect's on/off it depends
	/// on (off: drawn at 40%, still editable; a tap switches it on).
	pub fn knob(
		&mut self,
		t: Target,
		p: &Param,
		size: f32,
		enable: Option<&Param>,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> AnyElement {
		let sid = knob_id(t, p.index);
		let dragging = self.sound.knob_drag.as_ref().is_some_and(|d| d.t == t && d.name == p.name && d.moved);
		let focused = self.focus_of(&sid, cx).is_focused(window);
		let show_value = self.is_hover(&sid) || dragging || focused;
		let changed = p.value != p.load_value;
		// sent, not yet read back from the board: the arc and the dot stay faint
		let pending = self.ctl.sound().is_pending(t, &p.name);
		let locked = self.ctl.is_locked(t, &p.name);
		let off = enable.is_some_and(|e| e.value < 0.5);
		let tracks_only = self.ctl.st().lists_loading;
		let (min, max, value) = (p.min, p.max, p.value);
		let (layout, key) = (self.layout.clone(), sid.clone());
		let dial = canvas(
			|_, _, _| (),
			move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
				layout.borrow_mut().insert(key.clone(), b);
				let mut g = Painter { window, cx };
				paint_dial(&mut g, b, min, max, value, focused, tracks_only, pending);
			},
		)
		.size(px(size));
		let mut face = div().relative().size(px(size)).flex_none().child(dial);
		if locked {
			face = face.child(div().absolute().right(px(-6.0)).top(px(-4.0)).child(icons::icon(Icon::Lock, theme::TEXT3, 10.0)));
		}
		let label = if show_value { format_param(p, None) } else { pretty_name(&p.name) };
		let mut row = div().flex().items_center().justify_center().max_w_full().gap(px(theme::XS));
		if !show_value && icons::has_param_icon(&p.icon) {
			row = row.child(icons::param_icon(&p.icon, theme::TEXT2, theme::BG0, 14.0));
		}
		row = row.child(text(div(), theme::BODY, if show_value { theme::TEXT1 } else { theme::TEXT2 }).min_w_0().truncate().child(label));
		if pending {
			row = row.child(pip(theme::ACCENT, 4.0, true));
		} else if changed {
			row = row.child(pip(theme::ACCENT, 4.0, false));
		}
		let tooltip = param_tip(
			&p.label,
			&p.hover,
			&format!(
				"{}: {} to {}{}\nDrag, scroll or use the arrow keys. Double-click resets. Alt+click locks.",
				pretty_name(&p.name),
				format_param(p, Some(p.min)),
				format_param(p, Some(p.max)),
				if p.kind == Kind::Integer { ", steps" } else { "" }
			),
		);
		let (name, en_name) = (p.name.clone(), enable.map(|e| e.name.clone()));
		let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
		let s1 = sid.clone();
		let el = div()
			.id(ElementId::Name(sid.clone()))
			.occlude()
			.role(Role::Slider)
			.aria_label(SharedString::from(pretty_name(&p.name)))
			.aria_numeric_value(p.value)
			.w(px((size + 16.0).max(64.0)))
			.flex()
			.flex_col()
			.items_center()
			.cursor(CursorStyle::ResizeUpDown)
			.when(off, |el| el.opacity(0.4))
			.child(face)
			.child(div().h(px(theme::XS)))
			.child(row)
			.on_mouse_down(
				MouseButton::Left,
				cx.listener(move |s: &mut Screen, e: &MouseDownEvent, window, cx| {
					let fh = s.focus_of(&s1, cx);
					window.focus(&fh, cx);
					let Some(p) = s.ctl.find_param(t, &n1) else { return };
					if e.modifiers.alt {
						s.ctl.toggle_lock(t, &n1);
						cx.notify();
						return;
					}
					if e.click_count >= 2 {
						s.ctl.on_edit(t, &n1, p.load_value, "begin", Some(&format!("Reset {}", p.name)), None);
						s.ctl.on_edit(t, &n1, p.load_value, "end", None, None);
						cx.notify();
						return;
					}
					s.sound.knob_drag = Some(KnobDrag {
						t,
						name: n1.clone(),
						raw: p.value,
						began: false,
						last: e.position,
						moved: false,
						enable: en_name.clone(),
					});
					s.start_drag(Drag::Pointer { on_move: Rc::new(knob_move), on_up: Rc::new(knob_up) }, e.position, window, cx);
				}),
			)
			.on_scroll(cx.listener(move |s: &mut Screen, e: &ScrollEvent, _, cx| {
				let dy = f32::from(e.delta.pixel_delta(px(16.0)).y);
				if dy != 0.0 {
					s.knob_step(t, &n2, if dy > 0.0 { 1.0 } else { -1.0 }, e.modifiers.shift, cx);
				}
				cx.stop_propagation();
			}))
			.on_key_down(cx.listener(move |s: &mut Screen, e: &KeyDownEvent, _, cx| {
				let Some(p) = s.ctl.find_param(t, &n3) else { return };
				let unit = if p.kind == Kind::Integer { 1.0 } else { span(&p) / 100.0 };
				let fine = if e.keystroke.modifiers.shift && p.kind != Kind::Integer { 0.1 } else { 1.0 };
				let v = match e.keystroke.key.as_str() {
					"pageup" => p.value + unit * 10.0 * fine,
					"pagedown" => p.value - unit * 10.0 * fine,
					"delete" | "backspace" => p.load_value,
					_ => return,
				};
				s.knob_set(t, &p, v, "key", cx);
				cx.stop_propagation();
			}));
		let el = tip(el, tooltip);
		let el = self.hoverable(el, &sid, cx);
		let to = |f: fn(&Param) -> f64| -> Act {
			let n = name.clone();
			Rc::new(move |s: &mut Screen, _: &mut Window, cx: &mut Context<Screen>| {
				if let Some(p) = s.ctl.find_param(t, &n) {
					s.knob_set(t, &p, f(&p), "key", cx);
				}
			})
		};
		let n5 = name.clone();
		let keys = Keys {
			arrow: Some(Rc::new(move |s, dir, fine, _, cx| {
				if let Some(p) = s.ctl.find_param(t, &n5) {
					let unit = if p.kind == Kind::Integer { 1.0 } else { span(&p) / 100.0 };
					let f = if fine && p.kind != Kind::Integer { 0.1 } else { 1.0 };
					s.knob_set(t, &p, p.value + dir as f64 * unit * f, "key", cx);
				}
			})),
			home: Some(to(|p| p.min)),
			end: Some(to(|p| p.max)),
			..Default::default()
		};
		self.focusable(el, sid, size / 2.0, keys, true, window, cx).into_any_element()
	}

	/// An on/off parameter: a pill toggle with its name at the right (`show_name`, led by its icon),
	/// faint while the board has not read it back; an accent dot when edited, a lock when locked.
	pub fn toggle_ctl(&mut self, t: Target, p: &Param, show_name: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let on = p.value >= 0.5;
		let locked = self.ctl.is_locked(t, &p.name);
		let pending = self.ctl.sound().is_pending(t, &p.name);
		let name = p.name.clone();
		let label = pretty_name(&p.name);
		let tooltip = param_tip(&p.label, &p.hover, &format!("{label}: on/off. Alt+click locks."));
		let toggle = self.toggle(
			&format!("toggle-{}-{}", t.code(), p.index),
			on,
			if show_name { Some(label.as_str()) } else { None },
			&tooltip,
			Some(Rc::new(move |s: &mut Screen, v: bool, window: &mut Window, cx: &mut Context<Screen>| {
				if window.modifiers().alt {
					s.ctl.toggle_lock(t, &name);
				} else {
					let n = if v { 1.0 } else { 0.0 };
					s.ctl.on_edit(t, &name, n, "begin", Some(&format!("Switch {name}")), None);
					s.ctl.on_edit(t, &name, n, "end", None, None);
				}
				cx.notify();
			})),
			window,
			cx,
		);
		let mut row = div().flex().flex_none().items_center().py(px(theme::XS)).gap(px(theme::XS)).when(pending, |el| el.opacity(0.5));
		if show_name && icons::has_param_icon(&p.icon) {
			row = row.child(icons::param_icon(&p.icon, theme::TEXT2, theme::BG0, 14.0));
		}
		row = row.child(toggle);
		if p.value != p.load_value {
			row = row.child(pip(theme::ACCENT, 4.0, false));
		}
		if locked {
			row = row.child(icons::icon(Icon::Lock, theme::TEXT3, 10.0));
		}
		row.into_any_element()
	}
}

/// the drag's move: up (and a little right) turns it; Shift: six times finer
fn knob_move(s: &mut Screen, at: Point<Pixels>, mods: Modifiers, _: &mut Window, cx: &mut Context<Screen>) {
	let Some(mut d) = s.sound.knob_drag.clone() else { return };
	let Some(p) = s.ctl.find_param(d.t, &d.name) else { return };
	let (dx, dy) = (f32::from(at.x - d.last.x) as f64, f32::from(at.y - d.last.y) as f64);
	d.last = at;
	if dx == 0.0 && dy == 0.0 {
		s.sound.knob_drag = Some(d);
		return;
	}
	d.moved = true;
	let fine = if mods.shift { 6.0 } else { 1.0 };
	let delta = -dy + dx * 0.25;
	d.raw = (d.raw + delta / (200.0 * fine) * span(&p)).clamp(p.min, p.max);
	let v = conform_value(&p, d.raw);
	if v != p.value {
		if !d.began {
			d.began = true;
			s.ctl.on_edit(d.t, &d.name, v, "begin", Some(&format!("Change {}", p.name)), None);
		} else {
			s.ctl.on_edit(d.t, &d.name, v, "change", None, None);
		}
	}
	s.sound.knob_drag = Some(d);
	cx.notify();
}

/// the release: the edit ends; a tap without a drag on an effect's knob that is off switches it on
fn knob_up(s: &mut Screen, _: Point<Pixels>, mods: Modifiers, _: &mut Window, cx: &mut Context<Screen>) {
	let Some(d) = s.sound.knob_drag.take() else { return };
	if d.began {
		if let Some(p) = s.ctl.find_param(d.t, &d.name) {
			s.ctl.on_edit(d.t, &d.name, p.value, "end", None, None);
		}
	} else if !d.moved
		&& !mods.alt
		&& let Some(en) = d.enable.as_ref().and_then(|n| s.ctl.find_param(Target::Fx, n))
		&& en.value < 0.5
	{
		s.ctl.on_edit(Target::Fx, &en.name, 1.0, "begin", Some(&format!("Switch {} on", en.name)), None);
		s.ctl.on_edit(Target::Fx, &en.name, 1.0, "end", None, None);
	}
	cx.notify();
}

/// The dial: a 2 px track over 270° (7:30 to 4:30), the value's arc in the accent (from zero for a
/// bipolar range; faint while pending), a bg2 disc, a 2 px text1 pointer; the focus ring 3 px out.
#[allow(clippy::too_many_arguments)]
pub fn paint_dial(g: &mut Painter, b: Bounds<Pixels>, min: f64, max: f64, value: f64, focused: bool, tracks_only: bool, pending: bool) {
	let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
	let (cx, cy) = (f32::from(b.origin.x) + w / 2.0, f32::from(b.origin.y) + h / 2.0);
	let r = w / 2.0 - 1.5;
	let sp = if max - min == 0.0 { 1.0 } else { max - min };
	let f = ((value - min) / sp).clamp(0.0, 1.0) as f32;
	let zero = if min < 0.0 && max > 0.0 { (-min / sp) as f32 } else { 0.0 };
	const SWEEP: f32 = 270.0;
	let ang = |x: f32| (135.0 + SWEEP * x) * PI / 180.0;
	g.arc(cx, cy, r, ang(0.0), SWEEP * PI / 180.0, 2.0, c(theme::BG3), true);
	if !tracks_only {
		let (a, bb) = (f.min(zero), f.max(zero));
		if bb - a > 1e-4 {
			let col = if pending { alpha(theme::ACCENT, 0.45) } else { c(theme::ACCENT) };
			g.arc(cx, cy, r, ang(a), (bb - a) * SWEEP * PI / 180.0, 2.0, col, true);
		}
	}
	let disc = r - 5.0;
	g.disc(cx, cy, disc, c(theme::BG2));
	if focused {
		g.circle(cx, cy, r + 3.0, 1.0, c(theme::ACCENT));
	}
	if !tracks_only {
		let na = ang(f);
		let (dx, dy) = (na.cos(), na.sin());
		g.line(
			(cx + dx * disc * 0.35, cy + dy * disc * 0.35),
			(cx + dx * (disc - 2.0), cy + dy * (disc - 2.0)),
			2.0,
			c(theme::TEXT1),
			true,
		);
	}
}
