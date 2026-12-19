//! The window's furniture (DESIGN.md 4.5, 4.6; the Flutter chrome.dart's): the brand mark, the
//! status dot, the problem strip under the header, toasts, the invite on the board while nothing
//! plays, dialogs, the shortcut overlay; and the app's keys (home.dart's).
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
	Animation, AnimationExt, AnyElement, App, Bounds, Context, Div, ElementId, Focusable, KeyDownEvent, KeyUpEvent, MouseButton, Pixels,
	ScrollHandle, Stateful, Window, canvas, div, px,
};

use super::controls::{BtnKind, pip, shadow};
use super::icons::Icon;
use super::{Act, Build, Screen, act};
use crate::controller::{AppTab, Dot, Fix, Invite, SetupMode, ToastKind};
use crate::theme::{self, alpha, c, mono, text};

/// The shell's own state: the console's scroll.
#[derive(Default)]
pub struct ShellUi {
	/// the console's log, scrolled to its end when lines arrive
	pub console_scroll: ScrollHandle,
	/// how many log lines the console showed last (new ones scroll it down)
	pub console_lines: usize,
	/// the console's grab zone under the pointer
	pub console_hover: bool,
	/// the dialogs' fields that took the focus once (a field focuses when its dialog opens)
	pub focused_once: Vec<String>,
}

/// what a name dialog does with the name
pub type NameAct = Rc<dyn Fn(&mut Screen, String, &mut Window, &mut Context<Screen>)>;

/// A dialog over everything (StrisoDialog): bg1, radius 12, the shadow, a scrim behind; its title,
/// its body (drawn by `body`) and its buttons, right-aligned (the primary one in the accent). Esc
/// or a click on the scrim closes it (`on_close` runs then).
pub struct Dialog {
	pub id: String,
	pub title: String,
	pub body: Build,
	/// label, whether it is the primary one, what it does (None: disabled); a button closes the
	/// dialog after its action unless the action opened another one
	pub actions: Vec<(String, bool, Option<Act>)>,
	/// its widest (640 as Flutter's StrisoDialog; 420 for a name)
	pub width: f32,
	pub on_close: Option<Act>,
}

/// The shortcut overlay's list (`?`).
pub const SHORTCUTS: &[(&str, &str)] = &[
	("1 – 8", "Engines (voice keys)"),
	("[  ]", "Previous / next preset"),
	("Ctrl+1 / 2 / 3", "Play, Sound, Setup"),
	("Ctrl+Z / Ctrl+Y", "Undo / redo"),
	("Ctrl+S", "Save the sound"),
	("M", "Mutate"),
	("B", "A/B: hold for the preset, release for your edits"),
	("F or F11", "Stage mode (Esc leaves)"),
	("S", "Settings keys on the board"),
	("`", "Console"),
	("?", "This list"),
	("Knobs", "Drag (Shift fine), scroll, arrows; double-click resets; Alt+click locks"),
];

/// The Striso Live mark: four keys, two honey, one ember (20 px in the header).
pub fn brand_mark(size: f32) -> AnyElement {
	canvas(
		|_, _, _| (),
		move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
			let mut p = super::paint::Painter { window, cx };
			let k = size / 32.0;
			let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
			for (x, y, r, col) in [
				(11.0, 12.0, 5.0, c(theme::ACCENT)),
				(21.0, 9.0, 4.0, alpha(theme::ACCENT, 0.55)),
				(21.0, 21.0, 5.0, c(theme::BOARD_HEAT_MID)),
				(11.0, 24.0, 3.5, alpha(theme::ACCENT, 0.4)),
			] {
				p.disc(x0 + x * k, y0 + y * k, r * k, col);
			}
		},
	)
	.size(px(size))
	.flex_none()
	.into_any_element()
}

/// The connection dot's colour: hollow text3 when nothing plays, ok when the Striso plays, demo
/// blue while Virtual plays, accent while looking or connecting, error when lost.
pub fn dot_color(dot: Dot, lost: bool) -> u32 {
	if lost {
		return theme::ERROR;
	}
	match dot {
		Dot::On => theme::OK,
		Dot::Virtual => theme::DEMO,
		Dot::Busy => theme::ACCENT,
		Dot::Off => theme::TEXT3,
	}
}

impl Screen {
	/// Where an element was last drawn, recorded under `id` in [`Screen::layout`] (the tests find
	/// controls by it, as Flutter's keys): a canvas filling its parent, which must be relative.
	pub fn mark(&self, id: &str) -> AnyElement {
		let layout = self.layout.clone();
		let key = gpui::SharedString::from(id.to_string());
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

	/// `el` with its place recorded under `id` ([`Screen::mark`])
	pub fn marked(&self, el: Stateful<Div>, id: &str) -> Stateful<Div> {
		el.relative().child(self.mark(id))
	}

	/// The status dot, 8 px; it pulses (1 s, opacity 1 to 0.4 and back) while busy.
	pub fn status_dot(&self, dot: Dot, lost: bool) -> AnyElement {
		let d = pip(dot_color(dot, lost), 8.0, dot == Dot::Off && !lost);
		if dot == Dot::Busy && self.animate {
			d.with_animation("status-pulse", Animation::new(theme::ms(theme::PULSE_MS)).repeat(), |el, t| {
				let tri = 1.0 - (2.0 * t - 1.0).abs();
				el.opacity(1.0 - 0.6 * tri)
			})
			.into_any_element()
		} else {
			d.into_any_element()
		}
	}

	pub fn open_dialog(&mut self, d: Dialog) {
		self.menu = None;
		self.dialog = Some(d);
	}

	pub fn close_dialog(&mut self) {
		if let Some(d) = self.dialog.take() {
			let f = format!("{}-field", d.id);
			self.drop_field(&f);
			self.shell.focused_once.retain(|k| *k != f);
		}
	}

	/// A question with a yes (the primary button, `go`) and Cancel (confirmSave's shape).
	pub fn confirm(&mut self, id: &str, title: &str, sentence: &str, go: &str, on: Act) {
		let s = sentence.to_string();
		self.open_dialog(Dialog {
			id: id.into(),
			title: title.into(),
			body: Rc::new(move |_, _, _| text(div(), theme::BODY, theme::TEXT2).child(s.clone()).into_any_element()),
			actions: vec![("Cancel".into(), false, act(|_, _, _| {})), (go.into(), true, Some(on))],
			width: 640.0,
			on_close: None,
		});
	}

	/// A name asked for (askName): a field with `initial` selected, Enter or the primary button
	/// (`action`) gives it to `on`; Cancel or Esc leaves. The field is `<id>-field`.
	pub fn ask_name(&mut self, id: &str, title: &str, initial: &str, action: &str, on: NameAct) {
		let field = format!("{id}-field");
		let initial = initial.to_string();
		let f = field.clone();
		let done = on.clone();
		let body: Build = Rc::new(move |s, window, cx| {
			let view = cx.entity().downgrade();
			let done = done.clone();
			let e = s.text_field(
				&f,
				&initial,
				"Name",
				move |t| {
					let mut t = t.on_submit(move |v, window, cx| {
						let v = v.to_string();
						let done = done.clone();
						let _ = view.update(cx, |s, cx| {
							s.close_dialog();
							done(s, v, window, cx);
							cx.notify();
						});
					});
					t.max_len = Some(48);
					t
				},
				cx,
			);
			s.focus_field_once(&f, &e, window, cx);
			div().w_full().child(e).into_any_element()
		});
		let go: Act = Rc::new(move |s, window, cx| {
			let v = s.field_text(&field, cx);
			s.close_dialog();
			on(s, v, window, cx);
		});
		self.open_dialog(Dialog {
			id: id.into(),
			title: title.into(),
			body,
			actions: vec![("Cancel".into(), false, act(|_, _, _| {})), (action.into(), true, Some(go))],
			width: 420.0,
			on_close: None,
		});
	}

	/// A dialog's field takes the focus (its text selected) the first time it is drawn.
	pub fn focus_field_once(
		&mut self,
		key: &str,
		e: &gpui::Entity<super::text_input::TextInput>,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		if self.shell.focused_once.iter().any(|k| k == key) {
			return;
		}
		self.shell.focused_once.push(key.to_string());
		e.update(cx, |t, cx| t.select_everything(cx));
		let h = e.read(cx).focus_handle(cx);
		window.focus(&h, cx);
	}

	/// The app's keys on the root (home.dart's): Ctrl/Cmd+Z, Y, Shift+Z, S, 1-3; Esc; F11 or F;
	/// `; ?; the digits (engines); B held (A/B); S; [ ]; M. A text field with the focus keeps its
	/// keys.
	pub(super) fn bind_keys(&mut self, root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
		root.on_key_down(cx.listener(|s: &mut Screen, e: &KeyDownEvent, window, cx| {
			if s.key_down(e, window, cx) {
				cx.stop_propagation();
				cx.notify();
			}
		}))
		.on_key_up(cx.listener(|s: &mut Screen, e: &KeyUpEvent, _, cx| {
			// B held: hear A (the preset as loaded); released: back to B
			if e.keystroke.key == "b" && s.ctl.ab_on() {
				s.ctl.set_ab(false);
				cx.notify();
			}
		}))
	}

	/// a text field has the keyboard
	pub fn typing(&self, window: &Window, cx: &App) -> bool {
		self.inputs.values().any(|e| e.read(cx).focus_handle(cx).is_focused(window))
	}

	fn key_down(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
		let k = e.keystroke.key.as_str();
		let m = e.keystroke.modifiers;
		if k == "escape" {
			if self.menu.take().is_some() {
				return true;
			}
			if self.dialog.is_some() {
				let close = self.dialog.as_ref().and_then(|d| d.on_close.clone());
				self.close_dialog();
				if let Some(f) = close {
					f(self, window, cx);
				}
				return true;
			}
			let (shortcuts, stage, console) = {
				let st = self.ctl.st();
				(st.shortcuts_open, st.stage, st.console_open)
			};
			if shortcuts {
				self.ctl.set_shortcuts(false);
			} else if stage {
				self.ctl.set_stage(false);
			} else if console {
				self.ctl.set_console(false);
			} else {
				return false;
			}
			return true;
		}
		// Tab and Shift+Tab walk the controls (the order they are drawn in)
		if k == "tab" && !m.control && !m.platform && !m.alt {
			if m.shift {
				window.focus_prev(cx);
			} else {
				window.focus_next(cx);
			}
			return true;
		}
		// typing in a field, or a dialog over everything: leave the keys alone
		if self.typing(window, cx) || self.dialog.is_some() {
			return false;
		}
		if m.control || m.platform {
			match k {
				"z" if m.shift => self.ctl.redo(),
				"z" => self.ctl.undo(),
				"y" => self.ctl.redo(),
				"s" => {
					let last = self.ctl.st().last_sound.clone();
					match last {
						Some(n) if self.ctl.connected() => self.ctl.save_current(&n),
						_ => self.save_sound_as(window, cx),
					}
				}
				"1" | "2" | "3" => {
					self.ctl.set_stage(false);
					self.ctl.set_tab(match k {
						"1" => AppTab::Play,
						"2" => AppTab::Sound,
						_ => AppTab::Setup,
					});
				}
				_ => return false,
			}
			return true;
		}
		if m.alt {
			return false;
		}
		let ch = e.keystroke.key_char.as_deref().unwrap_or("");
		if k == "f11" || k == "f" {
			let on = !self.ctl.st().stage;
			self.ctl.set_stage(on);
			return true;
		}
		if k == "`" {
			let on = !self.ctl.st().console_open;
			self.ctl.set_console(on);
			return true;
		}
		if ch == "?" || (k == "/" && m.shift) {
			let on = !self.ctl.st().shortcuts_open;
			self.ctl.set_shortcuts(on);
			return true;
		}
		if let Some(i) = ["1", "2", "3", "4", "5", "6", "7", "8"].iter().position(|d| *d == k) {
			let engines = self.ctl.engines();
			if let Some(en) = engines.get(i)
				&& en.count > 0
			{
				self.ctl.select_engine(&en.engine);
			}
			return true;
		}
		match k {
			"b" => self.ctl.set_ab(true),
			"s" => {
				let on = !self.ctl.st().settings_on;
				self.ctl.set_setup_mode(if on { SetupMode::Settings } else { SetupMode::Sensitivity });
				if on {
					self.ctl.set_tab(AppTab::Setup);
				}
			}
			"[" => self.ctl.step_voice(-1),
			"]" => self.ctl.step_voice(1),
			"m" if self.ctl.has_sound() => self.ctl.mutate(),
			_ => return false,
		}
		true
	}

	/// Persistent problems: a 32 px strip under the header, bg2, a dot, the text and the fixes (a
	/// problem), else the banner (a close), else the output's notice; nothing otherwise.
	pub(super) fn banner_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let strip = |id: &'static str| {
			div()
				.id(id)
				.w_full()
				.min_h(px(32.0))
				.flex()
				.flex_none()
				.items_center()
				.gap(px(theme::S))
				.bg(c(theme::BG2))
				.px(px(theme::GUTTER))
				.py(px(theme::XS + 2.0))
		};
		if let Some(p) = self.ctl.problem() {
			let mut words = div().flex_1().min_w_0().flex().flex_wrap().items_center().gap_x(px(theme::M)).gap_y(px(theme::XS));
			words = words.child(text(div().id("problem-title"), theme::BODY.weight(500), theme::TEXT1).child(p.title.clone()));
			if !p.detail.is_empty() {
				words = words.child(text(div(), theme::BODY, theme::TEXT2).child(p.detail.clone()));
			}
			let fixes = self.fix_buttons("problem", &p.actions, false, window, cx);
			return strip("problem")
				.child(pip(theme::ERROR, 6.0, false))
				.child(words)
				.child(div().w(px(theme::XS)).flex_none())
				.child(fixes)
				.into_any_element();
		}
		let banner = self.ctl.st().banner.clone();
		if let Some(b) = banner {
			let close = self.icon_btn("banner-close", Icon::Close, "Dismiss", false, act(|s, _, _| s.ctl.hide_banner()), window, cx);
			return strip("banner")
				.child(pip(if b.info { theme::TEXT2 } else { theme::ERROR }, 6.0, false))
				.child(text(div(), theme::BODY, theme::TEXT1).flex_1().min_w_0().child(b.text))
				.child(close)
				.into_any_element();
		}
		if let Some(n) = self.ctl.output_notice() {
			return strip("output-notice")
				.child(pip(theme::ACCENT, 6.0, false))
				.child(text(div(), theme::BODY, theme::TEXT1).flex_1().min_w_0().truncate().child(n.to_string()))
				.into_any_element();
		}
		div().into_any_element()
	}

	/// Toasts: bottom right, bg1 with the shadow, a leading dot, at most four; a click dismisses
	/// one, an action button when it has one.
	pub(super) fn toast_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let list = self.ctl.toasts();
		let mut col = div().absolute().right(px(theme::L)).bottom(px(theme::L)).flex().flex_col().items_end().gap(px(theme::S));
		let skip = list.len().saturating_sub(4);
		for t in list.iter().skip(skip) {
			let id = t.id;
			let dot = match t.kind {
				ToastKind::Error => theme::ERROR,
				ToastKind::Warn => theme::ACCENT,
				ToastKind::Plain => theme::OK,
			};
			let mut row = div()
				.id(ElementId::Name(format!("toast-{id}").into()))
				.occlude()
				.max_w(px(420.0))
				.p(px(theme::M))
				.flex()
				.items_center()
				.gap(px(theme::S))
				.rounded(px(theme::RADIUS_POPOVER))
				.bg(c(theme::BG1))
				.shadow(shadow())
				.cursor_pointer()
				.child(pip(dot, 6.0, false))
				.child(text(div(), theme::BODY, theme::TEXT1).flex_shrink_1().min_w_0().child(t.text.clone()))
				.on_click(cx.listener(move |s: &mut Screen, _, _, cx| {
					s.ctl.dismiss_toast(id);
					cx.notify();
				}));
			if let (Some(a), Some(f)) = (&t.action, &t.on_action) {
				let f = f.clone();
				let b = self.btn(
					&format!("toast-{a}"),
					a,
					None,
					BtnKind::Ghost,
					false,
					"",
					act(move |s, _, _| {
						f();
						s.ctl.dismiss_toast(id);
					}),
					window,
					cx,
				);
				row = row.child(b);
			}
			row = self.marked(row, &format!("toast-{id}"));
			let el = if self.animate {
				row.with_animation(
					ElementId::Name(format!("toast-in-{id}").into()),
					Animation::new(theme::ms(theme::TOAST_IN_MS)),
					|el, v| el.opacity(v).mt(px(8.0 * (1.0 - v))),
				)
				.into_any_element()
			} else {
				row.into_any_element()
			};
			col = col.child(el);
		}
		col.into_any_element()
	}

	/// On the board while nothing plays (no card): the title (error when it is a problem), one
	/// sentence, the fixes (the first one primary), the busy line in the accent; nothing while a
	/// board plays. It fills its parent and centres itself.
	pub fn invite_card(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let Some(inv) = self.ctl.invite() else { return div().into_any_element() };
		let problem = self.ctl.problem().is_some();
		let Invite { title, body, actions, busy } = inv;
		let mut col = div().id("invite").max_w(px(520.0)).flex().flex_col().items_center();
		if !title.is_empty() {
			col = col.child(
				text(div().id("invite-title"), theme::TITLE, if problem { theme::ERROR } else { theme::TEXT1 }).text_center().child(title),
			);
		}
		if !body.is_empty() {
			col = col.child(div().h(px(theme::S))).child(text(div(), theme::BODY, theme::TEXT2).text_center().child(body));
		}
		if !actions.is_empty() {
			let fixes = self.fix_buttons("invite", &actions, true, window, cx);
			col = col.child(div().h(px(theme::L))).child(fixes);
		}
		if let Some(b) = busy {
			col = col.child(div().h(px(theme::M))).child(text(div().id("invite-busy"), theme::SMALL, theme::ACCENT).child(b));
		}
		div().absolute().inset_0().flex().items_center().justify_center().child(col).into_any_element()
	}

	/// The fix buttons of a problem or the start screen (`area`: "problem", "invite"): the first one
	/// primary when `lead`; Play Virtual… and Pick a build… open the build chooser under the button.
	pub fn fix_buttons(&mut self, area: &str, fixes: &[Fix], lead: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let saving = self.ctl.st().saving;
		let mut row = div().flex().flex_none().items_center().gap(px(theme::S));
		for (i, f) in fixes.iter().copied().enumerate() {
			let id = format!("{area}-fix-{}", f.name());
			let a = id.clone();
			let on = if saving { None } else { act(move |s, window, cx| s.run_fix(f, &a, window, cx)) };
			let mut b =
				self.btn(&id, f.label(), None, if i == 0 && lead { BtnKind::Primary } else { BtnKind::Ghost }, false, "", on, window, cx);
			b = self.marked(b, &id);
			if self.menu.as_deref() == Some(id.as_str()) {
				b = b.child(self.build_chooser(window, cx));
			}
			row = row.child(b);
		}
		row.into_any_element()
	}

	/// The shortcut overlay (?): a scrim, a 760 px card with the keys in two columns; a click
	/// anywhere or Esc closes it.
	pub(super) fn shortcut_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let half = SHORTCUTS.len().div_ceil(2);
		let col = |l: &[(&str, &str)]| {
			let mut d = div().flex_1().flex().flex_col();
			for (k, what) in l {
				d = d.child(
					div()
						.h(px(theme::ROW))
						.flex()
						.items_center()
						.child(mono(div().w(px(120.0)).flex_none(), 12.0, theme::ACCENT).child(k.to_string()))
						.child(text(div(), theme::BODY, theme::TEXT2).flex_1().child(what.to_string())),
				);
			}
			d
		};
		let close =
			self.icon_btn("shortcuts-close", Icon::Close, "Close (Esc)", false, act(|s, _, _| s.ctl.set_shortcuts(false)), window, cx);
		let card = div()
			.id("shortcuts-card")
			.w(px(760.0))
			.p(px(theme::XL))
			.rounded(px(theme::RADIUS_DIALOG))
			.bg(c(theme::BG1))
			.shadow(shadow())
			.flex()
			.flex_col()
			.child(div().flex().items_center().child(text(div(), theme::TITLE, theme::TEXT1).flex_1().child("Keyboard")).child(close))
			.child(div().h(px(theme::M)))
			.child(div().flex().items_start().gap(px(theme::XL)).child(col(&SHORTCUTS[..half])).child(col(&SHORTCUTS[half..])));
		div()
			.id("shortcuts")
			.occlude()
			.absolute()
			.inset_0()
			.bg(c(theme::SCRIM))
			.flex()
			.items_center()
			.justify_center()
			.on_click(cx.listener(|s: &mut Screen, _, _, cx| {
				s.ctl.set_shortcuts(false);
				cx.notify();
			}))
			.child(card)
			.into_any_element()
	}

	/// The open dialog over a scrim: a click on the scrim closes it.
	pub(super) fn dialog_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let Some(d) = self.dialog.as_ref() else { return div().into_any_element() };
		let (id, title, body, width) = (d.id.clone(), d.title.clone(), d.body.clone(), d.width);
		let actions: Vec<(String, bool, Option<Act>)> = d.actions.clone();
		let inner = body(self, window, cx);
		let mut buttons = div().flex().justify_end().gap(px(theme::S));
		for (i, (label, primary, on)) in actions.into_iter().enumerate() {
			let on = on.map(|f| -> Act {
				Rc::new(move |s: &mut Screen, w: &mut Window, cx: &mut Context<Screen>| {
					let before = s.dialog.as_ref().map(|d| d.id.clone());
					f(s, w, cx);
					// a button closes its dialog, unless its action opened another
					if before.is_some() && s.dialog.as_ref().map(|d| d.id.clone()) == before {
						s.close_dialog();
					}
				})
			});
			let bid = format!("dlg-{id}-{i}");
			let b = self.btn(&bid, &label, None, if primary { BtnKind::Primary } else { BtnKind::Ghost }, false, "", on, window, cx);
			let b = self.marked(b, &bid);
			buttons = buttons.child(b);
		}
		let card = div()
			.id(ElementId::Name(format!("dialog-{id}").into()))
			.occlude()
			.w(px(width))
			.p(px(theme::XL))
			.rounded(px(theme::RADIUS_DIALOG))
			.bg(c(theme::BG1))
			.shadow(shadow())
			.flex()
			.flex_col()
			.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
			.child(text(div(), theme::TITLE, theme::TEXT1).child(title))
			.child(div().h(px(theme::M)))
			.child(inner)
			.child(div().h(px(theme::XL)))
			.child(buttons);
		div()
			.id("dialog-scrim")
			.occlude()
			.absolute()
			.inset_0()
			.bg(alpha(0xFF000000, 0.54))
			.flex()
			.items_center()
			.justify_center()
			.on_mouse_down(
				MouseButton::Left,
				cx.listener(|s: &mut Screen, _, window, cx| {
					let close = s.dialog.as_ref().and_then(|d| d.on_close.clone());
					s.close_dialog();
					if let Some(f) = close {
						f(s, window, cx);
					}
					cx.notify();
				}),
			)
			.child(card)
			.into_any_element()
	}
}
