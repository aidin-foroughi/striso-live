//! Striso client over a transport: serialized text commands with reply collection, the binary key
//! stream, throttled and coalesced parameter writes, a stream watchdog.
//!
//! The client lives on the runtime's thread as an `Rc<StrisoClient>` ([`StrisoClient::new`]); its
//! async methods are awaited there. Commands go out one at a time: each waits for its reply lines
//! (its collector says which lines are its own and when it is done), its timeout, or the end of the
//! connection. Writes go out in the order they were asked for.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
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
	InstallStep, ModuleInstall, ModuleLine, ModuleSlot, is_module_slot_line, module_erase_command, module_install_head,
	module_slots_command, parse_module_line, parse_module_slots,
};
use crate::presets::{
	OpenReport, PresetCodes, PresetList, PresetReply, PresetText, is_open_line, is_preset_list_line, open_done, parse_open_report,
	parse_preset_list, parse_preset_reply, parse_preset_text, preset_delete_command, preset_list_command, preset_open_command,
	preset_text_command, preset_upload_command, save_as_bytes,
};
use crate::protocol::{
	Cmd, LoadReading, Param, ParamWords, ParamWrite, ParamsHeader, ParserStats, QErr, SettingsKeyReply, Src, StreamParser, Target,
	VersionInfo, VoiceEntry, VoiceSelect, command, command_char, pack_set_params, parse_load, parse_param_line, parse_params_header,
	parse_q_err, parse_settings_key_reply, parse_version, parse_voice_line, parse_voice_select, parse_words_header, parse_words_line,
	select_voice_command, settings_key_command,
};
use crate::rt::{Rt, Signal, Task};
use crate::save_touch::{ConfigError, parse_config_reply};
use crate::transport::{Transport, UsbError, UsbErrorCode, WRITE_TIMEOUT};
use crate::tuning::{TUNING_KEY_LINE, TuningInfo, parse_tuning_reply, tuning_key_count};
use crate::usb_audio_stats::{UsbAudioStats, is_last_usb_audio_line, is_usb_audio_line, parse_usb_audio_stats, parse_usb_audio_target};
use crate::voice_keys::{VoiceKeyReply, VoiceKeys, parse_voice_key_reply, parse_voice_keys};

/// at most ~60 writes per second per parameter
const PARAM_INTERVAL_MS: i64 = 16;
const STREAM_SILENCE_MS: i64 = 3000;

/// A request's timeout when it names none.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_millis(600);

fn ms(n: u64) -> Duration {
	Duration::from_millis(n)
}

/// A write on a client that is not connected (before connect, after an unplug or a disconnect).
fn not_connected() -> UsbError {
	UsbError::new(UsbErrorCode::Other, "not connected")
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

/// The lines a request took, and whether it ended by its timeout (or the connection's end) rather
/// than by its collector.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
	pub lines: Vec<String>,
	pub timed_out: bool,
	/// the number of the request's write among the connection's writes (0: never written): what
	/// the board had been sent before it
	pub written: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParamList {
	pub target: Target,
	pub name: String,
	pub count: i32,
	pub params: Vec<Param>,
	pub complete: bool,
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

	pub async fn connect(&self) -> Result<(), UsbError> {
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
				let open = me.upgrade().is_some_and(|c| c.st.borrow().open);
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
		Ok(())
	}

	/// Lets go of the transport: also after the connection was lost ([`Self::closed`] with a
	/// reason), when the transport still holds what it opened (a USB interface and its service's
	/// claim on the board) until it is closed. The writes asked for before go out first, then the
	/// transport is closed: that part runs to its end on the runtime even when the caller stops
	/// waiting (a timeout), so the transport is always closed.
	pub async fn disconnect(&self) {
		// the writer's queue, taken: a second call finds nothing to let go of
		let (tx, was_open) = {
			let mut st = self.st.borrow_mut();
			let Some(tx) = st.write_tx.take() else { return };
			(tx, std::mem::replace(&mut st.open, false))
		};
		self.fail_pending();
		let mark = {
			let mut st = self.st.borrow_mut();
			st.flush_timer = None;
			st.watchdog = None;
			let (done, rx) = oneshot::channel();
			let sent = tx.unbounded_send(WriteJob { write: None, done }).is_ok();
			if sent {
				st.in_flight += 1;
			}
			sent.then_some(rx)
		};
		drop(tx);
		let (me, transport) = (self.me.clone(), self.transport.clone());
		let (closed_tx, closed_rx) = oneshot::channel::<()>();
		self.rt
			.spawn(async move {
				// every write asked for before is done (none goes out now: the client is not open)
				if let Some(m) = mark {
					let _ = m.await;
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
		self.write_within(bytes, WRITE_TIMEOUT)
	}

	fn write_within(&self, bytes: Vec<u8>, timeout: Duration) -> impl Future<Output = Result<(), UsbError>> + use<> {
		let rx = {
			let mut st = self.st.borrow_mut();
			match &st.write_tx {
				None => None,
				Some(tx) => {
					let (done, rx) = oneshot::channel();
					let sent = tx.unbounded_send(WriteJob { write: Some((bytes, timeout)), done }).is_ok();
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
				return Reply { lines: Vec::new(), timed_out: true, written: 0 };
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
		rx.await.unwrap_or(Reply { lines: Vec::new(), timed_out: true, written: 0 })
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
		let w = self.write(bytes);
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
						let w = c.write_within(piece.to_vec(), b.write_timeout);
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
					c.st.borrow_mut().body_busy = false;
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
				let _ = d.send(Reply { lines: std::mem::take(&mut r.lines), timed_out, written: r.written });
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
				let _ = d.send(Reply { lines: std::mem::take(&mut r.lines), timed_out: true, written: r.written });
			}
		}
	}

	/// A request whose reply is one line `parse` reads.
	async fn request_one<T: 'static>(&self, bytes: Vec<u8>, timeout: Duration, parse: impl Fn(&str) -> Option<T> + 'static) -> Option<T> {
		let got: Rc<RefCell<Option<T>>> = Rc::new(RefCell::new(None));
		let g = got.clone();
		self.request(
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
		got.borrow_mut().take()
	}

	// commands ------------------------------------------------------------------------------------

	pub async fn get_version(&self) -> Option<VersionInfo> {
		self.st.borrow_mut().streaming = false; // 'V' also stops the stream and empties the board's output queue
		let r = self
			.request(
				Cmd::version(),
				Box::new(|l| if parse_q_err(l).is_none() && l != "Stcs" { Take::More } else { Take::No }),
				ms(800),
				ms(120),
			)
			.await;
		let first = r.lines.first()?;
		let mut v = parse_version(first);
		v.extra = r.lines[1..].to_vec();
		Some(v)
	}

	pub async fn get_load(&self) -> Option<LoadReading> {
		self.request_one(Cmd::load(), ms(500), parse_load).await
	}

	pub async fn list_voices(&self) -> Vec<VoiceEntry> {
		let voices: Rc<RefCell<Vec<VoiceEntry>>> = Rc::default();
		let v = voices.clone();
		self.request(
			Cmd::voices(),
			Box::new(move |l| match parse_voice_line(l) {
				Some(e) => {
					v.borrow_mut().push(e);
					Take::More
				}
				None => Take::No,
			}),
			ms(700),
			ms(90),
		)
		.await;
		voices.take()
	}

	/// Selects voice-list entry `n` (StcW); None without a reply (or for an `n` the command can't
	/// carry).
	pub async fn select_voice(&self, n: i32) -> Option<VoiceSelect> {
		self.drop_pending(Target::Voice); // queued writes would land on the new voice's parameters
		let c = select_voice_command(n).ok()?;
		self.request_one(c, DEFAULT_TIMEOUT, parse_voice_select).await
	}

	pub async fn get_params(&self, target: Target) -> Option<ParamList> {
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
				ms(1500),
				Duration::ZERO,
			)
			.await;
		let s = s.replace(S { header: None, params: Vec::new() });
		let h = s.header?;
		let stale = self.stale_params(target, r.written);
		Some(ParamList { target, name: h.name, count: h.count, params: s.params, complete: !r.timed_out, stale })
	}

	/// The current voice's parameters' words (Stcw): its name as in Stcp and a list in Stcp's order;
	/// None without a whole reply.
	pub async fn get_words(&self) -> Option<Words> {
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
				ms(1500),
				Duration::ZERO,
			)
			.await;
		let s = s.replace(S { header: None, words: Vec::new() });
		let h = s.header?;
		if r.timed_out || s.words.len() as i32 != h.count {
			return None;
		}
		Some(Words { name: h.name, words: s.words })
	}

	/// The tuning and the pitch of every key (StcN). None when the firmware does not answer.
	pub async fn get_tuning(&self) -> Option<TuningInfo> {
		// the header, then the key lines it announces
		let mut want: Option<usize> = None;
		let mut keys = 0;
		let r = self
			.request(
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
				ms(700),
				ms(90),
			)
			.await;
		parse_tuning_reply(&r.lines)
	}

	/// Press a settings key on the board (StcK). None when the firmware does not answer in time.
	pub async fn press_settings_key(&self, id: i32) -> Option<SettingsKeyReply> {
		self.press_settings_key_within(id, ms(300)).await
	}

	pub async fn press_settings_key_within(&self, id: i32, timeout: Duration) -> Option<SettingsKeyReply> {
		let c = settings_key_command(id).ok()?;
		self.request_one(c, timeout, parse_settings_key_reply).await
	}

	/// The settings-key layout (StcX): what every key does with Settings held. None when the
	/// firmware does not answer (then it needs an update).
	pub async fn get_settings_layout(&self) -> Option<SettingsLayout> {
		let r = self
			.request(
				command_char('X'),
				Box::new(|l| {
					let t = l.trim();
					if !t.starts_with("X ") {
						Take::No
					} else if t == "X end" {
						Take::Done
					} else {
						Take::More
					}
				}),
				ms(1200),
				Duration::ZERO,
			)
			.await;
		parse_settings_layout(&r.lines)
	}

	/// The key layout (StcG): every key's number, button, coordinates and name. None without a whole
	/// reply (then the firmware needs an update).
	pub async fn get_key_layout(&self) -> Option<KeyLayout> {
		let mut header = false;
		let r = self
			.request(
				command_char('G'),
				Box::new(move |l| {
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
				}),
				ms(1200),
				Duration::ZERO,
			)
			.await;
		parse_key_layout(&r.lines)
	}

	/// The config Save to Striso writes, as the firmware builds it (Stcc): its user page with the
	/// live touch settings, key factors and voice keys. A ConfigError with the reason.
	pub async fn get_config_uf2(&self) -> Result<Vec<u8>, ConfigError> {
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
				ms(5000),
				Duration::ZERO,
			)
			.await;
		parse_config_reply(&r.lines)
	}

	/// The board's state in one line (StcY); None without a reply.
	pub async fn get_state(&self) -> Option<BoardState> {
		self.get_state_within(ms(500)).await
	}

	pub async fn get_state_within(&self, timeout: Duration) -> Option<BoardState> {
		self.request_one(command_char('Y'), timeout, parse_board_state).await
	}

	/// The current voice's hero knobs (StcH); None without a reply.
	pub async fn get_heroes(&self) -> Option<HeroKnobs> {
		self.get_heroes_within(ms(500)).await
	}

	pub async fn get_heroes_within(&self, timeout: Duration) -> Option<HeroKnobs> {
		self.request_one(command_char('H'), timeout, parse_heroes).await
	}

	// the engine-module slots (modules.rs) ---------------------------------------------------------

	/// The slots (Stco); None without a whole reply (a firmware without slots does not answer).
	pub async fn list_module_slots(&self) -> Option<Vec<ModuleSlot>> {
		self.list_module_slots_within(ms(600)).await
	}

	pub async fn list_module_slots_within(&self, timeout: Duration) -> Option<Vec<ModuleSlot>> {
		let r = self
			.request(
				module_slots_command(),
				Box::new(|l| {
					if !is_module_slot_line(l) {
						Take::No
					} else if l.trim() == "slot end" {
						Take::Done
					} else {
						Take::More
					}
				}),
				timeout,
				Duration::ZERO,
			)
			.await;
		parse_module_slots(&r.lines)
	}

	/// Puts an engine package into a slot (Stci): its bytes as they are, the firmware's progress
	/// (`on_progress`: bytes it has, of the package's; then the slot it writes), then its slot or
	/// its reason. The firmware checks what it received (the package's section and payload crcs)
	/// before it writes: its answer decides. It waits as long as the
	/// progress lines keep coming (20 s between two at most; the board takes about 64 KB/s, then
	/// erases the slot's sector, up to 2.2 s, and writes it).
	pub async fn install_module(&self, package: &[u8], on_progress: Option<ProgressHandler>) -> ModuleInstall {
		self.install_module_with_stall(package, on_progress, Duration::from_secs(20)).await
	}

	pub async fn install_module_with_stall(&self, package: &[u8], on_progress: Option<ProgressHandler>, stall: Duration) -> ModuleInstall {
		#[derive(Default)]
		struct S {
			begin: Option<crate::modules::ModuleBegin>,
			end: Option<ModuleLine>,
		}
		let total = package.len();
		let pkg: Rc<Vec<u8>> = Rc::new(package.to_vec());
		let s: Rc<RefCell<S>> = Rc::default();
		let (s2, prog) = (s.clone(), on_progress);
		// the package 4 KB at a time, stopped at the board's first error: after "m err timeout"
		// the board has left the package and would read the rest as commands. A piece waits for
		// the board as long as the install waits for its progress
		let body = Body::new(pkg.clone(), 4096, stall);
		let (stop, sent_all) = (body.stop.clone(), body.sent_all.clone());
		self.request_with_body(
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
		let tag = s.begin.as_ref().map(|b| b.tag.clone());
		match s.end {
			Some(ModuleLine::Done(d)) => ModuleInstall { done: Some(d), tag, error: None },
			Some(ModuleLine::Error(e)) => {
				ModuleInstall { done: None, tag, error: Some(if e.reason.is_empty() { "refused".into() } else { e.reason }) }
			}
			_ if s.begin.is_none() => {
				ModuleInstall { done: None, tag: None, error: Some("no answer: this firmware has no engine slots".into()) }
			}
			_ => ModuleInstall { done: None, tag, error: Some("the board stopped answering".into()) },
		}
	}

	/// Erases a slot (Stcz): None when it is erased, else the firmware's reason.
	pub async fn erase_module_slot(&self, slot: i32) -> Option<String> {
		let Ok(c) = module_erase_command(slot) else { return Some(format!("bad slot {slot}")) };
		// a sector erase: 1 to 4 s on the board
		let m = self
			.request_one(c, ms(6000), |l| parse_module_line(l).filter(|m| matches!(m, ModuleLine::Erased(_) | ModuleLine::Error(_))))
			.await;
		match m {
			Some(ModuleLine::Erased(_)) => None,
			Some(ModuleLine::Error(e)) => Some(if e.reason.is_empty() { "refused".into() } else { e.reason }),
			_ => Some("no answer: this firmware has no engine slots".into()),
		}
	}

	// the voice keys (voice_keys.rs, src/synth/voice_keys.hpp) ------------------------------------

	/// The voice keys and the config edits that would keep them (Stca); None without a whole reply.
	pub async fn get_voice_keys(&self) -> Option<VoiceKeys> {
		self.get_voice_keys_within(ms(600)).await
	}

	pub async fn get_voice_keys_within(&self, timeout: Duration) -> Option<VoiceKeys> {
		let r = self
			.request(
				command_char('a'),
				Box::new(|l| {
					let t = l.trim();
					if !t.starts_with("a ") {
						Take::No
					} else if t == "a end" {
						Take::Done
					} else {
						Take::More
					}
				}),
				timeout,
				Duration::ZERO,
			)
			.await;
		parse_voice_keys(&r.lines)
	}

	/// Puts voice entry `entry`'s engine and preset on voice key `key` (StcA;
	/// [`VOICE_KEY_CLEAR`](crate::voice_keys::VOICE_KEY_CLEAR),
	/// [`VOICE_KEY_FACTORY`](crate::voice_keys::VOICE_KEY_FACTORY)); None without a reply.
	pub async fn assign_voice_key(&self, key: i32, entry: i32) -> Option<VoiceKeyReply> {
		self.assign_voice_key_within(key, entry, ms(400)).await
	}

	pub async fn assign_voice_key_within(&self, key: i32, entry: i32, timeout: Duration) -> Option<VoiceKeyReply> {
		let c = crate::protocol::voice_key_command(key, entry).ok()?;
		self.request_one(c, timeout, parse_voice_key_reply).await
	}

	// the sound presets (presets.rs, doc/presets_console.md) ---------------------------------------

	/// The presets (StcJ): factory then the user's; None without a whole reply.
	pub async fn list_presets(&self) -> Option<PresetList> {
		let r = self
			.request(
				preset_list_command(),
				Box::new(|l| {
					if !is_preset_list_line(l) {
						Take::No
					} else if l.trim().starts_with("J end") {
						Take::Done
					} else {
						Take::More
					}
				}),
				ms(600), // ~200 lines arrive well within it
				Duration::ZERO,
			)
			.await;
		parse_preset_list(&r.lines)
	}

	/// One user preset's text as stored (Stcj), or the board's reason; None without a reply.
	pub async fn preset_text(&self, id: i32) -> Option<PresetText> {
		let c = preset_text_command(id).ok()?;
		let mut inside = false;
		let r = self
			.request(
				c,
				Box::new(move |l| {
					let t = l.trim();
					if !inside {
						if t.starts_with("j err ") {
							return Take::Done;
						}
						let mut w = t.split(' ');
						let head = w.next() == Some("j")
							&& w.next().is_some_and(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
							&& w.next().is_some_and(|x| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit()))
							&& w.next().is_none();
						if head {
							inside = true;
							return Take::More;
						}
						return Take::No;
					}
					if t == "j end" || t.starts_with("j err ") { Take::Done } else { Take::More }
				}),
				ms(2000),
				Duration::ZERO,
			)
			.await;
		parse_preset_text(&r.lines)
	}

	async fn upload(&self, kind: u8, bytes: &[u8]) -> Option<PresetReply> {
		// a write that compacts first erases a sector: 1 to 4 s
		self.request_one(preset_upload_command(kind, bytes), ms(6000), |l| parse_preset_reply(PresetCodes::UPLOAD, l)).await
	}

	/// Installs a preset file (StcF kind 1): stored as sent, or refused with the board's reason.
	pub async fn install_preset(&self, text: &[u8]) -> Option<PresetReply> {
		self.upload(1, text).await
	}

	/// Saves the current voice as a preset (StcF kind 2): the board writes its text.
	pub async fn save_preset_as(&self, title: &str, description: &str) -> Option<PresetReply> {
		self.upload(2, &save_as_bytes(title, description)).await
	}

	/// Deletes a user preset.
	pub async fn delete_preset(&self, id: i32) -> Option<PresetReply> {
		let c = preset_delete_command(id).ok()?;
		self.request_one(c, ms(6000), |l| parse_preset_reply(PresetCodes::DELETE, l)).await
	}

	/// Opens a preset as the sound (StcO): the voice it plays and what it clamped and skipped. "busy"
	/// (the last open not taken by the synth yet) is asked again after a few blocks.
	pub async fn open_preset(&self, id: i32) -> Option<OpenReport> {
		let c = preset_open_command(id).ok()?;
		let mut tries = 0;
		loop {
			let mut got: Vec<String> = Vec::new();
			let r = self
				.request(
					c.clone(),
					Box::new(move |l| {
						if !is_open_line(l) {
							return Take::No;
						}
						got.push(l.to_string());
						if open_done(&got) { Take::Done } else { Take::More }
					}),
					ms(1500),
					Duration::ZERO,
				)
				.await;
			let o = parse_open_report(&r.lines);
			match &o {
				Some(o) if !o.ok && o.why.as_deref() == Some("busy") && tries < 5 => {}
				_ => return o,
			}
			tries += 1;
			self.rt.sleep(ms(5)).await;
		}
	}

	/// The settings dials the board lets the console set, with their ranges (StcT 255); None without
	/// a reply (a firmware without StcT).
	pub async fn list_dials(&self) -> Option<Vec<DialInfo>> {
		let r = self
			.request(
				dial_list_command(),
				Box::new(|l| {
					if !is_dial_line(l) {
						Take::No
					} else if l.trim() == "T end" {
						Take::Done
					} else {
						Take::More
					}
				}),
				ms(600),
				Duration::ZERO,
			)
			.await;
		parse_dial_list(&r.lines)
	}

	/// Sets a dial (StcT): the value the board took, or None when it refused or did not answer.
	pub async fn set_dial(&self, dial: i32, value: f64) -> Option<f64> {
		let c = dial_set_command(dial, value).ok()?;
		self.request_one(c, ms(600), parse_dial_reply).await?.value
	}

	/// The state's change counter (Stcy): it goes up whenever anything the board reports changed.
	pub async fn get_change_count(&self) -> Option<i64> {
		self.get_change_count_within(ms(400)).await
	}

	pub async fn get_change_count_within(&self, timeout: Duration) -> Option<i64> {
		self.request_one(command_char('y'), timeout, parse_change_count).await
	}

	/// The board's USB audio counters since the last call (StcU); they reset on every call. None when
	/// the firmware does not answer (no USB audio) or the reply has none of its lines.
	pub async fn get_usb_audio_stats(&self) -> Option<UsbAudioStats> {
		let r = self
			.request(
				Cmd::usb_audio(),
				Box::new(|l| {
					if !is_usb_audio_line(l.trim()) {
						Take::No
					} else if is_last_usb_audio_line(l) {
						Take::Done
					} else {
						Take::More
					}
				}),
				ms(500),
				ms(120),
			)
			.await;
		parse_usb_audio_stats(&r.lines)
	}

	/// Sets the board's USB audio ring target (frames, 49..256; 0 only asks). Returns the target the
	/// board reports, or None when the firmware does not answer (no Stct).
	pub async fn set_usb_audio_target(&self, frames: i32) -> Option<i32> {
		let c = Cmd::usb_audio_target(frames).ok()?;
		self.request_one(c, ms(400), parse_usb_audio_target).await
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
				c.flush();
			}
		}));
	}

	fn flush(&self) {
		let (batch, wait) = {
			let mut st = self.st.borrow_mut();
			// this timer has fired: it is no longer pending
			if let Some(t) = st.flush_timer.take() {
				t.detach();
			}
			if !st.open || st.dirty.is_empty() {
				return;
			}
			if st.in_flight > 6 {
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
				if since >= PARAM_INTERVAL_MS {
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
