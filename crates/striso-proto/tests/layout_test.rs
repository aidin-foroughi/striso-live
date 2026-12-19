//! The key layout (StcG) as the firmware writes it (tests/fixtures/key_layout.txt): the parser, the
//! layout's own definitions (a key's 12-TET pitch, its spelling) and the picture's geometry. The
//! client asking a board: crates/striso-virtual's client tests.
mod support;

use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

use striso_proto::rt::ManualRuntime;
use striso_proto::*;
use support::{SilentTransport, read_fixture};

fn reply() -> Vec<String> {
	read_fixture("key_layout.txt").get("G")
}

#[test]
fn g_reply_parser_the_reply_header_a_line_per_key_end() {
	let r = reply();
	assert!(regex::Regex::new(r"^layout \d+ \d+ \d+ flip=[01]$").unwrap().is_match(&r[0]));
	assert_eq!(r.last().unwrap(), "layout end");
	let l = parse_key_layout(&r).unwrap();
	assert_eq!(l.keys.len(), r.len() - 2);
	let head: Vec<&str> = r[0].split(' ').collect();
	assert_eq!(l.keys.len(), head[1].parse::<usize>().unwrap());
	assert_eq!(l.buttons, head[2].parse::<i32>().unwrap());
	assert_eq!(l.start_note, head[3].parse::<i32>().unwrap());
	assert_eq!(l.flip, head[4] == "flip=1");
	assert_eq!(l.lines, r);
	for (n, k) in l.keys.iter().enumerate() {
		assert_eq!(k.n, n as i32);
		assert_eq!(r[n + 1], format!("{} {} {} {} {}", k.n, k.id, k.c0, k.c1, k.name));
		assert!(std::ptr::eq(l.get(k.id).unwrap(), k));
		assert_eq!(l.key_number_of(k.id), Some(n as i32));
		assert_eq!(k.name.chars().count(), 3);
	}
}

#[test]
fn g_reply_parser_the_board_as_the_firmware_lays_it_out_61_keys_on_68_buttons_d4_is_62_at_0_0() {
	let l = parse_key_layout(&reply()).unwrap();
	assert_eq!((l.keys.len(), l.buttons, l.start_note, l.flip), (61, 68, 62, false));
	// the buttons no key names are not on the board
	let absent: Vec<i32> = (0..l.buttons).filter(|&id| l.get(id).is_none()).collect();
	assert_eq!(absent.len() as i32, l.buttons - l.keys.len() as i32);
	assert_eq!(l.key_ids, (0..l.buttons).filter(|&id| l.get(id).is_some()).collect::<Vec<_>>());
	assert_eq!(l.board_keys.iter().map(|k| k.id).collect::<Vec<_>>(), l.key_ids);
	let d = l.keys.iter().find(|k| k.c0 == 0 && k.c1 == 0).unwrap();
	assert_eq!(d.name, "D_3");
	assert_eq!(l.note_name(d.id, 0, 0).unwrap().full, "D4");
	assert_eq!(l.note_name(d.id, 0, 0).unwrap().midi, 62);
	assert_eq!(l.note_name(d.id, 12, 0).unwrap().full, "D5");
}

#[test]
fn g_reply_parser_every_key_spelled_as_the_firmware_names_it_its_octave_one_below_scientific() {
	let l = parse_key_layout(&reply()).unwrap();
	for k in &l.keys {
		let c: Vec<char> = k.name.chars().collect();
		let acc = match c[1] {
			'_' => "",
			'b' => "♭",
			_ => "♯",
		};
		let expected = format!("{}{acc}{}", c[0], c[2].to_digit(10).unwrap() + 1);
		assert_eq!(l.note_name(k.id, 0, 0).unwrap().full, expected, "key {} {}", k.n, k.name);
		assert_eq!(k.natural(), c[1] == '_');
	}
}

#[test]
fn g_reply_parser_a_key_s_12_tet_pitch_is_12_c0_plus_7_c1_above_the_start_note_the_spelling_follows_c1() {
	let l = parse_key_layout(&reply()).unwrap();
	for k in &l.keys {
		assert_eq!(l.pitch_of(k.id), Some(12 * k.c0 + 7 * k.c1));
		assert_eq!(l.note_name(k.id, 0, 0).unwrap().midi, l.start_note + 12 * k.c0 + 7 * k.c1);
		assert_eq!(l.key_tpc(k.id, 0), Some(k.c1 + 2)); // C = 0 on the line of fifths, D = 2
		assert_eq!(l.note_name(k.id, 0, 5).unwrap().letter, spell(k.c1 + 5).letter);
	}
	// no two keys play the same 12-TET pitch with the same spelling
	let names: BTreeSet<String> = l.keys.iter().map(|k| l.note_name(k.id, 0, 0).unwrap().full).collect();
	assert_eq!(names.len(), l.keys.len());
}

#[test]
fn g_reply_parser_the_picture_keys_symmetric_about_0_0_in_height_17_to_19_mm_apart() {
	let l = parse_key_layout(&reply()).unwrap();
	let ys: Vec<f64> = l.board_keys.iter().map(KeyInfo::y).collect();
	let (mx, mn) = (ys.iter().cloned().fold(f64::MIN, f64::max), ys.iter().cloned().fold(f64::MAX, f64::min));
	assert!((mx + mn).abs() < 1e-9);
	let mut min_d = f64::INFINITY;
	for a in &l.board_keys {
		for b in &l.board_keys {
			if !std::ptr::eq(a, b) {
				min_d = min_d.min(((a.x() - b.x()).powi(2) + (a.y() - b.y()).powi(2)).sqrt());
			}
		}
	}
	assert!(min_d > 17.0 && min_d < 19.0);
	for k in &l.board_keys {
		assert_eq!(k.x(), k.c1 as f64 * MM_PER_COLUMN);
		assert_eq!(k.y(), k.pitch() as f64 * MM_PER_SEMITONE);
		assert!(k.x() - KEY_RADIUS > PLATE.x0);
		assert!(k.x() + KEY_RADIUS < PLATE.x1);
	}
}

#[test]
fn g_reply_parser_its_own_lines_parse_again_to_the_same_layout_the_app_keeps_them_for_the_next_start() {
	let r = reply();
	let l = parse_key_layout(&r).unwrap();
	let again = parse_key_layout(&l.lines).unwrap();
	assert_eq!(again.lines, l.lines);
	let line = |k: &KeyInfo| format!("{} {} {} {} {}", k.n, k.id, k.c0, k.c1, k.name);
	assert_eq!(again.keys.iter().map(line).collect::<Vec<_>>(), l.keys.iter().map(line).collect::<Vec<_>>());
	// CRLF and noise before the header are dropped
	let mut noisy = vec!["Stcs".to_string()];
	noisy.extend(r.iter().map(|s| format!("{s}\r")));
	assert_eq!(parse_key_layout(&noisy).unwrap().lines, l.lines);
}

#[test]
fn g_reply_parser_anything_less_than_the_whole_reply_is_no_layout() {
	let r = reply();
	let keys = &r[1..r.len() - 1];
	let with = |parts: &[&[String]]| -> Vec<String> { parts.iter().flat_map(|p| p.iter().cloned()).collect() };
	let end = vec!["layout end".to_string()];
	let first = vec![r[0].clone()];
	assert!(parse_key_layout::<String>(&[]).is_none());
	assert!(parse_key_layout(&["Stcs", "hello"]).is_none());
	assert!(parse_key_layout(&r[..r.len() - 1]).is_none(), "no end");
	assert!(parse_key_layout(&with(&[&first, &keys[1..], &end])).is_none(), "a key missing");
	assert!(parse_key_layout(&with(&[&first, keys, &keys[..1], &end])).is_none(), "a key twice");
	let f: Vec<&str> = keys[0].split(' ').collect();
	let beyond = vec![format!("{} 99 {} {} {}", f[0], f[2], f[3], f[4])];
	assert!(parse_key_layout(&with(&[&first, &beyond, &keys[1..], &end])).is_none(), "a button beyond the count");
	let other: Vec<&str> = keys[1].split(' ').collect();
	let twice = vec![format!("{} {} {} {} {}", f[0], other[1], f[2], f[3], f[4])];
	assert!(parse_key_layout(&with(&[&first, &twice, &keys[1..], &end])).is_none(), "a button twice");
	let garbage = vec!["garbage".to_string()];
	assert!(parse_key_layout(&with(&[&first, &keys[..3], &garbage, &keys[3..], &end])).is_none(), "a line that is not a key");
}

#[test]
fn g_reply_parser_a_board_without_g_the_request_times_out_no_layout() {
	let m = ManualRuntime::new();
	let rt = m.rt();
	let c = StrisoClient::new(Rc::new(SilentTransport::default()), rt.clone());
	m.run(async move {
		c.connect().await.unwrap();
		let t0 = rt.now();
		assert!(c.get_key_layout().await.is_none());
		assert!(rt.now() - t0 < Duration::from_millis(2000));
		c.disconnect().await;
	});
}
