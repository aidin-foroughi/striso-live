// Striso Live: the desktop companion for the Striso board.
//
// Command line:
//   --virtual            start Virtual (the build chosen)
//   --no-usb             never touch USB (smoke tests, screenshots)
//   --fake-save[=ok|fail] Save to Striso goes through every step except the drive
//   --no-audio           no Through PC / Record (the audio library is not loaded)
//   --virtual-lib=PATH   Virtual's striso_virtual (else STRISO_VIRTUAL_LIB, or the build chosen)
//   --smoke=<s>          log a smoke line and quit after s seconds (as closing the window does)
//   --hidden             no window at all: the controller alone (GPUI's headless windowing; no
//                        display needed, no Dock icon on macOS) — smoke runs on someone's machine
//   --offscreen          the real window, placed out of sight and not focused (tool/window_alive.ps1)
//   --board-smoke[=<s>]  the real board's check, unattended (no window, no audio: --hidden and
//                        --no-audio implied): wait for the Striso on USB to connect (at most s
//                        seconds, default 20), print the connect time, the firmware, the voice,
//                        preset, parameter and slot counts and the console's round trips, then
//                        disconnect cleanly and quit: exit 0 when it connected and answered, 1 when
//                        not. It reads the board and changes nothing on it; the app's settings are
//                        not touched (a store in memory), the log is the app's.
// STRISO_LIVE_HOME: the app's folder (settings, logs, backups; default %APPDATA%\Striso Live,
// ~/Library/Application Support/Striso Live). STRISO_LIVE_TIMING=1: the first frame's time on stderr.
//
// Every error goes to the console drawer and the log file; none opens a native dialog.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, AsyncApp, QuitMode, WindowingRequest};
use live_core::app_home::{SETTINGS_FILE, app_support_dir};
use striso_audio::{AudioBackend, BACKEND_SYSTEM, NativeAudioBackend, NativeMidiBackend};
use striso_live::app_log::app_log;
use striso_live::controller::{AppController, AppDeps, AppOptions};
use striso_live::gpui_rt::GpuiRuntime;
use striso_live::session::session::UsbIntent;
use striso_live::store::Store;
use striso_live::ui::{Chrome, Screen};
use striso_live::usb::NativeUsbBackend;

/// the console of the shell that started the app (Windows: a GUI app has none of its own), so its
/// lines reach a terminal as they reach a pipe
fn attach_console() {
	#[cfg(windows)]
	{
		#[link(name = "kernel32")]
		unsafe extern "system" {
			fn AttachConsole(pid: u32) -> i32;
			fn GetStdHandle(n: u32) -> isize;
		}
		const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
		// SAFETY: plain Win32 calls; a handle already there (a pipe) is kept
		unsafe {
			let h = GetStdHandle(STD_OUTPUT_HANDLE);
			if h == 0 || h == -1 {
				AttachConsole(u32::MAX);
			}
		}
	}
}

fn main() {
	let t0 = Instant::now();
	attach_console();
	let args: Vec<String> = std::env::args().skip(1).collect();
	let mut options = match AppOptions::parse(&args) {
		Ok(o) => o,
		Err(e) => {
			eprintln!("StrisoLive: {e}");
			std::process::exit(2);
		}
	};
	let hidden = args.iter().any(|a| a == "--hidden");
	let offscreen = args.iter().any(|a| a == "--offscreen");
	let smoke: Option<f64> = args.iter().find_map(|a| a.strip_prefix("--smoke=")).and_then(|s| s.parse().ok());
	let board_smoke: Option<f64> = args
		.iter()
		.find_map(|a| if a == "--board-smoke" { Some(20.0) } else { a.strip_prefix("--board-smoke=").and_then(|s| s.parse().ok()) });
	let hidden = hidden || board_smoke.is_some();
	if board_smoke.is_some() {
		// the board's check: never the user's audio devices, never Virtual instead of the board
		options.no_audio = true;
		options.no_usb = false;
	}
	let timing = std::env::var_os("STRISO_LIVE_TIMING").is_some();

	let home = app_support_dir();
	let log = app_log();
	log.open_file(&home.join("logs"));
	log.info(&format!(
		"Striso Live {}{}on {} {}",
		env!("CARGO_PKG_VERSION"),
		if args.is_empty() { " ".to_string() } else { format!(" ({}) ", args.join(" ")) },
		std::env::consts::OS,
		std::env::consts::ARCH
	));
	// a panic lands in the log (and the console drawer) before the process ends
	std::panic::set_hook(Box::new(|p| {
		app_log().err(&format!("uncaught: {p}"));
		eprintln!("Striso Live: {p}");
	}));

	// the audio library is only loaded here; it opens nothing until Through PC, Record or Virtual
	let audio: Option<Rc<NativeAudioBackend>> = if options.no_audio {
		None
	} else {
		match NativeAudioBackend::try_load(None, BACKEND_SYSTEM) {
			Ok(a) => {
				log.info(&format!("audio: engine {}", a.description()));
				Some(Rc::new(a))
			}
			Err(e) => {
				log.err(&format!("audio: engine missing: {e}"));
				None
			}
		}
	};
	let midi = audio.as_ref().and_then(|a| NativeMidiBackend::of(a.library())).map(|m| Rc::new(m) as Rc<dyn striso_audio::MidiBackend>);
	let store = Rc::new(if board_smoke.is_some() {
		// the user's settings untouched (the check connects and lets go: the intent would change)
		let s = Store::memory();
		UsbIntent::Connected.store(&s);
		s
	} else {
		Store::open(home.join(SETTINGS_FILE))
	});

	let mut app = gpui_platform::application().with_quit_mode(QuitMode::LastWindowClosed);
	if hidden {
		app = app.with_windowing(WindowingRequest::Headless);
	}
	app.run(move |cx: &mut App| {
		let rt = GpuiRuntime::rt(cx);
		let mut deps = AppDeps::new(rt.clone(), options.clone(), store);
		deps.usb = if options.no_usb { None } else { Some(Rc::new(NativeUsbBackend::new())) };
		deps.audio_backend = audio.map(|a| a as Rc<dyn AudioBackend>);
		deps.midi_backend = midi;
		let ctl = AppController::new(deps);
		let c = ctl.clone();
		rt.spawn(async move { c.start().await }).detach();
		let quitting = Rc::new(Cell::new(false));

		if !hidden {
			striso_live::load_fonts(cx);
			striso_live::ui::text_input::bind_keys(cx);
			let c = ctl.clone();
			let q = quitting.clone();
			let opened = cx.open_window(striso_live::window_options(cx, offscreen), move |window, cx| {
				if timing {
					window.on_next_frame(move |_, _| eprintln!("Striso Live: first frame at {} ms", t0.elapsed().as_millis()));
				}
				// the window closes or the app quits: the board is let go of first
				let c2 = c.clone();
				let q2 = q.clone();
				window.on_window_should_close(cx, move |_, cx| {
					if q2.get() {
						return true;
					}
					begin_quit(&c2, &q2, cx);
					false
				});
				let s = c.clone();
				cx.new(|cx| Screen::new(s, Chrome::native(), true, window, cx))
			});
			cx.spawn(async move |cx: &mut AsyncApp| {
				if let Err(e) = opened.await {
					app_log().err(&format!("no window: {e:#}"));
					cx.update(|cx| cx.quit());
				}
			})
			.detach();
		}
		let c = ctl.clone();
		let q = quitting.clone();
		cx.on_app_quit(move |_| {
			let c = c.clone();
			let first = !q.replace(true);
			async move {
				if first {
					let _ = c.rt.timeout(Duration::from_secs(3), c.shutdown()).await;
					c.dispose();
					app_log().close();
				}
			}
		})
		.detach();
		if let Some(limit) = board_smoke {
			let c = ctl.clone();
			cx.spawn(async move |_: &mut AsyncApp| {
				let ok = striso_live::board_smoke::check(&c, limit, t0.elapsed(), &|l| {
					println!("{l}");
					app_log().info(&format!("board smoke: {l}"));
				})
				.await;
				let _ = c.rt.timeout(Duration::from_secs(3), c.shutdown()).await;
				c.dispose();
				app_log().close();
				std::process::exit(if ok { 0 } else { 1 });
			})
			.detach();
		}
		if let Some(s) = smoke {
			let c = ctl.clone();
			let q = quitting.clone();
			cx.spawn(async move |cx: &mut AsyncApp| {
				cx.background_executor().timer(Duration::from_secs_f64(s)).await;
				app_log().info(&smoke_line(&c, s));
				cx.update(|cx| begin_quit(&c, &q, cx));
			})
			.detach();
		}
	});
}

/// Lets go of the board, the audio and the timers (3 s at most), then quits.
fn begin_quit(c: &Rc<AppController>, q: &Rc<Cell<bool>>, cx: &mut App) {
	if q.replace(true) {
		return;
	}
	let c = c.clone();
	cx.spawn(async move |cx: &mut AsyncApp| {
		let _ = c.rt.timeout(Duration::from_secs(3), c.shutdown()).await;
		c.dispose();
		app_log().close();
		cx.update(|cx| cx.quit());
	})
	.detach();
}

/// The smoke run's line: what is connected, the voices, the audio, the MIDI inputs.
fn smoke_line(c: &AppController, s: f64) -> String {
	let conn = if c.connected() {
		format!("connected ({})", c.mode().map(|m| format!("{m:?}").to_lowercase()).unwrap_or_default())
	} else {
		"not connected".into()
	};
	let midi = match &c.midi {
		None => "no MIDI".to_string(),
		Some(m) => {
			let d = m.devices();
			format!("MIDI inputs ({}): {}", d.len(), d.iter().map(|d| format!("{} [{}]", d.name, d.text)).collect::<Vec<_>>().join(", "))
		}
	};
	format!(
		"smoke: ok after {s}s, {conn}, {} voices, audio {}, {midi}",
		c.st().voices.len(),
		format!("{:?}", c.audio.state()).to_lowercase()
	)
}
