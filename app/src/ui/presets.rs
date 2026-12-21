//! The board's sound presets in the Play column (striso-control-firmware doc/presets_console.md):
//! ON THE STRISO, the user's presets for this engine as the board lists them (StcJ), each with
//! Load, Share… and Delete; + Save as… (title and description: the board writes the preset),
//! Install… (or drop .json files on the window). A preset made for another version of the engine
//! loads with the board's report of what it clamped and skipped. The app keeps no preset data of
//! its own.
use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, ExternalPaths, PathPromptOptions, Stateful, Window, div, px};
use striso_proto::presets::{BoardPreset, PRESET_MAX_DESCRIPTION, PRESET_MAX_TITLE};

use super::chrome::Dialog;
use super::controls::{MenuItem, empty_note, micro};
use super::play_tab::ListRow;
use super::{Screen, act};
use crate::controller::AppController;
use crate::theme::{self, alpha, text};

/// A file name from a title: what Windows and macOS take.
pub fn preset_file_name(p: &BoardPreset) -> String {
	let t: String = p.title.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 0x20 { '_' } else { c }).collect();
	let t = t.trim();
	format!("{}.preset.json", if t.is_empty() { format!("preset {}", p.id) } else { t.to_string() })
}

impl Screen {
	/// ON THE STRISO: the user's presets on the board for `engine`, Save as…, Install….
	pub fn board_presets_section(&mut self, engine: &str, dot: u32, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
		let ctl = self.ctl.clone();
		// a board without a store for the user's own presets lists nothing here (its factory presets
		// are the rows above)
		if !ctl.st().board_presets.as_ref().is_some_and(|l| l.store_on) {
			return None;
		}
		let mine = ctl.user_presets_of(engine);
		let open = ctl.open_preset().map(|p| p.id);
		let (busy, opening) = {
			let st = ctl.st();
			(st.preset_busy, st.last_open.as_ref().map(|o| o.preset.id))
		};
		let mut col = div()
			.id("board-presets")
			.flex()
			.flex_col()
			.child(div().h(px(theme::XL)))
			.child(micro("On the Striso", theme::TEXT3))
			.child(div().h(px(theme::XS)));
		if mine.is_empty() {
			col = col.child(empty_note("Presets you save on the Striso appear here.").py(px(theme::XS)));
		}
		for p in mine {
			let id = p.id;
			let tooltip = [Some(p.title.clone()), p.description.clone(), p.version.as_ref().map(|v| format!("saved with {v}"))]
				.into_iter()
				.flatten()
				.collect::<Vec<_>>()
				.join("\n");
			let pp = p.clone();
			let pm = p.clone();
			let row = self.list_row(
				ListRow {
					id: format!("board-preset-{id}"),
					label: if p.title.is_empty() { "(untitled)".into() } else { p.title.clone() },
					tooltip,
					current: open == Some(id),
					pending: busy && opening == Some(id),
					dot: Some(theme::opaque(dot)),
					on: act(move |s, _, cx| {
						let p = pp.clone();
						s.run(move |c| async move {
							c.open_board_preset(&p).await;
						});
						cx.notify();
					}),
					menu: Some(Rc::new(move |s: &Screen| s.board_preset_menu(&pm))),
					..Default::default()
				},
				window,
				cx,
			);
			col = col.child(row);
		}
		let save = self.list_row(
			ListRow {
				id: "preset-save-as".into(),
				label: "+ Save as…".into(),
				ghost: true,
				tooltip: "Save the sound as it is now on the Striso, with a title and a description".into(),
				on: act(|s, w, cx| s.save_board_preset_as(w, cx)),
				..Default::default()
			},
			window,
			cx,
		);
		let install = self.list_row(
			ListRow {
				id: "preset-install".into(),
				label: "Install…".into(),
				ghost: true,
				tooltip: "Install preset files (.json) on the Striso; or drop them on the window".into(),
				on: act(|s, _, cx| s.install_preset_files(cx)),
				..Default::default()
			},
			window,
			cx,
		);
		Some(col.child(save).child(install).into_any_element())
	}

	/// Load, Share…, Delete for one of the board's presets (a factory one: Load alone; the board
	/// has no text for it).
	pub fn board_preset_menu(&self, p: &BoardPreset) -> Vec<MenuItem> {
		let (a, b, d) = (p.clone(), p.clone(), p.clone());
		let mut items = vec![MenuItem::item(
			"Load",
			act(move |s, _, cx| {
				let p = a.clone();
				s.run(move |c| async move {
					c.open_board_preset(&p).await;
				});
				cx.notify();
			}),
		)];
		if !p.factory() {
			items.push(MenuItem::item("Share…", act(move |s, _, cx| s.share_preset_file(&b, cx))));
			let mut del = MenuItem::item("Delete", act(move |s, _, _| s.confirm_delete_preset(&d)));
			del.trailing = String::new();
			items.push(del.key("preset-menu-delete"));
		}
		items
	}

	/// Share…: the preset's file, where the user saves it.
	pub fn share_preset_file(&mut self, p: &BoardPreset, cx: &mut Context<Self>) {
		let dir = dirs_documents();
		let rx = cx.prompt_for_new_path(&dir, Some(&preset_file_name(p)));
		let ctl = self.ctl.clone();
		let p = p.clone();
		cx.spawn(async move |_, _| {
			if let Ok(Ok(Some(path))) = rx.await {
				let c = ctl.clone();
				ctl.rt
					.spawn(async move {
						let _ = c_share(&c, &p, path).await;
					})
					.detach();
			}
		})
		.detach();
	}

	/// Install…: preset files picked, each installed on the Striso.
	pub fn install_preset_files(&mut self, cx: &mut Context<Self>) {
		let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Install".into()) });
		let ctl = self.ctl.clone();
		cx.spawn(async move |_, _| {
			if let Ok(Ok(Some(paths))) = rx.await {
				install_all(ctl, paths);
			}
		})
		.detach();
	}

	pub fn confirm_delete_preset(&mut self, p: &BoardPreset) {
		let pd = p.clone();
		self.open_dialog(Dialog {
			id: "preset-delete".into(),
			title: format!("Delete \"{}\" from the Striso?", p.title),
			body: Rc::new(|_, _, _| {
				text(div(), theme::BODY, theme::TEXT2).child("It is gone from the board. Share it first to keep a copy.").into_any_element()
			}),
			actions: vec![
				(
					"Cancel".into(),
					false,
					act(|s, _, cx| {
						s.close_dialog();
						cx.notify();
					}),
				),
				(
					"Delete".into(),
					true,
					act(move |s, _, cx| {
						s.close_dialog();
						let p = pd.clone();
						s.run(move |c| async move {
							c.delete_board_preset(&p).await;
						});
						cx.notify();
					}),
				),
			],
			width: 420.0,
			on_close: act(|s, _, cx| {
				s.close_dialog();
				cx.notify();
			}),
		});
	}

	/// Save as…: a title and a description; the board saves the current voice as a preset.
	pub fn save_board_preset_as(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
		let voice = self.ctl.st().voice_name.clone();
		if !self.ctl.connected() || voice.is_empty() {
			self.ctl.toast("Connect first: a preset is saved on the board", "warn");
			return;
		}
		self.drop_field("preset-title");
		self.drop_field("preset-description");
		let initial = voice.rsplit(':').next().unwrap_or("").to_string();
		let weak = cx.entity().downgrade();
		let w2 = weak.clone();
		self.text_field(
			"preset-title",
			&initial,
			"Title",
			move |mut t| {
				t.max_len = Some(PRESET_MAX_TITLE);
				t.on_change(move |_, _, cx| {
					let _ = weak.update(cx, |_, cx| cx.notify());
				})
			},
			cx,
		);
		self.text_field(
			"preset-description",
			"",
			"Description (optional)",
			move |mut t| {
				t.max_len = Some(PRESET_MAX_DESCRIPTION);
				t.on_change(move |_, _, cx| {
					let _ = w2.update(cx, |_, cx| cx.notify());
				})
			},
			cx,
		);
		let save: super::Act = Rc::new(|s, _, cx| {
			let (t, d) = (s.field_text("preset-title", cx), s.field_text("preset-description", cx));
			if AppController::preset_fields_problem(&t, &d).is_some() {
				return;
			}
			s.close_dialog();
			s.run(move |c| async move {
				c.save_preset_as(&t, &d).await;
			});
			cx.notify();
		});
		self.open_dialog(Dialog {
			id: "preset-save-as".into(),
			title: "Save as a preset on the Striso".into(),
			body: Rc::new(|s, _, cx| {
				let title = s.text_field("preset-title", "", "Title", |t| t, cx);
				let desc = s.text_field("preset-description", "", "Description (optional)", |t| t, cx);
				let (t, d) = (title.read(cx).content.clone(), desc.read(cx).content.clone());
				let mut col = div()
					.flex()
					.flex_col()
					.child(div().id("preset-title").child(title))
					.child(div().h(px(theme::S)))
					.child(div().id("preset-description").child(desc));
				if let Some(problem) = AppController::preset_fields_problem(&t, &d) {
					col = col.child(text(div(), theme::SMALL, theme::ERROR).id("preset-problem").mt(px(theme::S)).child(problem));
				}
				col.into_any_element()
			}),
			actions: vec![
				(
					"Cancel".into(),
					false,
					act(|s, _, cx| {
						s.close_dialog();
						cx.notify();
					}),
				),
				("Save".into(), true, Some(save)),
			],
			width: 460.0,
			on_close: act(|s, _, cx| {
				s.close_dialog();
				cx.notify();
			}),
		});
		cx.notify();
	}

	/// Preset files dropped on the window are installed on the Striso: `root` takes the drop and
	/// shows the drop note while files are over it.
	pub fn preset_drop_target(&mut self, root: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
		root.drag_over::<ExternalPaths>(|style, _, _, _| style.bg(alpha(theme::BG0, 0.72))).on_drop(cx.listener(
			|s: &mut Screen, paths: &ExternalPaths, _, cx| {
				let files: Vec<PathBuf> =
					paths.paths().iter().filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"))).cloned().collect();
				if files.is_empty() {
					s.ctl.toast("Drop preset files (.json) to install them on the Striso", "warn");
				} else {
					install_all(s.ctl.clone(), files);
				}
				cx.notify();
			},
		))
	}
}

async fn c_share(ctl: &AppController, p: &BoardPreset, path: PathBuf) -> bool {
	ctl.share_preset(p, &path).await
}

fn install_all(ctl: std::rc::Rc<AppController>, paths: Vec<PathBuf>) {
	let c = ctl.clone();
	ctl.rt
		.spawn(async move {
			for f in paths {
				if f.exists() {
					c.install_preset_file(&f).await;
				}
			}
		})
		.detach();
}

/// The user's documents folder (where Share… starts), else the home folder.
fn dirs_documents() -> PathBuf {
	let home =
		std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
	let docs = home.join("Documents");
	if docs.is_dir() { docs } else { home }
}
