//! The Striso's USB console (interface 2, bulk 0x02 / 0x82) on nusb: the presence probe and a
//! [`Transport`] per connection (nusb: pure Rust on WinUSB, IOKit and usbfs).
//!
//! A connection runs on two threads of its own, so nothing here blocks the app's thread:
//! - the reader keeps 16 bulk IN transfers of one packet in flight (as the web app's WebUSB reads
//!   did), and sends what arrives to the app's thread in batches, with when it arrived;
//! - the writer runs the writes in order, each one a bulk OUT transfer, cancelled at the write's
//!   timeout ([`Transport::write`]).
//!
//! Windows needs the WinUSB driver on interface 2 (the board asks for it itself; Zadig sets it),
//! macOS and Linux need nothing.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc as std_mpsc};
use std::time::{Duration, Instant};

use futures::FutureExt;
use futures::channel::{mpsc, oneshot};
use futures::future::LocalBoxFuture;
use nusb::transfer::{Buffer, Bulk, In, Out, TransferError};
use nusb::{ErrorKind, MaybeFuture};
use striso_proto::protocol::{Cmd, Usb};
use striso_proto::transport::{Lost, LostWait, WRITE_TIMEOUT};
use striso_proto::{Transport, UsbError, UsbErrorCode};

/// Bulk IN transfers kept in flight while connected.
const READS_IN_FLIGHT: usize = 16;

/// Halts of the IN endpoint in a row (each cleared, the reads started again) before the
/// connection counts as lost. (On Windows WinUSB reports a transaction error, a marginal cable or a
/// hub reset, as a halt too.)
const STALLS_IN_A_ROW: u32 = 3;

/// The process's monotonic clock in microseconds (from its first use), for latency measurements:
/// when bytes arrived ([`UsbTransport::take_timed_data`]), when a write was submitted and when it
/// completed ([`UsbTransport::write_timed`]).
pub fn now_micros() -> u64 {
	static T0: OnceLock<Instant> = OnceLock::new();
	T0.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// Why opening or using the board failed, before it becomes a [`UsbError`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireError {
	Busy,
	Denied,
	Unplugged,
	Io,
	NoDriver,
	NotFound,
	Other,
}

/// A [`WireError`] and its detail as the client sees it.
pub fn usb_error(code: WireError, message: &str) -> UsbError {
	match code {
		WireError::Busy => UsbError::new(UsbErrorCode::Busy, format!("{} ({message})", UsbError::busy().message)),
		WireError::Denied => UsbError::new(UsbErrorCode::Denied, format!("{} ({message})", UsbError::denied().message)),
		WireError::Unplugged => UsbError::unplugged(),
		WireError::NoDriver => UsbError::new(
			UsbErrorCode::NoDriver,
			format!("The Striso\u{2019}s USB interface has no usable driver (USB: {message}). On Windows it needs WinUSB on interface 2."),
		),
		WireError::NotFound => UsbError::new(UsbErrorCode::Other, message),
		WireError::Io => UsbError::new(UsbErrorCode::Io, format!("USB error: {message}")),
		WireError::Other => UsbError::new(UsbErrorCode::Other, format!("USB error: {message}")),
	}
}

/// What an open or claim error means for the user. `windows`: WinUSB refuses a handle another
/// program holds with "access denied" (nusb reports it as an OS error), which is a busy board
/// there; elsewhere a refused permission is a permission.
pub fn open_error(kind: ErrorKind, os_error: Option<u32>, windows: bool) -> WireError {
	match kind {
		ErrorKind::Busy => WireError::Busy,
		ErrorKind::Disconnected => WireError::Unplugged,
		ErrorKind::PermissionDenied => {
			if windows {
				WireError::Busy
			} else {
				WireError::Denied
			}
		}
		ErrorKind::Unsupported | ErrorKind::NotFound => WireError::NoDriver,
		// ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION: another program has the interface open
		_ if windows && matches!(os_error, Some(5) | Some(32)) => WireError::Busy,
		_ => WireError::Other,
	}
}

/// What a transfer that ended means: the board gone, or an I/O error.
pub fn transfer_lost(e: TransferError) -> WireError {
	match e {
		TransferError::Disconnected | TransferError::Fault => WireError::Unplugged,
		_ => WireError::Io,
	}
}

/// Where the board is on the bus, for the log: "bus 1 port 4.2 address 7".
pub fn where_text(bus: &str, ports: &[u8], address: u8) -> String {
	let p: Vec<String> = ports.iter().map(|x| x.to_string()).collect();
	format!("bus {bus} port {} address {address}", p.join("."))
}

/// A Striso on USB, or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeResult {
	pub present: bool,
	pub where_: String,
	pub took: Duration,
}

impl ProbeResult {
	fn none() -> Self {
		Self { present: false, where_: String::new(), took: Duration::ZERO }
	}
}

fn find() -> Result<Option<nusb::DeviceInfo>, nusb::Error> {
	Ok(nusb::list_devices().wait()?.find(|d| d.vendor_id() == Usb::VENDOR_ID && d.product_id() == Usb::PRODUCT_ID))
}

fn where_of(d: &nusb::DeviceInfo) -> String {
	#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
	{
		where_text(d.bus_id(), d.port_chain(), d.device_address())
	}
	#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
	{
		let _ = d;
		String::new()
	}
}

/// Is a Striso on USB? Enumeration only: nothing is opened. Blocking (milliseconds): see
/// [`UsbService::probe`] for the app's thread.
pub fn probe_blocking() -> ProbeResult {
	let t0 = Instant::now();
	match find() {
		Ok(Some(d)) => ProbeResult { present: true, where_: where_of(&d), took: t0.elapsed() },
		_ => ProbeResult { took: t0.elapsed(), ..ProbeResult::none() },
	}
}

/// The app's USB: one connection at a time, and the presence probe.
#[derive(Clone, Default)]
pub struct UsbService {
	/// A connection is open (or opening) through this service.
	busy: Arc<AtomicBool>,
	disposed: Arc<AtomicBool>,
}

impl UsbService {
	pub fn new() -> Self {
		Self::default()
	}

	/// Is a Striso on USB? (Enumeration only, on a thread of its own: nothing is opened.)
	pub fn probe(&self) -> LocalBoxFuture<'static, ProbeResult> {
		if self.disposed.load(Ordering::SeqCst) {
			return futures::future::ready(ProbeResult::none()).boxed_local();
		}
		let (tx, rx) = oneshot::channel();
		let spawned = std::thread::Builder::new().name("striso-usb-probe".into()).spawn(move || {
			let _ = tx.send(probe_blocking());
		});
		async move {
			if spawned.is_err() {
				return ProbeResult::none();
			}
			rx.await.unwrap_or_else(|_| ProbeResult::none())
		}
		.boxed_local()
	}

	/// A transport for the next connection.
	pub fn transport(&self) -> UsbTransport {
		UsbTransport::new(self.clone())
	}

	/// No more connections from this service (an open one is closed by its owner first).
	pub fn dispose(&self) {
		self.disposed.store(true, Ordering::SeqCst);
	}
}

/// A write for the writer thread: the bytes, its longest time, and where its result goes (when it
/// was submitted and when it completed, or the error).
type WriteJob = (Vec<u8>, Duration, oneshot::Sender<Result<(u64, u64), UsbError>>);

/// What the threads and the app's side of one connection share.
struct Conn {
	open: AtomicBool,
	closing: AtomicBool,
	lost: Lost,
}

impl Conn {
	/// The connection ended (unplug, I/O error): the lost future completes, once.
	fn lose(&self, e: UsbError) {
		self.open.store(false, Ordering::SeqCst);
		self.lost.lose(e);
	}

	/// Closed on purpose: the reader stops (and with it the writer; the interface and the
	/// service's claim are let go on the reader's thread), the lost future never completes.
	fn end(&self) {
		self.closing.store(true, Ordering::SeqCst);
		self.open.store(false, Ordering::SeqCst);
		self.lost.disarm();
	}
}

/// Ends a connection when dropped: a close whose future is dropped part way (a caller's timeout)
/// still ends it.
struct EndOnDrop(Arc<Conn>);

impl Drop for EndOnDrop {
	fn drop(&mut self) {
		self.0.end();
	}
}

type TimedTx = Arc<Mutex<Option<mpsc::UnboundedSender<(Vec<u8>, u64)>>>>;

/// One connection to the Striso (see the crate's doc). The service's claim (one connection at a
/// time) is held from [`Transport::open`] until the reader's thread has let go of the interface;
/// closing, or dropping the transport, ends the connection.
pub struct UsbTransport {
	service: UsbService,
	conn: Arc<Conn>,
	lost_wait: LostWait,
	data_tx: mpsc::UnboundedSender<Vec<u8>>,
	data_rx: RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
	timed: TimedTx,
	writer: RefCell<Option<std_mpsc::Sender<WriteJob>>>,
	/// the reader (and with it the writer) finished, the interface released
	done: RefCell<Option<oneshot::Receiver<()>>>,
	where_: Rc<RefCell<String>>,
	open_took: Rc<Cell<Duration>>,
	owns: Cell<bool>,
}

impl UsbTransport {
	fn new(service: UsbService) -> Self {
		let (lost, lost_wait) = Lost::new();
		let (data_tx, data_rx) = mpsc::unbounded();
		Self {
			service,
			conn: Arc::new(Conn { open: AtomicBool::new(false), closing: AtomicBool::new(false), lost }),
			lost_wait,
			data_tx,
			data_rx: RefCell::new(Some(data_rx)),
			timed: Arc::new(Mutex::new(None)),
			writer: RefCell::new(None),
			done: RefCell::new(None),
			where_: Rc::new(RefCell::new(String::new())),
			open_took: Rc::new(Cell::new(Duration::ZERO)),
			owns: Cell::new(false),
		}
	}

	/// Where the board is on the bus (once open).
	pub fn where_(&self) -> String {
		self.where_.borrow().clone()
	}

	/// How long the open took on its thread (find, open, claim, the reads started).
	pub fn open_took(&self) -> Duration {
		self.open_took.get()
	}

	pub fn is_open(&self) -> bool {
		self.conn.open.load(Ordering::SeqCst)
	}

	/// What arrives, with when it arrived on the reader thread ([`now_micros`]), for latency
	/// measurements; from now on, besides [`Transport::take_data`].
	pub fn take_timed_data(&self) -> mpsc::UnboundedReceiver<(Vec<u8>, u64)> {
		let (tx, rx) = mpsc::unbounded();
		*self.timed.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
		rx
	}

	/// [`Transport::write`], returning when the writer submitted the transfer and when it completed
	/// ([`now_micros`]; the OUT packets were on the bus in between).
	pub fn write_timed(&self, bytes: Vec<u8>, timeout: Duration) -> LocalBoxFuture<'static, Result<(u64, u64), UsbError>> {
		let not = || futures::future::ready(Err(UsbError::new(UsbErrorCode::Other, "not connected"))).boxed_local();
		if !self.is_open() {
			return not();
		}
		let Some(w) = self.writer.borrow().clone() else { return not() };
		let (tx, rx) = oneshot::channel();
		if w.send((bytes, timeout, tx)).is_err() {
			return futures::future::ready(Err(usb_error(WireError::Unplugged, "not connected"))).boxed_local();
		}
		async move { rx.await.unwrap_or_else(|_| Err(usb_error(WireError::Unplugged, "not connected"))) }.boxed_local()
	}
}

/// Opens the board on this thread: find, open, claim interface 2.
fn open_board() -> Result<(nusb::Interface, String), (WireError, String)> {
	let windows = cfg!(windows);
	let info = match find() {
		Ok(Some(d)) => d,
		Ok(None) => return Err((WireError::NotFound, "No Striso found on USB.".into())),
		Err(e) => return Err((open_error(e.kind(), e.os_error(), windows), format!("{e} on list"))),
	};
	let where_ = where_of(&info);
	let dev = info.open().wait().map_err(|e| (open_error(e.kind(), e.os_error(), windows), format!("{e} on open")))?;
	// Linux: a kernel driver bound to the interface is let go (libusb's auto-detach)
	let claimed =
		if cfg!(target_os = "linux") { dev.detach_and_claim_interface(Usb::IFACE).wait() } else { dev.claim_interface(Usb::IFACE).wait() };
	let iface = claimed.map_err(|e| {
		let code = match open_error(e.kind(), e.os_error(), windows) {
			// a claim refused for access is another program holding it
			WireError::Denied => WireError::Busy,
			c => c,
		};
		(code, format!("{e} on claim"))
	})?;
	Ok((iface, where_))
}

/// The reader: 16 IN transfers in flight, what arrives sent on in batches, until the connection
/// closes or the board goes.
fn read_loop(mut ep: nusb::Endpoint<Bulk, In>, conn: Arc<Conn>, data: mpsc::UnboundedSender<Vec<u8>>, timed: TimedTx) {
	let fill = |ep: &mut nusb::Endpoint<Bulk, In>| {
		while ep.pending() < READS_IN_FLIGHT {
			let b = ep.allocate(Usb::PACKET);
			ep.submit(b);
		}
	};
	fill(&mut ep);
	let mut lost: Option<(WireError, String)> = None;
	let mut stalls = 0;
	while !conn.closing.load(Ordering::SeqCst) {
		let Some(first) = ep.wait_next_complete(Duration::from_millis(20)) else { continue };
		let at = now_micros();
		let mut batch = Vec::new();
		let mut next = Some(first);
		while let Some(done) = next.take() {
			match done.status {
				Ok(()) => {
					stalls = 0;
					batch.extend_from_slice(&done.buffer[..done.actual_len.min(done.buffer.len())]);
					let mut b = done.buffer;
					b.clear();
					b.set_requested_len(Usb::PACKET);
					ep.submit(b);
				}
				Err(TransferError::Stall) => {
					stalls += 1;
					if stalls > STALLS_IN_A_ROW {
						lost = Some((WireError::Io, "read ended: the endpoint stays halted".into()));
						break;
					}
					// a halt is cleared with no transfer pending: every one back first (what had
					// arrived kept), then the reads started again
					ep.cancel_all();
					let t0 = Instant::now();
					while ep.pending() > 0 && t0.elapsed() < Duration::from_secs(1) {
						if let Some(d) = ep.wait_next_complete(Duration::from_millis(10))
							&& d.status.is_ok()
						{
							batch.extend_from_slice(&d.buffer[..d.actual_len.min(d.buffer.len())]);
						}
					}
					if ep.clear_halt().wait().is_err() {
						lost = Some((WireError::Io, "read ended: the halt could not be cleared".into()));
						break;
					}
					fill(&mut ep);
					break;
				}
				Err(TransferError::Cancelled) if conn.closing.load(Ordering::SeqCst) => {}
				Err(e) => {
					lost = Some((transfer_lost(e), format!("read ended: {e}")));
					break;
				}
			}
			next = ep.wait_next_complete(Duration::ZERO);
		}
		if !batch.is_empty() && conn.open.load(Ordering::SeqCst) {
			if let Some(t) = timed.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
				let _ = t.unbounded_send((batch.clone(), at));
			}
			let _ = data.unbounded_send(batch);
		}
		if lost.is_some() {
			break;
		}
	}
	// every transfer back before the endpoint goes (and with the interface, the claim)
	ep.cancel_all();
	let t0 = Instant::now();
	while ep.pending() > 0 && t0.elapsed() < Duration::from_secs(1) {
		ep.wait_next_complete(Duration::from_millis(10));
	}
	if let Some((code, msg)) = lost
		&& !conn.closing.load(Ordering::SeqCst)
	{
		conn.lose(usb_error(code, &msg));
	}
}

/// The writer: each write one OUT transfer, in order.
fn write_loop(mut ep: nusb::Endpoint<Bulk, Out>, conn: Arc<Conn>, jobs: std_mpsc::Receiver<WriteJob>) {
	while let Ok((bytes, timeout, reply)) = jobs.recv() {
		if !conn.open.load(Ordering::SeqCst) && !conn.closing.load(Ordering::SeqCst) {
			let _ = reply.send(Err(usb_error(WireError::Unplugged, "not connected")));
			continue;
		}
		let at = now_micros();
		let done = ep.transfer_blocking(Buffer::from(bytes), timeout);
		let r = match done.status {
			Ok(()) => Ok((at, now_micros())),
			Err(e) => {
				let code = transfer_lost(e);
				// a halted OUT endpoint takes nothing until the halt is cleared (no transfer is
				// pending here: one write at a time); one that can't be cleared is a lost connection
				let stuck = e == TransferError::Stall && ep.clear_halt().wait().is_err();
				let err = usb_error(code, &format!("write ended: {e}"));
				if (code == WireError::Unplugged || stuck) && !conn.closing.load(Ordering::SeqCst) {
					conn.lose(err.clone());
				}
				Err(err)
			}
		};
		let _ = reply.send(r);
	}
}

impl Transport for UsbTransport {
	fn label(&self) -> String {
		let w = self.where_.borrow();
		if w.is_empty() { "Striso (USB)".into() } else { format!("Striso (USB, {w})") }
	}

	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.data_rx.borrow_mut().take().expect("the transport's data is taken once")
	}

	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		self.lost_wait.wait()
	}

	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let ready = |r| futures::future::ready(r).boxed_local();
		if self.is_open() {
			return ready(Ok(()));
		}
		if self.service.disposed.load(Ordering::SeqCst) {
			return ready(Err(usb_error(WireError::Other, "USB service stopped")));
		}
		if self.service.busy.swap(true, Ordering::SeqCst) {
			return ready(Err(UsbError::new(UsbErrorCode::Busy, "Striso Live already has the Striso open.")));
		}
		self.owns.set(true);
		let (conn, data, timed) = (self.conn.clone(), self.data_tx.clone(), self.timed.clone());
		// the reader's thread owns the claim from here: it lets go of it when it has let go of the
		// interface, however the connection ended
		let claim = self.service.busy.clone();
		let (opened_tx, opened_rx) = oneshot::channel::<Result<(String, Duration), UsbError>>();
		let (job_tx, job_rx) = std_mpsc::channel::<WriteJob>();
		let (done_tx, done_rx) = oneshot::channel::<()>();
		*self.writer.borrow_mut() = Some(job_tx);
		*self.done.borrow_mut() = Some(done_rx);
		let spawned = std::thread::Builder::new().name("striso-usb-read".into()).spawn(move || {
			let t0 = Instant::now();
			let started = (|| {
				let (iface, where_) = open_board().map_err(|(code, msg)| usb_error(code, &msg))?;
				let ep_in = iface
					.endpoint::<Bulk, In>(Usb::EP_IN)
					.map_err(|e| usb_error(WireError::Io, &format!("could not start reading: {e}")))?;
				let ep_out = iface
					.endpoint::<Bulk, Out>(Usb::EP_OUT)
					.map_err(|e| usb_error(WireError::Io, &format!("could not start writing: {e}")))?;
				conn.open.store(true, Ordering::SeqCst);
				let c2 = conn.clone();
				let writer = std::thread::Builder::new().name("striso-usb-write".into()).spawn(move || write_loop(ep_out, c2, job_rx));
				let writer = writer.map_err(|_| {
					conn.open.store(false, Ordering::SeqCst);
					usb_error(WireError::Other, "the USB writer did not start")
				})?;
				Ok::<_, UsbError>((iface, where_, ep_in, writer))
			})();
			let (iface, where_, ep_in, writer) = match started {
				Ok(x) => x,
				Err(e) => {
					claim.store(false, Ordering::SeqCst);
					let _ = opened_tx.send(Err(e));
					let _ = done_tx.send(());
					return;
				}
			};
			let _ = opened_tx.send(Ok((where_, t0.elapsed())));
			read_loop(ep_in, conn.clone(), data, timed);
			// open while the reader runs (a close while the board was opening set it false before)
			conn.open.store(false, Ordering::SeqCst);
			// the writer ends when the transport drops its end of the queue (close)
			let _ = writer.join();
			drop(iface);
			claim.store(false, Ordering::SeqCst);
			let _ = done_tx.send(());
		});
		let busy = self.service.busy.clone();
		if spawned.is_err() {
			busy.store(false, Ordering::SeqCst);
			self.owns.set(false);
			return ready(Err(usb_error(WireError::Other, "the USB reader did not start")));
		}
		let (where_cell, took_cell) = (self.where_.clone(), self.open_took.clone());
		async move {
			match opened_rx.await {
				Ok(Ok((w, took))) => {
					*where_cell.borrow_mut() = w;
					took_cell.set(took);
					Ok(())
				}
				Ok(Err(e)) => Err(e),
				// the reader's thread ended without a word (a panic): nothing holds the claim
				Err(_) => {
					busy.store(false, Ordering::SeqCst);
					Err(usb_error(WireError::Other, "the USB reader stopped"))
				}
			}
		}
		.boxed_local()
	}

	fn write(&self, bytes: Vec<u8>, timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let f = self.write_timed(bytes, timeout);
		async move { f.await.map(|_| ()) }.boxed_local()
	}

	fn close(&self) -> LocalBoxFuture<'static, ()> {
		if !self.owns.get() {
			self.conn.open.store(false, Ordering::SeqCst);
			return futures::future::ready(()).boxed_local();
		}
		self.owns.set(false);
		// the board keeps streaming into its queue otherwise
		let off = if self.is_open() { Some(self.write_timed(Cmd::stream_off(), WRITE_TIMEOUT)) } else { None };
		// the lost future never completes now
		self.conn.lost.disarm();
		// ended after the stream-off went out, or when this future is dropped before
		let end = EndOnDrop(self.conn.clone());
		let writer = self.writer.borrow_mut().take();
		let done = self.done.borrow_mut().take();
		async move {
			if let Some(off) = off {
				let _ = off.await;
			}
			drop(end);
			drop(writer);
			if let Some(d) = done {
				let _ = d.await;
			}
		}
		.boxed_local()
	}
}

impl Drop for UsbTransport {
	/// A transport dropped without a close ends its connection: the reader stops and lets go of
	/// the interface and the claim.
	fn drop(&mut self) {
		if self.owns.get() {
			self.conn.end();
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn open_errors_mean_what_the_user_can_do() {
		assert_eq!(open_error(ErrorKind::Busy, None, false), WireError::Busy);
		assert_eq!(open_error(ErrorKind::Disconnected, None, true), WireError::Unplugged);
		assert_eq!(open_error(ErrorKind::PermissionDenied, None, true), WireError::Busy);
		assert_eq!(open_error(ErrorKind::PermissionDenied, None, false), WireError::Denied);
		assert_eq!(open_error(ErrorKind::Unsupported, None, true), WireError::NoDriver, "Windows: interface 2 without WinUSB");
		assert_eq!(open_error(ErrorKind::NotFound, None, false), WireError::NoDriver);
		assert_eq!(open_error(ErrorKind::Other, Some(5), true), WireError::Busy, "WinUSB's access denied: another program");
		assert_eq!(open_error(ErrorKind::Other, Some(32), true), WireError::Busy);
		assert_eq!(open_error(ErrorKind::Other, Some(5), false), WireError::Other);
		assert_eq!(open_error(ErrorKind::Other, None, true), WireError::Other);
	}

	#[test]
	fn transfers_that_end_say_whether_the_board_is_gone() {
		assert_eq!(transfer_lost(TransferError::Disconnected), WireError::Unplugged);
		assert_eq!(transfer_lost(TransferError::Fault), WireError::Unplugged);
		assert_eq!(transfer_lost(TransferError::Stall), WireError::Io);
		assert_eq!(transfer_lost(TransferError::Unknown(31)), WireError::Io);
	}

	#[test]
	fn the_errors_read_as_the_app_has_them() {
		let b = usb_error(WireError::Busy, "interface is already claimed on claim");
		assert_eq!(b.code, UsbErrorCode::Busy);
		assert!(b.message.starts_with("Device busy: another program holds the Striso."));
		assert!(b.message.ends_with("(interface is already claimed on claim)"));
		assert_eq!(usb_error(WireError::Denied, "x").code, UsbErrorCode::Denied);
		assert_eq!(usb_error(WireError::Unplugged, "x"), UsbError::unplugged());
		let d = usb_error(WireError::NoDriver, "incompatible driver");
		assert_eq!(d.code, UsbErrorCode::NoDriver);
		assert!(d.message.contains("WinUSB on interface 2"));
		assert_eq!(
			usb_error(WireError::NotFound, "No Striso found on USB."),
			UsbError::new(UsbErrorCode::Other, "No Striso found on USB.")
		);
		assert_eq!(usb_error(WireError::Io, "read ended"), UsbError::new(UsbErrorCode::Io, "USB error: read ended"));
		assert_eq!(usb_error(WireError::Other, "y"), UsbError::new(UsbErrorCode::Other, "USB error: y"));
	}

	#[test]
	fn where_names_the_bus_the_ports_and_the_address() {
		assert_eq!(where_text("1", &[4, 2], 7), "bus 1 port 4.2 address 7");
		assert_eq!(where_text("2", &[], 3), "bus 2 port  address 3");
	}

	/// (No device is looked for: a transport that never opened.)
	#[test]
	fn a_transport_before_it_opens() {
		let s = UsbService::new();
		let t = s.transport();
		assert_eq!(t.label(), "Striso (USB)");
		let w = futures::executor::block_on(t.write(vec![1], WRITE_TIMEOUT));
		assert_eq!(w.unwrap_err().message, "not connected");
		futures::executor::block_on(t.close());
		s.dispose();
		let o = futures::executor::block_on(t.open());
		assert_eq!(o.unwrap_err().message, "USB error: USB service stopped");
		assert!(!futures::executor::block_on(futures::future::poll_fn(|cx| std::task::Poll::Ready(t.lost().poll_unpin(cx).is_ready()))));
	}

	#[test]
	fn the_clock_goes_on() {
		let a = now_micros();
		std::thread::sleep(Duration::from_millis(2));
		assert!(now_micros() >= a + 1000);
	}
}
