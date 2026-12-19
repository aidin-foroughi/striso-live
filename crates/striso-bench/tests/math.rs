//! The measurement math: statistics, clock alignment, the timelines built from the audio
//! library's marks, the usb-in summary (the simulated board, deterministic) and the report schema.
use serde_json::{Value, json};
use striso_audio::{MarkKind, ProbeMark};
use striso_bench::*;

fn m(kind: i64, frame: i64, n: i64, t_us: i64) -> ProbeMark {
	ProbeMark { kind, n, session: 1, flags: 0, frame, t_us, dev_pos: 0, dev_us: 0, busy_us: 0 }
}

fn close(a: f64, b: f64, e: f64) -> bool {
	(a - b).abs() <= e
}

#[test]
fn stats_min_median_p95_nearest_rank_max_mean() {
	let s = Stats::of([5.0, 1.0, 4.0, 2.0, 3.0]).unwrap();
	assert_eq!((s.n, s.min, s.median, s.p95, s.max, s.mean), (5, 1.0, 3.0, 5.0, 5.0, 3.0));
	let e = Stats::of((1..=100).map(f64::from)).unwrap();
	assert_eq!((e.median, e.p95), (50.5, 95.0));
	assert!(Stats::of([]).is_none());
	assert_eq!(Stats::of([f64::NAN, 2.0]).unwrap().n, 1);
}

#[test]
fn clock_alignment_the_offset_between_two_clocks_from_the_narrowest_bracket() {
	let t = std::cell::Cell::new(1000i64);
	let mut jitter = 0;
	let a = || {
		let add = 3 + if jitter % 5 == 0 { 40 } else { 0 };
		jitter += 1;
		t.set(t.get() + add);
		t.get()
	};
	let b = || t.get() + 250000;
	let (off, unc) = clock_offset(a, b, 64);
	assert!((250000 - 2..=250000 + 2).contains(&off), "{off}");
	assert!(unc <= 4);
}

fn capture() -> CaptureTimeline {
	let mut c = CaptureTimeline::new(48000.0);
	let marks = [
		ProbeMark { dev_pos: 0, dev_us: 0, ..m(MarkKind::CAP_PACKET, 0, 144, 3500) },
		m(MarkKind::CAP_CALLBACK, 0, 144, 3520),
		ProbeMark { dev_pos: 144, dev_us: 3000, ..m(MarkKind::CAP_PACKET, 144, 144, 6500) },
		m(MarkKind::CAP_CALLBACK, 144, 144, 6520),
		ProbeMark { dev_pos: 288, dev_us: 6000, flags: 1, ..m(MarkKind::CAP_PACKET, 288, 144, 9500) },
		m(MarkKind::CAP_CALLBACK, 288, 144, 9520),
	];
	c.add(&marks);
	c
}

#[test]
fn capture_timeline_device_time_of_a_frame_its_buffers_time_plus_the_frames_before_it() {
	let c = capture();
	assert_eq!(c.device_us(144.0), Some(3000.0));
	assert!(close(c.device_us(144.0 + 48.0).unwrap(), 4000.0, 1e-9));
	assert_eq!(c.device_us(10.0), None); // the device gave no time
	assert_eq!(c.device_us(5000.0), None);
}

#[test]
fn capture_timeline_the_callback_that_carried_a_frame_and_where_to_search_from() {
	let c = capture();
	assert_eq!(c.callback_us(150.5), Some(6520));
	assert_eq!(c.packet_us(300.0), Some(9500));
	assert_eq!(c.frame_at(6000), Some(144));
	assert_eq!(c.frame_at(99999), None);
	assert_eq!(c.discontinuities(), 1);
}

#[test]
fn capture_timeline_a_new_session_restarts_the_frames() {
	let mut d = CaptureTimeline::new(48000.0);
	d.add(&[m(MarkKind::CAP_CALLBACK, 0, 144, 100)]);
	d.add(&[ProbeMark { session: 2, ..m(MarkKind::CAP_CALLBACK, 0, 144, 900) }, m(MarkKind::CAP_CALLBACK, 144, 144, 50)]);
	assert_eq!(d.callbacks.len(), 1);
	assert_eq!(d.callback_us(10.0), Some(900));
}

#[test]
fn play_timeline_first_frame_latency_from_the_output_clock_written_ahead_of_what_plays() {
	// at 10000 us frame 960 plays; the callback at 10500 writes from frame 1200
	let mk = ProbeMark { dev_pos: 960, dev_us: 10000, ..m(MarkKind::PLAY_CALLBACK, 1200, 144, 10500) };
	// playing at the callback: 960 + 0.5 ms * 48 = 984; 1200 - 984 = 216 frames = 4.5 ms
	assert!(close(PlayTimeline::first_frame_latency_ms(&mk, 48000.0).unwrap(), 4.5, 1e-9));
	let mut p = PlayTimeline::new(48000.0);
	p.add(&[mk]);
	assert!(close(p.play_us(1200.0).unwrap(), 10000.0 + 240.0 / 48.0 * 1000.0, 1e-6));
	let l = p.first_frame_latencies();
	assert_eq!(l.len(), 1);
	assert!(close(l[0], 4.5, 1e-9));
}

#[test]
fn play_timeline_macos_the_mark_carries_the_buffers_own_presentation_time() {
	let mk = ProbeMark { dev_pos: 4800, dev_us: 31000, ..m(MarkKind::PLAY_CALLBACK, 4800, 512, 20000) };
	assert!(close(PlayTimeline::first_frame_latency_ms(&mk, 48000.0).unwrap(), 11.0, 1e-9));
}

#[test]
fn play_timeline_no_clock_no_number() {
	assert_eq!(PlayTimeline::first_frame_latency_ms(&m(MarkKind::PLAY_CALLBACK, 0, 128, 5), 48000.0), None);
	let mut p = PlayTimeline::new(48000.0);
	p.add(&[m(MarkKind::PLAY_CALLBACK, 0, 128, 5)]);
	assert_eq!(p.play_us(10.0), None);
}

#[test]
fn usb_in_the_board_part_as_the_app_reckons_it() {
	assert!(close(board_part_ms(96.0), 72.0 / 48.0 + 1.23, 1e-9));
	assert!(close(board_part_ms(10.0), 1.23, 1e-9));
}

fn num(v: &Value, p: &str) -> f64 {
	at(v, p).and_then(Value::as_f64).unwrap_or_else(|| panic!("{p} in {v}"))
}

#[test]
fn usb_in_simulated_board_exclusive_deterministic_numbers_through_the_real_detection() {
	let r = sim_usb_in(30, true);
	assert_eq!(at(&r, "markers.found"), Some(&json!(30)));
	// bus + 1 ms driver -> the frame's buffer ends <= 3 ms later, + 0.4 ms handover + 20 us
	assert!(num(&r, "usb_in_ms.min") > 1.4);
	assert!(num(&r, "usb_in_ms.max") < 4.5);
	assert_eq!(sim_usb_in(30, true), r, "deterministic");
	assert!(close(num(&r, "bus_to_device_timestamp_ms.median"), 1.0, 0.03));
}

#[test]
fn usb_in_simulated_board_shared_10_ms_buffers() {
	let r = sim_usb_in(20, false);
	assert!(num(&r, "usb_in_ms.median") > num(&sim_usb_in(20, true), "usb_in_ms.median"));
}

fn good() -> Value {
	let res = json!({"usb_in_exclusive": sim_usb_in(10, true)});
	json!({
		"schema": SCHEMA_ID,
		"command": "usb-in",
		"started": "2026-10-24T00:00:00.000",
		"duration_s": 12.5,
		"host": {"os": "windows", "sim": true},
		"board": {"console": "simulated board", "version": "sim"},
		"results": res.clone(),
		"checks": checks_of(&res, false).iter().map(|c| c.to_json()).collect::<Vec<_>>(),
		"ok": true,
		"notes": [],
	})
}

#[test]
fn report_a_report_of_the_simulated_run_is_valid() {
	assert!(validate_report(&good()).is_empty(), "{:?}", validate_report(&good()));
}

#[test]
fn report_problems_are_named() {
	assert_eq!(validate_report(&json!(42)), ["not an object"]);
	let mut g = good();
	g["schema"] = json!("x");
	assert!(validate_report(&g).contains(&format!("\"schema\" is not {SCHEMA_ID}")));
	let mut g = good();
	g.as_object_mut().unwrap().remove("checks");
	assert!(validate_report(&g).contains(&"missing \"checks\"".to_string()));
	let mut g = good();
	g["results"] = json!({"x": {"lat": {"n": 1, "min": 5, "median": 3, "p95": 3, "max": 4, "mean": 3}}});
	assert!(validate_report(&g).contains(&"results.x.lat: min <= median <= max fails".to_string()));
}

#[test]
fn report_checks_the_bounds_the_hardware_suite_asserts() {
	let c = checks_of(
		&json!({
			"usb_in_exclusive": {"usb_in_ms": {"median": 9.0}, "markers": {"found": 50, "sent": 50}},
			"through": {"board_underruns": 1, "board_polls": 10, "silence_violations": 0},
			"stats": {"audio_driver": "usbaudio", "midi_port": null, "audio_input": "Line (Striso Synth)"},
		}),
		false,
	);
	let s = |n: &str| c.iter().find(|x| x.name == n).unwrap_or_else(|| panic!("{n}")).ok;
	assert!(!s("usb_in_exclusive: median latency"));
	assert!(s("usb_in_exclusive: markers found"));
	assert!(!s("through: board underruns"));
	assert!(s("through: output stayed silent"));
	assert!(!s("stats: audio driver"));
	assert!(!s("stats: MIDI port present"));
	assert!(s("stats: audio input present"));
}

#[test]
fn report_at_a_value_by_its_path() {
	assert_eq!(at(&json!({"a": {"b": [1, 2, 3]}}), "a.b.2"), Some(&json!(3)));
	assert_eq!(at(&json!({"a": 1}), "a.b"), None);
}

#[test]
fn cli_the_options() {
	let a = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
	let o = cli::parse_args(&a("all --sim --n 20 --seconds 3 --minutes 0.05 --out-seconds 0.5 --json r.json")).unwrap();
	assert_eq!(
		(o.command.as_str(), o.sim, o.n, o.seconds, o.minutes, o.out_seconds, o.json.as_deref()),
		("all", true, 20, 3.0, 0.05, Some(0.5), Some("r.json"))
	);
	assert_eq!(cli::parse_args(&a("through --period auto --targets 72,96")).unwrap().period, Some(0));
	assert!(cli::parse_args(&a("nothing")).is_err());
	assert!(cli::parse_args(&a("out --bogus")).is_err());
	assert!(cli::parse_args(&a("out stats")).is_err());
}
