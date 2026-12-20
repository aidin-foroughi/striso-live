//! The live parameters of the active board (voice, effects, touch, keys) with undo, A/B, Mutate and
//! Reset. No I/O of its own: the board's console is given to it ([`ParamsModel::client`]), and what
//! the host must do after a change (repaint the knobs, the toolbars, keep the edits, a toast) is
//! collected in [`Effects`] for the host to act on once its borrow of the model has ended. The
//! values are the board's: every write goes to it at once, and the board's read-back (the host's
//! read_back, after a gesture and whenever its change counter moves) replaces what the app holds.
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;

use striso_proto::client::StrisoClient;
use striso_proto::params::{History, Random, SOUND_TARGETS, mutate_values};
use striso_proto::protocol::{Param, Target, conform_value};

/// A value sent to the board, not read back yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pending {
	pub value: f64,
	/// the read-backs since that disagreed with it
	pub misses: u8,
}

impl Pending {
	/// Disagreeing read-backs (each requested after the write) before the board's value is taken.
	pub const MISSES: u8 = 3;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParamSet {
	pub name: String,
	pub params: Vec<Param>,
	pub missing: bool,
	pub complete: bool,
}

impl ParamSet {
	pub fn new(name: impl Into<String>, params: Vec<Param>) -> Self {
		Self { name: name.into(), params, missing: false, complete: true }
	}

	pub fn empty() -> Self {
		Self::new("", Vec::new())
	}

	pub fn find(&self, name: &str) -> Option<&Param> {
		self.params.iter().find(|p| p.name == name)
	}
}

/// A target's word in the app's messages ("Only 3 of 21 voice parameters arrived").
pub fn target_noun(t: Target) -> &'static str {
	match t {
		Target::Voice => "voice",
		Target::Fx => "effect",
		Target::Touch => "touch",
		Target::Keys => "key",
	}
}

/// What Mutate moves: the voice's parameters, the effects', or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MutateScope {
	Voice,
	Fx,
	Both,
}

impl MutateScope {
	pub const ALL: [MutateScope; 3] = [MutateScope::Voice, MutateScope::Fx, MutateScope::Both];

	pub fn targets(self) -> &'static [Target] {
		match self {
			MutateScope::Voice => &[Target::Voice],
			MutateScope::Fx => &[Target::Fx],
			MutateScope::Both => &[Target::Voice, Target::Fx],
		}
	}
}

/// What the host does after a change to the model: the knobs repaint (`values`), the toolbars show
/// undo/redo and A/B again (`state`), the edits are kept on this computer soon (`edited`), toasts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Effects {
	pub values: bool,
	pub state: bool,
	pub edited: bool,
	pub toasts: Vec<(String, String)>,
}

pub struct ParamsModel {
	/// The active board's console (None without a session); the host keeps it current.
	pub client: Option<Rc<StrisoClient>>,
	pub params: BTreeMap<Target, ParamSet>,
	pub locks: BTreeMap<Target, BTreeSet<String>>,
	pub history: History,
	/// A/B: on while the preset's values (A) sound instead of the edits (B).
	pub ab_on: bool,
	ab_edits: Vec<(Target, String, f64)>,
	dirty: bool,
	undo_state: (bool, bool),
	pub mutate_scope: MutateScope,
	pub mutate_amount: f64,
	random: Random,
	/// Values the app sent that the board has not confirmed yet (target, name): shown as pending
	/// until a read-back of their target has them ([`ParamsModel::read_back_one`]).
	pending: BTreeMap<(Target, String), Pending>,
	/// When the app last edited (ms on the host's clock): the board's read-back waits for the
	/// gesture.
	pub edit_t: f64,
	/// what the host must do (taken with [`ParamsModel::take_effects`])
	pub fx: Effects,
}

impl ParamsModel {
	pub fn new(random: Random) -> Self {
		Self {
			client: None,
			params: Target::ALL.iter().map(|&t| (t, ParamSet::empty())).collect(),
			locks: SOUND_TARGETS.iter().map(|&t| (t, BTreeSet::new())).collect(),
			history: History::default(),
			ab_on: false,
			ab_edits: Vec::new(),
			dirty: false,
			undo_state: (false, false),
			mutate_scope: MutateScope::Voice,
			mutate_amount: 0.12,
			random,
			pending: BTreeMap::new(),
			edit_t: -1e9,
			fx: Effects::default(),
		}
	}

	pub fn take_effects(&mut self) -> Effects {
		std::mem::take(&mut self.fx)
	}

	fn toast(&mut self, text: impl Into<String>, kind: &str) {
		self.fx.toasts.push((text.into(), kind.into()));
	}

	pub fn set(&self, t: Target) -> &ParamSet {
		self.params.get(&t).expect("the four targets")
	}

	pub fn list(&self, t: Target) -> &[Param] {
		&self.set(t).params
	}

	pub fn is_pending(&self, t: Target, name: &str) -> bool {
		self.pending.contains_key(&(t, name.to_string()))
	}

	pub fn any_pending(&self) -> bool {
		!self.pending.is_empty()
	}

	pub fn pending_targets(&self) -> Vec<Target> {
		let s: BTreeSet<Target> = self.pending.keys().map(|(t, _)| *t).collect();
		s.into_iter().collect()
	}

	pub fn find_param(&self, t: Target, name: &str) -> Option<&Param> {
		self.params.get(&t)?.find(name)
	}

	fn find_mut(&mut self, t: Target, name: &str) -> Option<&mut Param> {
		self.params.get_mut(&t)?.params.iter_mut().find(|p| p.name == name)
	}

	pub fn has_sound(&self) -> bool {
		!self.list(Target::Voice).is_empty() || !self.list(Target::Fx).is_empty()
	}

	/// Any voice or effect value differs from the preset's.
	pub fn edited(&self) -> bool {
		SOUND_TARGETS.iter().any(|&t| self.list(t).iter().any(|p| p.value != p.load_value))
	}

	/// A fresh list from the board: the preset's values are these (A/B ends).
	pub fn load(&mut self, t: Target, set: ParamSet) {
		self.params.insert(t, set);
		self.pending.retain(|k, _| k.0 != t);
		self.end_ab();
	}

	pub fn clear(&mut self) {
		for t in Target::ALL {
			self.params.insert(t, ParamSet::empty());
		}
		self.history.clear();
		self.pending.clear();
		self.end_ab();
	}

	fn end_ab(&mut self) {
		if !self.ab_on {
			return;
		}
		self.ab_on = false;
		self.ab_edits.clear();
	}

	/// The one place values change: model, board (throttled by the client) and history.
	pub fn set_value(&mut self, t: Target, name: &str, v: f64, record: bool, send: bool) -> bool {
		let Some(p) = self.find_param(t, name) else { return false };
		let v = conform_value(p, v);
		if v == p.value {
			return false;
		}
		let (from, index) = (p.value, p.index);
		if record {
			self.history.record(t, name, from, v);
		}
		if let Some(p) = self.find_mut(t, name) {
			p.value = v;
		}
		if send && let Some(c) = &self.client {
			c.set_param(t, index, v);
			self.pending.insert((t, name.to_string()), Pending { value: v, misses: 0 });
		}
		self.dirty = true;
		true
	}

	/// phase: "begin" | "change" | "end"
	pub fn on_edit(&mut self, t: Target, name: &str, v: f64, phase: &str, label: Option<&str>, key: Option<&str>, now: f64) {
		if self.ab_on {
			self.end_ab();
			self.fx.state = true;
		}
		if phase == "begin" {
			self.history.begin(label.unwrap_or("Edit"), key);
		}
		self.set_value(t, name, v, true, true);
		self.edit_t = now;
		if phase == "end" {
			self.history.commit();
		}
		self.flush();
	}

	/// After changes: the knobs, the edits kept, the undo buttons.
	pub fn flush(&mut self) {
		if !self.dirty {
			return;
		}
		self.dirty = false;
		self.fx.values = true;
		if !self.ab_on {
			self.fx.edited = true;
		}
		let u = (self.history.can_undo(), self.history.can_redo());
		if u != self.undo_state {
			self.undo_state = u;
			self.fx.state = true;
		}
	}

	fn apply(&mut self, changes: &[(Target, String, f64)]) {
		for (t, name, v) in changes {
			self.set_value(*t, name, *v, false, true);
		}
	}

	fn lc(s: &str) -> String {
		let mut c = s.chars();
		c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
	}

	pub fn undo(&mut self, now: f64) {
		let Some(e) = self.history.undo() else { return };
		self.apply(&e.changes);
		self.edit_t = now;
		self.flush();
		self.fx.state = true;
		self.toast(format!("Undid {}", Self::lc(&e.label)), "");
	}

	pub fn redo(&mut self, now: f64) {
		let Some(e) = self.history.redo() else { return };
		self.apply(&e.changes);
		self.edit_t = now;
		self.flush();
		self.fx.state = true;
		self.toast(format!("Redid {}", Self::lc(&e.label)), "");
	}

	pub fn set_mutate_scope(&mut self, s: MutateScope) {
		self.mutate_scope = s;
		self.fx.state = true;
	}

	pub fn mutate(&mut self, now: f64) {
		self.history.begin("Mutate", None);
		let mut n = 0;
		for &t in self.mutate_scope.targets() {
			let locked: HashSet<String> = self.locks.get(&t).map(|s| s.iter().cloned().collect()).unwrap_or_default();
			let list = self.list(t).to_vec();
			let moves = mutate_values(&list, self.mutate_amount, &mut self.random, &locked);
			for (p, v) in moves {
				if self.set_value(t, &p.name, v, true, true) {
					n += 1;
				}
			}
		}
		self.history.commit();
		self.edit_t = now;
		self.flush();
		self.fx.state = true;
		if n > 0 {
			self.toast(format!("Mutated {n} parameters. Undo brings them back."), "");
		} else {
			self.toast("Nothing to mutate", "warn");
		}
	}

	pub fn reset_all(&mut self, now: f64) {
		self.history.begin("Reset all", None);
		for t in SOUND_TARGETS {
			let vals: Vec<(String, f64)> = self.list(t).iter().map(|p| (p.name.clone(), p.load_value)).collect();
			for (name, v) in vals {
				self.set_value(t, &name, v, true, true);
			}
		}
		self.history.commit();
		self.edit_t = now;
		self.flush();
		self.fx.state = true;
	}

	pub fn toggle_lock(&mut self, t: Target, name: &str) {
		let set = self.locks.entry(t).or_default();
		let locked = if set.remove(name) {
			false
		} else {
			set.insert(name.to_string());
			true
		};
		self.toast(if locked { format!("{name} locked against Mutate") } else { format!("{name} unlocked") }, "");
		self.fx.values = true;
	}

	/// A/B: the preset's values (A) against the edits (B), without touching the history.
	pub fn set_ab(&mut self, on: bool, now: f64) {
		if on == self.ab_on || self.client.is_none() {
			return;
		}
		if on {
			self.ab_edits = SOUND_TARGETS
				.iter()
				.flat_map(|&t| self.list(t).iter().filter(|p| p.value != p.load_value).map(move |p| (t, p.name.clone(), p.value)))
				.collect();
			if self.ab_edits.is_empty() {
				self.toast("Nothing edited yet: A and B are the same", "");
				return;
			}
			self.ab_on = true;
			let back: Vec<(Target, String, f64)> =
				self.ab_edits.iter().filter_map(|(t, n, _)| self.find_param(*t, n).map(|p| (*t, n.clone(), p.load_value))).collect();
			for (t, n, v) in back {
				self.set_value(t, &n, v, false, true);
			}
		} else {
			self.ab_on = false;
			for (t, n, v) in std::mem::take(&mut self.ab_edits) {
				self.set_value(t, &n, v, false, true);
			}
		}
		self.edit_t = now;
		self.flush();
		self.fx.state = true;
	}

	/// The board's answer for target `t` (its read-back): the values into the parameters the UI
	/// holds (their preset values stay); a list that changed shape is taken as new: returns true
	/// then (the host reads its words again for the voice).
	///
	/// A value the app sent stays pending, and the app's, until an answer has it: the board applies
	/// a write at its synth's next block, so an answer can be older than a write that went before
	/// its request, and `stale` (the client's
	/// [`ParamList::stale`](striso_proto::client::ParamList)) names the writes that went after it.
	/// An answer that disagrees with a write made before its request is the board's word only the
	/// [`Pending::MISSES`]th time (the board refused or changed the value).
	pub fn read_back_one(&mut self, t: Target, name: &str, params: Vec<Param>, complete: bool, stale: &[i32]) -> bool {
		let shape_changed = {
			let have = self.set(t);
			have.params.len() != params.len() || (SOUND_TARGETS.contains(&t) && name != have.name)
		};
		if !shape_changed {
			let set = self.params.get_mut(&t).expect("the four targets");
			for (have, got) in set.params.iter_mut().zip(&params) {
				let key = (t, have.name.clone());
				let Some(p) = self.pending.get_mut(&key) else {
					have.value = got.value;
					continue;
				};
				if stale.contains(&have.index) {
					continue;
				}
				p.misses += 1;
				if (got.value as f32) == (p.value as f32) || p.misses >= Pending::MISSES {
					have.value = got.value;
					self.pending.remove(&key);
				}
			}
			return false;
		}
		self.pending.retain(|k, _| k.0 != t);
		let ps = params
			.into_iter()
			.map(|mut p| {
				p.load_value = p.value;
				p
			})
			.collect();
		self.params.insert(t, ParamSet { name: name.to_string(), params: ps, missing: false, complete });
		true
	}
}
