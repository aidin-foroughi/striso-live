//! The virtual board's audio: a key sounds and a parameter
//! changes the render (the engines' renders against their goldens are the firmware's own virtual
//! tests); MIDI 1.0 and MIDI 2.0 notes through the board's USB MIDI in sound and stop.
mod support;

use striso_proto::protocol::{Target, set_param_command};
use striso_virtual::VirtualBoard;

fn rms(x: &[f32]) -> f64 {
	if x.is_empty() {
		return 0.0;
	}
	(x.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / x.len() as f64).sqrt()
}

fn board() -> VirtualBoard {
	VirtualBoard::new(&support::library(), striso_virtual::BoardOptions::default()).expect("a board")
}

#[test]
fn a_voice_and_a_key_the_usb_audio_is_finite_and_sounds_silent_before_and_after() {
	let _g = support::serial();
	need_library!();
	let b = board();
	assert!(b.select_voice(15)); // bowed:violin
	b.render(4800).unwrap();
	let before = b.render(9600).unwrap();
	b.inject_key(30, 4000, 3000, 0, 0);
	let mut on = Vec::new();
	for i in 0..50 {
		b.inject_key(30, 4000 + 40 * i, 100, 0, 0);
		on.extend(b.render(480).unwrap());
	}
	b.inject_key(30, 0, -2000, 0, 0);
	b.render(48000 * 4).unwrap();
	let after = b.render(9600).unwrap();
	assert!(on.iter().all(|v| v.is_finite()));
	assert!(rms(&before) < 1e-4);
	assert!(rms(&on) > 1e-3);
	assert!(rms(&after) < 1e-4);
	b.dispose();
}

#[test]
fn a_midi_note_through_the_boards_usb_midi_in_sounds_and_stops() {
	let _g = support::serial();
	need_library!();
	let b = board();
	assert!(b.select_voice(15)); // bowed:violin
	b.render(4800).unwrap();
	let before = b.render(9600).unwrap();
	// MPE as a Striso sends it: channel pressure first, then the note-on, on member channel 2
	assert!(b.midi_write(&[0x0D, 0xD1, 70, 0, 0x09, 0x91, 62, 90]));
	let mut on = Vec::new();
	for _ in 0..50 {
		on.extend(b.render(480).unwrap());
	}
	assert!(b.state().controls.iter().any(|c| c[1] > 0.0), "a voice has the note's pressure");
	assert!(b.midi_write(&[0x08, 0x81, 62, 40]));
	b.render(48000 * 4).unwrap();
	let after = b.render(9600).unwrap();
	assert!(rms(&before) < 1e-4);
	assert!(rms(&on) > 1e-3, "the note sounds");
	assert!(rms(&after) < 1e-4, "and stops after its note-off");
	println!("MIDI note: rms {:.2e} before, {:.2e} held, {:.2e} after", rms(&before), rms(&on), rms(&after));
	b.dispose();
}

#[test]
fn a_midi_2_note_through_sv_ump_write_reaches_a_voice_and_sounds_and_stops() {
	let _g = support::serial();
	need_library!();
	let b = board();
	assert!(b.select_voice(15)); // bowed:violin
	b.render(4800).unwrap();
	let before = b.render(9600).unwrap();
	// UMP type 4 (MIDI 2.0 channel voice), group 0, channel 1 (the first MPE member): channel
	// pressure (32 bit) at about 55%, then a note-on, note 62, velocity 0xB000 of 0xFFFF
	let press = [0x40D10000u32, 0x8CCCCCCC];
	let on = [0x40913E00u32, 0xB0000000];
	let off = [0x40813E00u32, 0x50000000];
	assert_eq!(b.ump_write(&[press[0], press[1], on[0], on[1]]), 4);
	let mut held = Vec::new();
	for _ in 0..50 {
		held.extend(b.render(480).unwrap());
	}
	assert!(b.state().controls.iter().any(|c| c[1] > 0.0), "a voice has the note's pressure");
	assert_eq!(b.ump_write(&off), 2);
	b.render(48000 * 4).unwrap();
	let after = b.render(9600).unwrap();
	assert!(rms(&before) < 1e-4);
	assert!(rms(&held) > 1e-3, "the note sounds");
	assert!(rms(&after) < 1e-4, "and stops after its note-off");
	println!("UMP note: rms {:.2e} before, {:.2e} held, {:.2e} after", rms(&before), rms(&held), rms(&after));
	b.dispose();
}

#[test]
fn a_parameter_change_alters_the_render_the_same_inputs_render_the_same() {
	let _g = support::serial();
	need_library!();
	let take = |gain: Option<f64>| -> Vec<f32> {
		let b = board();
		b.select_voice(1); // va:classic
		b.render(2400).unwrap();
		if let Some(g) = gain {
			let cmd = set_param_command(Target::Voice, 0, g);
			assert_eq!(b.console_write(&cmd, 0), cmd.len() as isize);
		}
		b.render(480).unwrap();
		b.inject_key(30, 5000, 2000, 0, 0);
		let out = b.render(24000).unwrap();
		b.dispose();
		out
	};
	let (plain, again, louder) = (take(None), take(None), take(Some(4.0)));
	assert_eq!(again, plain);
	assert_ne!(louder, plain);
	assert!(rms(&louder) > 1.5 * rms(&plain));
}

#[test]
fn a_disposed_board_answers_as_one_off_the_bus() {
	let _g = support::serial();
	need_library!();
	let b = board();
	assert!(b.attached());
	let other = b.clone();
	b.dispose();
	assert!(other.disposed());
	assert!(!other.attached());
	assert_eq!(other.console_read(), None);
	assert_eq!(other.console_write(b"Stcs", 0), -1);
	assert!(other.render(10).is_err());
	other.dispose();
}
