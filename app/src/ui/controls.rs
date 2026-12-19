//! The small components (DESIGN.md 4, the Flutter theme.dart's): buttons (primary, secondary,
//! ghost, danger), the icon button, segments, the select and its popover menu, the toggle, the
//! slider, labels (micro, an empty note), the pip, tooltips, the focus ring. Every control is in
//! the Tab order (the order they are drawn in): Enter or Space presses it, the arrows move a
//! slider (Shift: fine), Home and End go to its ends. The control with the keyboard's focus wears a
//! 1 px accent ring 2 px outside it.
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
	AnyElement, AnyView, App, Bounds, Context, Div, ElementId, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Role, SharedString,
	Stateful, Window, anchored, canvas, deferred, div, point, px,
};

use super::icons::{self, Icon};
use super::{Act, ArrowAct, BoolAct, Drag, IndexAct, Screen, ValueAct};
use crate::theme::{self, alpha, c, text};

/// how a button looks
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BtnKind {
	/// accent, accent ink: the one thing to do
	Primary,
	/// bg2, bg3 under the pointer
	Secondary,
	/// no fill; bg2 under the pointer, bg3 when pressed (a segment, a tab of a row)
	Ghost,
	/// error text, bg2 under the pointer
	Danger,
}

/// what a key does to a control
#[derive(Clone, Default)]
pub struct Keys {
	/// Enter or Space
	pub press: Option<Act>,
	/// the arrow keys: +1 up or right, -1 down or left; Shift: fine
	pub arrow: Option<ArrowAct>,
	pub home: Option<Act>,
	pub end: Option<Act>,
}

/// An item of a select's or a popover's menu.
pub struct MenuItem {
	pub title: String,
	/// under the title, small (a reason in error when disabled)
	pub detail: String,
	/// at the right, small text3
	pub trailing: String,
	pub selected: bool,
	pub enabled: bool,
	/// a group's name (micro), not an item
	pub heading: bool,
	/// a line between groups
	pub divider: bool,
	pub on: Option<Act>,
	/// the test's handle on it (Flutter's Key)
	pub key: Option<String>,
}

impl MenuItem {
	pub fn item(title: impl Into<String>, on: Option<Act>) -> Self {
		Self {
			title: title.into(),
			detail: String::new(),
			trailing: String::new(),
			selected: false,
			enabled: on.is_some(),
			heading: false,
			divider: false,
			on,
			key: None,
		}
	}

	pub fn heading(title: impl Into<String>) -> Self {
		Self { heading: true, enabled: true, ..Self::item(title, None) }
	}

	pub fn divider() -> Self {
		Self { divider: true, ..Self::item("", None) }
	}

	pub fn selected(mut self, on: bool) -> Self {
		self.selected = on;
		self
	}

	pub fn detail(mut self, d: impl Into<String>) -> Self {
		self.detail = d.into();
		self
	}

	pub fn trailing(mut self, t: impl Into<String>) -> Self {
		self.trailing = t.into();
		self
	}

	pub fn key(mut self, k: impl Into<String>) -> Self {
		self.key = Some(k.into());
		self
	}
}

/// the elevation of popovers, menus, dialogs and toasts: 0 8 24 rgba(0,0,0,0.55)
pub fn shadow() -> Vec<gpui::BoxShadow> {
	vec![gpui::BoxShadow {
		color: c(theme::SHADOW),
		offset: point(px(0.0), px(8.0)),
		blur_radius: px(24.0),
		spread_radius: px(0.0),
		inset: false,
	}]
}

/// A filled circle of `size` in `color` (hollow: its line only).
pub fn pip(color: u32, size: f32, hollow: bool) -> Div {
	let d = div().size(px(size)).flex_none().rounded_full();
	if hollow { d.border_1().border_color(c(color)) } else { d.bg(c(color)) }
}

/// A micro label: group names, column labels (11/14, 500, uppercase).
pub fn micro(s: &str, color: u32) -> Div {
	text(div(), theme::MICRO, color).child(s.to_uppercase())
}

/// One sentence in body text2 at the top of an area: an empty state.
pub fn empty_note(s: &str) -> Div {
	text(div(), theme::BODY, theme::TEXT2).child(s.to_string())
}

/// a tooltip's face: bg1, radius 8, the shadow, small text
pub struct Tip(pub SharedString);

impl Render for Tip {
	fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
		text(div(), theme::SMALL, theme::TEXT1)
			.max_w(px(360.0))
			.px(px(theme::S))
			.py(px(theme::XS + 2.0))
			.rounded(px(theme::RADIUS_POPOVER))
			.bg(c(theme::BG1))
			.shadow(shadow())
			.child(self.0.clone())
	}
}

/// `el` with a tooltip (after GPUI's 500 ms rest; nothing for an empty text)
pub fn tip(el: Stateful<Div>, s: impl Into<SharedString>) -> Stateful<Div> {
	let s: SharedString = s.into();
	if s.is_empty() {
		return el;
	}
	el.tooltip(move |_, cx: &mut App| -> AnyView { cx.new(|_| Tip(s.clone())).into() })
}

impl Screen {
	/// An invisible layer over a control that records where it was drawn, by its id
	/// (`self.layout`): the tests find a control by its id and press it as a user would.
	pub fn mark(&self, id: &str) -> AnyElement {
		let layout = self.layout.clone();
		let key = SharedString::from(id.to_string());
		canvas(
			|_, _, _| (),
			move |b: Bounds<Pixels>, _, _: &mut Window, _: &mut App| {
				layout.borrow_mut().insert(key.clone(), b);
			},
		)
		.absolute()
		.top_0()
		.left_0()
		.size_full()
		.into_any_element()
	}

	/// `el` as a control in the Tab order, named `name`, answering `keys`; its ring while it has the
	/// keyboard's focus. A disabled control is skipped.
	pub fn focusable(
		&mut self,
		el: Stateful<Div>,
		name: impl Into<SharedString>,
		radius: f32,
		keys: Keys,
		enabled: bool,
		window: &Window,
		cx: &mut Context<Self>,
	) -> Stateful<Div> {
		if !enabled {
			return el;
		}
		let name = name.into();
		let fh = self.focus_of(&name, cx);
		let ring = fh.is_focused(window) && window.last_input_was_keyboard();
		let el = el.track_focus(&fh).relative().on_key_down(cx.listener(move |s: &mut Screen, e: &KeyDownEvent, window, cx| {
			let fine = e.keystroke.modifiers.shift;
			let run = |f: &Option<Act>, s: &mut Screen, window: &mut Window, cx: &mut Context<Screen>| match f {
				Some(f) => {
					f(s, window, cx);
					true
				}
				None => false,
			};
			let handled = match e.keystroke.key.as_str() {
				"enter" | "space" => run(&keys.press, s, window, cx),
				"up" | "right" => keys.arrow.as_ref().map(|f| f(s, 1, fine, window, cx)).is_some(),
				"down" | "left" => keys.arrow.as_ref().map(|f| f(s, -1, fine, window, cx)).is_some(),
				"home" => run(&keys.home, s, window, cx),
				"end" => run(&keys.end, s, window, cx),
				_ => false,
			};
			if handled {
				cx.stop_propagation();
				cx.notify();
			}
		}));
		if ring {
			el.child(
				div()
					.absolute()
					.top(px(-2.0))
					.left(px(-2.0))
					.right(px(-2.0))
					.bottom(px(-2.0))
					.border_1()
					.border_color(c(theme::ACCENT))
					.rounded(px(radius + 2.0)),
			)
		} else {
			el
		}
	}

	/// a control that lights up under the pointer (its id in `hover`)
	pub fn hoverable(&self, el: Stateful<Div>, id: &SharedString, cx: &mut Context<Self>) -> Stateful<Div> {
		let i = id.clone();
		el.on_hover(cx.listener(move |s: &mut Screen, on: &bool, _, cx| s.set_hover(&i, *on, cx)))
	}

	/// A button, 28 px, radius 4, body 500: a label, an icon, or both. Disabled (None): 35 %
	/// opacity, the reason in the tooltip. `pressed`: selected (bg3).
	pub fn btn(
		&mut self,
		id: &str,
		label: &str,
		icon: Option<Icon>,
		kind: BtnKind,
		pressed: bool,
		tooltip: &str,
		on: Option<Act>,
		window: &Window,
		cx: &mut Context<Self>,
	) -> Stateful<Div> {
		let sid: SharedString = id.to_string().into();
		let enabled = on.is_some();
		let hover = enabled && self.is_hover(&sid);
		let (bg, fg) = match kind {
			BtnKind::Primary => (Some(theme::ACCENT), theme::ACCENT_INK),
			BtnKind::Secondary => (Some(if pressed || hover { theme::BG3 } else { theme::BG2 }), theme::TEXT1),
			BtnKind::Ghost => (
				if pressed {
					Some(theme::BG3)
				} else if hover {
					Some(theme::BG2)
				} else {
					None
				},
				if pressed || hover { theme::TEXT1 } else { theme::TEXT2 },
			),
			BtnKind::Danger => (hover.then_some(theme::BG2), theme::ERROR),
		};
		let name = if label.is_empty() { tooltip } else { label };
		let mut el = div()
			.id(ElementId::Name(sid.clone()))
			.occlude()
			.role(Role::Button)
			.aria_label(SharedString::from(name.to_string()))
			.h(px(theme::CONTROL))
			.flex()
			.flex_none()
			.items_center()
			.justify_center()
			.gap(px(theme::XS + 2.0))
			.rounded(px(theme::RADIUS_SMALL))
			.when(!enabled, |el| el.opacity(0.35));
		el = if label.is_empty() { el.min_w(px(theme::CONTROL)) } else { el.px(px(theme::M)) };
		if let Some(bg) = bg {
			el = el.bg(c(bg));
		}
		if let Some(i) = icon {
			el = el.child(icons::icon(i, fg, 16.0));
		}
		if !label.is_empty() {
			el = el.child(text(div(), theme::BODY.weight(500), fg).whitespace_nowrap().truncate().child(label.to_string()));
		}
		el = self.hoverable(el, &sid, cx).relative().child(self.mark(&sid));
		el = tip(el, tooltip.to_string());
		if let Some(f) = on.clone() {
			el = el.cursor_pointer().on_click(cx.listener(move |s: &mut Screen, _, window, cx| {
				f(s, window, cx);
				cx.notify();
			}));
		}
		self.focusable(el, sid.clone(), theme::RADIUS_SMALL, Keys { press: on, ..Default::default() }, enabled, window, cx)
	}

	/// A 28 x 28 ghost icon button, always with a tooltip.
	pub fn icon_btn(
		&mut self,
		id: &str,
		icon: Icon,
		tooltip: &str,
		pressed: bool,
		on: Option<Act>,
		window: &Window,
		cx: &mut Context<Self>,
	) -> Stateful<Div> {
		self.btn(id, "", Some(icon), BtnKind::Ghost, pressed, tooltip, on, window, cx)
	}

	/// Ghost segments in one row; the selected one bg3 / text1; no outer border. `items`: the id
	/// suffix, label and tooltip of each; `on(i)`: the i-th chosen.
	pub fn seg(
		&mut self,
		id: &str,
		items: &[(&str, &str, &str)],
		selected: Option<usize>,
		on: IndexAct,
		window: &Window,
		cx: &mut Context<Self>,
	) -> Div {
		let mut row = div().flex().flex_none().items_center();
		for (i, (key, label, tooltip)) in items.iter().enumerate() {
			let f = on.clone();
			let b = self.btn(
				&format!("{id}-{key}"),
				label,
				None,
				BtnKind::Ghost,
				selected == Some(i),
				tooltip,
				Some(Rc::new(move |s, w, cx| f(s, i, w, cx))),
				window,
				cx,
			);
			row = row.child(b);
		}
		row
	}

	/// A toggle: a 28 x 16 pill, bg3 off, accent on, a 12 px white knob; the label at its right.
	pub fn toggle(
		&mut self,
		id: &str,
		value: bool,
		label: Option<&str>,
		tooltip: &str,
		on: Option<BoolAct>,
		window: &Window,
		cx: &mut Context<Self>,
	) -> Stateful<Div> {
		let enabled = on.is_some();
		let press: Option<Act> = on.map(|f| -> Act { Rc::new(move |s, w, cx| f(s, !value, w, cx)) });
		let pill = div()
			.w(px(28.0))
			.h(px(16.0))
			.flex_none()
			.p(px(2.0))
			.flex()
			.items_center()
			.when(value, |el| el.justify_end())
			.rounded_full()
			.bg(c(if value { theme::ACCENT } else { theme::BG3 }))
			.child(div().size(px(12.0)).rounded_full().bg(c(theme::WHITE)));
		let mut el = div()
			.id(ElementId::Name(id.to_string().into()))
			.occlude()
			.role(Role::Switch)
			.aria_label(SharedString::from(label.unwrap_or(tooltip).to_string()))
			.flex()
			.flex_none()
			.items_center()
			.gap(px(theme::S))
			.when(!enabled, |el| el.opacity(0.35))
			.child(pill);
		if let Some(l) = label {
			el = el.child(text(div(), theme::BODY, theme::TEXT2).whitespace_nowrap().child(l.to_string()));
		}
		el = el.relative().child(self.mark(id));
		el = tip(el, tooltip.to_string());
		if let Some(f) = press.clone() {
			el = el.cursor_pointer().on_click(cx.listener(move |s: &mut Screen, _, window, cx| {
				f(s, window, cx);
				cx.notify();
			}));
		}
		self.focusable(el, id.to_string(), 8.0, Keys { press, ..Default::default() }, enabled, window, cx)
	}

	/// A select's closed face: bg2 (bg3 under the pointer), 28 px, the label, a chevron in text3;
	/// a click opens its menu (the popover `menu` under it). `width`: fixed, else its label's.
	pub fn select(
		&mut self,
		id: &str,
		label: &str,
		items: Vec<MenuItem>,
		width: Option<f32>,
		tooltip: &str,
		enabled: bool,
		window: &Window,
		cx: &mut Context<Self>,
	) -> Stateful<Div> {
		let sid: SharedString = id.to_string().into();
		let hover = enabled && self.is_hover(&sid);
		let mut el = div()
			.id(ElementId::Name(sid.clone()))
			.occlude()
			.role(Role::ComboBox)
			.aria_label(SharedString::from(label.to_string()))
			.relative()
			.h(px(theme::CONTROL))
			.pl(px(theme::S + 2.0))
			.pr(px(theme::XS + 2.0))
			.flex()
			.flex_none()
			.items_center()
			.gap(px(theme::XS))
			.rounded(px(theme::RADIUS_SMALL))
			.bg(c(if hover { theme::BG3 } else { theme::BG2 }))
			.when(!enabled, |el| el.opacity(0.35))
			.child(text(div(), theme::BODY, theme::TEXT1).flex_1().min_w_0().whitespace_nowrap().truncate().child(label.to_string()))
			.child(icons::icon(Icon::ChevronDown, theme::TEXT3, 16.0));
		if let Some(w) = width {
			el = el.w(px(w));
		}
		el = self.hoverable(el, &sid, cx).child(self.mark(&sid));
		el = tip(el, tooltip.to_string());
		let open: Act = {
			let sid = sid.clone();
			Rc::new(move |s, _, _| s.toggle_menu(&sid))
		};
		if enabled {
			let o = open.clone();
			el = el.cursor_pointer().on_click(cx.listener(move |s: &mut Screen, _, window, cx| {
				o(s, window, cx);
				cx.notify();
			}));
		}
		if self.menu.as_ref() == Some(&sid) {
			el = el.child(self.popover_menu(items, 120.0f32.max(width.unwrap_or(0.0)), window, cx));
		}
		self.focusable(el, sid.clone(), theme::RADIUS_SMALL, Keys { press: Some(open), ..Default::default() }, enabled, window, cx)
	}

	/// A menu under what opened it (it is that element's child): bg1, radius 8, the shadow; rows
	/// 28 high, the current one in the accent; a press outside or Esc closes it.
	pub fn popover_menu(&mut self, items: Vec<MenuItem>, min_w: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
		let max_h = (f32::from(window.viewport_size().height) - theme::HEADER - 16.0).clamp(120.0, 520.0);
		let mut list = div()
			.id("menu")
			.occlude()
			.min_w(px(min_w))
			.max_w(px(560.0))
			.max_h(px(max_h))
			.overflow_y_scroll()
			.py(px(theme::XS))
			.rounded(px(theme::RADIUS_POPOVER))
			.bg(c(theme::BG1))
			.shadow(shadow())
			.on_mouse_down_out(cx.listener(|s: &mut Screen, _, _, cx| {
				s.menu = None;
				cx.notify();
			}));
		for (n, it) in items.into_iter().enumerate() {
			list = list.child(self.menu_row(n, it, cx));
		}
		div()
			.absolute()
			.left_0()
			.top_full()
			.child(deferred(anchored().offset(point(px(0.0), px(4.0))).snap_to_window_with_margin(px(8.0)).child(list)).priority(2))
			.into_any_element()
	}

	fn menu_row(&mut self, n: usize, it: MenuItem, cx: &mut Context<Self>) -> AnyElement {
		if it.divider {
			return div().my(px(theme::XS)).h(px(1.0)).bg(c(theme::HAIRLINE)).into_any_element();
		}
		if it.heading {
			return div().px(px(theme::M)).pt(px(theme::S)).pb(px(theme::XS)).child(micro(&it.title, theme::TEXT3)).into_any_element();
		}
		let sid: SharedString = it.key.clone().unwrap_or_else(|| format!("menu-row-{n}")).into();
		let hover = it.enabled && self.is_hover(&sid);
		let color = if !it.enabled {
			theme::TEXT3
		} else if it.selected {
			theme::ACCENT
		} else {
			theme::TEXT1
		};
		let mut main = div().flex_1().min_w_0().flex().flex_col().child(text(div(), theme::BODY, color).truncate().child(it.title.clone()));
		if !it.detail.is_empty() {
			main = main.child(text(div(), theme::SMALL, theme::TEXT3).child(it.detail.clone()));
		}
		let mut row = div()
			.id(ElementId::Name(sid.clone()))
			.min_h(px(theme::ROW))
			.px(px(theme::M))
			.py(px(theme::XS))
			.flex()
			.items_center()
			.gap(px(theme::M))
			.when(hover, |el| el.bg(c(theme::BG2)))
			.child(main);
		if !it.trailing.is_empty() {
			row = row.child(text(div(), theme::SMALL, theme::TEXT3).flex_none().child(it.trailing.clone()));
		}
		row = self.hoverable(row, &sid, cx).relative().child(self.mark(&sid));
		if it.enabled
			&& let Some(f) = it.on
		{
			row = row.cursor_pointer().on_click(cx.listener(move |s: &mut Screen, _, window, cx| {
				s.menu = None;
				f(s, window, cx);
				cx.notify();
			}));
		}
		row.into_any_element()
	}

	/// A horizontal slider: a 4 px track (accent up to the value, bg3 after), a 14 px text1 thumb
	/// ringed in bg0. `v` in 0..1; `on(v, phase)` while dragged ("begin", "change", "end"), and
	/// for the arrow keys (a 1/100 step, Shift 1/1000), Home and End.
	pub fn slider(&mut self, id: &str, v: f64, name: &str, on: Option<ValueAct>, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
		let enabled = on.is_some();
		let v = v.clamp(0.0, 1.0) as f32;
		let sid: SharedString = id.to_string().into();
		let layout = self.layout.clone();
		let key = sid.clone();
		let track = canvas(
			|_, _, _| (),
			move |b: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
				layout.borrow_mut().insert(key.clone(), b);
				let (x0, w) = (b.origin.x + px(9.0), b.size.width - px(18.0));
				let y = b.origin.y + b.size.height / 2.0;
				let r = Bounds { origin: point(x0, y - px(2.0)), size: gpui::size(w, px(4.0)) };
				window.paint_quad(gpui::fill(r, c(theme::BG3)).corner_radii(px(2.0)));
				let a = Bounds { origin: r.origin, size: gpui::size(w * v, px(4.0)) };
				window.paint_quad(gpui::fill(a, c(if enabled { theme::ACCENT } else { theme::TEXT3 })).corner_radii(px(2.0)));
				let tx = x0 + w * v;
				for (rad, col) in [(9.0, theme::BG0), (7.0, if enabled { theme::TEXT1 } else { theme::TEXT3 })] {
					let t = Bounds { origin: point(tx - px(rad), y - px(rad)), size: gpui::size(px(2.0 * rad), px(2.0 * rad)) };
					window.paint_quad(gpui::fill(t, c(col)).corner_radii(px(rad)));
				}
			},
		)
		.size_full();
		let mut el = div()
			.id(ElementId::Name(sid.clone()))
			.role(Role::Slider)
			.aria_label(SharedString::from(name.to_string()))
			.h(px(18.0))
			.w_full()
			.relative()
			.child(track);
		let Some(f) = on else { return el };
		let fd = f.clone();
		el = el.cursor_pointer().on_mouse_down(
			MouseButton::Left,
			cx.listener({
				let sid = sid.clone();
				move |s: &mut Screen, e: &MouseDownEvent, window, cx| {
					let Some(b) = s.layout.borrow().get(&sid).copied() else { return };
					s.start_drag(Drag::Slider { on: fd.clone(), bounds: b, last: v as f64 }, e.position, window, cx);
				}
			}),
		);
		let step = |d: f64| -> Act {
			let f = f.clone();
			Rc::new(move |s, w, cx| f(s, d, "end", w, cx))
		};
		let fa = f.clone();
		let keys = Keys {
			arrow: Some(Rc::new(move |s, dir, fine, w, cx| {
				let nv = (v as f64 + dir as f64 * if fine { 0.001 } else { 0.01 }).clamp(0.0, 1.0);
				fa(s, nv, "end", w, cx)
			})),
			home: Some(step(0.0)),
			end: Some(step(1.0)),
			..Default::default()
		};
		self.focusable(el, sid.clone(), 9.0, keys, enabled, window, cx)
	}

	/// a hollow or filled pip with a tooltip (a status light)
	pub fn light(&self, id: &str, color: u32, size: f32, hollow: bool, tooltip: &str) -> Stateful<Div> {
		tip(div().id(ElementId::Name(id.to_string().into())).child(pip(color, size, hollow)), tooltip.to_string())
	}

	/// text2 small: a hint under a control
	pub fn hint(&self, s: &str) -> Div {
		text(div(), theme::SMALL, theme::TEXT3).child(s.to_string())
	}

	/// an accent-tinted chip (DEMO, VIRTUAL): small, 500, the colour on its 14 % tint
	pub fn chip(&self, s: &str, color: u32) -> Div {
		text(div(), theme::SMALL.weight(500), color)
			.px(px(6.0))
			.py(px(1.0))
			.rounded(px(theme::RADIUS_SMALL))
			.bg(alpha(color, 0.14))
			.child(s.to_string())
	}
}
