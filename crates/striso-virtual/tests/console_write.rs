//! The transport's writes to the virtual board's console (write_all): a piece the console can't
//! hold now (sv_console_write's 0) is written again as the board drains, none dropped or written
//! twice; a board gone is false; no progress at all for the stall time is an error. No library
//! needed: a fake console.
use std::cell::{Cell, RefCell};
use std::time::Duration;

use striso_proto::rt::{ManualRuntime, RealRuntime};
use striso_virtual::{WRITE_RETRY, WRITE_STALL, write_all};

#[test]
fn refused_pieces_are_written_again_in_order_until_all_of_it_is_in() {
	// a console that holds 3 pieces of 4 bytes; the board reads one piece every other try
	const PIECE: usize = 4;
	const CAPACITY: usize = 3;
	let taken = RefCell::new(Vec::new());
	let (buffered, tries, refusals) = (Cell::new(0usize), Cell::new(0usize), Cell::new(0usize));
	let data: Vec<u8> = (0..40).collect();
	let write = |from: usize| -> isize {
		let mut off = from;
		while off < data.len() {
			let t = tries.get();
			tries.set(t + 1);
			if t.is_multiple_of(2) && buffered.get() > 0 {
				buffered.set(buffered.get() - 1); // the board read a piece
			}
			if buffered.get() == CAPACITY {
				refusals.set(refusals.get() + 1);
				return off as isize;
			}
			let n = (data.len() - off).min(PIECE);
			taken.borrow_mut().extend_from_slice(&data[off..off + n]);
			buffered.set(buffered.get() + 1);
			off += n;
		}
		off as isize
	};
	let real = RealRuntime::new();
	let rt = real.rt();
	let len = data.len();
	let ok = real.block_on(write_all(&rt, write, len, WRITE_STALL, Duration::ZERO));
	assert_eq!(ok, Ok(true));
	assert_eq!(*taken.borrow(), data, "every byte once, in order");
	assert!(refusals.get() > 0, "the console was full on the way");
}

#[test]
fn a_board_gone_false_a_console_that_never_takes_more_an_error_after_the_stall() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let r = rt.clone();
	assert_eq!(m.block_on(async move { write_all(&r, |_| -1, 10, WRITE_STALL, WRITE_RETRY).await }), Ok(false));
	let r = rt.clone();
	assert_eq!(
		m.block_on(async move { write_all(&r, |from| if from == 0 { 5 } else { -1 }, 10, WRITE_STALL, WRITE_RETRY).await }),
		Ok(false)
	);
	let r = rt.clone();
	let stalled = m.block_on(async move { write_all(&r, |_| 3, 10, Duration::from_millis(50), Duration::from_millis(5)).await });
	assert!(stalled.is_err(), "{stalled:?}");
}
