//! A byte transport to the board: the USB console (striso-usb, nusb), the virtual board
//! (striso-virtual), or a test double. The client (client.rs) holds one as `Rc<dyn Transport>`.
use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

use futures::FutureExt;
use futures::channel::{mpsc, oneshot};
use futures::future::{LocalBoxFuture, Shared};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UsbErrorCode {
	Busy,
	Denied,
	Unplugged,
	Io,
	NoDriver,
	/// Not connected: before the open, after an unplug or a close (a write that found no
	/// connection; the unplug itself is [`UsbErrorCode::Unplugged`]).
	Closed,
	Other,
}

/// Why a connection could not open, or ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbError {
	pub code: UsbErrorCode,
	pub message: String,
}

impl UsbError {
	pub fn new(code: UsbErrorCode, message: impl Into<String>) -> Self {
		Self { code, message: message.into() }
	}

	pub fn busy() -> Self {
		Self::new(
			UsbErrorCode::Busy,
			"Device busy: another program holds the Striso. Close the striso tool (the firmware's tools/striso), the browser version or another Striso Live, and connect again.",
		)
	}

	pub fn denied() -> Self {
		Self::new(
			UsbErrorCode::Denied,
			"Access denied. Close the striso tool or any other program using the Striso; if this persists, check that WinUSB is installed for interface 2.",
		)
	}

	pub fn unplugged() -> Self {
		Self::new(UsbErrorCode::Unplugged, "The Striso was unplugged.")
	}

	pub fn closed() -> Self {
		Self::new(UsbErrorCode::Closed, "not connected")
	}
}

impl fmt::Display for UsbError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.message)
	}
}

impl std::error::Error for UsbError {}

/// The end of a connection as a transport's own threads see it ([`Transport::lost`]): the
/// threads hold the [`Lost`] (it is Send) and say [`Lost::lose`]; the transport hands out
/// [`LostWait::wait`]. It completes once; after [`Lost::disarm`] (a close) it never completes.
pub struct Lost(Mutex<Option<oneshot::Sender<UsbError>>>);

/// The waiting side of a [`Lost`].
#[derive(Clone)]
pub struct LostWait(Shared<oneshot::Receiver<UsbError>>);

impl Lost {
	pub fn new() -> (Lost, LostWait) {
		let (tx, rx) = oneshot::channel();
		(Lost(Mutex::new(Some(tx))), LostWait(rx.shared()))
	}

	/// The connection ended: the wait completes with `e` (only the first time).
	pub fn lose(&self, e: UsbError) {
		if let Some(tx) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
			let _ = tx.send(e);
		}
	}

	/// Closed on purpose: the wait never completes.
	pub fn disarm(&self) {
		self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
	}
}

impl LostWait {
	pub fn wait(&self) -> LocalBoxFuture<'static, UsbError> {
		let l = self.0.clone();
		async move {
			match l.await {
				Ok(e) => e,
				// disarmed: it never completes
				Err(_) => futures::future::pending().await,
			}
		}
		.boxed_local()
	}
}

/// A write's longest time, but for a payload the board may hold up: it takes a command's bytes
/// within milliseconds.
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

/// The bytes to and from a board's console. Everything happens on the runtime's thread (rt.rs);
/// an implementation that reads on a thread of its own sends what it reads through the channel
/// [`Transport::take_data`] gives.
pub trait Transport {
	/// For the log and the status: "USB 1-4", "virtual".
	fn label(&self) -> String;

	/// The bytes from the board, as they arrive, from [`Transport::open`] on. Taken once, by the
	/// client.
	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>>;

	/// Completes once when the connection is lost (unplug, I/O error); never after
	/// [`Transport::close`].
	fn lost(&self) -> LocalBoxFuture<'static, UsbError>;

	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>>;

	/// Done when the board has taken every byte (a USB bulk OUT transfer); an error when that takes
	/// longer than `timeout`, and what it had not taken is dropped. [`WRITE_TIMEOUT`], but for a
	/// payload the board holds up (an engine install: the slot's erase holds its console for up to
	/// 2.2 s while its queue is full).
	fn write(&self, bytes: Vec<u8>, timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>>;

	/// The interface released, the device closed: nothing more is written (what the board must
	/// hear before, the stream off among it, is the client's: [`StrisoClient::disconnect`]).
	///
	/// [`StrisoClient::disconnect`]: crate::client::StrisoClient::disconnect
	fn close(&self) -> LocalBoxFuture<'static, ()>;
}
