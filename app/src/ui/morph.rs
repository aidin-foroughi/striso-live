//! The morph tool (DESIGN.md 3, Sound): a bar at the bottom of the Sound tab, closed at first.
//! Open: a 220 x 220 pad, four corner slots, the source (Hand, Orbit, Tilt), the orbit's speed and
//! the Include effects toggle. One undo entry per gesture.
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
	AnyElement, App, Bounds, Context, CursorStyle, ElementId, MouseButton, MouseDownEvent, Pixels, Point, Role, SharedString, Window,
	canvas, div, px,
};
use striso_proto::params::{CORNER_POS, corner_weights};

use super::controls::{BtnKind, Keys, tip};
use super::icons::{self, Icon};
use super::paint::Painter;
use super::{Act, Drag, Screen, act};
use crate::morph_model::{CORNER_LETTERS, MorphMode};
use crate::theme::{self, alpha, c, t, text};

const INSET: f32 = 0.08;
const PAD: &str = "morph-pad";

fn mode_name(m: MorphMode) -> &'static str {
	match m {
		MorphMode::Hand => "hand",
		MorphMode::Orbit => "orbit",
		MorphMode::Tilt => "tilt",
	}
}

/// the pad's (u, v) under a point (0..1 each, inside its inset)
fn pad_pos(b: Bounds<Pixels>, p: Point<Pixels>) -> (f64, f64) {
	let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
	let x = (f32::from(p.x - b.origin.x) / w - INSET) / (1.0 - 2.0 * INSET);
	let y = (f32::from(p.y - b.origin.y) / h - INSET) / (1.0 - 2.0 * INSET);
	(x.clamp(0.0, 1.0) as f64, y.clamp(0.0, 1.0) as f64)
}

impl Screen {
	pub(super) fn morph_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let open = self.ctl.st().morph_open;
		let voice = self.ctl.st().voice_name.clone();
		let (n, mode, ready) = {
			let m = self.ctl.morph();
			(m.filled(&voice).iter().filter(|x| **x).count(), m.mode, m.ready(&voice))
		};
		// the puck glides on its own (Orbit, Tilt) or under the pointer: frames at 60 Hz
		self.sound.animating = open && ready && (mode != MorphMode::Hand || self.sound.morph_drag);
		let bar_id: SharedString = "morph-toggle".into();
		let mut bar = div()
			.id(ElementId::Name(bar_id.clone()))
			.h(px(theme::TOOLBAR))
			.flex_none()
			.flex()
			.items_center()
			.cursor_pointer()
			.child(icons::icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, theme::TEXT2, 18.0))
			.child(div().w(px(theme::XS)))
			.child(text(div(), theme::TITLE, theme::TEXT1).child("Morph"))
			.child(div().w(px(theme::M)));
		if n > 0 {
			bar = bar.child(text(div(), theme::SMALL, theme::TEXT2).child(format!(
				"{} · {n} corner{}",
				mode_name(mode),
				if n == 1 { "" } else { "s" }
			)));
		}
		let toggle: Act = Rc::new(move |s, _, _| {
			let open = s.ctl.st().morph_open;
			s.ctl.set_morph_open(!open);
		});
		let tg = toggle.clone();
		let bar = bar.relative().child(self.mark("morph-toggle")).on_click(cx.listener(move |s: &mut Screen, _, w, cx| {
			tg(s, w, cx);
			cx.notify();
		}));
		let bar = self.focusable(bar, bar_id, theme::RADIUS_SMALL, Keys { press: Some(toggle), ..Default::default() }, true, window, cx);
		let mut col = div().flex().flex_col().flex_none().child(bar);
		if open {
			col = col.child(self.morph_body(window, cx));
		}
		col.into_any_element()
	}

	fn morph_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let voice = self.ctl.st().voice_name.clone();
		let (filled, mode, speed, include_fx, hint, names) = {
			let m = self.ctl.morph();
			let filled = m.filled(&voice);
			let names: Vec<Option<String>> = m.corners.iter().map(|c| c.as_ref().map(|c| c.name.clone())).collect();
			(filled, m.mode, m.speed, m.include_fx, m.hint(&voice), names)
		};
		let pad = self.morph_pad(window, cx);
		let mut slots = div().flex().flex_wrap().gap_x(px(theme::L)).gap_y(px(theme::S));
		for k in 0..4 {
			let slot = self.corner_slot(k, names[k].as_deref(), filled[k], window, cx);
			slots = slots.child(div().w(px(220.0)).child(slot));
		}
		let modes = [MorphMode::Hand, MorphMode::Orbit, MorphMode::Tilt];
		let seg = self.seg(
			"morph-mode",
			&[
				("hand", "Hand", "Drag the handle"),
				("orbit", "Orbit", "The handle circles on its own"),
				("tilt", "Tilt", "Tilt the instrument to move the handle"),
			],
			modes.iter().position(|m| *m == mode),
			Rc::new(move |s, i, _, cx| {
				s.ctl.morph_set_mode(modes[i]);
				s.ctl.ping();
				cx.notify();
			}),
			window,
			cx,
		);
		let mut controls = div().flex().flex_wrap().items_center().gap_x(px(theme::L)).gap_y(px(theme::S)).child(seg);
		if mode == MorphMode::Orbit {
			// the speed: 0.03 .. 1.5
			let slider = self.slider(
				"morph-speed",
				(speed - 0.03) / 1.47,
				"Orbit speed",
				Some(Rc::new(|s, v, _, _, cx| {
					s.ctl.morph_set_speed(0.03 + v * 1.47);
					s.ctl.ping();
					cx.notify();
				})),
				window,
				cx,
			);
			controls = controls.child(div().w(px(160.0)).child(slider));
		}
		let fx = self.toggle(
			"morph-fx",
			include_fx,
			Some("Include effects"),
			"",
			Some(Rc::new(|s, v, _, cx| {
				s.ctl.morph_set_include_fx(v);
				s.ctl.ping();
				cx.notify();
			})),
			window,
			cx,
		);
		controls = controls.child(fx);
		div()
			.h(px(theme::MORPH))
			.flex_none()
			.flex()
			.items_start()
			.child(pad)
			.child(
				div()
					.flex_1()
					.min_w_0()
					.pl(px(theme::XL))
					.flex()
					.flex_col()
					.child(slots)
					.child(div().h(px(theme::L)))
					.child(controls)
					.child(div().h(px(theme::S)))
					.child(text(div(), theme::SMALL, theme::TEXT3).child(hint)),
			)
			.into_any_element()
	}

	fn corner_slot(&mut self, k: usize, name: Option<&str>, filled: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let shown = match name {
			None => "Empty".to_string(),
			Some(n) if filled => n.to_string(),
			Some(n) => format!("{n} (other voice)"),
		};
		let sid: SharedString = format!("morph-corner-{k}").into();
		let disc = div()
			.size(px(24.0))
			.rounded_full()
			.flex()
			.items_center()
			.justify_center()
			.border(px(1.5))
			.border_color(c(if filled { theme::ACCENT } else { theme::TEXT3 }))
			.when(filled, |el| el.bg(c(theme::ACCENT)))
			.child(text(div(), theme::SMALL.weight(600), if filled { theme::ACCENT_INK } else { theme::TEXT2 }).child(CORNER_LETTERS[k]));
		let go = div().id(ElementId::Name(sid)).flex_none().cursor_pointer().child(disc).on_click(cx.listener(
			move |s: &mut Screen, _, _, cx| {
				s.ctl.morph_go_corner(k);
				s.ctl.ping();
				cx.notify();
			},
		));
		let go = tip(go, if filled { "Jump to this corner" } else { "Capture the sound into this corner" });
		let capture = self.btn(
			&format!("morph-capture-{k}"),
			if name.is_some() { "Replace" } else { "Capture" },
			None,
			BtnKind::Ghost,
			false,
			"",
			act(move |s, _, _| {
				s.ctl.morph_capture_corner(k);
				s.ctl.ping();
			}),
			window,
			cx,
		);
		let mut row = div()
			.flex()
			.items_center()
			.child(go)
			.child(div().w(px(theme::S)))
			.child(
				text(div(), theme::BODY, if name.is_some() && filled { theme::TEXT1 } else { theme::TEXT3 })
					.flex_1()
					.min_w_0()
					.truncate()
					.child(shown),
			)
			.child(capture);
		if name.is_some() {
			row = row.child(self.icon_btn(
				&format!("morph-clear-{k}"),
				Icon::Close,
				"Clear",
				false,
				act(move |s, _, _| {
					s.ctl.morph_clear(k);
					s.ctl.ping();
				}),
				window,
				cx,
			));
		}
		row.into_any_element()
	}

	fn morph_pad(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let voice = self.ctl.st().voice_name.clone();
		let (filled, ready, u, v, mode, trail) = {
			let m = self.ctl.morph();
			(m.filled(&voice), m.ready(&voice), m.u as f32, m.v as f32, m.mode, m.trail.clone())
		};
		let layout = self.layout.clone();
		let paint = canvas(
			|_, _, _| (),
			move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
				layout.borrow_mut().insert(PAD.into(), b);
				let mut g = Painter { window, cx };
				paint_pad(&mut g, b, filled, ready, u, v, mode, &trail);
			},
		)
		.size_full();
		let sid: SharedString = PAD.into();
		let el = div()
			.id(ElementId::Name(sid.clone()))
			.role(Role::Slider)
			.aria_label(SharedString::from("Morph pad: drag or use the arrow keys"))
			.size(px(theme::MORPH_PAD))
			.flex_none()
			.rounded(px(theme::RADIUS_POPOVER))
			.overflow_hidden()
			.bg(c(theme::BG1))
			.cursor(CursorStyle::Crosshair)
			.child(paint)
			.on_mouse_down(
				MouseButton::Left,
				cx.listener(|s: &mut Screen, e: &MouseDownEvent, window, cx| {
					let Some(b) = s.layout.borrow().get(PAD).copied() else { return };
					let fh = s.focus_of(&PAD.into(), cx);
					window.focus(&fh, cx);
					let (u, v) = pad_pos(b, e.position);
					s.ctl.morph_drag_start(u, v);
					s.sound.morph_drag = true;
					s.start_drag(
						Drag::Pointer {
							on_move: Rc::new(move |s, p, _, _, cx| {
								let (u, v) = pad_pos(b, p);
								s.ctl.morph_drag_move(u, v);
								cx.notify();
							}),
							on_up: Rc::new(|s, _, _, _, cx| {
								s.sound.morph_drag = false;
								s.ctl.morph_drag_end();
								cx.notify();
							}),
						},
						e.position,
						window,
						cx,
					);
				}),
			);
		let el = el.on_key_down(cx.listener(|s: &mut Screen, e: &gpui::KeyDownEvent, _, cx| {
			let voice = s.ctl.st().voice_name.clone();
			if !s.ctl.morph().ready(&voice) {
				return;
			}
			let d = if e.keystroke.modifiers.shift { 0.01 } else { 0.05 };
			let mv = match e.keystroke.key.as_str() {
				"left" => (-d, 0.0),
				"right" => (d, 0.0),
				"up" => (0.0, -d),
				"down" => (0.0, d),
				_ => return,
			};
			s.ctl.morph_nudge(mv.0, mv.1);
			cx.stop_propagation();
			cx.notify();
		}));
		self.focusable(el, sid, theme::RADIUS_POPOVER, Keys::default(), true, window, cx).into_any_element()
	}
}

/// The pad: its frame and cross in the hairline, the corners (filled ones in the accent, bigger
/// with their weight), the orbit's trail, a line from the puck to each corner it draws on, the puck.
#[allow(clippy::too_many_arguments)]
fn paint_pad(g: &mut Painter, b: Bounds<Pixels>, filled: [bool; 4], ready: bool, u: f32, v: f32, mode: MorphMode, trail: &[(f64, f64)]) {
	let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
	let (sw, sh) = (f32::from(b.size.width), f32::from(b.size.height));
	let (x0, y0, w, h) = (ox + sw * INSET, oy + sh * INSET, sw * (1.0 - 2.0 * INSET), sh * (1.0 - 2.0 * INSET));
	let weights = if ready { corner_weights(u as f64, v as f64, &filled) } else { [0.0; 4] };
	let hair = c(theme::HAIRLINE);
	g.polyline(&[(x0, y0), (x0 + w, y0), (x0 + w, y0 + h), (x0, y0 + h), (x0, y0)], 1.0, hair, false);
	g.line((x0 + w / 2.0, y0), (x0 + w / 2.0, y0 + h), 1.0, hair, false);
	g.line((x0, y0 + h / 2.0), (x0 + w, y0 + h / 2.0), 1.0, hair, false);
	let corner = |k: usize| (x0 + CORNER_POS[k].0 as f32 * w, y0 + CORNER_POS[k].1 as f32 * h);
	for k in 0..4 {
		let (px_, py_) = corner(k);
		let wk = weights[k] as f32;
		if filled[k] {
			g.disc(px_, py_, 3.0 + 4.0 * wk, alpha(theme::ACCENT, 0.4 + 0.6 * wk));
		} else {
			g.disc(px_, py_, 2.5, c(theme::TEXT3));
		}
	}
	if !ready {
		return;
	}
	let p = (x0 + u * w, y0 + v * h);
	if mode == MorphMode::Orbit {
		let n = trail.len();
		for i in 1..n {
			let a = (x0 + trail[i - 1].0 as f32 * w, y0 + trail[i - 1].1 as f32 * h);
			let bb = (x0 + trail[i].0 as f32 * w, y0 + trail[i].1 as f32 * h);
			g.line(a, bb, 1.0, t(0.3 * i as f32 / n as f32), false);
		}
	}
	for k in 0..4 {
		if !filled[k] || weights[k] < 0.02 {
			continue;
		}
		g.line(p, corner(k), 1.0, alpha(theme::ACCENT, 0.15 + 0.5 * weights[k] as f32), false);
	}
	g.disc(p.0, p.1, 6.0, c(theme::ACCENT));
}
