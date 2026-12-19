//! striso_bench: the Striso's USB audio measured headlessly, one command, a JSON report.
//!
//!   striso_bench <command> [options]
//!
//! commands
//!   usb-in        the Striso's input, exclusive and shared: latency markers (Stcl1) from the bus
//!                 to the app's capture callback, N times (--n, default 50)
//!   out           the output alone, playing digital silence, exclusive and shared at 128, 256
//!                 and Auto frames: its latency by its own clock
//!   through       Through PC as the app runs it (Auto, the user's exclusive settings), output
//!                 gain 0 and the silence guard on, --seconds (default 25): end to end, dropouts
//!                 by side, where Auto settled, CPU of the audio threads
//!   soak          the same for --minutes (default 5), for dropouts
//!   targets       board ring targets (--targets 72,80,96) for --seconds each: board underruns
//!   stats         the board's StcU, the USB functions and their drivers, the MIDI port
//!   all           stats, usb-in, out, through, targets, soak (--minutes; 0 skips the soak)
//! options
//!   --out-seconds S  how long `out` keeps each configuration open (default 3; 1 with --sim)
//!   --excl-in on|off, --excl-out on|off, --period N|auto  override the user's Through PC settings
//!   --sim         no hardware: miniaudio's null backend and a simulated board (deterministic)
//!   --json FILE   also write the report there (it is always printed to stdout as the last line)
//!   --lib PATH    striso_audio library
//!   --keep-app    do not close a running Striso Live (it holds the board's console)
//!   --quiet       no progress on stderr
//! Exit code: 0 when every check passed, 1 when one failed, 2 when the bench could not run.
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::Local;
use serde_json::{Map, Value, json};
use striso_audio::{AudioBackend, AudioPrefs, BACKEND_NULL, BACKEND_SYSTEM, NativeAudioBackend, pick_input};
use striso_proto::rt::Rt;

use crate::bench::{BenchEnv, run_out, run_through, run_usb_in};
use crate::console::{BoardConsole, SimConsole, UsbConsole};
use crate::report::{SCHEMA_ID, TIME_FORMAT, checks_of, validate_report};
use crate::sim::sim_usb_in;
use crate::system::{audio_driver_of, console_driver_of, midi_inputs, striso_pnp};
use crate::timing::clock_offset;

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
	pub command: String,
	pub sim: bool,
	pub keep_app: bool,
	pub quiet: bool,
	pub json: Option<String>,
	pub lib: Option<String>,
	pub n: usize,
	pub seconds: f64,
	pub minutes: f64,
	pub out_seconds: Option<f64>,
	pub excl_in: Option<bool>,
	pub excl_out: Option<bool>,
	pub period: Option<i64>,
	pub targets: Vec<i64>,
}

impl Default for Options {
	fn default() -> Self {
		Self {
			command: String::new(),
			sim: false,
			keep_app: false,
			quiet: false,
			json: None,
			lib: None,
			n: 50,
			seconds: 25.0,
			minutes: 5.0,
			out_seconds: None,
			excl_in: None,
			excl_out: None,
			period: None,
			targets: vec![72, 80, 96],
		}
	}
}

pub const COMMANDS: [&str; 7] = ["usb-in", "out", "through", "soak", "targets", "stats", "all"];

pub fn parse_args(args: &[String]) -> Result<Options, String> {
	let mut o = Options::default();
	let mut i = 0;
	while i < args.len() {
		let a = args[i].as_str();
		let mut next = || {
			i += 1;
			args.get(i).cloned().ok_or_else(|| format!("{a} needs a value"))
		};
		let num = |s: String| s.parse::<f64>().map_err(|_| format!("{a}: not a number: {s}"));
		match a {
			"--sim" => o.sim = true,
			"--keep-app" => o.keep_app = true,
			"--quiet" => o.quiet = true,
			"--json" => o.json = Some(next()?),
			"--lib" => o.lib = Some(next()?),
			"--n" => o.n = num(next()?)? as usize,
			"--seconds" => o.seconds = num(next()?)?,
			"--out-seconds" => o.out_seconds = Some(num(next()?)?),
			"--excl-in" => o.excl_in = Some(next()? == "on"),
			"--excl-out" => o.excl_out = Some(next()? == "on"),
			"--period" => {
				let v = next()?;
				o.period = Some(if v == "auto" { 0 } else { num(v)? as i64 });
			}
			"--minutes" => o.minutes = num(next()?)?,
			"--targets" => {
				o.targets = next()?
					.split(',')
					.map(|t| t.trim().parse::<i64>().map_err(|_| format!("--targets: not a number: {t}")))
					.collect::<Result<_, _>>()?;
			}
			_ => {
				if a.starts_with("--") {
					return Err(format!("unknown option {a}"));
				}
				if !o.command.is_empty() {
					return Err(format!("one command at a time ({a})"));
				}
				o.command = a.to_string();
			}
		}
		i += 1;
	}
	if !COMMANDS.contains(&o.command.as_str()) {
		return Err(format!("command: {}", COMMANDS.join(" | ")));
	}
	Ok(o)
}

/// The repository root (crates/striso-bench/../..), for a development build of the library.
fn root() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub fn default_audio_lib() -> Option<String> {
	let r = root();
	let c = if cfg!(windows) {
		vec![r.join("build/striso_audio/Release/striso_audio.dll")]
	} else if cfg!(target_os = "macos") {
		vec![r.join("native/striso_audio/build/macos/libstriso_audio.dylib")]
	} else {
		vec![r.join("build/striso_audio/libstriso_audio.so")]
	};
	c.into_iter().find(|p| p.exists()).map(|p| p.to_string_lossy().into_owned())
}

/// The user's audio settings from Striso Live's settings.json, read only.
pub fn user_prefs() -> AudioPrefs {
	let env = |k: &str| std::env::var(k).unwrap_or_default();
	let home = std::env::var("STRISO_LIVE_HOME").ok().unwrap_or_else(|| {
		if cfg!(windows) {
			format!("{}\\Striso Live", env("APPDATA"))
		} else if cfg!(target_os = "macos") {
			format!("{}/Library/Application Support/Striso Live", env("HOME"))
		} else {
			format!("{}/.config/striso-live", env("HOME"))
		}
	});
	let j = std::fs::read_to_string(Path::new(&home).join("settings.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
	match j {
		Some(Value::Object(m)) => AudioPrefs::from_json(m.get("audio").unwrap_or(&Value::Null)),
		_ => AudioPrefs::default(),
	}
}

/// Striso Live holds the board's console: it is closed (the user asked not to be asked). Only
/// for runs on the hardware.
pub fn close_striso_live() -> bool {
	if !cfg!(windows) {
		return std::process::Command::new("pkill").args(["-x", "Striso Live"]).status().is_ok_and(|s| s.success());
	}
	let ok = std::process::Command::new("taskkill").args(["/IM", "StrisoLive.exe", "/F"]).status().is_ok_and(|s| s.success());
	if ok {
		std::thread::sleep(Duration::from_secs(2));
	}
	ok
}

fn hostname() -> String {
	std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default()
}

/// The bench: parses `args`, runs the command, prints the report (its last line on stdout) and
/// returns the exit code.
pub async fn run_cli(rt: Rt, args: Vec<String>) -> i32 {
	let o = match parse_args(&args) {
		Ok(o) => o,
		Err(e) => {
			eprintln!("striso_bench: {e}\n(see the header of crates/striso-bench/src/cli.rs)");
			return 2;
		}
	};
	let quiet = o.quiet;
	let log: Rc<dyn Fn(&str)> = Rc::new(move |s: &str| {
		if !quiet {
			eprintln!("{s}");
		}
	});
	let started = Local::now();
	let t0 = Instant::now();
	let mut notes: Vec<String> = Vec::new();
	let lib = o.lib.clone().or_else(default_audio_lib);
	let audio = match NativeAudioBackend::try_load(lib.as_deref(), if o.sim { BACKEND_NULL } else { BACKEND_SYSTEM }) {
		Ok(a) => Rc::new(a),
		Err(e) => {
			eprintln!(
				"striso_bench: {e}\nbuild it: cmake -S native/striso_audio -B build/striso_audio && cmake --build build/striso_audio --config Release"
			);
			return 2;
		}
	};
	// the null backend has no Striso: its input stands in
	let prefs = if o.sim {
		AudioPrefs { input: Some("NULL Capture Device".into()), exclusive: false, exclusive_output: false, ..AudioPrefs::default() }
	} else {
		user_prefs()
	};
	let mut prefs1 = prefs;
	if let Some(e) = o.excl_in {
		prefs1.exclusive = e;
	}
	if let Some(e) = o.excl_out {
		prefs1.exclusive_output = e;
	}
	if let Some(p) = o.period {
		prefs1.period = p;
	}
	let mut board: Option<Rc<dyn BoardConsole>> = None;
	let mut version = None;
	let needs_board = o.command != "out";
	if o.sim {
		let a = audio.clone();
		board = Some(Rc::new(SimConsole::new(Box::new(move || a.clock_us()))));
	} else if needs_board {
		if !o.keep_app && close_striso_live() {
			notes.push("closed Striso Live (it held the board's console)".into());
		}
		let a = audio.clone();
		let (off, unc) = clock_offset(|| striso_usb::now_micros() as i64, || a.clock_us(), 64);
		log(&format!("clock offset (audio - USB) {off} us +-{unc}"));
		board = UsbConsole::open(&rt, off, Duration::from_secs(45), Duration::from_secs(3), &*log)
			.await
			.map(|c| Rc::new(c) as Rc<dyn BoardConsole>);
		if board.is_none() {
			notes.push("no board console: the Striso is not connected, or another program holds it".into());
		}
	}
	if let Some(b) = &board {
		version = b.version().await;
	}
	let env = BenchEnv { audio: audio.clone(), board: board.clone(), sim: o.sim, prefs: prefs1.clone(), log: log.clone(), rt: rt.clone() };
	let overridden = o.excl_in.is_some() || o.excl_out.is_some() || o.period.is_some();
	let from = if o.sim {
		""
	} else if overridden {
		" (settings.json, overridden on the command line)"
	} else {
		" (settings.json)"
	};
	notes.push(format!(
		"Through PC settings: input {}, output {}, buffer {}{from}",
		if prefs1.exclusive { "exclusive" } else { "shared" },
		if prefs1.exclusive_output { "exclusive" } else { "shared" },
		if prefs1.is_auto() { "Auto".to_string() } else { prefs1.period.to_string() }
	));
	let mut results = Map::new();
	let mut touched_target = false;
	let cmd = o.command.as_str();
	let all = cmd == "all";

	// a step's result, or its error (noted)
	let mut put = |name: &str, r: Result<Value, String>, results: &mut Map<String, Value>| match r {
		Ok(v) => {
			results.insert(name.into(), v);
		}
		Err(e) => {
			log(&format!("{name}: {e}"));
			notes.push(format!("{name} failed: {e}"));
			results.insert(name.into(), json!({"error": e}));
		}
	};

	if cmd == "stats" || all {
		log("-- stats");
		let r = async {
			let s = match &board {
				Some(b) => b.usb_stats().await,
				None => None,
			};
			let pnp = striso_pnp();
			let midi = midi_inputs();
			if !audio.init() {
				return Err("the audio system did not start".to_string());
			}
			let g = audio.status().devices_gen;
			audio.request_devices();
			let t = Instant::now();
			while audio.status().devices_gen == g && t.elapsed() < Duration::from_secs(5) {
				rt.sleep(Duration::from_millis(20)).await;
			}
			let ins = audio.devices(true);
			let striso = pick_input(&ins, None).cloned();
			audio.shutdown();
			Ok(json!({
				"board": match &s {
					None => json!({"available": false}),
					Some(s) => json!({"lines": s.lines, "underruns": s.underruns, "host_skipped": s.host_skipped, "ring_target": s.ring_target, "streaming": s.streaming, "uac": s.uac}),
				},
				"firmware": version,
				"pnp": pnp,
				"audio_driver": if o.sim { Some("usbaudio2".to_string()) } else { audio_driver_of(&pnp) },
				"console_driver": if o.sim { Some("WINUSB".to_string()) } else { console_driver_of(&pnp) },
				"midi_inputs": midi,
				"midi_port": if o.sim { Some("Striso".to_string()) } else { midi.iter().find(|m| m.to_lowercase().contains("striso")).cloned() },
				"audio_input": if o.sim { Some("sim".to_string()) } else { striso.as_ref().map(|d| d.name.clone()) },
				"audio_input_by_usb_ids": striso.map(|d| d.is_striso),
			}))
		}
		.await;
		put("stats", r, &mut results);
	}
	if cmd == "usb-in" || all {
		for excl in [true, false] {
			if !excl && !cfg!(windows) && !o.sim {
				continue;
			}
			let name = format!("usb_in_{}", if excl { "exclusive" } else { "shared" });
			log(&format!("-- {name}"));
			let r = if o.sim { sim_usb_in(o.n, excl) } else { run_usb_in(&env, excl, o.n).await };
			put(&name, Ok(r), &mut results);
		}
	}
	if cmd == "out" || all {
		log("-- out");
		let r = run_out(&env, &[true, false], &[128, 256, 0], o.out_seconds.unwrap_or(if o.sim { 1.0 } else { 3.0 })).await;
		put("out", r, &mut results);
	}
	if cmd == "through" || all {
		log("-- through");
		let r = run_through(&env, o.seconds, 1.0, None, "through").await;
		put("through", r, &mut results);
	}
	if cmd == "targets" || all {
		touched_target = true;
		log("-- targets");
		let r = run_through(&env, if all { 20.0 } else { o.seconds }, 0.0, Some(&o.targets), "targets").await;
		put("targets", r, &mut results);
	}
	if (cmd == "soak" || all) && o.minutes > 0.0 {
		log("-- soak");
		let r = run_through(&env, o.minutes * 60.0, 10.0, None, "soak").await;
		put("soak", r, &mut results);
	}
	drop(put);
	if cmd == "through" || cmd == "soak" {
		touched_target = true;
	}
	if let Some(b) = &board {
		if touched_target || all {
			let t = b.set_target(96).await;
			notes.push(format!("board ring target left at {} frames (the default 96)", t.map_or("?".to_string(), |t| t.to_string())));
		}
		b.close().await;
	}
	let results = Value::Object(results);
	let checks = checks_of(&results, o.sim);
	let errors = results.as_object().is_some_and(|m| m.values().any(|v| v.get("error").is_some()));
	let mut report = json!({
		"schema": SCHEMA_ID,
		"command": cmd,
		"started": started.format(TIME_FORMAT).to_string(),
		"duration_s": t0.elapsed().as_millis() as f64 / 1000.0,
		"host": {
			"os": std::env::consts::OS,
			"arch": std::env::consts::ARCH,
			"runtime": format!("striso-bench {} (Rust)", env!("CARGO_PKG_VERSION")),
			"audio": audio.description(),
			"sim": o.sim,
			"hostname": hostname(),
		},
		"board": board.as_ref().map(|b| json!({"console": b.label(), "version": version})),
		"results": results,
		"checks": checks.iter().map(|c| c.to_json()).collect::<Vec<_>>(),
		"ok": checks.iter().all(|c| c.ok) && !errors,
		"notes": notes,
	});
	let problems = validate_report(&report);
	if !problems.is_empty() {
		if let Some(Value::Array(n)) = report.get_mut("notes") {
			n.push(json!(format!("report schema problems: {}", problems.join("; "))));
		}
		report["ok"] = json!(false);
	}
	if let Some(path) = &o.json {
		if let Some(d) = Path::new(path).parent() {
			let _ = std::fs::create_dir_all(d);
		}
		let _ = std::fs::write(path, serde_json::to_string_pretty(&report).unwrap_or_default());
	}
	for c in &checks {
		log(&format!("{}  {}: {} ({})", if c.ok { "ok  " } else { "FAIL" }, c.name, c.value, c.limit));
	}
	println!("{}", serde_json::to_string(&report).unwrap_or_default());
	if report["ok"] == json!(true) { 0 } else { 1 }
}
