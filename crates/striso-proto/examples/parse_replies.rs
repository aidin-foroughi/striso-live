//! Reads what a Striso says on its USB console, without a board: the firmware version, the voice
//! list, a parameter line and the engine-module slots with their limits, as a board running
//! firmware 5a1b68a wrote them.
//!
//!     cargo run -p striso-proto --example parse_replies
//!
//! (CI runs it and checks what it prints: parse_replies.expected.)
use striso_proto::modules::{SlotState, parse_module_slots};
use striso_proto::protocol::{parse_param_line, parse_version, parse_voice_line};

/// StcV's first line.
const VERSION: &str = "2026-12-19_v2.2.4-338-142-g5a1b68a 363436363033510800430023 #279            Striso board";
/// StcL: the voices, `*` the one playing.
const VOICES: &str = "  0 strisy\n  1 sine\n* 2 va:classic\n  3 va:pad\n";
/// A parameter of StcP: index, name, group, min, max and value as the f32's bits, kind.
const PARAM: &str = "0 gain level 3DCCCCCD 40C00000 3EA7EF9E 0";
/// Stco: what a slot may take, then the slots.
const SLOTS: &str = "slot limits hot 24576 stream 102400 bulk 163840 stack 3072 voices 10 abi 2 image 1310720\n\
                     slot 0 va 1.4.0 2 98304 ok\n\
                     slot 1 empty\n\
                     slot 2 bowed 1.2.0 1 50000 disabled: abi 1, firmware has 2\n\
                     slot end\n";

fn main() {
	let v = parse_version(VERSION).expect("a version line");
	println!("firmware {}", v.fw);

	for line in VOICES.lines() {
		if let Some(e) = parse_voice_line(line) {
			let line = format!("voice {:>2}: engine {:<7} preset {:<8}", e.index, e.engine, e.preset.as_deref().unwrap_or("-"));
			println!("{}{}", line.trim_end(), if e.current { "  (playing)" } else { "" });
		}
	}

	// a board float reads as its f32's shortest decimal: 0.328, not 0.328000009059906
	let p = parse_param_line(PARAM).expect("a parameter line");
	println!("parameter {} '{}': {} (range {}..{})", p.index, p.name, p.value, p.min, p.max);

	let lines: Vec<&str> = SLOTS.lines().map(str::trim).collect();
	let m = parse_module_slots(&lines).expect("the slot list");
	let l = m.limits;
	println!(
		"slot limits: hot {} B, stream {} B, bulk {} B, stack {} B, {} voices, ABI {}, image {} B",
		l.hot, l.stream, l.bulk, l.stack, l.voices, l.abi, l.image
	);
	for s in &m.slots {
		match s.state {
			SlotState::Ok => println!(
				"slot {}: {} {} ({} B)",
				s.slot,
				s.id.as_deref().unwrap_or("?"),
				s.version.as_deref().unwrap_or("?"),
				s.bytes.unwrap_or(0)
			),
			SlotState::Disabled => {
				println!("slot {}: {} disabled: {}", s.slot, s.id.as_deref().unwrap_or("?"), s.reason.as_deref().unwrap_or(""))
			}
			SlotState::Empty | SlotState::Partial => println!("slot {}: {}", s.slot, s.state.name()),
		}
	}
}
