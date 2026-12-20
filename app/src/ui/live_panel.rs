//! Around the board: the harmony strip (DESIGN.md 4.4: chord, roman numeral and function, the
//! progression, the key), the hover readout, and the settings-keys detail for the Setup tab.
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, ElementId, Hsla, SharedString, Stateful, Window, div, px};
use striso_proto::harmony::{Harmony, HarmonyKind, MusicKey, Roman, barry_harris_text};
use striso_proto::layout::{ControlButton, ControlFunction};
use striso_proto::settings_map::{HOW_TO_SETTINGS, SettingsGroup};
use striso_proto::tuning::{QT_DRAW_THRESHOLD, cents_text};

use super::controls::{BtnKind, micro, pip, tip};
use super::{Screen, act};
use crate::controller::{AppTab, Names};
use crate::theme::{self, c, serif, text};

/// A roman numeral in the serif: the accidental and numeral, the quality mark, maj, the inversion
/// figures stacked small, the suffix, the applied chord.
pub fn roman_text(r: &Roman, size: f32, color: Hsla) -> Div {
	let s = |t: &str, f: f32| serif(div(), size * f, theme::ACCENT).text_color(color).child(t.to_string());
	let raised = |t: &str| s(t, 0.6).pt(px(size * 0.12)).flex_none();
	let figs = |f: &[String]| -> Div {
		let st = |t: &str| serif(div(), size * 0.42, theme::ACCENT).text_color(color).line_height(px(size * 0.42)).child(t.to_string());
		match f.len() {
			0 => div(),
			1 => div().pl(px(size * 0.06)).pb(px(size * 0.38)).child(st(&f[0])),
			_ => div().pl(px(size * 0.06)).flex().flex_col().child(st(&f[0])).child(st(&f[1])),
		}
	};
	let mut row = div().flex().flex_none().items_center();
	if let Some(special) = &r.special {
		// N6, It+6, Fr+6, Ger+6: the letters and the figure
		let split =
			["Ger", "It", "Fr", "N"].iter().find_map(|p| special.strip_prefix(p).filter(|f| matches!(*f, "6" | "+6")).map(|f| (*p, f)));
		row = match split {
			Some((name, fig)) => row.child(s(name, 1.0)).child(figs(&[fig.to_string()])),
			None => row.child(s(special, 1.0)),
		};
		return row;
	}
	let acc = if r.acc > 0 { "♯".repeat(r.acc as usize) } else { "♭".repeat((-r.acc).max(0) as usize) };
	row = row.child(s(&format!("{acc}{}", r.numeral), 1.0));
	if !r.mark.is_empty() {
		row = row.child(raised(&r.mark));
	}
	if r.maj {
		row = row.child(raised("maj"));
	}
	row = row.child(figs(&r.figs));
	if !r.suffix.is_empty() {
		row = row.child(raised(&r.suffix));
	}
	if let Some(a) = &r.applied {
		row = row.child(s(&format!("/{a}"), 0.8).pl(px(size * 0.05)));
	}
	row
}

fn function_word(f: &str) -> &'static str {
	match f {
		"T" => "tonic",
		"S" => "subdominant",
		"D" => "dominant",
		_ => "",
	}
}

pub fn chord_sub(a: Option<&Harmony>, key: Option<&MusicKey>) -> String {
	let Some(a) = a else { return "Hold two or more keys to name the chord.".into() };
	match a.kind {
		HarmonyKind::Note => {
			if key.is_some() {
				format!("scale degree {} ({})", a.degree.clone().unwrap_or_default(), a.solfege_name.clone().unwrap_or_default())
			} else {
				"one note".into()
			}
		}
		HarmonyKind::Interval => a.long.clone(),
		_ => format!("{}{}", a.long, a.alt.as_ref().map_or(String::new(), |x| format!(" · also {x}"))),
	}
}

impl Screen {
	/// The harmony strip: 96 px, chord | roman, function and progression | key.
	pub fn harmony_strip(&mut self, compact: bool, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let (a, released, sug) = {
			let h = self.ctl.harmony();
			(h.shown.clone(), h.released, h.suggestion.as_ref().map(|s| s.name.clone()))
		};
		let key = self.ctl.st().current_key.clone();
		let dim = if released { 0.42 } else { 1.0 };
		// the chord and key boxes (280 and 300 in the design) leave the middle at least 240 px
		let compact = compact || width < 280.0 + 300.0 + 2.0 * theme::COLUMN + 2.0 * theme::GUTTER + 240.0;
		let mut name = div()
			.id("h-name")
			.opacity(dim)
			.child(text(div(), theme::CHORD, theme::TEXT1).truncate().child(a.as_ref().map_or(" ".into(), |a| a.name.clone())));
		if let Some(alt) = a.as_ref().and_then(|a| a.alt.clone()) {
			name = tip(name, format!("also written {alt}"));
		}
		let chord = div()
			.w(px(if compact { 200.0 } else { 280.0 }))
			.flex_none()
			.flex()
			.flex_col()
			.justify_center()
			.child(name)
			.child(text(div(), theme::SMALL, theme::TEXT2).truncate().child(chord_sub(a.as_ref(), key.as_ref())));
		// the middle: the numeral keeps its size; the function word goes when the middle is narrow;
		// the progression takes the rest
		let narrow_middle = width < 900.0;
		let mut roman = div().flex_1().min_w_0().flex().items_center();
		match &a {
			Some(h) if h.roman.is_some() => {
				let r = h.roman.as_ref().expect("a numeral");
				roman = roman.child(roman_text(r, theme::ROMAN.size, c(theme::ACCENT)).opacity(dim));
				if !narrow_middle {
					let word = h
						.func_label
						.as_ref()
						.map(|f| f.to_lowercase())
						.unwrap_or_else(|| function_word(h.func.as_deref().unwrap_or("")).to_string());
					roman = roman.child(text(div(), theme::SMALL, theme::TEXT2).ml(px(theme::S)).flex_shrink(1.0).truncate().child(word));
				}
				roman = roman.child(div().w(px(theme::L)).flex_none());
			}
			Some(h) if h.kind == HarmonyKind::Note && key.is_some() => {
				roman = roman
					.child(serif(div(), theme::ROMAN.size, theme::ACCENT).opacity(dim).child(h.degree.clone().unwrap_or_default()))
					.child(div().w(px(theme::L)).flex_none());
			}
			Some(h) if h.kind == HarmonyKind::Chord && key.is_none() => {
				roman = roman
					.child(text(div(), theme::SMALL, theme::TEXT3).flex_shrink(1.0).truncate().child("Pick a key for roman numerals"))
					.child(div().w(px(theme::L)).flex_none());
			}
			_ => {}
		}
		roman = roman.child(self.progression(window, cx));
		let bh = barry_harris_text(key.as_ref());
		let mut key_box =
			div().w(px(if compact { 220.0 } else { 300.0 })).flex_none().flex().flex_col().items_end().justify_center().child(
				text(div(), theme::BODY, if key.is_none() { theme::TEXT3 } else { theme::TEXT1 })
					.child(key.as_ref().map_or("No key".into(), |k| k.name.clone())),
			);
		if self.ctl.non_twelve() {
			let tn = self.ctl.tuning_name();
			key_box = key_box.child(tip(
				div()
					.id("tuning-note")
					.max_w_full()
					.child(text(div(), theme::SMALL, theme::TEXT3).truncate().child(format!("chords by spelling · board in {tn}"))),
				format!("Chords, scales and roman numerals are named by the keys’ spelling, as in 12-TET; the board plays {tn}."),
			));
		}
		if let Some(bh) = bh {
			key_box = key_box.child(tip(
				div().id("bh-text").relative().child(self.mark("bh-text")).max_w_full().child(text(div(), theme::SMALL, theme::TEXT2).truncate().child(bh)),
				"Barry Harris: alternate scale tones belong to the chord and to the diminished seventh chord.\nOn the board the chord tones have solid rims, the diminished tones dashed rims.",
			));
		}
		if let Some(name) = sug {
			key_box = key_box.child(
				div()
					.flex()
					.items_center()
					.gap(px(theme::XS))
					.child(text(div(), theme::SMALL, theme::TEXT2).truncate().child(format!("Sounds like {name}")))
					.child(text(div(), theme::SMALL.weight(500), theme::ACCENT).id("use-key").cursor_pointer().child("Use").on_click(
						cx.listener(|s: &mut Screen, _, _, cx| {
							s.ctl.use_suggested_key();
							cx.notify();
						}),
					)),
			);
		}
		div()
			.h(px(theme::HARMONY))
			.flex_none()
			.px(px(theme::GUTTER))
			.flex()
			.items_center()
			.child(chord)
			.child(div().w(px(theme::COLUMN)).flex_none())
			.child(roman)
			.child(div().w(px(theme::COLUMN)).flex_none())
			.child(key_box)
			.into_any_element()
	}

	/// The progression as ghost chips, newest right; Clear at the end.
	fn progression(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let (entries, empty): (Vec<Harmony>, bool) = {
			let h = self.ctl.harmony();
			// the chord still held is the big numeral: its chip joins the row once it is released
			let held = !h.released && h.shown.as_ref().is_some_and(|s| h.prog.last().is_some_and(|l| l.a.name == s.name));
			let n = if held { h.prog.len() - 1 } else { h.prog.len() };
			(h.prog.iter().take(n).map(|e| e.a.clone()).collect(), h.prog.is_empty())
		};
		let mut row = div().flex().flex_none().items_center();
		if empty {
			row = row.child(text(div(), theme::SMALL, theme::TEXT3).whitespace_nowrap().child("Chords you play line up here."));
		}
		for (i, a) in entries.iter().enumerate() {
			let id: SharedString = format!("prog-{i}").into();
			let hover = self.is_hover(&id);
			let face = match &a.roman {
				Some(r) => serif(div(), 15.0, theme::TEXT2).child(r.text()),
				None => text(div(), theme::BODY, theme::TEXT2).child(a.name.clone()),
			};
			let tooltip = match &a.roman {
				Some(_) => format!("{}{}", a.name, a.func_label.as_ref().map_or(String::new(), |f| format!(" – {f}"))),
				None => a.notes.join(" "),
			};
			let chip = div()
				.id(ElementId::Name(id.clone()))
				.h(px(24.0))
				.mr(px(theme::XS))
				.px(px(theme::S))
				.flex()
				.flex_none()
				.items_center()
				.rounded(px(theme::RADIUS_SMALL))
				.border_1()
				.border_color(if hover { c(theme::HAIRLINE) } else { gpui::transparent_black() })
				.child(face);
			let chip = self.hoverable(chip, &id, cx);
			row = row.child(tip(chip, tooltip));
		}
		if !empty {
			row = row.child(self.btn(
				"prog-clear",
				"Clear",
				None,
				BtnKind::Ghost,
				false,
				"",
				act(|s, _, cx| {
					s.ctl.clear_progression();
					cx.notify();
				}),
				window,
				cx,
			));
		}
		// at the right end of its room: the newest in sight
		div().flex_1().min_w_0().flex().justify_end().overflow_hidden().child(row).into_any_element()
	}

	/// The key under the pointer: note, key number, pressure, velocity, tilt (or its settings-mode
	/// function in the Setup tab's settings mode).
	pub fn hover_readout_text(&self) -> String {
		let (id, hc) = (self.play.hover, self.play.hover_control);
		let ctl = &self.ctl;
		let (settings_on, tab) = {
			let st = ctl.st();
			(st.settings_on, st.tab)
		};
		if settings_on && tab == AppTab::Setup && (id >= 0 || hc >= 0) {
			let st = ctl.st();
			let f = if id >= 0 { st.settings_layout.get(id) } else { None };
			if st.settings_layout.is_empty() {
				return format!("Connect to see what each key does in settings mode (the Striso lists it) · key {id}");
			}
			if let Some(f) = f {
				let mut parts = f.describe(id);
				let on = ctl.caps().and_then(|c| c.tag.map(|_| c.name));
				if (f.engine.is_some() || f.switchable) && !ctl.can_send() {
					parts.push(ctl.send_hint().to_string());
				} else if f.engine.is_some() {
					parts.push(format!("click to select{}", on.map_or(String::new(), |n| format!(" (on {n})"))));
				} else if f.switchable {
					parts.push(format!("click to switch{}", on.map_or(String::new(), |n| format!(" (on {n})"))));
				} else if f.group == SettingsGroup::Sensitivity {
					parts.push("set it under Sensitivity".into());
				} else if !f.danger && f.knob.is_some() {
					parts.push("a dial: set on the instrument".into());
				}
				return parts.join(" · ");
			}
			if id >= 0 {
				return format!("No settings function · key {id}");
			}
			// a control button: what it does with Settings held, in the board's words (StcG)
			return ctl.key_layout().and_then(|l| l.face.control(hc).map(with_settings_text)).unwrap_or_default();
		}
		if !ctl.connected() {
			return String::new();
		}
		if id >= 0 {
			let live = ctl.live();
			let Some(layout) = ctl.key_layout() else { return String::new() };
			let Some(n) = layout.note_name(id, live.transpose, live.transpose_fifths) else { return String::new() };
			let f = if tab == AppTab::Setup { ctl.key_param(id).map(|p| p.value) } else { None };
			let names = ctl.st().names;
			let pitchy = names == Names::Pitch || names == Names::Cents || ctl.non_twelve();
			let mut parts = vec![n.full.clone()];
			if pitchy && let Some(q) = ctl.qt_label(id) {
				parts.push(format!("{} ¢ vs 12-TET", cents_text(q.cents_from12, 1)));
				if q.nearest() != 0 || q.frac().abs() >= QT_DRAW_THRESHOLD {
					let frac =
						if q.frac().abs() >= QT_DRAW_THRESHOLD { format!(" {} ¢", cents_text(q.frac_cents(), 0)) } else { String::new() };
					parts.push(format!("nearest quarter tone {} {}{frac}", q.letter, q.accidental_name()));
				}
				if q.respelled {
					parts.push("respelled".into());
				}
			}
			let i = id as usize;
			parts.push(format!("key {id}"));
			parts.push(format!("pressure {:.3}", live.raw.get(i).copied().unwrap_or(0.0)));
			parts.push(format!("velocity {:.2}", live.vpres.get(i).copied().unwrap_or(0.0)));
			parts.push(format!("tilt {:.2} {:.2}", live.x.get(i).copied().unwrap_or(0.0), live.y.get(i).copied().unwrap_or(0.0)));
			if let Some(f) = f {
				parts.push(format!("×{f:.2}"));
			}
			return parts.join(" · ");
		}
		if hc >= 0 {
			let live = ctl.live();
			let Some(name) = ctl.key_layout().and_then(|l| l.face.control(hc).map(|b| b.words.name.clone())) else { return String::new() };
			let pressed = live.controls.get(hc as usize).is_some_and(|&c| c == 1);
			return format!("{name} · {}", if pressed { "pressed" } else { "released" });
		}
		String::new()
	}

	pub fn hover_readout(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div()
			.id("hover-readout")
			.min_w_0()
			.child(text(div(), theme::SMALL, theme::TEXT2).truncate().child(self.hover_readout_text()))
			.into_any_element()
	}

	/// Setup, settings keys mode: the how-to (two lines and More), the selected or hovered key's
	/// function, and for voice keys the engine's presets.
	pub fn settings_info(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let id = if self.play.hover >= 0 { self.play.hover } else { ctl.st().settings_selected };
		let more = self.play.settings_more;
		let mut col = div()
			.id("settings-panel")
			.flex()
			.flex_col()
			.child(micro("Settings mode", theme::TEXT3))
			.child(div().h(px(theme::S)))
			.child(text(div(), theme::BODY, theme::TEXT2).child(HOW_TO_SETTINGS[0]))
			.child(div().h(px(theme::XS)))
			.child(text(div(), theme::BODY, theme::TEXT2).child(HOW_TO_SETTINGS[1]))
			.child(div().flex().child(self.btn(
				"settings-more",
				if more { "Less" } else { "More ▸" },
				None,
				BtnKind::Ghost,
				false,
				"",
				act(|s, _, cx| {
					s.play.settings_more = !s.play.settings_more;
					cx.notify();
				}),
				window,
				cx,
			)));
		if more {
			for t in HOW_TO_SETTINGS.iter().skip(2) {
				col = col.child(text(div(), theme::BODY, theme::TEXT2).pb(px(theme::XS)).child(t.to_string()));
			}
			col = col.child(text(div(), theme::SMALL, theme::TEXT3).child(
				"Keys marked ? depend on the board’s stored settings. Click a voice key to switch voice; click it again for its next preset.",
			));
			col = col.child(div().h(px(theme::S)));
			// the octave buttons with Settings held, as the board does them (StcG)
			let mut lines: Vec<String> = Vec::new();
			if let Some(l) = ctl.key_layout() {
				let face = &l.face;
				lines.extend(
					face.controls
						.iter()
						.filter(|b| matches!(b.function, ControlFunction::OctaveUp | ControlFunction::OctaveDown))
						.map(with_settings_text),
				);
				let both = &face.both;
				lines.push(format!("{} with Settings: {} (without Settings: {}).", both.name, both.with_settings, both.alone));
			}
			for t in lines {
				col = col.child(text(div(), theme::SMALL, theme::TEXT2).pb(px(theme::XS)).child(t.to_string()));
			}
		}
		col = col.child(div().h(px(theme::L)));
		let (f, slot, selected) = {
			let st = ctl.st();
			(
				if id >= 0 { st.settings_layout.get(id).cloned() } else { None },
				if id >= 0 { st.voice_keys.get(id).cloned() } else { None },
				st.settings_selected,
			)
		};
		if let Some(slot) = slot {
			col = col.child(self.voice_key_editor(&slot, id == selected, window, cx));
			return col.into_any_element();
		}
		let Some(f) = f else {
			let t = if id >= 0 { format!("Key {id} has no settings function.") } else { "Point at a key, or click one.".into() };
			return col.child(text(div(), theme::BODY, theme::TEXT2).child(t)).into_any_element();
		};
		col = col
			.child(text(div(), theme::TITLE, if f.danger { theme::ERROR } else { theme::TEXT1 }).child(format!(
				"{}{}",
				f.title,
				if f.uncertain { " (?)" } else { "" }
			)))
			.child(div().h(px(theme::XS)));
		for line in f.describe(id).into_iter().skip(1) {
			col = col.child(text(div(), theme::BODY, theme::TEXT2).child(line));
		}
		let acts = f.engine.is_some() || f.switchable;
		if acts && !ctl.can_send() {
			col = col.child(text(div(), theme::BODY, theme::TEXT3).id("settings-send-hint").pt(px(theme::XS)).child(ctl.send_hint()));
		} else if acts && let Some(caps) = ctl.caps().filter(|c| c.tag.is_some()) {
			col = col.child(text(div(), theme::SMALL, theme::DEMO).pt(px(theme::XS)).child(format!("Acts on {}.", caps.name)));
		}
		if let Some(engine) = &f.engine {
			let voices = ctl.settings_voices();
			if let Some(v) = voices.get(engine) {
				col = col.child(div().h(px(theme::M)));
				if v.count == 0 {
					col = col.child(text(div(), theme::BODY, theme::TEXT3).child("Not in this firmware."));
				}
				let current = ctl.st().current;
				for p in &v.list {
					let index = p.index;
					let on = act(move |s, _, cx| {
						if s.ctl.can_send() {
							s.run(move |c| async move { c.select_voice(index).await });
						} else {
							s.ctl.toast(s.ctl.send_hint(), "warn");
						}
						cx.notify();
					});
					col = col.child(self.line_row(
						&format!("settings-preset-{index}"),
						p.preset.as_deref().unwrap_or(&p.engine),
						p.index == current,
						theme::engine_color(&p.engine, None),
						on,
						cx,
					));
				}
			}
		}
		col.into_any_element()
	}

	/// A 28 px row with a dot when current (the settings keys' presets, the voice key editor).
	pub fn line_row(
		&mut self,
		id: &str,
		label: &str,
		current: bool,
		dot: u32,
		on: Option<super::Act>,
		cx: &mut Context<Self>,
	) -> Stateful<Div> {
		let sid: SharedString = id.to_string().into();
		let enabled = on.is_some();
		let hover = enabled && self.is_hover(&sid);
		let mut row = div()
			.id(ElementId::Name(sid.clone()))
			.h(px(theme::ROW))
			.px(px(theme::S))
			.flex()
			.items_center()
			.rounded(px(theme::RADIUS_SMALL))
			.when(hover, |el| el.bg(c(theme::BG2)))
			.child(div().w(px(12.0)).flex_none().when(current, |el| el.child(pip(dot, 6.0, false))))
			.child(
				text(div(), theme::BODY.weight(if current { 500 } else { 400 }), if current { theme::TEXT1 } else { theme::TEXT2 })
					.truncate()
					.child(label.to_string()),
			);
		row = self.hoverable(row, &sid, cx);
		if let Some(f) = on {
			let f = Rc::clone(&f);
			row = row.cursor_pointer().on_click(cx.listener(move |s: &mut Screen, _, w, cx| f(s, w, cx)));
		}
		row
	}
}

/// What a control button does with Settings held, in the board's words: "<name> with Settings:
/// <what>", or for the Settings button itself and a button Settings doesn't change "<name>: <what>".
fn with_settings_text(b: &ControlButton) -> String {
	let w = &b.words;
	if b.function == ControlFunction::Settings || w.with_settings == "-" {
		format!("{}: {}", w.name, w.alone)
	} else {
		format!("{} with Settings: {}", w.name, w.with_settings)
	}
}
