//! The hardware suite (tools/hwtest.ps1, tools/hwtest.sh run it after the bench): ignored by
//! default (`cargo test -p striso-bench --test hardware -- --ignored`), and each test also skips
//! itself unless a Striso is on USB. Each test reads the bench's report: the one in
//! STRISO_BENCH_REPORT (the suite's own run), else it runs the bench command itself. They close a
//! running Striso Live (it holds the board's console). Nothing plays a sound.
use std::process::Command;
use std::sync::OnceLock;

use serde_json::Value;
use striso_bench::*;

fn present() -> bool {
	striso_usb::probe_blocking().is_ok_and(|p| p.present)
}

fn bench(command: &str, extra: &[&str]) -> Value {
	static SHARED: OnceLock<Value> = OnceLock::new();
	if let Ok(p) = std::env::var("STRISO_BENCH_REPORT")
		&& let Ok(t) = std::fs::read_to_string(&p)
	{
		return SHARED.get_or_init(|| serde_json::from_str(&t).expect("the report")).clone();
	}
	let out = Command::new(env!("CARGO_BIN_EXE_striso_bench")).arg(command).arg("--quiet").args(extra).output().expect("the bench");
	let text = String::from_utf8_lossy(&out.stdout);
	serde_json::from_str(text.trim().lines().last().unwrap_or("null")).expect("the report line")
}

#[test]
#[ignore = "needs the Striso on USB"]
fn stats_usbaudio2_bound_to_the_audio_function_the_midi_port_and_the_input_are_there() {
	if !present() {
		println!("skipped: no Striso on USB");
		return;
	}
	let r = bench("stats", &[]);
	assert!(validate_report(&r).is_empty());
	assert!(at(&r, "results.stats.audio_input").is_some_and(|v| !v.is_null()));
	if cfg!(windows) {
		assert_eq!(at(&r, "results.stats.audio_driver"), Some(&Value::from("usbaudio2")));
		assert!(at(&r, "results.stats.midi_port").is_some_and(|v| !v.is_null()));
	}
}

#[test]
#[ignore = "needs the Striso on USB"]
fn usb_in_median_latency_under_8_ms_exclusive_markers_found() {
	if !present() {
		println!("skipped: no Striso on USB");
		return;
	}
	let r = bench("usb-in", &["--n", "30"]);
	assert!(validate_report(&r).is_empty());
	let k = if at(&r, "results.usb_in_exclusive").is_some() { "usb_in_exclusive" } else { "usb_in_shared" };
	let med = at(&r, &format!("results.{k}.usb_in_ms.median")).and_then(Value::as_f64).expect("a median");
	assert!(med < 8.0);
	let found = at(&r, &format!("results.{k}.markers.found")).and_then(Value::as_f64).unwrap_or(0.0);
	let sent = at(&r, &format!("results.{k}.markers.sent")).and_then(Value::as_f64).unwrap_or(0.0);
	assert!(found >= sent * 0.9);
}

#[test]
#[ignore = "needs the Striso on USB"]
fn through_silent_output_no_board_underruns_over_the_run() {
	if !present() {
		println!("skipped: no Striso on USB");
		return;
	}
	let r = bench("through", &["--seconds", "30"]);
	assert!(validate_report(&r).is_empty());
	assert_eq!(at(&r, "results.through.silence_violations").and_then(Value::as_f64), Some(0.0));
	assert_eq!(at(&r, "results.through.gain").and_then(Value::as_f64), Some(0.0));
	assert_eq!(at(&r, "results.through.board_underruns").and_then(Value::as_f64), Some(0.0));
}
