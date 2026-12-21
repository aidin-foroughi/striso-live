//! What the app asks of the board and shows of it: the voice keys, the settings overlay and its
//! keys, the dials, the MIDI monitor, mono, the engines and the hero knobs, the board's presets,
//! the tabs and drawers, the animation frame, the diagnostics and the console.
use std::rc::Rc;
use std::sync::LazyLock;

use live_core::settings_overlay::led_color;
use regex::Regex;
use striso_proto::board_state::SettingsGroup;
use striso_proto::presets::{PRESET_MAX_DESCRIPTION, PRESET_MAX_TEXT, PRESET_MAX_TITLE};
use striso_proto::protocol::{Param, command_char};
use striso_proto::voice_keys::{VOICE_KEY_CLEAR, VOICE_KEY_FACTORY};

use super::*;

/// Per-engine voice state for the settings overlay.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingsVoice {
	pub count: usize,
	pub current: bool,
	pub preset: String,
	pub list: Vec<VoiceEntry>,
}

impl AppController {
	// voice keys (Stca, StcA): the board decides what is on a key; the app shows it and asks --------

	/// Puts voice entry `entry`'s engine and preset on voice key `key` (VOICE_KEY_CLEAR: none,
	/// VOICE_KEY_FACTORY: the key's factory engine), then reads back what the board did. Live at
	/// once; Save to Striso keeps it.
	pub async fn put_on_key(&self, key: i32, entry: i32) -> bool {
		let c = match self.client() {
			Some(c) if self.can_send() => c,
			_ => {
				self.toast(if self.connecting() { "Connecting…" } else { "Connect first: the voice keys are on the board" }, "warn");
				return false;
			}
		};
		let before = self.st().voice_keys.get(key).cloned();
		let r = c.assign_voice_key(key, entry).await.ok();
		if !self.is_client(&c) {
			return false;
		}
		let r = match r {
			Some(r) if r.ok => r,
			other => {
				let why = match other.as_ref().and_then(|r| r.why.as_deref()) {
					Some("key") => format!("key {key} is not a voice key"),
					Some("entry") => "the board has no such voice".into(),
					Some("name") => "its name doesn’t fit a voice key (over 16 characters, or a space)".into(),
					Some("busy") => "the board was busy: try again".into(),
					None => "no answer".into(),
					Some(w) => w.to_string(),
				};
				self.toast(&format!("Not on key {key}: {why}"), "warn");
				let what = match &other {
					None => "no reply".to_string(),
					Some(r) => format!("err {}", r.why.clone().unwrap_or_default()),
				};
				self.log_kind(&format!("A {what} {key} {entry}"), LogKind::Err);
				return false;
			}
		};
		self.log(&format!("A ok {key} {} {}", r.engine.as_deref().unwrap_or("-"), r.preset.as_deref().unwrap_or("-")));
		self.pause(20).await; // (the board's control thread takes it)
		if !self.is_client(&c) {
			return false;
		}
		let vk = c.get_voice_keys().await.ok();
		let layout = c.get_settings_layout().await.ok();
		if !self.is_client(&c) {
			return false;
		}
		let count = c.get_change_count().await.ok();
		{
			let mut st = self.st_mut();
			if let Some(vk) = vk {
				st.voice_keys = vk;
			}
			if let Some(l) = layout {
				st.settings_layout = l;
			}
			if count.is_some() {
				st.state_count = count;
			}
			st.last_voice_key_undo = before.clone().map(|b| (key, b));
		}
		let was = before.and_then(|b| b.engine);
		match r.engine {
			None => self.toast(&format!("Key {key}: no voice"), ""),
			Some(now) => match was {
				Some(was) if was != now => {
					let w = self.me.clone();
					self.toast_action(
						&format!(
							"{} on key {key}, in place of {}. Save to keep it.",
							engine_info(&now, 0).label,
							engine_info(&was, 0).label
						),
						"Undo",
						Rc::new(move || {
							if let Some(c) = w.upgrade() {
								let c2 = c.clone();
								c.rt.spawn(async move {
									c2.undo_voice_key().await;
								})
								.detach();
							}
						}),
					);
				}
				_ => self.toast(&format!("{} on key {key}. Save to keep it.", engine_info(&now, 0).label), ""),
			},
		}
		self.notify();
		true
	}

	/// Puts back what last_voice_key_undo holds: its engine at its preset, the factory engine, or none.
	pub async fn undo_voice_key(&self) -> bool {
		let Some((key, s)) = self.st().last_voice_key_undo.clone() else { return false };
		let entry = if s.empty() {
			Some(VOICE_KEY_CLEAR)
		} else if s.is_factory() {
			Some(VOICE_KEY_FACTORY)
		} else {
			let st = self.st();
			st.voices
				.iter()
				.find(|v| Some(&v.engine) == s.engine.as_ref() && v.preset == s.preset)
				.or_else(|| st.voices.iter().find(|v| Some(&v.engine) == s.engine.as_ref()))
				.map(|v| v.index)
		};
		let Some(entry) = entry else {
			self.toast(
				&format!("{} is not loaded: it can't go back on key {key}", engine_info(s.engine.as_deref().unwrap_or(""), 0).label),
				"warn",
			);
			return false;
		};
		self.st_mut().last_voice_key_undo = None;
		Box::pin(self.put_on_key(key, entry)).await
	}

	// the settings overlay -----------------------------------------------------------------------

	pub fn toggle_settings(&self, on: Option<bool>) {
		let on = {
			let mut st = self.st_mut();
			st.settings_on = on.unwrap_or(!st.settings_on);
			st.settings_on
		};
		self.store.set("settingsOverlay", on);
		self.notify();
	}

	pub fn settings_voices(&self) -> BTreeMap<String, SettingsVoice> {
		let st = self.st();
		let mut out = BTreeMap::new();
		for f in st.settings_layout.keys.values() {
			let Some(e) = &f.engine else { continue };
			let list: Vec<VoiceEntry> = st.voices.iter().filter(|v| &v.engine == e).cloned().collect();
			let at = list.iter().position(|v| v.index == st.current);
			out.insert(
				e.clone(),
				SettingsVoice {
					count: list.len(),
					current: at.is_some(),
					preset: at.and_then(|a| list[a].preset.clone()).unwrap_or_default(),
					list,
				},
			);
		}
		out
	}

	/// A click on a key while the overlay shows: select it; a voice key picks the voice like the
	/// Striso does. Returns true when the click was taken.
	pub fn settings_click(&self, id: i32) -> bool {
		if !self.st().settings_on {
			return false;
		}
		// without a board there is no layout (the board lists it): nothing to select, no pulse
		if !self.can_send() {
			return true;
		}
		let switchable = self.st().settings_layout.get(id).is_some_and(|f| f.switchable);
		self.st_mut().settings_selected = id;
		// a switch key (voice keys too) is pressed on the board: the firmware does what it does
		if switchable {
			let me = self.me();
			self.rt
				.spawn(async move {
					me.press_settings_key(id).await;
				})
				.detach();
		}
		self.notify();
		true
	}

	/// A switch key of the settings overlay, pressed over USB (StcK): the led pulses, the board
	/// answers, and what it changed is read again (the tuning; the touch settings and voice for a
	/// settings preset).
	pub async fn press_settings_key(&self, id: i32) -> bool {
		let Some(c) = self.client() else { return false };
		let Some(f) = self.st().settings_layout.get(id).cloned() else { return false };
		if !self.can_send() || !f.switchable {
			return false;
		}
		self.st_mut().led_pulse_t = self.clock_ms();
		self.notify();
		let r = c.press_settings_key(id).await.ok();
		if !self.is_client(&c) {
			return false;
		}
		match r {
			Some(r) if r.ok => {}
			other => {
				self.toast(&format!("The board refused: {}", f.title), "warn");
				self.log_kind(&format!("K {} {id}", if other.is_none() { "no reply" } else { "err" }), LogKind::Err);
				return false;
			}
		}
		self.log(&format!("K ok {id}: {}", f.title));
		// what it changed, as the board reports it
		let n = c.get_change_count().await.ok();
		if !self.is_client(&c) {
			return false;
		}
		if n.is_some() {
			self.st_mut().state_count = n;
		}
		self.read_board(&c).await;
		if f.group == SettingsGroup::Preset {
			self.toast(&format!("Loaded {}", f.title.replacen("Load ", "", 1)), "");
		}
		if f.group == SettingsGroup::MidiMode {
			self.toast(&f.title, "");
		}
		if id == 63 {
			self.toast("All notes off", "");
		}
		self.notify();
		true
	}

	// the settings dials from the app (StcT) ---------------------------------------------------------

	pub async fn refresh_dials(&self) {
		let Some(c) = self.client() else { return };
		let l = c.list_dials().await.ok();
		if !self.is_client(&c) {
			return;
		}
		self.st_mut().dials = l;
		self.notify();
	}

	/// A dial's value as the board reports it (StcY, the dial's name is its field).
	pub fn dial_value(&self, d: &DialInfo) -> Option<f64> {
		self.st().board_state.as_ref()?.fields.get(&d.name)?.parse().ok()
	}

	/// Turns a dial (StcT): the board clamps it to its range and answers with the value it took;
	/// StcY is read again. None when it refused or did not answer.
	pub async fn set_dial(&self, d: &DialInfo, value: f64) -> Option<f64> {
		let c = match self.client() {
			Some(c) if self.can_send() => c,
			_ => {
				self.toast(if self.connecting() { "Connecting…" } else { "Connect first: the dials are the board's" }, "warn");
				return None;
			}
		};
		let v = c.set_dial(d.id, value).await.ok();
		if !self.is_client(&c) {
			return None;
		}
		match v {
			None => {
				self.toast(&format!("The board did not take {}", d.name), "warn");
				self.log_kind(&format!("StcT {}: refused or no reply", d.id), LogKind::Err);
			}
			Some(v) => self.log(&format!("StcT {} {v}", d.name)),
		}
		let s = c.get_state().await.ok();
		self.apply_state(s);
		self.notify();
		v
	}

	// the MIDI the board gets (StcM / Stcm), shown in the console as it reports it ----------------------

	/// The monitor on (StcM: the stream and the monitor) or off (Stcm).
	pub async fn set_midi_monitor(&self, on: bool) {
		let c = match self.client() {
			Some(c) if self.can_send() => c,
			_ => {
				self.toast(if self.connecting() { "Connecting…" } else { "Connect first: the monitor is the board's" }, "warn");
				return;
			}
		};
		let _ = c.send(command_char(if on { 'M' } else { 'm' })).await;
		self.st_mut().midi_monitor = on;
		self.log(if on { "MIDI monitor on (StcM): the MIDI the board gets" } else { "MIDI monitor off (Stcm)" });
		self.notify();
	}

	/// A monitor message in words: the board sends the channel and the status nibble with the two
	/// data bytes (running status expanded, real time dropped).
	pub fn midi_monitor_line(channel: i32, v: &[i32], n: usize) -> String {
		let g = |i: usize| if n > i { v.get(i).copied().unwrap_or(0) } else { 0 };
		let (s, a, b) = (g(0), g(1), g(2));
		let what = match s {
			0x8 => format!("note off {a} velocity {b}"),
			0x9 => format!("note on {a} velocity {b}"),
			0xA => format!("key pressure {a} {b}"),
			0xB => format!("control {a} = {b}"),
			0xC => format!("program {a}"),
			0xD => format!("channel pressure {a}"),
			0xE => format!("pitch bend {}", (a | (b << 7)) - 8192),
			_ => format!("status {s:x} {a} {b}"),
		};
		format!("MIDI in · ch {channel} · {what}")
	}

	/// Mono as the board reports it (StcY `mono=0|1`): one internal voice, each note slurring or
	/// re-attacking as played; None when this firmware has none.
	pub fn mono(&self) -> Option<bool> {
		match self.st().board_state.as_ref()?.fields.get("mono").map(String::as_str) {
			Some("1") => Some(true),
			Some("0") => Some(false),
			_ => None,
		}
	}

	/// The mono settings key (StcX row 9): the board switches it and the state is read back.
	pub const MONO_KEY: i32 = 9;

	pub fn mono_switchable(&self) -> bool {
		self.can_send() && self.st().settings_layout.get(Self::MONO_KEY).is_some_and(|k| k.switchable)
	}

	pub async fn toggle_mono(&self) -> bool {
		self.press_settings_key(Self::MONO_KEY).await
	}

	/// A click on a key on the board (not played by hand).
	pub fn board_select(&self, id: i32, overlays: bool) -> bool {
		if overlays && self.settings_click(id) {
			return true;
		}
		self.eq_select(id);
		false
	}

	// tabs, engines and the main knobs of the Play tab ---------------------------------------------

	pub fn set_tab(&self, t: AppTab) {
		{
			let mut st = self.st_mut();
			if st.tab == t {
				return;
			}
			st.tab = t;
			st.hover = -1;
			st.hover_control = -1;
		}
		if t == AppTab::Setup {
			// the engine library, as it is now
			self.refresh_library_soon();
		}
		self.store.set("tab", t.name());
		self.notify();
	}

	pub fn set_morph_open(&self, open: bool) {
		self.st_mut().morph_open = open;
		self.store.set("morphOpen", open);
		self.notify();
	}

	/// The engine buttons, as the board lists its voices.
	pub fn engines(&self) -> Vec<EngineButton> {
		// the engines in the board's voice order (Stcv), each in its voice key's led colour (StcX);
		// another engine without a voice key (one from a slot) gets a colour of its own
		let st = self.st();
		let leds: BTreeMap<String, [i32; 3]> = st.settings_layout.voice_keys().into_iter().map(|(_, e, led)| (e, led)).collect();
		let mut out: Vec<EngineButton> = Vec::new();
		let mut k = 0;
		for v in &st.voices {
			if out.iter().any(|b| b.engine == v.engine) {
				continue;
			}
			let color = match leds.get(&v.engine) {
				Some(led) => led_color(led) as u32,
				None => {
					let c = hsl_color_of(engine_info(&v.engine, k).hue);
					k += 1;
					c
				}
			};
			out.push(EngineButton { engine: v.engine.clone(), color, count: st.voices.iter().filter(|x| x.engine == v.engine).count() });
		}
		out
	}

	pub fn current_engine(&self) -> String {
		let st = self.st();
		st.voices.iter().find(|v| v.index == st.current).map(|v| v.engine.clone()).unwrap_or_else(|| {
			if st.voice_name.is_empty() { String::new() } else { st.voice_name.split(':').next().unwrap_or("").to_string() }
		})
	}

	/// The engine button: the engine's voice key pressed on the board (StcK), so the firmware picks
	/// the preset it remembers; an engine without a voice key: its first preset.
	pub fn select_engine(&self, engine: &str) {
		if !self.can_send() {
			self.toast(if self.connecting() { "Connecting…" } else { "Connect to switch voices" }, "warn");
			return;
		}
		let key = self.st().settings_layout.voice_key_of(engine);
		if let Some(key) = key {
			let me = self.me();
			self.rt
				.spawn(async move {
					me.press_settings_key(key).await;
				})
				.detach();
			return;
		}
		let (first, current) = {
			let st = self.st();
			(st.voices.iter().find(|v| v.engine == engine).map(|v| v.index), st.current)
		};
		let Some(first) = first else {
			self.toast(&format!("This firmware has no {} voice", engine_info(engine, 0).label), "warn");
			return;
		};
		if first != current {
			let me = self.me();
			self.rt.spawn(async move { me.select_voice(first).await }).detach();
		}
	}

	/// The heroes the board gave for the voice it plays now (none while the new voice's are read).
	fn heroes_now(&self) -> Option<HeroKnobs> {
		let st = self.st();
		st.heroes.clone().filter(|h| h.voice == st.current)
	}

	/// The hero knobs, as the board names them for this voice (StcH): its parameters by those names.
	pub fn main_knobs(&self) -> Vec<Param> {
		self.hero_params(Target::Voice, &self.heroes_now().map(|h| h.params).unwrap_or_default())
	}

	pub fn main_fx(&self) -> Vec<Param> {
		self.hero_params(Target::Fx, &self.heroes_now().map(|h| h.fx).unwrap_or_default())
	}

	/// Hero names the board gave that its parameter lists do not have: shown as an error, never
	/// replaced by a guess.
	pub fn hero_missing(&self) -> Vec<String> {
		let Some(h) = self.heroes_now() else { return Vec::new() };
		if self.st().lists_loading || self.sound().list(Target::Voice).is_empty() {
			return Vec::new();
		}
		let s = self.sound();
		let mut out: Vec<String> = h.params.iter().filter(|n| s.find_param(Target::Voice, n).is_none()).cloned().collect();
		if !s.list(Target::Fx).is_empty() {
			out.extend(h.fx.iter().filter(|n| s.find_param(Target::Fx, n).is_none()).cloned());
		}
		out
	}

	fn hero_params(&self, t: Target, names: &[String]) -> Vec<Param> {
		let s = self.sound();
		names.iter().filter_map(|n| s.find_param(t, n).cloned()).collect()
	}

	pub(super) async fn read_heroes(&self, c: &Rc<StrisoClient>) {
		let h = c.get_heroes().await.ok();
		if !self.is_client(c) {
			return;
		}
		let Some(h) = h else { return };
		self.st_mut().heroes = Some(h);
		self.notify();
	}

	// the board's sound presets: the app sends files and titles and shows what the board reads back --

	/// The user preset that plays now (opened, and the board still on its voice).
	pub fn open_preset(&self) -> Option<BoardPreset> {
		let st = self.st();
		st.last_open.as_ref().filter(|o| o.report.voice == Some(st.current)).map(|o| o.preset.clone())
	}

	/// The sound's name: the preset opened, else the one of your sounds recalled, else the voice's.
	pub fn sound_title(&self) -> String {
		if let Some(p) = self.open_preset() {
			return p.title;
		}
		if let Some(l) = self.st().last_sound.clone() {
			return l;
		}
		self.now_preset()
	}

	/// The user's presets on the board for an engine.
	pub fn user_presets_of(&self, engine: &str) -> Vec<BoardPreset> {
		self.st().board_presets.as_ref().map(|l| l.user().filter(|p| p.engine == engine).cloned().collect()).unwrap_or_default()
	}

	/// The factory preset of a voice entry, as the board lists it (the same order).
	pub fn factory_preset_of(&self, voice_index: i32) -> Option<BoardPreset> {
		let st = self.st();
		let f: Vec<&BoardPreset> = st.board_presets.as_ref()?.presets.iter().filter(|p| p.factory()).collect();
		if voice_index >= 0 { f.get(voice_index as usize).map(|p| (*p).clone()) } else { None }
	}

	pub async fn refresh_board_presets(&self) {
		let Some(c) = self.client() else { return };
		let l = c.list_presets().await.ok();
		if !self.is_client(&c) {
			return;
		}
		self.st_mut().board_presets = l;
		self.notify();
	}

	/// The console to the presets' requests, busy while one runs; None (and a toast) when there is
	/// no board to ask.
	fn preset_begin(&self) -> Option<Rc<StrisoClient>> {
		match self.client() {
			Some(c) if self.can_send() => {
				self.st_mut().preset_busy = true;
				self.notify();
				Some(c)
			}
			_ => {
				self.toast(if self.connecting() { "Connecting…" } else { "Connect first: presets are on the board" }, "warn");
				None
			}
		}
	}

	fn preset_end(&self) {
		self.st_mut().preset_busy = false;
		self.notify();
	}

	// the console carries text below 0x80 only: a byte above starts one of the board's stream
	// messages, so the board's replies (and a preset's text) stay ASCII
	fn ascii(s: &str) -> bool {
		s.is_ascii()
	}

	/// Why a title or description cannot be saved as it is (None: it can).
	pub fn preset_fields_problem(title: &str, description: &str) -> Option<String> {
		if title.trim().is_empty() {
			return Some("Give it a title".into());
		}
		if title.trim().len() > PRESET_MAX_TITLE {
			return Some(format!("The title is at most {PRESET_MAX_TITLE} characters"));
		}
		if description.trim().len() > PRESET_MAX_DESCRIPTION {
			return Some(format!("The description is at most {PRESET_MAX_DESCRIPTION} characters"));
		}
		if !Self::ascii(title) || !Self::ascii(description) {
			return Some("The board keeps plain ASCII: no accents or symbols".into());
		}
		None
	}

	/// Save as: the board saves the current voice as a preset with this title and description.
	pub async fn save_preset_as(&self, title: &str, description: &str) -> Option<BoardPreset> {
		if let Some(why) = Self::preset_fields_problem(title, description) {
			self.toast(&why, "warn");
			return None;
		}
		let c = self.preset_begin()?;
		let r = c.save_preset_as(title, description).await.ok();
		self.preset_end();
		let r = r?;
		if !r.ok {
			self.toast(&format!("Not saved: {}", Self::preset_why(r.why.as_deref())), "error");
			self.log_kind(&format!("StcF 2: err {}", r.why.clone().unwrap_or_default()), LogKind::Err);
			return None;
		}
		self.refresh_board_presets().await;
		let p = self.st().board_presets.as_ref().and_then(|l| l.presets.iter().find(|x| Some(x.id) == r.id).cloned());
		self.toast(
			&format!("Saved \"{}\" on the Striso", p.as_ref().map(|p| p.title.clone()).unwrap_or_else(|| title.trim().to_string())),
			"",
		);
		p
	}

	/// Load: the preset as the sound; when it was not exact for this engine, the report stays up
	/// (what was clamped, skipped, missing), as the board said it.
	pub async fn open_board_preset(&self, p: &BoardPreset) -> Option<OpenReport> {
		let c = self.preset_begin()?;
		let r = c.open_preset(p.id).await.ok();
		self.preset_end();
		let Some(r) = r else {
			if self.can_send() {
				self.toast("The board did not answer the open", "error");
			}
			return None;
		};
		if !r.ok {
			self.toast(&format!("Not loaded: {}", Self::preset_why(r.why.as_deref())), "error");
			return Some(r);
		}
		self.st_mut().last_open = Some(LastOpen { preset: p.clone(), report: r.clone() });
		if !r.exact {
			self.show_banner(&Self::open_report_text(p, &r), true);
		}
		if self.is_client(&c) {
			self.read_board_state(&c, true).await;
		}
		Some(r)
	}

	/// Delete a user preset from the board.
	pub async fn delete_board_preset(&self, p: &BoardPreset) -> bool {
		let Some(c) = self.preset_begin() else { return false };
		let r = c.delete_preset(p.id).await.ok();
		self.preset_end();
		let Some(r) = r else { return false };
		if !r.ok {
			self.toast(&format!("Not deleted: {}", Self::preset_why(r.why.as_deref())), "error");
			return false;
		}
		{
			let mut st = self.st_mut();
			if st.last_open.as_ref().is_some_and(|o| o.preset.id == p.id) {
				st.last_open = None;
			}
		}
		self.refresh_board_presets().await;
		self.toast(&format!("Deleted \"{}\"", p.title), "");
		true
	}

	/// Share: the preset's text as the board has it (any preset), for a .json file.
	pub async fn preset_file_text(&self, p: &BoardPreset) -> Option<String> {
		let c = self.preset_begin()?;
		let r = c.preset_text(p.id).await.ok();
		self.preset_end();
		let r = r?;
		if r.text.is_none() {
			self.toast(&format!("Cannot share \"{}\": {}", p.title, Self::preset_why(r.why.as_deref())), "error");
		}
		r.text
	}

	pub async fn share_preset(&self, p: &BoardPreset, path: &std::path::Path) -> bool {
		let Some(t) = self.preset_file_text(p).await else { return false };
		if let Err(e) = std::fs::write(path, t) {
			self.toast(&format!("Not written: {e}"), "error");
			return false;
		}
		self.toast(
			&format!("Shared \"{}\" as {}", p.title, path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()),
			"",
		);
		true
	}

	/// Install: a preset file sent to the board as it is; the board checks and stores it. Then
	/// offered to load.
	pub async fn install_preset_file(&self, path: &std::path::Path) -> Option<BoardPreset> {
		let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
		let bytes = match std::fs::read(path) {
			Ok(b) => b,
			Err(e) => {
				self.toast(&format!("Cannot read {name}: {e}"), "error");
				return None;
			}
		};
		if bytes.is_empty() {
			self.toast(&format!("{name} is empty"), "error");
			return None;
		}
		if bytes.len() > PRESET_MAX_TEXT {
			self.toast(&format!("{name} is too large for a preset ({} bytes, at most {PRESET_MAX_TEXT})", bytes.len()), "error");
			return None;
		}
		if bytes.iter().any(|b| *b >= 0x80) {
			self.toast(&format!("{name} has characters beyond plain ASCII, which the board cannot take"), "error");
			return None;
		}
		let c = self.preset_begin()?;
		let r = c.install_preset(&bytes).await.ok();
		self.preset_end();
		let r = r?;
		if !r.ok {
			self.toast(&format!("{name} was not installed: {}", Self::preset_why(r.why.as_deref())), "error");
			self.log_kind(&format!("StcF 1 {name}: err {}", r.why.clone().unwrap_or_default()), LogKind::Err);
			return None;
		}
		self.refresh_board_presets().await;
		let p = self.st().board_presets.as_ref().and_then(|l| l.presets.iter().find(|x| Some(x.id) == r.id).cloned());
		match &p {
			Some(p) => {
				let w = self.me.clone();
				let p2 = p.clone();
				self.toast_action(
					&format!("Installed \"{}\" ({})", p.title, engine_info(&p.engine, 0).label),
					"Load",
					Rc::new(move || {
						if let Some(c) = w.upgrade() {
							let (c2, p) = (c.clone(), p2.clone());
							c.rt.spawn(async move {
								c2.open_board_preset(&p).await;
							})
							.detach();
						}
					}),
				);
			}
			None => self.toast(&format!("Installed {name}"), ""),
		}
		p
	}

	/// The board's reason, in words (the reason itself when the app does not know it).
	pub fn preset_why(why: Option<&str>) -> String {
		static HIGH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^not ascii (\d+)$").expect("a valid regex"));
		let Some(why) = why else { return "no answer".into() };
		if let Some(e) = why.strip_prefix("engine ") {
			return format!("its engine ({e}) is not on this Striso");
		}
		if why.starts_with("no preset") {
			return "it is no longer on the board".into();
		}
		if why.starts_with("factory") {
			return "factory presets stay".into();
		}
		if why.starts_with("no text") {
			return "this voice has no preset text".into();
		}
		if let Some(m) = HIGH.captures(why) {
			return format!("it has a character beyond plain ASCII (at byte {}): the board takes ASCII only", &m[1]);
		}
		match why {
			"store off" => "this firmware keeps no presets of your own".into(),
			"syntax" | "no_format" | "no_engine" | "bad_hash" | "bad_value" => format!("it is not a preset file ({why})"),
			"too_long" => "a field in it is too long".into(),
			"too long" => "it is too long".into(),
			"empty" => "it is empty".into(),
			"fields" => "the title or description is too long".into(),
			"full" => "the board's preset store is full".into(),
			"too many" => "the board holds all the presets it can (128): delete some first".into(),
			"flash" => "the flash refused the write (try again)".into(),
			"cut off" => "the transfer was cut off (try again)".into(),
			"busy" => "the board was busy (try again)".into(),
			_ => why.to_string(),
		}
	}

	/// The open report in words, as the board gave it.
	pub fn open_report_text(p: &BoardPreset, r: &OpenReport) -> String {
		fn names(n: &[String], count: i32) -> String {
			if n.is_empty() {
				return String::new();
			}
			let more = if count as usize > n.len() { format!(" and {} more", count as usize - n.len()) } else { String::new() };
			format!(": {}{more}", n.join(", "))
		}
		let mut parts = Vec::new();
		if r.clamped > 0 {
			parts.push(format!("{} clamped to this engine's range{}", r.clamped, names(&r.clamped_names, r.clamped)));
		}
		if r.skipped > 0 {
			parts.push(format!("{} skipped (this engine has no such parameter){}", r.skipped, names(&r.skipped_names, r.skipped)));
		}
		if r.missing > 0 {
			parts.push(format!("{} not in the preset (kept as the voice has them)", r.missing));
		}
		format!(
			"\"{}\" was made for another version of {}: {}. Save it again if you like it.",
			p.title,
			engine_info(&p.engine, 0).label,
			parts.join("; ")
		)
	}

	// stage mode, the console drawer, the Setup mode, the shortcut overlay ----------------------------

	pub fn set_stage(&self, on: bool) {
		if self.st().stage == on {
			return;
		}
		self.st_mut().stage = on;
		self.notify();
	}

	pub fn set_console(&self, open: bool) {
		self.st_mut().console_open = open;
		self.notify();
	}

	pub fn set_shortcuts(&self, open: bool) {
		self.st_mut().shortcuts_open = open;
		self.notify();
	}

	pub fn setup_mode(&self) -> SetupMode {
		let st = self.st();
		if st.settings_on {
			SetupMode::Settings
		} else if st.eq_on {
			SetupMode::Equalizer
		} else {
			SetupMode::Sensitivity
		}
	}

	pub fn set_setup_mode(&self, m: SetupMode) {
		{
			let mut st = self.st_mut();
			st.settings_on = m == SetupMode::Settings;
			st.eq_on = m == SetupMode::Equalizer;
			self.store.set("settingsOverlay", st.settings_on);
			self.store.set("eq", serde_json::json!({"on": st.eq_on, "follow": st.eq_follow}));
		}
		self.notify();
		self.values.ping();
	}

	// animation frame and readouts --------------------------------------------------------------------

	/// One animation frame (the screen's ticker): the chord readout, the morph pad, the throttled
	/// values, the message rate, the readouts every 120 ms.
	pub fn frame(&self, now: f64, dt: f64) {
		{
			let live = self.live.borrow();
			let mut h = self.harmony.borrow_mut();
			h.frame(&live, now);
		}
		if self.harmony.borrow_mut().take_changed() {
			self.notify();
		}
		let moved = {
			let mut m = self.morph.borrow_mut();
			self.morph_fx.set(m.include_fx);
			m.frame(self, now, dt)
		};
		if moved {
			self.morph_pulse.ping();
		}
		self.flush_values();
		self.live.borrow_mut().tick_rate(now);
		if now - self.st().last_stats > 120.0 {
			self.st_mut().last_stats = now;
			let m = Self::compute_eq_median(&self.measured_keys());
			self.st_mut().eq_median = m;
			self.stats.ping();
		}
	}

	pub fn diagnostics_text(&self) -> String {
		let Some(c) = self.client() else { return "Not connected.".into() };
		let d = c.diagnostics();
		let now = self.clock_ms();
		let (last_rx, last_rx_t) = {
			let st = self.st();
			(st.last_rx, st.last_rx_t)
		};
		let dt = (now - last_rx_t) / 1000.0;
		let bps = if last_rx > 0 && dt > 0.0 { ((d.rx_bytes as f64 - last_rx as f64) / dt).max(0.0) } else { 0.0 };
		if dt >= 0.5 {
			let mut st = self.st_mut();
			st.last_rx = d.rx_bytes;
			st.last_rx_t = now;
		}
		let since = d.since_message.map(|s| format!("{:.1} s ago", s.as_secs_f64())).unwrap_or_else(|| "never".into());
		let p = &d.parser;
		format!(
			"rx {:.1} kB/s ({} bytes)  |  stream {}, last message {since}, restarts {}  |  parser: {} messages, {} lines, {} text bytes, {} truncated  |  live {} msg/s  |  commands queued {}",
			bps / 1000.0,
			d.rx_bytes,
			if d.streaming { "on" } else { "off" },
			d.restarts,
			p.messages,
			p.lines,
			p.text_bytes,
			p.truncated,
			self.live().rate.round(),
			d.queued
		)
	}

	pub fn stream_stalled(&self) -> bool {
		let Some(c) = self.client() else { return false };
		let d = c.diagnostics();
		d.streaming && d.since_message.is_none_or(|s| s.as_millis() > 3000)
	}

	// the console ---------------------------------------------------------------------------------------

	/// One command character (or 0xNN), or `W <n>`: select voice-list entry n (StcW). Bootloader,
	/// DFU and calibration are blocked here.
	pub async fn console_send(&self, raw: &str) {
		static W: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^W\s*(\d+)$").expect("a valid regex"));
		static HEX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^0x[0-9a-fA-F]{1,2}$").expect("a valid regex"));
		let raw = raw.trim();
		if raw.is_empty() {
			return;
		}
		let w = W.captures(raw);
		if w.is_some() || raw == "W" {
			let n = w.and_then(|m| m[1].parse::<i64>().ok());
			let Some(n) = n.filter(|n| *n <= 0xffff) else {
				self.log_kind("W needs the entry: W <n>, e.g. W 130", LogKind::Err);
				return;
			};
			let Some(cl) = self.client() else {
				self.log_kind("not connected", LogKind::Err);
				return;
			};
			self.log(&format!("> StcW {n}"));
			let r = cl.select_voice(n as i32).await.ok();
			match &r {
				None => self.log_kind("(no reply)", LogKind::Err),
				Some(r) if r.ok => self.log_kind(&format!("voice {} {}", r.index, r.name.clone().unwrap_or_default()), LogKind::Out),
				Some(r) => self.log_kind(&format!("no voice {}", r.index), LogKind::Err),
			}
			if self.is_client(&cl) {
				self.sync_voice().await;
			}
			return;
		}
		let ch: u32 = if HEX.is_match(raw) {
			u32::from_str_radix(&raw[2..], 16).unwrap_or(0)
		} else {
			raw.chars().next().map(|c| c as u32).unwrap_or(0)
		};
		let c = char::from_u32(ch).unwrap_or('\0');
		if "BDC".contains(c) {
			self.log_kind(
				&format!("'{c}' (bootloader, DFU, calibration) is blocked here: use the striso tool (the firmware's tools/striso)"),
				LogKind::Err,
			);
			return;
		}
		if c == 'Q' {
			self.log_kind("Q needs a binary payload: use the knobs", LogKind::Err);
			return;
		}
		let Some(cl) = self.client() else {
			self.log_kind("not connected", LogKind::Err);
			return;
		};
		if ch > 0xff {
			self.log_kind("one byte: a character below 0x100, or 0xNN", LogKind::Err);
			return;
		}
		self.log(&if ch >= 0x80 { format!("> Stc\\x{ch:x}") } else { format!("> Stc{c}") });
		let lines = cl.raw(ch as u8).await;
		for l in &lines {
			self.log_kind(l, LogKind::Out);
		}
		if lines.is_empty() {
			self.log("(no reply)");
		}
		// V and s stop the stream; voice changes need a refresh
		if self.is_client(&cl) && (c == 'V' || c == 's') {
			cl.start_stream();
		}
		if self.is_client(&cl) && ch >= 0x80 {
			self.sync_voice().await;
		}
	}
}
