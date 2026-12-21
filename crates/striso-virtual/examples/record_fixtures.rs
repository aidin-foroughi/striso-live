//! Records the firmware's console replies that striso-proto's parser tests read
//! (crates/striso-proto/tests/fixtures/): the key layout (StcG), the settings layout (StcX), the
//! config Save to Striso writes (Stcc) and the tuning reply (StcN) of every settings-card tuning,
//! from a virtual board (the firmware's own code, striso_virtual).
//! Each file names the firmware it came from; run it again after a firmware change that changes
//! these replies:
//!
//!   STRISO_VIRTUAL_LIB=.../striso_virtual.dll cargo run -p striso-virtual --example record_fixtures [out dir]
//!
//! The board runs in virtual time: a command is written,
//! a second of board time passes, what the console sent is its reply.
use std::fmt::Write as _;

use striso_proto::dials::dial_set_command;
use striso_proto::protocol::{Cmd, command_char, settings_key_command};
use striso_virtual::{BoardOptions, VirtualBoard};

type Res<T> = Result<T, String>;

/// The reply lines to `cmd`: written to the console, a second of board time, what came back.
fn ask(b: &VirtualBoard, cmd: &[u8]) -> Res<Vec<String>> {
	b.console_read();
	if b.console_write(cmd, 0) != cmd.len() as isize {
		return Err(format!("the console did not take {}", String::from_utf8_lossy(cmd)));
	}
	let mut out = Vec::new();
	for _ in 0..40 {
		b.advance_ms(25)?;
		out.extend(b.console_read().ok_or("the board left the bus")?);
	}
	let text: String = out.iter().map(|&c| c as char).collect();
	Ok(text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).filter(|l| !l.is_empty()).collect())
}

/// A command as the firmware's transcripts write it: printable bytes as they are, the rest \xNN.
fn shown(cmd: &[u8]) -> String {
	cmd.iter().map(|&c| if (0x20..0x7f).contains(&c) && c != 0x5c { (c as char).to_string() } else { format!("\\x{c:02X}") }).collect()
}

struct Fixture {
	about: &'static str,
	buf: String,
}

impl Fixture {
	fn new(about: &'static str) -> Self {
		Self { about, buf: String::new() }
	}

	/// A section: `[name] > command`, then the reply lines.
	fn section(&mut self, name: &str, cmd: &[u8], reply: Vec<String>) -> Res<()> {
		if reply.is_empty() {
			return Err(format!("no reply to {name}"));
		}
		writeln!(self.buf, "[{name}] > {}", shown(cmd)).expect("a string");
		for l in reply {
			writeln!(self.buf, "{l}").expect("a string");
		}
		Ok(())
	}

	fn write(&self, path: &str, firmware: &str) -> Res<()> {
		let text = format!(
			"# {}\n# Recorded from the virtual board (striso-control-firmware's striso_virtual) by\n# crates/striso-virtual/examples/record_fixtures.rs; do not edit, record again.\n# firmware: {firmware}\n# Sections: [name] > the command sent, then the board's reply lines.\n{}",
			self.about, self.buf
		);
		std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
		println!("wrote {path}");
		Ok(())
	}
}

fn record(b: &VirtualBoard, out: &str) -> Res<()> {
	let fw = b.firmware_version();

	let mut key_layout = Fixture::new(
		"The key layout (StcG): every key's number, button id, coordinates and name; the board's face and its control buttons.",
	);
	let g = command_char('G');
	key_layout.section("G", &g, ask(b, &g)?)?;
	key_layout.write(&format!("{out}/key_layout.txt"), &fw)?;

	let mut layout = Fixture::new("The settings layout (StcX) of a board with the factory settings.");
	let x = command_char('X');
	layout.section("X", &x, ask(b, &x)?)?;
	layout.write(&format!("{out}/settings_layout.txt"), &fw)?;

	let mut config = Fixture::new("The config Save to Striso writes (Stcc) of a board with the factory settings.");
	let cc = command_char('c');
	config.section("c", &cc, ask(b, &cc)?)?;
	config.write(&format!("{out}/config_uf2.txt"), &fw)?;

	// the settings card's tuning keys, tuning 0..8 (their StcX titles say which is which)
	let mut tunings = Fixture::new(
		"The tuning reply (StcN) for each settings-card tuning, chosen with its settings key (StcK); then 12-TET with the fine dial at -31.25 cents.",
	);
	const KEYS: [i32; 9] = [34, 36, 38, 23, 25, 27, 29, 31, 33];
	for (n, key) in KEYS.iter().enumerate() {
		let k = settings_key_command(*key).map_err(|e| e.to_string())?;
		let r = ask(b, &k)?;
		if r.join("") != format!("K ok {key}") {
			return Err(format!("StcK {key}: {r:?}"));
		}
		tunings.section(&format!("tuning {n}"), &Cmd::tuning(), ask(b, &Cmd::tuning())?)?;
	}
	let k0 = settings_key_command(KEYS[0]).map_err(|e| e.to_string())?;
	if ask(b, &k0)?.join("") != format!("K ok {}", KEYS[0]) {
		return Err(format!("StcK {}", KEYS[0]));
	}
	let lowered = ask(b, &dial_set_command(6, -31.25).map_err(|e| e.to_string())?)?;
	if lowered.join("") != "T fine -31.25" {
		return Err(format!("the fine dial: {lowered:?}"));
	}
	tunings.section("tuning 0 fine -31.25", &Cmd::tuning(), ask(b, &Cmd::tuning())?)?;
	tunings.write(&format!("{out}/tunings.txt"), &fw)
}

fn main() {
	let out = std::env::args().nth(1).unwrap_or_else(|| format!("{}/../striso-proto/tests/fixtures", env!("CARGO_MANIFEST_DIR")));
	let Ok(lib) = std::env::var("STRISO_VIRTUAL_LIB") else {
		eprintln!("record_fixtures: set STRISO_VIRTUAL_LIB to a striso_virtual library");
		std::process::exit(2);
	};
	let b = match VirtualBoard::new(&lib, BoardOptions::default()) {
		Ok(b) => b,
		Err(e) => {
			eprintln!("record_fixtures: {e}");
			std::process::exit(2);
		}
	};
	let r = record(&b, &out);
	b.dispose();
	if let Err(e) = r {
		eprintln!("record_fixtures: {e}");
		std::process::exit(1);
	}
}
