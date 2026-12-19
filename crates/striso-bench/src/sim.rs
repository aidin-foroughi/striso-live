//! The usb-in measurement without hardware: a fixed model of the board and the input device makes
//! the timing marks and the input audio (a synth-like signal with the marker written in, as the
//! firmware does), and the same detection and summary code as on hardware turns them into the
//! report. Deterministic: the numbers are the model's, so CI can check the whole chain.
//!
//! Model: 48 kHz; the input device delivers buffers of `buffer` frames, each stamped with the time
//! its first frame was captured and handed over `handover_us` after its last frame; the driver
//! stamps a frame `driver_us` after it was on the bus; the console's transit is 300 us each way
//! (the board holds an echo 1450 us); the board's command-to-bus time steps through 1.2..2.2 ms.
use std::f64::consts::PI;

use serde_json::{Map, Value, json};
use striso_audio::{MarkKind, ProbeMark};

use crate::bench::{UsbInTrial, usb_in_summary};
use crate::console::{Exchange, MarkerReply};
use crate::marker::{Find, MARK_AMP, channel_of, find_marker, write_marker};
use crate::timing::CaptureTimeline;

pub fn sim_usb_in(n: usize, exclusive: bool) -> Value {
	const RATE: f64 = 48000.0;
	let buffer: i64 = if exclusive { 144 } else { 480 };
	let handover_us: f64 = if exclusive { 400.0 } else { 1500.0 };
	const DRIVER_US: f64 = 1000.0;
	const T0: f64 = 0.0;
	const TOTAL: usize = 48000 * 6;
	let mut x = vec![0f32; TOTAL * 2];
	let mut seed: i64 = 1;
	let mut rnd = || {
		seed = (seed * 1103515245 + 12345) & 0x7fffffff;
		seed as f64 / 0x7fffffff as f64 - 0.5
	};
	for i in 0..TOTAL {
		let s = 0.3 * (2.0 * PI * 220.0 * i as f64 / RATE).sin() + 0.05 * rnd();
		x[2 * i] = s as f32;
		x[2 * i + 1] = (s * 0.8) as f32;
	}
	let dev_us = |frame: f64| T0 + frame / RATE * 1e6;
	const OWD_US: f64 = 300.0;
	let mut exchanges = Vec::new();
	for i in 0..n as i64 {
		let sent = 200000 + i * 90000;
		let bus_us = 1200 + (i * 137) % 1000;
		let bus = sent as f64 + OWD_US + bus_us as f64;
		let frame = ((bus + DRIVER_US - T0) * RATE / 1e6).ceil() as usize;
		write_marker(&mut x, frame, 1, MARK_AMP);
		let r = MarkerReply {
			seq: i + 1,
			status: "sent".into(),
			frame: Some(i),
			index: Some(0),
			level: Some(96 + (i * 5) % 30),
			target: Some(96),
			bus_us: Some(bus_us),
			rx_frame: Some(0),
			frames: Some(32),
			bits: Some(24),
		};
		exchanges.push(Exchange::new(Some(r), sent, sent + 150, sent + 3800));
	}
	let mut cap = CaptureTimeline::new(RATE);
	let mut marks = Vec::new();
	let mut f: i64 = 0;
	while f + buffer <= TOTAL as i64 {
		let handed = (dev_us((f + buffer) as f64) + handover_us).round() as i64;
		marks.push(ProbeMark {
			kind: MarkKind::CAP_PACKET,
			n: buffer,
			session: 1,
			flags: 0,
			frame: f,
			t_us: handed,
			dev_pos: f,
			dev_us: dev_us(f as f64).round() as i64,
			busy_us: 0,
		});
		marks.push(ProbeMark {
			kind: MarkKind::CAP_CALLBACK,
			n: buffer,
			session: 1,
			flags: 0,
			frame: f,
			t_us: handed + 20,
			dev_pos: 0,
			dev_us: 0,
			busy_us: 15,
		});
		f += buffer;
	}
	cap.add(&marks);
	let r = channel_of(&x, 1);
	let mut trials = Vec::new();
	for e in exchanges {
		let from = cap.frame_at(e.sent_us).expect("a callback after the marker") as usize;
		let h = find_marker(&r, Find { from, to: Some(from + 12000), ..Find::default() });
		let f = h.map(|h| h.at);
		trials.push(UsbInTrial {
			sent_us: e.sent_us,
			written_us: e.written_us,
			reply_us: e.reply_us,
			reply: e.reply.expect("a reply"),
			frame: f,
			score: h.map(|h| h.score),
			cb_us: f.and_then(|f| cap.callback_us(f)).map(|v| v as f64),
			dev_us: f.and_then(|f| cap.device_us(f)),
			owd_us: OWD_US,
		});
	}
	let rtt = vec![3.2; 20];
	let transit = vec![2.0 * OWD_US / 1000.0; 20];
	let mut m = Map::new();
	m.insert("mode".into(), json!(if exclusive { "exclusive" } else { "shared" }));
	m.insert("simulated".into(), json!(true));
	m.insert("capture".into(), json!({"exclusive": exclusive, "buffer_frames": buffer, "rate": RATE.round() as i64}));
	if let Value::Object(s) = usb_in_summary(&trials, &rtt, &transit, OWD_US) {
		m.extend(s);
	}
	Value::Object(m)
}
