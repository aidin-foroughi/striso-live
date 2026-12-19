//! Stage mode (DESIGN.md 6.1, F or F11; Esc leaves): the board fills the window, the header
//! shrinks to a 24 px strip (dot, sound name, CPU), the chord sits over the bottom 80 px in the
//! stage type, labels are 1.3 times larger. Readable from two metres. The strip is the window's
//! title bar meanwhile: it drags the window.
use gpui::prelude::*;
use gpui::{AnyElement, Context, MouseButton, MouseDownEvent, Window, WindowControlArea, div, px};

use super::controls::pip;
use super::icons::Icon;
use super::live_panel::roman_text;
use super::{Screen, act};
use crate::controller::Dot;
use crate::theme::{self, alpha, c, text};

impl Screen {
	pub(super) fn stage_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let lost = ctl.lost() || ctl.problem().is_some();
		let (col, hollow) = match ctl.dot() {
			_ if lost => (theme::ERROR, false),
			Dot::Off => (theme::TEXT3, true),
			Dot::On => (theme::OK, false),
			Dot::Virtual => (theme::DEMO, false),
			Dot::Busy => (theme::ACCENT, false),
		};
		let voice_empty = ctl.st().voice_name.is_empty();
		let title = if voice_empty { "Nothing playing".to_string() } else { ctl.sound_title() };
		let mut right = div().flex().flex_none().items_center();
		if ctl.connected() {
			let load = ctl.st().load;
			let t = load.map_or("–".to_string(), |l| format!("{:.0}%", l.avg_pct()));
			let hot = load.is_some_and(|l| l.avg_pct() > 70.0);
			right = right.child(text(div(), theme::SMALL, if hot { theme::ACCENT } else { theme::TEXT2 }).child(t));
		}
		let exit = self.icon_btn(
			"stage-exit",
			Icon::FullscreenExit,
			"Leave stage mode (Esc)",
			false,
			act(|s, _, cx| {
				s.ctl.set_stage(false);
				cx.notify();
			}),
			window,
			cx,
		);
		right = right.child(div().w(px(theme::M))).child(exit.h(px(theme::STAGE_STRIP)));
		let mut drag = div().id("stage-bar").absolute().size_full();
		drag = if cfg!(windows) {
			drag.window_control_area(WindowControlArea::Drag)
		} else {
			drag.on_mouse_down(MouseButton::Left, |e: &MouseDownEvent, window, _| {
				if e.click_count >= 2 {
					window.titlebar_double_click();
				} else {
					window.start_window_move();
				}
			})
		};
		// (the window's own buttons at the strip's right end: shell, header.rs)
		let room = if self.chrome.draws_controls { 3.0 * super::header::CAPTION_BUTTON + theme::S } else { theme::GUTTER };
		let controls = self.window_controls(theme::STAGE_STRIP, window, cx);
		let strip = div().h(px(theme::STAGE_STRIP)).flex_none().relative().child(drag).children(controls).child(
			div()
				.absolute()
				.size_full()
				.pl(px(theme::GUTTER))
				.pr(px(room))
				.flex()
				.items_center()
				.child(pip(col, 6.0, hollow))
				.child(div().w(px(theme::S)))
				.child(text(div(), theme::BODY.weight(500), theme::TEXT1).flex_1().min_w_0().truncate().child(title))
				.child(right),
		);
		let board = self.board_stage(false, 1.3, window, cx);
		let (a, released) = {
			let h = ctl.harmony();
			(h.shown.clone(), h.released)
		};
		let key = ctl.st().current_key.as_ref().map(|k| k.name.clone()).unwrap_or_default();
		let mut chord = div()
			.absolute()
			.left_0()
			.right_0()
			.bottom_0()
			.h(px(80.0))
			.bg(alpha(theme::BG0, 0.6))
			.px(px(theme::XL))
			.flex()
			.items_center()
			.child(
				text(div(), theme::STAGE, theme::TEXT1)
					.id("stage-chord")
					.flex_shrink(1.0)
					.min_w_0()
					.truncate()
					.when(released, |el| el.opacity(0.42))
					.child(a.as_ref().map_or(String::new(), |a| a.name.clone())),
			)
			.child(div().w(px(theme::XL)).flex_none());
		if let Some(r) = a.as_ref().and_then(|a| a.roman.as_ref()) {
			chord = chord.child(roman_text(r, 40.0, c(theme::ACCENT)));
		}
		chord = chord.child(div().flex_1()).child(text(div(), theme::SOUND, theme::TEXT2).whitespace_nowrap().child(key));
		div()
			.id("stage")
			.size_full()
			.flex()
			.flex_col()
			.child(strip)
			.child(
				div()
					.flex_1()
					.min_h_0()
					.relative()
					.child(div().absolute().top_0().left_0().right_0().bottom(px(40.0)).child(board))
					.child(chord),
			)
			.into_any_element()
	}
}
