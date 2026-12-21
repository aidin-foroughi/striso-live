//! The Through PC state machine against the fake backend on a fake clock: finding the Striso,
//! replugs, older firmware, choices, output trouble, macOS permission and recording.
mod support;

use std::collections::HashMap;
use std::path::MAIN_SEPARATOR as SEP;

use serde_json::json;
use striso_audio::*;
use support::{Rig, RigOptions, at};

fn striso() -> AudioDevice {
	FakeAudioBackend::striso()
}

fn close(a: f64, b: f64, e: f64) -> bool {
	(a - b).abs() <= e
}

// ------------------------------------------------------------------------ pickInput

#[test]
fn pick_input_the_usb_vid_pid_match_wins_over_names() {
	let l = [AudioDevice::new("Striso Synth (an old name)"), AudioDevice::new("Line In (USB Audio Device)").striso()];
	assert_eq!(pick_input(&l, None).unwrap().name, "Line In (USB Audio Device)");
}

#[test]
fn pick_input_by_name_striso_synth_in_any_case_then_any_striso() {
	assert_eq!(
		pick_input(&[AudioDevice::new("Microphone (Yeti)"), AudioDevice::new("Line (STRISO SYNTH)")], None).unwrap().name,
		"Line (STRISO SYNTH)"
	);
	assert_eq!(
		pick_input(&[AudioDevice::new("Striso MIDI"), AudioDevice::new("Line (Striso Synth)")], None).unwrap().name,
		"Line (Striso Synth)"
	);
	assert_eq!(pick_input(&[AudioDevice::new("Microphone"), AudioDevice::new("Striso")], None).unwrap().name, "Striso");
}

#[test]
fn pick_input_no_striso_nothing_never_another_microphone() {
	assert!(pick_input(&[AudioDevice::new("Microphone (USB Audio)").default_device()], None).is_none());
	assert!(pick_input(&[], None).is_none());
}

#[test]
fn pick_input_a_chosen_input_by_its_exact_name_or_nothing() {
	let l = [AudioDevice::new("Microphone (USB Audio)"), striso()];
	assert_eq!(pick_input(&l, Some("Microphone (USB Audio)")).unwrap().name, "Microphone (USB Audio)");
	assert!(pick_input(&l, Some("Microphone")).is_none());
}

// ------------------------------------------------------------------------ AudioPrefs

#[test]
fn prefs_defaults_off_the_striso_the_default_output_auto_minus_6_db_exclusive_input_a_shared_output() {
	let p = AudioPrefs::default();
	assert!(!p.through);
	assert_eq!(p.input, None);
	assert_eq!(p.output, None);
	assert_eq!(p.period, AudioPrefs::AUTO);
	assert_eq!(p.gain_db, -6.0);
	assert!(p.exclusive);
	assert!(!p.exclusive_output);
	assert!(p.is_auto());
}

#[test]
fn prefs_settings_from_before_auto_auto_from_then_on_the_size_chosen() {
	let old = AudioPrefs::from_json(&json!({"through": true, "period": 64}));
	assert_eq!((old.period, old.through), (AudioPrefs::AUTO, true));
	let v2 = AudioPrefs::from_json(&json!({"v": 2, "period": 64}));
	assert_eq!(v2.period, 64);
	// (a JSON object's keys are strings: the Dart test's non-string key 7 has no counterpart)
	let mem = AudioPrefs::from_json(&json!({
		"v": 2,
		"auto": {"dock|exclusive": {"stable": 128, "failed": 64, "failedAt": 1000, "floor": 9999}},
	}));
	assert_eq!(mem.auto_memory.keys().collect::<Vec<_>>(), vec!["dock|exclusive"]);
	use chrono::TimeZone;
	assert_eq!(
		mem.auto_memory["dock|exclusive"],
		AutoMemory { stable: Some(128), failed: Some(64), failed_at: chrono::Local.timestamp_millis_opt(1000).single(), floor: None }
	);
	assert_eq!(AudioPrefs::from_json(&mem.to_json()), mem);
}

#[test]
fn prefs_settings_before_3_exclusive_input_back_on_once_with_a_note_from_3_the_choice_stands() {
	let old = json!({"v": 2, "through": true, "period": 64, "exclusive": false, "exclusiveOutput": true});
	assert!(AudioPrefs::from_json(&old).exclusive);
	assert!(AudioPrefs::repair_note(&old).unwrap().contains("exclusive input was off"));
	let saved = AudioPrefs::from_json(&old).to_json();
	assert_eq!(saved["v"], json!(AudioPrefs::VERSION));
	assert_eq!(AudioPrefs::repair_note(&saved), None);
	assert!(!AudioPrefs::from_json(&json!({"v": 3, "exclusive": false})).exclusive);
	assert_eq!(AudioPrefs::repair_note(&json!({"v": 3, "exclusive": false, "exclusiveOutput": false})), None);
	assert_eq!(AudioPrefs::repair_note(&json!({"v": 2, "exclusive": true, "exclusiveOutput": false})), None);
	assert_eq!(AudioPrefs::repair_note(&serde_json::Value::Null), None);
}

#[test]
fn prefs_settings_before_4_the_output_shared_once_with_a_note_from_4_an_opt_in_that_stands() {
	for old in [json!({"v": 3, "exclusiveOutput": true}), json!({"v": 2}), json!({"through": true})] {
		assert!(!AudioPrefs::from_json(&old).exclusive_output, "{old}");
		assert!(AudioPrefs::repair_note(&old).unwrap().contains("the output is shared now"), "{old}");
	}
	let saved = AudioPrefs::from_json(&json!({"v": 3, "exclusiveOutput": true})).to_json();
	assert_eq!((saved["v"].clone(), saved["exclusiveOutput"].clone()), (json!(4), json!(false)));
	assert_eq!(AudioPrefs::repair_note(&saved), None);
	assert!(AudioPrefs::from_json(&json!({"v": 4, "exclusiveOutput": true})).exclusive_output, "turned on by the user");
	assert!(!AudioPrefs::from_json(&json!({"v": 4})).exclusive_output);
	assert_eq!(AudioPrefs::repair_note(&json!({"v": 4, "exclusiveOutput": true})), None);
}

#[test]
fn prefs_json_round_trip() {
	let p = AudioPrefs {
		through: true,
		input: Some("Line (X)".into()),
		output: Some("Speakers (Y)".into()),
		period: 64,
		gain_db: -12.5,
		exclusive: false,
		exclusive_output: true,
		exclusive_output_noted: true,
		..AudioPrefs::default()
	};
	assert_eq!(AudioPrefs::from_json(&p.to_json()), p);
	assert_eq!(AudioPrefs::from_json(&AudioPrefs::default().to_json()), AudioPrefs::default());
}

#[test]
fn prefs_bad_values_from_disk_fall_back() {
	let p = AudioPrefs::from_json(&json!({"v": 2, "through": "yes", "period": 100, "gainDb": 50, "input": "", "exclusive": 0}));
	assert!(!p.through);
	assert_eq!(p.period, AudioPrefs::AUTO);
	assert_eq!(p.gain_db, AudioPrefs::MAX_DB);
	assert_eq!(p.input, None);
	assert!(p.exclusive);
	assert_eq!(AudioPrefs::from_json(&json!("nonsense")), AudioPrefs::default());
	assert_eq!(AudioPrefs::from_json(&serde_json::Value::Null), AudioPrefs::default());
}

#[test]
fn prefs_a_struct_update_clears_a_choice_with_none() {
	let p = AudioPrefs { input: Some("A".into()), output: Some("B".into()), ..AudioPrefs::default() };
	assert_eq!(AudioPrefs { input: None, ..p.clone() }.input, None);
	assert_eq!(AudioPrefs { through: true, ..p }.input.as_deref(), Some("A"));
}

#[test]
fn prefs_gain_db_to_linear_the_bottom_is_silence() {
	assert_eq!(gain_of(0.0), 1.0);
	assert!(close(gain_of(-6.0), 0.501, 0.001));
	assert!(close(gain_of(6.0), 1.995, 0.001));
	assert_eq!(gain_of(AudioPrefs::MIN_DB), 0.0);
}

#[test]
fn recording_names_have_no_colons() {
	assert_eq!(recording_name(at(2026, 1, 2, 3, 4, 5)), "Striso 2026-01-02 03.04.05.wav");
}

// ------------------------------------------------------------------------ ThroughPc

#[test]
fn off_by_default_the_audio_system_is_not_even_started() {
	let r = Rig::new(AudioPrefs::default());
	r.run(500);
	assert_eq!(r.pc.state(), ThroughState::Off);
	assert!(!r.fake.s().inited);
	assert!(r.fake.configs().is_empty());
}

#[test]
fn turning_on_finds_the_striso_by_vid_pid_and_plays_it_to_the_default_output() {
	let r = Rig::new(AudioPrefs::default());
	r.pc.set_through(true);
	r.run(300);
	assert_eq!(
		r.fake.last(),
		AudioConfig {
			run: true,
			input: striso().name,
			output: String::new(),
			period: AutoBuffer::SAFE,
			monitor: true,
			exclusive: true,
			..AudioConfig::default()
		}
	);
	assert!(!r.fake.last().exclusive_output, "shared by default: the Windows volume applies");
	assert_eq!(r.pc.state(), ThroughState::Running);
	assert!(r.pc.playing());
	let m = r.pc.message();
	assert!(m.contains("Playing through the computer"), "{m}");
	assert!(m.contains("48 kHz"), "{m}");
	assert!(m.contains("24-bit"), "{m}");
	assert!(!r.pc.live_line().contains("exclusive output"));
	assert_eq!(r.pc.dropout_line(), "no dropouts in the last minute");
	assert_eq!(r.pc.tone(), Tone::Ok);
	assert!(r.last_saved().through);
	assert!(close(r.fake.s().gain, gain_of(-6.0), 1e-9));
	r.pc.set_gain_db(-20.0);
	r.run(50);
	assert!(close(r.fake.s().gain, 0.1, 1e-9));
}

#[test]
fn what_was_granted_not_what_was_asked_both_sides_a_refused_exclusive_mode_said_so() {
	let r = Rig::new(AudioPrefs { through: true, period: 128, exclusive_output: true, ..AudioPrefs::default() });
	r.run(300);
	assert_eq!(r.pc.granted_line(), "Input: exclusive, 24-bit, 128 frames (2.7 ms) · Output: exclusive, 128 frames (2.7 ms)");
	drop(r);
	let r = Rig::with(
		RigOptions {
			prefs: AudioPrefs { through: true, period: 128, exclusive: false, exclusive_output: true, ..AudioPrefs::default() },
			..RigOptions::default()
		},
		|f| f.s().exclusive_busy = true,
	);
	r.run(300);
	assert_eq!(
		r.pc.granted_line(),
		"Input: shared, float, 480 frames (10.0 ms) · Output: shared (exclusive not granted), 128 frames (2.7 ms)"
	);
	r.pc.set_through(false);
	r.run(300);
	assert_eq!(r.pc.granted_line(), "");
}

#[test]
fn remembered_on_starts_by_itself() {
	let r = Rig::new(AudioPrefs { through: true, exclusive_output_noted: true, ..AudioPrefs::default() });
	r.run(300);
	assert_eq!(r.pc.state(), ThroughState::Running);
	assert!(r.saved.borrow().is_empty());
}

#[test]
fn turning_off_closes_everything() {
	let r = Rig::new(AudioPrefs { through: true, ..AudioPrefs::default() });
	r.run(300);
	r.pc.set_through(false);
	r.run(100);
	assert!(!r.fake.last().run);
	assert_eq!(r.pc.state(), ThroughState::Off);
	assert!(!r.last_saved().through);
}

#[test]
fn a_replug_missing_while_gone_back_by_itself_once_listed_again() {
	let r = Rig::new(AudioPrefs { through: true, ..AudioPrefs::default() });
	r.run(300);
	let sent = r.fake.configs().len();
	r.fake.unplug();
	r.run(5000);
	assert_eq!(r.pc.state(), ThroughState::Missing);
	assert_eq!(r.pc.tone(), Tone::Problem);
	assert!(r.pc.message().contains("comes back by itself"));
	assert_eq!(r.fake.configs().len(), sent, "nothing to open while the input is not listed");
	r.fake.plug();
	r.run(2500);
	assert_eq!(r.pc.state(), ThroughState::Running);
	assert_eq!(r.fake.configs().len(), sent + 1);
	assert_eq!(r.fake.last(), r.fake.configs()[sent - 1]);
}

#[test]
fn lost_but_still_listed_the_board_restarting_retried_until_it_opens() {
	let r = Rig::new(AudioPrefs { through: true, ..AudioPrefs::default() });
	r.run(300);
	r.fake.s().fail_open = true;
	r.fake.lose();
	r.run(2000);
	assert_eq!(r.pc.state(), ThroughState::Failed);
	let n = r.fake.configs().len();
	r.run(3500);
	assert!(r.fake.configs().len() > n, "retries every 3 s");
	r.fake.s().fail_open = false;
	r.run(3500);
	assert_eq!(r.pc.state(), ThroughState::Running);
}

#[test]
fn the_board_on_usb_without_an_audio_input_older_firmware_said_plainly() {
	let r = Rig::with(RigOptions::default(), |f| f.s().inputs = vec![AudioDevice::new("Microphone (USB Audio)").default_device()]);
	r.pc.set_through(true);
	r.run(3000);
	assert_eq!(r.pc.state(), ThroughState::Searching, "Windows needs a moment to add the endpoint");
	r.run(5000);
	assert_eq!(r.pc.state(), ThroughState::NoUsbAudio);
	assert!(r.pc.message().contains("no USB audio"));
	assert!(r.fake.configs().is_empty(), "never another microphone");
	// the board goes away: just looking
	r.board.set(false);
	r.run(200);
	assert_eq!(r.pc.state(), ThroughState::Searching);
	assert!(r.pc.message().contains("plug in the Striso"));
}

#[test]
fn a_chosen_input_that_is_not_connected() {
	let r = Rig::new(AudioPrefs::default());
	r.pc.set_input(Some("Line (Other Interface)"));
	r.pc.set_through(true);
	r.run(500);
	assert_eq!(r.pc.state(), ThroughState::Missing);
	assert!(r.pc.message().contains("“Line (Other Interface)” is not connected"));
	r.pc.set_input(Some("Microphone (USB Audio)"));
	r.run(200);
	assert_eq!(r.fake.last().input, "Microphone (USB Audio)");
	assert_eq!(r.pc.state(), ThroughState::Running);
}

#[test]
fn a_chosen_output_that_is_gone_the_default_plays_with_a_note() {
	let r = Rig::new(AudioPrefs { through: true, output: Some("Headphones (Bluetooth)".into()), ..AudioPrefs::default() });
	r.run(300);
	assert_eq!(r.fake.last().output, "");
	assert_eq!(r.pc.state(), ThroughState::Running);
	assert!(r.pc.output_note().unwrap().contains("not connected: playing to the default output"));
	r.pc.set_output(Some("Headphones (USB)"));
	r.run(100);
	assert_eq!(r.fake.last().output, "Headphones (USB)");
	assert_eq!(r.pc.output_note(), None);
}

#[test]
fn the_output_fails_the_input_keeps_running_the_output_is_retried() {
	let r = Rig::with(RigOptions { prefs: AudioPrefs { through: true, ..AudioPrefs::default() }, ..RigOptions::default() }, |f| {
		f.s().fail_output = true
	});
	r.run(300);
	assert_eq!(r.pc.state(), ThroughState::Running);
	assert!(!r.pc.playing());
	assert!(r.pc.output_note().unwrap().contains("would not open"));
	assert_eq!(r.pc.tone(), Tone::Problem);
	r.fake.s().fail_output = false;
	r.run(2500);
	assert!(r.pc.playing());
	assert_eq!(r.pc.output_note(), None);
	r.fake.lose_output();
	r.run(100);
	assert!(r.pc.output_note().unwrap().contains("went away"));
	r.run(2500);
	assert!(r.pc.playing());
}

#[test]
fn period_and_exclusive_mode_reach_the_native_side() {
	let r = Rig::new(AudioPrefs { through: true, ..AudioPrefs::default() });
	r.run(300);
	r.pc.set_period(64);
	r.pc.set_exclusive(false);
	r.pc.set_exclusive_output(false);
	r.run(100);
	assert!(!r.fake.last().exclusive_output, "turned off: shared");
	r.pc.set_exclusive_output(true);
	r.run(100);
	assert_eq!(r.fake.last().period, 64);
	assert!(!r.fake.last().exclusive);
	assert!(r.fake.last().exclusive_output);
	assert!(r.pc.st().playback_exclusive);
	assert!(r.pc.message().contains("float"), "shared mode gives the mix format");
}

#[test]
fn exclusive_output_an_opt_in_a_warning_once_when_it_is_turned_on_or_first_plays() {
	let r = Rig::new(AudioPrefs { through: true, exclusive_output: true, ..AudioPrefs::default() });
	r.run(300);
	assert!(r.pc.st().playback_exclusive);
	assert_eq!(*r.warns.borrow(), vec![EXCLUSIVE_OUTPUT_NOTE.to_string()]);
	assert!(r.last_saved().exclusive_output_noted);
	r.pc.set_exclusive_output(false);
	r.pc.set_exclusive_output(true);
	r.run(300);
	assert_eq!(r.warns.borrow().len(), 1, "once");
	let noted = r.last_saved();
	drop(r);
	let r = Rig::new(noted);
	r.run(300);
	assert!(r.warns.borrow().is_empty(), "remembered across runs");
	drop(r);
	let r = Rig::new(AudioPrefs { through: true, ..AudioPrefs::default() });
	r.run(300);
	assert!(!r.pc.st().playback_exclusive, "shared by default");
	assert!(r.warns.borrow().is_empty(), "shared: nothing to warn about");
	r.pc.set_exclusive_output(true);
	assert_eq!(*r.warns.borrow(), vec![EXCLUSIVE_OUTPUT_NOTE.to_string()], "turned on");
}

#[test]
fn macos_asks_for_permission_opens_once_allowed() {
	let r = Rig::with(RigOptions::default(), |f| f.s().mic = Mic::UNDETERMINED);
	r.pc.set_through(true);
	r.run(300);
	assert_eq!(r.pc.state(), ThroughState::Permission);
	assert!(r.pc.message().contains("macOS is asking"));
	r.fake.set_mic(Mic::AUTHORIZED);
	r.run(300);
	assert_eq!(r.pc.state(), ThroughState::Running);
}

#[test]
fn macos_denied_is_said_plainly_and_not_hammered() {
	let r = Rig::with(RigOptions::default(), |f| f.s().mic = Mic::DENIED);
	r.pc.set_through(true);
	r.run(500);
	assert_eq!(r.pc.state(), ThroughState::Denied);
	assert!(r.pc.message().contains("Privacy & Security › Microphone"));
	let n = r.fake.configs().len();
	r.run(10000);
	assert_eq!(r.fake.configs().len(), n);
}

#[test]
fn recording_with_through_pc_off_the_input_only_a_timestamped_wav_closed_after() {
	let r = Rig::new(AudioPrefs::default());
	r.pc.start_recording();
	r.run(200);
	assert_eq!(
		r.fake.last(),
		AudioConfig {
			run: true,
			input: striso().name,
			period: AutoBuffer::SAFE,
			monitor: false,
			exclusive: true,
			..AudioConfig::default()
		}
	);
	assert!(r.pc.recording());
	let path = r.pc.recording_path().unwrap();
	assert!(path.ends_with(&format!("{SEP}Striso Live Recordings{SEP}Striso 2026-10-23 14.02.11.wav")), "{path}");
	assert!(r.dir.join("Striso Live Recordings").is_dir());
	r.fake.run(48000, 0.25);
	r.run(50);
	assert_eq!(r.pc.record_seconds(), 1.0);
	r.pc.stop_recording();
	r.run(200);
	assert!(!r.pc.recording());
	assert_eq!(r.pc.last_recording(), Some(path));
	assert_eq!(r.pc.record_note(), None);
	assert!(!r.fake.last().run, "nothing wants the input any more");
}

#[test]
fn recording_while_playing_keeps_playing_after() {
	let r = Rig::new(AudioPrefs { through: true, ..AudioPrefs::default() });
	r.run(300);
	let n = r.fake.configs().len();
	r.pc.start_recording();
	r.run(100);
	assert_eq!(r.fake.configs().len(), n, "the running input records as it is");
	r.fake.run(4800, 0.25);
	r.pc.stop_recording();
	r.run(100);
	assert!(r.pc.last_recording().is_some());
	assert_eq!(r.pc.state(), ThroughState::Running);
	assert!(r.fake.last().run);
}

#[test]
fn auto_keeps_the_capture_period_for_the_entire_recording() {
	let r = Rig::new(AudioPrefs { through: true, ..AudioPrefs::default() });
	r.play(3.0, 0.0);
	r.pc.start_recording();
	r.play(1.0, 0.0);
	let path = r.pc.recording_path().unwrap();
	let frames = r.pc.st().record_frames;
	r.play(25.0, 0.0); // long enough for Auto to try a smaller buffer
	assert_eq!(r.fake.last().period, 256);
	r.fake.dropout(false);
	r.play(5.0, 0.3); // long enough for Auto to back off
	assert_eq!(r.fake.last().period, 256);
	assert_eq!(r.pc.recording_path(), Some(path.clone()));
	assert!(r.pc.st().record_frames > frames);
	r.pc.stop_recording();
	r.play(1.0, 0.0);
	assert_eq!(r.pc.last_recording(), Some(path));
	assert_eq!(r.fake.last().period, 512, "Auto resumes after closing the file");
}

#[test]
fn switching_to_source_finishes_the_take_and_clears_recording() {
	let r = Rig::new(AudioPrefs { through: true, ..AudioPrefs::default() });
	r.play(3.0, 0.0);
	r.pc.start_recording();
	r.play(1.0, 0.0);
	let path = r.pc.recording_path().unwrap();
	r.pc.set_route(AudioRoute::Source);
	r.play(1.0, 0.0);
	assert_eq!(r.fake.s().record_stops, 1);
	assert!(!r.pc.recording());
	assert_eq!(r.pc.last_recording(), Some(path));
	assert_eq!(r.pc.record_note(), None);
}

#[test]
fn a_recording_ends_when_the_input_goes_away_and_says_so() {
	let r = Rig::new(AudioPrefs::default());
	r.pc.start_recording();
	r.run(200);
	r.fake.run(9600, 0.25);
	r.fake.lose();
	r.run(100);
	assert!(!r.pc.recording());
	assert!(r.pc.last_recording().is_some());
	assert!(r.pc.record_note().unwrap().contains("went away"));
}

#[test]
fn dispose_stops_a_recording_and_shuts_the_native_side_down() {
	let r = Rig::new(AudioPrefs::default());
	r.pc.start_recording();
	r.run(200);
	r.pc.dispose();
	assert_eq!(r.fake.s().record_stops, 1);
	assert!(r.fake.s().shutdown_called);
}

#[test]
fn no_library_or_an_audio_system_that_does_not_start_unavailable() {
	let none = ThroughPc::new(ThroughPcOptions::default());
	none.set_through(true);
	none.tick();
	assert_eq!(none.state(), ThroughState::Unavailable);
	assert!(none.message().contains("missing from this build"));
	let bad = std::rc::Rc::new(FakeAudioBackend::default());
	bad.s().init_ok = false;
	let pc = ThroughPc::new(ThroughPcOptions {
		backend: Some(bad),
		prefs: AudioPrefs { through: true, ..AudioPrefs::default() },
		..ThroughPcOptions::default()
	});
	pc.tick();
	assert_eq!(pc.state(), ThroughState::Unavailable);
	assert!(!pc.available());
	pc.dispose();
	let _: HashMap<DropSide, i64> = none.dropouts_last_minute();
}
