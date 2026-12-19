//! Setup (DESIGN.md 3): a mode control (Sensitivity, Key equalizer, Settings keys) changes the
//! board's overlay and the right column; Save to Striso, Audio (Through PC, devices, Record), MIDI
//! out, the motion sensor, the firmware that plays and its engine slots are always at the lower
//! right. The firmware builds Virtual can run are chosen from the header's Virtual control
//! (docs/flows.md 5), not here.
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{AnyElement, App, Bounds, ClipboardItem, Context, Div, ElementId, Pixels, Task, Window, canvas, div, px};
use striso_proto::dials::DialInfo;
use striso_proto::protocol::{Param, conform_value};
use striso_proto::settings_map::SettingsGroup;
use striso_proto::touch::{PressureTrace, Suggestion};

use super::chrome::Dialog;
use super::controls::{BtnKind, MenuItem, empty_note, micro, tip};
use super::icons::Icon;
use super::paint::Painter;
use super::{Act, Screen, act};
use crate::controller::{AppController, AppTab, Names, SetupMode};
use crate::theme::{self, c, text};

/// The key meter's state: the trace of the selected key's pressure, its scale (it only grows
/// until Clear), when it last moved.
pub struct KeyMeter {
	pub trace: PressureTrace,
	pub scale: f64,
	pub quiet_since: f64,
	pub id: i32,
	pub reset: u64,
	pub value: f64,
	pub hold: f64,
	pub last: f64,
	pub median: f64,
}

impl Default for KeyMeter {
	fn default() -> Self {
		Self {
			trace: PressureTrace::default(),
			scale: 0.5,
			quiet_since: -1e9,
			id: -2,
			reset: 0,
			value: 0.0,
			hold: 0.0,
			last: 0.0,
			median: 0.0,
		}
	}
}

/// Setup's own state.
#[derive(Default)]
pub struct SetupUi {
	/// the gain while its slider is dragged (set at the release)
	pub gain_drag: Option<f64>,
	/// a dial while its slider is dragged: its name and the value (set at the release)
	pub dial_drag: Option<(String, f64)>,
	/// a touch slider's edit began
	pub touch_active: bool,
	/// the key equalizer's factor slider's edit began
	pub factor_active: bool,
	pub meter: KeyMeter,
	/// the audio devices are watched while Setup shows (the pickers stay fresh)
	watching: Option<Task<()>>,
}

/// The touch settings: their label, a log scale, their default, their help.
fn touch_info(name: &str) -> Option<(&'static str, bool, f64, &'static str)> {
	Some(match name {
		"pressure" => ("Pressure", true, 1.0, "How much pressure the synth sees for the same force. Raise it if playing feels too stiff."),
		"velocity" => ("Velocity", true, 1.0, "How much the speed of a strike counts. Raise it if strikes all sound alike."),
		"tilt" => ("Tilt", false, 1.0, "How much rocking a key forward and back shapes the sound. Negative turns the direction around."),
		"bend" => ("Bend", false, 0.5, "How far rocking a key sideways bends its pitch. 0 turns bending off."),
		"threshold" => (
			"Threshold",
			false,
			0.0,
			"How light a touch starts a note. Lower starts notes lighter; too low and notes may start by themselves.",
		),
		_ => return None,
	})
}

/// How the dials read (the board names them by their StcY fields), and their units.
fn dial_label(n: &str) -> String {
	match n {
		"ch" => "Channel",
		"voices" => "MPE voices",
		"bend" => "Bend range",
		"vol" => "Volume",
		"sustain" => "Sustain",
		"rate" => "Rate",
		"fine" => "Fine tune",
		_ => n,
	}
	.to_string()
}

fn dial_unit(n: &str) -> &'static str {
	match n {
		"bend" => " st",
		"rate" => " ms",
		"fine" => " ¢",
		_ => "",
	}
}

/// The label modes of the board (the Play toolbar's, short).
pub const NAMES: [(Names, &str); 7] = [
	(Names::Octave, "D4"),
	(Names::Letters, "D"),
	(Names::Degrees, "1 2 3"),
	(Names::Solfege, "do re"),
	(Names::Pitch, "Pitch"),
	(Names::Cents, "Cents"),
	(Names::Off, "—"),
];

/// a row of the right column: an 84 px label in text2, the control, a value, a reset
fn label_row(label: &str) -> Div {
	div()
		.h(px(theme::ROW + 4.0))
		.flex()
		.items_center()
		.child(text(div(), theme::BODY, theme::TEXT2).w(px(84.0)).flex_none().child(label.to_string()))
}

fn fmt_fixed(v: f64, d: usize) -> String {
	format!("{v:.d$}")
}

impl Screen {
	pub(super) fn setup_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		self.watch_devices(cx);
		let width = f32::from(window.viewport_size().width);
		let right = if width >= 1200.0 { theme::SETUP_RIGHT } else { 300.0 };
		let mode = self.ctl.setup_mode();
		let modes = [SetupMode::Sensitivity, SetupMode::Equalizer, SetupMode::Settings];
		let seg = self.seg(
			"setup-mode",
			&[
				("sensitivity", "Sensitivity", "Touch sensitivity of the whole instrument"),
				("equalizer", "Key equalizer", "Each key’s sensitivity factor and its last press"),
				("settings", "Settings keys", "What each key does with the Settings button held (S)"),
			],
			modes.iter().position(|m| *m == mode),
			Rc::new(move |s, i, _, cx| {
				s.ctl.set_setup_mode(modes[i]);
				cx.notify();
			}),
			window,
			cx,
		);
		let names = self.ctl.st().names;
		let items: Vec<MenuItem> = NAMES
			.iter()
			.map(|(n, l)| {
				let n = *n;
				MenuItem::item(*l, act(move |s, _, _| s.ctl.set_names(n))).selected(n == names)
			})
			.collect();
		let label = NAMES.iter().find(|(n, _)| *n == names).map_or("", |(_, l)| l);
		let names_sel = self.select("setup-names", label, items, None, "How the keys are labelled", true, window, cx);
		let board = self.board_stage(true, 1.0, window, cx);
		let readout = self.setup_hover_readout(window, cx);
		let mut left = div()
			.flex_1()
			.min_w_0()
			.flex()
			.flex_col()
			.child(div().h(px(theme::TOOLBAR)).flex_none().flex().items_center().child(seg).child(div().flex_1()).child(names_sel))
			.child(div().flex_1().min_h_0().relative().child(board))
			.child(div().h(px(theme::TOOLBAR)).flex_none().flex().items_center().child(readout));
		if width < 1100.0 {
			let motion = self.motion_row(window, cx);
			let fw = self.firmware_row(window, cx);
			left = left.child(
				div()
					.pb(px(theme::S))
					.flex()
					.child(div().flex_1().child(motion))
					.child(div().w(px(theme::XL)))
					.child(div().flex_1().child(fw)),
			);
		}
		let panel = match mode {
			SetupMode::Sensitivity => self.sensitivity(window, cx),
			SetupMode::Equalizer => self.key_equalizer(window, cx),
			SetupMode::Settings => self.setup_settings_info(window, cx),
		};
		let mut col = div()
			.flex()
			.flex_col()
			.child(div().h(px(theme::TOOLBAR)))
			.child(panel)
			.child(div().h(px(theme::XXL)))
			.child(self.save_box(window, cx))
			.child(div().h(px(theme::XXL)))
			.child(self.audio_section(window, cx))
			.child(div().h(px(theme::XL)))
			.child(self.midi_out(window, cx))
			.child(div().h(px(theme::XL)));
		if width >= 1100.0 {
			let motion = self.motion_row(window, cx);
			let fw = self.firmware_row(window, cx);
			col = col.child(motion).child(div().h(px(theme::L))).child(fw);
		}
		let slots = self.engine_slots(window, cx);
		let console =
			self.btn("setup-console", "Console ▸", None, BtnKind::Ghost, false, "", act(|s, _, _| s.ctl.set_console(true)), window, cx);
		col = col
			.child(div().h(px(theme::XL)))
			.child(slots)
			.child(div().h(px(theme::M)))
			.child(div().flex().child(console))
			.child(div().h(px(theme::L)));
		div()
			.size_full()
			.flex()
			.pt(px(theme::S))
			.px(px(theme::GUTTER))
			.child(left)
			.child(div().w(px(theme::COLUMN)).flex_none())
			.child(div().id("setup-right").w(px(right)).flex_none().overflow_y_scroll().child(col))
			.into_any_element()
	}

	/// The audio devices are watched while Setup shows: a second after it stops showing, they are
	/// not (the Flutter AudioSection's initState / dispose).
	fn watch_devices(&mut self, cx: &mut Context<Self>) {
		if self.setup.watching.is_some() {
			return;
		}
		self.ctl.audio.watch_devices(true);
		self.setup.watching = Some(cx.spawn(async move |this, cx| {
			loop {
				cx.background_executor().timer(Duration::from_secs(1)).await;
				let gone = this.update(cx, |s, _| s.ctl.st().tab != AppTab::Setup || s.ctl.st().stage).unwrap_or(true);
				if gone {
					let _ = this.update(cx, |s, _| {
						s.ctl.audio.watch_devices(false);
						s.setup.watching = None;
					});
					break;
				}
			}
		}));
	}

	// sensitivity ---------------------------------------------------------------------------------

	fn sensitivity(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let list = self.ctl.params(2);
		let mut col = div().flex().flex_col().child(micro("Sensitivity", theme::TEXT3)).child(div().h(px(theme::S)));
		for p in &list {
			col = col.child(self.touch_row(p, window, cx));
		}
		if list.is_empty() {
			let note = if !self.ctl.connected() {
				"Connect to see the touch settings."
			} else if self.ctl.st().lists_loading {
				"Reading the parameters from the board…"
			} else {
				"This firmware has no live touch settings: update the Striso firmware."
			};
			col = col.child(empty_note(note));
		} else {
			col = col
				.child(div().h(px(theme::S)))
				.child(text(div(), theme::SMALL, theme::TEXT3).child("Changes are live. Save to keep them."));
		}
		col.into_any_element()
	}

	fn touch_row(&mut self, p: &Param, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let (label, log, def, help) = touch_info(&p.name).unwrap_or(("", false, p.load_value, ""));
		let label = if label.is_empty() { p.name.clone() } else { label.to_string() };
		let log = log && p.min > 0.0;
		let to = move |v: f64| if log { v.ln() } else { v };
		let from = move |x: f64| if log { x.exp() } else { x };
		let (lo, hi) = (to(p.min), to(p.max));
		let pos = if hi > lo { (to(p.value).clamp(lo, hi) - lo) / (hi - lo) } else { 0.0 };
		let decimals = if p.max - p.min <= 1.0 { 3 } else { 2 };
		let changed = (p.value - def).abs() > 1e-6;
		let pending = self.ctl.sound().is_pending(2, &p.name);
		let (name, index) = (p.name.clone(), p.index);
		let lab = label.clone();
		let slider = self.slider(
			&format!("touch-{}", p.name),
			pos,
			&label,
			Some(Rc::new(move |s, x, phase, _, cx| {
				let Some(p) = s.ctl.find_param(2, &name) else { return };
				let v = conform_value(&p, from(lo + x * (hi - lo)));
				let key = format!("touch:{index}");
				let begin = format!("Touch {}", lab.to_lowercase());
				match phase {
					"end" => {
						if !s.setup.touch_active {
							s.ctl.on_edit(2, &name, v, "begin", Some(&begin), Some(&key));
						}
						s.setup.touch_active = false;
						let now = s.ctl.find_param(2, &name).map_or(v, |p| p.value);
						s.ctl.on_edit(2, &name, now, "end", None, Some(&key));
					}
					_ if !s.setup.touch_active => {
						s.setup.touch_active = true;
						s.ctl.on_edit(2, &name, v, "begin", Some(&begin), Some(&key));
					}
					_ => s.ctl.on_edit(2, &name, v, "change", None, Some(&key)),
				}
				cx.notify();
			})),
			window,
			cx,
		);
		let value = text(div(), theme::BODY, if pending { theme::TEXT3 } else { theme::TEXT1 })
			.w(px(56.0))
			.flex_none()
			.text_right()
			.child(fmt_fixed(p.value, decimals));
		let slot = div().w(px(theme::CONTROL)).flex_none();
		let reset = if changed {
			let (name, lab) = (p.name.clone(), label.to_lowercase());
			slot.child(self.icon_btn(
				&format!("touch-reset-{}", p.name),
				Icon::Replay,
				&format!("Back to {}", fmt_fixed(def, decimals)),
				false,
				act(move |s, _, _| {
					s.ctl.on_edit(2, &name, def, "begin", Some(&format!("Reset {lab}")), None);
					s.ctl.on_edit(2, &name, def, "end", None, None);
				}),
				window,
				cx,
			))
		} else {
			slot
		};
		let row = label_row(&label).child(div().flex_1().child(slider)).child(value).child(reset);
		tip(row.id(ElementId::Name(format!("touch-row-{}", p.name).into())), help.to_string()).into_any_element()
	}

	// key equalizer -------------------------------------------------------------------------------

	fn key_equalizer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let has = !ctl.params(3).is_empty();
		let (sel, follow, med) = {
			let st = ctl.st();
			(st.eq_selected, st.eq_follow, st.eq_median)
		};
		let p = if sel >= 0 { ctl.key_param(sel) } else { None };
		let (name, meta) = if !has {
			(
				"No key factors".to_string(),
				if ctl.connected() {
					"This firmware has no per-key sensitivity: update the Striso firmware."
				} else {
					"Connect to adjust the keys."
				}
				.to_string(),
			)
		} else if let Some(p) = &p {
			let (tr, tf) = {
				let l = ctl.live();
				(l.transpose, l.transpose_fifths)
			};
			let name = ctl.key_layout().and_then(|k| k.note_name(sel, tr, tf)).map_or_else(|| format!("Key {sel}"), |n| n.full);
			let pk = ctl.last_peak_of(sel);
			let mut meta = format!("key {} ({} in the settings)", p.index, p.name);
			if pk > 0.0 {
				meta += &format!(", last press {}", if pk >= 1.7 { "at the maximum".to_string() } else { fmt_fixed(pk, 2) });
				if let Some(m) = med
					&& pk < 1.7
				{
					let d = ((pk / m - 1.0) * 100.0).round() as i64;
					meta += &if d == 0 {
						", at the middle".to_string()
					} else {
						format!(", {}% {} the middle {}", d.abs(), if d > 0 { "above" } else { "below" }, fmt_fixed(m, 2))
					};
				}
			}
			(name, meta)
		} else {
			("No key selected".to_string(), "Click a key on the board, or press one.".to_string())
		};
		let ms = ctl.measured_keys();
		let median = AppController::compute_eq_median(&ms);
		let follow_t = self.toggle(
			"eq-follow",
			follow,
			Some("Follow presses"),
			"",
			Some(Rc::new(|s, v, _, cx| {
				s.ctl.set_eq_follow(v);
				cx.notify();
			})),
			window,
			cx,
		);
		let has_p = p.is_some();
		let minus = self.icon_btn(
			"eq-minus",
			Icon::Remove,
			"÷ 2%",
			false,
			has_p.then(|| -> Act { Rc::new(|s, _, _| s.ctl.eq_step(0.98)) }),
			window,
			cx,
		);
		let plus = self.icon_btn(
			"eq-plus",
			Icon::Add,
			"× 2%",
			false,
			has_p.then(|| -> Act { Rc::new(|s, _, _| s.ctl.eq_step(1.02)) }),
			window,
			cx,
		);
		// ×0.50 .. ×2.00 on a log scale
		let pos = p.as_ref().map_or(0.5, |p| ((p.value.log2().clamp(-1.0, 1.0)) + 1.0) / 2.0);
		let factor = self.slider(
			"eq-factor",
			pos,
			"Key factor",
			has_p.then(|| -> super::ValueAct {
				Rc::new(|s, x, phase, _, cx| {
					let f = 2f64.powf(x * 2.0 - 1.0);
					if phase == "end" {
						if !s.setup.factor_active {
							s.ctl.eq_set_factor(f, "begin");
						}
						s.setup.factor_active = false;
						let sel = s.ctl.st().eq_selected;
						if let Some(p) = s.ctl.key_param(sel) {
							s.ctl.on_edit(3, &p.name, p.value, "end", None, None);
						}
					} else {
						s.ctl.eq_set_factor(f, if s.setup.factor_active { "change" } else { "begin" });
						s.setup.factor_active = true;
					}
					cx.notify();
				})
			}),
			window,
			cx,
		);
		let value = text(div(), theme::BODY, theme::TEXT1)
			.w(px(56.0))
			.flex_none()
			.text_right()
			.child(p.as_ref().map_or(String::new(), |p| format!("×{}", fmt_fixed(p.value, 2))));
		let meter = self.key_meter();
		let meter_text = self.meter_text();
		let suggest = self.btn(
			"eq-suggest",
			"Suggest",
			None,
			BtnKind::Secondary,
			false,
			"Even out the measured keys",
			has.then(|| -> Act { Rc::new(|s, _, _| s.eq_suggest()) }),
			window,
			cx,
		);
		let reset_key = self.btn(
			"eq-reset-key",
			"Reset key",
			None,
			BtnKind::Ghost,
			false,
			"",
			has_p.then(|| -> Act { Rc::new(|s, _, _| s.ctl.eq_reset_key()) }),
			window,
			cx,
		);
		let reset_all = self.btn(
			"eq-reset-all",
			"Reset all",
			None,
			BtnKind::Ghost,
			false,
			"",
			has.then(|| -> Act { Rc::new(|s, _, _| s.ctl.eq_reset_all()) }),
			window,
			cx,
		);
		let clear = self.btn(
			"eq-clear",
			"Clear measurements",
			None,
			BtnKind::Ghost,
			false,
			"",
			has.then(|| -> Act { Rc::new(|s, _, _| s.ctl.eq_clear()) }),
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
					.gap_y(px(theme::XS))
					.child(micro("Key equalizer", theme::TEXT3))
					.child(follow_t),
			)
			.child(div().h(px(theme::M)))
			.child(text(div(), theme::SOUND, theme::TEXT1).id("eq-keyname").child(name))
			.child(text(div(), theme::SMALL, theme::TEXT2).child(meta))
			.child(div().h(px(theme::M)))
			.child(div().flex().items_center().child(minus).child(div().flex_1().child(factor)).child(plus).child(value))
			.child(div().h(px(theme::S)))
			.child(meter)
			.child(div().h(px(theme::XS)))
			.child(meter_text);
		if has {
			let t = if ms.is_empty() {
				"Press keys one after another with the same feel.".to_string()
			} else {
				format!(
					"{} key{} measured{}.",
					ms.len(),
					if ms.len() == 1 { "" } else { "s" },
					median.map_or(String::new(), |m| format!(", middle peak {}", fmt_fixed(m, 2)))
				)
			};
			col = col.child(div().h(px(theme::M))).child(text(div(), theme::SMALL, theme::TEXT2).child(t));
		}
		col.child(div().h(px(theme::S)))
			.child(div().flex().flex_wrap().gap(px(theme::XS)).child(suggest).child(reset_key).child(reset_all).child(clear))
			.into_any_element()
	}

	fn eq_suggest(&mut self) {
		let Some(r) = self.ctl.eq_suggest() else { return };
		self.show_suggest(r);
	}

	/// The suggested factors: a table of the keys pressed; Apply takes them.
	fn show_suggest(&mut self, r: Suggestion) {
		let mut rows = r.changes.clone();
		rows.sort_by_key(|c| c.key.n);
		let skipped = r.skipped.len();
		let sentence = format!(
			"Brings the {} keys you pressed to their middle peak {}. Keys you did not press stay as they are; factors stay between 0.6 and 1.6.{}",
			r.used,
			fmt_fixed(r.median.unwrap_or(0.0), 2),
			if skipped > 0 {
				format!(" {skipped} press{} too light or too hard to use.", if skipped == 1 { " was" } else { "es were" })
			} else {
				String::new()
			}
		);
		let apply = r.clone();
		self.open_dialog(Dialog {
			id: "dlg-suggest".into(),
			title: "Suggested key factors".into(),
			body: Rc::new(move |_, window, _| {
				let cell = |s: String, left: bool, col: u32| {
					let d = text(div(), theme::BODY, col).flex_1().px(px(theme::S)).py(px(theme::XS));
					if left { d.child(s) } else { d.text_right().child(s) }
				};
				let head = |s: &str, left: bool| {
					let d = text(div(), theme::MICRO, theme::TEXT3).flex_1().px(px(theme::S)).py(px(theme::XS));
					if left { d.child(s.to_string()) } else { d.text_right().child(s.to_string()) }
				};
				let mut table = div().flex().flex_col().child(
					div()
						.flex()
						.child(head("KEY", true))
						.child(head("LAST PEAK", false))
						.child(head("FACTOR NOW", false))
						.child(head("SUGGESTED", false)),
				);
				for ch in &rows {
					table = table.child(
						div()
							.flex()
							.child(cell(ch.key.name.clone(), true, theme::TEXT1))
							.child(cell(fmt_fixed(ch.key.peak, 2), false, theme::TEXT2))
							.child(cell(format!("×{}", fmt_fixed(ch.key.factor, 2)), false, theme::TEXT2))
							.child(cell(
								format!("×{}{}", fmt_fixed(ch.to, 2), if ch.clamped { " (limit)" } else { "" }),
								false,
								if ch.to > ch.key.factor { theme::BOARD_HEAT_MID } else { theme::DEMO },
							)),
					);
				}
				let max_h = f32::from(window.viewport_size().height) * 0.5;
				div()
					.flex()
					.flex_col()
					.child(text(div(), theme::BODY, theme::TEXT2).child(sentence.clone()))
					.child(div().h(px(theme::M)))
					.child(div().id("suggest-table").max_h(px(max_h)).overflow_y_scroll().child(table))
					.into_any_element()
			}),
			actions: vec![
				("Cancel".into(), false, Some(Rc::new(|s: &mut Screen, _: &mut Window, _: &mut Context<Screen>| s.close_dialog()))),
				(
					"Apply".into(),
					true,
					Some(Rc::new(move |s: &mut Screen, _: &mut Window, _: &mut Context<Screen>| {
						s.close_dialog();
						s.ctl.eq_apply(&apply);
					})),
				),
			],
			width: 520.0,
			on_close: None,
		});
	}

	/// The meter's state for this frame (the Flutter KeyMeter's ticker): the selected key's value,
	/// its hold, its last press, the middle; the trace; the scale grows to fit.
	fn meter_frame(&mut self) {
		let ctl = self.ctl.clone();
		let now = ctl.clock_ms();
		let (sel, reset, median) = {
			let st = ctl.st();
			(st.eq_selected, st.eq_meter_reset, st.eq_median)
		};
		let m = &mut self.setup.meter;
		if reset != m.reset {
			m.reset = reset;
			m.scale = 0.5;
		}
		let kid = if sel >= 0 && ctl.key_param(sel).is_some() { sel } else { -1 };
		let (value, hold) = {
			let live = ctl.live();
			let i = kid.max(0) as usize;
			let down = kid >= 0 && live.down.get(i).copied() == Some(1);
			if down { (live.raw[i] as f64, live.peak[i] as f64) } else { (0.0, 0.0) }
		};
		m.value = value;
		m.hold = hold;
		m.last = if kid >= 0 { ctl.last_peak_of(kid) } else { 0.0 };
		m.median = median.unwrap_or(0.0);
		if kid != m.id {
			m.id = kid;
			m.trace.reset();
		}
		if kid >= 0 {
			m.trace.push(now, value);
		}
		if value > 0.0 {
			m.quiet_since = now;
		}
		let top = [m.value, m.hold, m.last, m.median, m.trace.max(now)].into_iter().fold(0.0, f64::max);
		while top > m.scale * 0.92 {
			m.scale = ((m.scale * 1.25) * 10.0).round() / 10.0;
		}
	}

	/// The selected key's pressure: a bar with the peak and last press ticks, and the last two
	/// seconds as a trace with the middle of the measured keys. The scale only grows until Clear.
	fn key_meter(&mut self) -> AnyElement {
		self.meter_frame();
		let now = self.ctl.clock_ms();
		let m = &self.setup.meter;
		let (scale, id, value, hold, last, median, window_ms) = (m.scale, m.id, m.value, m.hold, m.last, m.median, m.trace.window);
		let pts = m.trace.points(now);
		canvas(
			|_, _, _| (),
			move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
				let mut g = Painter { window, cx };
				let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
				let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
				let x = |v: f64| x0 + w.min((v / scale) as f32 * w);
				const BH: f32 = 6.0;
				g.rrect(x0, y0, x0 + w, y0 + BH, 3.0, c(theme::BG3));
				if id >= 0 && value > 0.0 {
					g.rrect(x0, y0, x(value), y0 + BH, 3.0, c(theme::ACCENT));
				}
				let mut tick = |v: f64, col: u32| {
					if v > 0.0 {
						g.line((x(v), y0 - 2.0), (x(v), y0 + BH + 2.0), 2.0, c(col), false);
					}
				};
				tick(last, theme::TEXT2);
				tick(hold, theme::TEXT1);
				let ty = y0 + BH + 6.0;
				let th = h - BH - 6.0;
				let y = |v: f64| ty + th - ((v / scale).min(1.0) as f32) * th;
				if median > 0.0 {
					g.dashed_line((x0, y(median)), (x0 + w, y(median)), 1.0, theme::alpha(theme::OK, 0.7), 2.0, 3.0);
				}
				if pts.len() > 1 {
					let line: Vec<(f32, f32)> = pts.iter().map(|(t, v)| (x0 + w - ((now - t) / window_ms) as f32 * w, y(*v))).collect();
					g.polyline(&line, 1.5, c(theme::ACCENT), true);
				}
				g.text(&format!("{scale:.1}"), (x0 + w, ty), theme::MICRO.size, c(theme::TEXT3), 400, 1, -1);
			},
		)
		.w_full()
		.h(px(60.0))
		.into_any_element()
	}

	fn meter_text(&self) -> AnyElement {
		let ctl = &self.ctl;
		let id = ctl.st().eq_selected;
		let Some(p) = (if id >= 0 { ctl.key_param(id) } else { None }) else { return div().h(px(16.0)).into_any_element() };
		let m = &self.setup.meter;
		let f = |v: f64| if v >= 1.7 { "max".to_string() } else { fmt_fixed(v, 2) };
		let sens = ctl.find_param(2, "pressure").map_or(1.0, |p| p.value);
		let s = format!(
			"{} now{}{}",
			f(m.value),
			if m.hold > 0.0 { format!(" · peak {}", f(m.hold)) } else { String::new() },
			if m.last > 0.0 { format!(" · last press {}", f(m.last)) } else { String::new() }
		);
		tip(
			text(div(), theme::SMALL, theme::TEXT2).id("eq-meter-text").child(s),
			format!(
				"Measured after this key's factor ×{}; the synth multiplies it by Pressure ×{}.",
				fmt_fixed(p.value, 2),
				fmt_fixed(sens, 2)
			),
		)
		.into_any_element()
	}

	// save, MIDI out, motion, firmware --------------------------------------------------------------

	fn save_box(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let (saving, st) = {
			let s = ctl.st();
			(s.saving, s.save_status.clone())
		};
		let caps = ctl.caps();
		let reason = if !ctl.connected() {
			Some("Nothing plays: connect the Striso or play Virtual first")
		} else if ctl.params(2).is_empty() && ctl.params(3).is_empty() {
			Some("This firmware has no touch settings to save")
		} else {
			None
		};
		let tooltip = reason.map(str::to_string).unwrap_or_else(|| {
			if caps.is_some_and(|c| c.kept_here) {
				format!(
					"Writes the touch settings and key factors to {}\u{2019}s settings, kept on this computer (it restarts)",
					caps.map_or("", |c| c.name)
				)
			} else {
				"Writes the touch settings and key factors to the board (it restarts, about 15 s)".into()
			}
		});
		let b = self.btn(
			"btn-save-board",
			&format!("Save to {}", caps.map_or("Striso", |c| c.short)),
			None,
			BtnKind::Primary,
			false,
			&tooltip,
			(!saving && reason.is_none()).then(|| -> Act { Rc::new(|s, _, _| s.confirm_save()) }),
			window,
			cx,
		);
		let mut col = div().flex().flex_col().items_start().child(b);
		if saving {
			col = col.child(
				div()
					.pt(px(theme::S))
					.child(div().w(px(160.0)).h(px(2.0)).bg(c(theme::BG3)).child(div().w(px(56.0)).h(px(2.0)).bg(c(theme::ACCENT)))),
			);
		}
		if !st.text.is_empty() {
			let col_ = match st.cls.as_str() {
				"err" => theme::ERROR,
				"ok" => theme::OK,
				_ => theme::TEXT2,
			};
			col = col.child(text(div(), theme::SMALL, col_).id("save-status").pt(px(theme::S)).child(st.text));
		}
		col.into_any_element()
	}

	fn confirm_save(&mut self) {
		if self.ctl.can_save().is_some() {
			return;
		}
		self.open_dialog(Dialog {
			id: "dlg-save".into(),
			title: "Save touch settings to the Striso?".into(),
			body: Rc::new(|_, _, _| {
				text(div(), theme::BODY, theme::TEXT2)
					.child("The Striso restarts with them (about 15 seconds). Its previous settings are backed up on this computer first.")
					.into_any_element()
			}),
			actions: vec![
				("Cancel".into(), false, Some(Rc::new(|s: &mut Screen, _: &mut Window, _: &mut Context<Screen>| s.close_dialog()))),
				(
					"Save".into(),
					true,
					Some(Rc::new(|s: &mut Screen, _: &mut Window, _: &mut Context<Screen>| {
						s.close_dialog();
						s.run(|c| async move { c.do_save().await });
					})),
				),
			],
			width: 440.0,
			on_close: None,
		});
	}

	fn motion_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let view = self.setup_motion_view(window, cx);
		div()
			.flex()
			.flex_col()
			.child(micro("Motion", theme::TEXT3))
			.child(div().h(px(theme::S)))
			.child(div().h(px(72.0)).child(view))
			.into_any_element()
	}

	/// MIDI out as the board has it (StcY): its mode, the channels and the bend range, the volume,
	/// sustain and message rate; the mode switched with its settings keys (StcX's MIDI switches,
	/// pressed over USB and read back). The dials are set with StcT where the firmware has it.
	fn midi_out(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let (bs, modes, dials) = {
			let st = ctl.st();
			let modes: Vec<(i32, String, String)> = st
				.settings_layout
				.keys
				.iter()
				.filter(|(_, k)| k.group == SettingsGroup::MIDI && k.switchable)
				.map(|(id, k)| (*id, k.short.clone(), k.title.clone()))
				.collect();
			(st.board_state.clone(), modes, st.dials.clone())
		};
		let mut col = div().id("midi-out").flex().flex_col().child(micro("MIDI out", theme::TEXT3)).child(div().h(px(theme::XS)));
		let Some(bs) = bs.filter(|_| !modes.is_empty()) else {
			let t = if ctl.connected() {
				"This firmware does not report its MIDI settings."
			} else {
				"Connect to see the board's MIDI settings."
			};
			return col.child(text(div(), theme::BODY, theme::TEXT2).child(t)).into_any_element();
		};
		let mode = bs.midi().map(str::to_string);
		let current = bs.midi_key().unwrap_or(-1);
		let keys: Vec<String> = modes.iter().map(|(id, _, _)| id.to_string()).collect();
		let segs: Vec<(&str, &str, &str)> =
			modes.iter().enumerate().map(|(i, (_, s, t))| (keys[i].as_str(), s.as_str(), t.as_str())).collect();
		let ids: Vec<i32> = modes.iter().map(|(id, _, _)| *id).collect();
		let seg = self.seg(
			"midi-mode",
			&segs,
			ids.iter().position(|k| *k == current),
			Rc::new(move |s, i, _, _| {
				let k = ids[i];
				if k != current {
					s.run(move |c| async move {
						c.press_settings_key(k).await;
					});
				}
			}),
			window,
			cx,
		);
		col = col.child(seg);
		let have_dials = dials.as_ref().is_some_and(|d| !d.is_empty());
		if let Some(ds) = dials.filter(|d| !d.is_empty()) {
			col = col.child(div().h(px(theme::S)));
			for d in &ds {
				col = col.child(self.dial_row(d, window, cx));
			}
		} else {
			let (ch, n, bend) = (bs.channel(), bs.voices(), bs.bend());
			let mpe = mode.as_deref() == Some("mpe");
			let mut parts = Vec::new();
			match (mpe, n, ch) {
				(true, Some(n), Some(ch)) => parts.push(format!("{n} voices from channel {ch}")),
				(_, _, Some(ch)) => parts.push(format!("channel {ch}")),
				_ => {}
			}
			if mpe && let Some(b) = bend {
				parts.push(format!("pitch bend {b} semitones"));
			}
			let channels = parts.join(" · ");
			if !channels.is_empty() {
				let short = modes.iter().find(|(id, _, _)| *id == current).map(|(_, s, _)| s.clone()).or(mode.clone()).unwrap_or_default();
				col = col
					.child(div().h(px(theme::XS)))
					.child(text(div(), theme::BODY, theme::TEXT1).id("midi-out-channels").child(format!("{short} · {channels}")));
			}
		}
		if !have_dials {
			let mut rest = Vec::new();
			if let Some(v) = bs.volume() {
				rest.push(format!("volume {v}"));
			}
			if let Some(v) = bs.sustain() {
				rest.push(format!("sustain {}", fmt_fixed(v, 2)));
			}
			if let Some(v) = bs.rate() {
				rest.push(format!("a message every {v} ms"));
			}
			if !rest.is_empty() {
				col = col.child(text(div(), theme::BODY, theme::TEXT2).id("midi-out-rest").child(rest.join(" · ")));
			}
		}
		col.into_any_element()
	}

	/// A settings dial as a slider in the board's range and steps (StcT's list): its value is the
	/// board's (StcY); a drag sends the value at its end (StcT) and shows what the board took.
	fn dial_row(&mut self, d: &DialInfo, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let board = self.ctl.dial_value(d);
		let drag = self.setup.dial_drag.as_ref().filter(|(n, _)| *n == d.name).map(|(_, v)| *v);
		let shown = drag.or(board);
		let values = d.values.clone();
		let (min, max) = match &values {
			None => (d.min, d.max),
			Some(v) => (0.0, (v.len().max(1) - 1) as f64),
		};
		let pos_of = |v: f64| match &values {
			None => v.clamp(d.min, d.max),
			Some(vs) => vs.iter().position(|x| *x >= v - 1e-6).unwrap_or(vs.len().saturating_sub(1)) as f64,
		};
		let span = (max - min).max(1e-9);
		let pos = shown.map_or(0.0, |v| (pos_of(v) - min) / span);
		let decimals = if d.step > 0.0 && d.step < 1.0 {
			3
		} else if d.step % 1.0 != 0.0 {
			2
		} else {
			0
		};
		let label = shown.map_or("–".to_string(), |v| format!("{}{}", fmt_fixed(v, decimals), dial_unit(&d.name)));
		let can = board.is_some() && self.ctl.can_send();
		let (dd, vals, divisions) = (d.clone(), values.clone(), d.divisions());
		let value_at = move |p: f64| -> f64 {
			let x = min + p * span;
			let x = match divisions {
				Some(n) if n > 0 => min + ((x - min) / span * n as f64).round() / n as f64 * span,
				_ => x,
			};
			match &vals {
				None => x,
				Some(vs) => vs[(x.round().max(0.0) as usize).min(vs.len().saturating_sub(1))],
			}
		};
		let slider = self.slider(
			&format!("dial-{}", d.name),
			pos,
			&dial_label(&d.name),
			can.then(|| -> super::ValueAct {
				Rc::new(move |s, p, phase, _, cx| {
					let v = value_at(p);
					if phase == "end" {
						let d = dd.clone();
						s.setup.dial_drag = Some((d.name.clone(), v));
						s.run(move |c| async move {
							c.set_dial(&d, v).await;
						});
						// (the board's value shows once it answered: the drag is let go a little later)
						let name = dd.name.clone();
						cx.spawn(async move |this, cx| {
							cx.background_executor().timer(Duration::from_millis(400)).await;
							let _ = this.update(cx, |s, cx| {
								if s.setup.dial_drag.as_ref().is_some_and(|(n, _)| *n == name) {
									s.setup.dial_drag = None;
								}
								cx.notify();
							});
						})
						.detach();
					} else {
						s.setup.dial_drag = Some((dd.name.clone(), v));
					}
					cx.notify();
				})
			}),
			window,
			cx,
		);
		label_row(&dial_label(&d.name))
			.child(div().flex_1().child(slider))
			.child(
				text(div(), theme::BODY, if drag.is_some() { theme::TEXT3 } else { theme::TEXT1 })
					.id(ElementId::Name(format!("dial-{}-value", d.name).into()))
					.w(px(64.0))
					.flex_none()
					.text_right()
					.child(label),
			)
			.into_any_element()
	}

	/// The firmware that plays: the Striso's version, or Virtual's build (its title and the version
	/// it reports), with a copy button. The builds are chosen in the header.
	fn firmware_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let v = ctl.st().version.clone();
		let virt = ctl.connected() && ctl.virtual_rt.instrument().is_some();
		let shown = match &v {
			None => if ctl.connected() { "The board did not report its version." } else { "Nothing plays" }.to_string(),
			Some(v) if virt => format!("{} · {}", ctl.virtual_rt.build_title().unwrap_or_else(|| "Virtual".into()), v.fw),
			Some(v) => v.fw.clone(),
		};
		let tooltip = v.as_ref().map_or(String::new(), |v| {
			let mut lines = Vec::new();
			if virt && let Some(p) = ctl.virtual_rt.lib_path() {
				lines.push(p.display().to_string());
			}
			lines.push(v.line.clone());
			lines.extend(v.extra.iter().cloned());
			lines.join("\n")
		});
		let label = tip(
			text(div(), theme::BODY, if v.is_none() { theme::TEXT3 } else { theme::TEXT1 })
				.id("fw")
				.flex_1()
				.min_w_0()
				.truncate()
				.child(shown),
			tooltip,
		);
		let mut r = div().flex().items_center().child(label);
		if let Some(v) = v {
			let copy = [v.line.clone()].into_iter().chain(v.extra.iter().cloned()).collect::<Vec<_>>().join("\n");
			r = r.child(self.icon_btn(
				"fw-copy",
				Icon::Copy,
				"Copy the version",
				false,
				Some(Rc::new(move |s: &mut Screen, _: &mut Window, cx: &mut Context<Screen>| {
					cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
					s.ctl.toast("Copied to the clipboard", "");
				})),
				window,
				cx,
			));
		}
		div()
			.flex()
			.flex_col()
			.child(micro(if virt { "Virtual firmware" } else { "Firmware" }, theme::TEXT3))
			.child(div().h(px(theme::XS)))
			.child(r)
			.into_any_element()
	}

	// lane E1's pieces (live_panel.rs: HoverReadout, SettingsInfo; board_view.rs: MotionView). These
	// stand in until they land; the merge replaces them with E1's (same names as below, or the
	// three calls above switch to E1's names).

	/// the key under the pointer, as the board names it (E1's HoverReadout)
	fn setup_hover_readout(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	/// what the selected settings key does (E1's SettingsInfo)
	fn setup_settings_info(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	/// the motion sensor's view (E1's MotionView)
	fn setup_motion_view(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}
}
