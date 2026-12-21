//! The sound: the parameters' edits, the morph pad, your sounds kept on this computer, the key and
//! the labels, the board's tuning, the key equalizer, and Save to Striso.
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use live_core::harmony::{spell_tonic, tpc_name};
use live_core::params::{SOUND_TARGETS, Snapshot, make_preset, morph_values, parse_preset_file, preset_file_name, snapshot};
use live_core::touch::{Measured, Suggestion, median, suggest_factors};
use live_core::tuning_text::{QtLabel, quarter_tone_label};
use serde_json::json;
use striso_proto::protocol::{Cmd, Param, conform_value};
use striso_proto::save_touch::{SaveTouchOptions, save_touch};

use super::*;
use crate::morph_model::{MorphHost, MorphMode, MorphMotion};
use crate::session::resources::Res;
use live_core::tuning_text::{reference_text, tuning_name};

impl AppController {
	// the parameters ---------------------------------------------------------------------------

	/// A parameter by its target and name, as the app holds it now.
	pub fn find_param(&self, t: Target, name: &str) -> Option<Param> {
		self.sound().find_param(t, name).cloned()
	}

	/// The list of a target (0 voice, 1 effect, 2 touch, 3 keys).
	pub fn params(&self, t: Target) -> Vec<Param> {
		self.sound().list(t).to_vec()
	}

	pub fn ab_on(&self) -> bool {
		self.sound().ab_on
	}

	pub fn edited(&self) -> bool {
		self.sound().edited()
	}

	pub fn has_sound(&self) -> bool {
		self.sound().has_sound()
	}

	pub fn can_undo(&self) -> bool {
		self.sound().history.can_undo()
	}

	pub fn can_redo(&self) -> bool {
		self.sound().history.can_redo()
	}

	/// The one place values change: model, board (throttled by the client) and history.
	pub fn set_value(&self, t: Target, name: &str, v: f64, record: bool, send: bool) -> bool {
		self.with_sound(|s| s.set_value(t, name, v, record, send))
	}

	/// A gesture on a parameter: phase "begin" | "change" | "end".
	pub fn on_edit(&self, t: Target, name: &str, v: f64, phase: &str, label: Option<&str>, key: Option<&str>) {
		let now = self.clock_ms();
		self.with_sound(|s| s.on_edit(t, name, v, phase, label, key, now));
	}

	pub fn undo(&self) {
		let now = self.clock_ms();
		self.with_sound(|s| s.undo(now));
	}

	pub fn redo(&self) {
		let now = self.clock_ms();
		self.with_sound(|s| s.redo(now));
	}

	pub fn mutate_scope(&self) -> MutateScope {
		self.sound().mutate_scope
	}

	pub fn mutate_amount(&self) -> f64 {
		self.sound().mutate_amount
	}

	pub fn set_mutate_amount(&self, v: f64) {
		self.with_sound(|s| s.mutate_amount = v);
	}

	pub fn set_mutate_scope(&self, scope: MutateScope) {
		self.with_sound(|s| s.set_mutate_scope(scope));
	}

	pub fn mutate(&self) {
		let now = self.clock_ms();
		self.with_sound(|s| s.mutate(now));
	}

	pub fn reset_all(&self) {
		let now = self.clock_ms();
		self.with_sound(|s| s.reset_all(now));
	}

	pub fn toggle_lock(&self, t: Target, name: &str) {
		self.with_sound(|s| s.toggle_lock(t, name));
	}

	pub fn is_locked(&self, t: Target, name: &str) -> bool {
		self.sound().locks.get(&t).is_some_and(|l| l.contains(name))
	}

	pub fn set_ab(&self, on: bool) {
		let now = self.clock_ms();
		self.with_sound(|s| s.set_ab(on, now));
	}

	pub(super) fn flush_values(&self) {
		self.with_sound(|s| s.flush());
	}

	fn sound_state(&self) -> BTreeMap<Target, Vec<Param>> {
		let s = self.sound();
		SOUND_TARGETS.iter().map(|&t| (t, s.list(t).to_vec())).collect()
	}

	// the morph pad ------------------------------------------------------------------------------

	/// Captures the sound into corner `k`.
	pub fn morph_capture_corner(&self, k: usize) {
		self.morph.borrow_mut().capture(self, k);
		self.morph_pulse.ping();
	}

	pub fn morph_clear(&self, k: usize) {
		self.morph.borrow_mut().clear(self, k);
		self.morph_pulse.ping();
	}

	pub fn morph_drag_start(&self, u: f64, v: f64) {
		self.morph.borrow_mut().drag_start(self, u, v);
		self.morph_pulse.ping();
	}

	pub fn morph_drag_move(&self, u: f64, v: f64) {
		self.morph.borrow_mut().drag_move(u, v);
	}

	pub fn morph_drag_end(&self) {
		self.morph.borrow_mut().drag_end(self);
	}

	pub fn morph_nudge(&self, du: f64, dv: f64) {
		self.morph.borrow_mut().nudge(self, du, dv);
	}

	pub fn morph_go_corner(&self, k: usize) {
		self.morph.borrow_mut().go_corner(self, k);
		self.morph_pulse.ping();
	}

	pub fn morph_set_mode(&self, m: MorphMode) {
		self.morph.borrow_mut().set_mode(m);
		self.morph_pulse.ping();
	}

	pub fn morph_set_include_fx(&self, on: bool) {
		self.morph.borrow_mut().include_fx = on;
		self.morph_fx.set(on);
		self.morph_pulse.ping();
	}

	pub fn morph_set_speed(&self, speed: f64) {
		let mut m = self.morph.borrow_mut();
		m.speed = speed;
		m.dirty = true;
	}

	// your sounds (kept on this computer) ---------------------------------------------------------

	fn save_presets(&self, presets: Vec<Preset>) -> bool {
		let j: Vec<Value> = presets.iter().map(Preset::to_json).collect();
		if !self.store.set("presets", Value::Array(j)) {
			self.toast("Could not save the sounds to disk", "error");
			return false;
		}
		self.st_mut().presets = presets;
		self.notify();
		true
	}

	pub fn save_current(&self, name: &str) {
		let voice = self.st().voice_name.clone();
		if self.client().is_none() || voice.is_empty() {
			self.toast("Connect first: a sound is saved from the board", "warn");
			return;
		}
		let mut name = name.trim().to_string();
		if name.is_empty() {
			let t = chrono::Local::now();
			name = format!("{} {}", voice.split(':').next_back().unwrap_or(""), t.format("%H:%M"));
		}
		let p = match make_preset(&name, &voice, &self.sound_state()) {
			Ok(p) => p,
			Err(e) => {
				self.toast(&format!("Not saved: {e}"), "warn");
				return;
			}
		};
		let name = p.name.clone();
		let mut sounds = self.st().presets.clone();
		let replaced = if let Some(k) = sounds.iter().position(|q| q.name == name) {
			sounds[k] = p;
			true
		} else {
			sounds.insert(0, p);
			false
		};
		if !self.save_presets(sounds) {
			return;
		}
		self.st_mut().last_sound = Some(name.clone());
		self.toast(&if replaced { format!("Replaced \"{name}\"") } else { format!("Saved \"{name}\"") }, "");
	}

	pub async fn recall_preset(&self, pr: &Preset) {
		if self.client().is_none() {
			self.toast("Connect first to recall a sound", "warn");
			return;
		}
		let (v, empty, current) = {
			let st = self.st();
			let v =
				st.voices.iter().find(|x| x.name == pr.voice).or_else(|| st.voices.iter().find(|x| x.engine == pr.engine)).map(|v| v.index);
			(v, st.voices.is_empty(), st.current)
		};
		if v.is_none() && !empty {
			self.toast(&format!("This firmware has no {} voice", pr.engine), "error");
			return;
		}
		if let Some(v) = v
			&& v != current
		{
			self.select_voice(v).await;
		}
		let voice = self.st().voice_name.clone();
		if !voice.is_empty() && voice.split(':').next() != Some(pr.engine.as_str()) {
			self.toast(&format!("\"{}\" is for {}, the board plays {voice}", pr.name, pr.engine), "error");
			return;
		}
		let mut missing = Vec::new();
		self.with_sound(|s| {
			s.history.begin(&format!("Recall {}", pr.name), None);
			for t in SOUND_TARGETS {
				for q in if t == Target::Fx { &pr.fx } else { &pr.params } {
					if s.find_param(t, &q.name).is_some() {
						s.set_value(t, &q.name, q.value, true, true);
					} else {
						missing.push(q.name.clone());
					}
				}
			}
			s.history.commit();
			s.flush();
		});
		self.st_mut().last_sound = Some(pr.name.clone());
		self.notify();
		if missing.is_empty() {
			self.toast(&format!("Recalled \"{}\"", pr.name), "");
		} else {
			let more = if missing.len() > 3 { "…" } else { "" };
			self.toast(
				&format!(
					"Recalled \"{}\"; this firmware lacks {}{more}",
					pr.name,
					missing.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
				),
				"warn",
			);
		}
	}

	pub fn rename_preset(&self, p: &Preset, name: &str) {
		let name = name.trim();
		if name.is_empty() || name == p.name {
			return;
		}
		let renamed = Preset { name: name.to_string(), ..p.clone() };
		if let Err(e) = renamed.check() {
			self.toast(&format!("Not renamed: {e}"), "warn");
			return;
		}
		let mut sounds = self.st().presets.clone();
		sounds.retain(|q| q.name != name || q == p);
		let Some(k) = sounds.iter().position(|q| q == p) else { return };
		sounds[k] = renamed;
		if !self.save_presets(sounds) {
			return;
		}
		if self.st().last_sound.as_deref() == Some(p.name.as_str()) {
			self.st_mut().last_sound = Some(name.to_string());
		}
		self.toast(&format!("Renamed to \"{name}\""), "");
	}

	pub fn export_preset(&self, p: &Preset) -> String {
		p.to_file()
	}

	pub fn delete_preset(&self, p: &Preset) {
		let mut sounds = self.st().presets.clone();
		sounds.retain(|q| q != p);
		if !self.save_presets(sounds) {
			return;
		}
		self.toast(&format!("Deleted \"{}\"", p.name), "");
	}

	/// Every saved sound as its own file (awva reads one preset a file): its file name, its text.
	/// Two that would have the same name are told apart (" 2", " 3", ...).
	pub fn export_presets(&self) -> Vec<(String, String)> {
		let mut out: Vec<(String, String)> = Vec::new();
		for p in &self.st().presets {
			let base = preset_file_name(p);
			let stem = base.trim_end_matches(".json").to_string();
			let name = (1..)
				.map(|n| if n == 1 { base.clone() } else { format!("{stem} {n}.json") })
				.find(|n| !out.iter().any(|(m, _)| m.eq_ignore_ascii_case(n)))
				.expect("a free name");
			out.push((name, p.to_file()));
		}
		out
	}

	/// Preset files (one preset each) into the saved sounds; one of the same title is replaced.
	pub fn import_presets(&self, texts: &[String]) {
		let mut r = (Vec::new(), Vec::new());
		for t in texts {
			match parse_preset_file(t) {
				Ok(p) => r.0.push(p),
				Err(e) => r.1.push(e),
			}
		}
		let (presets, errors) = r;
		let mut sounds = self.st().presets.clone();
		for p in &presets {
			match sounds.iter().position(|q| q.name == p.name) {
				Some(k) => sounds[k] = p.clone(),
				None => sounds.push(p.clone()),
			}
		}
		if !self.save_presets(sounds) {
			return;
		}
		let n = presets.len();
		if let Some(first) = errors.first() {
			self.toast(&format!("Imported {n}, skipped {}: {first}", errors.len()), "warn");
		} else {
			self.toast(&format!("Imported {n} sound{}", if n == 1 { "" } else { "s" }), "");
		}
	}

	// key, scale highlighting and harmony ---------------------------------------------------------

	pub fn set_names(&self, n: Names) {
		self.st_mut().names = n;
		self.store.set("names", n.name());
		self.notify();
		self.schedule_tuning_poll();
	}

	pub fn set_colour(&self, c: KeyColour) {
		self.st_mut().colour = c;
		self.store.set("colour", c.name());
		self.notify();
	}

	pub fn set_pitch_ref(&self, r: PitchRef) {
		self.st_mut().pitch_ref = r;
		self.store.set("pitchRef", r.name());
		self.notify();
	}

	pub fn set_key(&self, root: Option<i32>, scale: Option<&str>) {
		let key = {
			let mut st = self.st_mut();
			if let Some(r) = root {
				st.key_root = r;
			}
			if let Some(s) = scale {
				st.key_scale = s.to_string();
			}
			st.current_key = make_key(st.key_root, &st.key_scale);
			self.store.set("key", json!({"root": st.key_root, "scale": st.key_scale}));
			st.current_key.clone()
		};
		self.harmony.borrow_mut().set_key(key);
		self.notify();
	}

	/// The roots in the picker, around the circle of fifths, spelled for the scale.
	pub fn root_choices(&self) -> Vec<(i32, String)> {
		let scale = self.st().key_scale.clone();
		let spell_as = if scale == "off" { "major".to_string() } else { scale };
		(0..12).map(|k| ((k * 7) % 12, tpc_name(spell_tonic((k * 7) % 12, &spell_as)))).collect()
	}

	pub fn use_suggested_key(&self) {
		let Some(est) = self.harmony().suggestion.clone() else { return };
		self.set_key(Some(est.pc), Some(if est.mode == "major" { "major" } else { "minor" }));
		self.toast(&format!("Key set to {}", est.name), "");
	}

	pub fn clear_progression(&self) {
		self.harmony.borrow_mut().clear_progression();
		self.notify();
	}

	// the board's tuning (StcN): what every key plays --------------------------------------------

	/// Pitch labels want the tuning: N is asked for on connect, after the Settings button is
	/// released, and every 2 s while pitch or cents labels show (a cheap one-line poll).
	fn wants_tuning_poll(&self) -> bool {
		let st = self.st();
		self.client().is_some() && matches!(st.names, Names::Pitch | Names::Cents)
	}

	pub(super) fn schedule_tuning_poll(&self) {
		if !self.wants_tuning_poll() || !self.state().live() {
			self.session.stop_every(Res::TUNING_POLL);
			return;
		}
		if self.session.runs(Res::TUNING_POLL) {
			return;
		}
		let w = self.me.clone();
		self.session.every(
			Res::TUNING_POLL,
			Duration::from_secs(2),
			move || {
				let Some(c) = w.upgrade() else { return };
				if !c.wants_tuning_poll() {
					c.session.stop_every(Res::TUNING_POLL);
					return;
				}
				if c.can_send() && !c.st().saving {
					let c2 = c.clone();
					c.rt.spawn(async move { c2.refresh_tuning().await }).detach();
				}
			},
			"",
		);
	}

	/// Ask the board for its tuning (every firmware the app takes answers StcN: a reply that does not
	/// come is logged, the tuning kept, and the next poll asks again).
	pub async fn refresh_tuning(&self) {
		let Some(c) = self.client() else { return };
		if self.st().tuning_busy {
			return;
		}
		self.st_mut().tuning_busy = true;
		let t = c.get_tuning().await;
		if self.is_client(&c) {
			match t {
				Err(e) => self.log_kind(&format!("tuning (StcN): {e}"), LogKind::Err),
				Ok(t) => {
					let (name, layout_name_was, suggested, names) = {
						let st = self.st();
						let name = tuning_name(&t, &st.settings_layout).name;
						let was = st.tuning.as_ref().map(|w| tuning_name(w, &st.settings_layout).name);
						(name, was, st.tuning_suggested, st.names)
					};
					if layout_name_was.is_none() {
						self.log(&format!("tuning: {name}{}", reference_text(&t).map(|r| format!(", {r}")).unwrap_or_default()));
					}
					let plain = t.is_plain12();
					let reference = reference_text(&t);
					{
						self.st_mut().tuning = Some(t);
					}
					if !plain && !suggested && !matches!(names, Names::Pitch | Names::Cents) {
						self.st_mut().tuning_suggested = true;
						let w = self.me.clone();
						self.toast_action(
							&format!("The Striso plays {name}{}", reference.map(|r| format!(" at {r}")).unwrap_or_default()),
							"Pitch labels",
							Rc::new(move || {
								if let Some(c) = w.upgrade() {
									c.set_names(Names::Pitch);
								}
							}),
						);
					} else if layout_name_was.is_some_and(|w| w != name) {
						self.toast(&format!("Tuning: {name}"), "");
					}
				}
			}
			self.notify();
		}
		self.st_mut().tuning_busy = false;
		self.schedule_tuning_poll();
	}

	/// The tuning's names: from the N reply, else 12-TET (the layout's assumption).
	pub fn tuning_name(&self) -> String {
		let st = self.st();
		st.tuning.as_ref().map(|t| tuning_name(t, &st.settings_layout).name).unwrap_or_else(|| "12-TET".into())
	}

	pub fn tuning_short(&self) -> String {
		let st = self.st();
		st.tuning.as_ref().map(|t| tuning_name(t, &st.settings_layout).short).unwrap_or_else(|| "12TET".into())
	}

	/// The board plays something other than 12-TET (chord names stay spelled, 12-TET by letter).
	pub fn non_twelve(&self) -> bool {
		let st = self.st();
		st.tuning
			.as_ref()
			.is_some_and(|t| t.has_key_offsets() || (t.fifth_cents() - 700.0).abs() >= 0.02 || (t.octave_cents() - 1200.0).abs() >= 0.05)
	}

	/// What a key plays, MIDI-like semitones: the board's word, else 12-TET from the layout.
	pub fn key_pitch(&self, id: i32) -> f64 {
		let live = self.live();
		let Some(l) = live.layout() else { return 0.0 };
		let st = self.st();
		st.tuning
			.as_ref()
			.and_then(|t| t.pitch_of_button(l, id))
			.unwrap_or_else(|| (l.start_note + l.pitch_of(id).unwrap_or(0) + live.transpose) as f64)
	}

	/// The pitch a label is drawn from: the fine tune is taken out (the chip shows it), and with the
	/// root reference the key's root is made exact.
	pub fn label_pitch(&self, id: i32) -> f64 {
		let mut p = self.key_pitch(id) - self.st().tuning.as_ref().map_or(0.0, |t| t.offset);
		if self.st().pitch_ref == PitchRef::Root {
			p -= self.root_shift();
		}
		p
	}

	/// How far the key root's key is from 12-TET (semitones), the shift the root reference removes.
	pub fn root_shift(&self) -> f64 {
		let live = self.live();
		let st = self.st();
		let (Some(t), Some(l)) = (st.tuning.as_ref(), live.layout()) else { return 0.0 };
		let tonic = st.current_key.as_ref().map_or(0, |k| k.tonic); // C when there is no key
		// the key with this spelling nearest the middle of the board
		let mut best: Option<i32> = None;
		for &id in &l.key_ids {
			if l.key_tpc(id, live.transpose_fifths) != Some(tonic) {
				continue;
			}
			let p = l.pitch_of(id).unwrap_or(0).abs();
			if best.is_none_or(|b| p < l.pitch_of(b).unwrap_or(0).abs()) {
				best = Some(id);
			}
		}
		let Some(best) = best else { return 0.0 };
		let Some(p) = t.pitch_of_button(l, best) else { return 0.0 };
		let nominal = (l.start_note + l.pitch_of(best).unwrap_or(0) + live.transpose) as f64;
		p - t.offset - nominal
	}

	/// The quarter-tone label of a key on its spelled letter.
	pub fn qt_label(&self, id: i32) -> Option<QtLabel> {
		let n = {
			let live = self.live();
			live.layout()?.note_name(id, live.transpose, live.transpose_fifths)?
		};
		Some(quarter_tone_label(self.label_pitch(id), &n.letter, Some(n.midi)))
	}

	/// The settings card's tunings as the board lists them (StcX): index and name.
	pub fn board_tunings(&self) -> Vec<(i32, String)> {
		self.st()
			.settings_layout
			.keys
			.values()
			.filter_map(|k| {
				Some((k.tuning()?, k.title.find(": ").map(|i| k.title[i + 2..].to_string()).unwrap_or_else(|| k.title.clone())))
			})
			.collect()
	}

	/// Loads one of the settings card's tunings: its settings key, pressed on the board.
	pub fn load_tuning(&self, n: i32) {
		let key = self.st().settings_layout.keys.iter().find(|(_, k)| k.tuning() == Some(n)).map(|(id, _)| *id);
		if self.can_send()
			&& let Some(key) = key
		{
			let me = self.me();
			self.rt
				.spawn(async move {
					me.press_settings_key(key).await;
				})
				.detach();
		}
	}

	// the key equalizer --------------------------------------------------------------------------

	/// A key's sensitivity factor (target 3), by its button id.
	pub fn key_param(&self, button_id: i32) -> Option<Param> {
		let n = self.live().layout()?.key_number_of(button_id)?;
		let s = self.sound();
		s.list(Target::Keys).iter().find(|p| i32::from(p.index) == n).cloned()
	}

	pub fn last_peak_of(&self, id: i32) -> f64 {
		let live = self.live();
		let i = id as usize;
		let since = self.st().eq_since_t;
		if live.last_peak_t.get(i).is_some_and(|t| *t > since) { live.last_peak.get(i).copied().unwrap_or(0.0) as f64 } else { 0.0 }
	}

	pub fn measured_keys(&self) -> Vec<Measured> {
		let keys: Vec<(i32, i32, String)> = {
			let live = self.live();
			let Some(l) = live.layout() else { return Vec::new() };
			l.keys
				.iter()
				.map(|k| (k.n, k.id, l.note_name(k.id, live.transpose, live.transpose_fifths).map(|n| n.full).unwrap_or_default()))
				.collect()
		};
		let mut out = Vec::new();
		for (n, id, name) in keys {
			let peak = self.last_peak_of(id);
			if peak <= 0.0 {
				continue;
			}
			if let Some(p) = self.key_param(id) {
				out.push(Measured { n, id, peak, factor: p.value, name });
			}
		}
		out
	}

	pub fn compute_eq_median(ms: &[Measured]) -> Option<f64> {
		let ok: Vec<f64> = ms.iter().map(|m| m.peak).filter(|p| (0.03..=1.7).contains(p)).collect();
		if ok.len() >= 2 { median(ok) } else { None }
	}

	fn store_eq(&self) {
		let st = self.st();
		self.store.set("eq", json!({"on": st.eq_on, "follow": st.eq_follow}));
	}

	pub fn set_eq_on(&self, on: bool) {
		self.st_mut().eq_on = on;
		self.store_eq();
		self.notify();
		self.values.ping();
	}

	pub fn set_eq_follow(&self, on: bool) {
		self.st_mut().eq_follow = on;
		self.store_eq();
		self.notify();
	}

	pub fn eq_select(&self, id: i32) {
		let has = self.live().layout().is_some_and(|l| l.get(id).is_some());
		if !has || self.st().eq_selected == id {
			return;
		}
		self.st_mut().eq_selected = id;
		self.values.ping();
	}

	pub fn eq_label(&self, id: i32) -> String {
		let live = self.live();
		let name = live.layout().and_then(|l| l.note_name(id, live.transpose, live.transpose_fifths)).map(|n| n.full).unwrap_or_default();
		format!("Key {name} sensitivity")
	}

	pub fn eq_set_factor(&self, v: f64, phase: &str) {
		let sel = self.st().eq_selected;
		let Some(p) = self.key_param(sel) else { return };
		let label = self.eq_label(sel);
		self.on_edit(Target::Keys, &p.name, (v * 1000.0).round() / 1000.0, phase, Some(&label), Some(&format!("eq:{}", p.index)));
	}

	pub fn eq_step(&self, f: f64) {
		let sel = self.st().eq_selected;
		let Some(p) = self.key_param(sel) else { return };
		let v = (p.value * f * 1000.0).round() / 1000.0;
		let label = self.eq_label(sel);
		self.on_edit(Target::Keys, &p.name, v, "begin", Some(&label), None);
		self.on_edit(Target::Keys, &p.name, v, "end", None, None);
	}

	pub fn eq_reset_key(&self) {
		let sel = self.st().eq_selected;
		let Some(p) = self.key_param(sel) else { return };
		let l = format!("Reset {}", self.eq_label(sel).to_lowercase());
		self.on_edit(Target::Keys, &p.name, 1.0, "begin", Some(&l), None);
		self.on_edit(Target::Keys, &p.name, 1.0, "end", None, None);
	}

	pub fn eq_reset_all(&self) {
		self.with_sound(|s| {
			s.history.begin("Reset all key factors", None);
			let names: Vec<String> = s.list(Target::Keys).iter().map(|p| p.name.clone()).collect();
			for n in names {
				s.set_value(Target::Keys, &n, 1.0, true, true);
			}
			s.history.commit();
			s.flush();
		});
	}

	pub fn eq_clear(&self) {
		let now = self.clock_ms();
		{
			let mut st = self.st_mut();
			st.eq_since_t = now;
			st.eq_meter_reset += 1;
		}
		self.values.ping();
	}

	/// None and a toast when there is nothing to suggest.
	pub fn eq_suggest(&self) -> Option<Suggestion> {
		let r = suggest_factors(&self.measured_keys());
		if r.median.is_none() {
			self.toast(&format!("Press at least 3 keys with the same feel first ({} usable so far)", r.used), "warn");
			return None;
		}
		if r.changes.is_empty() {
			self.toast("The measured keys are already even", "");
			return None;
		}
		Some(r)
	}

	pub fn eq_apply(&self, r: &Suggestion) {
		let changes: Vec<(String, f64)> = r.changes.iter().filter_map(|c| self.key_param(c.key.id).map(|p| (p.name, c.to))).collect();
		let n = self.with_sound(|s| {
			s.history.begin("Suggest key factors", None);
			let mut n = 0;
			for (name, to) in &changes {
				if s.set_value(Target::Keys, name, *to, true, true) {
					n += 1;
				}
			}
			s.history.commit();
			s.flush();
			n
		});
		self.st_mut().eq_since_t = self.clock_ms(); // a fresh round: press the keys again to check
		self.toast(
			&format!("Changed {n} key factor{}. Press the keys again to check; Undo brings them back.", if n == 1 { "" } else { "s" }),
			"",
		);
	}

	// touch panel ----------------------------------------------------------------------------------

	pub const TOUCH_DEFAULTS: [(&'static str, f64); 5] =
		[("pressure", 1.0), ("velocity", 1.0), ("tilt", 1.0), ("bend", 0.5), ("threshold", 0.0)];

	// saving touch settings and key factors to the board ---------------------------------------------

	fn set_save_status(&self, text: &str, cls: &str) {
		self.st_mut().save_status = SaveStatus { text: text.to_string(), cls: cls.to_string() };
		self.notify();
	}

	/// None when a save may start (the UI then asks for confirmation), else why not.
	pub fn can_save(&self) -> Option<&'static str> {
		if !self.can_send() {
			self.toast("Connect the Striso first", "warn");
			return Some("not connected");
		}
		if self.sound().list(Target::Touch).is_empty() && self.sound().list(Target::Keys).is_empty() {
			self.toast("This firmware has no touch settings to save", "warn");
			return Some("no settings");
		}
		None
	}

	/// Save to Striso: the touch settings and key factors into the board's settings (preset 1),
	/// through its bootloader's drive (the Striso's, or the virtual Striso's own), then the restart
	/// and the read-back.
	pub async fn do_save(&self) {
		let (Some(c), Some(b)) = (self.client(), self.session.board()) else { return };
		if !self.state().live() {
			return;
		}
		self.st_mut().saving = true;
		self.notify();
		let kept_here = b.caps().kept_here;
		// the values as the board lists them right now
		self.refresh_params(&[Target::Touch, Target::Keys], false).await;
		// and the voice keys' edits as the board lists them now (Stca)
		if let Ok(vk) = c.get_voice_keys().await {
			self.st_mut().voice_keys = vk;
		}
		let expect: Vec<(Target, Vec<(String, f64)>)> = [Target::Touch, Target::Keys]
			.iter()
			.map(|&t| (t, self.sound().list(t).iter().map(|p| (p.name.clone(), p.value)).collect()))
			.collect();
		// the config to write, as the firmware builds it from what it plays now (Stcc)
		let config = match c.get_config_uf2().await {
			Ok(c) => c,
			Err(e) => {
				self.st_mut().saving = false;
				self.log_kind(&format!("save: {e}"), LogKind::Err);
				self.set_save_status(&format!("Not saved: {e}"), "err");
				return;
			}
		};
		let key_edits: Vec<String> = self.st().voice_keys.edits.iter().map(|e| e.to_string()).collect();
		if !key_edits.is_empty() {
			self.log(&format!("saving voice keys: {}", key_edits.join("; ")));
		}
		self.set_save_status("Putting the Striso into update mode…", "");
		let fake = self.options.fake_save;
		self.log(&format!("saving touch settings{}", fake.map(|f| format!(" (fake save: {f:?})")).unwrap_or_default()));
		if fake.is_none() && !kept_here && self.rt.blocking(|| !striso_proto::save_touch::find_striso_drives(None).is_empty()).await {
			self.st_mut().saving = false;
			self.set_save_status("An update drive is already mounted. Disconnect it before saving.", "err");
			return;
		}
		// the board reboots into its bootloader (a board gone meanwhile: nothing to save to)
		if !self.session.begin_reboot(RebootWhy::Save, fake.is_none().then(Cmd::bootloader)).await {
			self.st_mut().saving = false;
			self.log_kind("save: the board went away before it could be saved to", LogKind::Err);
			self.set_save_status("Not saved: the Striso went away", "err");
			return;
		}
		let mut o = SaveTouchOptions::new(self.backup_dir.to_string_lossy().into_owned());
		let w = self.me.clone();
		o.progress = Some(Box::new(move |t: &str| {
			if let Some(c) = w.upgrade() {
				c.set_save_status(t, "");
			}
		}));
		o.fake = fake;
		if kept_here {
			// asked each time: the drive appears when the board is in its bootloader
			let b = b.clone();
			o.roots = Some(Box::new(move || b.save_roots().unwrap_or_default().iter().map(|p| p.to_string_lossy().into_owned()).collect()));
		}
		let res = save_touch(&self.rt, &config, o).await;
		self.st_mut().saving = false;
		self.log_kind(
			&format!("save: {}: {}", if res.ok { "ok" } else { "failed" }, res.message),
			if res.ok { LogKind::Info } else { LogKind::Err },
		);
		self.set_save_status(if res.ok { "Saved. Reconnecting…" } else { "Saving failed. Reconnecting…" }, if res.ok { "" } else { "err" });
		let back = self.session.come_back().await;
		if kept_here && back {
			self.virtual_rt.keep_flash(None); // its settings, kept on this computer
		}
		if !res.ok {
			let msg = format!(
				"Saving failed: {}{}",
				res.message,
				res.backup_path.as_ref().map(|p| format!(". The previous settings are backed up in {p}.")).unwrap_or_default()
			);
			self.set_save_status(&msg, "err");
			self.show_banner(&msg, false);
			return;
		}
		if !back {
			self.set_save_status("Saved, but the app could not reconnect: click Connect.", "err");
			return;
		}
		self.wait_lists().await;
		let mut diff = Vec::new();
		for (t, list) in &expect {
			for (name, v) in list {
				let p = self.find_param(*t, name);
				if p.is_none_or(|p| (p.value - v).abs() > 2e-3 * v.abs().max(1.0)) {
					diff.push(name.clone());
				}
			}
		}
		if !diff.is_empty() {
			self.set_save_status(
				&format!(
					"Saved, but {} value{} read back differently: {}.",
					diff.len(),
					if diff.len() == 1 { "" } else { "s" },
					diff.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
				),
				"err",
			);
		} else {
			let t = chrono::Local::now();
			self.set_save_status(
				&format!(
					"Saved and read back at {}{}.",
					t.format("%H:%M:%S"),
					res.backup_path.as_ref().map(|p| format!("; the previous settings are in {p}")).unwrap_or_default()
				),
				"ok",
			);
			self.toast("Touch settings saved to the Striso", "");
		}
	}

	/// Waits until the parameter lists of the board that plays are read (after a connect).
	pub async fn wait_lists(&self) {
		let t0 = self.rt.now();
		while self.st().lists_loading && self.rt.now() - t0 < Duration::from_secs(30) {
			self.rt.sleep(Duration::from_millis(20)).await;
		}
	}

	/// After a reconnect: the edits this computer kept for the board's voice, if the board lost them.
	pub(super) fn offer_restore(&self) {
		let Some(Value::Object(all)) = self.store.raw("edits") else { return };
		let voice = self.st().voice_name.clone();
		let Some(Value::Object(mine)) = all.get(&voice) else { return };
		let mut changes: Vec<(Target, String, f64)> = Vec::new();
		for t in SOUND_TARGETS {
			let Some(Value::Object(m)) = mine.get(&t.code().to_string()) else { continue };
			for (name, v) in m {
				let (Some(p), Some(v)) = (self.find_param(t, name), v.as_f64()) else { continue };
				if conform_value(&p, v) != p.value {
					changes.push((t, name.clone(), v));
				}
			}
		}
		if changes.is_empty() {
			return;
		}
		let preset = voice.split(':').next_back().unwrap_or("").to_string();
		let w = self.me.clone();
		self.toast_action(
			&format!("Your edited {preset} is back"),
			"Restore",
			Rc::new(move || {
				let Some(c) = w.upgrade() else { return };
				c.with_sound(|s| {
					s.history.begin(&format!("Restore edited {preset}"), None);
					for (t, n, v) in &changes {
						s.set_value(*t, n, *v, true, true);
					}
					s.history.commit();
					s.flush();
				});
				c.notify();
			}),
		);
	}

	// the edited sound per voice, kept on this computer: the board forgets edits on a restart -------

	pub(super) fn remember_edits_soon(&self) {
		let voice = self.st().voice_name.clone();
		if self.sound().ab_on || voice.is_empty() {
			return;
		}
		let w = self.me.clone();
		let v = voice.clone();
		let t = self.rt.timer(Duration::from_millis(800), move || {
			if let Some(c) = w.upgrade() {
				if let Some((_, t)) = c.edits_timer.borrow_mut().take() {
					t.detach();
				}
				c.remember_edits(&v);
			}
		});
		*self.edits_timer.borrow_mut() = Some((voice, t));
	}

	/// The edits still waiting for their timer, kept now: before the sound they are of is replaced
	/// (another voice, the board gone).
	pub(super) fn remember_edits_now(&self) {
		let Some((voice, t)) = self.edits_timer.borrow_mut().take() else { return };
		drop(t);
		self.remember_edits(&voice);
	}

	fn remember_edits(&self, voice: &str) {
		if self.st().disposed || voice != self.st().voice_name || self.sound().ab_on {
			return;
		}
		let mut all = match self.store.raw("edits") {
			Some(Value::Object(m)) => m,
			_ => serde_json::Map::new(),
		};
		let mut mine = serde_json::Map::new();
		let mut any = false;
		{
			let s = self.sound();
			for t in SOUND_TARGETS {
				let m: serde_json::Map<String, Value> =
					s.list(t).iter().filter(|p| p.value != p.load_value).map(|p| (p.name.clone(), json!(p.value))).collect();
				any |= !m.is_empty();
				mine.insert(t.code().to_string(), Value::Object(m));
			}
		}
		if any {
			all.insert(voice.to_string(), Value::Object(mine));
		} else {
			all.remove(voice);
		}
		self.store.set("edits", Value::Object(all));
	}
}

impl MorphHost for AppController {
	fn morph_capture(&self) -> Option<Snapshot> {
		let voice = self.st().voice_name.clone();
		if self.client().is_none() || voice.is_empty() {
			self.toast("Connect first, then capture the sound you hear.", "warn");
			return None;
		}
		let state = self.sound_state();
		let mut snap = snapshot(&state, &voice);
		let edited = state.values().flatten().any(|p| p.value != p.load_value);
		let last = self.st().last_sound.clone();
		let base = last.clone().unwrap_or_else(|| voice.split(':').next_back().unwrap_or("").to_string());
		snap.label = if edited && last.is_none() { format!("{base}, edited") } else { base };
		self.notify();
		Some(snap)
	}

	fn morph_apply(&self, weights: Option<&[f64]>, corners: Option<&[Option<Snapshot>]>, phase: &str, key: Option<&str>) {
		if phase == "begin" {
			self.with_sound(|s| s.history.begin("Morph", Some(key.unwrap_or("morph"))));
			return;
		}
		if phase == "end" {
			self.with_sound(|s| s.history.commit());
			self.notify();
			return;
		}
		let (Some(weights), Some(corners)) = (weights, corners) else { return };
		let targets: &[Target] = if self.morph.try_borrow().map(|m| m.include_fx).unwrap_or_else(|_| self.morph_fx.get()) {
			&SOUND_TARGETS
		} else {
			&[Target::Voice]
		};
		let record = phase == "change";
		self.with_sound(|s| {
			for &t in targets {
				let moves = morph_values(s.list(t), corners, weights, t);
				for (p, v) in moves {
					s.set_value(t, &p.name, v, record, true);
				}
			}
		});
	}

	fn morph_voice(&self) -> String {
		self.st().voice_name.clone()
	}

	fn morph_motion(&self) -> MorphMotion {
		let m = self.live().motion;
		MorphMotion { ax: m.ax, ay: m.ay, abs: m.abs, fresh: self.clock_ms() - m.t < 1500.0 }
	}

	fn morph_save(&self, voice: &str, state: Value) {
		if voice.is_empty() {
			return;
		}
		let all = {
			let mut st = self.st_mut();
			st.morph_store.insert(voice.to_string(), state);
			st.morph_store.clone()
		};
		self.store.set("morph", Value::Object(all));
		self.notify();
	}

	fn morph_now(&self) -> f64 {
		self.clock_ms()
	}
}
