//! Playing the virtual board by hand (the board view in Virtual, tests): keys held with a pressure
//! and a tilt, sent as the key scanner sends them while a key is down (a message about every
//! millisecond per key, here every `period`), released with a lift velocity.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use striso_proto::playable::PlayableBoard;
use striso_proto::protocol::FULL_SCALE;
use striso_proto::rt::{Rt, Task};

use crate::board::VirtualBoard;

#[derive(Clone, Copy)]
struct Held {
	pres: f64,
	x: f64,
	y: f64,
	vpres: f64,
}

struct State {
	held: BTreeMap<i32, Held>,
	timer: Option<Task<()>>,
}

/// Plays a [`VirtualBoard`] by hand.
#[derive(Clone)]
pub struct VirtualPlayer {
	board: VirtualBoard,
	rt: Rt,
	period: Duration,
	st: Rc<RefCell<State>>,
}

fn v(x: f64) -> i32 {
	(x * FULL_SCALE as f64).round() as i32
}

fn send(board: &VirtualBoard, id: i32, k: &Held) {
	if board.disposed() || !board.attached() {
		return;
	}
	board.inject_key(id, v(k.pres), v(k.vpres), v(k.x), v(k.y));
}

impl VirtualPlayer {
	/// A key message every 4 ms while a key is held.
	pub fn new(board: VirtualBoard, rt: Rt) -> Self {
		Self::with_period(board, rt, Duration::from_millis(4))
	}

	pub fn with_period(board: VirtualBoard, rt: Rt, period: Duration) -> Self {
		Self { board, rt, period, st: Rc::new(RefCell::new(State { held: BTreeMap::new(), timer: None })) }
	}

	pub fn board(&self) -> &VirtualBoard {
		&self.board
	}

	/// The keys held now.
	pub fn held(&self) -> Vec<i32> {
		self.st.borrow().held.keys().copied().collect()
	}

	pub fn release_all(&self) {
		let ids = self.held();
		for id in ids {
			self.release(id, 0.0);
		}
	}

	pub fn dispose(&self) {
		let mut s = self.st.borrow_mut();
		s.timer = None;
		s.held.clear();
	}
}

impl PlayableBoard for VirtualPlayer {
	/// Key `id` (0..67) down or still down: pressure 0..1, tilt -1..1, a strike velocity 0..1.
	fn press(&self, id: i32, pres: f64, x: f64, y: f64, strike: f64) {
		let h = {
			let mut s = self.st.borrow_mut();
			let vpres = match s.held.get(&id) {
				None => strike.max(pres),
				Some(k) => (pres - k.pres) * 3.0,
			};
			let h = Held { pres: pres.max(0.001), x, y, vpres };
			s.held.insert(id, h);
			h
		};
		send(&self.board, id, &h);
		let mut s = self.st.borrow_mut();
		if s.timer.is_none() {
			let (st, board) = (Rc::downgrade(&self.st), self.board.clone());
			s.timer = Some(self.rt.periodic(self.period, move || {
				let Some(st) = st.upgrade() else { return };
				let keys: Vec<(i32, Held)> = {
					let mut s = st.borrow_mut();
					for k in s.held.values_mut() {
						k.vpres = 0.0;
					}
					s.held.iter().map(|(i, k)| (*i, *k)).collect()
				};
				for (id, k) in keys {
					send(&board, id, &k);
				}
			}));
		}
	}

	/// Key `id` up, with a lift velocity.
	fn release(&self, id: i32, lift: f64) {
		let timer = {
			let mut s = self.st.borrow_mut();
			if s.held.remove(&id).is_none() {
				return;
			}
			if s.held.is_empty() { s.timer.take() } else { None }
		};
		drop(timer);
		if !self.board.disposed() && self.board.attached() {
			self.board.inject_key(id, 0, v(-lift), 0, 0);
		}
	}

	/// An aux control: Idc::PORTAMENTO, octave up/down, Idc::ALT (settings), the pedals.
	fn control(&self, id: i32, down: bool) {
		if !self.board.disposed() && self.board.attached() {
			self.board.inject_control(id, down as i32);
		}
	}
}
