//! The console drawer (DESIGN.md 3): pulled up from the bottom edge (a 6 px grab zone, a hairline
//! on hover), 240 px, mono 12 on bg1. The header row holds Clear, the log path, the MIDI monitor and
//! the Stc + field; the diagnostics line sits above the log. Every app error lands here and in the
//! log file.
use gpui::prelude::*;
use gpui::{AnyElement, Context, CursorStyle, Window, div, px};

use super::controls::{BtnKind, tip};
use super::icons::Icon;
use super::{Screen, act};
use crate::app_log::{LogKind, app_log};
use crate::theme::{self, c, mono, text};

/// how many of the log's last lines the drawer shows
const SHOWN: usize = 500;

impl Screen {
	pub(super) fn console_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let open = self.ctl.st().console_open;
		let line = self.shell.console_hover || open;
		let grab = tip(
			div()
				.id("console-toggle")
				.h(px(6.0))
				.w_full()
				.flex_none()
				.cursor(CursorStyle::ResizeRow)
				.on_hover(cx.listener(|s: &mut Screen, on: &bool, _, cx| {
					s.shell.console_hover = *on;
					cx.notify();
				}))
				.on_click(cx.listener(|s: &mut Screen, _, _, cx| {
					let o = !s.ctl.st().console_open;
					s.ctl.set_console(o);
					cx.notify();
				}))
				.child(div().h(px(1.0)).w_full().when(line, |el| el.bg(c(theme::HAIRLINE)))),
			if open { "Close the console (`)" } else { "Console (`)" },
		);
		let grab = self.marked(grab, "console-toggle");
		let mut col = div().flex().flex_col().flex_none().w_full().child(grab);
		if !open {
			return col.into_any_element();
		}
		let log = app_log();
		let clear = self.btn("console-clear", "Clear", None, BtnKind::Ghost, false, "", act(|_, _, _| app_log().clear()), window, cx);
		let monitor = self.ctl.st().midi_monitor;
		let midi = self.btn(
			"midi-monitor",
			"MIDI in",
			None,
			BtnKind::Ghost,
			monitor,
			"The board's MIDI monitor (StcM): every MIDI message the firmware gets, in this log",
			if self.ctl.can_send() { act(move |s, _, _| s.run(move |c| async move { c.set_midi_monitor(!monitor).await })) } else { None },
			window,
			cx,
		);
		let view = cx.entity().downgrade();
		let field = self.text_field(
			"console-cmd",
			"",
			"I",
			move |t| {
				let mut t = t.on_submit(move |v, _, cx| {
					let v = v.to_string();
					let _ = view.update(cx, |s, cx| s.console_send(v, cx));
				});
				t.max_len = Some(4);
				t.mono = true;
				t
			},
			cx,
		);
		let send = self.btn(
			"console-send",
			"Send",
			None,
			BtnKind::Ghost,
			false,
			"One command character, e.g. I threads or P profile. B, D and C are blocked here.",
			act(|s, _, cx| {
				let v = s.field_text("console-cmd", cx);
				s.console_send(v, cx);
			}),
			window,
			cx,
		);
		let close = self.icon_btn("console-close", Icon::Close, "Close (`)", false, act(|s, _, _| s.ctl.set_console(false)), window, cx);
		let path = log.file_path().map(|p| p.display().to_string());
		let mut head = div()
			.flex()
			.items_center()
			.child(text(div(), theme::TITLE, theme::TEXT1).child("Console"))
			.child(div().w(px(theme::M)))
			.child(clear)
			.child(div().w(px(theme::M)));
		head = match path {
			Some(p) => head.child(mono(div(), 11.0, theme::TEXT3).flex_1().min_w_0().whitespace_nowrap().truncate().child(p)),
			None => head.child(div().flex_1()),
		};
		head = head
			.child(midi)
			.child(div().w(px(theme::M)))
			.child(mono(div(), 12.0, theme::TEXT2).child("Stc +"))
			.child(div().w(px(theme::XS)))
			.child(div().w(px(64.0)).flex_none().child(field))
			.child(div().w(px(theme::XS)))
			.child(send)
			.child(close);
		let diag = mono(div().id("diag"), 11.0, theme::TEXT3).py(px(theme::XS)).line_clamp(2).child(self.ctl.diagnostics_text());
		let lines = log.lines();
		if lines.len() != self.shell.console_lines {
			self.shell.console_lines = lines.len();
			self.shell.console_scroll.scroll_to_bottom();
		}
		let mut list =
			div().id("console-log").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.shell.console_scroll).flex().flex_col();
		for l in lines.iter().skip(lines.len().saturating_sub(SHOWN)) {
			let col = match l.kind {
				LogKind::Err => theme::ERROR,
				LogKind::Out => theme::ACCENT,
				LogKind::Info => theme::TEXT2,
			};
			list = list.child(mono(div(), 12.0, col).child(format!("{}  {}", l.stamp(), l.text)));
		}
		col = col.child(
			div()
				.id("console")
				.h(px(theme::CONSOLE))
				.flex_none()
				.bg(c(theme::BG1))
				.px(px(theme::GUTTER))
				.py(px(theme::S))
				.flex()
				.flex_col()
				.child(head)
				.child(diag)
				.child(list),
		);
		col.into_any_element()
	}

	/// The Stc + field's command to the board (its text cleared)
	fn console_send(&mut self, v: String, cx: &mut Context<Self>) {
		if let Some(e) = self.inputs.get("console-cmd").cloned() {
			e.update(cx, |t, cx| t.set_text("", cx));
		}
		self.run(move |c| async move { c.console_send(&v).await });
		cx.notify();
	}
}
