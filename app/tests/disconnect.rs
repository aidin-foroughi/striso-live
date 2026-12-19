//! The user's reports: "Disconnect doesn't actually disconnect", "while disconnected, Through PC is
//! still on and it works", "the connection status is wrong". After Disconnect nothing may run: no
//! USB transport open, no audio device, no MIDI input, no virtual board, no timer or poller. Through
//! PC plays only while a Striso session is live. The Striso on USB and Virtual are the virtual board
//! (the real firmware); fake audio, fake MIDI, fake time for the app, real time for the board
//! between the app's steps (Rig::pass). (disconnect_test.dart)
mod support;

use striso_audio::MidiBackend;
use striso_live::controller::Dot;
use striso_live::session::{Mode, Res};
use support::*;

/// Nothing of the session is left: the assertion of the user's report.
fn expect_nothing_runs(r: &Rig, when: &str) {
	let usb = r.usb.as_ref().expect("the USB rig");
	assert_eq!(usb.open(), 0, "no USB transport open {when}");
	assert!(r.ctl.client().is_none());
	assert!(r.ctl.virtual_rt.instrument().is_none(), "no virtual board runs {when}");
	assert!(!r.audio.any_open(), "no audio device open {when}");
	assert!(!r.audio.last().run, "the audio engine asked to close everything {when}");
	assert!(!r.ctl.audio.ticking(), "the audio engine's timer stopped {when}");
	assert!(r.midi.devices().iter().all(|d| !d.open || d.is_virtual), "no MIDI input open {when}");
	assert!(!r.ctl.midi.as_ref().expect("MIDI").running());
	assert!(r.ctl.session.resources.is_empty(), "still running: {} {when}", r.ctl.session.resources);
	assert_eq!(r.m.pending_timers(), 0, "no timer at all {when}");
}

fn rig(lib: std::path::PathBuf, through: bool) -> Rig {
	Rig::new(lib, RigOptions { usb: true, disconnected: true, through, ..RigOptions::default() })
}

#[test]
fn disconnect_ends_everything_and_connect_brings_it_back() {
	let Some(lib) = need_virtual("disconnect") else { return };
	let r = rig(lib, true);
	let ctl = r.ctl.clone();
	r.start();
	r.pass(2000);
	// not connected: Through PC is on, but nothing plays
	assert!(ctl.state().is_idle());
	assert!(!r.audio.any_open(), "Through PC without a session plays nothing");
	r.connect_striso();
	r.pass(200);
	assert_eq!(ctl.status(), "Connected");
	assert_eq!(r.usb.as_ref().unwrap().open(), 1);
	assert!(r.audio.last().run);
	assert!(r.audio.last().monitor, "Through PC plays while the Striso is connected");
	assert!(r.audio.any_open());
	for n in [Res::CONSOLE, Res::LOAD_POLL, Res::AUDIO_INPUT] {
		assert!(ctl.session.resources.has(n), "{n} runs");
	}
	assert!(ctl.sound_line().starts_with("Striso · Through PC"), "{}", ctl.sound_line());

	r.disconnect();
	assert!(ctl.state().is_idle());
	assert!(ctl.status().starts_with("Disconnected"));
	assert_eq!(ctl.dot(), Dot::Off);
	assert_eq!(ctl.connect_label(), "", "nothing to end; the segments and the start screen act");
	assert!(ctl.sound_line().is_empty());
	expect_nothing_runs(&r, "after Disconnect");
	assert!(ctl.audio.through(), "the choice is kept for the next session");

	// Connect: all of it again, as the user left it
	r.connect_striso();
	r.pass(200);
	assert!(r.audio.last().monitor);
	assert!(r.audio.any_open());
	r.disconnect();
	expect_nothing_runs(&r, "after the second Disconnect");
	r.finish();
}

#[test]
fn unplugged_through_pc_closes_at_once_and_replugged_it_comes_back() {
	let Some(lib) = need_virtual("unplugged") else { return };
	let r = rig(lib, true);
	let ctl = r.ctl.clone();
	r.start();
	r.connect_striso();
	r.pass(200);
	assert!(r.audio.any_open());
	let usb = r.usb.clone().unwrap();
	pull_cable(&usb);
	r.until("unplugged", 3000, || ctl.status() == "Unplugged");
	assert!(!r.audio.any_open(), "no Striso, no Through PC");
	assert!(ctl.session.resources.has(Res::PRESENCE), "it waits for the Striso to come back");
	r.until("the board restarted", 8000, || usb.board.attached());
	usb.present.set(true);
	r.until("live again", 12000, || ctl.state().live());
	r.live();
	r.pass(200);
	assert!(r.audio.any_open());
	r.disconnect();
	expect_nothing_runs(&r, "after the replug");
	r.finish();
}

#[test]
fn virtual_output_and_midi_run_only_while_it_is_live() {
	let Some(lib) = need_virtual("virtual") else { return };
	let r = rig(lib, false);
	let ctl = r.ctl.clone();
	r.midi.plug("ls", Some("LinnStrument MIDI"), "");
	ctl.midi.as_ref().unwrap().select("ls", true);
	r.start();
	r.play_virtual();
	r.pass(200);
	assert_eq!(ctl.mode(), Some(Mode::Virtual));
	assert!(r.audio.last().output_only, "Virtual plays to the output with Through PC off");
	assert!(r.audio.any_open());
	assert_eq!(r.usb.as_ref().unwrap().open(), 0, "Virtual holds no USB session");
	assert!(ctl.midi.as_ref().unwrap().running());
	assert!(r.midi.devices().iter().any(|d| d.id == "ls" && d.open));
	assert!(ctl.sound_line().contains("input: LinnStrument MIDI"), "{}", ctl.sound_line());
	r.disconnect();
	expect_nothing_runs(&r, "after Virtual");
	r.finish();
}

#[test]
fn switching_modes_is_a_full_teardown() {
	let Some(lib) = need_virtual("switching") else { return };
	let r = rig(lib, true);
	let ctl = r.ctl.clone();
	r.start();
	r.connect_striso();
	r.pass(200);
	assert!(r.audio.last().monitor);
	r.act(|c| async move { c.set_mode(Mode::Virtual).await });
	r.until("Virtual plays", 15000, || ctl.mode() == Some(Mode::Virtual) && ctl.state().live() && !ctl.st().lists_loading);
	r.pass(200);
	assert_eq!(r.usb.as_ref().unwrap().open(), 0, "the Striso session ended");
	assert!(r.audio.last().output_only);
	assert_eq!(r.audio.last().input, "", "the Striso's audio input is closed");
	r.act(|c| async move { c.set_mode(Mode::Striso).await });
	r.until("the Striso plays", 15000, || ctl.mode() == Some(Mode::Striso) && ctl.state().live() && !ctl.st().lists_loading);
	r.pass(200);
	assert!(ctl.virtual_rt.instrument().is_none(), "Virtual stopped");
	assert_eq!(r.usb.as_ref().unwrap().open(), 1);
	assert!(r.audio.last().monitor);
	r.disconnect();
	expect_nothing_runs(&r, "after the switches");
	r.finish();
}
