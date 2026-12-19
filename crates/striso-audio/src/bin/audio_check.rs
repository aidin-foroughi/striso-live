//! Headless check of the audio engine on this computer, through the same code as the app
//! (ThroughPc over the native library). Never plays a sound: it opens no output device.
//!
//!   audio_check [--lib PATH] list
//!   audio_check [--lib PATH] record SECONDS [DIR]
//!       records the Striso's input (Through PC off: the input only) for at most 5 s into DIR
//!       (default: the system temp folder) and reports the format, the level and the file
//!
//! The library: --lib, STRISO_AUDIO_LIB, or the usual places (striso_audio.dll next to the app).
use std::rc::Rc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use striso_audio::{
	AudioBackend, AudioPrefs, BACKEND_SYSTEM, NativeAudioBackend, RecState, ThroughCore, ThroughPc, ThroughPcOptions, pick_input,
};

fn main() {
	let mut a: Vec<String> = std::env::args().skip(1).collect();
	let mut lib = None;
	if let Some(i) = a.iter().position(|x| x == "--lib")
		&& i + 1 < a.len()
	{
		lib = Some(a[i + 1].clone());
		a.drain(i..i + 2);
	}
	let b = match NativeAudioBackend::try_load(lib.as_deref(), BACKEND_SYSTEM) {
		Ok(b) => Rc::new(b),
		Err(e) => {
			eprintln!("{e}");
			std::process::exit(2);
		}
	};
	println!("{}", b.description());
	if a.is_empty() || a[0] == "list" {
		if !b.init() {
			eprintln!("the audio system did not start");
			std::process::exit(1);
		}
		let g = b.status().devices_gen;
		b.request_devices();
		for _ in 0..300 {
			if b.status().devices_gen != g {
				break;
			}
			sleep(Duration::from_millis(10));
		}
		let ins = b.devices(true);
		for d in &ins {
			let fmt = if d.native_bits != 0 {
				format!("  {} {} Hz", ThroughCore::bits_text(d.native_bits), d.native_rate)
			} else {
				String::new()
			};
			println!(
				"input   {}{}{}{fmt}",
				d.name,
				if d.is_default { "  [default]" } else { "" },
				if d.is_striso { "  [Striso by USB VID/PID]" } else { "" }
			);
		}
		for d in b.devices(false) {
			println!("output  {}{}", d.name, if d.is_default { "  [default]" } else { "" });
		}
		println!("the Striso: {}", pick_input(&ins, None).map_or("not found".to_string(), |d| d.name.clone()));
		b.shutdown();
		return;
	}
	if a[0] != "record" || a.len() < 2 {
		eprintln!("usage: audio_check [--lib PATH] list | record SECONDS [DIR]");
		std::process::exit(64);
	}
	let secs = a[1].parse::<f64>().unwrap_or(3.0).min(5.0);
	let dir = a.get(2).cloned().unwrap_or_else(|| std::env::temp_dir().to_string_lossy().into_owned());
	let pc = ThroughPc::new(ThroughPcOptions {
		backend: Some(b.clone()),
		prefs: AudioPrefs { through: false, ..AudioPrefs::default() }, // the input only: no output device
		log: Some(Box::new(|s: &str| println!("  {s}"))),
		recordings_dir: Some(Box::new(move || dir.clone())),
		..ThroughPcOptions::default()
	});
	pc.start();
	pc.start_recording();
	let wait = |d: u64| {
		sleep(Duration::from_millis(d));
		pc.tick();
	};
	let t0 = Instant::now();
	while !pc.recording() && t0.elapsed() < Duration::from_secs(5) {
		wait(50);
	}
	if !pc.recording() {
		let note = pc.record_note().map(|n| format!(" / {n}")).unwrap_or_default();
		println!("did not start: {}{note}", pc.message());
		pc.dispose();
		std::process::exit(1);
	}
	for _ in 0..40 {
		if pc.st().record == RecState::On {
			break;
		}
		wait(25);
	}
	let st0 = pc.st();
	println!(
		"input: {} Hz, {}, {}, period {} frames; recording {}",
		st0.capture_rate,
		ThroughCore::bits_text(st0.capture_bits),
		if st0.capture_exclusive { "exclusive" } else { "shared" },
		st0.capture_period,
		ThroughCore::bits_text(st0.record_bits)
	);
	let t1 = Instant::now();
	let mut peak = 0f64;
	while t1.elapsed().as_secs_f64() < secs {
		wait(50);
		peak = peak.max(pc.level());
	}
	pc.stop_recording();
	while pc.recording() && t1.elapsed().as_secs_f64() < secs + 3.0 {
		wait(50);
	}
	let st = pc.st();
	let path = pc.last_recording();
	println!(
		"recorded {} frames ({:.2} s), {} dropped, meter peak {}",
		st.record_frames,
		st.record_frames as f64 / 48000.0,
		st.record_dropped,
		if peak > 0.0 { format!("{:.1} dBFS", 20.0 * peak.log10()) } else { "silence".into() }
	);
	let size = path.as_ref().and_then(|p| std::fs::metadata(p).ok()).map(|m| format!(", {} bytes", m.len())).unwrap_or_default();
	println!("file: {}{size}", path.clone().unwrap_or_else(|| "(none)".into()));
	if let Some(n) = pc.record_note() {
		println!("note: {n}");
	}
	pc.dispose();
	std::process::exit(if path.is_some() { 0 } else { 1 });
}
