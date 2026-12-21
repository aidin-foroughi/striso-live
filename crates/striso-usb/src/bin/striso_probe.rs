//! Headless check of the USB path (nusb), with no window:
//!   striso_probe probe               enumerate only
//!   striso_probe connect [seconds]   a read-only session
//! `connect` does what the app does when it connects (V, v, p, f, S), times each step, counts the
//! stream for a moment, then stops the stream and lets go of the board. It sends nothing that
//! changes sound, voice or settings. (It holds the Striso's console while it runs: close Striso
//! Live first, and never while someone plays the board through the app.)
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use striso_proto::client::StrisoClient;
use striso_proto::protocol::{Src, Target};
use striso_proto::rt::RealRuntime;
use striso_usb::UsbService;

fn main() {
	let args: Vec<String> = std::env::args().skip(1).collect();
	let mode = args.first().map(String::as_str).unwrap_or("probe").to_string();
	let seconds: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1.0);
	let total = Instant::now();
	let ms = move || format!("{:>7.1} ms", total.elapsed().as_secs_f64() * 1000.0);
	let real = RealRuntime::new();
	let rt = real.rt();
	let service = UsbService::new();
	let code = real.block_on(async {
		let p = match service.probe().await {
			Ok(p) => p,
			Err(e) => {
				println!("{}  {e}", ms());
				return 1;
			}
		};
		println!(
			"{}  enumerated in {:.1} ms: {}",
			ms(),
			p.took.as_secs_f64() * 1000.0,
			if p.present { format!("Striso at {}", p.where_) } else { "no Striso".into() }
		);
		if mode != "connect" || !p.present {
			return 0;
		}
		let t = Rc::new(service.transport());
		let c = StrisoClient::new(t.clone(), rt.clone());
		let m2 = ms;
		c.set_trace(Some(Rc::new(move |s: &str| println!("{}  {s}", m2()))));
		let t0 = Instant::now();
		let since = move || t0.elapsed().as_millis();
		if let Err(e) = c.connect().await {
			println!("{}  open failed ({:?}): {}", ms(), e.code, e.message);
			return 2;
		}
		println!("{}  claimed interface 2 (open {:.1} ms on its thread), +{} ms", ms(), t.open_took().as_secs_f64() * 1000.0, since());
		let (keys, motion, other) = (Rc::new(Cell::new(0u64)), Rc::new(Cell::new(0u64)), Rc::new(Cell::new(0u64)));
		let (k, m, o) = (keys.clone(), motion.clone(), other.clone());
		c.set_on_stream(Some(Rc::new(move |src, _id, _v: &[i32], _n| {
			let n = if src == Src::Dis {
				&k
			} else if src == Src::Accel {
				&m
			} else {
				&o
			};
			n.set(n.get() + 1);
		})));
		let v = c.get_version().await.ok();
		println!("{}  version {}, +{} ms", ms(), v.map_or("(no reply)".into(), |v| v.fw), since());
		let voices = c.list_voices().await.unwrap_or_default();
		let current: Vec<_> = voices.iter().filter(|x| x.current).map(|x| x.name.clone()).collect();
		println!("{}  {} voices, current {}, +{} ms", ms(), voices.len(), current.join(""), since());
		c.start_stream(); // (the write goes out at once)
		println!("{}  LIVE (stream on) at +{} ms after connect", ms(), since());
		let p0 = c.get_params(Target::Voice).await.ok();
		let p1 = c.get_params(Target::Fx).await.ok();
		println!("{}  params: {} voice, {} fx, +{} ms", ms(), p0.map_or(0, |p| p.params.len()), p1.map_or(0, |p| p.params.len()), since());
		rt.sleep(Duration::from_secs_f64(seconds)).await;
		let d = c.diagnostics();
		println!(
			"{}  in {seconds}s: {} key, {} motion, {} other messages; {} bytes, {} truncated",
			ms(),
			keys.get(),
			motion.get(),
			other.get(),
			d.rx_bytes,
			d.parser.truncated
		);
		c.disconnect().await;
		println!("{}  released", ms());
		0
	});
	service.dispose();
	println!("{}  done", ms());
	std::process::exit(code);
}
