//! The firmware builds Virtual can run, as sounds to try (docs/flows.md 5): the build chooser that a
//! click on Virtual opens (titles and descriptions, the commit each reports, "on your Striso", the
//! ones that cannot load greyed with the reason; Install a build or an engine…, Open the firmware
//! folder; the engines themselves are in the board's slots, Setup), and the fixes a problem offers
//! (docs/flows.md 7), run from the banner and the start screen.
use gpui::prelude::*;
use gpui::{AnyElement, ClipboardItem, Context, ElementId, PathPromptOptions, SharedString, Window, anchored, deferred, div, point, px};

use super::Screen;
use super::controls::{micro, pip, shadow};
use crate::controller::Fix;
use crate::session::Mode;
use crate::theme::{self, c, text};

/// The Microsoft C++ runtime (Get the runtime)
pub const VC_RUNTIME_URL: &str = "https://aka.ms/vs/17/release/vc_redist.x64.exe";

impl Screen {
	/// The Virtual control's label while it plays: "Virtual · Sax v1 ▾" (a long folder name cut;
	/// `compact`, a narrow window: "Virtual ▾", the title in the tooltip and the status).
	pub fn virtual_label(&self, compact: bool) -> String {
		if self.ctl.playing() != Some(Mode::Virtual) || compact {
			return "Virtual ▾".into();
		}
		let mut t = self.ctl.virtual_rt.build_title().unwrap_or_else(|| "…".into());
		if t.chars().count() > 30 {
			t = t.chars().take(29).collect::<String>() + "…";
		}
		format!("Virtual · {t} ▾")
	}

	/// Opens the build chooser under the element `anchor` (its id), or closes it when it is open
	/// there. Nothing while saving.
	pub fn open_build_chooser(&mut self, anchor: &str) {
		if self.ctl.st().saving {
			return;
		}
		self.toggle_menu(&SharedString::from(anchor.to_string()));
		if self.menu.as_deref() == Some(anchor) {
			// what is in the firmware folder now (a build put there by hand too)
			self.ctl.refresh_library_soon();
		}
	}

	/// The build chooser (the anchor draws it as its child while it is the open menu): every build
	/// by its title and description, the one playing marked, the one on the Striso marked, the ones
	/// that cannot load greyed with why; Install a build or an engine… and Open the firmware folder
	/// at the bottom. A click outside or Esc leaves things as they are; choosing plays.
	pub fn build_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let list = self.ctl.build_list();
		let virtual_plays = self.ctl.playing() == Some(Mode::Virtual);
		let has_folder = self.ctl.firmware_dir.is_some();
		let max_h = (f32::from(window.viewport_size().height) - theme::HEADER - 16.0).clamp(160.0, 640.0);
		let mut col = div()
			.id("build-chooser")
			.occlude()
			.min_w(px(360.0))
			.max_w(px(600.0))
			.max_h(px(max_h))
			.overflow_y_scroll()
			.py(px(theme::XS))
			.rounded(px(theme::RADIUS_POPOVER))
			.bg(c(theme::BG1))
			.shadow(shadow())
			.on_mouse_down_out(cx.listener(|s: &mut Screen, _, _, cx| {
				s.menu = None;
				cx.notify();
			}))
			.child(div().h(px(theme::ROW)).px(px(theme::M)).flex().items_center().child(micro("Virtual · play a build", theme::TEXT3)));
		if list.is_empty() {
			col = col.child(
				div()
					.h(px(theme::ROW))
					.px(px(theme::M))
					.flex()
					.items_center()
					.child(text(div().id("build-none"), theme::BODY, theme::TEXT3).child("No builds in the firmware folder yet")),
			);
		}
		for b in &list {
			let sid: SharedString = format!("build-{}", b.build.name).into();
			let hover = b.loadable() && self.is_hover(&sid);
			let right = b.reason.clone().unwrap_or_else(|| {
				[b.commit.clone(), b.on_striso.then(|| "on your Striso".to_string())].into_iter().flatten().collect::<Vec<_>>().join(" · ")
			});
			let mut name = div().flex_1().min_w_0().flex().flex_col().child(
				text(
					div(),
					if b.current { theme::BODY.weight(500) } else { theme::BODY },
					if b.loadable() { theme::TEXT1 } else { theme::TEXT3 },
				)
				.truncate()
				.child(b.title()),
			);
			if let Some(d) = b.build.description() {
				name = name.child(text(div(), theme::SMALL, theme::TEXT3).truncate().child(d));
			}
			let mut row = div()
				.id(ElementId::Name(sid.clone()))
				.min_h(px(theme::ROW))
				.px(px(theme::M))
				.py(px(theme::XS))
				.flex()
				.items_center()
				.when(hover, |el| el.bg(c(theme::BG2)))
				.child(div().w(px(14.0)).flex_none().when(b.current && virtual_plays, |el| el.child(pip(theme::DEMO, 6.0, false))))
				.child(name)
				.child(div().w(px(theme::L)).flex_none())
				.child(
					text(div(), theme::SMALL, if b.on_striso && b.reason.is_none() { theme::OK } else { theme::TEXT3 })
						.max_w(px(220.0))
						.flex_none()
						.truncate()
						.child(right),
				);
			row = self.hoverable(row, &sid, cx);
			row = self.marked(row, &sid);
			if b.loadable() {
				let path = b.path().clone();
				row = row.cursor_pointer().on_click(cx.listener(move |s: &mut Screen, _, _, cx| {
					s.menu = None;
					let p = path.clone();
					s.run(move |c| async move {
						c.use_build(&p).await;
					});
					cx.notify();
				}));
			}
			col = col.child(row);
		}
		col = col.child(div().my(px(theme::XS)).h(px(1.0)).bg(c(theme::HAIRLINE)));
		for (key, label) in [("build-install", "Install a build or an engine…"), ("build-folder", "Open the firmware folder")] {
			let sid: SharedString = key.into();
			let hover = has_folder && self.is_hover(key);
			let mut row = div()
				.id(ElementId::Name(sid.clone()))
				.h(px(theme::ROW))
				.px(px(theme::M))
				.flex()
				.items_center()
				.when(hover, |el| el.bg(c(theme::BG2)))
				.when(!has_folder, |el| el.opacity(0.35))
				.child(text(div(), theme::BODY, theme::TEXT2).child(label));
			row = self.hoverable(row, &sid, cx);
			row = self.marked(row, key);
			if has_folder {
				row = row.cursor_pointer().on_click(cx.listener(move |s: &mut Screen, _, _, cx| {
					s.menu = None;
					if key == "build-install" {
						s.install_build(cx);
					} else {
						s.open_firmware_folder(cx);
					}
					cx.notify();
				}));
			}
			col = col.child(row);
		}
		div()
			.absolute()
			.left_0()
			.top_full()
			.child(deferred(anchored().offset(point(px(0.0), px(theme::XS))).snap_to_window_with_margin(px(8.0)).child(col)).priority(2))
			.into_any_element()
	}

	/// A file dialog for a release zip (`striso_virtual-<version>-<platform>.zip`), a library, or an
	/// engine (a package, .awvapkg, or a zip of them); a build is installed into the firmware folder
	/// and played, an engine into the engine library and put into a slot of the board that plays.
	pub fn install_build(&mut self, cx: &mut Context<Self>) {
		let rx =
			cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Install".into()) });
		let ctl = self.ctl.clone();
		cx.spawn(async move |_, _| {
			if let Ok(Ok(Some(paths))) = rx.await
				&& let Some(p) = paths.into_iter().next()
			{
				let c = ctl.clone();
				ctl.rt
					.spawn(async move {
						c.install_and_use_firmware(&p).await;
					})
					.detach();
			}
		})
		.detach();
	}

	/// Shows the firmware folder (made when it is not there yet) in the OS's file manager.
	pub fn open_firmware_folder(&mut self, cx: &mut Context<Self>) {
		let Some(dir) = self.ctl.firmware_dir.clone() else { return };
		let _ = std::fs::create_dir_all(&dir);
		open_folder(&dir, cx);
	}

	/// Runs a fix: the controller's own, or the ones that need a dialog, a menu or the OS (from the
	/// button `anchor`: the build chooser opens under it).
	pub fn run_fix(&mut self, f: Fix, anchor: &str, _window: &mut Window, cx: &mut Context<Self>) {
		match f {
			Fix::InstallBuild => self.install_build(cx),
			Fix::OpenFolder => self.open_firmware_folder(cx),
			Fix::CopyVersion => {
				let v = self.ctl.st().striso_version.clone();
				let Some(v) = v else { return };
				let mut lines = vec![v.line.clone()];
				lines.extend(v.extra.iter().cloned());
				cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
				self.ctl.toast("Copied to the clipboard", "");
			}
			Fix::GetRuntime => cx.open_url(VC_RUNTIME_URL),
			// the one place a build is chosen
			Fix::PickBuild | Fix::PlayVirtual => self.open_build_chooser(anchor),
			_ => self.run(move |c| async move { c.fix(f).await }),
		}
	}
}

/// A folder in the OS's file manager (explorer, Finder, the desktop's).
pub fn open_folder(dir: &std::path::Path, cx: &mut gpui::App) {
	if cfg!(windows) {
		let _ = std::process::Command::new("explorer").arg(dir).spawn();
	} else {
		cx.open_with_system(dir);
	}
}
