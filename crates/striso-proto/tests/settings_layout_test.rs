//! What the board reports of its settings: StcX as the firmware writes it
//! (tests/fixtures/settings_layout.txt), StcY, Stcy and StcH. The client against the board's lists,
//! settings and hero knobs: crates/striso-virtual's settings tests.
mod support;

use std::collections::BTreeSet;

use striso_proto::board_state::*;
use support::{fixture_key_layout, read_fixture};

fn close(a: f64, b: f64, tol: f64) -> bool {
	(a - b).abs() <= tol
}

fn stcx() -> Vec<String> {
	read_fixture("settings_layout.txt").get("X")
}

// settings layout (StcX) and state (StcY, Stcy): what the board reports -----------------------------

#[test]
fn settings_layout_and_state_the_stcx_reply_parses_kinds_groups_engines_led_colours_what_k_takes() {
	let x = stcx();
	let kl = fixture_key_layout();
	let l = parse_settings_layout(&x).unwrap();
	assert_eq!(x[0], "X keys 43");
	assert_eq!(l.keys.len(), 43);
	for id in l.keys.keys() {
		assert!(kl.key_ids.contains(id), "key {id} is a key on the board");
	}
	assert_eq!(l.get(0).unwrap().group, SettingsGroup::MidiMode);
	assert!(l.get(0).unwrap().switchable);
	assert_eq!(l.get(6).unwrap().kind, KeyKind::Dial);
	assert!(!l.get(6).unwrap().switchable);
	assert_eq!(l.get(24).unwrap().engine.as_deref(), Some("bowed"));
	assert_eq!(l.get(24).unwrap().led, Some([0x40, 0, 0]));
	assert!(l.get(36).unwrap().title.starts_with("Tuning 1: "));
	// what a tuning and a preset key load, as the board says (not from their titles)
	assert_eq!((l.get(36).unwrap().tuning(), l.get(34).unwrap().tuning()), (Some(1), Some(0)));
	assert_eq!(l.get(30).unwrap().number, Some(7)); // settings preset 7
	assert_eq!((l.get(30).unwrap().tuning(), l.get(24).unwrap().number), (None, None));
	assert!(l.get(67).unwrap().danger);
	assert!(!l.get(67).unwrap().switchable);
	let engines: BTreeSet<String> = l.voice_keys().into_iter().map(|v| v.1).collect();
	for e in ["strisy", "va", "modal", "bowed", "wind", "ep", "brass", "accordion"] {
		assert!(engines.contains(e), "{e}");
	}
	assert_eq!(l.get(20).unwrap().led, Some([0x40, 0x14, 0x00]), "the board's led colour, as it drives it");
}

#[test]
fn settings_layout_and_state_a_reply_cut_short_is_no_layout_the_firmware_must_answer_all_of_it() {
	assert!(parse_settings_layout(&stcx()[..5]).is_none());
	assert!(parse_settings_layout::<&str>(&[]).is_none());
}

/// `X keys <n>` counts the key lines that follow: a line lost or garbled on the way is not a whole
/// layout.
#[test]
fn settings_layout_and_state_a_key_line_lost_or_garbled_is_no_layout() {
	let x = stcx();
	let mut lost = x.clone();
	lost.remove(3);
	assert!(parse_settings_layout(&lost).is_none(), "a key line lost");
	let mut garbled = x.clone();
	garbled[3] = "X 7 dial".into();
	assert!(parse_settings_layout(&garbled).is_none(), "a key line garbled");
	assert!(parse_settings_layout(&x).is_some());
}

#[test]
fn settings_layout_and_state_stcy_and_stcy_lines() {
	let b = parse_board_state(
		"Y 17 voice=1 midi=midimono midikey=4 ch=2 voices=10 bend=48 tuning=2 fine=-31.77 transpose=1.161 spell=-5 pres=1.000 velo=1.000 tilt=1.000 bendsens=0.500 thres=0.000 vol=90 sustain=0.188 rate=1 alt=1 porta=0 flip=0 led=00AA00 updown=0120",
	)
	.unwrap();
	assert_eq!(b.counter, 17);
	assert_eq!(b.voice(), Some(1));
	assert_eq!(b.midi(), Some("midimono"));
	assert_eq!(b.midi_key(), Some(4));
	assert_eq!(b.tuning(), Some(2));
	assert!(close(b.fine_cents().unwrap(), -31.77, 1e-9));
	assert!(close(b.transpose().unwrap(), 1.161, 1e-9));
	assert_eq!(b.spell(), Some(-5));
	assert!(b.settings_held());
	assert_eq!(b.led(), Some(0x00AA00));
	assert_eq!(b.updown(), vec![0, 1, 2, 0]);
	assert_eq!(parse_change_count("y 42"), Some(42));
	assert_eq!(parse_change_count("Y 42 voice=1"), None);
	assert!(parse_board_state("y 4").is_none());
}

#[test]
fn settings_layout_and_state_stch_the_hero_knobs_as_the_firmware_replies() {
	let va = parse_heroes("H 1 cut_base res cut_env drive saw2_detune sub release vibrato | rvmix dlmix").unwrap();
	assert_eq!(va.voice, 1);
	assert_eq!(va.params, vec!["cut_base", "res", "cut_env", "drive", "saw2_detune", "sub", "release", "vibrato"]);
	assert_eq!(va.fx, vec!["rvmix", "dlmix"]);
	assert_eq!(parse_heroes("H 2 cut_base cut_env release saw2_detune drift res sub vibrato | rvmix dlmix").unwrap().params[4], "drift");
	let strisy = parse_heroes("H 0 | rvmix dlmix\r").unwrap();
	assert!(strisy.params.is_empty());
	assert_eq!(strisy.fx, vec!["rvmix", "dlmix"]);
	assert!(parse_heroes("H 0 |").unwrap().fx.is_empty());
	assert!(parse_heroes("H 1 cut_base res").is_none(), "no bar: not a reply");
	assert!(parse_heroes("Y 1 voice=1").is_none());
}
