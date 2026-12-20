//! The voice keys (Stca, StcA; the firmware's src/synth/voice_keys.hpp): which engine is on which of
//! the instrument's voice keys. The board decides and reports; this shows it and asks it.
//!   - the voice key editor: Setup, Settings keys, a selected voice key: its engine and preset,
//!     put back to the factory engine, or none;
//!   - "Put on key…": an engine's right click in Play: the voice keys, free ones first.
use gpui::prelude::*;
use gpui::{AnyElement, Context, Pixels, Point, Window, anchored, deferred, div, px};
use striso_proto::voice_keys::{VOICE_KEY_CLEAR, VOICE_KEY_FACTORY, VoiceKeySlot, VoiceKeyState, VoiceKeys};

use super::controls::{BtnKind, MenuItem, micro, shadow};
use super::{Screen, act};
use crate::controller::{AppController, engine_info};
use crate::theme::{self, c, text};

/// The label an engine goes by in the app.
fn label(engine: &str) -> String {
	engine_info(engine, 0).label
}

/// One line about what a voice key does now.
pub fn voice_key_status(s: &VoiceKeySlot) -> String {
	let e = || label(s.engine.as_deref().unwrap_or(""));
	match s.state {
		VoiceKeyState::Ok => format!("Plays {}{}.", e(), s.preset.as_ref().map_or(String::new(), |p| format!(", from {p}"))),
		VoiceKeyState::Preset => format!("{} has no preset {}: the key starts on its first.", e(), s.preset.clone().unwrap_or_default()),
		VoiceKeyState::Missing => format!("{} isn’t loaded. The key stays dark until it is.", e()),
		// a factory key whose engine module isn't installed: the board names the engine, plays none
		_ if s.engine.is_some() => format!("{} isn’t installed on the Striso. The key stays dark until it is.", e()),
		_ => "No voice on this key.".into(),
	}
}

/// The engine to put on a key from the engine row: the voice it plays now if it is the current
/// engine, else its first.
pub fn entry_for(ctl: &AppController, engine: &str) -> Option<i32> {
	let st = ctl.st();
	st.voices
		.iter()
		.find(|v| v.index == st.current && v.engine == engine)
		.or_else(|| st.voices.iter().find(|v| v.engine == engine))
		.map(|v| v.index)
}

/// The voice keys in the order "Put on key…" offers them: free keys, keys whose engine isn't
/// loaded or installed (dark), then the others; in key order within each.
pub fn keys_to_offer(vk: &VoiceKeys) -> Vec<VoiceKeySlot> {
	let rank = |s: &VoiceKeySlot| {
		if s.empty() && s.engine.is_none() {
			0
		} else if !s.plays() {
			1
		} else {
			2
		}
	};
	let mut v = vk.slots.clone();
	v.sort_by_key(|s| (rank(s), s.key));
	v
}

impl Screen {
	/// "Put on key…" for an engine at a point of the window (an engine's right click).
	pub fn show_put_on_key(&mut self, engine: &str, at: Point<Pixels>) {
		if self.ctl.st().voice_keys.slots.is_empty() {
			self.ctl.toast("This firmware has no voice keys to put an engine on", "warn");
			return;
		}
		if entry_for(&self.ctl, engine).is_none() {
			return;
		}
		self.menu = None;
		self.play.put_on_key = Some((engine.to_string(), at));
	}

	/// The open "Put on key…" menu, at the point it was asked for.
	pub fn put_on_key_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
		let (engine, at) = self.play.put_on_key.clone()?;
		let entry = entry_for(&self.ctl, &engine)?;
		let slots = keys_to_offer(&self.ctl.st().voice_keys);
		let mut items = vec![MenuItem::heading(format!("Put {} on key", label(&engine)))];
		for s in slots {
			let key = s.key;
			let what = if s.empty() {
				"free".to_string()
			} else if s.engine.as_deref() == Some(engine.as_str()) {
				"already there".to_string()
			} else if s.missing() {
				format!("{} (not loaded)", s.engine.clone().unwrap_or_default())
			} else {
				format!("in place of {}", label(s.engine.as_deref().unwrap_or("")))
			};
			let on = if s.engine.as_deref() == Some(engine.as_str()) {
				None
			} else {
				act(move |s, _, cx| {
					s.play.put_on_key = None;
					s.run(move |c| async move {
						c.put_on_key(key, entry).await;
					});
					cx.notify();
				})
			};
			items.push(MenuItem::item(format!("{key}    {what}"), on).key(format!("put-on-{key}")));
		}
		let mut list = div()
			.id("put-on-key")
			.occlude()
			.min_w(px(240.0))
			.max_w(px(320.0))
			.py(px(theme::XS))
			.rounded(px(theme::RADIUS_POPOVER))
			.bg(c(theme::BG1))
			.shadow(shadow())
			.on_mouse_down_out(cx.listener(|s: &mut Screen, _, _, cx| {
				s.play.put_on_key = None;
				cx.notify();
			}));
		let _ = window;
		for (n, it) in items.into_iter().enumerate() {
			list = list.child(self.menu_item_row(n, it, cx));
		}
		Some(deferred(anchored().position(at).snap_to_window_with_margin(px(8.0)).child(list)).priority(3).into_any_element())
	}

	/// Setup, Settings keys: a voice key, what is on it, and (when it is the selected key) the
	/// engines and presets to put there.
	pub fn voice_key_editor(&mut self, s: &VoiceKeySlot, editable: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let ctl = self.ctl.clone();
		let (engines, presets, title, saved) = {
			let st = ctl.st();
			let mut engines: Vec<String> = Vec::new();
			for v in &st.voices {
				if !engines.contains(&v.engine) {
					engines.push(v.engine.clone());
				}
			}
			let presets: Vec<_> = match &s.engine {
				Some(e) => st.voices.iter().filter(|v| &v.engine == e).cloned().collect(),
				None => Vec::new(),
			};
			let title = st.settings_layout.get(s.key).map_or(format!("Key {} · Voice", s.key), |f| f.title.clone());
			(engines, presets, title, st.voice_keys.saved())
		};
		let put = editable && ctl.can_send();
		let key = s.key;
		let mut col = div()
			.id(gpui::ElementId::Name(format!("voice-key-{key}").into()))
			.flex()
			.flex_col()
			.child(text(div(), theme::TITLE, theme::TEXT1).child(title))
			.child(div().h(px(theme::XS)))
			.child(
				text(div(), theme::BODY, if s.plays() { theme::TEXT2 } else { theme::TEXT3 })
					.id("voice-key-status")
					.child(voice_key_status(s)),
			);
		if !editable {
			return col.into_any_element();
		}
		col = col.child(div().h(px(theme::M))).child(micro("Engine", theme::TEXT3)).child(div().h(px(theme::XS)));
		for e in &engines {
			let entry = entry_for(&ctl, e);
			let on = if put && s.engine.as_deref() != Some(e.as_str()) {
				entry.and_then(|entry| {
					act(move |s, _, cx| {
						s.run(move |c| async move {
							c.put_on_key(key, entry).await;
						});
						cx.notify();
					})
				})
			} else {
				None
			};
			let row = self.line_row(
				&format!("voice-key-engine-{e}"),
				&label(e),
				s.engine.as_deref() == Some(e.as_str()),
				theme::engine_color(e, None),
				on,
				cx,
			);
			col = col.child(row);
		}
		if presets.len() > 1 {
			col = col.child(div().h(px(theme::M))).child(micro("Starts on", theme::TEXT3)).child(div().h(px(theme::XS)));
			for v in &presets {
				let index = v.index;
				let current = match &s.preset {
					Some(p) => v.preset.as_deref() == Some(p.as_str()),
					None => Some(v.index) == s.first,
				};
				// the key starts there, and it plays now
				let on = if put {
					act(move |s, _, cx| {
						s.run(move |c| async move {
							if c.put_on_key(key, index).await {
								c.select_voice(index).await;
							}
						});
						cx.notify();
					})
				} else {
					None
				};
				let row = self.line_row(
					&format!("voice-key-preset-{index}"),
					v.preset.as_deref().unwrap_or(&v.engine),
					current,
					theme::engine_color(&v.engine, None),
					on,
					cx,
				);
				col = col.child(row);
			}
		}
		let mut buttons = div().flex().flex_wrap().gap(px(theme::S)).mt(px(theme::S));
		if !s.is_factory()
			&& let Some(fac) = s.factory.clone()
		{
			let on = if put {
				act(move |s, _, cx| {
					s.run(move |c| async move {
						c.put_on_key(key, VOICE_KEY_FACTORY).await;
					});
					cx.notify();
				})
			} else {
				None
			};
			let tooltip = format!("Put {} back on key {key}, as the Striso comes", label(&fac));
			buttons = buttons.child(self.btn(
				"voice-key-factory",
				&format!("↺ {}", label(&fac)),
				None,
				BtnKind::Ghost,
				false,
				&tooltip,
				on,
				window,
				cx,
			));
		}
		if !s.empty() {
			let on = if put {
				act(move |s, _, cx| {
					s.run(move |c| async move {
						c.put_on_key(key, VOICE_KEY_CLEAR).await;
					});
					cx.notify();
				})
			} else {
				None
			};
			buttons = buttons.child(self.btn(
				"voice-key-clear",
				"No voice",
				None,
				BtnKind::Ghost,
				false,
				&format!("Nothing on key {key}"),
				on,
				window,
				cx,
			));
		}
		col = col.child(buttons);
		if !saved {
			col = col.child(text(div(), theme::SMALL, theme::TEXT3).id("voice-key-unsaved").child("Live now. Save to Striso to keep it."));
		}
		col.into_any_element()
	}
}
