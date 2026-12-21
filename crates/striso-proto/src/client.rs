//! Striso client over a transport: serialized text commands with reply collection, the binary key
//! stream, throttled and coalesced parameter writes, a stream watchdog.
//!
//! The client lives on the runtime's thread as an `Rc<StrisoClient>` ([`StrisoClient::new`]); its
//! async methods are awaited there. Commands go out one at a time: each waits for its reply lines
//! (its collector says which lines are its own and when it is done), its timeout, or the end of the
//! connection. Writes go out in the order they were asked for.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::rc::{Rc, Weak};
use std::time::Duration;

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};

use crate::board_state::{
	BoardState, HeroKnobs, SettingsLayout, parse_board_state, parse_change_count, parse_heroes, parse_settings_layout,
};
use crate::dials::{DialInfo, dial_list_command, dial_set_command, is_dial_line, parse_dial_list, parse_dial_reply};
use crate::layout::{KeyLayout, is_key_layout_end, is_key_layout_header, is_key_layout_line, parse_key_layout};
use crate::modules::{
	InstallStep, ModuleInstalled, ModuleLine, ModuleSlots, is_module_slot_line, module_erase_command, module_install_head,
	module_slots_command, parse_module_line, parse_module_slots,
};
use crate::presets::{
	OpenReport, PresetCodes, PresetList, PresetReply, PresetText, is_open_line, is_preset_list_line, open_done, parse_open_report,
	parse_preset_list, parse_preset_reply, parse_preset_text, preset_delete_command, preset_list_command, preset_open_command,
	preset_text_command, preset_upload_command, save_as_bytes,
};
use crate::protocol::{
	Cmd, LoadReading, Param, ParamWords, ParamWrite, ParamsHeader, ParserStats, QErr, RangeError, SettingsKeyReply, Src, StreamParser,
	Target, VersionInfo, VoiceEntry, VoiceSelect, command, command_char, pack_set_params, parse_load, parse_param_line,
	parse_params_header, parse_q_err, parse_settings_key_reply, parse_version, parse_voice_line, parse_voice_select, parse_words_header,
	parse_words_line, select_voice_command, settings_key_command,
};
use crate::rt::{Rt, Signal, Task};
use crate::save_touch::parse_config_reply;
use crate::transport::{Transport, UsbError, UsbErrorCode, WRITE_TIMEOUT};
use crate::tuning::{TUNING_KEY_LINE, TuningInfo, parse_tuning_reply, tuning_key_count};
use crate::usb_audio_stats::{UsbAudioStats, is_last_usb_audio_line, is_usb_audio_line, parse_usb_audio_stats, parse_usb_audio_target};
use crate::voice_keys::{VoiceKeyReply, VoiceKeys, parse_voice_key_reply, parse_voice_keys};

/// at most ~60 writes per second per parameter
const PARAM_INTERVAL_MS: i64 = 16;
const STREAM_SILENCE_MS: i64 = 3000;

/// A request's timeout when it names none.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(600);

/// An engine install's longest wait for the board's next progress line
/// ([`StrisoClient::install_module`]): the slot's sector erase holds the console for up to 2.2 s.
pub const INSTALL_STALL: Duration = Duration::from_secs(20);

fn ms(n: u64) -> Duration {
	Duration::from_millis(n)
}

/// A write on a client that is not connected (before connect, after an unplug or a disconnect).
fn not_connected() -> UsbError {
	UsbError::closed()
}

/// What a collector says about a line: not mine, mine and more to come, or mine and done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Take {
	No,
	More,
	Done,
}

/// A request's collector: called with every text line while the request is the current one. It
/// keeps whatever it needs of the lines itself.
pub type Collector = Box<dyn FnMut(&str) -> Take>;

/// How a request ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
	/// Its collector was done with the lines (or no line of its own came for its idle time).
	Done,
	/// Its timeout passed first.
	TimedOut,
	/// The client was not connected, or the connection ended while it waited.
	Closed,
}

/// The lines a request took, and how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
	pub lines: Vec<String>,
	pub end: End,
	/// the number of the request's write among the connection's writes (0: never written): what
	/// the board had been sent before it
	pub written: u64,
}

impl Reply {
	fn ended(end: End, lines: Vec<String>, written: u64) -> Self {
		Self { lines, end, written }
	}

	/// What it read (`got`), else why there is nothing. One rule for every reply: only one that
	/// ended as its collector says (its end line, its count, or its quiet after its lines) is read; a
	/// reply cut short by the timeout or the connection's end is an error, whatever part of it came.
	fn read<T>(&self, got: Option<T>, what: &str) -> Result<T, ClientError> {
		match self.end {
			End::Closed => Err(ClientError::Closed),
			End::TimedOut => Err(ClientError::TimedOut),
			End::Done => got.ok_or_else(|| ClientError::Malformed(what.to_string())),
		}
	}
}

/// Why a request has no answer: the board went away, it did not answer in time, its answer did not
/// read, it refused, or the request can't carry what was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientError {
	/// Not connected (before connect, after an unplug or a disconnect), or the connection ended
	/// while the request waited.
	Closed,
	/// No whole reply within the request's timeout.
	TimedOut,
	/// A reply came that does not read as the firmware writes it (what it was).
	Malformed(String),
	/// The board refused, with its reason.
	Refused(String),
	/// A value the command can't carry.
	Range(RangeError),
}

impl fmt::Display for ClientError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			ClientError::Closed => f.write_str("not connected"),
			ClientError::TimedOut => f.write_str("no reply in time"),
			ClientError::Malformed(what) => write!(f, "a reply that does not read ({what})"),
			ClientError::Refused(why) => write!(f, "refused: {why}"),
			ClientError::Range(e) => write!(f, "{e}"),
		}
	}
}

impl std::error::Error for ClientError {}

impl From<RangeError> for ClientError {
	fn from(e: RangeError) -> Self {
		ClientError::Range(e)
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParamList {
	pub target: Target,
	pub name: String,
	pub count: i32,
	pub params: Vec<Param>,
	/// The parameters (indices) whose latest value the app asked for had not been written to the
	/// board before this request: their values here are older than the app's.
	pub stale: Vec<u8>,
}

/// The current voice's parameters' words (Stcw): its name as in Stcp and a list in Stcp's order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words {
	pub name: String,
	pub words: Vec<ParamWords>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClientDiagnostics {
	pub parser: ParserStats,
	pub rx_bytes: u64,
	pub streaming: bool,
	pub restarts: u64,
	pub since_message: Option<Duration>,
	pub queued: usize,
}

/// A stream message: source, id, the values (an array of 7, reused) and how many of them count.
pub type StreamHandler = Rc<dyn Fn(Src, i32, &[i32], usize)>;

/// Progress of an install: the bytes the board has, of the package's, then its slot being written.
pub type ProgressHandler = Rc<dyn Fn(InstallStep)>;

/// The connect's milestones, for its timing in the log.
pub type TraceHandler = Rc<dyn Fn(&str)>;

struct Request {
	id: u64,
	bytes: Vec<u8>,
	/// sent after `bytes`, a piece at a time ([`Body`])
	body: Option<Body>,
	collect: Option<Collector>,
	timeout: Duration,
	idle: Duration,
	lines: Vec<String>,
	done: Option<oneshot::Sender<Reply>>,
	timer: Option<Task<()>>,
	idle_timer: Option<Task<()>>,
	/// its write's number ([`State::writes`]), once written
	written: u64,
}

/// A request's payload, sent after its command a piece at a time: before each piece the request
/// must still be the current one and `stop` unset (its collector sets it at the board's first
/// error: a payload the board stopped taking must not go on, or the board would read the rest as
/// commands). Stopped, nothing else is sent for [`BODY_QUIET`] (the board drops a payload cut off
/// after 100 ms without a byte), then the request ends. A piece's write waits up to
/// `write_timeout` for the board to take it (the board may hold the payload up: an engine
/// install's erase).
#[derive(Clone)]
pub struct Body {
	pub data: Rc<Vec<u8>>,
	pub piece: usize,
	pub write_timeout: Duration,
	pub stop: Rc<Cell<bool>>,
	/// every piece was sent (the collector may end the request at an error from then on)
	pub sent_all: Rc<Cell<bool>>,
}

impl Body {
	pub fn new(data: Rc<Vec<u8>>, piece: usize, write_timeout: Duration) -> Self {
		Self { data, piece: piece.max(1), write_timeout, stop: Rc::default(), sent_all: Rc::default() }
	}
}

/// How long the console is left quiet after a payload is stopped part way (the board's stale
/// interval, 100 ms, and a margin).
pub const BODY_QUIET: Duration = Duration::from_millis(250);

/// A write for the writer task: bytes and their longest time ([`Transport::write`]; None: only a
/// mark that every earlier write is done), and where its result goes.
struct WriteJob {
	write: Option<(Vec<u8>, Duration)>,
	done: oneshot::Sender<Result<(), UsbError>>,
}

enum ParserEvent {
	Message(Src, i32, [i32; 7], usize),
	Line(String),
}

#[derive(Default)]
struct State {
	open: bool,
	/// [`StrisoClient::connect`] ran: a client connects once (its transport's data is taken once)
	connected: bool,
	/// a disconnect sends what was asked for before it: the writer still writes
	draining: bool,
	streaming: bool,
	ignore_text: bool,
	queue: VecDeque<Request>,
	current: Option<Request>,
	next_id: u64,
	in_flight: usize,
	/// the latest value per parameter, in the order first written
	dirty: Vec<((Target, u8), ParamWrite)>,
	last_sent: HashMap<(Target, u8), i64>,
	/// the writes handed to the writer, counted
	writes: u64,
	/// per parameter: the number of the write that carried its latest value
	param_written: HashMap<(Target, u8), u64>,
	flush_timer: Option<Task<()>>,
	watchdog: Option<Task<()>>,
	rx_bytes: u64,
	sent_params: u64,
	restarts: u64,
	last_message_ms: i64,
	last_bytes_ms: i64,
	stream_sent_ms: i64,
	reader: Option<Task<()>>,
	lost_watch: Option<Task<()>>,
	writer: Option<Task<()>>,
	write_tx: Option<mpsc::UnboundedSender<WriteJob>>,
	/// a request's body is being sent, or was cut off part way less than [`BODY_QUIET`] ago: the
	/// next request waits
	body_busy: bool,
	/// Raw commands (stream controls, parameters or send) cannot split a framed body.
	deferred: Vec<WriteJob>,
	lost_reason: Option<UsbError>,
	/// who waits for `body_busy` to end (a disconnect's last writes)
	body_quiet: Vec<oneshot::Sender<()>>,
}

pub struct StrisoClient {
	pub transport: Rc<dyn Transport>,
	rt: Rt,
	me: Weak<StrisoClient>,
	st: RefCell<State>,
	parser: RefCell<StreamParser>,
	events: Rc<RefCell<Vec<ParserEvent>>>,
	on_stream: RefCell<Option<StreamHandler>>,
	trace: RefCell<Option<TraceHandler>>,
	/// Unsolicited text lines from the board (not replies to a request).
	pub text: Signal<String>,
	pub q_errors: Signal<QErr>,
	/// The connection ended: the reason (None after [`StrisoClient::disconnect`]).
	pub closed: Signal<Option<UsbError>>,
	/// The watchdog asked for the stream again: how long it had been quiet (ms).
	pub restreams: Signal<i64>,
}

impl StrisoClient {
	pub fn new(transport: Rc<dyn Transport>, rt: Rt) -> Rc<Self> {
		Rc::new_cyclic(|me: &Weak<Self>| {
			let events: Rc<RefCell<Vec<ParserEvent>>> = Rc::new(RefCell::new(Vec::new()));
			let (e1, e2) = (events.clone(), events.clone());
			let parser = StreamParser::new(
				Box::new(move |src, id, v, n| {
					let mut a = [0i32; 7];
					a[..v.len().min(7)].copy_from_slice(&v[..v.len().min(7)]);
					e1.borrow_mut().push(ParserEvent::Message(src, id, a, n));
				}),
				Box::new(move |line| e2.borrow_mut().push(ParserEvent::Line(line))),
			);
			let st = State { last_message_ms: -1, last_bytes_ms: -1, stream_sent_ms: -1, ..Default::default() };
			Self {
				transport,
				rt,
				me: me.clone(),
				st: RefCell::new(st),
				parser: RefCell::new(parser),
				events,
				on_stream: RefCell::new(None),
				trace: RefCell::new(None),
				text: Signal::new(),
				q_errors: Signal::new(),
				closed: Signal::new(),
				restreams: Signal::new(),
			}
		})
	}

	/// The runtime it runs on.
	pub fn rt(&self) -> &Rt {
		&self.rt
	}

	/// Every stream message goes here.
	pub fn set_on_stream(&self, f: Option<StreamHandler>) {
		*self.on_stream.borrow_mut() = f;
	}

	/// The connect's milestones, for its timing in the log.
	pub fn set_trace(&self, f: Option<TraceHandler>) {
		*self.trace.borrow_mut() = f;
	}

	/// Connected.
	pub fn is_open(&self) -> bool {
		self.st.borrow().open
	}

	/// A command is under way (sent or queued) or a write is not done: what was asked of the board
	/// has not all happened yet.
	pub fn busy(&self) -> bool {
		let st = self.st.borrow();
		st.current.is_some() || !st.queue.is_empty() || !st.dirty.is_empty() || st.in_flight > 0
	}

	/// The stream was asked for.
	pub fn is_streaming(&self) -> bool {
		self.st.borrow().streaming
	}

	pub fn rx_bytes(&self) -> u64 {
		self.st.borrow().rx_bytes
	}

	pub fn sent_params(&self) -> u64 {
		self.st.borrow().sent_params
	}

	pub fn restarts(&self) -> u64 {
		self.st.borrow().restarts
	}

	fn now(&self) -> i64 {
		self.rt.now_ms()
	}

	/// Opens the transport and starts reading it. A client connects once: the next connection is a
	/// new client (a second call is an error).
	pub async fn connect(&self) -> Result<(), UsbError> {
		if std::mem::replace(&mut self.st.borrow_mut().connected, true) {
			return Err(UsbError::new(UsbErrorCode::Other, "this client has connected once: a new connection is a new client"));
		}
		self.transport.open().await?;
		self.st.borrow_mut().open = true;
		let mut rx = self.transport.take_data();
		let me = self.me.clone();
		let reader = self.rt.spawn(async move {
			while let Some(bytes) = rx.next().await {
				let Some(c) = me.upgrade() else { break };
				c.on_bytes(&bytes);
			}
		});
		let lost = self.transport.lost();
		let me = self.me.clone();
		let lost_watch = self.rt.spawn(async move {
			let reason = lost.await;
			if let Some(c) = me.upgrade() {
				c.closed_by(reason);
			}
		});
		let (tx, mut jobs) = mpsc::unbounded::<WriteJob>();
		let me = self.me.clone();
		let transport = self.transport.clone();
		let writer = self.rt.spawn(async move {
			while let Some(job) = jobs.next().await {
				let open = me.upgrade().is_some_and(|c| {
					let st = c.st.borrow();
					st.open || st.draining
				});
				let r = match job.write {
					Some((b, timeout)) if open => transport.write(b, timeout).await,
					Some(_) => Err(not_connected()),
					None => Ok(()),
				};
				if let Some(c) = me.upgrade() {
					let mut st = c.st.borrow_mut();
					st.in_flight = st.in_flight.saturating_sub(1);
				}
				let _ = job.done.send(r);
			}
		});
		{
			let mut st = self.st.borrow_mut();
			st.reader = Some(reader);
			st.lost_watch = Some(lost_watch);
			st.writer = Some(writer);
			st.write_tx = Some(tx);
			// whatever was queued before we came (an old stream, a half line) is dropped
			st.ignore_text = true;
		}
		self.rt.sleep(ms(30)).await;
		self.st.borrow_mut().ignore_text = false;
		self.parser.borrow_mut().reset();
		if !self.is_open() {
			return Err(self.st.borrow_mut().lost_reason.take().unwrap_or_else(not_connected));
		}
		Ok(())
	}

	/// Lets go of the transport: also after the connection was lost ([`Self::closed`] with a
	/// reason), when the transport still holds what it opened (a USB interface and its service's
	/// claim on the board) until it is closed. On an open connection the writes asked for before go
	/// out first (the parameter values the throttle still holds among them), then the stream off
	/// (the board keeps streaming into its queue otherwise; after a body cut off part way, once
	/// the board has dropped it: [`BODY_QUIET`]), then the transport is closed: that part
	/// runs to its end on the runtime even when the caller stops waiting (a timeout), so the
	/// transport is always closed. The commands not sent yet end Closed.
	pub async fn disconnect(&self) {
		if self.st.borrow().write_tx.is_none() {
			return;
		}
		// the last writes: the held parameter values, then the stream off
		let mut last: Vec<Vec<u8>> = Vec::new();
		if self.st.borrow().open {
			let held: Vec<ParamWrite> = std::mem::take(&mut self.st.borrow_mut().dirty).into_iter().map(|(_, w)| w).collect();
			last.extend(pack_set_params(&held));
			self.st.borrow_mut().streaming = false;
			last.push(Cmd::stream_off());
		}
		// the writer's queue, taken: a second call finds nothing to let go of. A body being sent
		// is cut off (its request ends below): the last writes wait until the board has dropped
		// what it had of it (BODY_QUIET), or it would read them as the payload
		let (tx, was_open, quiet) = {
			let mut st = self.st.borrow_mut();
			let Some(tx) = st.write_tx.take() else { return };
			let was_open = std::mem::replace(&mut st.open, false);
			st.draining = was_open;
			st.flush_timer = None;
			st.watchdog = None;
			let quiet = st.body_busy.then(|| {
				let (t, r) = oneshot::channel();
				st.body_quiet.push(t);
				r
			});
			(tx, was_open, quiet)
		};
		self.fail_pending();
		let (me, transport) = (self.me.clone(), self.transport.clone());
		let (closed_tx, closed_rx) = oneshot::channel::<()>();
		self.rt
			.spawn(async move {
				if let Some(q) = quiet {
					let _ = q.await;
				}
				// the last writes, then a mark: every write asked for before is done
				let job = |write: Option<(Vec<u8>, Duration)>| {
					let (done, rx) = oneshot::channel();
					let sent = tx.unbounded_send(WriteJob { write, done }).is_ok();
					if sent && let Some(c) = me.upgrade() {
						c.st.borrow_mut().in_flight += 1;
					}
					sent.then_some(rx)
				};
				for b in last {
					job(Some((b, WRITE_TIMEOUT)));
				}
				let mark = job(None);
				drop(tx);
				if let Some(m) = mark {
					let _ = m.await;
				}
				if let Some(c) = me.upgrade() {
					c.st.borrow_mut().draining = false;
				}
				transport.close().await;
				if let Some(c) = me.upgrade() {
					{
						let mut st = c.st.borrow_mut();
						st.reader = None;
						st.lost_watch = None;
						st.writer = None;
					}
					if was_open {
						c.closed.emit(&None);
					}
				}
				let _ = closed_tx.send(());
			})
			.detach();
		let _ = closed_rx.await;
	}

	fn closed_by(&self, reason: UsbError) {
		if !self.st.borrow().open {
			return;
		}
		self.st.borrow_mut().open = false;
		self.st.borrow_mut().lost_reason = Some(reason.clone());
		self.fail_pending();
		{
			let mut st = self.st.borrow_mut();
			st.flush_timer = None;
			st.watchdog = None;
			st.reader = None;
			st.lost_watch = None;
		}
		self.closed.emit(&Some(reason));
	}

	// bytes in ------------------------------------------------------------------------------------

	fn on_bytes(&self, bytes: &[u8]) {
		let first = {
			let mut st = self.st.borrow_mut();
			let first = st.rx_bytes == 0;
			st.rx_bytes += bytes.len() as u64;
			st.last_bytes_ms = self.now();
			first
		};
		if first {
			let t = self.trace.borrow().clone();
			if let Some(t) = t {
				t("first bytes from the board");
			}
		}
		self.parser.borrow_mut().push(bytes);
		let events = std::mem::take(&mut *self.events.borrow_mut());
		for e in events {
			match e {
				ParserEvent::Message(src, id, v, n) => {
					self.st.borrow_mut().last_message_ms = self.now();
					let h = self.on_stream.borrow().clone();
					if let Some(h) = h {
						h(src, id, &v, n);
					}
				}
				ParserEvent::Line(l) => self.on_line(l),
			}
		}
	}

	fn on_line(&self, line: String) {
		if self.st.borrow().ignore_text {
			return;
		}
		// the current request's collector, out of the state while it runs (it may call back)
		let cur = {
			let mut st = self.st.borrow_mut();
			st.current.as_mut().and_then(|r| r.collect.take().map(|c| (r.id, c)))
		};
		if let Some((id, mut collect)) = cur {
			let res = collect(&line);
			let mut finish = false;
			{
				let mut st = self.st.borrow_mut();
				if let Some(r) = st.current.as_mut().filter(|r| r.id == id) {
					r.collect = Some(collect);
					if res != Take::No {
						r.lines.push(line.clone());
						if res == Take::Done {
							finish = true;
						} else if r.idle > Duration::ZERO {
							let me = self.me.clone();
							r.idle_timer = Some(self.rt.timer(r.idle, move || {
								if let Some(c) = me.upgrade() {
									c.finish(id, false);
								}
							}));
						}
					}
				}
			}
			if finish {
				self.finish(id, false);
			}
			if res != Take::No {
				return;
			}
		}
		if let Some(q) = parse_q_err(&line) {
			self.q_errors.emit(&q);
			return;
		}
		if line == "Stcs" || line.is_empty() {
			return;
		}
		self.text.emit(&line);
	}

	// writes, in order ----------------------------------------------------------------------------

	fn write(&self, bytes: Vec<u8>) -> impl Future<Output = Result<(), UsbError>> + use<> {
		self.enqueue_write(bytes, WRITE_TIMEOUT, false)
	}

	fn enqueue_write(&self, bytes: Vec<u8>, timeout: Duration, frame: bool) -> impl Future<Output = Result<(), UsbError>> + use<> {
		let rx = {
			let mut st = self.st.borrow_mut();
			match &st.write_tx {
				None => None,
				Some(tx) => {
					let (done, rx) = oneshot::channel();
					let job = WriteJob { write: Some((bytes, timeout)), done };
					let sent = if st.body_busy && !frame {
						st.deferred.push(job);
						true
					} else {
						tx.unbounded_send(job).is_ok()
					};
					if sent {
						st.in_flight += 1;
						st.writes += 1;
						Some(rx)
					} else {
						None
					}
				}
			}
		};
		async move {
			match rx {
				None => Err(not_connected()),
				Some(rx) => rx.await.unwrap_or_else(|_| Err(not_connected())),
			}
		}
	}

	/// A write nobody waits for (its failure ends nothing).
	fn write_detached(&self, bytes: Vec<u8>) {
		let f = self.write(bytes);
		self.rt
			.spawn(async move {
				let _ = f.await;
			})
			.detach();
	}

	// text commands: one at a time, the reply lines go to the command's collector -----------------

	/// Sends `bytes` when the commands before it are done, and gives it the board's text lines
	/// until its collector is done with them, `timeout` passes, or (`idle` > 0) no line of its own
	/// came for `idle` after its last.
	pub async fn request(&self, bytes: Vec<u8>, collect: Collector, timeout: Duration, idle: Duration) -> Reply {
		self.request_with_body(bytes, None, collect, timeout, idle).await
	}

	/// [`Self::request`] with a payload sent after the command, a piece at a time ([`Body`]).
	pub async fn request_with_body(
		&self,
		bytes: Vec<u8>,
		body: Option<Body>,
		collect: Collector,
		timeout: Duration,
		idle: Duration,
	) -> Reply {
		let (tx, rx) = oneshot::channel();
		{
			let mut st = self.st.borrow_mut();
			// not connected (yet, or any more): nothing would ever send it
			if !st.open {
				return Reply::ended(End::Closed, Vec::new(), 0);
			}
			let id = st.next_id;
			st.next_id += 1;
			st.queue.push_back(Request {
				id,
				bytes,
				body,
				collect: Some(collect),
				timeout,
				idle,
				lines: Vec::new(),
				done: Some(tx),
				timer: None,
				idle_timer: None,
				written: 0,
			});
		}
		self.pump();
		rx.await.unwrap_or(Reply::ended(End::Closed, Vec::new(), 0))
	}

	fn pump(&self) {
		let (id, bytes, body) = {
			let mut st = self.st.borrow_mut();
			if st.current.is_some() || st.queue.is_empty() || !st.open || st.body_busy {
				return;
			}
			let Some(mut r) = st.queue.pop_front() else { return };
			let id = r.id;
			let me = self.me.clone();
			r.timer = Some(self.rt.timer(r.timeout, move || {
				if let Some(c) = me.upgrade() {
					c.finish(id, true);
				}
			}));
			let bytes = r.bytes.clone();
			let body = r.body.clone();
			st.body_busy = body.is_some();
			st.current = Some(r);
			(id, bytes, body)
		};
		let w = self.enqueue_write(bytes, WRITE_TIMEOUT, true);
		{
			let mut st = self.st.borrow_mut();
			let n = st.writes;
			if let Some(r) = st.current.as_mut().filter(|r| r.id == id) {
				r.written = n;
			}
		}
		let me = self.me.clone();
		let rt = self.rt.clone();
		self.rt
			.spawn(async move {
				let ok = w.await.is_ok();
				let Some(b) = body else {
					if !ok && let Some(c) = me.upgrade() {
						c.finish(id, true);
					}
					return;
				};
				// the body's pieces, until all are sent, the board stops it, a write fails or the
				// request ends (its timeout, the connection's end)
				let mut failed = !ok;
				if ok {
					for piece in b.data.chunks(b.piece) {
						if b.stop.get() {
							break;
						}
						let Some(c) = me.upgrade().filter(|c| c.is_current(id)) else { break };
						let w = c.enqueue_write(piece.to_vec(), b.write_timeout, true);
						drop(c);
						if w.await.is_err() {
							failed = true;
							break;
						}
					}
				}
				let all = !failed && !b.stop.get() && me.upgrade().is_some_and(|c| c.is_current(id));
				if all {
					b.sent_all.set(true);
				} else {
					// cut off part way: nothing else goes until the board has dropped what it had
					if let Some(c) = me.upgrade() {
						c.finish(id, failed);
					}
					rt.sleep(BODY_QUIET).await;
				}
				if let Some(c) = me.upgrade() {
					let waiting = {
						let mut st = c.st.borrow_mut();
						st.body_busy = false;
						for job in std::mem::take(&mut st.deferred) {
							if !st.open || st.write_tx.as_ref().is_none_or(|tx| tx.unbounded_send(job).is_err()) {
								st.in_flight = st.in_flight.saturating_sub(1);
							}
						}
						std::mem::take(&mut st.body_quiet)
					};
					for w in waiting {
						let _ = w.send(());
					}
					c.pump();
				}
			})
			.detach();
	}

	fn is_current(&self, id: u64) -> bool {
		self.st.borrow().current.as_ref().is_some_and(|r| r.id == id)
	}

	fn finish(&self, id: u64, timed_out: bool) {
		let r = {
			let mut st = self.st.borrow_mut();
			if st.current.as_ref().is_none_or(|r| r.id != id) {
				return;
			}
			st.current.take()
		};
		if let Some(mut r) = r {
			r.timer = None;
			r.idle_timer = None;
			if let Some(d) = r.done.take() {
				let end = if timed_out { End::TimedOut } else { End::Done };
				let _ = d.send(Reply::ended(end, std::mem::take(&mut r.lines), r.written));
			}
		}
		self.pump();
	}

	fn fail_pending(&self) {
		let all: Vec<Request> = {
			let mut st = self.st.borrow_mut();
			let mut all: Vec<Request> = st.current.take().into_iter().collect();
			all.extend(st.queue.drain(..));
			all
		};
		for mut r in all {
			r.timer = None;
			r.idle_timer = None;
			if let Some(d) = r.done.take() {
				let _ = d.send(Reply::ended(End::Closed, std::mem::take(&mut r.lines), r.written));
			}
		}
	}

	/// A request whose reply is one line `parse` reads.
	async fn request_one<T: 'static>(
		&self,
		bytes: Vec<u8>,
		timeout: Duration,
		what: &str,
		parse: impl Fn(&str) -> Option<T> + 'static,
	) -> Result<T, ClientError> {
		let got: Rc<RefCell<Option<T>>> = Rc::new(RefCell::new(None));
		let g = got.clone();
		let r = self
			.request(
				bytes,
				Box::new(move |l| match parse(l) {
					Some(v) => {
						*g.borrow_mut() = Some(v);
						Take::Done
					}
					None => Take::No,
				}),
				timeout,
				Duration::ZERO,
			)
			.await;
		r.read(got.borrow_mut().take(), what)
	}

	/// A request whose reply is the lines its collector takes, read by `parse` once it ended.
	async fn request_lines<T>(
		&self,
		bytes: Vec<u8>,
		collect: Collector,
		timeout: Duration,
		idle: Duration,
		what: &str,
		parse: impl FnOnce(&[String]) -> Option<T>,
	) -> Result<T, ClientError> {
		let r = self.request(bytes, collect, timeout, idle).await;
		r.read(parse(&r.lines), what)
	}

	/// A collector of the lines from `is_mine`'s first up to `is_last`'s.
	fn lines_until(is_mine: impl Fn(&str) -> bool + 'static, is_last: impl Fn(&str) -> bool + 'static) -> Collector {
		Box::new(move |l| {
			if !is_mine(l) {
				Take::No
			} else if is_last(l) {
				Take::Done
			} else {
				Take::More
			}
		})
	}

	// commands: each with its own timeout ----------------------------------------------------------

	/// The firmware's version (StcV; it also stops the stream and empties the board's output queue).
	pub async fn get_version(&self) -> Result<VersionInfo, ClientError> {
		let t = ms(800);
		self.st.borrow_mut().streaming = false;
		let r = self
			.request(Cmd::version(), Box::new(|l| if parse_q_err(l).is_none() && l != "Stcs" { Take::More } else { Take::No }), t, ms(120))
			.await;
		// (a line before the version's is a late reply to an earlier ask: skipped)
		let v = r.lines.iter().position(|l| parse_version(l).is_some()).and_then(|i| {
			let mut v = parse_version(&r.lines[i])?;
			v.extra = r.lines[i + 1..].to_vec();
			Some(v)
		});
		r.read(v, "no version line")
	}

	/// The synth's load (StcL).
	pub async fn get_load(&self) -> Result<LoadReading, ClientError> {
		let t = ms(500);
		self.request_one(Cmd::load(), t, "a load line", parse_load).await
	}

	/// The voice list (Stcv): a line a voice, then `v end`; one cut short by the connection's end
	/// or the timeout is an error.
	pub async fn list_voices(&self) -> Result<Vec<VoiceEntry>, ClientError> {
		let t = ms(700);
		let voices: Rc<RefCell<Vec<VoiceEntry>>> = Rc::default();
		let v = voices.clone();
		let r = self
			.request(
				Cmd::voices(),
				Box::new(move |l| {
					if l.trim() == "v end" {
						return Take::Done;
					}
					match parse_voice_line(l) {
						Some(e) => {
							v.borrow_mut().push(e);
							Take::More
						}
						None => Take::No,
					}
				}),
				t,
				Duration::ZERO,
			)
			.await;
		let list = voices.take();
		r.read(Some(list), "the voice list")
	}

	/// Selects voice-list entry `n` (StcW).
	pub async fn select_voice(&self, n: i32) -> Result<VoiceSelect, ClientError> {
		let t = DEFAULT_TIMEOUT;
		self.drop_pending(Target::Voice); // queued writes would land on the new voice's parameters
		let c = select_voice_command(n)?;
		self.request_one(c, t, "a voice line", parse_voice_select).await
	}

	/// A target's parameters (Stcp): the header's count of them.
	pub async fn get_params(&self, target: Target) -> Result<ParamList, ClientError> {
		let t = ms(1500);
		struct S {
			header: Option<ParamsHeader>,
			params: Vec<Param>,
		}
		let s = Rc::new(RefCell::new(S { header: None, params: Vec::new() }));
		let s2 = s.clone();
		let r = self
			.request(
				Cmd::params(target),
				Box::new(move |l| {
					let mut s = s2.borrow_mut();
					let Some(h) = &s.header else {
						let Some(h) = parse_params_header(l).filter(|h| h.target == target) else { return Take::No };
						let done = h.count == 0;
						s.header = Some(h);
						return if done { Take::Done } else { Take::More };
					};
					let count = h.count;
					let Some(p) = parse_param_line(l) else { return Take::No };
					s.params.push(p);
					if s.params.len() as i32 >= count { Take::Done } else { Take::More }
				}),
				t,
				Duration::ZERO,
			)
			.await;
		let s = s.replace(S { header: None, params: Vec::new() });
		let stale = self.stale_params(target, r.written);
		let list = s.header.map(|h| ParamList { target, name: h.name, count: h.count, params: s.params, stale });
		r.read(list, "no parameter list header")
	}

	/// The current voice's parameters' words (Stcw): its name as in Stcp and a list in Stcp's order.
	pub async fn get_words(&self) -> Result<Words, ClientError> {
		let t = ms(1500);
		struct S {
			header: Option<ParamsHeader>,
			words: Vec<ParamWords>,
		}
		let s = Rc::new(RefCell::new(S { header: None, words: Vec::new() }));
		let s2 = s.clone();
		let r = self
			.request(
				Cmd::words(),
				Box::new(move |l| {
					let mut s = s2.borrow_mut();
					if s.header.is_none() {
						let Some(h) = parse_words_header(l) else { return Take::No };
						s.header = Some(h);
						return Take::More;
					}
					if l.trim() == "words end" {
						return Take::Done;
					}
					let Some(w) = parse_words_line(l) else { return Take::No };
					s.words.push(w);
					Take::More
				}),
				t,
				Duration::ZERO,
			)
			.await;
		let s = s.replace(S { header: None, words: Vec::new() });
		let words = s.header.filter(|h| s.words.len() as i32 == h.count).map(|h| Words { name: h.name, words: s.words });
		r.read(words, "the words' count")
	}

	/// The tuning and the pitch of every key (StcN).
	pub async fn get_tuning(&self) -> Result<TuningInfo, ClientError> {
		let t = ms(700);
		// the header, then the key lines it announces
		let mut want: Option<usize> = None;
		let mut keys = 0;
		self.request_lines(
			Cmd::tuning(),
			Box::new(move |l| {
				let l = l.trim();
				let Some(n) = want else {
					let Some(n) = tuning_key_count(l) else { return Take::No };
					want = Some(n);
					return if n == 0 { Take::Done } else { Take::More };
				};
				if !TUNING_KEY_LINE.is_match(l) {
					return Take::No;
				}
				keys += 1;
				if keys >= n { Take::Done } else { Take::More }
			}),
			t,
			ms(90),
			"the tuning",
			parse_tuning_reply,
		)
		.await
	}

	/// Presses a settings key on the board (StcK).
	pub async fn press_settings_key(&self, id: i32) -> Result<SettingsKeyReply, ClientError> {
		let t = ms(300);
		let c = settings_key_command(id)?;
		self.request_one(c, t, "a K line", parse_settings_key_reply).await
	}

	/// The settings-key layout (StcX): what every key does with Settings held.
	pub async fn get_settings_layout(&self) -> Result<SettingsLayout, ClientError> {
		let t = ms(1200);
		let c = Self::lines_until(|l| l.trim().starts_with("X "), |l| l.trim() == "X end");
		self.request_lines(command_char('X'), c, t, Duration::ZERO, "the settings layout", parse_settings_layout).await
	}

	/// The key layout (StcG): every key's number, button, coordinates and name, and the board's face.
	pub async fn get_key_layout(&self) -> Result<KeyLayout, ClientError> {
		let t = ms(1200);
		let mut header = false;
		let c: Collector = Box::new(move |l| {
			if !header {
				if !is_key_layout_header(l) {
					return Take::No;
				}
				header = true;
				return Take::More;
			}
			if is_key_layout_end(l) {
				return Take::Done;
			}
			if is_key_layout_line(l) { Take::More } else { Take::No }
		});
		self.request_lines(command_char('G'), c, t, Duration::ZERO, "the key layout", parse_key_layout).await
	}

	/// The config Save to Striso writes, as the firmware builds it (Stcc): its user page with the
	/// live touch settings, key factors and voice keys. The board's refusal is Refused with its
	/// reason; a config that is not whole, or not one the guard lets through, is Malformed.
	pub async fn get_config_uf2(&self) -> Result<Vec<u8>, ClientError> {
		let t = ms(5000);
		let mut head = false;
		let r = self
			.request(
				command_char('c'),
				Box::new(move |l| {
					if !head {
						if l.starts_with("c err") {
							return Take::Done;
						}
						if !l.starts_with("c uf2 ") {
							return Take::No;
						}
						head = true;
						return Take::More;
					}
					if l == "c end" { Take::Done } else { Take::More }
				}),
				t,
				Duration::ZERO,
			)
			.await;
		if let Some(why) = r.lines.iter().find_map(|l| l.strip_prefix("c err")) {
			return Err(ClientError::Refused(why.trim().to_string()));
		}
		match parse_config_reply(&r.lines) {
			Ok(c) => Ok(c),
			Err(e) => Err(r.read(None::<()>, &e.message).expect_err("no config")),
		}
	}

	/// The board's state in one line (StcY).
	pub async fn get_state(&self) -> Result<BoardState, ClientError> {
		let t = ms(500);
		self.request_one(command_char('Y'), t, "a Y line", parse_board_state).await
	}

	/// The current voice's hero knobs (StcH).
	pub async fn get_heroes(&self) -> Result<HeroKnobs, ClientError> {
		let t = ms(500);
		self.request_one(command_char('H'), t, "an H line", parse_heroes).await
	}

	// the engine-module slots (modules.rs) ---------------------------------------------------------

	/// The slot limits and the slots (Stco).
	pub async fn list_module_slots(&self) -> Result<ModuleSlots, ClientError> {
		let t = ms(600);
		let c = Self::lines_until(is_module_slot_line, |l| l.trim() == "slot end");
		self.request_lines(module_slots_command(), c, t, Duration::ZERO, "the slot list", parse_module_slots).await
	}

	/// Puts an engine package into a slot (Stci): its bytes as they are, the firmware's progress
	/// (`on_progress`: bytes it has, of the package's; then the slot it writes), then its slot, or the
	/// board's reason (Refused). The firmware checks what it received (the package's section and
	/// payload crcs) before it writes: its answer decides. It waits as long as the progress lines
	/// keep coming: `stall` is the longest wait between two ([`INSTALL_STALL`]: the board takes
	/// about 64 KB/s, then erases the slot's sector, up to 2.2 s, and writes it); the whole install
	/// has 30 s and 4 ms a byte.
	///
	/// What it risks is [`INSTALL_RISK`](crate::modules::INSTALL_RISK); a stopped install's
	/// recovery is [`install_recovery`](crate::modules::install_recovery).
	pub async fn install_module(
		&self,
		package: &[u8],
		stall: Duration,
		on_progress: Option<ProgressHandler>,
	) -> Result<ModuleInstalled, ClientError> {
		let pkg: Rc<Vec<u8>> = Rc::new(package.to_vec());
		#[derive(Default)]
		struct S {
			begin: Option<crate::modules::ModuleBegin>,
			end: Option<ModuleLine>,
		}
		let total = pkg.len();
		let s: Rc<RefCell<S>> = Rc::default();
		let (s2, prog) = (s.clone(), on_progress);
		// the package 4 KB at a time, stopped at the board's first error: after "m err timeout"
		// the board has left the package and would read the rest as commands. A piece waits for
		// the board as long as the install waits for its progress
		let body = Body::new(pkg.clone(), 4096, stall);
		let (stop, sent_all) = (body.stop.clone(), body.sent_all.clone());
		let r = self
			.request_with_body(
				module_install_head(total),
				Some(body),
				Box::new(move |l| {
					let Some(m) = parse_module_line(l) else { return Take::No };
					match m {
						ModuleLine::Begin(b) => {
							s2.borrow_mut().begin = Some(b);
							Take::More
						}
						ModuleLine::Progress(p) => {
							if let Some(f) = &prog {
								f(InstallStep::Received { bytes: p.bytes.clamp(0, total as i64) as usize, total });
							}
							Take::More
						}
						ModuleLine::Write(w) => {
							if let Some(f) = &prog {
								f(InstallStep::Writing { slot: w.slot });
							}
							Take::More
						}
						ModuleLine::Done(_) => {
							s2.borrow_mut().end = Some(m);
							Take::Done
						}
						ModuleLine::Error(_) => {
							s2.borrow_mut().end = Some(m);
							stop.set(true);
							// still sending: the sender ends the request once the console is quiet
							if sent_all.get() { Take::Done } else { Take::More }
						}
						ModuleLine::Erased(_) => Take::No,
					}
				}),
				// a line every 4 KB, then the slot's erase (seconds on the board) and its writing
				Duration::from_millis(30000 + total as u64 * 4),
				stall,
			)
			.await;
		let s = s.take();
		match s.end {
			Some(ModuleLine::Done(done)) => Ok(ModuleInstalled { done, tag: s.begin.map(|b| b.tag) }),
			Some(ModuleLine::Error(e)) => Err(ClientError::Refused(if e.reason.is_empty() { "refused".into() } else { e.reason })),
			// no progress line for `stall` (the idle end) is the board not answering
			_ if r.end == End::Closed => Err(ClientError::Closed),
			_ => Err(ClientError::TimedOut),
		}
	}

	/// Erases a slot (Stcz): the board's reason when it refused. A sector erase: 1 to 4 s.
	pub async fn erase_module_slot(&self, slot: i32) -> Result<(), ClientError> {
		let t = ms(6000);
		let c = module_erase_command(slot)?;
		let m = self
			.request_one(c, t, "an erase line", |l| {
				parse_module_line(l).filter(|m| matches!(m, ModuleLine::Erased(_) | ModuleLine::Error(_)))
			})
			.await?;
		match m {
			ModuleLine::Error(e) => Err(ClientError::Refused(if e.reason.is_empty() { "refused".into() } else { e.reason })),
			_ => Ok(()),
		}
	}

	// the voice keys (voice_keys.rs, src/synth/voice_keys.hpp) ------------------------------------

	/// The voice keys and the config edits that would keep them (Stca).
	pub async fn get_voice_keys(&self) -> Result<VoiceKeys, ClientError> {
		let t = ms(600);
		let c = Self::lines_until(|l| l.trim().starts_with("a "), |l| l.trim() == "a end");
		self.request_lines(command_char('a'), c, t, Duration::ZERO, "the voice keys", parse_voice_keys).await
	}

	/// Puts voice entry `entry`'s engine and preset on voice key `key` (StcA;
	/// [`VOICE_KEY_CLEAR`](crate::voice_keys::VOICE_KEY_CLEAR),
	/// [`VOICE_KEY_FACTORY`](crate::voice_keys::VOICE_KEY_FACTORY)).
	pub async fn assign_voice_key(&self, key: i32, entry: i32) -> Result<VoiceKeyReply, ClientError> {
		let t = ms(400);
		let c = crate::protocol::voice_key_command(key, entry)?;
		self.request_one(c, t, "an A line", parse_voice_key_reply).await
	}

	// the sound presets (presets.rs, doc/presets_console.md) ---------------------------------------

	/// The presets (StcJ): factory then the user's (~200 lines arrive well within its timeout).
	pub async fn list_presets(&self) -> Result<PresetList, ClientError> {
		let t = ms(600);
		let c = Self::lines_until(is_preset_list_line, |l| l.trim().starts_with("J end"));
		self.request_lines(preset_list_command(), c, t, Duration::ZERO, "the preset list", parse_preset_list).await
	}

	/// One user preset's text as stored (Stcj), or the board's reason.
	pub async fn preset_text(&self, id: i32) -> Result<PresetText, ClientError> {
		let t = ms(2000);
		let c = preset_text_command(id)?;
		let mut inside = false;
		let collect: Collector = Box::new(move |l| {
			let t = l.trim();
			if !inside {
				if t.starts_with("j err ") {
					return Take::Done;
				}
				let mut w = t.split(' ');
				let head = w.next() == Some("j")
					&& w.next().and_then(|x| x.parse::<i32>().ok()) == Some(id)
					&& w.next().is_some_and(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
					&& w.next().is_none();
				if head {
					inside = true;
					return Take::More;
				}
				return Take::No;
			}
			if t == "j end" || t.starts_with("j err ") { Take::Done } else { Take::More }
		});
		self.request_lines(c, collect, t, Duration::ZERO, "the preset's text", parse_preset_text).await
	}

	/// An upload (StcF): a write that compacts first erases a sector, 1 to 4 s.
	async fn upload(&self, kind: u8, bytes: Vec<u8>) -> Result<PresetReply, ClientError> {
		let t = ms(6000);
		self.request_one(preset_upload_command(kind, &bytes), t, "an F line", |l| parse_preset_reply(PresetCodes::UPLOAD, l)).await
	}

	/// Installs a preset file (StcF kind 1): stored as sent, or refused with the board's reason.
	pub async fn install_preset(&self, text: &[u8]) -> Result<PresetReply, ClientError> {
		self.upload(1, text.to_vec()).await
	}

	/// Saves the current voice as a preset (StcF kind 2): the board writes its text.
	pub async fn save_preset_as(&self, title: &str, description: &str) -> Result<PresetReply, ClientError> {
		// Queue all accepted changes before the snapshot, even within the throttle window.
		self.flush(true);
		self.upload(2, save_as_bytes(title, description)).await
	}

	/// Deletes a user preset.
	pub async fn delete_preset(&self, id: i32) -> Result<PresetReply, ClientError> {
		let t = ms(6000);
		let c = preset_delete_command(id)?;
		self.request_one(c, t, "a D line", |l| parse_preset_reply(PresetCodes::DELETE, l)).await
	}

	/// Opens a preset as the sound (StcO): the voice it plays and what it clamped and skipped. "busy"
	/// (the last open not taken by the synth yet) is asked again after a few blocks.
	pub async fn open_preset(&self, id: i32) -> Result<OpenReport, ClientError> {
		let t = ms(1500);
		let c = preset_open_command(id)?;
		self.drop_pending(Target::Voice);
		let mut tries = 0;
		loop {
			let mut got: Vec<String> = Vec::new();
			let collect: Collector = Box::new(move |l| {
				if !is_open_line(l) {
					return Take::No;
				}
				got.push(l.to_string());
				if open_done(&got) { Take::Done } else { Take::More }
			});
			let o = self.request_lines(c.clone(), collect, t, Duration::ZERO, "the open report", parse_open_report).await?;
			if o.ok || o.why.as_deref() != Some("busy") || tries >= 5 {
				return Ok(o);
			}
			tries += 1;
			self.rt.sleep(ms(5)).await;
		}
	}

	/// The settings dials the board lets the console set, with their ranges (StcT 255).
	pub async fn list_dials(&self) -> Result<Vec<DialInfo>, ClientError> {
		let t = ms(600);
		let c = Self::lines_until(is_dial_line, |l| l.trim() == "T end");
		self.request_lines(dial_list_command(), c, t, Duration::ZERO, "the dial list", parse_dial_list).await
	}

	/// Sets a dial (StcT): the value the board took, or its refusal.
	pub async fn set_dial(&self, dial: i32, value: f64) -> Result<f64, ClientError> {
		let t = ms(600);
		let c = dial_set_command(dial, value)?;
		let r = self.request_one(c, t, "a T line", parse_dial_reply).await?;
		r.value.ok_or_else(|| ClientError::Refused(format!("dial {dial}")))
	}

	/// The state's change counter (Stcy): it goes up whenever anything the board reports changed.
	pub async fn get_change_count(&self) -> Result<i64, ClientError> {
		let t = ms(400);
		self.request_one(command_char('y'), t, "a y line", parse_change_count).await
	}

	/// The board's USB audio counters since the last call (StcU); they reset on every call.
	pub async fn get_usb_audio_stats(&self) -> Result<UsbAudioStats, ClientError> {
		let t = ms(500);
		let c = Self::lines_until(|l| is_usb_audio_line(l.trim()), is_last_usb_audio_line);
		self.request_lines(Cmd::usb_audio(), c, t, ms(120), "the USB audio counters", parse_usb_audio_stats).await
	}

	/// Sets the board's USB audio ring target (frames, 49..256; 0 only asks): the target the board
	/// reports.
	pub async fn set_usb_audio_target(&self, frames: i32) -> Result<i32, ClientError> {
		let t = ms(400);
		let c = Cmd::usb_audio_target(frames)?;
		self.request_one(c, t, "a t line", parse_usb_audio_target).await
	}

	/// A console command for the console drawer; replies are collected until quiet.
	pub async fn raw(&self, byte: u8) -> Vec<String> {
		self.request(command(byte), Box::new(|l| if parse_q_err(l).is_none() { Take::More } else { Take::No }), ms(1500), ms(150))
			.await
			.lines
	}

	/// Asks for the stream (and watches it from now on). The write goes out in order; nobody waits
	/// for it (as the Dart's callers did not).
	pub fn start_stream(&self) {
		{
			let now = self.now();
			let mut st = self.st.borrow_mut();
			st.streaming = true;
			st.stream_sent_ms = now;
			if st.watchdog.is_none() {
				let me = self.me.clone();
				st.watchdog = Some(self.rt.periodic(ms(1000), move || {
					if let Some(c) = me.upgrade() {
						c.check_stream();
					}
				}));
			}
		}
		self.write_detached(Cmd::stream_on());
	}

	pub fn stop_stream(&self) {
		self.st.borrow_mut().streaming = false;
		self.write_detached(Cmd::stream_off());
	}

	/// Raw bytes, e.g. the bootloader command before a save.
	pub fn send(&self, bytes: Vec<u8>) -> impl Future<Output = Result<(), UsbError>> + use<> {
		self.write(bytes)
	}

	/// The board streams motion ~60 times a second: a silent stream while other bytes arrive means it
	/// got switched off, so ask for it again.
	fn check_stream(&self) {
		let t = self.now();
		let quiet = {
			let mut st = self.st.borrow_mut();
			if !st.open {
				st.watchdog = None;
				return;
			}
			let quiet = t - st.last_message_ms.max(st.stream_sent_ms);
			if !(st.streaming && quiet > STREAM_SILENCE_MS && st.last_bytes_ms >= 0 && t - st.last_bytes_ms < STREAM_SILENCE_MS) {
				return;
			}
			st.restarts += 1;
			st.stream_sent_ms = t;
			quiet
		};
		self.write_detached(Cmd::stream_on());
		self.restreams.emit(&quiet);
	}

	pub fn diagnostics(&self) -> ClientDiagnostics {
		let now = self.now();
		let st = self.st.borrow();
		ClientDiagnostics {
			parser: self.parser.borrow().stats,
			rx_bytes: st.rx_bytes,
			streaming: st.streaming,
			restarts: st.restarts,
			since_message: if st.last_message_ms < 0 {
				None
			} else {
				Some(Duration::from_millis((now - st.last_message_ms).max(0) as u64))
			},
			queued: st.queue.len() + usize::from(st.current.is_some()),
		}
	}

	// parameters: the latest value per parameter goes out at most every 16 ms ------------------------

	pub fn set_param(&self, target: Target, index: u8, value: f64) {
		{
			let mut st = self.st.borrow_mut();
			if !st.open {
				return;
			}
			let k = (target, index);
			let w = ParamWrite::new(target, index, value);
			match st.dirty.iter_mut().find(|(key, _)| *key == k) {
				Some(e) => e.1 = w,
				None => st.dirty.push((k, w)),
			}
		}
		self.schedule_flush(0);
	}

	/// The parameters of `target` (indices) whose latest value was not written before write number
	/// `written`: still waiting to go (throttled), or written after it.
	fn stale_params(&self, target: Target, written: u64) -> Vec<u8> {
		let st = self.st.borrow();
		let mut v: Vec<u8> = st
			.dirty
			.iter()
			.map(|(k, _)| *k)
			.chain(st.param_written.iter().filter(|(_, n)| **n > written).map(|(k, _)| *k))
			.filter(|(t, _)| *t == target)
			.map(|(_, i)| i)
			.collect();
		v.sort_unstable();
		v.dedup();
		v
	}

	/// Drops the parameter writes not sent yet for `target`.
	pub fn drop_pending(&self, target: Target) {
		self.st.borrow_mut().dirty.retain(|(_, p)| p.target != target);
	}

	fn schedule_flush(&self, ms_: i64) {
		let mut st = self.st.borrow_mut();
		if st.flush_timer.as_ref().is_some_and(Task::is_active) {
			return;
		}
		let me = self.me.clone();
		st.flush_timer = Some(self.rt.timer(ms(ms_.max(0) as u64), move || {
			if let Some(c) = me.upgrade() {
				c.flush(false);
			}
		}));
	}

	fn flush(&self, force: bool) {
		let (batch, wait) = {
			let mut st = self.st.borrow_mut();
			// this timer has fired: it is no longer pending
			if let Some(t) = st.flush_timer.take() {
				t.detach();
			}
			if !st.open || st.dirty.is_empty() {
				return;
			}
			if !force && (st.in_flight > 6 || st.body_busy) {
				drop(st);
				self.schedule_flush(4);
				return;
			}
			let t = self.now();
			let mut batch = Vec::new();
			let mut wait = 1i64 << 30;
			let keys: Vec<(Target, u8)> = st.dirty.iter().map(|(k, _)| *k).collect();
			for k in keys {
				let since = t - st.last_sent.get(&k).copied().unwrap_or(-1_000_000);
				if force || since >= PARAM_INTERVAL_MS {
					if let Some(i) = st.dirty.iter().position(|(key, _)| *key == k) {
						batch.push(st.dirty.remove(i).1);
					}
					st.last_sent.insert(k, t);
				} else if PARAM_INTERVAL_MS - since < wait {
					wait = PARAM_INTERVAL_MS - since;
				}
			}
			st.sent_params += batch.len() as u64;
			(batch, if st.dirty.is_empty() { None } else { Some(wait.max(1)) })
		};
		for bytes in pack_set_params(&batch) {
			self.write_detached(bytes);
		}
		let mut st = self.st.borrow_mut();
		let n = st.writes;
		for w in &batch {
			st.param_written.insert((w.target, w.index), n);
		}
		drop(st);
		if let Some(w) = wait {
			self.schedule_flush(w);
		}
	}
}
