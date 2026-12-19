//! The chord readout behind the live view: held keys must be stable for 70 ms before they are
//! named (no flicker in rolled chords) and for 160 ms before they join the progression; a key
//! finder listens along. It reads the live state it is given; `changed` says the readout changed.
use striso_proto::harmony::{Harmony, HarmonyKind, KeyEstimate, KeyFinder, MusicKey, SNote, analyze, pc_of};
use striso_proto::live_state::LiveState;

#[derive(Clone, Debug)]
pub struct ProgEntry {
	pub a: Harmony,
	pub notes: Vec<SNote>,
}

pub struct HarmonyTracker {
	pub key: Option<MusicKey>,
	cand_sig: String,
	cand_t: f64,
	pub shown: Option<Harmony>,
	pub shown_notes: Vec<SNote>,
	shown_sig: String,
	pushed: bool,
	pub released: bool,
	pub prog: Vec<ProgEntry>,
	pub finder: KeyFinder,
	last_t: f64,
	suggest_t: f64,
	pub suggestion: Option<KeyEstimate>,
	/// the readout changed since the last [`HarmonyTracker::take_changed`]
	changed: bool,
}

impl Default for HarmonyTracker {
	fn default() -> Self {
		Self {
			key: None,
			cand_sig: String::new(),
			cand_t: 0.0,
			shown: None,
			shown_notes: Vec::new(),
			shown_sig: String::new(),
			pushed: false,
			released: false,
			prog: Vec::new(),
			finder: KeyFinder::new(20.0),
			last_t: 0.0,
			suggest_t: 0.0,
			suggestion: None,
			changed: false,
		}
	}
}

impl HarmonyTracker {
	pub fn take_changed(&mut self) -> bool {
		std::mem::take(&mut self.changed)
	}

	pub fn held_notes(live: &LiveState, now: f64) -> Vec<(i32, SNote)> {
		let mut out = Vec::new();
		let Some(l) = live.layout() else { return out };
		for &id in &l.key_ids {
			let i = id as usize;
			if live.down.get(i) == Some(&1)
				&& live.pres.get(i).is_some_and(|p| *p >= 0.02)
				&& live.on_t.get(i).is_some_and(|t| now - t >= 40.0)
			{
				let (Some(tpc), Some(pitch)) = (l.key_tpc(id, live.transpose_fifths), l.pitch_of(id)) else { continue };
				out.push((id, SNote::new(tpc, Some(l.start_note + pitch + live.transpose))));
			}
		}
		out
	}

	pub fn set_key(&mut self, k: Option<MusicKey>) {
		self.key = k;
		for e in &mut self.prog {
			if let Some(a) = analyze(&e.notes, self.key.as_ref()) {
				e.a = a;
			}
		}
		if self.shown.is_some() {
			self.shown = analyze(&self.shown_notes, self.key.as_ref());
		}
		self.update_suggestion();
		self.changed = true;
	}

	pub fn clear_progression(&mut self) {
		self.prog.clear();
		self.changed = true;
	}

	pub fn reset(&mut self) {
		self.cand_sig.clear();
		self.shown_sig.clear();
		self.shown = None;
		self.shown_notes.clear();
		self.released = false;
		self.changed = true;
	}

	pub fn frame(&mut self, live: &LiveState, now: f64) {
		let held = Self::held_notes(live, now);
		let dt = (now - self.last_t) / 1000.0;
		self.last_t = now;
		if dt > 0.0 && dt < 0.5 && !held.is_empty() {
			let w: Vec<(i32, f64)> = held
				.iter()
				.map(|(id, n)| (pc_of(n.tpc), (0.3 + live.pres.get(*id as usize).copied().unwrap_or(0.0) as f64).min(1.0)))
				.collect();
			self.finder.add(&w, dt);
		}
		if now - self.suggest_t > 1000.0 {
			self.suggest_t = now;
			if self.update_suggestion() {
				self.changed = true;
			}
		}
		let sig = held.iter().map(|h| h.0.to_string()).collect::<Vec<_>>().join(",");
		if sig != self.cand_sig {
			self.cand_sig = sig;
			self.cand_t = now;
			return;
		}
		if now - self.cand_t < 70.0 {
			return;
		}
		if sig == self.shown_sig {
			if !sig.is_empty()
				&& !self.pushed
				&& now - self.cand_t >= 160.0
				&& self.shown.as_ref().is_some_and(|s| s.kind == HarmonyKind::Chord)
			{
				self.pushed = true;
				let (a, n) = (self.shown.clone(), self.shown_notes.clone());
				if let Some(a) = a {
					self.push(a, n);
				}
			}
			return;
		}
		self.shown_sig = sig;
		if held.is_empty() {
			self.released = true; // keep showing the last chord
			self.changed = true;
			return;
		}
		self.released = false;
		self.shown_notes = held.into_iter().map(|h| h.1).collect();
		self.shown = analyze(&self.shown_notes, self.key.as_ref());
		self.pushed = false;
		self.changed = true;
	}

	fn push(&mut self, a: Harmony, notes: Vec<SNote>) {
		if self.prog.last().is_some_and(|l| l.a.name == a.name) {
			return;
		}
		self.prog.push(ProgEntry { a, notes });
		if self.prog.len() > 12 {
			self.prog.remove(0);
		}
		self.changed = true;
	}

	/// Returns true when the suggestion changed.
	fn update_suggestion(&mut self) -> bool {
		let est = if self.finder.total() > 3.0 { self.finder.estimate() } else { None };
		let same = match (&est, &self.key) {
			(Some(e), Some(k)) => pc_of(k.tonic) == e.pc && k.reference == Some(if e.mode == "major" { "major" } else { "minor" }),
			_ => false,
		};
		let next = match est {
			Some(e) if e.score >= 0.7 && !same => Some(e),
			_ => None,
		};
		let changed = next.as_ref().map(|e| e.name.clone()) != self.suggestion.as_ref().map(|e| e.name.clone());
		self.suggestion = next;
		changed
	}
}
