//! The protocol: command encoding, the binary stream framing, the text replies.
use std::cell::RefCell;
use std::rc::Rc;

use striso_proto::protocol::*;

/// The deterministic random source of the JS tests (an LCG on 32 bits).
fn rng(seed: u32) -> impl FnMut() -> f64 {
	let mut s = seed as u64;
	move || {
		s = (s.wrapping_mul(1664525).wrapping_add(1013904223)) & 0xffffffff;
		s as f64 / 4294967296.0
	}
}

fn ascii(s: &str) -> Vec<u8> {
	s.bytes().collect()
}

type Got = (Rc<RefCell<Vec<Vec<i32>>>>, Rc<RefCell<Vec<String>>>);

fn collected() -> (StreamParser, Got) {
	let messages: Rc<RefCell<Vec<Vec<i32>>>> = Rc::default();
	let lines: Rc<RefCell<Vec<String>>> = Rc::default();
	let (m, l) = (messages.clone(), lines.clone());
	let p = StreamParser::new(
		Box::new(move |src, id, v, n| {
			let mut x = vec![src as i32, id];
			x.extend_from_slice(&v[..n]);
			m.borrow_mut().push(x);
		}),
		Box::new(move |line| l.borrow_mut().push(line)),
	);
	(p, (messages, lines))
}

fn pow10(e: i32) -> f64 {
	let mut r = 1.0;
	for _ in 0..e.abs() {
		r *= 10.0;
	}
	if e < 0 { 1.0 / r } else { r }
}

#[test]
fn hex_float_parsing_matches_the_firmware_08lx_of_the_float_bits() {
	assert_eq!(hex_to_float("3f800000").unwrap(), 1.0);
	assert_eq!(hex_to_float("bf800000").unwrap(), -1.0);
	assert_eq!(hex_to_float("00000000").unwrap(), 0.0);
	assert_eq!(hex_to_float("40a00000").unwrap(), 5.0);
	assert_eq!(hex_to_float("3c23d70a").unwrap(), to_float32(0.01));
	assert_eq!(hex_to_float("3F800000").unwrap(), 1.0, "upper case");
	let nz = hex_to_float("80000000").unwrap();
	assert!(nz == 0.0 && nz.is_sign_negative());
	assert!(hex_to_float("7fc00000").unwrap().is_nan());
	assert_eq!(hex_to_float("7f800000").unwrap(), f64::INFINITY);
	assert!(hex_to_float("3f80000").is_err());
	assert!(hex_to_float("3f80000g").is_err());
	let mut r = rng(7);
	for _ in 0..1000 {
		let a = r() - 0.5;
		let e = (r() * 12.0 - 6.0).floor() as i32;
		let x = to_float32(a * pow10(e));
		assert_eq!(hex_to_float(&float_to_hex(x)).unwrap(), x);
	}
	assert_eq!(float_to_hex(0.2), "3e4ccccd");
	// the value the board means, not its bits widened: 0.328, and the same bits back
	assert_eq!(hex_to_float(&float_to_hex(0.328)).unwrap(), 0.328);
	assert_eq!(float_to_hex(hex_to_float("3ea7ef9e").unwrap()), "3ea7ef9e");
	assert_eq!(to_float32(0.1), 0.1);
	assert_eq!(float_to_hex(-24.0), "c1c00000");
}

#[test]
fn values_14_bit_round_trip_like_main_c_pack() {
	for v in -8192..=8191 {
		let e = encode14(v);
		assert!(e[0] < 0x80 && e[1] < 0x80);
		assert_eq!(decode14(e[0], e[1]), v);
	}
	assert_eq!(decode14(0x7f, 0x7f), -1);
	assert_eq!(decode14(0x3f, 0x7f), 8191);
	assert_eq!(decode14(0x40, 0x00), -8192);
}

#[test]
fn message_header_layout_0x80_src_3_count_then_id() {
	let m = encode_message_i(Src::Dis, 25, &[8191, -100, 0, 4000]);
	assert_eq!(m.len(), 10);
	assert_eq!(m[0], 0x84);
	assert_eq!(m[1], 25);
	let a = encode_message_i(Src::Accel, 8, &[1, 2, 3, 4, 5, 6, 7]);
	assert_eq!(a[0], 0x80 | (3 << 3) | 7);
	assert_eq!(encode_message_i(Src::Control, 1, &[1]), vec![0x91, 1, 0, 1]);
}

#[test]
fn stream_framing_with_text_interleaved_at_random_points_and_random_chunking() {
	let mut r = rng(42);
	let lines = [
		"voice 3 va:pad",
		"* 12 modal:wine glass",
		"params 0 va:pad 2",
		"0 gain level 3f000000 40a00000 40133333 0",
		"synth blocks 1526 avg 40210 peak 61002 budget 314572 cycles",
		"Q err 0 99",
		"",
	];
	for _round in 0..50 {
		let mut expected_msgs: Vec<Vec<i32>> = Vec::new();
		let mut expected_lines: Vec<String> = Vec::new();
		let mut bytes: Vec<u8> = Vec::new();
		let mut pending: Vec<u8> = Vec::new();
		for _k in 0..60 {
			if r() < 0.3 {
				let l = lines[(r() * lines.len() as f64).floor() as usize];
				expected_lines.push(l.to_string());
				pending.extend(ascii(&format!("{l}\r\n")));
			}
			let n = (r() * (pending.len() + 1) as f64).floor() as usize;
			bytes.extend_from_slice(&pending[..n]);
			pending = pending[n..].to_vec();
			let src = [Src::Dis, Src::Control, Src::Accel, Src::Sys][(r() * 4.0).floor() as usize];
			let count = if src == Src::Dis {
				4
			} else if src == Src::Accel {
				7
			} else {
				1
			};
			let vals: Vec<i32> = (0..count).map(|_| (r() * 16384.0).floor() as i32 - 8192).collect();
			let id = (r() * 128.0).floor() as i32;
			let mut e = vec![src as i32, id];
			e.extend(&vals);
			expected_msgs.push(e);
			bytes.extend(encode_message_i(src, id, &vals));
		}
		bytes.extend(&pending);
		let (mut p, (messages, got_lines)) = collected();
		let mut k = 0;
		while k < bytes.len() {
			let n = 1 + (r() * 64.0).floor() as usize;
			p.push(&bytes[k..(k + n).min(bytes.len())]);
			k += n;
		}
		assert_eq!(*messages.borrow(), expected_msgs);
		assert_eq!(*got_lines.borrow(), expected_lines);
		assert_eq!(p.stats.truncated, 0);
	}
}

#[test]
fn a_truncated_message_resyncs_at_the_next_header() {
	let (mut p, (messages, lines)) = collected();
	let a = encode_message_i(Src::Dis, 5, &[100, 200, 300, 400]);
	let b = encode_message_i(Src::Dis, 6, &[1, 2, 3, 4]);
	p.push(&a[..5]);
	p.push(&b);
	p.push(&ascii("ok\r\n"));
	assert_eq!(*messages.borrow(), vec![vec![0, 6, 1, 2, 3, 4]]);
	assert_eq!(*lines.borrow(), vec!["ok"]);
	assert_eq!(p.stats.truncated, 1);
}

/// The client drops the text before its connection began (reset) while the board may still be
/// streaming: a message under way goes on, its payload never becomes text (a junk first line read
/// as the board's version).
#[test]
fn a_reset_drops_the_text_so_far_but_not_a_message_under_way() {
	let (mut p, (messages, lines)) = collected();
	let a = encode_message_i(Src::Dis, 5, &[100, 10, 300, 400]);
	p.push(&ascii("half a li"));
	p.push(&a[..4]);
	p.reset();
	p.push(&a[4..]);
	p.push(&ascii("striso_control_v2\r\n"));
	assert_eq!(*messages.borrow(), vec![vec![0, 5, 100, 10, 300, 400]]);
	assert_eq!(*lines.borrow(), vec!["striso_control_v2"]);
}

/// A line longer than the parser keeps is dropped and counted, never handed on cut short.
#[test]
fn a_line_longer_than_max_line_is_dropped_whole() {
	let (mut p, (_, lines)) = collected();
	p.push(&vec![b'x'; MAX_LINE + 10]);
	p.push(&ascii("\r\nok\r\n"));
	assert_eq!(*lines.borrow(), vec!["ok"]);
	assert_eq!(p.stats.long_lines, 1);
}

#[test]
fn a_message_with_no_values_and_crlf_split_across_chunks() {
	let (mut p, (messages, lines)) = collected();
	p.push(&[0x80 | (4 << 3), 9]);
	p.push(&ascii("Stc"));
	p.push(&[0x73, 0x0d]);
	p.push(&[0x0a]);
	assert_eq!(*messages.borrow(), vec![vec![4, 9]]);
	assert_eq!(*lines.borrow(), vec!["Stcs"]);
}

#[test]
fn a_message_of_a_source_this_app_does_not_know_is_framed_and_counted_not_handed_on() {
	let (mut p, (messages, _)) = collected();
	p.push(&[0x80 | (7 << 3) | 1, 3, 0, 1]);
	p.push(&encode_message_i(Src::Control, 2, &[1]));
	assert_eq!(*messages.borrow(), vec![vec![Src::Control as i32, 2, 1]]);
	assert_eq!(p.stats.messages, 2);
}

#[test]
fn commands() {
	assert_eq!(command_char('V'), vec![0x53, 0x74, 0x63, 0x56]);
	assert_eq!(select_voice_command(3).unwrap(), vec![0x53, 0x74, 0x63, 0x57, 3, 0]);
	assert_eq!(select_voice_command(130).unwrap(), vec![0x53, 0x74, 0x63, 0x57, 130, 0], "past 0x80 + n");
	assert_eq!(select_voice_command(0x1234).unwrap(), vec![0x53, 0x74, 0x63, 0x57, 0x34, 0x12], "little endian");
	assert!(select_voice_command(-1).is_err());
	assert!(select_voice_command(0x10000).is_err());
	let q = set_param_command(Target::Fx, 7, 1.5);
	assert_eq!(q.len(), SET_PARAM_LENGTH);
	assert_eq!(q, vec![0x53, 0x74, 0x63, 0x51, 1, 7, 0x00, 0x00, 0xc0, 0x3f]);
	let many = pack_set_params(&(0..13).map(|i| ParamWrite::new(Target::Voice, i, i as f64)).collect::<Vec<_>>());
	assert_eq!(many.iter().map(Vec::len).collect::<Vec<_>>(), vec![60, 60, 10]);
	assert!(many.iter().all(|b| b.len() <= 64));
	assert_eq!(many[1][5], 6);
	assert_eq!(Cmd::params(Target::Touch), ascii("Stcg"));
	assert_eq!(Cmd::params(Target::Keys), ascii("Stck"));
}

#[test]
fn reply_parsers() {
	let v = parse_voice_line("* 12 modal:wine glass").unwrap();
	assert_eq!(
		(v.index, v.name.as_str(), v.current, v.engine.as_str(), v.preset.as_deref()),
		(12, "modal:wine glass", true, "modal", Some("wine glass"))
	);
	let s = parse_voice_line("  0 strisy").unwrap();
	assert_eq!((s.index, s.name.as_str(), s.current, s.engine.as_str(), s.preset.as_deref()), (0, "strisy", false, "strisy", None));
	assert!(parse_voice_line("3 gain level 3f000000 40a00000 40133333 0").is_none());
	assert_eq!(parse_voice_select("voice 4 va:lead"), Some(VoiceSelect { ok: true, index: 4, name: Some("va:lead".into()) }));
	assert_eq!(parse_voice_select("no voice 40"), Some(VoiceSelect { ok: false, index: 40, name: None }));
	let l = parse_load("synth blocks 1526 avg 31457 peak 62914 budget 314572 cycles").unwrap();
	assert_eq!(l.blocks, 1526);
	assert!((l.avg_pct() - 10.0).abs() < 0.01);
	assert!((l.peak_pct() - 20.0).abs() < 0.01);
	assert_eq!(
		parse_params_header("params 0 modal:wine glass 20"),
		Some(ParamsHeader { target: Target::Voice, name: "modal:wine glass".into(), count: 20 })
	);
	assert_eq!(parse_params_header("params 1 fx 0"), Some(ParamsHeader { target: Target::Fx, name: "fx".into(), count: 0 }));
	let p = parse_param_line("17 cut_env filter 00000000 42a00000 42380000 0").unwrap();
	assert_eq!(
		(p.index, p.name.as_str(), p.group.as_str(), p.min, p.max, p.value, p.kind),
		(17, "cut_env", "filter", 0.0, 80.0, 46.0, Kind::Continuous)
	);
	assert!(parse_param_line("17 cut_env filter 00000000 42a00000 4238000 0").is_none());
	assert_eq!(parse_q_err("Q err 0 99"), Some(QErr { target: Target::Voice, index: 99 }));
	assert_eq!(parse_version("striso_control_strisoboard_v2.2.4 0043002B STRISO").unwrap().fw, "strisoboard_v2.2.4");
	// another command's late reply is not a version
	for l in ["l0 123", "voice 3 bowed", "m ok 1 va 1.0 1", "", "Stcs"] {
		assert_eq!(parse_version(l), None, "{l}");
	}
}

#[test]
fn values_conform_like_apply_params_clamp_then_round_integer_and_on_off_kinds() {
	let mk = |min: f64, max: f64, kind: Kind, value: f64| Param::new(0, "x", "g", min, max, value, kind);
	let c = mk(0.0, 7.0, Kind::Integer, 3.0);
	assert_eq!(conform_value(&c, 2.5), 3.0);
	assert_eq!(conform_value(&c, 9.0), 7.0);
	assert_eq!(conform_value(&mk(-1.0, 1.0, Kind::Continuous, 0.0), 0.3), to_float32(0.3));
	assert_eq!(conform_value(&mk(-4.0, 4.0, Kind::Integer, 0.0), -2.5), -3.0);
	assert_eq!(conform_value(&mk(0.0, 1.0, Kind::OnOff, 1.0), f64::NAN), 1.0);
}
