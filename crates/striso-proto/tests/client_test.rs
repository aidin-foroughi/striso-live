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
use striso_proto::*;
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
	encode_message_i(Src::ACCEL, 8, &[12 + k % 5, -30, 1021, 1024, 40 - k % 80, 3, -2])
}

fn key(id: i32, p: i32) -> Vec<u8> {
	encode_message_i(Src::DIS, id, &[p, 120, -400, 900])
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
	fn write(&self, b: Vec<u8>) -> LocalBoxFuture<'static, Result<(), UsbError>> {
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
			b'v' => reply("* 0 va:classic\r\n  1 va:pad\r\n"),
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

async fn connect_like_the_app(rt: &Rt, board: Rc<dyn Transport>, layout: KeyLayout) -> (Rc<StrisoClient>, Rc<RefCell<LiveState>>) {
	let c = StrisoClient::new(board, rt.clone());
	let live = Rc::new(RefCell::new(LiveState::new(Some(layout))));
	let (l, r) = (live.clone(), rt.clone());
	c.set_on_stream(Some(Rc::new(move |src, id, v: &[i32], n| l.borrow_mut().apply(src, id, v, n, r.now_ms() as f64 + 1.0))));
	c.connect().await.expect("connected");
	c.get_version().await;
	c.list_voices().await;
	c.get_params(0).await;
	c.get_params(1).await;
	c.start_stream();
	(c, live)
}

fn frame(live: &mut LiveState, id: i32, pres: i32, vpres: i32, x: i32, y: i32, t: f64) {
	live.apply(Src::DIS, id, &[pres, vpres, x, y], 4, t);
}

/// Calls `get_load` every `every`, as the app's load poll does.
fn poll_load(rt: &Rt, c: &Rc<StrisoClient>, every: u64) -> Task<()> {
	let (c, r) = (c.clone(), rt.clone());
	rt.periodic(Duration::from_millis(every), move || {
		let c = c.clone();
		r.spawn(async move {
			c.get_load().await;
		})
		.detach();
	})
}

// without a board ---------------------------------------------------------------------------------

#[test]
fn without_a_board_module_lines_the_slot_list_install_and_erase_replies_crc32() {
	assert!(parse_module_slots(&["slot 2 empty"]).is_none(), "cut off");
	let l = parse_module_slots(&[
		"slot 2 partial",
		"slot 3 accordion 0.1.0 2 61440 ok",
		"slot 4 bowed 1.2 1 50000 disabled: abi 1, firmware has 2",
		"slot 5 - - - - disabled: header crc",
		"slot end",
	])
	.unwrap();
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

#[test]
fn without_a_board_a_firmware_without_engine_slots_the_stock_one_does_not_answer_stco() {
	let m = ManualRuntime::new();
	let c = StrisoClient::new(Rc::new(SilentTransport::default()), m.rt());
	m.run(async move {
		c.connect().await.unwrap();
		assert!(c.list_module_slots_within(Duration::from_millis(150)).await.is_none());
		c.disconnect().await;
	});
}

#[test]
fn without_a_board_unplug_is_reported_and_pending_commands_resolve() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let t = Rc::new(SilentTransport::default());
	let c = StrisoClient::new(t.clone(), rt.clone());
	m.run(async move {
		c.connect().await.unwrap();
		let reason: Rc<RefCell<Option<UsbError>>> = Rc::default();
		let r2 = reason.clone();
		c.closed.listen(move |e| *r2.borrow_mut() = e.clone()).detach();
		let c2 = c.clone();
		let pending = rt.spawn(async move { c2.get_params(0).await });
		rt.sleep(Duration::from_millis(1)).await;
		t.unplug();
		let r = pending.await;
		assert!(r.is_none_or(|r| !r.complete));
		rt.sleep(Duration::from_millis(1)).await;
		assert_eq!(reason.borrow().as_ref().map(|e| e.code), Some(UsbErrorCode::Unplugged));
		assert!(!c.is_open());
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
				if src == Src::ACCEL && n == 7 {
					assert_eq!(v[2], 1021);
					c2.set((mo + 1, ke));
				} else if src == Src::DIS && n == 4 && id == d {
					assert_eq!(v[3], 900);
					c2.set((mo, ke + 1));
				} else {
					panic!("unexpected message {src} {id} {n}");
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
fn board_byte_pattern_the_app_connect_sequence_gets_the_stream_through_to_the_live_state() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let layout = fixture_key_layout();
	let board = ScriptedBoard::new(rt.clone(), d_key(&layout), false);
	m.run(async move {
		let (c, live) = connect_like_the_app(&rt, board, layout).await;
		let poll = poll_load(&rt, &c, 200);
		rt.sleep(Duration::from_millis(800)).await;
		drop(poll);
		{
			let live = live.borrow();
			assert!(live.messages > 40);
			assert!(live.motion.t > 0.0);
			assert!((live.motion.az - 1021.0 / 1024.0).abs() < 1e-9);
			assert_eq!(live.active_count(), 1);
		}
		assert_eq!(c.diagnostics().parser.truncated, 0);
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
	m.run(async move {
		let (c, live) = connect_like_the_app(&rt, b2, layout).await;
		let events: Rc<RefCell<Vec<i64>>> = Rc::default();
		let e2 = events.clone();
		c.restreams.listen(move |q| e2.borrow_mut().push(*q)).detach();
		let poll = poll_load(&rt, &c, 500);
		rt.sleep(Duration::from_millis(4800)).await;
		drop(poll);
		assert_eq!(board.s_count.get(), 2, "S sent a second time");
		assert_eq!(events.borrow().len(), 1);
		assert!(live.borrow().messages > 20);
		assert_eq!(c.diagnostics().restarts, 1);
		c.disconnect().await;
		assert_eq!(Cmd::stream_on(), vec![0x53, 0x74, 0x63, 0x53]);
	});
}

// live state --------------------------------------------------------------------------------------

#[test]
fn live_state_idle_frames_with_pressure_noise_never_light_a_key_or_throw_a_ring() {
	let layout = fixture_key_layout();
	let ids = layout.key_ids.clone();
	let mut live = LiveState::new(Some(layout));
	let mut s: i64 = 3;
	let mut r = || {
		s = (s * 16807) % 2147483647;
		s as f64 / 2147483647.0
	};
	for k in 0..5000 {
		let id = ids[(r() * ids.len() as f64).floor() as usize];
		let pres = if r() < 0.3 { (r() * 31.0).floor() as i32 } else { 0 };
		let (vp, x, y) =
			(((r() - 0.5) * 400.0).floor() as i32, ((r() - 0.5) * 4000.0).floor() as i32, ((r() - 0.5) * 4000.0).floor() as i32);
		frame(&mut live, id, pres, vp, x, y, k as f64 * 2.0);
	}
	assert_eq!(live.active_count(), 0);
	assert!(live.pres.iter().all(|&p| p == 0.0));
	assert!(live.x.iter().all(|&p| p == 0.0) && live.y.iter().all(|&p| p == 0.0));
	assert!(live.strike_t.iter().all(|&t| t < 0.0));
	assert!(live.release_t.iter().all(|&t| t < 0.0));
	assert_eq!(live.messages, 5000);
}

#[test]
fn live_state_a_press_turns_on_above_the_threshold_holds_through_small_dips_and_releases_at_zero() {
	let layout = fixture_key_layout();
	let d = d_key(&layout);
	let mut live = LiveState::new(Some(layout));
	let on = (ON_LEVEL * 8191.0).ceil() as i32;
	frame(&mut live, d, on + 200, 3000, 100, -200, 10.0);
	assert_eq!(live.active_count(), 1);
	assert_eq!(live.strike_t[d as usize], 10.0);
	frame(&mut live, d, 20, 0, 0, 0, 20.0);
	assert_eq!(live.down[d as usize], 1);
	assert_eq!(live.strike_t[d as usize], 10.0, "no second strike");
	frame(&mut live, d, 0, -800, 0, 0, 30.0);
	assert_eq!(live.down[d as usize], 0);
	assert_eq!(live.release_t[d as usize], 30.0);
	frame(&mut live, d, 3, 0, 0, 0, 40.0);
	assert_eq!(live.down[d as usize], 0);
}

#[test]
fn live_state_motion_frames_as_the_lsm6dsl_path_sends_them_1024_per_g_8192_is_500_dps() {
	let (ax, ay, az, gx, gy, gz) = (1638i32, -3277i32, 16384i32, 6554i32, 0i32, -32768i32);
	let sh = |v: i32| v >> 2;
	let abs_g = (((ax * ax + ay * ay + az * az) as f64).sqrt()) / 16384.0;
	let vals = [sh(ax / 4), sh(ay / 4), sh(az / 4), sh((abs_g * 32768.0 / 8.0).trunc() as i32), sh(gx), sh(gy), sh(gz)];
	let live = Rc::new(RefCell::new(LiveState::new(Some(fixture_key_layout()))));
	let bytes = encode_message_i(0x13, 8, &vals);
	assert_eq!((bytes[0] >> 3) & 0x0f, Src::ACCEL as u8);
	let l = live.clone();
	StreamParser::new(Box::new(move |src, id, v, n| l.borrow_mut().apply(src, id, v, n, 5.0)), Box::new(|_| {})).push(&bytes);
	let m = live.borrow().motion;
	assert!((m.az - 1.0).abs() < 0.002);
	assert!((m.ax - 0.1).abs() < 0.002);
	assert!((m.ay + 0.2).abs() < 0.002);
	assert!((m.abs - abs_g).abs() < 0.002);
	assert!((m.gx * 500.0 - 100.0).abs() < 0.2);
	assert_eq!(m.gz, -1.0);
	assert_eq!(ACC_PER_G, 1024);
	assert_eq!(GYRO_FULL, 8192);
}

#[test]
fn live_state_transposition_as_the_board_reports_it_no_guess_from_the_octave_buttons() {
	let mut live = LiveState::new(Some(fixture_key_layout()));
	let ctl = |live: &mut LiveState, id: i32, v: i32| live.apply(Src::CONTROL, id, &[v], 1, 1.0);
	ctl(&mut live, Idc::OCT_UP, 1);
	ctl(&mut live, Idc::OCT_UP, 0);
	assert_eq!(live.transpose, 0, "the buttons alone say nothing: the board reports it");
	live.set_transpose(12);
	assert_eq!((live.transpose, live.transpose_fifths), (12, 0));
	live.set_transpose(1);
	assert_eq!(live.transpose_fifths, -5); // D -> Eb
	live.set_transpose(2);
	assert_eq!(live.transpose_fifths, 2); // D -> E
	live.set_transpose(-1);
	assert_eq!(live.transpose_fifths, 5); // D -> C#
}
