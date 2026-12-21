//! The engine slots of the board that plays, the Striso's or Virtual's (the firmware's
//! doc/engines.md, "Engine modules"): what its firmware lists in each slot (Stco), the engine library's
//! packages to put on it (Stci, with the firmware's progress), an erase per slot (Stcz) and Add an
//! engine… for a package from elsewhere. Everything shown is what the firmware said.
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, ElementId, PathPromptOptions, Window, div, px};
use striso_proto::modules::{INSTALL_RISK, InstallStep, ModuleSlot, SlotState};

use super::chrome::Dialog;
use super::controls::{BtnKind, micro, tip};
use super::icons::Icon;
use super::{Act, Screen};
use crate::engine_library::{EnginePackage, PACKAGE_EXT};
use crate::theme::{self, c, text};

/// `s` with its first letter upper case ("the Striso" -> "The Striso")
fn cap(s: &str) -> String {
	let mut cs = s.chars();
	cs.next().map(|f| f.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default()
}

impl Screen {
	pub fn engine_slots(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let (slots, note, upload, saving) = {
			let st = ctl.st();
			(st.module_slots.clone(), st.module_note.clone(), st.module_upload.clone(), st.saving)
		};
		let target = ctl.slot_target();
		let library = ctl.engine_library();
		let busy = ctl.modules_busy() || saving;
		let connected = ctl.connected();
		let mut col = div()
			.flex()
			.flex_col()
			.items_start()
			.child(micro(&if connected { format!("Engines on {target}") } else { "Engines".into() }, theme::TEXT3))
			.child(div().h(px(theme::XS)));
		if !connected {
			col = col.child(text(div(), theme::BODY, theme::TEXT2).child("Connect the Striso or play Virtual to see its engine slots."));
		} else if let Some(slots) = &slots {
			for s in slots {
				col = col.child(self.slot_row(s, busy, window, cx));
			}
		} else {
			col = col.child(text(div(), theme::BODY, theme::TEXT2).id("slots-none").child("This firmware has no engine slots."));
		}
		if let Some(u) = upload {
			// the bytes the board has; then, every one checked, the slot it erases and writes
			let (f, words) = match u.step {
				InstallStep::Received { bytes, total } => (
					if total > 0 { (bytes as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 },
					format!("Putting {} on {target} · {} of {} KB", u.name, bytes / 1024, total.div_ceil(1024)),
				),
				InstallStep::Writing { slot } => (1.0, format!("Putting {} on {target} · writing slot {slot}", u.name)),
			};
			col = col.child(
				div()
					.pt(px(theme::S))
					.flex()
					.flex_col()
					.child(text(div(), theme::SMALL, theme::TEXT2).id("slots-progress").child(words))
					.child(div().h(px(theme::XS)))
					.child(div().w(px(200.0)).h(px(2.0)).bg(c(theme::BG3)).child(div().w(px(200.0 * f)).h(px(2.0)).bg(c(theme::ACCENT)))),
			);
		}
		if let Some(n) = note {
			col = col.child(
				text(div(), theme::SMALL, if n.error { theme::ERROR } else { theme::TEXT2 })
					.id("slots-note")
					.pt(px(theme::S))
					.child(n.text),
			);
		}
		if slots.is_some() && !library.is_empty() {
			col = col.child(div().h(px(theme::M))).child(micro("Engine library", theme::TEXT3)).child(div().h(px(theme::XS)));
			for p in &library {
				let name = p.name();
				let path = p.path.clone();
				let b = self.btn(
					&format!("put-{name}"),
					&format!("Put on {target}"),
					None,
					BtnKind::Ghost,
					false,
					&format!("Sends the package to {target}; its firmware checks it and keeps it in a free slot"),
					(!busy).then(|| -> Act {
						Rc::new(move |s, w, cx| {
							let path = path.clone();
							s.confirm_install(
								&format!("Put {} on {target}?", EnginePackage::new(&path).name()),
								Rc::new(move |s, _, _| {
									let path = path.clone();
									s.run(move |c| async move {
										c.put_engine(&path, true).await;
									});
								}),
								w,
								cx,
							);
						})
					}),
					window,
					cx,
				);
				col = col.child(
					div()
						.w_full()
						.h(px(theme::ROW))
						.flex()
						.items_center()
						.child(text(div(), theme::BODY, theme::TEXT1).flex_1().min_w_0().truncate().child(name))
						.child(b),
				);
			}
		}
		let no_dir = ctl.engine_dir.is_none();
		let add = self.btn(
			"slots-add",
			"Add an engine…",
			None,
			BtnKind::Ghost,
			false,
			&if no_dir {
				"There is no engine folder in this run".to_string()
			} else {
				format!("An engine package (.{PACKAGE_EXT}), or a zip of them, into the library and onto the board that plays")
			},
			(!busy && !no_dir).then(|| -> Act {
				Rc::new(|s, w, cx| s.confirm_install("Add an engine to the Striso?", Rc::new(|s, _, cx| s.add_engine(cx)), w, cx))
			}),
			window,
			cx,
		);
		col.child(div().h(px(theme::S))).child(add).into_any_element()
	}

	fn add_engine(&mut self, cx: &mut Context<Self>) {
		let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Add".into()) });
		let ctl = self.ctl.clone();
		cx.spawn(async move |_, _| {
			let Ok(Ok(Some(paths))) = rx.await else { return };
			if let Some(p) = paths.first() {
				ctl.install_and_add_engine(p).await;
			}
		})
		.detach();
	}

	fn slot_row(&mut self, s: &ModuleSlot, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let (name, right, colour) = match s.state {
			SlotState::Empty => ("empty".to_string(), String::new(), theme::TEXT3),
			SlotState::Partial => ("an install that did not finish".to_string(), String::new(), theme::TEXT3),
			SlotState::Ok => (
				format!("{} {}", s.id.clone().unwrap_or_default(), s.version.clone().unwrap_or_default()),
				s.bytes.map_or(String::new(), |b| format!("{} KB", (b + 1023) / 1024)),
				theme::TEXT1,
			),
			SlotState::Disabled => (
				s.id.as_ref().map_or("unreadable".to_string(), |id| format!("{id} {}", s.version.clone().unwrap_or_default())),
				format!("disabled: {}", s.reason.clone().unwrap_or_default()),
				theme::TEXT3,
			),
		};
		let mut r = div()
			.w_full()
			.h(px(theme::ROW))
			.flex()
			.items_center()
			.child(text(div(), theme::SMALL, theme::TEXT3).w(px(52.0)).flex_none().child(format!("slot {}", s.slot)))
			.child(
				text(div(), theme::BODY, colour)
					.id(ElementId::Name(format!("slot-{}", s.slot).into()))
					.flex_1()
					.min_w_0()
					.truncate()
					.child(name),
			);
		if !right.is_empty() {
			let col = if s.state == SlotState::Disabled { theme::ERROR } else { theme::TEXT3 };
			r = r.child(tip(
				text(div(), theme::SMALL, col)
					.id(ElementId::Name(format!("slot-{}-right", s.slot).into()))
					.max_w(px(160.0))
					.truncate()
					.child(right.clone()),
				right,
			));
		}
		if s.state != SlotState::Empty {
			let (slot, what) = (s.slot, s.id.clone().unwrap_or_else(|| "what is in it".into()));
			r = r.child(self.icon_btn(
				&format!("erase-{}", s.slot),
				Icon::Delete,
				&format!("Erase slot {}", s.slot),
				false,
				(!busy).then(|| -> Act { Rc::new(move |s, _, _| s.confirm_erase(slot, &what)) }),
				window,
				cx,
			));
		}
		r.into_any_element()
	}

	/// The install policy (striso-proto's modules): before a write to a real board's flash, what it
	/// can lose ([`INSTALL_RISK`]), confirmed; Virtual's slots are a file, so `then` at once.
	fn confirm_install(&mut self, title: &str, then: Act, window: &mut Window, cx: &mut Context<Self>) {
		if !self.ctl.caps().is_some_and(|c| c.usb) {
			return then(self, window, cx);
		}
		self.open_dialog(Dialog {
			id: "dlg-install".into(),
			title: title.to_string(),
			body: Rc::new(|_, _, _| text(div(), theme::BODY, theme::TEXT2).child(INSTALL_RISK).into_any_element()),
			actions: vec![
				("Cancel".into(), false, Some(Rc::new(|s: &mut Screen, _: &mut Window, _: &mut Context<Screen>| s.close_dialog()))),
				(
					"Install".into(),
					true,
					Some(Rc::new(move |s: &mut Screen, w: &mut Window, cx: &mut Context<Screen>| {
						s.close_dialog();
						then(s, w, cx);
					})),
				),
			],
			width: 440.0,
			on_close: None,
		});
	}

	fn confirm_erase(&mut self, slot: i32, what: &str) {
		let target = self.ctl.slot_target();
		let sentence = if self.ctl.caps().is_some_and(|c| c.restarts) {
			format!("{} forgets {what} and starts again without it. The package stays in the engine library.", cap(target))
		} else {
			format!("{} forgets {what}; it is gone once {target} starts again. The package stays in the engine library.", cap(target))
		};
		self.open_dialog(Dialog {
			id: "dlg-erase".into(),
			title: format!("Erase slot {slot}?"),
			body: Rc::new(move |_, _, _| text(div(), theme::BODY, theme::TEXT2).child(sentence.clone()).into_any_element()),
			actions: vec![
				("Cancel".into(), false, Some(Rc::new(|s: &mut Screen, _: &mut Window, _: &mut Context<Screen>| s.close_dialog()))),
				(
					"Erase".into(),
					true,
					Some(Rc::new(move |s: &mut Screen, _: &mut Window, _: &mut Context<Screen>| {
						s.close_dialog();
						s.run(move |c| async move {
							c.erase_slot(slot).await;
						});
					})),
				),
			],
			width: 440.0,
			on_close: None,
		});
	}
}
