//! Virtual's input in the header: "Input: LinnStrument" with a menu of the MIDI inputs the
//! computer has (tick the ones that play the virtual Striso; the on-screen board always plays).
//! The bytes go from the driver straight into the virtual firmware's own USB-MIDI input; this only
//! chooses (MidiInputs).
use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, SharedString, Window, anchored, deferred, div, point, px};
use striso_audio::{MidiInputState, MidiInputStatus};

use super::Screen;
use super::controls::{micro, pip, shadow, tip};
use super::icons::{self, Icon};
use crate::theme::{self, c, text};

const ID: &str = "input-picker";

impl Screen {
	/// The Input face (a dot lit by activity, the inputs that play, a chevron) and its menu.
	pub fn input_picker(&mut self, label: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let m = self.ctl.midi.clone();
		let devices: Vec<MidiInputStatus> = m.as_ref().map(|m| m.devices()).unwrap_or_default();
		let open: Vec<&MidiInputStatus> = devices.iter().filter(|d| d.state == MidiInputState::Open).collect();
		let names =
			if open.is_empty() { "on-screen".to_string() } else { open.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ") };
		let activity = m.as_ref().map_or(0, |m| m.activity());
		let sid: SharedString = ID.into();
		let hover = m.is_some() && self.is_hover(ID);
		let mut face = div()
			.id(ElementId::Name(sid.clone()))
			.occlude()
			.relative()
			.h(px(theme::CONTROL))
			.px(px(theme::XS))
			.flex()
			.flex_none()
			.items_center()
			.rounded(px(theme::RADIUS_SMALL))
			.when(hover, |el| el.bg(c(theme::BG2)))
			.child(pip(if activity > 0 { theme::OK } else { theme::TEXT3 }, 6.0, activity == 0))
			.child(div().w(px(theme::S)))
			.child(
				text(div(), theme::BODY, theme::TEXT2)
					.max_w(px(if label { 200.0 } else { 110.0 }))
					.whitespace_nowrap()
					.truncate()
					.child(if label { format!("Input: {names}") } else { names }),
			)
			.child(div().w(px(theme::XS)))
			.child(icons::icon(Icon::ChevronDown, theme::TEXT3, 14.0));
		face = self.marked(face, ID);
		let Some(m) = m else {
			return tip(face, "MIDI input needs the audio engine (striso_audio); the on-screen board plays.").into_any_element();
		};
		face = self.hoverable(face, &sid, cx);
		face = tip(
			face,
			"What plays the virtual Striso: MIDI and MPE controllers on this computer (a Striso through its USB MIDI port too), and the on-screen board",
		);
		face = face.cursor_pointer().on_click(cx.listener(|s: &mut Screen, _, _, cx| {
			s.toggle_menu(&ID.into());
			cx.notify();
		}));
		if self.menu.as_deref() == Some(ID) {
			let mut col = div()
				.id("input-menu")
				.occlude()
				.min_w(px(240.0))
				.max_w(px(480.0))
				.py(px(theme::XS))
				.rounded(px(theme::RADIUS_POPOVER))
				.bg(c(theme::BG1))
				.shadow(shadow())
				.on_mouse_down_out(cx.listener(|s: &mut Screen, _, _, cx| {
					s.menu = None;
					cx.notify();
				}))
				.child(div().h(px(theme::ROW)).px(px(theme::M)).flex().items_center().child(micro("MIDI inputs", theme::TEXT3)));
			if devices.is_empty() {
				col = col.child(
					div()
						.h(px(theme::ROW))
						.px(px(theme::M))
						.flex()
						.items_center()
						.child(text(div(), theme::BODY, theme::TEXT3).child("No MIDI inputs on this computer")),
				);
			}
			for d in &devices {
				let rid: SharedString = format!("midi-{}", d.id).into();
				let h = self.is_hover(&rid);
				let mut name = d.name.clone();
				if d.chosen && d.state != MidiInputState::Open {
					name = format!("{name} · {}", d.text);
				}
				let mut row = div()
					.id(ElementId::Name(rid.clone()))
					.h(px(theme::ROW))
					.px(px(theme::M))
					.flex()
					.items_center()
					.gap(px(theme::S))
					.cursor_pointer()
					.when(h, |el| el.bg(c(theme::BG2)))
					.child(div().w(px(16.0)).flex_none().when(d.chosen, |el| el.child(icons::icon(Icon::Check, theme::ACCENT, 16.0))))
					.child(
						text(div(), theme::BODY, if d.present { theme::TEXT1 } else { theme::TEXT3 })
							.flex_1()
							.min_w_0()
							.truncate()
							.child(name),
					);
				if d.midi2 {
					row = row.child(div().id(ElementId::Name(format!("midi2-{}", d.id).into())).child(micro("MIDI 2.0", theme::ACCENT)));
				}
				row = self.hoverable(row, &rid, cx);
				row = self.marked(row, &rid);
				let (id, chosen) = (d.id.clone(), d.chosen);
				let mm = m.clone();
				row = row.on_click(cx.listener(move |_: &mut Screen, _, _, cx| {
					mm.select(&id, !chosen);
					cx.notify();
				}));
				col = col.child(row);
			}
			col = col.child(
				div()
					.h(px(theme::ROW))
					.px(px(theme::M))
					.flex()
					.items_center()
					.child(text(div(), theme::SMALL, theme::TEXT3).child("The on-screen board always plays")),
			);
			let midi2 = m.midi2_status();
			if !midi2.is_empty() {
				col = col.child(
					div()
						.min_h(px(theme::ROW))
						.px(px(theme::M))
						.flex()
						.items_center()
						.child(text(div(), theme::SMALL, theme::TEXT3).child(format!("No MIDI 2.0 here: {midi2}"))),
				);
			}
			face = face.child(div().absolute().left_0().top_full().child(
				deferred(anchored().offset(point(px(0.0), px(theme::XS))).snap_to_window_with_margin(px(8.0)).child(col)).priority(2),
			));
		}
		let _ = window;
		face.into_any_element()
	}
}
