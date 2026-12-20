//! The live state (the keys and the motion as the stream reports them, for the board view): frames
//! as the firmware sends them, the key layout as it reports it (striso-proto's fixtures).
#[path = "../../striso-proto/tests/support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::rc::Rc;

use live_core::live_state::*;
use striso_proto::layout::KeyLayout;
use striso_proto::protocol::{ACC_PER_G, GYRO_FULL, Idc, Src, StreamParser, encode_message_i};
use support::fixture_key_layout;

/// The key at 0 0 (D4).
fn d_key(l: &KeyLayout) -> i32 {
	l.keys.iter().find(|k| k.c0 == 0 && k.c1 == 0).expect("D4").id
}

fn frame(live: &mut LiveState, id: i32, pres: i32, vpres: i32, x: i32, y: i32, t: f64) {
	live.apply(Src::Dis, id, &[pres, vpres, x, y], 4, t);
}

#[test]
fn live_state_idle_frames_with_pressure_noise_never_light_a_key_or_throw_a_ring() {
	let layout = fixture_key_layout();
	let ids = layout.key_ids.clone();
	let mut live = LiveState::new(Some(layout));
	let mut s: i64 = 3;
	let mut r = || {
		s = (s * 16807) % 2147483647;
		s as f64 / 2147483647.0
	};
	for k in 0..5000 {
		let id = ids[(r() * ids.len() as f64).floor() as usize];
		let pres = if r() < 0.3 { (r() * 31.0).floor() as i32 } else { 0 };
		let (vp, x, y) =
			(((r() - 0.5) * 400.0).floor() as i32, ((r() - 0.5) * 4000.0).floor() as i32, ((r() - 0.5) * 4000.0).floor() as i32);
		frame(&mut live, id, pres, vp, x, y, k as f64 * 2.0);
	}
	assert_eq!(live.active_count(), 0);
	assert!(live.pres.iter().all(|&p| p == 0.0));
	assert!(live.x.iter().all(|&p| p == 0.0) && live.y.iter().all(|&p| p == 0.0));
	assert!(live.strike_t.iter().all(|&t| t < 0.0));
	assert!(live.release_t.iter().all(|&t| t < 0.0));
	assert_eq!(live.messages, 5000);
}

#[test]
fn live_state_a_press_turns_on_above_the_threshold_holds_through_small_dips_and_releases_at_zero() {
	let layout = fixture_key_layout();
	let d = d_key(&layout);
	let mut live = LiveState::new(Some(layout));
	let on = (ON_LEVEL * 8191.0).ceil() as i32;
	frame(&mut live, d, on + 200, 3000, 100, -200, 10.0);
	assert_eq!(live.active_count(), 1);
	assert_eq!(live.strike_t[d as usize], 10.0);
	frame(&mut live, d, 20, 0, 0, 0, 20.0);
	assert_eq!(live.down[d as usize], 1);
	assert_eq!(live.strike_t[d as usize], 10.0, "no second strike");
	frame(&mut live, d, 0, -800, 0, 0, 30.0);
	assert_eq!(live.down[d as usize], 0);
	assert_eq!(live.release_t[d as usize], 30.0);
	frame(&mut live, d, 3, 0, 0, 0, 40.0);
	assert_eq!(live.down[d as usize], 0);
}

#[test]
fn live_state_motion_frames_as_the_lsm6dsl_path_sends_them_1024_per_g_8192_is_500_dps() {
	let (ax, ay, az, gx, gy, gz) = (1638i32, -3277i32, 16384i32, 6554i32, 0i32, -32768i32);
	let sh = |v: i32| v >> 2;
	let abs_g = (((ax * ax + ay * ay + az * az) as f64).sqrt()) / 16384.0;
	let vals = [sh(ax / 4), sh(ay / 4), sh(az / 4), sh((abs_g * 32768.0 / 8.0).trunc() as i32), sh(gx), sh(gy), sh(gz)];
	let live = Rc::new(RefCell::new(LiveState::new(Some(fixture_key_layout()))));
	let bytes = encode_message_i(Src::Accel, 8, &vals);
	assert_eq!((bytes[0] >> 3) & 0x0f, Src::Accel as u8);
	let l = live.clone();
	StreamParser::new(Box::new(move |src, id, v, n| l.borrow_mut().apply(src, id, v, n, 5.0)), Box::new(|_| {})).push(&bytes);
	let m = live.borrow().motion;
	assert!((m.az - 1.0).abs() < 0.002);
	assert!((m.ax - 0.1).abs() < 0.002);
	assert!((m.ay + 0.2).abs() < 0.002);
	assert!((m.abs - abs_g).abs() < 0.002);
	assert!((m.gx * 500.0 - 100.0).abs() < 0.2);
	assert_eq!(m.gz, -1.0);
	assert_eq!(ACC_PER_G, 1024);
	assert_eq!(GYRO_FULL, 8192);
}

#[test]
fn live_state_transposition_as_the_board_reports_it_no_guess_from_the_octave_buttons() {
	let mut live = LiveState::new(Some(fixture_key_layout()));
	let ctl = |live: &mut LiveState, id: i32, v: i32| live.apply(Src::Control, id, &[v], 1, 1.0);
	ctl(&mut live, Idc::OCT_UP, 1);
	ctl(&mut live, Idc::OCT_UP, 0);
	assert_eq!(live.transpose, 0, "the buttons alone say nothing: the board reports it");
	// the board's spelling as it says it (StcY spell): the app models none of it
	live.set_transpose(1, -5);
	assert_eq!((live.transpose, live.transpose_fifths), (1, -5));
	let l = fixture_key_layout();
	let d = l.keys.iter().find(|k| k.c0 == 0 && k.c1 == 0).unwrap().id;
	assert_eq!(l.note_name(d, live.transpose, live.transpose_fifths).unwrap().full, "E♭4");
	live.reset_transpose();
	assert_eq!((live.transpose, live.transpose_fifths), (0, 0));
}
