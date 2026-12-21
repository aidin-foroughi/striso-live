//! The board's console for the bench: the latency marker (Stcl1), the echo (Stcl0), the USB audio
//! counters (StcU) and ring target (Stct), the version (V). The hardware console talks to the
//! board through striso_usb, whose transfers carry their own timestamps; every time here is on the
//! audio library's clock (sa_clock_us), through a measured offset.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use futures::future::LocalBoxFuture;
use futures::{FutureExt, StreamExt};
use regex::Regex;
use striso_proto::protocol::{Cmd, select_voice_command};
use striso_proto::rt::{Completer, Rt, Signal, Task};
use striso_proto::transport::WRITE_TIMEOUT;
use striso_proto::usb_audio_stats::{
	UsbAudioStats, is_last_usb_audio_line, is_usb_audio_line, parse_usb_audio_stats, parse_usb_audio_target,
};
use striso_proto::{Transport, UsbErrorCode};
use striso_usb::{UsbService, UsbTransport, now_micros};

/// "usb audio marker 7: frame 1234 index 0 level 101 target 96, bus 2345 us after rx (rx frame
/// 1232), right 32 frames -20 dBFS 24 bit" (usb_audio.c, usb_audio_marker_poll).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkerReply {
	pub seq: i64,
	/// "sent", "lost", "not streaming", "busy"
	pub status: String,
	pub frame: Option<i64>,
	pub index: Option<i64>,
	pub level: Option<i64>,
	pub target: Option<i64>,
	pub bus_us: Option<i64>,
	pub rx_frame: Option<i64>,
	pub frames: Option<i64>,
	pub bits: Option<i64>,
}

static SENT: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"usb audio marker (\d+): frame (\d+) index (\d+) level (-?\d+) target (\d+), bus (\d+) us after rx \(rx frame (\d+)\), right (\d+) frames -20 dBFS (\d+) bit")
		.expect("regex")
});
static OTHER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"usb audio marker ?(\d+)?: (lost|not streaming|busy)").expect("regex"));
static ECHO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"usb audio echo: held (\d+) us").expect("regex"));
static VOICE_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([ *]?)\s*(\d+) (\S.*)$").expect("regex"));
static VOICE_SELECTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^voice \d+ (.+)$").expect("regex"));
static LOAD_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"synth blocks (\d+) avg (\d+) peak (\d+) budget (\d+)").expect("regex"));
static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d{4}-\d\d-\d\d_v[\w.\-]+").expect("regex"));

impl MarkerReply {
	pub fn status_only(seq: i64, status: &str) -> Self {
		Self {
			seq,
			status: status.into(),
			frame: None,
			index: None,
			level: None,
			target: None,
			bus_us: None,
			rx_frame: None,
			frames: None,
			bits: None,
		}
	}

	pub fn sent(&self) -> bool {
		self.status == "sent"
	}

	pub fn parse(line: &str) -> Option<MarkerReply> {
		if let Some(m) = SENT.captures(line) {
			let g = |i: usize| m[i].parse::<i64>().ok();
			return Some(MarkerReply {
				seq: g(1)?,
				status: "sent".into(),
				frame: g(2),
				index: g(3),
				level: g(4),
				target: g(5),
				bus_us: g(6),
				rx_frame: g(7),
				frames: g(8),
				bits: g(9),
			});
		}
		let o = OTHER.captures(line)?;
		Some(Self::status_only(o.get(1).and_then(|s| s.as_str().parse().ok()).unwrap_or(0), &o[2]))
	}
}

/// "usb audio echo: held 1234 us": from the command's OUT packet to the SOF that flushes the reply.
pub fn parse_echo(line: &str) -> Option<i64> {
	ECHO.captures(line).and_then(|m| m[1].parse().ok())
}

/// A command and its reply, with times on the audio clock: `sent_us` the transfer was submitted,
/// `written_us` it completed, `reply_us` the reply's last line arrived.
#[derive(Clone, Debug, PartialEq)]
pub struct Exchange<T> {
	pub reply: Option<T>,
	pub sent_us: i64,
	pub written_us: i64,
	pub reply_us: i64,
}

impl<T> Exchange<T> {
	pub fn new(reply: Option<T>, sent_us: i64, written_us: i64, reply_us: i64) -> Self {
		Self { reply, sent_us, written_us, reply_us }
	}

	pub fn rtt_us(&self) -> i64 {
		self.reply_us - self.sent_us
	}
}

pub trait BoardConsole {
	fn label(&self) -> String;
	fn version(&self) -> LocalBoxFuture<'_, Option<String>>;
	fn echo(&self) -> LocalBoxFuture<'_, Exchange<i64>>;
	fn marker(&self) -> LocalBoxFuture<'_, Exchange<MarkerReply>>;
	fn usb_stats(&self) -> LocalBoxFuture<'_, Option<UsbAudioStats>>;
	fn set_target(&self, frames: i64) -> LocalBoxFuture<'_, Option<i64>>;
	fn close(&self) -> LocalBoxFuture<'_, ()>;
}

fn cmd(s: &str) -> Vec<u8> {
	format!("Stc{s}").into_bytes()
}

/// The real board over USB (the bulk console, interface 2: only one program can hold it).
pub struct UsbConsole {
	rt: Rt,
	service: UsbService,
	t: Rc<UsbTransport>,
	/// sa_clock_us - striso_usb::now_micros.
	pub clock_offset_us: i64,
	lines: Signal<(String, i64)>,
	_reader: Task<()>,
}

impl UsbConsole {
	/// Opens the console, retrying a busy board every `retry_every` until `give_up_after` (another
	/// program may hold it for a moment); None when there is no board or it stays busy.
	pub async fn open(
		rt: &Rt,
		clock_offset_us: i64,
		give_up_after: Duration,
		retry_every: Duration,
		log: &dyn Fn(&str),
	) -> Option<UsbConsole> {
		let service = UsbService::new();
		let t0 = Instant::now();
		loop {
			let t = Rc::new(service.transport());
			let timed = t.take_timed_data();
			drop(t.take_data()); // (only the timed bytes are read here)
			match t.open().await {
				Ok(()) => {
					let lines: Signal<(String, i64)> = Signal::new();
					let l = lines.clone();
					let reader = rt.spawn(async move {
						let mut buf = Vec::new();
						let mut timed = timed;
						while let Some((bytes, at)) = timed.next().await {
							for b in bytes {
								if b == 10 {
									let s: String = buf.drain(..).map(|c: u8| c as char).collect::<String>().trim().to_string();
									if !s.is_empty() {
										l.emit(&(s, at as i64 + clock_offset_us));
									}
								} else if b != 13 && (32..127).contains(&b) {
									buf.push(b);
								}
							}
						}
					});
					let c = UsbConsole { rt: rt.clone(), service, t, clock_offset_us, lines, _reader: reader };
					let _ = c.t.write(Cmd::stream_off(), WRITE_TIMEOUT).await; // nothing but replies from here
					rt.sleep(Duration::from_millis(150)).await;
					return Some(c);
				}
				Err(e) => {
					if e.code == UsbErrorCode::Busy && t0.elapsed() < give_up_after {
						log(&format!("the board is busy ({}): again in {} s", e.message, retry_every.as_secs()));
						rt.sleep(retry_every).await;
						continue;
					}
					log(&format!("no console: {}", e.message));
					service.dispose();
					return None;
				}
			}
		}
	}

	/// Sends `bytes` and collects lines until `take` gives a value, or `timeout`.
	async fn ask<T: Clone + 'static>(&self, bytes: Vec<u8>, take: impl Fn(&str) -> Option<T> + 'static, timeout: Duration) -> Exchange<T> {
		let done: Completer<(T, i64)> = Completer::new();
		let d = done.clone();
		let sub = self.lines.listen(move |(l, at)| {
			if let Some(v) = take(l) {
				d.complete((v, *at));
			}
		});
		let (s0, w0) = match self.t.write_timed(bytes, WRITE_TIMEOUT).await {
			Ok((s, w)) => (s as i64, w as i64),
			Err(_) => (now_micros() as i64, now_micros() as i64),
		};
		let r = self.rt.timeout(timeout, done.wait()).await;
		drop(sub);
		let off = self.clock_offset_us;
		match r {
			Some((v, at)) => Exchange::new(Some(v), s0 + off, w0 + off, at),
			None => Exchange::new(None, s0 + off, w0 + off, now_micros() as i64 + off),
		}
	}

	/// The voices ('v'): (index, name, current).
	pub async fn voices(&self) -> Vec<(i64, String, bool)> {
		let out = Rc::new(RefCell::new(Vec::new()));
		let o = out.clone();
		let re = &*VOICE_LINE;
		self.ask::<bool>(
			Cmd::voices(),
			move |l| {
				if let Some(m) = re.captures(l)
					&& !l.starts_with("usb audio")
				{
					o.borrow_mut().push((m[2].parse().unwrap_or(0), m[3].to_string(), &m[1] == "*"));
				}
				None
			},
			Duration::from_millis(400),
		)
		.await;
		out.take()
	}

	/// Selects voice `n` (StcW, any entry): its name, or None.
	pub async fn select_voice(&self, n: i32) -> Option<String> {
		let c = select_voice_command(n).ok()?;
		let re = &*VOICE_SELECTED;
		self.ask::<String>(c, move |l| re.captures(l).map(|m| m[1].to_string()), Duration::from_millis(800)).await.reply
	}

	/// The synth's DSP load since the last call ('L'): (blocks, avg, peak, budget cycles).
	pub async fn synth_load(&self) -> Option<(i64, i64, i64, i64)> {
		let re = &*LOAD_LINE;
		self.ask::<(i64, i64, i64, i64)>(
			Cmd::load(),
			move |l| {
				let m = re.captures(l)?;
				let g = |i: usize| m[i].parse::<i64>().ok();
				Some((g(1)?, g(2)?, g(3)?, g(4)?))
			},
			Duration::from_millis(600),
		)
		.await
		.reply
	}
}

impl BoardConsole for UsbConsole {
	fn label(&self) -> String {
		self.t.label()
	}

	fn version(&self) -> LocalBoxFuture<'_, Option<String>> {
		let re = &*VERSION;
		// V turns the stream off and flushes the queue: fine here
		async move {
			self.ask::<String>(Cmd::version(), move |l| re.find(l).map(|m| m.as_str().to_string()), Duration::from_millis(600)).await.reply
		}
		.boxed_local()
	}

	fn echo(&self) -> LocalBoxFuture<'_, Exchange<i64>> {
		self.ask::<i64>(cmd("l0"), parse_echo, Duration::from_millis(300)).boxed_local()
	}

	fn marker(&self) -> LocalBoxFuture<'_, Exchange<MarkerReply>> {
		self.ask::<MarkerReply>(cmd("l1"), MarkerReply::parse, Duration::from_millis(400)).boxed_local()
	}

	fn usb_stats(&self) -> LocalBoxFuture<'_, Option<UsbAudioStats>> {
		async move {
			let lines = Rc::new(RefCell::new(Vec::<String>::new()));
			let l = lines.clone();
			let r = self
				.ask::<bool>(
					Cmd::usb_audio(),
					move |x| {
						if !is_usb_audio_line(x) {
							return None;
						}
						l.borrow_mut().push(x.to_string());
						if is_last_usb_audio_line(x) { Some(true) } else { None }
					},
					Duration::from_millis(600),
				)
				.await;
			let lines = lines.take();
			if r.reply != Some(true) && lines.is_empty() {
				return None;
			}
			parse_usb_audio_stats(&lines)
		}
		.boxed_local()
	}

	fn set_target(&self, frames: i64) -> LocalBoxFuture<'_, Option<i64>> {
		async move {
			let c = Cmd::usb_audio_target(frames as i32).ok()?;
			self.ask::<i32>(c, parse_usb_audio_target, Duration::from_millis(600)).await.reply.map(i64::from)
		}
		.boxed_local()
	}

	fn close(&self) -> LocalBoxFuture<'_, ()> {
		async move {
			self.t.close().await;
			self.service.dispose();
		}
		.boxed_local()
	}
}

/// A board for runs without hardware: deterministic replies from a fixed model (the bench's own
/// tests and CI). It cannot put a marker into a real input, so the simulated usb-in also builds
/// the capture side (see sim.rs).
pub struct SimConsole {
	seq: Cell<i64>,
	pub target: Cell<i64>,
	now: Cell<i64>,
	clock: Box<dyn Fn() -> i64>,
}

impl SimConsole {
	pub fn new(clock: Box<dyn Fn() -> i64>) -> Self {
		Self { seq: Cell::new(0), target: Cell::new(96), now: Cell::new(0), clock }
	}

	fn t(&self) -> i64 {
		let c = (self.clock)();
		let n = if c > self.now.get() { c } else { self.now.get() + 1 };
		self.now.set(n);
		n
	}
}

impl BoardConsole for SimConsole {
	fn label(&self) -> String {
		"simulated board".into()
	}

	fn version(&self) -> LocalBoxFuture<'_, Option<String>> {
		async { Some("sim_v0".to_string()) }.boxed_local()
	}

	fn echo(&self) -> LocalBoxFuture<'_, Exchange<i64>> {
		let s = self.t();
		// 150 us out, held 1450 us, 150 us back
		async move { Exchange::new(Some(1450), s, s + 150, s + 1750) }.boxed_local()
	}

	fn marker(&self) -> LocalBoxFuture<'_, Exchange<MarkerReply>> {
		let s = self.t();
		let seq = self.seq.get() + 1;
		self.seq.set(seq);
		let r = MarkerReply {
			seq,
			status: "sent".into(),
			frame: Some(seq * 7 % 2048),
			index: Some(0),
			level: Some(100),
			target: Some(self.target.get()),
			bus_us: Some(1900),
			rx_frame: Some(0),
			frames: Some(32),
			bits: Some(24),
		};
		async move { Exchange::new(Some(r), s, s + 150, s + 3700) }.boxed_local()
	}

	fn usb_stats(&self) -> LocalBoxFuture<'_, Option<UsbAudioStats>> {
		let target = self.target.get();
		let lines = [
			"usb audio (UAC2): streaming 48000 Hz 24 bit (alt 1), source synth".to_string(),
			"since last U: packets sent 2000 missed 0 (host skipped 0, flushed early 0); built 2000 (47:2 48:1996 49:2)".into(),
			format!("ring: level 100 now, 96 filtered, 70..128 before packets (target {target} = {} us, of 512)", target * 1000 / 48),
			"faults: underruns 0 overruns 0 primes 0 (silent packets 0), fast starts 0".into(),
			"frames: not ready at SOF 0; SOF late (>1.1 ms) 0 lost 0, max interval 1010 us".into(),
			"cpu: usb audio ISR hooks 9000000 cycles = 0.22% of 2000 ms".into(),
		];
		async move { parse_usb_audio_stats(&lines) }.boxed_local()
	}

	fn set_target(&self, frames: i64) -> LocalBoxFuture<'_, Option<i64>> {
		if frames != 0 {
			self.target.set(frames.clamp(49, 256));
		}
		let t = self.target.get();
		async move { Some(t) }.boxed_local()
	}

	fn close(&self) -> LocalBoxFuture<'_, ()> {
		async {}.boxed_local()
	}
}
