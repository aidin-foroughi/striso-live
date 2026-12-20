//! The virtual board behind striso_proto's [`Transport`], as the USB transport (striso-usb) is the
//! real one's: the same bytes both ways on the console (interface 2), so the client and everything
//! above it run unchanged. The board must run by itself for a client
//! ([`VirtualBoard::start_realtime`]); what it sends is read every couple of milliseconds on a
//! thread of the transport's own (so the app's thread is woken only when bytes come). A reset of
//! the board (StcB, settings + key 67) takes it off the bus like a cable pulled: [`Transport::lost`]
//! completes and a new transport connects after. A write is a USB host's bulk OUT transfer: done
//! when the board has taken every byte, cancelled at its timeout (as striso-usb's): the board's
//! flash erases hold its console as the real one's do, so a write the real board would fail fails
//! here too.
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::channel::{mpsc, oneshot};
use futures::future::{LocalBoxFuture, Shared};
use striso_proto::protocol::Cmd;
use striso_proto::rt::Rt;
use striso_proto::{Transport, UsbError, UsbErrorCode};

use crate::board::VirtualBoard;

/// Writes `length` bytes with `write_from` ([`VirtualBoard::console_write`] from an offset: how far
/// it got, -1 when the board is gone). A piece the board's console can't hold now is written again
/// after `retry`, as the board drains; `stall` without progress is an error. Ok(false): the board is
/// gone.
pub async fn write_all(
	rt: &Rt,
	mut write_from: impl FnMut(usize) -> isize,
	length: usize,
	stall: Duration,
	retry: Duration,
) -> Result<bool, String> {
	let mut off = 0usize;
	let mut since = rt.now();
	loop {
		let n = write_from(off);
		if n < 0 {
			return Ok(false);
		}
		let n = n as usize;
		if n >= length {
			return Ok(true);
		}
		if n > off {
			since = rt.now();
		}
		off = n;
		if rt.now() - since > stall {
			return Err(format!("the virtual board's console took nothing for {} s", stall.as_secs()));
		}
		rt.sleep(retry).await;
	}
}

/// The defaults of [`write_all`]: 10 s without progress is an error, a refused piece is tried again
/// every 2 ms. (A write of the transport's looks at its progress as often, and fails after 10 s of
/// the board's time standing still.)
pub const WRITE_STALL: Duration = Duration::from_secs(10);
pub const WRITE_RETRY: Duration = Duration::from_millis(2);

/// `bytes` from `from` in pieces of at most `piece` bytes (a multiple of 4: whole USB-MIDI packets)
/// through `write` (offset, length -> the library's answer: < 0 not attached, 0 the piece not taken
/// now, else taken whole), as sv_console_write and sv_midi_write take them. Returns how far it got
/// (bytes.len(): all of it; less: the piece there was not taken, write the rest later), -1 when the
/// board is not attached.
pub fn write_pieces(bytes: &[u8], from: usize, mut write: impl FnMut(usize, usize) -> i32, piece: usize) -> isize {
	let mut off = from;
	while off < bytes.len() {
		let n = (bytes.len() - off).min(piece);
		let r = write(off, n);
		if r < 0 {
			return -1;
		}
		if r == 0 {
			return off as isize;
		}
		off += n;
	}
	off as isize
}

/// One write to the board's console as a USB host's bulk OUT transfer: the host takes the bytes
/// (sv_console_write: a piece its buffer can't hold now is tried again), and it is done when the
/// board has taken every one (sv_console_unsent 0). At `timeout` what the board has not taken is
/// dropped (sv_console_cancel) and it is an error, as a transfer cancelled at its timeout. The
/// timeout counts the board's own time: a real board's USB takes bytes as its time passes, and a
/// virtual board's time falls behind the clock while its host is busy (a reset loads its library
/// again); a board whose time stands still for [`WRITE_STALL`] is an error too. Ok(false): the
/// board is gone (off the bus before the host had every byte).
async fn transfer(rt: &Rt, board: &VirtualBoard, bytes: &[u8], timeout: Duration) -> Result<bool, String> {
	let board_ms = |frames: u64| Duration::from_millis(frames * 1000 / 48000);
	let t0 = board.time_frames();
	let (mut seen, mut seen_at) = (t0, rt.now());
	let mut at = 0usize;
	loop {
		let n = board.console_write(bytes, at);
		if n < 0 {
			return Ok(false);
		}
		at = n as usize;
		// off the bus once the host had every byte: the reset or the bootloader those bytes asked
		// for (the board acts on bytes it has taken); before that, the board is gone
		let Some(unsent) = board.console_unsent() else { return Ok(at == bytes.len()) };
		if at == bytes.len() && unsent == 0 {
			return Ok(true);
		}
		let now = board.time_frames();
		if now != seen {
			(seen, seen_at) = (now, rt.now());
		}
		let late = board_ms(now.saturating_sub(t0)) >= timeout;
		if late || rt.now() - seen_at >= WRITE_STALL {
			let _ = board.console_cancel();
			return Err(if late {
				format!("the virtual board took {} of {} bytes in {} ms", at - unsent, bytes.len(), timeout.as_millis())
			} else {
				format!("the virtual board's time stood still for {} s", WRITE_STALL.as_secs())
			});
		}
		rt.sleep(WRITE_RETRY).await;
	}
}

/// What the reader thread and the app's side share.
struct Shared_ {
	open: AtomicBool,
	lost: Mutex<Option<oneshot::Sender<UsbError>>>,
}

impl Shared_ {
	/// The board went away: the lost future completes (once), the transport closes.
	fn gone(&self) {
		self.open.store(false, Ordering::SeqCst);
		if let Some(tx) = self.lost.lock().unwrap_or_else(|e| e.into_inner()).take() {
			let _ = tx.send(UsbError::unplugged());
		}
	}
}

/// The console of a [`VirtualBoard`] as a [`Transport`] (see the module's doc).
pub struct VirtualBoardTransport {
	board: VirtualBoard,
	rt: Rt,
	poll: Duration,
	shared: Arc<Shared_>,
	lost: Shared<oneshot::Receiver<UsbError>>,
	data_tx: mpsc::UnboundedSender<Vec<u8>>,
	data_rx: RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
	generation: std::cell::Cell<u32>,
}

impl VirtualBoardTransport {
	/// The console read every 2 ms.
	pub fn new(board: VirtualBoard, rt: Rt) -> Self {
		Self::with_poll(board, rt, Duration::from_millis(2))
	}

	pub fn with_poll(board: VirtualBoard, rt: Rt, poll: Duration) -> Self {
		let (tx, rx) = oneshot::channel();
		let (data_tx, data_rx) = mpsc::unbounded();
		Self {
			board,
			rt,
			poll,
			shared: Arc::new(Shared_ { open: AtomicBool::new(false), lost: Mutex::new(Some(tx)) }),
			lost: rx.shared(),
			data_tx,
			data_rx: RefCell::new(Some(data_rx)),
			generation: std::cell::Cell::new(0),
		}
	}

	pub fn board(&self) -> &VirtualBoard {
		&self.board
	}

	pub fn is_open(&self) -> bool {
		self.shared.open.load(Ordering::SeqCst)
	}
}

impl Transport for VirtualBoardTransport {
	fn label(&self) -> String {
		"Striso (virtual board)".into()
	}

	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.data_rx.borrow_mut().take().expect("the transport's data is taken once")
	}

	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		let l = self.lost.clone();
		async move {
			match l.await {
				Ok(e) => e,
				// closed: it never completes
				Err(_) => futures::future::pending().await,
			}
		}
		.boxed_local()
	}

	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let r = (|| {
			if self.is_open() {
				return Ok(());
			}
			if self.board.disposed() || !self.board.attached() {
				return Err(UsbError::new(
					UsbErrorCode::Unplugged,
					"The virtual board is not on USB (it is starting, or in its bootloader).",
				));
			}
			let generation = self.board.usb_generation();
			self.generation.set(generation);
			self.board.console_read(); // what it sent before we came, as a real host would never see it
			self.shared.open.store(true, Ordering::SeqCst);
			let (board, shared, tx, poll) = (self.board.clone(), self.shared.clone(), self.data_tx.clone(), self.poll);
			std::thread::Builder::new()
				.name("striso-virtual-console".into())
				.spawn(move || {
					while shared.open.load(Ordering::SeqCst) {
						std::thread::sleep(poll);
						if !shared.open.load(Ordering::SeqCst) {
							break;
						}
						if board.disposed() || !board.attached() || board.usb_generation() != generation {
							shared.gone();
							break;
						}
						match board.console_read() {
							None => {
								shared.gone();
								break;
							}
							Some(b) if !b.is_empty() => {
								if tx.unbounded_send(b).is_err() {
									break;
								}
							}
							_ => {}
						}
					}
				})
				.map_err(|e| UsbError::new(UsbErrorCode::Other, format!("the virtual board's console reader did not start: {e}")))?;
			Ok(())
		})();
		futures::future::ready(r).boxed_local()
	}

	fn write(&self, bytes: Vec<u8>, timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let (board, shared, rt) = (self.board.clone(), self.shared.clone(), self.rt.clone());
		async move {
			if !shared.open.load(Ordering::SeqCst) {
				return Err(UsbError::new(UsbErrorCode::Other, "not connected"));
			}
			match transfer(&rt, &board, &bytes, timeout).await {
				Ok(true) => Ok(()),
				Ok(false) => {
					shared.gone();
					Err(UsbError::unplugged())
				}
				Err(e) => Err(UsbError::new(UsbErrorCode::Io, e)),
			}
		}
		.boxed_local()
	}

	fn close(&self) -> LocalBoxFuture<'static, ()> {
		if self.is_open() && !self.board.disposed() && self.board.attached() {
			self.board.console_write(&Cmd::stream_off(), 0);
		}
		// the reader stops at its next look; the lost future never completes now
		self.shared.open.store(false, Ordering::SeqCst);
		self.shared.lost.lock().unwrap_or_else(|e| e.into_inner()).take();
		futures::future::ready(()).boxed_local()
	}
}
