//! Play (DESIGN.md 3): engines and this engine's presets plus your sounds on the left; the board
//! with its toolbar and the harmony strip in the middle; the sound name, hero knobs and the
//! reverb/delay amounts on the right. 1000-1279 px: a narrower left column and the knobs as a
//! strip between board and harmony. Shared with the other tabs: the list row, the sound's name,
//! Save as, a sound's menu, the board's toolbar.
use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, ElementId, MouseButton, MouseDownEvent, Pixels, Point, SharedString, Stateful, Window, div, px};
use striso_proto::params::Preset;
use striso_proto::protocol::{Kind, Param};

use super::board_view::{BoardAnim, MotionAnim, chord_colour, function_colour};
use super::chrome::Dialog;
use super::controls::{BtnKind, MenuItem, empty_note, micro, pip, tip};
use super::icons::{self, Icon};
use super::{Act, Screen, act};
use crate::controller::{AppTab, EngineButton, KeyColour, Names, PitchRef, engine_info};
use crate::theme::{self, c, text};

/// Play's own state.
pub struct PlayUi {
	/// the board moves (keys fading, strikes): the frame loop runs at 60 Hz
	pub animating: bool,
	/// the key and the control under the pointer on the board (-1: none): the hover readout
	pub hover: i32,
	pub hover_control: i32,
	pub board: Rc<RefCell<BoardAnim>>,
	pub motion: Rc<RefCell<MotionAnim>>,
	/// Setup's settings keys: the how-to's More
	pub settings_more: bool,
	/// "Put on key…" open for an engine, at a point of the window
	pub put_on_key: Option<(String, Point<Pixels>)>,
	/// the toolbar's sound name is short of room (under 240 px): the name alone
	sound_tight: bool,
}

impl Default for PlayUi {
	fn default() -> Self {
		Self {
			animating: false,
			hover: -1,
			hover_control: -1,
			board: Rc::new(RefCell::new(BoardAnim::default())),
			motion: Rc::new(RefCell::new(MotionAnim::default())),
			settings_more: false,
			put_on_key: None,
			sound_tight: false,
		}
	}
}

/// what a dialog's text does when taken (Save, Rename)
pub type TextAct = Rc<dyn Fn(&mut Screen, &str, &mut Window, &mut Context<Screen>)>;

/// what builds a menu's items when it opens
pub type MenuOf = Rc<dyn Fn(&Screen) -> Vec<MenuItem>>;

/// A row of a list (voices, presets, your sounds): the current one in text1 with a dot, others
/// text2; `pending` faint until the board confirms; `ghost` an action ("+ Save current");
/// `edited` a small accent pip; `menu` its "⋯" menu on hover.
#[derive(Default)]
pub struct ListRow {
	pub id: String,
	pub label: String,
	pub tooltip: String,
	pub current: bool,
	pub pending: bool,
	pub ghost: bool,
	pub edited: bool,
	pub dot_always: bool,
	/// the dot's colour (0xAARRGGBB), else none
	pub dot: Option<u32>,
	pub on: Option<Act>,
	pub menu: Option<MenuOf>,
}

/// The labels of the name modes, as the select lists them.
const NAMES: [(Names, &str); 7] = [
	(Names::Octave, "D4"),
	(Names::Letters, "D"),
	(Names::Degrees, "1 2 3"),
	(Names::Solfege, "do re"),
	(Names::Pitch, "Pitch"),
	(Names::Cents, "Cents"),
	(Names::Off, "—"),
];

const COLOURS: [(KeyColour, &str); 4] =
	[(KeyColour::Off, "Colour off"), (KeyColour::Degree, "Degree"), (KeyColour::Function, "Function"), (KeyColour::Chord, "Chord tones")];

/// The effect's on/off parameter (chorus, delay, reverb, trem), if it has one.
pub fn fx_switch(fx: &[Param], p: &Param) -> Option<Param> {
	fx.iter().find(|q| q.group == p.group && q.kind == Kind::ON_OFF && q.name != p.name).cloned()
}

impl Screen {
	/// An invisible child that records where its parent (positioned) was drawn, by `id`, in
	/// [`Screen::layout`]: the tests find what to click by it.
	pub fn mark(&self, id: &str) -> AnyElement {
		let layout = self.layout.clone();
		let key: SharedString = id.to_string().into();
		gpui::canvas(
			|_, _, _| (),
			move |b: gpui::Bounds<Pixels>, _, _: &mut Window, _: &mut gpui::App| {
				layout.borrow_mut().insert(key.clone(), b);
			},
		)
		.absolute()
		.top_0()
		.left_0()
		.size_full()
		.into_any_element()
	}

	pub(super) fn play_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let w = f32::from(window.viewport_size().width);
		let menu = self.put_on_key_menu(window, cx);
		let body = if w >= 1280.0 {
			let right = if w >= 1480.0 { theme::RIGHT } else { theme::RIGHT_NARROW };
			let knob = if w >= 1480.0 { theme::KNOB_HERO } else { 48.0 };
			let mid = w - 2.0 * theme::GUTTER - theme::LEFT - right - 2.0 * theme::COLUMN;
			div()
				.size_full()
				.flex()
				.pt(px(theme::S))
				.px(px(theme::GUTTER))
				.child(div().w(px(theme::LEFT)).flex_none().h_full().child(self.engine_panel(24.0, true, window, cx)))
				.child(div().w(px(theme::COLUMN)).flex_none())
				.child(div().flex_1().min_w_0().h_full().child(self.board_column(false, mid, window, cx)))
				.child(div().w(px(theme::COLUMN)).flex_none())
				.child(div().w(px(right)).flex_none().h_full().child(self.hero_panel(knob, window, cx)))
				.into_any_element()
		} else if w >= theme::MIN_WIDTH {
			let mid = w - 2.0 * theme::GUTTER - theme::LEFT_NARROW - theme::COLUMN;
			div()
				.size_full()
				.flex()
				.pt(px(theme::S))
				.px(px(theme::GUTTER))
				.child(div().w(px(theme::LEFT_NARROW)).flex_none().h_full().child(self.engine_panel(20.0, true, window, cx)))
				.child(div().w(px(theme::COLUMN)).flex_none())
				.child(div().flex_1().min_w_0().h_full().child(self.board_column(true, mid, window, cx)))
				.into_any_element()
		} else {
			// under the minimum window size: one scroll
			let h = (w / 1.15).clamp(360.0, 640.0) + theme::TOOLBAR + theme::HARMONY + 60.0;
			div()
				.id("play-scroll")
				.size_full()
				.overflow_y_scroll()
				.p(px(theme::GUTTER))
				.flex()
				.flex_col()
				.child(div().h(px(h)).flex_none().child(self.board_column(true, w - 2.0 * theme::GUTTER, window, cx)))
				.child(div().h(px(theme::XL)).flex_none())
				.child(self.engine_panel(24.0, false, window, cx))
				.into_any_element()
		};
		let mut root = div().size_full().relative().child(body);
		if let Some(m) = menu {
			root = root.child(m);
		}
		root.into_any_element()
	}

	// ---------------------------------------------------------------------------------------------
	// engines, presets and my sounds

	fn engine_panel(&mut self, button_size: f32, scroll: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let engines = ctl.engines();
		let cur = ctl.current_engine();
		let info = engine_info(&cur, 0);
		let connected = ctl.connected();
		let col = theme::engine_color(&cur, engines.iter().find(|e| e.engine == cur).map(|e| e.color));
		let (list, mine, current, pending, last_sound, open, voices_empty, has_slots) = {
			let st = ctl.st();
			(
				st.voices.iter().filter(|v| v.engine == cur).cloned().collect::<Vec<_>>(),
				st.presets.iter().filter(|p| p.engine == cur).cloned().collect::<Vec<_>>(),
				st.current,
				st.pending_voice,
				st.last_sound.clone(),
				ctl.open_preset().is_some(),
				st.voices.is_empty(),
				!st.voice_keys.slots.is_empty(),
			)
		};
		let edited = ctl.edited();

		// the voice keys in one row (nine with an engine from a slot): the gap gives way first
		// (down to 2 px), then the buttons (down to 16 px)
		let avail = if scroll {
			if button_size < 24.0 { theme::LEFT_NARROW } else { theme::LEFT }
		} else {
			f32::from(window.viewport_size().width) - 2.0 * theme::GUTTER
		};
		let n = engines.len().clamp(1, 99) as f32;
		let want = if button_size < 24.0 { theme::XS } else { theme::S - 2.0 };
		let mut size = button_size;
		if n * size + (n - 1.0) * theme::XXS > avail {
			size = ((avail - (n - 1.0) * theme::XXS) / n).floor().clamp(16.0, button_size);
		}
		let gap = if n > 1.0 { ((avail - n * size) / (n - 1.0)).clamp(theme::XXS, want).floor() } else { want };
		let mut dots = div().flex().flex_wrap().items_center().gap(px(gap));
		for (i, e) in engines.iter().enumerate() {
			let keys = ctl.st().voice_keys.keys_of(&e.engine);
			let dot = self.engine_dot(e, e.engine == cur && connected, size, if i < 8 { Some(i + 1) } else { None }, &keys, has_slots, cx);
			dots = dots.child(dot);
		}
		let toolbar = div().h(px(theme::TOOLBAR)).flex_none().flex().items_center().child(dots);

		let mut body = div().flex().flex_col();
		if !connected {
			body = body.child(empty_note("Voices and presets appear here once the Striso is connected.").pt(px(theme::L)));
		} else if voices_empty {
			body = body.child(empty_note("This firmware has no voice list (a single voice build).").pt(px(theme::L)));
		} else {
			let more_items = {
				let can = connected;
				vec![MenuItem::item(
					"Read the voice list again",
					if can {
						act(|s, _, cx| {
							s.run(|c| async move { c.sync_voice().await });
							cx.notify();
						})
					} else {
						None
					},
				)]
			};
			let more_id: SharedString = "engine-more".into();
			let mut more = self
				.icon_btn(
					"engine-more",
					Icon::More,
					"More",
					false,
					act(|s, _, cx| {
						let id: SharedString = "engine-more".into();
						s.toggle_menu(&id);
						cx.notify();
					}),
					window,
					cx,
				)
				.relative();
			if self.menu.as_ref() == Some(&more_id) {
				more = more.child(self.popover_menu(more_items, 160.0, window, cx));
			}
			body = body.child(div().h(px(theme::L))).child(
				div()
					.flex()
					.items_center()
					.child(text(div(), theme::TITLE, theme::TEXT1).flex_1().min_w_0().truncate().child(info.label.clone()))
					.child(more),
			);
			if !info.blurb.is_empty() {
				body = body.child(text(div(), theme::SMALL, theme::TEXT3).child(info.blurb.clone()));
			}
			body = body.child(div().h(px(theme::S)));
			for v in &list {
				let index = v.index;
				let fp = ctl.factory_preset_of(index);
				let menu: Option<MenuOf> = fp.map(|p| -> MenuOf { Rc::new(move |s: &Screen| s.board_preset_menu(&p)) });
				let row = self.list_row(
					ListRow {
						id: format!("preset-{index}"),
						label: v.preset.clone().unwrap_or_else(|| info.label.clone()),
						tooltip: format!("{} (voice {index})", v.name),
						current: index == current && !open,
						pending: index == pending,
						dot: Some(col),
						on: act(move |s, _, cx| {
							s.run(move |c| async move { c.select_voice(index).await });
							cx.notify();
						}),
						menu,
						..Default::default()
					},
					window,
					cx,
				);
				body = body.child(row);
			}
			if let Some(sec) = self.board_presets_section(&cur, col, window, cx) {
				body = body.child(sec);
			}
			body = body.child(div().h(px(theme::XL))).child(micro("My sounds", theme::TEXT3)).child(div().h(px(theme::XS)));
			if mine.is_empty() {
				body = body.child(text(div(), theme::BODY, theme::TEXT2).py(px(theme::XS)).child("Sounds you save appear here."));
			}
			for (i, p) in mine.iter().enumerate() {
				let pr = p.clone();
				let pm = p.clone();
				let is_last = last_sound.as_deref() == Some(p.name.as_str());
				let row = self.list_row(
					ListRow {
						id: format!("sound-{i}"),
						label: p.name.clone(),
						tooltip: format!("Recall \"{}\" ({})", p.name, p.voice),
						current: is_last,
						edited: is_last && edited,
						dot: Some(col),
						on: act(move |s, _, cx| {
							let p = pr.clone();
							s.run(move |c| async move { c.recall_preset(&p).await });
							cx.notify();
						}),
						menu: Some(Rc::new(move |s: &Screen| s.sound_menu(&pm))),
						..Default::default()
					},
					window,
					cx,
				);
				body = body.child(row);
			}
			let save = self.list_row(
				ListRow {
					id: "save-current".into(),
					label: "+ Save current".into(),
					ghost: true,
					tooltip: "Save the sound as it is now (Ctrl+S)".into(),
					on: act(|s, w, cx| s.save_sound_as(w, cx)),
					..Default::default()
				},
				window,
				cx,
			);
			body = body.child(save);
		}
		let content = if scroll {
			div().id("engine-list").flex_1().min_h_0().overflow_y_scroll().child(body).into_any_element()
		} else {
			body.into_any_element()
		};
		div().flex().flex_col().size_full().child(toolbar).child(content).into_any_element()
	}

	/// An engine button: a ring in the engine colour, filled when selected (strisy's grey disc gets
	/// a dark centre dot); missing engines at 30%. A right click: "Put on key…".
	#[allow(clippy::too_many_arguments)]
	fn engine_dot(
		&mut self,
		e: &EngineButton,
		on: bool,
		size: f32,
		number: Option<usize>,
		keys: &[i32],
		menu: bool,
		cx: &mut Context<Self>,
	) -> AnyElement {
		let sid: SharedString = format!("engine-{}", e.engine).into();
		let col = theme::engine_color(&e.engine, Some(e.color));
		let has = e.count > 0;
		let info = engine_info(&e.engine, 0);
		let hover = has && self.is_hover(&sid);
		let tooltip = if has {
			format!(
				"{}{} ({} preset{}){}{}{}",
				info.label,
				if info.blurb.is_empty() { String::new() } else { format!(": {}", info.blurb) },
				e.count,
				if e.count == 1 { "" } else { "s" },
				if keys.is_empty() {
					String::new()
				} else {
					format!(" · on key {}", keys.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(", "))
				},
				number.map_or(String::new(), |n| format!(" · {n} on the keyboard")),
				if menu { "\nRight click: put on key…" } else { "" },
			)
		} else {
			format!("{}: not in this firmware", info.label)
		};
		let ring = if has { c(col) } else { theme::alpha(col, 0.3) };
		let mut d = div()
			.id(ElementId::Name(sid.clone()))
			.relative()
			.child(self.mark(&sid))
			.size(px(size))
			.flex_none()
			.flex()
			.items_center()
			.justify_center()
			.rounded_full()
			.border(px(if hover && !on { 2.0 } else { 1.5 }))
			.border_color(ring)
			.when(on, |el| el.bg(c(col)))
			.when(on && e.engine == "strisy", |el| el.child(pip(theme::ACCENT_INK, 6.0, false)));
		d = self.hoverable(d, &sid, cx);
		d = tip(d, tooltip);
		if has {
			let engine = e.engine.clone();
			d = d.cursor_pointer().on_click(cx.listener(move |s: &mut Screen, _, _, cx| {
				s.ctl.select_engine(&engine);
				cx.notify();
			}));
			if menu {
				let engine = e.engine.clone();
				d = d.on_mouse_down(
					MouseButton::Right,
					cx.listener(move |s: &mut Screen, ev: &MouseDownEvent, _, cx| {
						s.show_put_on_key(&engine, ev.position);
						cx.notify();
					}),
				);
			}
		}
		d.into_any_element()
	}

	/// A 28 px list row: body text2; current text1 500 with a 6 px dot; pending at 50% with a thin
	/// bar; a "⋯" menu on hover; an accent dot when the recalled sound was edited since.
	pub fn list_row(&mut self, r: ListRow, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
		let sid: SharedString = r.id.clone().into();
		let menu_id: SharedString = format!("{}-menu", r.id).into();
		let menu_open = self.menu.as_ref() == Some(&menu_id);
		let hover = self.is_hover(&sid) || menu_open;
		let color = if r.ghost {
			if hover { theme::TEXT1 } else { theme::TEXT3 }
		} else if r.current {
			theme::TEXT1
		} else {
			theme::TEXT2
		};
		let mut row =
			div()
				.id(ElementId::Name(sid.clone()))
				.relative()
				.child(self.mark(&sid))
				.h(px(theme::ROW))
				.px(px(theme::XS))
				.flex()
				.items_center()
				.rounded(px(theme::RADIUS_SMALL))
				.when(hover, |el| el.bg(c(theme::BG2)))
				.cursor_pointer()
				.child(
					div().w(px(14.0)).flex_none().flex().justify_center().when((r.current || r.dot_always) && r.dot.is_some(), |el| {
						el.child(pip(r.dot.unwrap_or(theme::ACCENT), 6.0, false))
					}),
				)
				.child(
					text(div(), theme::BODY.weight(if r.current { 500 } else { 400 }), color)
						.flex_1()
						.min_w_0()
						.truncate()
						.when(r.pending, |el| el.opacity(0.5))
						.child(r.label.clone()),
				);
		if r.edited {
			row = row.child(div().pr(px(theme::XS)).child(pip(theme::ACCENT, 5.0, false)));
		}
		if let Some(menu) = r.menu.clone() {
			let mid = menu_id.clone();
			let mut more = div()
				.id(ElementId::Name(format!("{}-more", r.id).into()))
				.relative()
				.size(px(theme::CONTROL))
				.flex()
				.flex_none()
				.items_center()
				.justify_center()
				.when(!hover, |el| el.opacity(0.0))
				.child(icons::icon(Icon::More, theme::TEXT2, 16.0))
				.on_click(cx.listener(move |s: &mut Screen, _, _, cx| {
					s.toggle_menu(&mid);
					cx.stop_propagation();
					cx.notify();
				}));
			more = tip(more, "More");
			if menu_open {
				let items = menu(self);
				more = more.child(self.popover_menu(items, 160.0, window, cx));
			}
			row = row.child(more);
		}
		if r.pending {
			row = row.child(div().absolute().left(px(14.0)).right_0().bottom(px(2.0)).h(px(1.0)).bg(c(theme::ACCENT)));
		}
		row = self.hoverable(row, &sid, cx);
		if let Some(f) = r.on {
			row = row.on_click(cx.listener(move |s: &mut Screen, _, w, cx| {
				f(s, w, cx);
				cx.notify();
			}));
		}
		tip(row, r.tooltip)
	}

	/// Save the current sound under a name.
	pub fn save_sound_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		let (voice, last) = {
			let st = self.ctl.st();
			(st.voice_name.clone(), st.last_sound.clone())
		};
		if !self.ctl.connected() || voice.is_empty() {
			self.ctl.toast("Connect first: a sound is saved from the board", "warn");
			return;
		}
		let initial = last.unwrap_or_else(|| format!("{} ", voice.rsplit(':').next().unwrap_or("")));
		self.ask_name("save-sound", "Save the sound", &initial, "Save", Rc::new(|s, name, _, _| s.ctl.save_current(name)), window, cx);
	}

	/// A name asked in a dialog (the Dart's askName): Enter or the action takes it.
	#[allow(clippy::too_many_arguments)]
	pub fn ask_name(
		&mut self,
		id: &str,
		title: &str,
		initial: &str,
		action: &str,
		then: TextAct,
		_window: &mut Window,
		cx: &mut Context<Self>,
	) {
		let field = format!("{id}-name");
		self.drop_field(&field);
		let weak = cx.entity().downgrade();
		let (f2, t2) = (field.clone(), then.clone());
		self.text_field(
			&field,
			initial,
			"Name",
			move |t| {
				let w = weak.clone();
				let (f3, t3) = (f2.clone(), t2.clone());
				t.on_submit(move |v, window, cx| {
					let v = v.to_string();
					let (f4, t4) = (f3.clone(), t3.clone());
					let _ = w.update(cx, |s, cx| {
						s.close_dialog();
						s.drop_field(&f4);
						t4(s, &v, window, cx);
						cx.notify();
					});
				})
			},
			cx,
		);
		let (f5, t5) = (field.clone(), then.clone());
		let take: Act = Rc::new(move |s, w, cx| {
			let v = s.field_text(&f5, cx);
			s.close_dialog();
			s.drop_field(&f5);
			t5(s, &v, w, cx);
			cx.notify();
		});
		let f6 = field.clone();
		self.open_dialog(Dialog {
			id: id.to_string(),
			title: title.to_string(),
			body: Rc::new(move |s, _, cx| s.text_field(&f6, "", "Name", |t| t, cx).into_any_element()),
			actions: vec![
				(
					"Cancel".into(),
					false,
					act(|s, _, cx| {
						s.close_dialog();
						cx.notify();
					}),
				),
				(action.to_string(), true, Some(take)),
			],
			width: 420.0,
			on_close: act(|s, _, cx| {
				s.close_dialog();
				cx.notify();
			}),
		});
		cx.notify();
	}

	/// Recall, Rename, Export, Delete for one of your sounds.
	pub fn sound_menu(&self, p: &Preset) -> Vec<MenuItem> {
		let (a, b, e, d) = (p.clone(), p.clone(), p.clone(), p.clone());
		vec![
			MenuItem::item(
				"Recall",
				act(move |s, _, cx| {
					let p = a.clone();
					s.run(move |c| async move { c.recall_preset(&p).await });
					cx.notify();
				}),
			),
			MenuItem::item(
				"Rename",
				act(move |s, w, cx| {
					let p = b.clone();
					let title = format!("Rename \"{}\"", p.name);
					s.ask_name(
						"rename-sound",
						&title,
						&p.name.clone(),
						"Rename",
						Rc::new(move |s, n, _, _| s.ctl.rename_preset(&p, n)),
						w,
						cx,
					);
				}),
			),
			MenuItem::item(
				"Export",
				act(move |s, _, cx| {
					let p = e.clone();
					let name: String = p
						.name
						.chars()
						.map(|ch| if ch.is_alphanumeric() || ch == '-' || ch == ' ' || ch == '_' { ch } else { '_' })
						.collect();
					let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
						.map(std::path::PathBuf::from)
						.unwrap_or_default();
					let rx = cx.prompt_for_new_path(&home, Some(&format!("{name}.json")));
					let ctl = s.ctl.clone();
					cx.spawn(async move |_, _| {
						if let Ok(Ok(Some(path))) = rx.await {
							match std::fs::write(&path, ctl.export_preset(&p)) {
								Ok(()) => ctl.toast(&format!("Exported \"{}\"", p.name), ""),
								Err(err) => ctl.toast(&format!("Export failed: {err}"), "error"),
							}
						}
					})
					.detach();
				}),
			)
			.key("sound-export"),
			MenuItem::item(
				"Delete",
				act(move |s, _, cx| {
					s.ctl.delete_preset(&d);
					cx.notify();
				}),
			)
			.key("sound-delete"),
		]
	}

	// ---------------------------------------------------------------------------------------------
	// the board with its toolbar and the harmony strip

	fn board_column(&mut self, strip: bool, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let toolbar = self.play_toolbar(strip, window, cx);
		let board = self.board_stage(false, 1.0, window, cx);
		let mut col = div().size_full().flex().flex_col().child(toolbar).child(div().flex_1().min_h_0().child(board));
		if strip {
			col = col.child(self.knob_strip(window, cx));
		}
		col.child(self.harmony_strip(strip, width, window, cx)).into_any_element()
	}

	/// the board's toolbar: the key and scale, the label mode, the colour mode, the tuning chip,
	/// Mono (and the sound's name in the narrow layout)
	pub fn play_toolbar(&mut self, show_sound: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let (names, colour, key_root, key_scale, voice_empty) = {
			let st = ctl.st();
			(st.names, st.colour, st.key_root, st.key_scale.clone(), st.voice_name.is_empty())
		};
		let t = ctl.live().transpose;
		let width = f32::from(window.viewport_size().width);
		// the legend goes first, under 900 px (DESIGN.md: narrower widths fold the extras)
		let wide = width >= 900.0 + theme::LEFT;
		// the key: the root (disabled while the scale is Off) and the scale
		let roots = ctl.root_choices();
		let root_label = roots.iter().find(|(v, _)| *v == key_root).map_or(String::new(), |(_, l)| l.clone());
		let root_items = roots
			.iter()
			.map(|(v, l)| {
				let v = *v;
				MenuItem::item(
					l.clone(),
					act(move |s, _, cx| {
						s.ctl.set_key(Some(v), None);
						cx.notify();
					}),
				)
				.selected(v == key_root)
			})
			.collect();
		let root = self.select("key-root", &root_label, root_items, Some(64.0), "", key_scale != "off", window, cx);
		let scale = self.scale_picker(&key_scale, window, cx);
		let name_items = NAMES
			.iter()
			.map(|(n, l)| {
				let n = *n;
				MenuItem::item(
					*l,
					act(move |s, _, cx| {
						s.ctl.set_names(n);
						cx.notify();
					}),
				)
				.selected(n == names)
				.key(format!("names-{}", n.name()))
			})
			.collect();
		let names_label = NAMES.iter().find(|(n, _)| *n == names).map_or("", |(_, l)| l);
		let names_sel = self.select(
			"names",
			names_label,
			name_items,
			None,
			"Key labels: note names with octave, note names, scale degrees or solfège (with a key), the pitch the board plays in quarter-tone notation, its cents from 12-TET, or none",
			true,
			window,
			cx,
		);
		let colour_items = COLOURS
			.iter()
			.map(|(k, l)| {
				let k = *k;
				MenuItem::item(
					*l,
					act(move |s, _, cx| {
						s.ctl.set_colour(k);
						cx.notify();
					}),
				)
				.selected(k == colour)
				.key(format!("colour-{}", k.name()))
			})
			.collect();
		let colour_label = COLOURS.iter().find(|(k, _)| *k == colour).map_or("", |(_, l)| l);
		let colour_sel = self.select(
			"colour",
			colour_label,
			colour_items,
			None,
			"Colour the keys by tonal function (rims only): each scale degree its own hue; tonic, subdominant and dominant families; or the tones of the chord you hold",
			true,
			window,
			cx,
		);
		let gap = || div().w(px(theme::S)).flex_none();
		let mut controls = div()
			.flex()
			.flex_none()
			.items_center()
			.child(root)
			.child(div().w(px(theme::XS)).flex_none())
			.child(scale)
			.child(gap())
			.child(names_sel)
			.child(gap())
			.child(colour_sel);
		if colour != KeyColour::Off && wide {
			controls = controls.child(gap()).child(self.colour_legend());
		}
		controls = controls.child(gap()).child(self.tuning_chip(window, cx));
		if ctl.mono().is_some() {
			controls = controls.child(div().w(px(theme::M)).flex_none()).child(self.mono_toggle(window, cx));
		}
		if t != 0 {
			let what = if t.abs() % 12 == 0 { format!("{} oct", t.abs() / 12) } else { format!("{} st", t.abs()) };
			controls = controls.child(gap()).child(tip(
				div().id("transposed").child(
					text(div(), theme::SMALL, theme::TEXT2)
						.whitespace_nowrap()
						.child(format!("Transposed {}{what}", if t > 0 { "+" } else { "−" })),
				),
				"As the Striso reports it. Both octave buttons with Settings held reset it.",
			));
		}
		// the right end: the hover readout while a key is under the pointer, else (in the strip
		// layout) the sound name
		let right = if show_sound && !voice_empty && self.play.hover < 0 && self.play.hover_control < 0 {
			// short of room (a toolbar at 1000 px) the name alone, whole, beats three cut words
			let column = width - 2.0 * theme::GUTTER - theme::LEFT_NARROW - theme::COLUMN;
			self.play.sound_tight = column - 560.0 < 240.0;
			let n = self.sound_name(theme::TITLE.size, false, window, cx);
			self.play.sound_tight = false;
			n
		} else {
			self.hover_readout(window, cx)
		};
		div()
			.h(px(theme::TOOLBAR))
			.flex_none()
			.flex()
			.items_center()
			.child(div().flex_shrink(1.0).min_w(px(120.0)).overflow_hidden().child(controls))
			.child(div().w(px(theme::L)).flex_none())
			.child(div().flex_1().min_w(px(if show_sound { 160.0 } else { 120.0 })).flex().justify_end().overflow_hidden().child(right))
			.into_any_element()
	}

	/// The legend of the colour mode: a ring per hue with its letter or number, in micro type.
	fn colour_legend(&mut self) -> AnyElement {
		let colour = self.ctl.st().colour;
		let chord = colour == KeyColour::Chord && super::board_view::held_chord(&self.ctl).is_some();
		use striso_proto::harmony::{ChordRole, TonalFunction};
		let items: Vec<(String, u32)> = match colour {
			KeyColour::Function => [(TonalFunction::Tonic, "T"), (TonalFunction::Subdominant, "S"), (TonalFunction::Dominant, "D")]
				.iter()
				.map(|(f, l)| (l.to_string(), function_colour(*f)))
				.collect(),
			KeyColour::Chord if chord => [
				(ChordRole::Root, "R"),
				(ChordRole::Third, "3"),
				(ChordRole::Fifth, "5"),
				(ChordRole::Seventh, "7"),
				(ChordRole::Extension, "+"),
			]
			.iter()
			.map(|(r, l)| (l.to_string(), chord_colour(*r)))
			.collect(),
			_ => (0..7).map(|d| ((d + 1).to_string(), theme::DEGREES[d])).collect(),
		};
		let tooltip = match colour {
			KeyColour::Function => {
				"Tonic family: 1 3 6 · Subdominant: 2 4 and a lowered 7 · Dominant: 5 and the leading tone 7.\nNon-scale keys stay neutral. In other tunings the colouring follows the spelled degrees."
			}
			KeyColour::Chord if chord => "Root, third, fifth, seventh and extensions of the chord you hold, on every key that carries them",
			KeyColour::Chord => "Hold a chord to colour its tones across the board; until then the scale degrees",
			_ => "One hue per scale degree (by letter step: ♭3 and 3 share one); the root is the accent",
		};
		let mut row = div().id("colour-legend").relative().child(self.mark("colour-legend")).flex().flex_none().items_center();
		for (l, col) in items {
			row = row.child(
				div()
					.mr(px(theme::S - 2.0))
					.flex()
					.items_center()
					.child(div().size(px(10.0)).rounded_full().border(px(1.5)).border_color(c(col)))
					.child(div().w(px(3.0)))
					.child(micro(&l, theme::TEXT2)),
			);
		}
		tip(row, tooltip).into_any_element()
	}

	/// Mono, as the board reports it (StcY mono=): the toggle presses settings key 9 over USB (StcK)
	/// and the state is read back; nothing is kept in the app.
	fn mono_toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let (title, short) = {
			let st = ctl.st();
			let f = st.settings_layout.get(crate::controller::AppController::MONO_KEY);
			(f.map_or("Mono".to_string(), |f| f.title.clone()), f.map_or("Mono".to_string(), |f| f.short.clone()))
		};
		let on = ctl.mono() == Some(true);
		let can = ctl.mono_switchable();
		let tooltip = format!("{title}{}", if can { String::new() } else { format!("\n{}", ctl.send_hint()) });
		let t = self.toggle(
			"mono-toggle",
			on,
			Some(&short),
			&tooltip,
			Some(Rc::new(|s, _, _, cx| {
				if s.ctl.mono_switchable() {
					s.run(|c| async move {
						c.toggle_mono().await;
					});
				} else {
					s.ctl.toast(s.ctl.send_hint(), "warn");
				}
				cx.notify();
			})),
			window,
			cx,
		);
		div().when(!can, |el| el.opacity(0.5)).child(t).into_any_element()
	}

	/// The active tuning, named from the board's N reply ("31-TET", "custom: fifth 696.8 ¢"), and the
	/// fine tune as a reference pitch ("A = 432.0 Hz (−32 ¢)"). The menu holds the pitch reference
	/// and the board's own tunings (StcX) to load.
	fn tuning_chip(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let (tuning, supported, pitch_ref, layout_tip) = {
			let st = ctl.st();
			let tip = st.tuning.as_ref().map(|t| {
				let n = t.name_in(&st.settings_layout).name;
				let reference = t.reference_text();
				format!(
					"{n}: fifth {:.1} ¢, octave {:.1} ¢{}{}\nPitch labels are notated relative to this reference.",
					t.fifth_cents(),
					t.octave_cents(),
					if t.has_key_offsets() { ", per-key offsets" } else { "" },
					reference.map_or(String::new(), |r| format!(". Fine tune: {r}"))
				)
			});
			(st.tuning.clone(), st.tuning_supported == Some(true), st.pitch_ref, tip)
		};
		let name = ctl.tuning_name();
		let reference = tuning.as_ref().and_then(|t| t.reference_text());
		let tooltip = if !ctl.connected() {
			"The tuning the board plays (read from it once connected)".to_string()
		} else if supported {
			layout_tip.unwrap_or_default()
		} else {
			"This firmware does not report its tuning (no N command): labels assume 12-TET from the layout".to_string()
		};
		let mut items = vec![MenuItem::heading("Pitch labels relative to")];
		for (l, r) in [("A = 440 Hz (the board’s D)", PitchRef::Absolute), ("the key’s root", PitchRef::Root)] {
			items.push(
				MenuItem::item(
					l,
					act(move |s, _, cx| {
						s.ctl.set_pitch_ref(r);
						cx.notify();
					}),
				)
				.selected(pitch_ref == r),
			);
		}
		let tunings = ctl.board_tunings();
		if ctl.can_send() && !tunings.is_empty() {
			items.push(MenuItem::divider());
			items.push(MenuItem::heading("The board\u{2019}s tuning"));
			let cur = tuning.as_ref().map(|t| t.index);
			for (n, l) in tunings {
				items.push(
					MenuItem::item(
						l,
						act(move |s, _, cx| {
							s.ctl.load_tuning(n);
							cx.notify();
						}),
					)
					.selected(cur == Some(n)),
				);
			}
		}
		let sid: SharedString = "tuning-chip".into();
		let mut face = div()
			.id(ElementId::Name(sid.clone()))
			.relative()
			.child(self.mark(&sid))
			.h(px(theme::CONTROL))
			.px(px(theme::S + 2.0))
			.flex()
			.flex_none()
			.items_center()
			.gap(px(theme::S))
			.rounded(px(theme::RADIUS_SMALL))
			.when(supported || ctl.playable(), |el| el.bg(c(theme::BG2)))
			.cursor_pointer()
			.child(
				text(div(), theme::SMALL.weight(500), if supported { theme::TEXT1 } else { theme::TEXT3 }).whitespace_nowrap().child(name),
			);
		if let Some(r) = reference {
			face = face.child(text(div(), theme::SMALL, theme::TEXT2).id("reference-chip").whitespace_nowrap().child(r));
		}
		let s2 = sid.clone();
		face = face.on_click(cx.listener(move |s: &mut Screen, _, _, cx| {
			s.toggle_menu(&s2);
			cx.notify();
		}));
		face = tip(face, tooltip);
		if self.menu.as_ref() == Some(&sid) {
			face = face.child(self.popover_menu(items, 220.0, window, cx));
		}
		face.into_any_element()
	}

	/// The current sound: name in sound type (or `size`), the engine in its colour, the board's tag
	/// (VIRTUAL); `stacked`: the engine and tag under the name.
	pub fn sound_name(&mut self, size: f32, stacked: bool, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		let voice = self.ctl.st().voice_name.clone();
		let engine = if voice.is_empty() { String::new() } else { voice.split(':').next().unwrap_or("").to_string() };
		let title = self.ctl.sound_title();
		let tag = self.ctl.caps().and_then(|c| c.tag);
		let name_col = if voice.is_empty() { theme::TEXT3 } else { theme::TEXT1 };
		let tt = theme::TypeToken { size, line: (size * 1.2).round(), weight: 500, spacing: 0.0 };
		let engine_label = engine_info(&engine, 0).label.to_lowercase();
		if stacked {
			let mut row = div().flex().items_center();
			if !engine.is_empty() {
				row = row.child(text(div(), theme::SMALL, theme::engine_color(&engine, None)).min_w_0().truncate().child(engine_label));
			}
			if let Some(tag) = tag {
				row = row.child(div().w(px(theme::S))).child(micro(tag, theme::DEMO).id("board-tag"));
			}
			return div()
				.flex()
				.flex_col()
				.child(text(div(), tt, name_col).id("now-preset").line_clamp(2).child(title))
				.child(row)
				.into_any_element();
		}
		let mut row =
			div().flex().min_w_0().items_baseline().child(text(div(), tt, name_col).id("now-preset").min_w_0().truncate().child(title));
		if self.play.sound_tight {
			return row.into_any_element();
		}
		if !engine.is_empty() {
			row = row
				.child(div().w(px(theme::S)).flex_none())
				.child(text(div(), theme::SMALL, theme::engine_color(&engine, None)).flex_none().whitespace_nowrap().child(engine_label));
		}
		if let Some(tag) = tag {
			row = row.child(div().w(px(theme::S)).flex_none()).child(micro(tag, theme::DEMO).id("board-tag").flex_none());
		}
		row.into_any_element()
	}

	// ---------------------------------------------------------------------------------------------
	// hero knobs

	fn hero_panel(&mut self, knob_size: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let knobs = ctl.main_knobs();
		let fx = ctl.main_fx();
		let all_fx = ctl.params(1);
		let mut col = div()
			.id("hero-panel")
			.size_full()
			.overflow_y_scroll()
			.flex()
			.flex_col()
			.child(self.sound_name(theme::SOUND.size, true, window, cx))
			.child(div().h(px(theme::L)));
		if knobs.is_empty() && fx.is_empty() {
			let t = if !ctl.connected() {
				"Connect to see this voice's parameters."
			} else if ctl.st().lists_loading {
				"Reading the parameters from the board…"
			} else {
				"This voice has no live parameters."
			};
			col = col.child(empty_note(t));
		}
		let missing = ctl.hero_missing();
		if !missing.is_empty() {
			col = col.child(
				div()
					.id("hero-missing")
					.pb(px(theme::M))
					.flex()
					.items_start()
					.child(div().pt(px(6.0)).child(pip(theme::ERROR, 6.0, false)))
					.child(div().w(px(theme::S)))
					.child(
						text(div(), theme::SMALL, theme::ERROR)
							.child(format!("The board names hero knobs it does not list: {}", missing.join(", "))),
					),
			);
		}
		let grid = |s: &mut Screen, ps: &[Param], t: i32, window: &mut Window, cx: &mut Context<Screen>| -> Div {
			let mut g = div().flex().flex_wrap().gap_x(px(theme::S)).gap_y(px(theme::M));
			for p in ps {
				let el = if p.kind == Kind::ON_OFF {
					s.toggle_ctl(t, p, true, window, cx)
				} else {
					let en = if t == 1 { fx_switch(&all_fx, p) } else { None };
					s.knob(t, p, knob_size, en.as_ref(), window, cx)
				};
				g = g.child(el);
			}
			g
		};
		if !knobs.is_empty() {
			col = col.child(grid(self, &knobs, 0, window, cx));
		}
		if !fx.is_empty() {
			col = col.child(div().h(px(theme::XL))).child(grid(self, &fx, 1, window, cx));
		}
		if ctl.has_sound() {
			let to = self.btn(
				"to-sound",
				"Edit in Sound →",
				None,
				BtnKind::Ghost,
				false,
				"",
				act(|s, _, cx| {
					s.ctl.set_tab(AppTab::Sound);
					cx.notify();
				}),
				window,
				cx,
			);
			col = col.child(div().h(px(theme::XL))).child(div().flex().child(to));
		}
		col.into_any_element()
	}

	/// 1000-1279 px: the hero knobs and the effect amounts in one row under the board.
	fn knob_strip(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let mut knobs = ctl.main_knobs();
		let nk = knobs.len();
		knobs.extend(ctl.main_fx());
		if knobs.is_empty() {
			return div().into_any_element();
		}
		let all_fx = ctl.params(1);
		let mut row = div().id("knob-strip").h(px(theme::KNOB_STRIP + 34.0)).flex_none().flex().items_start().overflow_x_scroll();
		for (i, p) in knobs.iter().enumerate() {
			let t = if i >= nk { 1 } else { 0 };
			let el = if p.kind == Kind::ON_OFF {
				self.toggle_ctl(t, p, true, window, cx)
			} else {
				let en = if t == 1 { fx_switch(&all_fx, p) } else { None };
				self.knob(t, p, theme::KNOB_STRIP, en.as_ref(), window, cx)
			};
			row = row.child(el);
		}
		row.into_any_element()
	}
}
