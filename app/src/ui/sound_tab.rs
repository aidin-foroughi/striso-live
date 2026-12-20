//! Sound (DESIGN.md 3): the top row (the name, undo and redo, Reset, Mutate and its menu, A/B, Save
//! sound, more), the voice parameters in groups, the effects column with each effect's switch in its
//! label row, My sounds, and the morph tool at the bottom. Below 1200 px everything stacks.
use std::rc::Rc;
use std::time::Duration;

use crate::params_model::MutateScope;
use gpui::prelude::*;
use gpui::{
	AnyElement, ClipboardItem, Context, ElementId, MouseButton, MouseDownEvent, PathPromptOptions, Task, Window, anchored, deferred, div,
	point, px,
};
use striso_proto::params::{Preset, preset_to_c};
use striso_proto::protocol::{Kind, Param, Target};

use super::chrome::Dialog;
use super::controls::{BtnKind, MenuItem, empty_note, micro, shadow};
use super::icons::Icon;
use super::knobs::{KnobDrag, pretty_name};
use super::play_tab::ListRow;
use super::{Act, Drag, DragMove, Screen, act};
use crate::controller::engine_info;
use crate::theme::{self, c, mono, text};

/// Sound's own state.
#[derive(Default)]
pub struct SoundUi {
	/// something moves (the morph pad's glide): the frame loop runs at 60 Hz
	pub animating: bool,
	/// a knob's drag in progress (knobs.rs)
	pub knob_drag: Option<KnobDrag>,
	/// the end of a wheel or key edit, 700 ms after its last step (knobs.rs)
	pub knob_end: Option<Task<()>>,
	/// My sounds: the current engine's only (else every saved sound)
	pub only_engine: bool,
	/// A/B held down long enough to hear A while held
	pub ab_held: bool,
	ab_timer: Option<Task<()>>,
	/// the morph pad's puck is being dragged (morph.rs)
	pub morph_drag: bool,
}

impl Screen {
	/// A popover of its own content under what opened it (it is that element's child), open while
	/// `self.menu` names `id`: bg1, radius 8, the shadow; a press outside closes it.
	pub fn popover(&mut self, id: &str, content: AnyElement, cx: &mut Context<Self>) -> Option<AnyElement> {
		if self.menu.as_deref() != Some(id) {
			return None;
		}
		let body = div()
			.id(ElementId::Name(format!("{id}-popover").into()))
			.occlude()
			.p(px(theme::M))
			.rounded(px(theme::RADIUS_POPOVER))
			.bg(c(theme::BG1))
			.shadow(shadow())
			.on_mouse_down_out(cx.listener(|s: &mut Screen, _, _, cx| {
				s.menu = None;
				cx.notify();
			}))
			.child(content);
		Some(
			div()
				.absolute()
				.left_0()
				.top_full()
				.child(deferred(anchored().offset(point(px(0.0), px(4.0))).snap_to_window_with_margin(px(8.0)).child(body)).priority(2))
				.into_any_element(),
		)
	}

	pub(super) fn sound_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let wide = f32::from(window.viewport_size().width) >= 1200.0;
		let top = self.sound_top_row(window, cx);
		let voice = self.voice_rack(window, cx);
		let fx = self.fx_column(window, cx);
		let mine = self.my_sounds(window, cx);
		let side = div().flex().flex_col().child(fx).child(div().h(px(theme::XL))).child(mine);
		let body = if wide {
			div()
				.flex()
				.flex_1()
				.min_h_0()
				.child(div().id("sound-voice").flex_1().min_w_0().overflow_y_scroll().child(voice))
				.child(div().w(px(theme::COLUMN)).flex_none())
				.child(div().id("sound-side").w(px(theme::FX_COLUMN)).flex_none().overflow_y_scroll().child(side))
		} else {
			div().flex().flex_1().min_h_0().child(
				div()
					.id("sound-all")
					.flex_1()
					.overflow_y_scroll()
					.child(div().flex().flex_col().child(voice).child(div().h(px(theme::XL))).child(side)),
			)
		};
		let morph = self.morph_tool(window, cx);
		div()
			.size_full()
			.flex()
			.flex_col()
			.pt(px(theme::S))
			.px(px(theme::GUTTER))
			.child(top)
			.child(div().h(px(theme::S)).flex_none())
			.child(body)
			.child(morph)
			.into_any_element()
	}

	fn sound_top_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let any = self.ctl.has_sound();
		let edited = any && self.ctl.edited();
		let (can_undo, can_redo) = (self.ctl.can_undo(), self.ctl.can_redo());
		let name = self.sound_name(theme::SOUND.size, false, window, cx);
		let undo = self.icon_btn(
			"btn-undo",
			Icon::Undo,
			"Undo (Ctrl+Z)",
			false,
			can_undo.then(|| -> Act { Rc::new(|s, _, _| s.ctl.undo()) }),
			window,
			cx,
		);
		let redo = self.icon_btn(
			"btn-redo",
			Icon::Redo,
			"Redo (Ctrl+Y)",
			false,
			can_redo.then(|| -> Act { Rc::new(|s, _, _| s.ctl.redo()) }),
			window,
			cx,
		);
		let reset = self.btn(
			"btn-reset",
			"Reset",
			None,
			BtnKind::Ghost,
			false,
			if edited { "Back to the values read from the board" } else { "Nothing edited" },
			edited.then(|| -> Act { Rc::new(|s, _, _| s.ctl.reset_all()) }),
			window,
			cx,
		);
		let mutate = self.btn(
			"btn-mutate",
			"Mutate",
			None,
			BtnKind::Secondary,
			false,
			if any { "Small random changes within the ranges (M). Alt+click a knob to lock it." } else { "Connect first" },
			any.then(|| -> Act { Rc::new(|s, _, _| s.ctl.mutate()) }),
			window,
			cx,
		);
		let mutate_menu = self.mutate_menu(window, cx);
		let ab = self.ab_button(window, cx);
		let save = self.btn(
			"btn-save-sound",
			"Save sound",
			None,
			if edited { BtnKind::Primary } else { BtnKind::Secondary },
			false,
			"Save the sound under a name (Ctrl+S)",
			any.then(|| -> Act { Rc::new(|s, w, cx| s.save_sound_as(w, cx)) }),
			window,
			cx,
		);
		let more = self.more_menu(window, cx);
		div()
			.h(px(theme::HEADER))
			.flex_none()
			.flex()
			.items_center()
			.child(div().flex_1().min_w_0().overflow_hidden().child(name))
			.child(div().w(px(theme::XL)).flex_none())
			.child(undo)
			.child(redo)
			.child(div().w(px(theme::S)))
			.child(reset)
			.child(div().w(px(theme::XS)))
			.child(mutate)
			.child(mutate_menu)
			.child(div().w(px(theme::XS)))
			.child(ab)
			.child(div().w(px(theme::S)))
			.child(save)
			.child(div().w(px(theme::S)))
			.child(more)
			.into_any_element()
	}

	/// What and how much Mutate changes: the scope (voice, effects, both) and the amount.
	fn mutate_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		const ID: &str = "mutate-menu";
		let open = self.menu.as_deref() == Some(ID);
		let mut b = self
			.icon_btn(
				ID,
				Icon::ChevronDown,
				"What and how much Mutate changes",
				false,
				act(|s, _, _| s.toggle_menu(&ID.into())),
				window,
				cx,
			)
			.relative();
		if open {
			let scope = self.ctl.mutate_scope();
			let amount = self.ctl.mutate_amount();
			let sel = MutateScope::ALL.iter().position(|x| *x == scope);
			let seg = self.seg(
				"mutate-scope",
				&[("0", "Voice", ""), ("1", "Effects", ""), ("both", "Both", "")],
				sel,
				Rc::new(|s, i, _, cx| {
					s.ctl.set_mutate_scope(MutateScope::ALL[i]);
					cx.notify();
				}),
				window,
				cx,
			);
			// the amount: 2 % .. 50 %
			let slider = self.slider(
				"mutate-amount",
				(amount - 0.02) / 0.48,
				"Mutate amount",
				Some(Rc::new(|s, v, _, _, cx| {
					s.ctl.set_mutate_amount(0.02 + v * 0.48);
					cx.notify();
				})),
				window,
				cx,
			);
			let content = div()
				.w(px(240.0))
				.flex()
				.flex_col()
				.child(micro("Scope", theme::TEXT3))
				.child(div().h(px(theme::XS)))
				.child(seg)
				.child(div().h(px(theme::M)))
				.child(micro(&format!("Amount {}%", (amount * 100.0).round()), theme::TEXT3))
				.child(div().h(px(theme::XS)))
				.child(slider)
				.into_any_element();
			if let Some(p) = self.popover(ID, content, cx) {
				b = b.child(p);
			}
		}
		b.into_any_element()
	}

	/// A/B: hold for the preset's values, release for the edits; a click toggles.
	fn ab_button(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let on = self.ctl.ab_on();
		let has = self.ctl.has_sound();
		let tooltip = if on {
			"Hearing A, the preset as loaded. Click again for B, your edits."
		} else {
			"A/B: hold (or press B) to hear the preset as loaded; click toggles"
		};
		let press: Option<Act> = has.then(|| -> Act {
			Rc::new(|s, _, _| {
				let on = s.ctl.ab_on();
				s.ctl.set_ab(!on);
			})
		});
		let b = self.btn("btn-ab", if on { "A" } else { "A/B" }, None, BtnKind::Ghost, on, tooltip, press, window, cx);
		if !has {
			return b.into_any_element();
		}
		b.on_mouse_down(
			MouseButton::Left,
			cx.listener(|s: &mut Screen, e: &MouseDownEvent, window, cx| {
				s.sound.ab_held = false;
				s.sound.ab_timer = Some(cx.spawn(async move |this, cx| {
					cx.background_executor().timer(Duration::from_millis(450)).await;
					let _ = this.update(cx, |s, cx| {
						s.sound.ab_held = true;
						s.ctl.set_ab(true);
						cx.notify();
					});
				}));
				let up: DragMove = Rc::new(|s, _, _, _, cx| {
					s.sound.ab_timer = None;
					if s.sound.ab_held {
						s.sound.ab_held = false;
						s.ctl.set_ab(false);
					} else {
						let on = s.ctl.ab_on();
						s.ctl.set_ab(!on);
					}
					cx.notify();
				});
				s.start_drag(Drag::Pointer { on_move: Rc::new(|_, _, _, _, _| {}), on_up: up }, e.position, window, cx);
				cx.stop_propagation();
			}),
		)
		.into_any_element()
	}

	fn more_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		const ID: &str = "sound-more";
		let ok = self.ctl.has_sound() && !self.ctl.st().voice_name.is_empty();
		let open = self.menu.as_deref() == Some(ID);
		let mut b = self.icon_btn(ID, Icon::More, "More", false, act(|s, _, _| s.toggle_menu(&ID.into())), window, cx).relative();
		if open {
			let items = vec![MenuItem::item(
				"Copy as C",
				ok.then(|| -> Act {
					Rc::new(|s, _, cx| {
						let p = s.ctl.current_as_preset();
						s.show_code(&p, cx);
					})
				}),
			)];
			b = b.child(self.popover_menu(items, 160.0, window, cx));
		}
		b.into_any_element()
	}

	/// The sound as C (preset_to_c): copied to the clipboard and shown.
	pub fn show_code(&mut self, p: &Preset, cx: &mut Context<Self>) {
		let code = preset_to_c(p);
		cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
		self.ctl.toast("Copied to the clipboard", "");
		let shown = code.clone();
		self.open_dialog(Dialog {
			id: "dlg-code".into(),
			title: format!("C code for \"{}\"", p.name),
			body: Rc::new(move |_, _, _| {
				div()
					.id("code")
					.h(px(360.0))
					.overflow_y_scroll()
					.p(px(theme::M))
					.rounded(px(theme::RADIUS_SMALL))
					.bg(c(theme::BG0))
					.child(mono(div(), 12.0, theme::TEXT1).child(shown.clone()))
					.into_any_element()
			}),
			actions: vec![
				(
					"Copy".into(),
					false,
					Some(Rc::new(move |s: &mut Screen, _: &mut Window, cx: &mut Context<Screen>| {
						cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
						s.ctl.toast("Copied to the clipboard", "");
					})),
				),
				("Done".into(), true, Some(Rc::new(|s: &mut Screen, _: &mut Window, _: &mut Context<Screen>| s.close_dialog()))),
			],
			width: 760.0,
			on_close: None,
		});
	}

	/// Parameters in groups, in the firmware's order (the order each group first appears).
	pub fn param_groups(params: &[Param]) -> Vec<(String, Vec<Param>)> {
		let mut out: Vec<(String, Vec<Param>)> = Vec::new();
		for p in params {
			match out.iter_mut().find(|(g, _)| *g == p.group) {
				Some((_, v)) => v.push(p.clone()),
				None => out.push((p.group.clone(), vec![p.clone()])),
			}
		}
		out
	}

	/// Voice parameters: groups in firmware order, a micro label then knobs in a flowing row;
	/// on/off parameters as inline toggles.
	fn voice_rack(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let (params, missing) = {
			let s = self.ctl.sound();
			let set = s.set(Target::Voice);
			(set.params.clone(), set.missing)
		};
		if params.is_empty() {
			let connected = self.ctl.connected();
			let note = if connected && self.ctl.st().lists_loading {
				"Reading the parameters from the board…"
			} else if !connected {
				"Connect to see this voice's parameters."
			} else if missing {
				"The board did not list parameters (firmware without live parameters?)."
			} else {
				"This voice has no live parameters yet."
			};
			return div().pt(px(theme::S)).child(empty_note(note)).into_any_element();
		}
		let mut wrap = div().flex().flex_wrap().gap_x(px(theme::XL)).gap_y(px(theme::L));
		for (name, ps) in Self::param_groups(&params) {
			let mut knobs = div().flex().flex_wrap().items_center().gap(px(theme::S));
			for p in &ps {
				knobs = knobs.child(if p.kind == Kind::OnOff {
					self.toggle_ctl(Target::Voice, p, true, window, cx)
				} else {
					self.knob(Target::Voice, p, theme::KNOB, None, window, cx)
				});
			}
			wrap = wrap
				.child(div().flex().flex_col().child(micro(&pretty_name(&name), theme::TEXT3)).child(div().h(px(theme::S))).child(knobs));
		}
		wrap.into_any_element()
	}

	/// Effects: one group per effect, its switch in the label row; an off effect's knobs at 40%.
	fn fx_column(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let (params, missing) = {
			let s = self.ctl.sound();
			let set = s.set(Target::Fx);
			(set.params.clone(), set.missing)
		};
		if params.is_empty() {
			let note = if !self.ctl.connected() {
				"Connect to see the master effects."
			} else if missing {
				"The board did not list effect parameters."
			} else {
				"The master effects have no live parameters yet."
			};
			return empty_note(note).into_any_element();
		}
		let mut col = div().flex().flex_col();
		for (name, ps) in Self::param_groups(&params) {
			let switches: Vec<Param> = ps.iter().filter(|p| p.kind == Kind::OnOff).cloned().collect();
			let mut label = div().flex().flex_wrap().items_center().gap(px(theme::S)).child(micro(&pretty_name(&name), theme::TEXT3));
			for sw in &switches {
				label = label.child(self.toggle_ctl(Target::Fx, sw, switches.len() > 1, window, cx));
			}
			let enable = switches.first().cloned();
			let mut knobs = div().flex().flex_wrap().gap(px(theme::S));
			for p in ps.iter().filter(|p| p.kind != Kind::OnOff) {
				knobs = knobs.child(self.knob(Target::Fx, p, theme::KNOB, enable.as_ref(), window, cx));
			}
			col = col.child(label).child(div().h(px(theme::S))).child(knobs).child(div().h(px(theme::L)));
		}
		col.into_any_element()
	}

	/// My sounds: all, or the current engine's; rows with the engine dot and a menu; Import and
	/// Export.
	fn my_sounds(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let engine = self.ctl.current_engine();
		let (presets, last) = {
			let st = self.ctl.st();
			(st.presets.clone(), st.last_sound.clone())
		};
		let edited = self.ctl.edited();
		let only = self.sound.only_engine && !engine.is_empty();
		let list: Vec<Preset> = presets.into_iter().filter(|p| !only || p.engine == engine).collect();
		let engine_label = if engine.is_empty() { "This engine".to_string() } else { engine_info(&engine, 0).label };
		let seg = self.seg(
			"my-sounds",
			&[("all", "All", "Every saved sound"), ("engine", &engine_label, "This engine only")],
			Some(if self.sound.only_engine { 1 } else { 0 }),
			Rc::new(|s, i, _, cx| {
				s.sound.only_engine = i == 1;
				cx.notify();
			}),
			window,
			cx,
		);
		let mut col = div()
			.flex()
			.flex_col()
			.child(
				div()
					.flex()
					.flex_wrap()
					.items_center()
					.justify_between()
					.gap_x(px(theme::L))
					.child(micro("My sounds", theme::TEXT3))
					.child(seg),
			)
			.child(div().h(px(theme::XS)));
		if list.is_empty() {
			col = col.child(text(div(), theme::BODY, theme::TEXT2).py(px(theme::XS)).child("Sounds you save appear here."));
		}
		for (i, p) in list.iter().enumerate() {
			let current = last.as_deref() == Some(p.name.as_str());
			let (pr, pm) = (p.clone(), p.clone());
			let row = self.list_row(
				ListRow {
					id: format!("my-sound-{i}"),
					label: p.name.clone(),
					tooltip: format!("Recall \"{}\" ({})", p.name, p.voice),
					current,
					edited: current && edited,
					dot: Some(theme::engine_color(&p.engine, None)),
					dot_always: true,
					on: Some(Rc::new(move |s: &mut Screen, _: &mut Window, _: &mut Context<Screen>| {
						let pr = pr.clone();
						s.run(|c| async move { c.recall_preset(&pr).await });
					})),
					menu: Some(Rc::new(move |s: &Screen| s.sound_menu(&pm))),
					..Default::default()
				},
				window,
				cx,
			);
			col = col.child(row);
		}
		let import = self.btn("sounds-import", "Import", None, BtnKind::Ghost, false, "", act(|s, _, cx| s.import_sounds(cx)), window, cx);
		let export =
			self.btn("sounds-export", "Export all", None, BtnKind::Ghost, false, "", act(|s, _, cx| s.export_sounds(cx)), window, cx);
		col.child(div().h(px(theme::S))).child(div().flex().child(import).child(export)).into_any_element()
	}

	fn export_sounds(&mut self, cx: &mut Context<Self>) {
		let n = self.ctl.st().presets.len();
		if n == 0 {
			self.ctl.toast("No saved sounds to export yet", "warn");
			return;
		}
		let name = format!("striso-sounds-{}.json", today());
		let rx = cx.prompt_for_new_path(&documents_dir(), Some(&name));
		let ctl = self.ctl.clone();
		cx.spawn(async move |_, _| {
			let Ok(Ok(Some(path))) = rx.await else { return };
			match std::fs::write(&path, ctl.export_presets()) {
				Ok(()) => ctl.toast(&format!("Exported {n} sounds"), ""),
				Err(e) => ctl.toast(&format!("Export failed: {e}"), "error"),
			}
		})
		.detach();
	}

	fn import_sounds(&mut self, cx: &mut Context<Self>) {
		let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Import".into()) });
		let ctl = self.ctl.clone();
		cx.spawn(async move |_, _| {
			let Ok(Ok(Some(paths))) = rx.await else { return };
			let Some(path) = paths.first() else { return };
			match std::fs::read_to_string(path) {
				Ok(t) => ctl.import_presets(&t),
				Err(e) => ctl.toast(&format!("Import failed: {e}"), "error"),
			}
		})
		.detach();
	}
}

/// today as yyyy-mm-dd (UTC: a file name's day)
fn today() -> String {
	let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
	// days to a civil date (Howard Hinnant's algorithm)
	let z = secs.div_euclid(86_400) + 719_468;
	let era = z.div_euclid(146_097);
	let doe = z - era * 146_097;
	let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
	let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
	let mp = (5 * doy + 2) / 153;
	let d = doy - (153 * mp + 2) / 5 + 1;
	let m = if mp < 10 { mp + 3 } else { mp - 9 };
	let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
	format!("{y:04}-{m:02}-{d:02}")
}

/// the user's Documents folder (the file dialogs open there), else home
pub fn documents_dir() -> std::path::PathBuf {
	let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from).unwrap_or_default();
	let d = home.join("Documents");
	if d.is_dir() { d } else { home }
}
