//! The tuning reply (StcN) as the firmware writes it for its tunings (tests/fixtures/tunings.txt),
//! their names from its settings layout (tests/fixtures/settings_layout.txt), the quarter-tone
//! notation of what its keys play; the settings-key command (StcK); a firmware without N or K. The
//! client switching the board's tunings: crates/striso-virtual's tuning tests.
mod support;

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use striso_proto::rt::ManualRuntime;
use striso_proto::{board_state::*, client::*, layout::*, protocol::*, tuning::*};
use support::{SilentTransport, fixture_key_layout, read_fixture};

fn hx(v: f64) -> String {
	float_to_hex(v)
}

/// The firmware's N reply for its tuning `n` (header + 61 keys).
fn reply(n: i32) -> Vec<String> {
	read_fixture("tunings.txt").get(&format!("tuning {n}"))
}

/// The firmware's settings layout (StcX): it names the tunings.
fn layout() -> SettingsLayout {
	parse_settings_layout(&read_fixture("settings_layout.txt").get("X")).unwrap()
}

/// The button of the key at octaves `c0` and fifths `c1` from D4.
fn button_of(l: &KeyLayout, c0: i32, c1: i32) -> i32 {
	l.keys.iter().find(|k| k.c0 == c0 && k.c1 == c1).unwrap().id
}

fn close(a: f64, b: f64, tol: f64) -> bool {
	(a - b).abs() <= tol
}

#[test]
fn n_reply_parser_a_full_reply_generators_offset_colour_61_keys() {
	let lines = reply(1);
	let kl = fixture_key_layout();
	assert_eq!(lines.len(), 62);
	assert!(lines[0].starts_with("tuning 1 "));
	let t = parse_tuning_reply(&lines).unwrap();
	assert_eq!(t.index, 1);
	assert!(close(t.fifth_cents(), 696.7742, 0.001));
	assert!(close(t.octave_cents(), 1200.0, 0.001));
	assert!(close(t.offset_cents(), 0.0, 1e-6));
	assert_eq!(t.color, 0x005555);
	assert_eq!(t.base, 62.0);
	assert_eq!(t.key_offsets.len(), 61);
	assert!(t.key_offsets.values().all(|&o| o == 0.0));
	assert!(regex::Regex::new(r"^tuning 1 [0-9A-F]{8} [0-9A-F]{8} [0-9A-F]{8} 005555 [0-9A-F]{8} 61$").unwrap().is_match(&lines[0]));
	assert!(regex::Regex::new(r"^0 F_1 [0-9A-F]{8} [0-9A-F]{8}$").unwrap().is_match(&lines[1]));
	assert_eq!(t.notes.len(), 61);
	// D4 (the key at 0 0, D_3 in the reply) is the anchor: exactly 62
	assert!(close(t.pitch_of_button(&kl, button_of(&kl, 0, 0)).unwrap(), 62.0, 1e-5));
	assert!(!t.has_key_offsets());
	assert!(!t.is_plain12());
}

/// A header with its fields and `keys` key lines of pitch 60 + n.
fn made(offset: f64, count: usize, keys: usize) -> Vec<String> {
	let mut v = vec![format!("tuning 0 {} {} {} 00aa00 {} {count}", hx(7.0), hx(12.0), hx(offset), hx(62.0))];
	v.extend((0..keys).map(|n| format!("{n} K_{n} {} {}", hx(60.0 + n as f64), hx(0.0))));
	v
}

/// A preset's Toff moves note_offset by up to ±48 semitones (preset_loader.hpp): the offset and
/// the pitches are the board's, whatever their size, and nothing is taken for cents.
#[test]
fn n_reply_parser_an_offset_of_24_semitones_is_24_semitones() {
	let mut lines = made(24.0, 3, 3);
	lines[3] = format!("2 K_2 {} {}", hx(160.0), hx(0.0));
	let t = parse_tuning_reply(&lines).unwrap();
	assert_eq!(t.offset_cents(), 2400.0);
	assert_eq!(t.notes.len(), 3);
	assert_eq!(t.notes[&2], 160.0);
}

/// The header says how many keys follow: the reply is that many key lines, in order, or it is not a
/// tuning.
#[test]
fn n_reply_parser_the_header_s_count_of_keys_in_order_or_none() {
	assert_eq!(parse_tuning_reply(&made(0.0, 3, 3)).unwrap().notes.len(), 3);
	assert_eq!(parse_tuning_reply(&made(0.0, 0, 0)).unwrap().notes.len(), 0);
	assert!(parse_tuning_reply(&made(0.0, 3, 2)).is_none(), "a key short");
	assert!(parse_tuning_reply(&made(0.0, 2, 3)).is_none(), "a key more");
	let mut swapped = made(0.0, 3, 3);
	swapped.swap(1, 2);
	assert!(parse_tuning_reply(&swapped).is_none(), "out of order");
	let mut bad = made(0.0, 3, 3);
	bad[2] = "1 K_1 zzzzzzzz 00000000".into();
	assert!(parse_tuning_reply(&bad).is_none(), "not a number");
	let mut nan = made(0.0, 3, 3);
	nan[2] = format!("1 K_1 {} {}", hx(f64::NAN), hx(0.0));
	assert!(parse_tuning_reply(&nan).is_none(), "not finite");
	assert!(parse_tuning_reply(&["tuning -1 696.8 1200 -32", "30 D_3 62.0"]).is_none(), "decimals");
	assert!(
		parse_tuning_reply(&[format!("tuning 0 {} {} {} 00aa00", hx(7.0), hx(12.0), hx(0.0))]).is_none(),
		"a header without its fields"
	);
}

#[test]
fn n_reply_parser_garbage_and_silence_give_none() {
	assert!(parse_tuning_reply::<&str>(&[]).is_none());
	assert!(parse_tuning_reply(&["", "Stcs", "params 2 touch 5", "hello world"]).is_none());
	assert!(parse_tuning_reply(&["tuning x y z w"]).is_none());
}

#[test]
fn n_reply_parser_a_board_without_n_the_request_times_out_the_parser_returns_none() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let c = StrisoClient::new(Rc::new(SilentTransport::default()), rt.clone());
	m.block_on(async move {
		c.connect().await.unwrap();
		let t0 = rt.now();
		assert!(c.get_tuning().await.is_err());
		assert!(rt.now() - t0 < Duration::from_millis(1500));
		c.disconnect().await;
	});
}

#[test]
fn settings_keys_over_usb_stck_the_command_and_its_replies() {
	assert_eq!(settings_key_command(36).unwrap(), vec![0x53, 0x74, 0x63, 0x4b, 36]);
	assert_eq!(parse_settings_key_reply("K ok 36"), Some(SettingsKeyReply { ok: true, id: 36 }));
	assert_eq!(parse_settings_key_reply("K err 67"), Some(SettingsKeyReply { ok: false, id: 67 }));
	assert_eq!(parse_settings_key_reply("Q err 0 1"), None);
}

#[test]
fn settings_keys_over_usb_stck_a_board_without_k_answers_nothing_within_the_timeout() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let c = StrisoClient::new(Rc::new(SilentTransport::default()), rt.clone());
	m.block_on(async move {
		c.connect().await.unwrap();
		let t0 = rt.now();
		assert!(c.press_settings_key(36).await.is_err());
		let took = rt.now() - t0;
		assert!(took >= Duration::from_millis(250) && took <= Duration::from_millis(1200));
		c.disconnect().await;
	});
}

#[test]
fn settings_keys_over_usb_stck_the_whitelist_is_the_one_the_board_lists_stcx_k_flags_switch_keys_yes_dials_and_reset_no() {
	let l = layout();
	let sw: BTreeSet<i32> = l.keys.iter().filter(|(_, k)| k.switchable).map(|(id, _)| *id).collect();
	let mut want = vec![0, 2, 4, 34, 36, 35, 63];
	want.extend(l.voice_keys().iter().map(|v| v.0));
	for id in want {
		assert!(sw.contains(&id), "key {id} is switchable");
	}
	assert!(!sw.contains(&67));
	assert!(!sw.contains(&65));
	for id in [17, 19, 21, 6, 8, 51, 53, 56, 58, 11] {
		assert!(!l.get(id).unwrap().switchable, "key {id} is a dial or flip");
	}
}
