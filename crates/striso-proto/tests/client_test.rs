//! The client without a board: the engine-slot lines, a firmware that doesn't answer, an unplug; a
//! scripted board's byte pattern end to end through the stream; the live state. The client against
//! a board: crates/striso-virtual's client tests (the virtual board).
mod support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use futures::FutureExt;
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use striso_proto::rt::{Completer, ManualRuntime, Rt, Task};
use striso_proto::{client::*, layout::*, modules::*, protocol::*, transport::*};
use support::{SilentTransport, fixture_key_layout};

/// The key at 0 0 (D4): the key the scripted board plays.
fn d_key(l: &KeyLayout) -> i32 {
	l.keys.iter().find(|k| k.c0 == 0 && k.c1 == 0).expect("D4").id
}

fn ascii(s: &str) -> Vec<u8> {
	s.bytes().collect()
}

const LOAD: &str = "synth blocks 1526 avg 40210 peak 61002 budget 314572 cycles\r\n";

fn motion(k: i32) -> Vec<u8> {
	encode_message_i(Src::Accel, 8, &[12 + k % 5, -30, 1021, 1024, 40 - k % 80, 3, -2])
}

fn key(id: i32, p: i32) -> Vec<u8> {
	encode_message_i(Src::Dis, id, &[p, 120, -400, 900])
}

/// one second of board output: 62 motion frames, key frames for a held D4, an L reply that the
/// stream splits at several points
fn board_second(d: i32, with_keys: bool, split_text: bool) -> Vec<u8> {
	let mut out = Vec::new();
	let text = ascii(LOAD);
	let mut ti = 0;
	for k in 0..62 {
		out.extend(motion(k));
		if with_keys {
			for j in 0..11 {
				out.extend(key(d, 2000 + 10 * j));
			}
		}
		if k >= 20 && ti < text.len() {
			let n = if split_text { 7 } else { text.len() };
			out.extend_from_slice(&text[ti..text.len().min(ti + n)]);
			ti += n;
		}
	}
	out
}

fn packets(bytes: &[u8]) -> Vec<Vec<u8>> {
	bytes.chunks(64).map(<[u8]>::to_vec).collect()
}

/// Answers the connect sequence like the firmware does, streams after 'S'.
struct ScriptedBoard {
	rt: Rt,
	d: i32,
	ignore_first_s: bool,
	s_count: Cell<i32>,
	/// the voice list's end line held back (a list the connection's end cuts short)
	no_voices_end: Cell<bool>,
	k: Rc<Cell<i32>>,
	streaming: Rc<Cell<bool>>,
	timer: RefCell<Option<Task<()>>>,
	tx: mpsc::UnboundedSender<Vec<u8>>,
	rx: RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
	lost: Completer<UsbError>,
}

impl ScriptedBoard {
	fn new(rt: Rt, d: i32, ignore_first_s: bool) -> Rc<Self> {
		let (tx, rx) = mpsc::unbounded();
		Rc::new(Self {
			rt,
			d,
			ignore_first_s,
			s_count: Cell::new(0),
			no_voices_end: Cell::new(false),
			k: Rc::default(),
			streaming: Rc::default(),
			timer: RefCell::new(None),
			tx,
			rx: RefCell::new(Some(rx)),
			lost: Completer::new(),
		})
	}
}

impl Transport for ScriptedBoard {
	fn label(&self) -> String {
		"scripted".into()
	}
	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.rx.borrow_mut().take().expect("once")
	}
	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		self.lost.wait()
	}
	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let (tx, k, streaming, d) = (self.tx.clone(), self.k.clone(), self.streaming.clone(), self.d);
		*self.timer.borrow_mut() = Some(self.rt.periodic(Duration::from_millis(16), move || {
			if !streaming.get() {
				return;
			}
			let mut bytes = Vec::new();
			for _ in 0..2 {
				bytes.extend(motion(k.get()));
				k.set(k.get() + 1);
				bytes.extend(key(d, 3000));
			}
			for p in packets(&bytes) {
				let _ = tx.unbounded_send(p);
			}
		}));
		async { Ok(()) }.boxed_local()
	}
	fn write(&self, b: Vec<u8>, _timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let reply = |s: &str| {
			let tx = self.tx.clone();
			let s = s.to_string();
			self.rt
				.timer(Duration::from_millis(2), move || {
					for p in packets(&ascii(&s)) {
						let _ = tx.unbounded_send(p);
					}
				})
				.detach();
		};
		match b.get(3).copied().unwrap_or(0) {
			b'V' => {
				self.streaming.set(false);
				reply("striso_control_strisoboard_v2.2.4 X Y\r\n");
			}
			b'v' => reply(if self.no_voices_end.get() {
				"* 0 va:classic\r\n  1 va:pad\r\n"
			} else {
				"* 0 va:classic\r\n  1 va:pad\r\nv end\r\n"
			}),
			b'p' => reply("params 0 va:classic 1\r\n0 gain level 3f000000 40a00000 40133333 0\r\n"),
			b'f' => reply("params 1 fx 0\r\n"),
			b'L' => reply(LOAD),
			b'S' => {
				self.s_count.set(self.s_count.get() + 1);
				if !(self.ignore_first_s && self.s_count.get() == 1) {
					self.streaming.set(true);
				}
			}
			_ => {}
		}
		async { Ok(()) }.boxed_local()
	}
	fn close(&self) -> LocalBoxFuture<'static, ()> {
		*self.timer.borrow_mut() = None;
		async {}.boxed_local()
	}
}

/// The stream's messages as they came: source, id, values.
type Messages = Rc<RefCell<Vec<(Src, i32, Vec<i32>)>>>;

async fn connect_like_the_app(rt: &Rt, board: Rc<dyn Transport>) -> (Rc<StrisoClient>, Messages) {
	let c = StrisoClient::new(board, rt.clone());
	let got: Messages = Rc::default();
	let g = got.clone();
	c.set_on_stream(Some(Rc::new(move |src, id, v: &[i32], n| g.borrow_mut().push((src, id, v[..n].to_vec())))));
	c.connect().await.expect("connected");
	// (the scripted board answers what it was given: the rest times out, as an older firmware's)
	let _ = c.get_version().await;
	let _ = c.list_voices().await;
	let _ = c.get_params(Target::Voice).await;
	let _ = c.get_params(Target::Fx).await;
	c.start_stream();
	(c, got)
}

/// Calls `get_load` every `every`, as the app's load poll does.
fn poll_load(rt: &Rt, c: &Rc<StrisoClient>, every: u64) -> Task<()> {
	let (c, r) = (c.clone(), rt.clone());
	rt.periodic(Duration::from_millis(every), move || {
		let c = c.clone();
		r.spawn(async move {
			let _ = c.get_load().await;
		})
		.detach();
	})
}

// without a board ---------------------------------------------------------------------------------

#[test]
fn without_a_board_module_lines_the_slot_list_install_and_erase_replies_crc32() {
	const LIMITS: &str = "slot limits hot 24576 stream 102400 bulk 163840 stack 3072 voices 10 abi 2 image 16776896";
	assert!(parse_module_slots(&[LIMITS, "slot 2 empty"]).is_none(), "cut off");
	assert!(parse_module_slots(&["slot 2 empty", "slot end"]).is_none(), "no limits first");
	assert!(parse_module_slots(&["slot limits hot 1 stream 2", "slot end"]).is_none(), "limits cut off");
	let all = parse_module_slots(&[
		LIMITS,
		"slot 2 partial",
		"slot 3 accordion 0.1.0 2 61440 ok",
		"slot 4 bowed 1.2 1 50000 disabled: abi 1, firmware has 2",
		"slot 5 - - - - disabled: header crc",
		"slot end",
	])
	.unwrap();
	assert_eq!(all.limits, SlotLimits { hot: 24576, stream: 102400, bulk: 163840, stack: 3072, voices: 10, abi: 2, image: 16776896 });
	let l = all.slots;
	assert_eq!(
		l.iter().map(|s| s.state).collect::<Vec<_>>(),
		vec![SlotState::Partial, SlotState::Ok, SlotState::Disabled, SlotState::Disabled]
	);
	assert_eq!(
		(l[1].id.as_deref(), l[1].version.as_deref(), l[1].abi, l[1].bytes),
		(Some("accordion"), Some("0.1.0"), Some(2), Some(61440))
	);
	assert_eq!(l[2].reason.as_deref(), Some("abi 1, firmware has 2"));
	assert_eq!((l[3].id.as_deref(), l[3].holds_engine(), l[3].reason.as_deref()), (None, false, Some("header crc")));
	assert_eq!(
		parse_module_line("m begin ok x86_64-windows 4"),
		Some(ModuleLine::Begin(ModuleBegin { tag: "x86_64-windows".into(), free: 4 }))
	);
	assert!(matches!(parse_module_line("m 4096 0a0b0c0d"), Some(ModuleLine::Progress(p)) if p.crc == 0x0a0b0c0d));
	assert!(matches!(parse_module_line("m ok 3 sax 1.0 2"), Some(ModuleLine::Done(d)) if d.slot == 3));
	assert!(matches!(parse_module_line("m erased 4"), Some(ModuleLine::Erased(_))));
	assert!(matches!(parse_module_line("m write 3"), Some(ModuleLine::Write(w)) if w.slot == 3));
	assert_eq!(
		parse_module_line("m err no image for x86_64-windows"),
		Some(ModuleLine::Error(ModuleError { reason: "no image for x86_64-windows".into() }))
	);
	assert!(parse_module_line("slot end").is_none());
	assert_eq!(crc32(b"123456789", 0, 0, None), 0xCBF43926, "zlib's check value");
	assert_eq!(crc32(b"456789", crc32(b"123", 0, 0, None), 0, None), 0xCBF43926, "resumable");
	assert_eq!(module_install_command(&vec![7u8; 70000])[..10], [0x53, 0x74, 0x63, 0x69, 0x73, 0x70, 0x11, 0x01, 0x00, 7]);
	assert_eq!(module_erase_command(3).unwrap(), vec![0x53, 0x74, 0x63, 0x7a, 0x30, 0x33]);
	assert_eq!(module_erase_command(14).unwrap(), vec![0x53, 0x74, 0x63, 0x7a, 0x31, 0x34]);
}

/// The install policy's recovery (one for Striso Live and the board tool): it names the module a
/// stopped reinstall took, and only that.
#[test]
fn the_recovery_names_the_module_a_stopped_reinstall_took() {
	let held = |k: i32, id: Option<&str>| ModuleSlot {
		id: id.map(str::to_string),
		version: id.map(|_| "6e18fbb".to_string()),
		..ModuleSlot::new(k, if id.is_some() { SlotState::Ok } else { SlotState::Empty })
	};
	let r = install_recovery(&ClientError::Refused("read-back crc".into()), Some(1), Some(&held(1, Some("modal"))));
	assert!(r.contains("Slot 1 held modal 6e18fbb") && r.contains("is gone") && r.contains("keep their modules"), "{r}");
	let r = install_recovery(&ClientError::Refused("crc".into()), Some(4), Some(&held(4, None)));
	assert!(!r.contains("held") && !r.contains("staged"), "{r}");
	let r = install_recovery(&ClientError::Refused(ERASE_FAILED.into()), Some(4), None);
	assert!(r.contains("couldn't be staged lists as 'empty'"), "{r}");
	// an unplug after `m write` is a power loss: the neighbours may be lost
	for e in [ClientError::Closed, ClientError::TimedOut] {
		let r = install_recovery(&e, Some(7), Some(&held(7, Some("bowed"))));
		assert!(r.contains("Slot 7 held bowed") && r.contains("staged in RAM"), "{r}");
	}
	// before `m write`, nothing was written
	let r = install_recovery(&ClientError::Closed, None, None);
	assert!(r.starts_with("Nothing was written") && !r.contains("staged"), "{r}");
	assert!(INSTALL_RISK.contains("never written"));
}

#[test]
fn without_a_board_a_request_not_answered_times_out_within_its_own_timeout() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let c = StrisoClient::new(Rc::new(SilentTransport::default()), rt.clone());
	m.block_on(async move {
		c.connect().await.unwrap();
		let t0 = rt.now();
		assert_eq!(c.list_module_slots().await, Err(ClientError::TimedOut));
		assert_eq!(rt.now() - t0, Duration::from_millis(600));
		c.disconnect().await;
	});
}

#[test]
fn without_a_board_unplug_is_reported_and_pending_commands_resolve() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let t = Rc::new(SilentTransport::default());
	let c = StrisoClient::new(t.clone(), rt.clone());
	m.block_on(async move {
		c.connect().await.unwrap();
		let reason: Rc<RefCell<Option<UsbError>>> = Rc::default();
		let r2 = reason.clone();
		c.closed.listen(move |e| *r2.borrow_mut() = e.clone()).detach();
		let c2 = c.clone();
		let pending = rt.spawn(async move { c2.get_params(Target::Voice).await.ok() });
		rt.sleep(Duration::from_millis(1)).await;
		t.unplug();
		assert_eq!(pending.await, None);
		rt.sleep(Duration::from_millis(1)).await;
		assert_eq!(reason.borrow().as_ref().map(|e| e.code), Some(UsbErrorCode::Unplugged));
		assert!(!c.is_open());
	});
}

/// A lost connection's transport still holds what it opened (a USB interface, the service's claim
/// on the board: the next connection would find the board busy) until it is closed: disconnect
/// closes it, once.
#[test]
fn without_a_board_disconnect_after_an_unplug_closes_the_transport_once() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let t = Rc::new(SilentTransport::default());
	let c = StrisoClient::new(t.clone(), rt.clone());
	let t2 = t.clone();
	m.block_on(async move {
		c.connect().await.unwrap();
		t2.unplug();
		rt.sleep(Duration::from_millis(1)).await;
		assert!(!c.is_open());
		assert_eq!(t2.closes.get(), 0);
		c.disconnect().await;
		c.disconnect().await;
		assert_eq!(t2.closes.get(), 1);
	});
	assert_eq!(t.closes.get(), 1);
}

/// A transport whose writes take `write_ms` each (a board that holds its console), counting its
/// closes.
struct SlowTransport {
	rt: Rt,
	write_ms: u64,
	inner: SilentTransport,
}

impl Transport for SlowTransport {
	fn label(&self) -> String {
		"slow".into()
	}
	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.inner.take_data()
	}
	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		self.inner.lost()
	}
	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		self.inner.open()
	}
	fn write(&self, _bytes: Vec<u8>, _timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		let (rt, d) = (self.rt.clone(), Duration::from_millis(self.write_ms));
		async move {
			rt.sleep(d).await;
			Ok(())
		}
		.boxed_local()
	}
	fn close(&self) -> LocalBoxFuture<'static, ()> {
		self.inner.close()
	}
}

/// The app gives a disconnect 2 s; a write in flight that the board holds longer (an install's
/// piece during the slot's erase) must not leave the transport open (the board claimed until the
/// app restarts): the close goes on after the caller stopped waiting.
#[test]
fn without_a_board_a_disconnect_given_up_by_its_caller_still_closes_the_transport() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let t = Rc::new(SlowTransport { rt: rt.clone(), write_ms: 3000, inner: SilentTransport::default() });
	let c = StrisoClient::new(t.clone(), rt.clone());
	let r = rt.clone();
	m.block_on(async move {
		c.connect().await.unwrap();
		drop(c.send(b"Stcy".to_vec())); // queued now, nobody waits for it
		rt.sleep(Duration::from_millis(1)).await;
		assert!(rt.timeout(Duration::from_secs(2), c.disconnect()).await.is_none(), "given up");
		assert_eq!(t.inner.closes.get(), 0, "the write still in flight");
		// then the stream off, 3 s more
		r.sleep(Duration::from_secs(2)).await;
		assert_eq!(t.inner.closes.get(), 0, "the stream off still in flight");
		r.sleep(Duration::from_secs(2)).await;
		assert_eq!(t.inner.closes.get(), 1, "closed once the writes were done");
	});
}

/// After a disconnect nothing sends a request any more: it ends at once (it used to wait for
/// ever, holding its caller).
#[test]
fn without_a_board_a_request_after_disconnect_ends_at_once() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let c = StrisoClient::new(Rc::new(SilentTransport::default()), rt.clone());
	m.block_on(async move {
		c.connect().await.unwrap();
		c.disconnect().await;
		let t0 = rt.now();
		assert_eq!(rt.timeout(Duration::from_secs(5), c.get_state()).await.expect("it ends"), Err(ClientError::Closed));
		assert_eq!(rt.now(), t0);
	});
}

/// A write after the cable was pulled did not reach the board: it says so.
#[test]
fn without_a_board_a_write_after_an_unplug_fails() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let t = Rc::new(SilentTransport::default());
	let c = StrisoClient::new(t.clone(), rt.clone());
	m.block_on(async move {
		c.connect().await.unwrap();
		assert!(c.send(b"Stcy".to_vec()).await.is_ok());
		t.unplug();
		rt.sleep(Duration::from_millis(1)).await;
		assert!(c.send(b"Stcy".to_vec()).await.is_err(), "after the unplug");
		c.disconnect().await;
		assert!(c.send(b"Stcy".to_vec()).await.is_err(), "after the disconnect");
	});
}

/// A disconnect sends what was asked for before it, the parameter value the throttle still held
/// among it, then the stream off (the client's: a transport only lets go), all before the close.
#[test]
fn without_a_board_a_disconnect_sends_the_held_writes_then_the_stream_off_before_the_close() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let t = Rc::new(SilentTransport::default());
	let c = StrisoClient::new(t.clone(), rt.clone());
	let t2 = t.clone();
	m.block_on(async move {
		c.connect().await.unwrap();
		c.start_stream();
		c.set_param(Target::Voice, 0, 1.0);
		rt.sleep(Duration::from_millis(1)).await;
		c.set_param(Target::Voice, 0, 2.0); // within 16 ms of the last: held by the throttle
		let queued = c.send(b"Stcy".to_vec());
		c.disconnect().await;
		assert_eq!(queued.await, Ok(()), "a write asked for before the disconnect went out");
	});
	let w = t2.writes.borrow();
	let held = pack_set_params(&[ParamWrite::new(Target::Voice, 0, 2.0)]);
	let at = |b: &[u8]| w.iter().position(|(x, _)| x == b);
	let (v2, off) = (at(&held[0]).expect("the held value written"), at(&Cmd::stream_off()).expect("the stream off written"));
	assert!(v2 < off && off == w.len() - 1, "the stream off last: {w:?}");
	assert!(w.iter().all(|(_, closed)| !closed), "every write before the close");
	assert_eq!(t2.closes.get(), 1);
}

/// A client connects once (its transport's data is taken once): a second connect is an error, not
/// a panic.
#[test]
fn without_a_board_a_second_connect_is_an_error() {
	let m = ManualRuntime::new();
	let c = StrisoClient::new(Rc::new(SilentTransport::default()), m.rt());
	m.block_on(async move {
		c.connect().await.unwrap();
		assert!(c.connect().await.is_err(), "while connected");
		c.disconnect().await;
		assert!(c.connect().await.is_err(), "after a disconnect");
	});
}

/// One rule for every reply: one cut short is an error, whatever part of it came. Two voices and
/// then the connection's end, before `v end`, is not a list of two.
#[test]
fn board_byte_pattern_a_voice_list_cut_short_by_the_connections_end_is_an_error() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let layout = fixture_key_layout();
	let board = ScriptedBoard::new(rt.clone(), d_key(&layout), false);
	let b2 = board.clone();
	m.block_on(async move {
		let c = StrisoClient::new(b2.clone(), rt.clone());
		c.connect().await.unwrap();
		assert_eq!(c.list_voices().await.map(|v| v.len()), Ok(2), "a whole list");
		b2.no_voices_end.set(true);
		let c2 = c.clone();
		let list = rt.spawn(async move { c2.list_voices().await });
		rt.sleep(Duration::from_millis(30)).await; // its lines came; it waits for `v end`
		b2.lost.complete(UsbError::unplugged());
		assert_eq!(list.await, Err(ClientError::Closed));
	});
}

// board byte pattern ------------------------------------------------------------------------------

#[test]
fn board_byte_pattern_headers_0x9f_and_0x84_l_reply_split_by_frames_64_byte_packets() {
	let layout = fixture_key_layout();
	let d = d_key(&layout);
	assert_eq!(motion(0)[0], 0x9f);
	assert_eq!(key(d, 1)[0], 0x84);
	for split in [false, true] {
		let counts = Rc::new(Cell::new((0, 0)));
		let lines: Rc<RefCell<Vec<String>>> = Rc::default();
		let (c2, l2) = (counts.clone(), lines.clone());
		let mut p = StreamParser::new(
			Box::new(move |src, id, v, n| {
				let (mo, ke) = c2.get();
				if src == Src::Accel && n == 7 {
					assert_eq!(v[2], 1021);
					c2.set((mo + 1, ke));
				} else if src == Src::Dis && n == 4 && id == d {
					assert_eq!(v[3], 900);
					c2.set((mo, ke + 1));
				} else {
					panic!("unexpected message {src:?} {id} {n}");
				}
			}),
			Box::new(move |l| l2.borrow_mut().push(l)),
		);
		for s in 0..3 {
			for pk in packets(&board_second(d, s > 0, split)) {
				p.push(&pk);
			}
		}
		assert_eq!(counts.get(), (3 * 62, 2 * 62 * 11));
		assert_eq!(*lines.borrow(), vec![LOAD.trim().to_string(); 3]);
		assert_eq!(p.stats.truncated, 0);
	}
}

#[test]
fn board_byte_pattern_the_app_connect_sequence_gets_the_stream_through_whole() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let layout = fixture_key_layout();
	let board = ScriptedBoard::new(rt.clone(), d_key(&layout), false);
	let d = d_key(&layout);
	m.block_on(async move {
		let (c, got) = connect_like_the_app(&rt, board).await;
		let poll = poll_load(&rt, &c, 200);
		rt.sleep(Duration::from_millis(800)).await;
		drop(poll);
		{
			let got = got.borrow();
			assert!(got.len() > 40);
			assert!(got.iter().any(|(src, _, v)| *src == Src::Accel && v[2] == 1021), "the motion, whole");
			assert!(got.iter().any(|(src, id, v)| *src == Src::Dis && *id == d && v[0] >= 2000), "the held key, whole");
		}
		assert_eq!(c.diagnostics().parser.truncated, 0);
		c.disconnect().await;
	});
}

/// A parameter list says which values in it are older than the app's: the parameters whose latest
/// write went to the board after the request, or waits (throttled) still.
#[test]
fn board_byte_pattern_a_param_list_names_the_values_written_after_its_request() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let layout = fixture_key_layout();
	let board = ScriptedBoard::new(rt.clone(), d_key(&layout), false);
	m.block_on(async move {
		let c = StrisoClient::new(board, rt.clone());
		c.connect().await.expect("connected");
		// written before the request: the list has it
		c.set_param(Target::Voice, 0, 1.0);
		rt.sleep(Duration::from_millis(1)).await;
		assert_eq!(c.get_params(Target::Voice).await.expect("a list").stale, Vec::<u8>::new());
		// written while the request waits for its reply: the list is older for it
		let c2 = c.clone();
		let list = rt.spawn(async move { c2.get_params(Target::Voice).await.ok() });
		rt.sleep(Duration::from_millis(1)).await;
		c.set_param(Target::Voice, 0, 2.0);
		rt.sleep(Duration::from_millis(17)).await;
		assert_eq!(list.await.expect("a list").stale, vec![0]);
		// a write the throttle holds back (twice within 16 ms) when the request goes
		c.set_param(Target::Voice, 0, 3.0);
		c.set_param(Target::Voice, 0, 4.0);
		rt.sleep(Duration::from_millis(1)).await;
		c.set_param(Target::Voice, 0, 5.0);
		let l = c.get_params(Target::Voice).await.expect("a list");
		assert_eq!(l.stale, vec![0], "the throttled write went after the request");
		rt.sleep(Duration::from_millis(20)).await;
		assert_eq!(c.get_params(Target::Voice).await.expect("a list").stale, Vec::<u8>::new(), "all written: none");
		assert_eq!(c.get_params(Target::Fx).await.expect("a list").stale, Vec::<u8>::new(), "another target's: none");
		c.disconnect().await;
	});
}

#[test]
fn board_byte_pattern_the_watchdog_sends_s_again_when_only_text_arrives_for_3_s() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let layout = fixture_key_layout();
	let board = ScriptedBoard::new(rt.clone(), d_key(&layout), true);
	let b2 = board.clone();
	m.block_on(async move {
		let (c, got) = connect_like_the_app(&rt, b2).await;
		let events: Rc<RefCell<Vec<i64>>> = Rc::default();
		let e2 = events.clone();
		c.restreams.listen(move |q| e2.borrow_mut().push(*q)).detach();
		let poll = poll_load(&rt, &c, 500);
		rt.sleep(Duration::from_millis(4800)).await;
		drop(poll);
		assert_eq!(board.s_count.get(), 2, "S sent a second time");
		assert_eq!(events.borrow().len(), 1);
		assert!(got.borrow().len() > 20);
		assert_eq!(c.diagnostics().restarts, 1);
		c.disconnect().await;
		assert_eq!(Cmd::stream_on(), vec![0x53, 0x74, 0x63, 0x53]);
	});
}

// an engine package's install ---------------------------------------------------------------------

/// A board that takes an install (Stci) as the firmware does: "m begin", a crc32 (upper-case hex,
/// as chprintf writes it) at every 4 KB boundary, "m ok"; or, with `fail_at`, "m err <why>" once
/// that many package bytes arrived. Every write is noted with its time, and its timeout.
struct InstallBoard {
	rt: Rt,
	tx: RefCell<Option<mpsc::UnboundedSender<Vec<u8>>>>,
	rx: RefCell<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
	lost: Completer<UsbError>,
	fail_at: Option<(usize, &'static str)>,
	pkg: RefCell<Vec<u8>>,
	want: Cell<usize>,
	answered: Cell<bool>,
	writes: RefCell<Vec<(Duration, Vec<u8>)>>,
	timeouts: RefCell<Vec<Duration>>,
}

impl InstallBoard {
	fn new(rt: Rt, fail_at: Option<(usize, &'static str)>) -> Rc<Self> {
		let (tx, rx) = mpsc::unbounded();
		Rc::new(Self {
			rt,
			tx: RefCell::new(Some(tx)),
			rx: RefCell::new(Some(rx)),
			lost: Completer::new(),
			fail_at,
			pkg: RefCell::default(),
			want: Cell::new(0),
			answered: Cell::new(false),
			writes: RefCell::default(),
			timeouts: RefCell::default(),
		})
	}

	fn say(&self, s: &str) {
		if let Some(tx) = self.tx.borrow().as_ref() {
			let _ = tx.unbounded_send(s.as_bytes().to_vec());
		}
	}

	fn take(&self, bytes: &[u8]) {
		if bytes.starts_with(b"Stci") {
			self.want.set(u32::from_le_bytes(bytes[5..9].try_into().unwrap()) as usize);
			self.say("m begin ok x86_64-windows 4\r\n");
			return self.take_package(&bytes[9..]);
		}
		self.take_package(bytes)
	}

	fn take_package(&self, bytes: &[u8]) {
		if self.answered.get() || self.want.get() == 0 {
			return;
		}
		let before = self.pkg.borrow().len();
		self.pkg.borrow_mut().extend_from_slice(bytes);
		let p = self.pkg.borrow().clone();
		if let Some((at, why)) = self.fail_at
			&& p.len() >= at
		{
			self.answered.set(true);
			self.say(&format!("m err {why}\r\n"));
			return;
		}
		for b in (before / 4096 + 1)..=((p.len().min(self.want.get() - 1)) / 4096) {
			self.say(&format!("m {} {:08X}\r\n", b * 4096, crc32(&p, 0, 0, Some(b * 4096))));
		}
		if p.len() >= self.want.get() {
			self.answered.set(true);
			self.say("m write 3\r\nm ok 3 sax 1.0 2\r\n");
		}
	}
}

impl Transport for InstallBoard {
	fn label(&self) -> String {
		"install".into()
	}
	fn take_data(&self) -> mpsc::UnboundedReceiver<Vec<u8>> {
		self.rx.borrow_mut().take().expect("the data, taken once")
	}
	fn lost(&self) -> LocalBoxFuture<'static, UsbError> {
		self.lost.wait()
	}
	fn open(&self) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		async { Ok(()) }.boxed_local()
	}
	fn write(&self, bytes: Vec<u8>, timeout: Duration) -> LocalBoxFuture<'static, Result<(), UsbError>> {
		self.writes.borrow_mut().push((self.rt.now(), bytes.clone()));
		self.timeouts.borrow_mut().push(timeout);
		self.take(&bytes);
		// a USB write takes a moment: the board's reply to a piece comes before the next one goes
		let rt = self.rt.clone();
		async move {
			rt.sleep(Duration::from_millis(2)).await;
			Ok(())
		}
		.boxed_local()
	}
	fn close(&self) -> LocalBoxFuture<'static, ()> {
		let _ = self.tx.borrow_mut().take();
		async {}.boxed_local()
	}
}

fn package(n: usize) -> Vec<u8> {
	(0..n).map(|i| (i * 7 + i / 300) as u8).collect()
}

#[test]
fn an_install_sends_the_package_4_kb_at_a_time() {
	assert!(matches!(parse_module_line("m 4096 0A0B0C0D"), Some(ModuleLine::Progress(p)) if p.crc == 0x0a0b0c0d));
	let m = ManualRuntime::new();
	let b = InstallBoard::new(m.rt(), None);
	let c = StrisoClient::new(b.clone(), m.rt());
	let pkg = package(70000);
	let p2 = pkg.clone();
	let r = m.block_on(async move {
		c.connect().await.unwrap();
		c.install_module(&p2, INSTALL_STALL, None).await
	});
	assert_eq!(r.map(|r| r.done.slot), Ok(3));
	let w = b.writes.borrow();
	let pieces: Vec<usize> = w.iter().skip_while(|(_, x)| !x.starts_with(b"Stci")).skip(1).map(|(_, x)| x.len()).collect();
	assert_eq!(pieces.len(), 70000_usize.div_ceil(4096), "{pieces:?}");
	assert!(pieces.iter().all(|&n| n <= 4096));
	assert_eq!(*b.pkg.borrow(), pkg);
}

/// The slot's erase holds the board's console for up to 2.2 s (its queue full): the package's
/// pieces wait for the board as long as the install waits for its progress; the command itself,
/// like every other write, has the transport's 1 s.
#[test]
fn an_installs_pieces_wait_for_the_board_as_long_as_its_progress_the_command_1_s() {
	let m = ManualRuntime::new();
	let b = InstallBoard::new(m.rt(), None);
	let c = StrisoClient::new(b.clone(), m.rt());
	let r = m.block_on(async move {
		c.connect().await.unwrap();
		c.install_module(&package(20000), Duration::from_secs(20), None).await
	});
	assert!(r.is_ok());
	let (w, t) = (b.writes.borrow(), b.timeouts.borrow());
	let at = w.iter().position(|(_, x)| x.starts_with(b"Stci")).unwrap();
	assert_eq!(t[at], WRITE_TIMEOUT);
	assert_eq!(t[at + 1..].len(), 20000_usize.div_ceil(4096));
	assert!(t[at + 1..].iter().all(|&d| d == Duration::from_secs(20)), "{:?}", &t[at + 1..]);
}

/// An install that ends part way without the board's error (its timeout: the board stopped
/// answering) leaves the board inside the package: the next command waits until the board has
/// dropped it, or it would be read as package bytes.
#[test]
fn an_install_that_times_out_part_way_leaves_the_console_quiet_before_the_next_command() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let b = InstallBoard::new(rt.clone(), None);
	b.answered.set(true); // a board that takes the bytes and says nothing
	let c = StrisoClient::new(b.clone(), rt.clone());
	let rt2 = rt.clone();
	let ended: Rc<Cell<Option<Duration>>> = Rc::default();
	let e2 = ended.clone();
	m.block_on(async move {
		c.connect().await.unwrap();
		let r = c.install_module(&package(70000), Duration::from_millis(10), None).await;
		assert_eq!(r.map(|_| ()), Err(ClientError::TimedOut));
		e2.set(Some(rt2.now()));
		let _ = c.get_change_count().await;
	});
	let w = b.writes.borrow();
	let last_piece = w.iter().take_while(|(_, x)| !x.starts_with(b"Stcy")).last().unwrap().0;
	let next = w.iter().find(|(_, x)| x.starts_with(b"Stcy")).expect("the next command").0;
	assert!(next - last_piece >= BODY_QUIET, "the next command {:?} after the last piece", next - last_piece);
}

/// A disconnect (an unplug of Virtual, a mode switch) during an install cuts the package off: the
/// stream off goes once the board has dropped what it had, or the board would read it as package
/// bytes and keep streaming.
#[test]
fn a_disconnect_during_an_install_sends_the_stream_off_after_the_console_was_quiet() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let b = InstallBoard::new(rt.clone(), None);
	let c = StrisoClient::new(b.clone(), rt.clone());
	let c2 = c.clone();
	m.block_on(async move {
		c.connect().await.unwrap();
		let install = rt.spawn(async move { c2.install_module(&package(70000), INSTALL_STALL, None).await });
		rt.sleep(Duration::from_millis(9)).await; // a few pieces sent
		c.disconnect().await;
		assert_eq!(install.await.map(|_| ()), Err(ClientError::Closed));
	});
	let w = b.writes.borrow();
	let off = w.iter().position(|(_, x)| *x == Cmd::stream_off()).expect("the stream off");
	let last_piece = w[..off].iter().rev().find(|(_, x)| !x.starts_with(b"Stc")).expect("a piece before it").0;
	assert!(w[off].0 - last_piece >= BODY_QUIET, "the stream off {:?} after the last piece", w[off].0 - last_piece);
	assert!(b.pkg.borrow().len() < 70000, "cut off part way");
}

/// After the board's "m err timeout" it reads what comes as commands: the rest of the package must
/// not follow, and nothing else goes until the board has dropped what it had (the console quiet).
#[test]
fn an_install_stops_sending_at_the_boards_first_error_and_the_console_stays_quiet_a_moment() {
	for why in ["timeout: no byte for 140 ms at 8192 of 70000", "slot 3 write failed"] {
		let m = ManualRuntime::new();
		let rt = m.rt();
		let b = InstallBoard::new(rt.clone(), Some((8192, why)));
		let c = StrisoClient::new(b.clone(), rt.clone());
		let pkg = package(70000);
		let t_err: Rc<Cell<Option<Duration>>> = Rc::default();
		let t2 = t_err.clone();
		let rt2 = rt.clone();
		let r = m.block_on(async move {
			c.connect().await.unwrap();
			let r = c.install_module(&pkg, INSTALL_STALL, None).await;
			t2.set(Some(rt2.now()));
			let _ = c.get_change_count().await;
			r
		});
		assert_eq!(r.map(|_| ()), Err(ClientError::Refused(why.into())));
		let w = b.writes.borrow();
		let at = w.iter().position(|(_, x)| x.starts_with(b"Stci")).unwrap();
		let sent: usize = w[at + 1..].iter().filter(|(_, x)| !x.starts_with(b"Stc")).map(|(_, x)| x.len()).sum();
		assert!(sent <= 8192 + 4096, "{why}: {sent} bytes of the package went after the error");
		// the error came with the piece that reached 8192; the next command waited for the quiet
		let err_at = w.iter().take_while(|(_, x)| !x.starts_with(b"Stcy")).filter(|(_, x)| !x.starts_with(b"Stc")).nth(1).unwrap().0;
		let next = w.iter().find(|(_, x)| x.starts_with(b"Stcy")).expect("the next command").0;
		assert!(next - err_at >= BODY_QUIET, "{why}: the next command {:?} after the error", next - err_at);
		assert!(t_err.get().is_some());
	}
}

#[test]
fn a_throttled_edit_and_stream_controls_cannot_split_an_upload() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let b = InstallBoard::new(rt.clone(), None);
	let c = StrisoClient::new(b.clone(), rt.clone());
	m.block_on(async move {
		c.connect().await.unwrap();
		let edit = c.clone();
		rt.timer(Duration::from_millis(9), move || {
			edit.set_param(Target::Voice, 0, 0.5);
			edit.stop_stream();
		})
		.detach();
		let pkg = package(70000);
		c.install_module(&pkg, INSTALL_STALL, None).await.unwrap();
		assert_eq!(*b.pkg.borrow(), pkg);
		rt.sleep(Duration::from_millis(350)).await;
		assert!(b.writes.borrow().iter().any(|(_, w)| w.starts_with(b"StcQ")));
	});
}

#[test]
fn a_late_preset_reply_cannot_be_exported_as_another_id() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let b = InstallBoard::new(rt.clone(), None);
	let c = StrisoClient::new(b.clone(), rt.clone());
	m.block_on(async move {
		c.connect().await.unwrap();
		rt.timer(Duration::from_millis(20), move || {
			b.say("j 1 2\r\nAA\r\nj end\r\nj 2 2\r\nBB\r\nj end\r\n");
		})
		.detach();
		assert_eq!(c.preset_text(2).await.unwrap().text.as_deref(), Some("BB"));
	});
}

#[test]
fn a_disconnect_during_startup_is_a_connection_error() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let b = InstallBoard::new(rt.clone(), None);
	let c = StrisoClient::new(b.clone(), rt.clone());
	m.block_on(async move {
		rt.timer(Duration::from_millis(10), move || b.lost.complete(UsbError::unplugged())).detach();
		assert_eq!(c.connect().await, Err(UsbError::unplugged()));
	});
}

#[test]
fn a_reported_lost_neighbour_is_named_and_a_refused_erase_is_uncertain() {
	let r = install_recovery(&ClientError::Refused("erase lost a neighbour: slot 5".into()), Some(4), None);
	assert!(r.contains("loss of slot 5") && !r.contains("keep their modules"));
	let r = install_recovery(&ClientError::Refused("erase failed".into()), Some(4), None);
	assert!(!r.contains("is gone"));
}

#[test]
fn open_cancels_a_throttled_edit_and_save_flushes_the_next_one_first() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let b = InstallBoard::new(rt.clone(), None);
	let c = StrisoClient::new(b.clone(), rt.clone());
	m.block_on(async move {
		c.connect().await.unwrap();
		c.set_param(Target::Voice, 0, 2.0);
		rt.sleep(Duration::from_millis(5)).await;
		c.set_param(Target::Voice, 0, 3.0);
		let reply = b.clone();
		rt.timer(Duration::from_millis(10), move || reply.say("O ok 33024 voice 1 exact\r\n")).detach();
		c.open_preset(33024).await.unwrap();
		rt.sleep(Duration::from_millis(30)).await;
		c.set_param(Target::Voice, 0, 4.0);
		let reply = b.clone();
		rt.timer(Duration::from_millis(10), move || reply.say("F ok 2\r\n")).detach();
		c.save_preset_as("new", "").await.unwrap();
		rt.sleep(Duration::from_millis(100)).await;
		let commands = b.writes.borrow().iter().map(|(_, w)| w[3]).collect::<Vec<_>>();
		assert_eq!(commands, b"QOQF");
	});
}
