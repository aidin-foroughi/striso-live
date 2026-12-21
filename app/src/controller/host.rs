//! The session's host: what the controller reads when a board comes up, keeps in step while it is
//! live, and forgets when it goes; the voices and the parameters as the board reports them.
use std::rc::Rc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::LocalBoxFuture;
use striso_audio::BoardAudioLink;
use striso_proto::protocol::{Src, apply_words};
use striso_proto::voice_keys::VoiceKeys;

use super::*;
use crate::morph_model::Corner;
use crate::params_model::{ParamSet, target_noun};
use crate::session::board::Board;
use crate::session::machine::FailEv;
use crate::session::resources::Res;
use crate::session::session::SessionHost;

impl SessionHost for AppController {
	fn note(&self, text: &str, error: bool) {
		self.log_kind(text, if error { LogKind::Err } else { LogKind::Info });
	}

	fn say(&self, text: &str, info: bool) {
		self.show_banner(text, info);
	}

	fn clear_banner(&self) {
		self.hide_banner();
	}

	fn board_up(&self, board: Rc<dyn Board>, current: Rc<dyn Fn() -> bool>) -> LocalBoxFuture<'static, Option<FailEv>> {
		let me = self.me();
		async move { me.board_up_now(board, current).await }.boxed_local()
	}

	fn board_live(&self, board: Rc<dyn Board>) {
		self.me().board_live_now(board);
	}

	fn board_down(&self) {
		self.board_down_now();
	}

	fn session_changed(&self) {
		if self.st.borrow().disposed {
			return;
		}
		self.route();
		self.notify();
		self.audio_state.ping();
	}

	fn resources_changed(&self) {
		if self.st.borrow().disposed {
			return;
		}
		self.notify();
	}
}

impl AppController {
	async fn board_up_now(self: Rc<Self>, b: Rc<dyn Board>, current: Rc<dyn Fn() -> bool>) -> Option<FailEv> {
		let c = b.client();
		let usb_board = b.caps().usb;
		if usb_board {
			let stale = self.st().trace_t0.is_none_or(|t0| self.rt.now().saturating_sub(t0) > Duration::from_secs(60));
			if stale {
				self.trace("connect", true);
			}
			let w = self.me.clone();
			c.set_trace(Some(Rc::new(move |l: &str| {
				if let Some(s) = w.upgrade() {
					s.trace(l, false);
				}
			})));
		}
		let w = self.me.clone();
		c.set_on_stream(Some(Rc::new(move |src, id, v: &[i32], n| {
			if let Some(s) = w.upgrade() {
				s.on_stream(src, id, v, n);
			}
		})));
		let mut subs = Vec::new();
		let w = self.me.clone();
		subs.push(c.q_errors.listen(move |e| {
			let Some(s) = w.upgrade() else { return };
			let name = s.sound().list(e.target).iter().find(|q| q.index == e.index).map(|p| p.name.clone());
			let what = target_noun(e.target);
			s.toast(&format!("The board refused {what} parameter {}", name.unwrap_or_else(|| e.index.to_string())), "warn");
			s.log_kind(&format!("Q err {} {}", e.target.code(), e.index), LogKind::Err);
		}));
		subs.push(c.text.listen(|l: &String| app_log().add(l, LogKind::Out)));
		subs.push(c.restreams.listen(|q: &i64| {
			app_log().add(&format!("no stream messages for {:.1} s while bytes arrive: sent S again", *q as f64 / 1000.0), LogKind::Err)
		}));
		*self.board_subs.borrow_mut() = subs;
		let v = c.get_version().await.ok();
		if !current() {
			return None;
		}
		if !c.is_open() {
			return Some(FailEv::new(FailKind::Other, "The board went away while connecting."));
		}
		let Some(v) = v else {
			return Some(FailEv::new(
				FailKind::NeedsUpdate,
				"The Striso did not answer the version request. Check that it runs the Striso firmware, then unplug and replug it.",
			));
		};
		{
			let mut st = self.st_mut();
			st.version = Some(v.clone());
			if usb_board {
				st.striso_version = Some(v.clone());
			}
		}
		self.log(&format!("connected: {}", v.line));
		if usb_board {
			self.trace("version", false);
		}
		// the app needs the current firmware: it reports its key layout, settings layout and state
		let keys = c.get_key_layout().await.ok();
		let layout = if keys.is_some() { c.get_settings_layout().await.ok() } else { None };
		let count = if layout.is_some() { c.get_change_count().await.ok() } else { None };
		let hero = if count.is_some() { c.get_heroes().await.ok() } else { None };
		if !current() {
			return None;
		}
		let (Some(keys), Some(layout), Some(count), Some(hero)) = (keys, layout, count, hero) else {
			return Some(FailEv::new(FailKind::NeedsUpdate, format!("{} (found {}).", b.caps().outdated, v.fw)));
		};
		self.set_key_layout(keys);
		{
			let mut st = self.st_mut();
			st.settings_layout = layout;
			st.heroes = Some(hero);
			st.state_count = Some(count);
		}
		let vk = c.get_voice_keys().await.ok().unwrap_or_else(VoiceKeys::empty);
		self.st_mut().voice_keys = vk;
		if !current() {
			return None;
		}
		let s = c.get_state().await.ok();
		self.apply_state(s);
		self.refresh_voices().await;
		if !current() {
			return None;
		}
		self.read_slots(&c).await;
		if !current() {
			return None;
		}
		if usb_board {
			self.trace(&format!("voice list ({})", self.st().voices.len()), false);
		}
		self.session.start_stream(&c);
		None
	}

	/// A stream message from the board: the live state, the MIDI monitor's line.
	fn on_stream(&self, src: Src, id: i32, v: &[i32], n: usize) {
		if src == Src::Midi && self.st().midi_monitor {
			self.log_kind(&Self::midi_monitor_line(id, v, n), LogKind::Out);
		}
		let now = self.clock_ms();
		self.live.borrow_mut().apply(src, id, v, n, now);
		let events: Vec<KeyEvent> = std::mem::take(&mut *self.key_events.borrow_mut());
		for e in events {
			match e {
				KeyEvent::Press(id) => {
					if self.st().eq_follow {
						self.eq_select(id);
					}
				}
				KeyEvent::Release => self.values.ping(),
			}
		}
		self.live_changed.ping();
	}

	fn board_live_now(self: Rc<Self>, b: Rc<dyn Board>) {
		let c = b.client();
		let usb_board = b.caps().usb;
		if usb_board {
			self.trace("live", false);
		}
		{
			let mut st = self.st_mut();
			st.wave_t = self.clock_ms();
			// the parameter lists load behind the live view (the pollers wait their turn)
			st.lists_loading = true;
		}
		self.notify();
		let me = self.clone();
		let c2 = c.clone();
		self.rt
			.spawn(async move {
				let same = |m: &AppController| m.is_client(&c2);
				me.refresh_params(&Target::ALL, true).await;
				if usb_board && same(&me) {
					me.trace("all lists", false);
				}
				if same(&me) {
					me.offer_restore();
				}
				if same(&me) {
					me.refresh_tuning().await;
				}
				// the board's presets after the lists
				if same(&me) {
					me.refresh_board_presets().await;
				}
				// the dials the board lets the console set
				if same(&me) {
					me.refresh_dials().await;
				}
				if same(&me) {
					me.st_mut().lists_loading = false;
					me.notify();
				}
			})
			.detach();
		let w = self.me.clone();
		let c3 = c.clone();
		self.session.every(
			Res::LOAD_POLL,
			Duration::from_secs(1),
			move || {
				if let Some(s) = w.upgrade() {
					let c = c3.clone();
					let s2 = s.clone();
					s.rt.spawn(async move { s2.load_once(&c).await }).detach();
				}
			},
			"",
		);
		// the board's change counter: anything that changed on the instrument (Settings + a key, the
		// octave buttons) or anywhere else is read again from the board
		let w = self.me.clone();
		let c4 = c.clone();
		self.session.every(
			Res::STATE_POLL,
			Duration::from_millis(250),
			move || {
				if let Some(s) = w.upgrade() {
					let c = c4.clone();
					let s2 = s.clone();
					s.rt.spawn(async move { s2.poll_state(&c).await }).detach();
				}
			},
			"Stcy every 250 ms",
		);
		if usb_board {
			self.poll_usb_audio(c.clone());
		}
		self.schedule_tuning_poll();
		// the first time a board with a MIDI input plays: every MIDI input there is plays it (the
		// picker changes that)
		if b.caps().midi_in
			&& let Some(m) = &self.midi
			&& self.store.raw("midi").is_none()
		{
			for d in m.devices() {
				if d.present && !d.is_virtual {
					m.select(&d.id, true);
				}
			}
			self.store.set("midi", m.to_json());
		}
	}

	fn board_down_now(&self) {
		self.confirm_timer.borrow_mut().take();
		self.board_subs.borrow_mut().clear();
		{
			let mut st = self.st_mut();
			st.lists_loading = false;
			st.settings_layout = SettingsLayout::empty();
			st.voice_keys = VoiceKeys::empty();
			st.heroes = None;
			st.board_state = None;
			st.state_count = None;
			st.midi_monitor = false;
			st.dials = None;
			st.board_presets = None;
			st.last_open = None;
			st.module_slots = None;
		}
		self.reset_ui();
	}

	/// The board's key layout: for the live state and the picture, and remembered for the next start.
	fn set_key_layout(&self, l: KeyLayout) {
		let same = self.live().layout().is_some_and(|was| was.lines == l.lines);
		if same {
			return;
		}
		let lines = l.lines.clone();
		self.live.borrow_mut().set_layout(Some(l));
		self.store.set("keyLayout", lines);
	}

	pub(super) fn apply_state(&self, st: Option<BoardState>) {
		let Some(st) = st else { return };
		let (t, f) = (st.transpose(), st.spell());
		self.st_mut().board_state = Some(st);
		if let (Some(t), Some(f)) = (t, f) {
			self.live.borrow_mut().set_transpose(t.round() as i32, f);
		}
		// shown now, not after the rest of the read-back (read_board's lists and values: a switch on
		// the board, mono, showed its old state that long)
		self.notify();
	}

	/// One round of the state poll: the counter moved, so the state, the voice and the values are
	/// read again (the app shows what the board says, never what it guessed).
	async fn poll_state(&self, c: &Rc<StrisoClient>) {
		{
			let st = self.st();
			if st.state_busy || st.saving {
				return;
			}
		}
		if !self.is_client(c) || !self.state().live() {
			return;
		}
		self.st_mut().state_busy = true;
		let n = c.get_change_count().await.ok();
		let go = match n {
			Some(n) if self.is_client(c) && Some(n) != self.st().state_count => {
				// an edit in progress: its own read-back comes after the gesture
				if self.clock_ms() - self.sound().edit_t < 400.0 {
					false
				} else {
					self.st_mut().state_count = Some(n);
					true
				}
			}
			_ => false,
		};
		if go {
			self.read_board(c).await;
		}
		self.st_mut().state_busy = false;
	}

	/// The state, the voice list and every parameter value, as the board has them now.
	pub(super) async fn read_board(&self, c: &Rc<StrisoClient>) {
		self.read_board_state(c, false).await;
	}

	pub(super) async fn read_board_state(&self, c: &Rc<StrisoClient>, preset_opened: bool) {
		let s = c.get_state().await.ok();
		let flipped = s.as_ref().map(BoardState::flipped);
		self.apply_state(s);
		if !self.is_client(c) {
			return;
		}
		// flipped since its layout was read: what its octave buttons do goes with the flip (StcG)
		if flipped.is_some_and(|f| self.key_layout().is_some_and(|l| l.flip != f))
			&& let Some(l) = c.get_key_layout().await.ok()
			&& self.is_client(c)
		{
			self.set_key_layout(l);
		}
		drop(self.voice_lock.lock().await);
		let before = self.st().current;
		self.refresh_voices().await;
		if !self.is_client(c) {
			return;
		}
		if preset_opened || self.st().current != before {
			self.st_mut().last_sound = None;
			self.refresh_params(&[Target::Voice, Target::Fx], true).await;
			self.read_back(&[Target::Touch, Target::Keys]).await;
		} else {
			self.read_back(&Target::ALL).await;
		}
		self.read_heroes(c).await;
		self.refresh_tuning().await;
		self.read_voice_keys(c).await;
		self.notify();
	}

	/// The voice keys again; when they changed, the layout too (its voice keys are theirs).
	async fn read_voice_keys(&self, c: &Rc<StrisoClient>) {
		let Some(vk) = c.get_voice_keys().await.ok() else { return };
		if !self.is_client(c) {
			return;
		}
		let changed = vk.slots != self.st().voice_keys.slots;
		self.st_mut().voice_keys = vk;
		if !changed {
			return;
		}
		let layout = c.get_settings_layout().await.ok();
		if let Some(l) = layout
			&& self.is_client(c)
		{
			self.st_mut().settings_layout = l;
		}
	}

	fn reset_ui(&self) {
		self.remember_edits_now();
		self.with_sound(|s| s.clear());
		self.live.borrow_mut().clear();
		self.morph.borrow_mut().load(None, None);
		self.harmony.borrow_mut().reset();
		{
			let mut st = self.st_mut();
			st.voices.clear();
			st.current = -1;
			st.voice_name.clear();
			st.version = None;
			st.load = None;
			st.load_na = false;
			st.load_misses = 0;
			st.load_hist.clear();
			st.tuning = None;
			st.tuning_suggested = false;
		}
		if self.st().disposed {
			return;
		}
		self.notify();
		self.values.ping();
	}

	// ------------------------------------------------------------------------------------ voices

	pub async fn refresh_voices(&self) {
		let Some(c) = self.client() else { return };
		let v = c.list_voices().await.unwrap_or_default();
		if !self.is_client(&c) {
			return;
		}
		{
			let mut st = self.st_mut();
			st.current = v.iter().find(|x| x.current).map(|x| x.index).unwrap_or(-1);
			st.voices = v;
			if st.last_open.as_ref().is_some_and(|o| o.report.voice != Some(st.current)) {
				st.last_open = None;
			}
		}
		self.notify();
	}

	/// Selects voice entry `n` (one change at a time, in order).
	pub async fn select_voice(&self, n: i32) {
		let _g = self.voice_lock.lock().await;
		self.do_select_voice(n).await;
	}

	async fn do_select_voice(&self, n: i32) {
		let Some(c) = self.client() else { return };
		if !self.can_send() || n == self.st().current {
			return;
		}
		// A readback can finish while we await the switch. Snapshot the departing voice first.
		self.remember_edits_now();
		{
			let mut st = self.st_mut();
			st.pending_voice = n;
			st.last_open = None; // a voice chosen: no longer the preset
		}
		self.notify();
		let r = c.select_voice(n).await.ok();
		self.st_mut().pending_voice = -1; // (a board that left meanwhile: the row is not pending for ever)
		if !self.is_client(&c) {
			return;
		}
		let r = match r {
			Some(r) if r.ok => r,
			other => {
				let why = if other.is_some() {
					format!("The board has no voice {n}")
				} else {
					"The board did not confirm the voice change".into()
				};
				self.toast(&why, "error");
				self.notify();
				return;
			}
		};
		{
			let mut st = self.st_mut();
			st.current = r.index;
			st.last_sound = None;
		}
		self.notify();
		// the synth thread switches at the next audio block and loads the preset's values
		self.pause(60).await;
		self.refresh_params(&[Target::Voice, Target::Fx], true).await;
		if self.is_client(&c) {
			self.read_heroes(&c).await;
		}
	}

	/// The voice as the board reports it (it can change on the instrument: Settings + a voice key).
	pub async fn sync_voice(&self) {
		let Some(c) = self.client() else { return };
		if self.connecting() {
			return;
		}
		self.read_board(&c).await;
	}

	pub fn step_voice(&self, dir: i32) {
		let next = {
			let st = self.st();
			if st.voices.is_empty() {
				return;
			}
			let len = st.voices.len() as i32;
			let k = st.voices.iter().position(|v| v.index == st.current).map(|k| k as i32).unwrap_or(-1);
			st.voices[((k + dir + len) % len) as usize].index
		};
		let me = self.me();
		self.rt.spawn(async move { me.select_voice(next).await }).detach();
	}

	pub fn now_engine(&self) -> String {
		let st = self.st();
		if st.voice_name.is_empty() {
			return String::new();
		}
		engine_info(st.voice_name.split(':').next().unwrap_or(""), 0).label
	}

	pub fn now_preset(&self) -> String {
		let st = self.st();
		if st.voice_name.is_empty() {
			return "No voice".into();
		}
		match st.voice_name.find(':') {
			Some(i) => st.voice_name[i + 1..].to_string(),
			None => engine_info(&st.voice_name, 0).label,
		}
	}

	// -------------------------------------------------------------------------------- parameters

	pub async fn refresh_params(&self, targets: &[Target], voice_changed: bool) {
		let Some(c) = self.client() else { return };
		if voice_changed {
			self.remember_edits_now();
		}
		for &t in targets {
			let mut r = c.get_params(t).await.ok();
			// a text line can be lost if the board drops part of a stream message: read once more
			if r.is_none() && self.is_client(&c) {
				r = c.get_params(t).await.ok();
			}
			if !self.is_client(&c) {
				return;
			}
			match r {
				None => self.with_sound(|s| s.load(t, ParamSet { missing: true, ..ParamSet::empty() })),
				Some(r) => {
					let params = r
						.params
						.iter()
						.cloned()
						.map(|mut p| {
							p.load_value = p.value;
							p
						})
						.collect();
					let name = r.name.clone();
					self.with_sound(|s| s.load(t, ParamSet { name, params, missing: false }));
					// the voice's words (Stcw: icon, label, hover), by index
					if t == Target::Voice {
						let w = c.get_words().await.ok();
						if !self.is_client(&c) {
							return;
						}
						if let Some(w) = w
							&& w.name == r.name
						{
							self.with_sound(|s| {
								if let Some(set) = s.params.get_mut(&Target::Voice) {
									apply_words(&mut set.params, &w.words);
								}
							});
						}
					}
				}
			}
		}
		if targets.contains(&Target::Voice) {
			let name = {
				let s = self.sound();
				let st = self.st();
				if !s.set(Target::Voice).name.is_empty() {
					s.set(Target::Voice).name.clone()
				} else {
					st.voices.iter().find(|v| v.index == st.current).map(|v| v.name.clone()).unwrap_or_default()
				}
			};
			self.st_mut().voice_name = name.clone();
			if voice_changed {
				self.with_sound(|s| s.history.clear());
				let stored = self.st().morph_store.get(&name).cloned();
				let (corners, pos) = match stored {
					Some(Value::Object(m)) => {
						let corners = m
							.get("corners")
							.and_then(Value::as_array)
							.map(|cs| std::array::from_fn::<Option<Corner>, 4, _>(|i| cs.get(i).and_then(Corner::from_json)));
						let pos = m
							.get("pos")
							.and_then(Value::as_array)
							.filter(|p| p.len() == 2)
							.map(|p| (p[0].as_f64().unwrap_or(0.5), p[1].as_f64().unwrap_or(0.5)));
						(corners, pos)
					}
					_ => (None, None),
				};
				self.morph.borrow_mut().load(corners, pos);
			}
		}
		self.notify();
		self.values.ping();
	}

	/// The values as the board reports them, into the parameters the UI holds (their preset values
	/// stay); a list that changed shape is taken as new.
	pub async fn read_back(&self, targets: &[Target]) {
		let Some(c) = self.client() else { return };
		for &t in targets {
			let r = c.get_params(t).await.ok();
			if !self.is_client(&c) {
				continue;
			}
			let Some(r) = r else { continue };
			let fresh = self.with_sound(|s| s.read_back_one(t, &r.name, r.params.clone(), &r.stale));
			if fresh && t == Target::Voice {
				let w = c.get_words().await.ok();
				if self.is_client(&c)
					&& let Some(w) = w
					&& w.name == r.name
				{
					self.with_sound(|s| {
						if let Some(set) = s.params.get_mut(&Target::Voice) {
							apply_words(&mut set.params, &w.words);
						}
					});
				}
			}
		}
		// a value that went after the request is confirmed by the next read-back
		if self.sound().any_pending() {
			self.confirm_soon();
		}
		self.values.ping();
	}

	// ------------------------------------------------------------------------------------ load

	/// While Through PC plays: the board's own USB audio counters every 2 s (StcU; they reset on
	/// every call), so a dropout can be told apart: on the board, in the computer's input, in its
	/// output; and the board's ring target (BoardAudioLink: a reply that did not come is flagged and
	/// asked again). A poller of the session (Res::USB_AUDIO_POLL): it ends with the board.
	fn poll_usb_audio(self: &Rc<Self>, c: Rc<StrisoClient>) {
		let (c1, c2) = (c.clone(), c.clone());
		let w = self.me.clone();
		let w2 = self.me.clone();
		let w3 = self.me.clone();
		let mut link = BoardAudioLink::new(
			self.rt.clone(),
			self.audio.clone(),
			Box::new(move || {
				let c = c1.clone();
				async move { c.get_usb_audio_stats().await.ok() }.boxed_local()
			}),
			Box::new(move |frames: i64| {
				let c = c2.clone();
				async move { c.set_usb_audio_target(frames as i32).await.ok().map(i64::from) }.boxed_local()
			}),
			Box::new(move || w.upgrade().is_some_and(|s| s.is_client(&c) && !s.st().disposed && s.state().live())),
			Box::new(|s: &str| app_log().info(s)),
		);
		link.paused = Box::new(move || w2.upgrade().is_some_and(|s| s.connecting() || s.st().saving));
		link.on_target = Some(Box::new(move || {
			if let Some(s) = w3.upgrade() {
				s.audio_state.ping();
			}
		}));
		let link = Rc::new(link);
		let rt = self.rt.clone();
		let every = link.every;
		self.session.every(
			Res::USB_AUDIO_POLL,
			every,
			move || {
				let l = link.clone();
				rt.spawn(async move { l.poll().await }).detach();
			},
			"StcU, Stct every 2 s while Through PC plays",
		);
	}

	/// One load reading (the session's load poller, every second).
	async fn load_once(&self, c: &Rc<StrisoClient>) {
		if self.st().load_busy || !self.is_client(c) || !self.state().live() {
			return;
		}
		self.st_mut().load_busy = true;
		let l = c.get_load().await.ok();
		let mut notify = false;
		if self.is_client(c) {
			let mut st = self.st_mut();
			match l {
				Some(l) => {
					st.load_misses = 0;
					st.load_na = false;
					if l.blocks > 0 {
						st.load_hist.push(l);
						if st.load_hist.len() > 90 {
							st.load_hist.remove(0);
						}
					}
					st.load = Some(l);
					notify = true;
				}
				None => {
					st.load_misses += 1;
					if st.load_misses >= 3 && !st.load_na {
						st.load_na = true;
						notify = true;
					}
				}
			}
		}
		self.st_mut().load_busy = false;
		if notify {
			self.notify();
		}
	}
}
