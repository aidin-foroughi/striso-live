//! MIDI to the virtual board (VirtualBoard::midi_write_all: write_pieces through sv_midi_write, then
//! write_all): sv_midi_write takes a piece whole or says 0 (the host's buffer full, firmware
//! cb3ff57); a refused piece is written again as the board reads, every packet once and in order,
//! whole packets only; a board gone is false; no progress for the stall time is an error. No library
//! needed: a fake sv_midi_write.
use std::cell::{Cell, RefCell};
use std::time::Duration;

use striso_proto::rt::{ManualRuntime, RealRuntime};
use striso_virtual::{WRITE_RETRY, WRITE_STALL, write_all, write_pieces};

/// A host buffer of `capacity` bytes that the board empties by `drain` bytes every other try.
struct Fake<'a> {
	data: &'a [u8],
	capacity: usize,
	drain: usize,
	held: Cell<usize>,
	tries: Cell<usize>,
	refused: Cell<usize>,
	taken: RefCell<Vec<u8>>,
	pieces: RefCell<Vec<usize>>,
}

impl<'a> Fake<'a> {
	fn new(data: &'a [u8]) -> Self {
		Self {
			data,
			capacity: 24,
			drain: 8,
			held: Cell::new(0),
			tries: Cell::new(0),
			refused: Cell::new(0),
			taken: RefCell::new(Vec::new()),
			pieces: RefCell::new(Vec::new()),
		}
	}

	fn write(&self, off: usize, n: usize) -> i32 {
		let t = self.tries.get();
		self.tries.set(t + 1);
		if t.is_multiple_of(2) {
			self.held.set(self.held.get().saturating_sub(self.drain)); // (the board read some)
		}
		if self.held.get() + n > self.capacity {
			self.refused.set(self.refused.get() + 1);
			return 0; // (none taken)
		}
		self.taken.borrow_mut().extend_from_slice(&self.data[off..off + n]);
		self.pieces.borrow_mut().push(n);
		self.held.set(self.held.get() + n);
		n as i32
	}
}

#[test]
fn refused_pieces_are_written_again_as_the_board_reads_every_packet_once_in_order_whole() {
	let data: Vec<u8> = (0..4 * 50).map(|i| (i & 0xff) as u8).collect(); // (50 packets)
	let f = Fake::new(&data);
	let real = RealRuntime::new();
	let rt = real.rt();
	let ok =
		real.block_on(write_all(&rt, |from| write_pieces(&data, from, |o, n| f.write(o, n), 16), data.len(), WRITE_STALL, Duration::ZERO));
	assert_eq!(ok, Ok(true));
	assert_eq!(*f.taken.borrow(), data, "every byte once, in order");
	assert!(f.pieces.borrow().iter().all(|n| n % 4 == 0), "whole USB-MIDI packets");
	assert!(f.refused.get() > 0, "the host buffer was full on the way");
}

#[test]
fn taken_at_once_or_how_far_it_got_the_piece_refused_is_not_counted() {
	let data = vec![0u8; 64];
	assert_eq!(write_pieces(&data, 0, |_, n| n as i32, 16), 64);
	assert_eq!(write_pieces(&data, 0, |off, n| if off >= 32 { 0 } else { n as i32 }, 16), 32);
	assert_eq!(write_pieces(&data, 32, |_, n| n as i32, 16), 64);
	assert_eq!(write_pieces(&data, 0, |_, _| -1, 16), -1);
}

#[test]
fn a_board_gone_false_a_board_that_never_reads_an_error_after_the_stall_nothing_claimed() {
	let data = vec![0u8; 40];
	let m = ManualRuntime::new();
	let rt = m.rt();
	let (d, r) = (data.clone(), rt.clone());
	assert_eq!(
		m.block_on(async move { write_all(&r, |from| write_pieces(&d, from, |_, _| -1, 65536), d.len(), WRITE_STALL, WRITE_RETRY).await }),
		Ok(false)
	);
	let refused = std::rc::Rc::new(Cell::new(0));
	let (d, r, k) = (data.clone(), rt.clone(), refused.clone());
	let stalled = m.block_on(async move {
		write_all(
			&r,
			|from| {
				write_pieces(
					&d,
					from,
					|off, n| {
						if off >= 16 {
							k.set(k.get() + 1);
							0
						} else {
							n as i32
						}
					},
					8,
				)
			},
			d.len(),
			Duration::from_millis(50),
			Duration::from_millis(5),
		)
		.await
	});
	assert!(stalled.is_err());
	assert!(refused.get() > 1, "it kept trying");
}
