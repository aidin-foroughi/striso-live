//! The header (DESIGN.md 3, docs/flows.md 3): brand and name, the instrument (Striso | Virtual),
//! the tabs centred, the CPU sparkline, Through PC while the Striso plays (a toggle and a level
//! pip; the recording time while recording) or the MIDI input while Virtual plays, the status line
//! (a click opens the console) and the one button that ends what plays (Disconnect, Stop, Cancel).
//! It is the window's title bar too (title_bar.dart): wherever no control is, a drag moves the
//! window, a double click maximizes it, a right click opens the window's menu; Windows and Linux:
//! the window's own buttons (46 px each) at the right end; macOS: the traffic lights at the left.
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
	AnyElement, App, Bounds, Context, CursorStyle, ElementId, MouseButton, MouseDownEvent, Pixels, ResizeEdge, Role, SharedString, Window,
	WindowControlArea, canvas, div, px,
};

use super::controls::{BtnKind, tip};
use super::icons::Icon;
use super::paint::{Painter, text_width};
use super::{Screen, act};
use crate::controller::AppTab;
use crate::session::Mode;
use crate::theme::{self, alpha, c, text};

/// one of the window's own buttons, as Flutter's (and the system's)
pub const CAPTION_BUTTON: f32 = 46.0;
/// the traffic lights' room at the bar's left (macOS): the first light 16 px in, each 14 wide and 23
/// apart (AppKit's 9 px gap since macOS 26, 6 before: the room is the wider one's), 12 px after
/// the last
pub const LIGHTS_ROOM: f32 = 16.0 + 2.0 * 23.0 + 14.0 + 12.0;

const TABS: [(AppTab, &str, &str, &str); 3] = [
	(AppTab::Play, "play", "Play", "Voices, the board, chords and the hero knobs (Ctrl+1)"),
	(AppTab::Sound, "sound", "Sound", "Every voice and effect parameter, your sounds, the morph pad (Ctrl+2)"),
	(AppTab::Setup, "setup", "Setup", "Touch sensitivity, key equalizer, settings keys, Save to Striso (Ctrl+3)"),
];

impl Screen {
	pub(super) fn header(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		// the keys reach the app with nothing else focused (a dialog's field gone, a click on bare space)
		if window.focused(cx).is_none() {
			window.focus(&self.root, cx);
		}
		let width = f32::from(window.viewport_size().width);
		let narrow = width < 1100.0;
		let lights = self.chrome.window_bar && self.chrome.traffic_lights && !window.is_fullscreen();
		let drawn = self.chrome.draws_controls;
		// the window buttons' room: the drawn ones end the bar, flush with the window's corner
		let pad_l = if lights { LIGHTS_ROOM } else { theme::GUTTER };
		let pad_r = if drawn { 3.0 * CAPTION_BUTTON + theme::S } else { theme::GUTTER };
		// the traffic lights take the left end: the name gives way sooner, so the instrument control
		// stays clear of the centred tabs
		let show_name = !narrow && (!lights || width >= 1400.0);
		// Through PC's label only where there is room; the status text gets what is left of the
		// right half after the centred tabs, so the two never meet
		let through_label = width >= 1280.0;
		let connected = self.ctl.connected();
		let playing = self.ctl.playing();
		let recording = self.ctl.audio.recording();
		let label = self.ctl.connect_label();
		let right_room = width / 2.0 - 110.0 - pad_r;
		let others = if connected && width >= 1000.0 { 56.0 + theme::S + 32.0 + theme::XL } else { 0.0 }
			+ if playing == Some(Mode::Virtual) && !narrow { 40.0 } else { 0.0 }
			+ 150.0
			+ if through_label { 118.0 } else { 46.0 }
			+ theme::L
			+ if recording { 60.0 } else { 0.0 }
			+ 16.0
			+ theme::M
			+ if label.is_empty() { 0.0 } else { 104.0 };
		let status_max = (right_room - others).clamp(72.0, if narrow { 140.0 } else { 280.0 });

		// the name is not a control: a drag on it moves the window
		let mut brand = div().flex().flex_none().items_center().child(super::chrome::brand_mark(20.0)).child(div().w(px(theme::S)));
		if show_name {
			brand = brand
				.child(text(div(), theme::TITLE, theme::TEXT1).child("Striso"))
				.child(text(div(), theme::TITLE.weight(400), theme::TEXT2).child(" Live"));
		}
		let mode = self.mode_control(narrow, window, cx);
		let mut row = div().absolute().top_0().left_0().size_full().flex().items_center().pl(px(pad_l)).pr(px(pad_r)).child(brand);
		row = row
			.child(div().w(px(if lights && narrow { theme::S } else { theme::L })).flex_none())
			.child(mode)
			.child(div().flex_1().min_w_0());
		if connected && width >= 1000.0 {
			row = row.child(self.cpu_indicator()).child(div().w(px(theme::XL)).flex_none());
		}
		// narrower than the window can get: the drawn window buttons keep their place, the input or
		// Through PC gives way
		if !(width < theme::MIN_WIDTH - 100.0 && drawn) {
			match playing {
				Some(Mode::Virtual) => row = row.child(self.input_picker(through_label, window, cx)),
				Some(Mode::Striso) => row = row.child(self.through_toggle(through_label, window, cx)),
				None => {}
			}
		}
		row = row.child(self.rec_indicator(window, cx)).child(div().w(px(theme::L)).flex_none());
		row = row.child(self.connection_status(status_max, cx));
		if !label.is_empty() {
			let tooltip = match label {
				"Disconnect" => {
					"Let go of the Striso: its console, Through PC and the pollers end. It stays away until you click Striso again."
				}
				"Stop" => "Stop Virtual: its sound and MIDI inputs close. Nothing plays.",
				_ => "Do not connect",
			};
			let saving = self.ctl.st().saving;
			let b = self.btn(
				"btn-connect",
				label,
				None,
				BtnKind::Secondary,
				false,
				tooltip,
				if saving { None } else { act(|s, _, _| s.run(|c| async move { c.connect_button().await })) },
				window,
				cx,
			);
			let b = self.marked(b, "btn-connect");
			row = row.child(div().w(px(theme::M)).flex_none()).child(b);
		}
		let tabs = self.tab_row(window, cx);
		let mut header = div().id("header").h(px(theme::HEADER)).w_full().flex_none().relative().bg(c(theme::BG0));
		if self.chrome.window_bar {
			header = header.child(drag_area());
		}
		header = header.child(row).child(div().absolute().top_0().left_0().size_full().flex().justify_center().child(tabs));
		if drawn {
			header = header.child(self.caption_buttons(theme::HEADER, window, cx));
		}
		header.into_any_element()
	}

	/// Striso | Virtual: what plays. Striso connects the board (a click on it while it plays does
	/// nothing). Virtual opens the build chooser, the next thing to choose; while Virtual plays the
	/// button carries the build's title and reopens the chooser; ⇄ next to it goes back to the build
	/// played before, on the same key.
	fn mode_control(&mut self, compact: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let busy = self.ctl.st().saving;
		let playing = self.ctl.playing();
		let present = self.ctl.board_present();
		let striso_tip = if playing == Some(Mode::Striso) {
			"Your Striso over USB plays: its own sound, its voices and settings"
		} else if present {
			"Connect your Striso over USB (it is plugged in)"
		} else {
			"Your Striso over USB (none is plugged in)"
		};
		let on = |f: super::Act| if busy { None } else { Some(f) };
		let striso = self.btn(
			"mode-striso",
			"Striso",
			None,
			BtnKind::Ghost,
			playing == Some(Mode::Striso),
			striso_tip,
			on(Rc::new(|s, _, _| {
				if s.ctl.playing() != Some(Mode::Striso) {
					s.run(|c| async move { c.user_connect().await });
				}
			})),
			window,
			cx,
		);
		let vtip = if playing == Some(Mode::Virtual) {
			format!("Virtual plays {}: pick another build", self.ctl.virtual_rt.build_title().unwrap_or_else(|| "a build".into()))
		} else {
			"Virtual: the Striso firmware on this computer, played from MIDI controllers (your Striso too) and the on-screen board. Pick the build to play.".into()
		};
		let vlabel = self.virtual_label(compact);
		let striso = self.marked(striso, "mode-striso");
		let mut virt = self.btn(
			"mode-virtual",
			&vlabel,
			None,
			BtnKind::Ghost,
			playing == Some(Mode::Virtual),
			&vtip,
			on(Rc::new(|s, _, _| s.open_build_chooser("mode-virtual"))),
			window,
			cx,
		);
		if self.menu.as_deref() == Some("mode-virtual") {
			virt = virt.child(self.build_chooser(window, cx));
		}
		virt = self.marked(virt, "mode-virtual");
		let mut row = div().flex().flex_none().items_center().when(busy, |el| el.opacity(0.35)).child(striso).child(virt);
		if playing == Some(Mode::Virtual)
			&& let Some(prev) = self.ctl.previous_build()
		{
			let title = self.ctl.swap_title().unwrap_or_else(|| crate::firmware_library::build_of(&prev).title());
			let swap = self.icon_btn(
				"build-swap",
				Icon::Swap,
				&format!("Back to {title}"),
				false,
				on(Rc::new(|s, _, _| {
					s.run(|c| async move {
						c.swap_build().await;
					})
				})),
				window,
				cx,
			);
			row = row.child(self.marked(swap, "build-swap"));
		}
		row.into_any_element()
	}

	/// Play, Sound, Setup: body 500; the selected one text1 with a 2 px accent underline.
	fn tab_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let now = self.ctl.st().tab;
		let mut row = div().flex().flex_none().h_full();
		for (t, key, label, tip_text) in TABS {
			let sid: SharedString = format!("tab-{key}").into();
			let on = now == t;
			let hover = self.is_hover(&sid);
			let color = if on {
				theme::TEXT1
			} else if hover {
				theme::TEXT2
			} else {
				theme::TEXT3
			};
			let line = if on { (text_width(window, label, theme::BODY.size, 500) - 8.0).max(0.0) } else { 0.0 };
			let mut b = div()
				.id(ElementId::Name(sid.clone()))
				.occlude()
				.role(Role::Tab)
				.aria_label(SharedString::from(label))
				.h_full()
				.px(px(theme::M))
				.flex()
				.flex_col()
				.items_center()
				.justify_center()
				.cursor_pointer()
				.child(div().h(px(4.0)))
				.child(text(div(), theme::BODY.weight(500), color).child(label))
				.child(div().h(px(theme::XS)))
				.child(div().h(px(2.0)).w(px(line)).bg(c(theme::ACCENT)));
			b = self.hoverable(b, &sid, cx);
			b = tip(b, tip_text);
			b = b.on_click(cx.listener(move |s: &mut Screen, _, _, cx| {
				s.ctl.set_tab(t);
				cx.notify();
			}));
			let press = act(move |s, _, _| s.ctl.set_tab(t));
			b = self.focusable(
				b,
				sid.clone(),
				theme::RADIUS_SMALL,
				super::controls::Keys { press, ..Default::default() },
				true,
				window,
				cx,
			);
			b = self.marked(b, &sid);
			row = row.child(b);
		}
		row.into_any_element()
	}

	/// The synth load: a 56 x 14 sparkline (text3, accent above 70%) and the average in small.
	fn cpu_indicator(&mut self) -> AnyElement {
		let (hist, load, na) = {
			let st = self.ctl.st();
			(st.load_hist.clone(), st.load, st.load_na)
		};
		let hot = load.is_some_and(|l| l.avg_pct() > 70.0);
		let tip_text = match load {
			None if na => "This firmware does not report synth load (no L command).".to_string(),
			None => "Synth DSP load, read from the board every second".to_string(),
			Some(l) => format!(
				"Synth CPU: avg {:.0}%, peak {:.0}% over the last second\n{} blocks, avg {} and peak {} of {} cycles per block",
				l.avg_pct(),
				l.peak_pct(),
				l.blocks,
				l.avg,
				l.peak,
				l.budget
			),
		};
		let figure = match load {
			Some(l) => format!("{:.0}%", l.avg_pct()),
			None if na => "n/a".into(),
			None => "–".into(),
		};
		let pts: Vec<f64> = hist.iter().rev().take(40).rev().map(|l| l.avg_pct()).collect();
		let spark = canvas(
			|_, _, _| (),
			move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
				if pts.is_empty() {
					return;
				}
				let n = 40.0;
				let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
				let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
				let dx = w / (n - 1.0);
				let last = pts.len() - 1;
				let line: Vec<(f32, f32)> = pts
					.iter()
					.enumerate()
					.map(|(i, p)| (x0 + w - (last - i) as f32 * dx, y0 + h - (p / 100.0).min(1.0) as f32 * h))
					.collect();
				let col = if pts[last] > 70.0 { c(theme::ACCENT) } else { c(theme::TEXT3) };
				let mut p = Painter { window, cx };
				if line.len() == 1 {
					p.disc(line[0].0, line[0].1, 0.6, col);
				}
				p.polyline(&line, 1.2, col, false);
			},
		)
		.w(px(56.0))
		.h(px(14.0))
		.flex_none();
		tip(
			div()
				.id("cpu")
				.flex()
				.flex_none()
				.items_center()
				.child(spark)
				.child(div().w(px(theme::S)))
				.child(text(div(), theme::SMALL, if hot { theme::ACCENT } else { theme::TEXT2 }).child(figure)),
			tip_text,
		)
		.into_any_element()
	}

	/// The status dot and text; the tooltip has the firmware version, what runs and the stream's
	/// numbers; a click opens the console.
	fn connection_status(&mut self, max_w: f32, cx: &mut Context<Self>) -> AnyElement {
		let (saving, version) = {
			let st = self.ctl.st();
			(st.saving, st.version.clone())
		};
		let line = if saving { "Saving to the Striso…".to_string() } else { self.ctl.status_line() };
		let mut lines = vec![self.ctl.status()];
		let sound = self.ctl.sound_line();
		if !sound.is_empty() {
			lines.push(sound);
		}
		if let Some(v) = version {
			lines.push(format!("Firmware {}", v.fw));
		}
		lines.push(format!("Running: {}", self.ctl.session.resources));
		if self.ctl.connected() {
			let (n, rate) = {
				let l = self.ctl.live();
				(l.active_count(), l.rate)
			};
			lines.push(format!(
				"{n} keys down, {} messages/s{}",
				rate.round(),
				if self.ctl.stream_stalled() { " (stream silent)" } else { "" }
			));
		}
		lines.push("Click for the console".into());
		let lost = self.ctl.lost() || self.ctl.problem().is_some();
		let el = div()
			.id("status")
			.occlude()
			.flex()
			.flex_none()
			.items_center()
			.cursor_pointer()
			.child(self.status_dot(self.ctl.dot(), lost))
			.child(div().w(px(theme::S)))
			.child(text(div().id("status-line"), theme::BODY, theme::TEXT2).max_w(px(max_w)).whitespace_nowrap().truncate().child(line))
			.on_click(cx.listener(|s: &mut Screen, _, _, cx| {
				let open = !s.ctl.st().console_open;
				s.ctl.set_console(open);
				cx.notify();
			}));
		let el = self.marked(el, "status");
		tip(el, lines.join("\n")).into_any_element()
	}

	/// The window's own buttons where the app draws them (Windows, Linux), `height` tall, at the
	/// right end of a bar (the header's, stage mode's strip); nothing where the OS draws its own.
	pub fn window_controls(&mut self, height: f32, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
		self.chrome.draws_controls.then(|| self.caption_buttons(height, window, cx))
	}

	/// Minimize, maximize or restore, close: `height` tall, flush with the window's corner. On
	/// Windows the OS's own buttons are under them (its hit test), so Windows acts and shows its snap
	/// layouts on maximize; elsewhere the app does. Not Tab stops, as the OS's are not.
	pub fn caption_buttons(&mut self, height: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let maximized = window.is_maximized();
		let dim = !window.is_window_active();
		let buttons = [
			("win-minimize", "Minimize", Glyph::Minimize, WindowControlArea::Min),
			(
				"win-maximize",
				if maximized { "Restore" } else { "Maximize" },
				if maximized { Glyph::Restore } else { Glyph::Maximize },
				WindowControlArea::Max,
			),
			("win-close", "Close", Glyph::Close, WindowControlArea::Close),
		];
		let mut row = div().absolute().top_0().right_0().h(px(height)).flex();
		for (id, label, glyph, area) in buttons {
			let sid: SharedString = id.into();
			let hover = self.is_hover(id);
			let danger = area == WindowControlArea::Close;
			let (bg, fg) = if hover {
				(if danger { c(theme::ERROR) } else { c(theme::BG2) }, if danger { theme::BG0 } else { theme::TEXT1 })
			} else {
				(alpha(theme::BG2, 0.0), if dim { theme::TEXT3 } else { theme::TEXT2 })
			};
			let g = canvas(
				|_, _, _| (),
				move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
					let mut p = Painter { window, cx };
					paint_glyph(&mut p, glyph, f32::from(b.origin.x), f32::from(b.origin.y), c(fg));
				},
			)
			.size(px(10.0));
			let mut b = div()
				.id(ElementId::Name(sid.clone()))
				.occlude()
				.role(Role::Button)
				.aria_label(SharedString::from(label))
				.w(px(CAPTION_BUTTON))
				.h_full()
				.flex()
				.items_center()
				.justify_center()
				.bg(bg)
				.child(g);
			b = self.hoverable(b, &sid, cx);
			b = self.marked(b, id);
			if cfg!(windows) {
				b = b.window_control_area(area);
			} else {
				b = b.on_click(cx.listener(move |_, _, window, _| match area {
					WindowControlArea::Min => window.minimize_window(),
					WindowControlArea::Max => window.zoom_window(),
					WindowControlArea::Close => window.remove_window(),
					WindowControlArea::Drag => {}
				}));
			}
			row = row.child(b);
		}
		row.into_any_element()
	}
}

#[derive(Clone, Copy)]
enum Glyph {
	Minimize,
	Maximize,
	Restore,
	Close,
}

/// 10 px glyphs in 1 px lines, as the system's
fn paint_glyph(p: &mut Painter, g: Glyph, x: f32, y: f32, col: gpui::Hsla) {
	match g {
		Glyph::Minimize => p.line((x, y + 5.5), (x + 10.0, y + 5.5), 1.0, col, false),
		Glyph::Maximize => p.rrect_stroke(x, y, x + 10.0, y + 10.0, 0.0, 1.0, col),
		Glyph::Restore => {
			p.rrect_stroke(x, y + 2.0, x + 8.0, y + 10.0, 0.0, 1.0, col);
			p.polyline(
				&[(x + 2.5, y + 2.5), (x + 2.5, y + 0.5), (x + 9.5, y + 0.5), (x + 9.5, y + 7.5), (x + 7.5, y + 7.5)],
				1.0,
				col,
				false,
			);
		}
		Glyph::Close => {
			p.line((x + 0.5, y + 0.5), (x + 9.5, y + 9.5), 1.0, col, false);
			p.line((x + 9.5, y + 0.5), (x + 0.5, y + 9.5), 1.0, col, false);
		}
	}
}

/// The bar behind the header's controls: the window's title bar. Windows: the OS's caption (a
/// drag, a double click, a right click are its own); elsewhere the app moves the window.
pub fn drag_area() -> AnyElement {
	let area = div().id("titlebar").absolute().top_0().left_0().size_full();
	if cfg!(windows) {
		return area.window_control_area(WindowControlArea::Drag).into_any_element();
	}
	area.on_mouse_down(MouseButton::Left, |e: &MouseDownEvent, window, _| {
		if e.click_count >= 2 {
			window.titlebar_double_click();
		} else {
			window.start_window_move();
		}
	})
	.on_mouse_down(MouseButton::Right, |e: &MouseDownEvent, window, _| window.show_window_menu(e.position))
	.into_any_element()
}

/// Linux: the window's edges resize it (the OS gives a window with its own bar no frame of its own)
pub(super) fn resize_edges(window: &Window) -> AnyElement {
	if window.is_maximized() || window.is_fullscreen() {
		return div().into_any_element();
	}
	let e = px(6.0);
	let edge = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
		div().id(id).absolute().cursor(cursor).on_mouse_down(MouseButton::Left, move |_, window, _| window.start_window_resize(edge))
	};
	div()
		.absolute()
		.size_full()
		.child(edge("edge-top", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left(e).right(e).h(e))
		.child(edge("edge-bottom", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left(e).right(e).h(e))
		.child(edge("edge-left", ResizeEdge::Left, CursorStyle::ResizeLeftRight).left_0().top(e).bottom(e).w(e))
		.child(edge("edge-right", ResizeEdge::Right, CursorStyle::ResizeLeftRight).right_0().top(e).bottom(e).w(e))
		.child(edge("edge-tl", ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight).top_0().left_0().size(e))
		.child(edge("edge-tr", ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft).top_0().right_0().size(e))
		.child(edge("edge-bl", ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft).bottom_0().left_0().size(e))
		.child(edge("edge-br", ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight).bottom_0().right_0().size(e))
		.into_any_element()
}
