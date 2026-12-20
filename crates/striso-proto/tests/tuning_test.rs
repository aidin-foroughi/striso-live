//! The tuning reply (StcN) as the firmware writes it for its tunings (tests/fixtures/tunings.txt),
//! their names from its settings layout (tests/fixtures/settings_layout.txt), the quarter-tone
//! notation of what its keys play; the settings-key command (StcK); a firmware without N or K. The
//! client switching the board's tunings: crates/striso-virtual's tuning tests.
mod support;

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use striso_proto::rt::ManualRuntime;
use striso_proto::*;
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
	assert_eq!(t.name_in(&layout()).name, "31-TET");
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
	assert_eq!(t.reference_text().unwrap(), "A = 1760.0 Hz (+2400 ¢)");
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
	m.run(async move {
		c.connect().await.unwrap();
		let t0 = rt.now();
		assert!(c.get_tuning().await.is_none());
		assert!(rt.now() - t0 < Duration::from_millis(1500));
		c.disconnect().await;
	});
}

#[test]
fn tuning_names_a_tuning_is_named_as_the_board_names_it_its_stcx_key_a_changed_generator_is_custom() {
	let layout = layout();
	let expected = ["12-TET", "31-TET", "19-TET", "Pythagorean", "5-TET", "7-TET", "Bohlen-Pierce 1", "Bohlen-Pierce 2", "Just 7-limit"];
	for (n, want) in expected.iter().enumerate() {
		let t = parse_tuning_reply(&reply(n as i32)).unwrap();
		assert_eq!(t.name_in(&layout).name, *want, "tuning {n}");
		assert_eq!(t.has_key_offsets(), n == 8);
		if n == 8 {
			assert!(close(t.key_offsets[&30] * 100.0, 10.3616, 1e-3)); // D's just offset
		}
	}
	assert_eq!(parse_tuning_reply(&reply(1)).unwrap().name_in(&layout).short, "31TET");
	let lines: Vec<String> =
		reply(8).into_iter().map(|l| if l.starts_with("tuning 8 ") { l.replacen("tuning 8 ", "tuning -1 ", 1) } else { l }).collect();
	assert_eq!(
		parse_tuning_reply(&lines).unwrap().name_in(&layout),
		TuningName { name: "custom: per-key offsets".into(), short: "custom".into() }
	);
	assert_eq!(TuningInfo::new(-1, 7.03, 12.0, 0.0).name_in(&layout).name, "custom: fifth 703.0 ¢");
	assert_eq!(TuningInfo::new(-1, 7.0, 12.1, 0.0).name_in(&layout).name, "custom: fifth 700.0 ¢, octave 1210.0 ¢");
	assert_eq!(TuningInfo::new(1, 6.967742, 12.0, 0.0).name_in(&SettingsLayout::empty()).short, "custom", "no layout, no name");
}

#[test]
fn tuning_names_the_fine_tune_reads_as_a_reference_pitch() {
	assert_eq!(TuningInfo::new(0, 7.0, 12.0, 0.0).reference_text(), None);
	assert_eq!(TuningInfo::new(0, 7.0, 12.0, -0.317667).reference_text().as_deref(), Some("A = 432.0 Hz (−32 ¢)"));
	assert_eq!(TuningInfo::new(0, 7.0, 12.0, 0.1).reference_text().as_deref(), Some("A = 442.5 Hz (+10 ¢)"));
	assert!(!TuningInfo::new(0, 7.0, 12.0, -0.32).is_plain12());
}

#[test]
fn quarter_tone_notation_12_tet_notes_are_exact_no_fraction_the_spelled_accidental() {
	let cs = quarter_tone_label(61.0, "C", None);
	assert_eq!(cs.qt, 2.0);
	assert_eq!(cs.nearest(), 2);
	assert_eq!(cs.frac(), 0.0);
	assert_eq!(cs.cents_from12, 0.0);
	assert_eq!(cs.octave, 4);
	assert_eq!(cs.accidental_name(), "sharp");
	let db = quarter_tone_label(61.0, "D", None);
	assert_eq!(db.nearest(), -2);
	assert_eq!(db.accidental_name(), "flat");
	assert_eq!(quarter_tone_label(60.0, "C", None).accidental_name(), "natural");
	assert_eq!(quarter_tone_label(69.0, "A", None).octave, 4);
	assert_eq!(quarter_tone_label(59.0, "B", None).octave, 3);
	assert_eq!(quarter_tone_label(60.0, "B", None).octave, 3); // B♯ of octave 3 is 60
}

#[test]
fn quarter_tone_notation_rounding_to_quarter_tones_the_fraction_and_its_edges() {
	// 60.5 = C half-sharp exactly
	assert_eq!(quarter_tone_label(60.5, "C", None).nearest(), 1);
	assert!(close(quarter_tone_label(60.5, "C", None).frac(), 0.0, 1e-9));
	// 125 cents above C: two strokes and a half (62.5 cents would be a stroke and a quarter)
	let l = quarter_tone_label(61.25, "C", None);
	assert!(close(l.qt, 2.5, 1e-9));
	assert_eq!(l.nearest(), 3); // half away from zero
	assert!(close(l.frac_cents(), -25.0, 1e-6));
	assert!(close(quarter_tone_label(60.625, "C", None).qt, 1.25, 1e-9));
	// just under the edge rounds down
	let u = quarter_tone_label(61.249, "C", None);
	assert_eq!(u.nearest(), 2);
	assert!(close(u.frac_cents(), 24.9, 0.01));
	// -25 cents: a flat and a half
	let f = quarter_tone_label(61.375, "D", None);
	assert!(close(f.qt, -1.25, 1e-9));
	assert!(close(f.frac().abs(), 0.25, 1e-9));
}

#[test]
fn quarter_tone_notation_octave_wrap_the_natural_nearest_the_pitch_b_and_c_across_the_boundary() {
	let b = quarter_tone_label(60.2, "B", None); // B sharp-ish, octave 3
	assert_eq!(b.octave, 3);
	assert!(close(b.qt, 2.4, 1e-9));
	let c = quarter_tone_label(59.8, "C", None); // C a little flat, octave 4
	assert_eq!(c.octave, 4);
	assert!(close(c.qt, -0.4, 1e-9));
	assert_eq!(quarter_tone_label(71.9, "C", None).octave, 5);
	assert_eq!(quarter_tone_label(72.1, "B", None).octave, 4);
}

#[test]
fn quarter_tone_notation_an_accidental_past_3_and_a_half_quarter_tones_respells_to_the_nearest_letter() {
	let l = quarter_tone_label(62.4, "C", None); // 4.8 quarter tones above C
	assert!(l.respelled);
	assert_eq!(l.letter, "D");
	assert!(close(l.qt, 0.8, 1e-9));
	assert!(!quarter_tone_label(61.7, "C", None).respelled); // 3.4: kept on C
}

#[test]
fn quarter_tone_notation_31_tet_and_just_intonation_keys_as_the_board_plays_them_d4_is_62_exact() {
	let kl = fixture_key_layout();
	let p = |t: &TuningInfo, c0: i32, c1: i32| t.pitch_of_button(&kl, button_of(&kl, c0, c1)).unwrap();
	let t31 = parse_tuning_reply(&reply(1)).unwrap();
	// C♯4: 7 fifths up, 3 octaves down from D4
	let cs = quarter_tone_label(p(&t31, -3, 5), "C", Some(61));
	assert!(close(cs.qt, 1.677, 0.001));
	assert_eq!(cs.nearest(), 2);
	assert!(close(cs.frac(), -0.323, 0.001));
	assert!(close(cs.cents_from12, -16.1, 0.1));
	// D♭4: 7 fifths down, 4 octaves up
	let db = quarter_tone_label(p(&t31, 4, -7), "D", Some(61));
	assert!(close(db.qt, -1.548, 0.001));
	assert_eq!(db.nearest(), -2);
	assert!(close(db.frac(), 0.452, 0.001));
	assert!(close(db.cents_from12, 22.6, 0.1));
	// C4 is 6.45 cents sharp (the system is anchored on D), A4 3.2 cents flat
	assert!(close(quarter_tone_label(p(&t31, 1, -2), "C", None).cents_from12, 6.45, 0.01));
	assert!(close(quarter_tone_label(p(&t31, 0, 1), "A", None).cents_from12, -3.2, 0.05));
	// just 7-limit: E4 a 5/4 above C (-13.7 vs C) and C +6.45: -7.2 cents absolute
	let just = parse_tuning_reply(&reply(8)).unwrap();
	let e = quarter_tone_label(p(&just, -1, 2), "E", None);
	assert!(close(e.cents_from12, -7.2, 0.05));
	assert!(close(e.qt, -0.145, 0.001));
	// A♯4 at 7/4 above C (968.8 cents): 75.3 cents above A absolute, so a sharp a shade short
	let asharp = quarter_tone_label(p(&just, -4, 8), "A", Some(70));
	assert!(close(asharp.qt, 1.506, 0.001));
	assert!(close(asharp.cents_from12, -24.7, 0.1));
	assert_eq!(asharp.nearest(), 2);
	assert!(close(asharp.frac(), -0.494, 0.001));
	// 7-TET: C♯ is C (both 28.6 cents above 12-TET C, a half-sharp), D♭ is D
	let t7 = parse_tuning_reply(&reply(5)).unwrap();
	assert!(close(p(&t7, -3, 5), p(&t7, 1, -2), 1e-5));
	assert_eq!(quarter_tone_label(p(&t7, -3, 5), "C", None).nearest(), 1);
	assert_eq!(quarter_tone_label(p(&t7, 4, -7), "D", None).nearest(), 0);
	// 12-TET with the fine dial at -31.25 cents: every key reads -0.625 qt absolute, exact once the
	// offset is taken out
	let low = parse_tuning_reply(&read_fixture("tunings.txt").get("tuning 0 fine -31.25")).unwrap();
	assert!(close(low.offset_cents(), -31.25, 1e-3));
	let a = p(&low, 0, 1);
	assert!(close(quarter_tone_label(a, "A", None).qt, -0.625, 1e-3));
	assert!(close(quarter_tone_label(a - low.offset, "A", None).qt, 0.0, 1e-3));
}

#[test]
fn quarter_tone_notation_names_and_cents_text() {
	assert_eq!(quarter_tone_label(60.5, "C", None).name(), "C\u{1D132}4");
	assert_eq!(quarter_tone_label(60.0, "C", None).name(), "C4");
	assert_eq!(quarter_tone_label(61.5, "D", None).name(), "D\u{1D133}4");
	assert_eq!(QtLabel::accidental_name_of(-3), "sesquiflat");
	assert_eq!(QtLabel::accidental_name_of(3), "sesquisharp");
	assert_eq!(cents_text(16.13, 0), "+16");
	assert_eq!(cents_text(-22.58, 0), "−23");
	assert_eq!(cents_text(0.3, 0), "0");
	assert_eq!(cents_text(-7.23, 1), "−7.2");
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
	m.run(async move {
		c.connect().await.unwrap();
		let t0 = rt.now();
		assert!(c.press_settings_key(36).await.is_none());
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
