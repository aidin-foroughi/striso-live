//! The scale picker: about 66 scales in grouped sections, type to search, each row with its degree
//! formula ("1 2 ♭3 4 5 ♭6 ♮7") and a tooltip.
use std::collections::HashSet;

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, Focusable, SharedString, Window, anchored, deferred, div, point, px};
use striso_proto::harmony::{SCALE_GROUPS, scale_def, scale_formula};

use super::Screen;
use super::controls::{micro, shadow, tip};
use super::icons::{self, Icon};
use crate::theme::{self, c, text};

const MENU: &str = "key-scale";

/// A scale's name for the face ("No key" for off).
pub fn scale_label(id: &str) -> String {
	if id == "off" { "No key".into() } else { scale_def(id).map_or(id.to_string(), |s| s.label.clone()) }
}

/// Whether a scale matches a search: its name, its id, or its formula (b and # for ♭ and ♯).
pub fn scale_matches(id: &str, q: &str) -> bool {
	let q = q.trim().to_lowercase();
	if q.is_empty() {
		return true;
	}
	let Some(s) = scale_def(id) else { return false };
	s.label.to_lowercase().contains(&q)
		|| s.key.to_lowercase().contains(&q)
		|| scale_formula(id).replace('♭', "b").replace('♯', "#").contains(&q)
}

/// The scales a search finds, in the groups' order, each once.
pub fn scale_search(q: &str) -> Vec<&'static str> {
	let mut seen = HashSet::new();
	SCALE_GROUPS.iter().flat_map(|(_, ids)| ids.iter().copied()).filter(|id| scale_matches(id, q) && seen.insert(*id)).collect()
}

impl Screen {
	/// The scale's face (a select: 180 px) and, when open, its menu.
	pub fn scale_picker(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let sid: SharedString = MENU.into();
		let hover = self.is_hover(MENU);
		let tooltip = if value == "off" {
			"Pick a scale: highlighting, degrees and roman numerals".to_string()
		} else {
			format!("{}: {}", scale_label(value), scale_formula(value))
		};
		let mut face = div()
			.id(ElementId::Name(sid.clone()))
			.relative()
			.child(self.mark(MENU))
			.h(px(theme::CONTROL))
			.w(px(180.0))
			.pl(px(theme::S + 2.0))
			.pr(px(theme::XS + 2.0))
			.flex()
			.flex_none()
			.items_center()
			.gap(px(theme::XS))
			.rounded(px(theme::RADIUS_SMALL))
			.bg(c(if hover { theme::BG3 } else { theme::BG2 }))
			.cursor_pointer()
			.child(text(div(), theme::BODY, theme::TEXT1).flex_shrink(1.0).min_w_0().truncate().child(scale_label(value)))
			.child(icons::icon(Icon::ChevronDown, theme::TEXT3, 16.0))
			.on_click(cx.listener(|s: &mut Screen, _, _, cx| {
				let id: SharedString = MENU.into();
				s.drop_field("scale-search");
				s.toggle_menu(&id);
				cx.notify();
			}));
		face = self.hoverable(face, &sid, cx);
		face = tip(face, tooltip);
		if self.menu.as_ref().is_some_and(|m| m == MENU) {
			face = face.child(self.scale_menu(value, window, cx));
		}
		face.into_any_element()
	}

	fn pick_scale(&mut self, id: &str, cx: &mut Context<Self>) {
		self.menu = None;
		self.drop_field("scale-search");
		self.ctl.set_key(None, Some(id));
		cx.notify();
	}

	fn scale_menu(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let weak = cx.entity().downgrade();
		let w2 = weak.clone();
		let w3 = weak.clone();
		let field = self.text_field(
			"scale-search",
			"",
			"Search scales (name or 1 2 b3…)",
			move |t| {
				let mut t = t
					.on_change(move |_, _, cx| {
						let _ = weak.update(cx, |_, cx| cx.notify());
					})
					.on_submit(move |q, _, cx| {
						let q = q.to_string();
						let _ = w2.update(cx, |s, cx| {
							if let Some(first) = scale_search(&q).first() {
								s.pick_scale(first, cx);
							}
						});
					})
					.on_cancel(move |_, _, cx| {
						let _ = w3.update(cx, |s, cx| {
							s.menu = None;
							cx.notify();
						});
					});
				t.max_len = Some(40);
				t
			},
			cx,
		);
		let focus = field.read(cx).focus_handle(cx);
		if !focus.is_focused(window) {
			window.focus(&focus, cx);
		}
		let q = field.read(cx).content.clone();
		let searching = !q.trim().is_empty();
		let mut rows: Vec<AnyElement> = Vec::new();
		if searching {
			let found = scale_search(&q);
			if found.is_empty() {
				rows.push(text(div(), theme::BODY, theme::TEXT2).p(px(theme::M)).child("No scale matches.").into_any_element());
			}
			for id in found {
				rows.push(self.scale_row(id, value, cx));
			}
		} else {
			rows.push(self.scale_row("off", value, cx));
			for (group, ids) in SCALE_GROUPS.iter() {
				rows.push(div().px(px(theme::M)).pt(px(theme::M)).pb(px(theme::XS)).child(micro(group, theme::TEXT3)).into_any_element());
				for id in ids.iter() {
					rows.push(self.scale_row(id, value, cx));
				}
			}
		}
		let height = (f32::from(window.viewport_size().height) - theme::HEADER - 120.0).clamp(200.0, 560.0);
		let list = div()
			.id("scale-menu")
			.occlude()
			.w(px(400.0))
			.h(px(height))
			.flex()
			.flex_col()
			.rounded(px(theme::RADIUS_POPOVER))
			.bg(c(theme::BG1))
			.shadow(shadow())
			.on_mouse_down_out(cx.listener(|s: &mut Screen, _, _, cx| {
				s.menu = None;
				cx.notify();
			}))
			.child(div().p(px(theme::S)).flex_none().child(field))
			.child(div().id("scale-rows").flex_1().min_h_0().overflow_y_scroll().pb(px(theme::S)).children(rows));
		div()
			.absolute()
			.left_0()
			.top_full()
			.child(deferred(anchored().offset(point(px(0.0), px(theme::XS))).snap_to_window_with_margin(px(8.0)).child(list)).priority(2))
			.into_any_element()
	}

	fn scale_row(&mut self, id: &'static str, value: &str, cx: &mut Context<Self>) -> AnyElement {
		let sid: SharedString = format!("scale-{id}").into();
		let hover = self.is_hover(&sid);
		let selected = id == value;
		let formula = if id == "off" { String::new() } else { scale_formula(id) };
		let label = scale_label(id);
		let mut row = div()
			.id(ElementId::Name(sid.clone()))
			.relative()
			.child(self.mark(&sid))
			.h(px(theme::ROW))
			.px(px(theme::M))
			.flex()
			.items_center()
			.when(hover, |el| el.bg(c(theme::BG2)))
			.cursor_pointer()
			.child(
				text(div(), theme::BODY.weight(if selected { 500 } else { 400 }), if selected { theme::ACCENT } else { theme::TEXT1 })
					.flex_1()
					.min_w_0()
					.truncate()
					.child(label.clone()),
			)
			.child(text(div(), theme::SMALL, theme::TEXT3).child(formula.clone()))
			.on_click(cx.listener(move |s: &mut Screen, _, _, cx| s.pick_scale(id, cx)));
		row = self.hoverable(row, &sid, cx);
		if !formula.is_empty() {
			row = tip(row, format!("{label}: {formula}"));
		}
		row.into_any_element()
	}
}
