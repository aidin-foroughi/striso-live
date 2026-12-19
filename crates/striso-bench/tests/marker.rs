//! The latency marker: the PN table (against its LFSR and, when a firmware checkout has the
//! marker, against usb_audio_core.h), detection in quiet, in loud audio, after a fractional delay
//! (the passthrough's resampler), no false hits, and the console replies.
use std::f64::consts::PI;
use std::path::Path;

use regex::Regex;
use striso_bench::*;

fn music(frames: usize, level: f64) -> Vec<f32> {
	let mut x = vec![0f32; frames * 2];
	let mut s: i64 = 7;
	let mut rnd = || {
		s = (s * 1103515245 + 12345) & 0x7fffffff;
		s as f64 / 0x7fffffff as f64 - 0.5
	};
	for i in 0..frames {
		let t = i as f64 / 48000.0;
		let v = level * (0.5 * (2.0 * PI * 196.0 * t).sin() + 0.3 * (2.0 * PI * 293.7 * t).sin() + 0.2 * (2.0 * PI * 3520.0 * t).sin())
			+ 0.05 * rnd();
		x[2 * i] = v as f32;
		x[2 * i + 1] = (0.9 * v) as f32;
	}
	x
}

/// The firmware's table, when a checkout has it (None otherwise): STRISO_FW_DIR, or the firmware
/// next to this repository.
fn firmware_pn() -> Option<Vec<i32>> {
	let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
	let mut c = Vec::new();
	if let Ok(e) = std::env::var("STRISO_FW_DIR") {
		c.push(Path::new(&e).to_path_buf());
	}
	c.push(root.join("../striso-control-firmware"));
	c.push(root.join("../../../projects/striso/striso-control-firmware"));
	let re = Regex::new(r"ua_mark_pn\[UA_MARK_FRAMES\]\s*=\s*\{([^}]*)\}").expect("regex");
	for d in c {
		let Ok(t) = std::fs::read_to_string(d.join("src/usb/usb_audio_core.h")) else { continue };
		if let Some(m) = re.captures(&t) {
			return Some(m[1].split(',').map(|e| e.trim().parse().expect("a chip")).collect());
		}
	}
	None
}

#[test]
fn the_pn_is_the_lfsr_x5_x3_1_plus_one_chip_balanced_small_sidelobes() {
	assert_eq!(MARK_PN.to_vec(), mark_pn_from_lfsr());
	assert_eq!(MARK_PN.len(), MARK_FRAMES);
	assert!(MARK_PN.iter().sum::<i32>().abs() <= 2);
	let mut side = 0;
	for k in 1..MARK_FRAMES {
		let s: i32 = (0..MARK_FRAMES - k).map(|i| MARK_PN[i] * MARK_PN[i + k]).sum();
		side = side.max(s.abs());
	}
	assert!(side <= 5);
}

#[test]
fn the_pn_matches_the_firmware() {
	let Some(fw) = firmware_pn() else {
		println!("skipped: no firmware checkout with the marker (STRISO_FW_DIR, ../striso-control-firmware)");
		return;
	};
	assert_eq!(fw, MARK_PN.to_vec());
}

#[test]
fn found_exactly_in_silence_and_in_loud_audio_right_channel_only() {
	for level in [0.0, 0.4, 0.9] {
		let mut x = music(4800, level);
		write_marker(&mut x, 1234, 1, MARK_AMP);
		let h = find_marker(&channel_of(&x, 1), Find::default()).expect("found");
		assert!((h.at - 1234.0).abs() < 0.05, "{h}");
		assert!((h.score - 1.0).abs() < 1e-6, "{h}");
		assert!((h.amplitude - 0.1).abs() < 1e-6, "{h}");
		// the left channel never has it
		assert!(find_marker(&channel_of(&x, 0), Find::default()).is_none());
	}
}

#[test]
fn sixteen_bit_and_float_rounding_keep_it_exact_enough() {
	let mut x = music(2000, 0.4);
	write_marker(&mut x, 500, 1, 3277.0 / 32768.0);
	let h = find_marker(&channel_of(&x, 1), Find::default()).expect("found");
	assert!((h.at - 500.0).abs() < 0.05);
	assert!(h.score > 0.999);
}

#[test]
fn after_a_fractional_delay_resampled_it_is_found_to_a_fraction_of_a_frame() {
	for d in [0.25, 0.5, 0.8] {
		let mut src = vec![0f32; 4000 * 2];
		write_marker(&mut src, 1000, 1, MARK_AMP);
		let r = channel_of(&src, 1);
		// band-limited fractional delay: windowed sinc, 32 taps each side
		let mut y = vec![0f32; r.len()];
		for i in 40..r.len() - 40 {
			let mut acc = 0.0;
			for k in -32i64..=32 {
				let t = k as f64 - d;
				let sinc = if t == 0.0 { 1.0 } else { (PI * 0.94 * t).sin() / (PI * t) };
				let w = 0.5 + 0.5 * (PI * k as f64 / 33.0).cos();
				acc += r[(i as i64 - k) as usize] as f64 * sinc * w;
			}
			y[i] = acc as f32;
		}
		let h = find_marker(&y, Find::default()).expect("found");
		assert!((h.at - (1000.0 + d)).abs() < 0.35, "delay {d}: {h}");
		assert!(h.score > 0.85);
	}
}

#[test]
fn no_false_hit_in_10_s_of_music_and_noise_nor_in_a_full_scale_square_wave() {
	assert!(find_marker(&channel_of(&music(480000, 0.4), 1), Find::default()).is_none());
	let sq: Vec<f32> = (0..48000).map(|i| if (i / 7) % 2 == 0 { 0.1 } else { -0.1 }).collect();
	assert!(find_marker(&sq, Find::default()).is_none());
}

#[test]
fn the_level_gate_a_marker_at_full_scale_or_at_minus_40_dbfs_is_not_taken() {
	for amp in [1.0, 0.01] {
		let mut x = vec![0f32; 2000 * 2];
		write_marker(&mut x, 300, 1, amp);
		assert!(find_marker(&channel_of(&x, 1), Find::default()).is_none(), "amp {amp}");
	}
}

#[test]
fn search_window() {
	let mut x = vec![0f32; 3000 * 2];
	write_marker(&mut x, 2000, 1, MARK_AMP);
	let r = channel_of(&x, 1);
	assert!(find_marker(&r, Find { from: 0, to: Some(1500), ..Find::default() }).is_none());
	assert_eq!(find_marker(&r, Find { from: 1500, ..Find::default() }).expect("found").at, 2000.0);
}

#[test]
fn the_console_replies_parse() {
	let m = MarkerReply::parse(
		"usb audio marker 7: frame 1234 index 0 level 101 target 96, bus 2345 us after rx (rx frame 1232), right 32 frames -20 dBFS 24 bit",
	)
	.expect("a reply");
	assert_eq!(
		(m.seq, m.sent(), m.frame, m.index, m.level, m.target, m.bus_us, m.rx_frame, m.frames, m.bits),
		(7, true, Some(1234), Some(0), Some(101), Some(96), Some(2345), Some(1232), Some(32), Some(24))
	);
	assert_eq!(MarkerReply::parse("usb audio marker 8: lost (the host did not fetch its packet)").unwrap().status, "lost");
	assert_eq!(MarkerReply::parse("usb audio marker 9: not streaming").unwrap().status, "not streaming");
	assert_eq!(MarkerReply::parse("usb audio marker: busy").unwrap().status, "busy");
	assert!(MarkerReply::parse("usb audio target 96 frames (2000 us)").is_none());
	assert_eq!(parse_echo("usb audio echo: held 1234 us"), Some(1234));
	assert_eq!(parse_echo("usb audio marker 1: not streaming"), None);
}
