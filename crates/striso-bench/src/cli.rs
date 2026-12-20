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
use striso_proto::app_home::{SETTINGS_FILE, app_support_dir};
use striso_proto::rt::Rt;

use crate::bench::{BenchEnv, run_out, run_through, run_usb_in};
use crate::console::{BoardConsole, SimConsole, UsbConsole};
use crate::report::{Check, SCHEMA_ID, TIME_FORMAT, checks_of, validate_report};
use crate::sim::sim_usb_in;
use crate::system::{audio_driver_of, console_driver_of, midi_inputs, striso_pnp};
use crate::timing::clock_offset;

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
	pub command: Command,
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
			command: Command::All,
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

/// A measurement, in the order `all` runs them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
	Stats,
	UsbIn,
	Out,
	Through,
	Targets,
	Soak,
}

impl Step {
	pub const ALL: [Step; 6] = [Step::Stats, Step::UsbIn, Step::Out, Step::Through, Step::Targets, Step::Soak];

	pub fn name(self) -> &'static str {
		match self {
			Step::Stats => "stats",
			Step::UsbIn => "usb-in",
			Step::Out => "out",
			Step::Through => "through",
			Step::Targets => "targets",
			Step::Soak => "soak",
		}
	}

	/// It plays through the board's ring (and may leave its target changed).
	fn sets_board_target(self) -> bool {
		matches!(self, Step::Through | Step::Targets | Step::Soak)
	}
}

/// The command: one step, or all of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
	One(Step),
	All,
}

impl Command {
	pub fn parse(s: &str) -> Option<Command> {
		if s == "all" {
			return Some(Command::All);
		}
		Step::ALL.into_iter().find(|t| t.name() == s).map(Command::One)
	}

	pub fn name(self) -> &'static str {
		match self {
			Command::One(s) => s.name(),
			Command::All => "all",
		}
	}

	pub fn steps(self) -> Vec<Step> {
		match self {
			Command::One(s) => vec![s],
			Command::All => Step::ALL.to_vec(),
		}
	}
}

pub fn parse_args(args: &[String]) -> Result<Options, String> {
	let mut o = Options::default();
	let mut command = None;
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
			_ if a.starts_with("--") => return Err(format!("unknown option {a}")),
			_ if command.is_some() => return Err(format!("one command at a time ({a})")),
			_ => command = Some(Command::parse(a).ok_or_else(commands_help)?),
		}
		i += 1;
	}
	o.command = command.ok_or_else(commands_help)?;
	Ok(o)
}

fn commands_help() -> String {
	let names: Vec<&str> = Step::ALL.iter().map(|s| s.name()).chain(["all"]).collect();
	format!("command: {}", names.join(" | "))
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

/// The user's audio settings from Striso Live's settings file, read only.
pub fn user_prefs() -> AudioPrefs {
	let path = app_support_dir().join(SETTINGS_FILE);
	let j = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
	match j {
		Some(Value::Object(m)) => AudioPrefs::from_json(m.get(AudioPrefs::STORE_KEY).unwrap_or(&Value::Null)),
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

/// The Through PC settings the bench plays with: the user's (the null backend's input for --sim),
/// with the command line's overrides.
fn through_prefs(o: &Options) -> AudioPrefs {
	let mut p = if o.sim {
		// the null backend has no Striso: its input stands in
		AudioPrefs { input: Some("NULL Capture Device".into()), exclusive: false, exclusive_output: false, ..AudioPrefs::default() }
	} else {
		user_prefs()
	};
	if let Some(e) = o.excl_in {
		p.exclusive = e;
	}
	if let Some(e) = o.excl_out {
		p.exclusive_output = e;
	}
	if let Some(period) = o.period {
		p.period = period;
	}
	p
}

fn prefs_note(o: &Options, p: &AudioPrefs) -> String {
	let overridden = o.excl_in.is_some() || o.excl_out.is_some() || o.period.is_some();
	let from = if o.sim {
		""
	} else if overridden {
		" (settings.json, overridden on the command line)"
	} else {
		" (settings.json)"
	};
	format!(
		"Through PC settings: input {}, output {}, buffer {}{from}",
		if p.exclusive { "exclusive" } else { "shared" },
		if p.exclusive_output { "exclusive" } else { "shared" },
		if p.is_auto() { "Auto".to_string() } else { p.period.to_string() }
	)
}

/// The board's console: the simulated one for --sim; else the Striso's (Striso Live closed first,
/// unless --keep-app), when the command needs it.
async fn open_board(
	rt: &Rt,
	o: &Options,
	audio: &Rc<NativeAudioBackend>,
	log: &dyn Fn(&str),
	notes: &mut Vec<String>,
) -> Option<Rc<dyn BoardConsole>> {
	if o.sim {
		let a = audio.clone();
		return Some(Rc::new(SimConsole::new(Box::new(move || a.clock_us()))));
	}
	if o.command == Command::One(Step::Out) {
		return None;
	}
	if !o.keep_app && close_striso_live() {
		notes.push("closed Striso Live (it held the board's console)".into());
	}
	let a = audio.clone();
	let (off, unc) = clock_offset(|| striso_usb::now_micros() as i64, || a.clock_us(), 64);
	log(&format!("clock offset (audio - USB) {off} us +-{unc}"));
	let board =
		UsbConsole::open(rt, off, Duration::from_secs(45), Duration::from_secs(3), log).await.map(|c| Rc::new(c) as Rc<dyn BoardConsole>);
	if board.is_none() {
		notes.push("no board console: the Striso is not connected, or another program holds it".into());
	}
	board
}

/// The stats step: the board's StcU, the USB functions and their drivers, the MIDI port.
async fn stats(env: &BenchEnv, version: &Option<String>) -> Result<Value, String> {
	let (audio, sim) = (&env.audio, env.sim);
	let s = match &env.board {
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
		env.rt.sleep(Duration::from_millis(20)).await;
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
		"audio_driver": if sim { Some("usbaudio2".to_string()) } else { audio_driver_of(&pnp) },
		"console_driver": if sim { Some("WINUSB".to_string()) } else { console_driver_of(&pnp) },
		"midi_inputs": midi,
		"midi_port": if sim { Some("Striso".to_string()) } else { midi.iter().find(|m| m.to_lowercase().contains("striso")).cloned() },
		"audio_input": if sim { Some("sim".to_string()) } else { striso.as_ref().map(|d| d.name.clone()) },
		"audio_input_by_usb_ids": striso.map(|d| d.is_striso),
	}))
}

/// One step's results, each under its name in the report (usb-in has one per mode; a soak of 0
/// minutes none).
async fn run_step(step: Step, env: &BenchEnv, o: &Options, version: &Option<String>) -> Vec<(String, Result<Value, String>)> {
	let one = |name: &str, r| vec![(name.to_string(), r)];
	(env.log)(&format!("-- {}", step.name()));
	match step {
		Step::Stats => one("stats", stats(env, version).await),
		Step::UsbIn => {
			let mut out = Vec::new();
			// shared mode is Windows' alone (the simulation has both)
			for excl in [true, false].into_iter().filter(|&e| e || cfg!(windows) || o.sim) {
				let name = format!("usb_in_{}", if excl { "exclusive" } else { "shared" });
				let r = if o.sim { sim_usb_in(o.n, excl) } else { run_usb_in(env, excl, o.n).await };
				out.push((name, Ok(r)));
			}
			out
		}
		Step::Out => one("out", run_out(env, &[true, false], &[128, 256, 0], o.out_seconds.unwrap_or(if o.sim { 1.0 } else { 3.0 })).await),
		Step::Through => one("through", run_through(env, o.seconds, 1.0, None, "through").await),
		Step::Targets => {
			let seconds = if o.command == Command::All { 20.0 } else { o.seconds };
			one("targets", run_through(env, seconds, 0.0, Some(&o.targets), "targets").await)
		}
		Step::Soak if o.minutes > 0.0 => one("soak", run_through(env, o.minutes * 60.0, 10.0, None, "soak").await),
		Step::Soak => Vec::new(),
	}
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
	let mut notes: Vec<String> = Vec::new();
	let board = open_board(&rt, &o, &audio, &*log, &mut notes).await;
	let version = match &board {
		Some(b) => b.version().await,
		None => None,
	};
	let prefs = through_prefs(&o);
	notes.push(prefs_note(&o, &prefs));
	let env = BenchEnv { audio: audio.clone(), board: board.clone(), sim: o.sim, prefs, log: log.clone(), rt: rt.clone() };

	let steps = o.command.steps();
	let mut results = Map::new();
	for &step in &steps {
		for (name, r) in run_step(step, &env, &o, &version).await {
			let v = r.unwrap_or_else(|e| {
				log(&format!("{name}: {e}"));
				notes.push(format!("{name} failed: {e}"));
				json!({"error": e})
			});
			results.insert(name, v);
		}
	}
	if let Some(b) = &board {
		if steps.iter().any(|s| s.sets_board_target()) {
			let t = b.set_target(96).await;
			notes.push(format!("board ring target left at {} frames (the default 96)", t.map_or("?".to_string(), |t| t.to_string())));
		}
		b.close().await;
	}

	let results = Value::Object(results);
	let checks = checks_of(&results, o.sim);
	let host = json!({
		"os": std::env::consts::OS,
		"arch": std::env::consts::ARCH,
		"runtime": format!("striso-bench {} (Rust)", env!("CARGO_PKG_VERSION")),
		"audio": audio.description(),
		"sim": o.sim,
		"hostname": hostname(),
	});
	let board = board.as_ref().map(|b| json!({"console": b.label(), "version": version}));
	let report = report_of(&o, started, t0.elapsed(), host, board, results, &checks, notes);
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

/// The report (report.rs' schema): ok when every check passed and no step failed; a report that
/// does not meet the schema is not ok, and says why in its notes.
fn report_of(
	o: &Options,
	started: chrono::DateTime<Local>,
	took: Duration,
	host: Value,
	board: Option<Value>,
	results: Value,
	checks: &[Check],
	mut notes: Vec<String>,
) -> Value {
	let errors = results.as_object().is_some_and(|m| m.values().any(|v| v.get("error").is_some()));
	let mut report = json!({
		"schema": SCHEMA_ID,
		"command": o.command.name(),
		"started": started.format(TIME_FORMAT).to_string(),
		"duration_s": took.as_millis() as f64 / 1000.0,
		"host": host,
		"board": board,
		"results": results,
		"checks": checks.iter().map(|c| c.to_json()).collect::<Vec<_>>(),
		"ok": checks.iter().all(|c| c.ok) && !errors,
		"notes": notes,
	});
	let problems = validate_report(&report);
	if !problems.is_empty() {
		notes.push(format!("report schema problems: {}", problems.join("; ")));
		report["notes"] = json!(notes);
		report["ok"] = json!(false);
	}
	report
}
