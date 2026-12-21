//! The controller-level checks of the app's panel tests on Virtual (the firmware's own code), the
//! Striso on USB being the virtual board where a test needs one: audio_test, engines_test,
//! flows_test, midi_out_test, presets_ui_test, tuning_widget_test, voice_keys_ui_test,
//! widget_test, params_model_test. What those tests found on screen (texts, keys, taps, layout) is
//! the UI's tests'; here the controller is driven directly and its state checked.
mod support;

use std::path::PathBuf;
use std::rc::Rc;
use striso_proto::protocol::Target;

use live_core::harmony::{ChordRole, chord_role};
use live_core::params::Random;
use serde_json::json;
use striso_audio::{AudioConfig, AudioDevice, AudioPrefs, AudioRoute, AudioTransport, BLUETOOTH_NOTICE, FakeAudioBackend, gain_of};
use striso_live::app_log::app_log;
use striso_live::controller::{AppController, AppDeps, AppOptions, AppTab, Dot, Fix, KeyColour, Names, PitchRef, SetupMode};
use striso_live::engine_library::{find_engines, install_engine, is_engine_source};
use striso_live::firmware_library::{absolute, virtual_lib_name, virtual_platform};
use striso_live::params_model::{ParamSet, ParamsModel};
use striso_live::session::board::BoardCapabilities;
use striso_live::session::session::UsbIntent;
use striso_live::session::{IdleWhy, Mode, SessionState};
use striso_live::store::Store;
use striso_proto::board_state::{KeyKind, SettingsGroup};
use striso_proto::client::StrisoClient;
use striso_proto::protocol::{Idc, Kind, conform_value};
use striso_proto::rt::RealRuntime;
use striso_virtual::{StrisoVirtualLib, VirtualBoardTransport};
use support::*;

fn vrig(lib: PathBuf) -> Rig {
	Rig::new(lib, RigOptions::default())
}

fn press(r: &Rig, ids: &[i32], pres: f64, strike: f64) {
	let pl = r.ctl.play_board().expect("Virtual plays");
	for &id in ids {
		pl.press(id, pres, 0.0, 0.0, strike);
	}
}

fn release(r: &Rig, ids: &[i32]) {
	let pl = r.ctl.play_board().expect("Virtual plays");
	for &id in ids {
		pl.release(id, 0.0);
	}
}

/// Settings held and key `id` pressed on the instrument itself: the firmware switches, the app
/// learns of it as of any change on the board.
fn settings_key_on_board(r: &Rig, id: i32) {
	let pl = r.ctl.play_board().unwrap();
	pl.control(Idc::ALT, true);
	r.pass(60);
	pl.press(id, 0.4, 0.0, 0.0, 0.0);
	r.pass(60);
	pl.release(id, 0.0);
	r.pass(30);
	pl.control(Idc::ALT, false);
}

fn board_params(r: &Rig, t: Target) -> Vec<striso_proto::protocol::Param> {
	let c = r.ctl.client().unwrap();
	r.run(5000, async move { c.get_params(t).await.ok() }).unwrap().params
}

// --- audio_test ------------------------------------------------------------------------------------

#[test]
fn audio_off_by_default_the_choices_survive_a_restart() {
	let tmp = tempfile::tempdir().unwrap();
	let path = tmp.path().join("settings.json");
	let make = |fake: Rc<FakeAudioBackend>| {
		let m = striso_proto::rt::ManualRuntime::new();
		let mut d = AppDeps::new(m.rt(), AppOptions { no_usb: true, ..AppOptions::default() }, Rc::new(Store::open(&path)));
		d.audio_backend = Some(fake);
		(m, AppController::new(d))
	};
	let fake = Rc::new(FakeAudioBackend::new(None, None));
	let (_m, a) = make(fake.clone());
	assert_eq!(a.audio.prefs(), AudioPrefs::default());
	a.audio.tick();
	assert!(!fake.s().inited, "nothing starts while it is off");
	a.audio.set_through(true);
	a.audio.set_gain_db(-12.0);
	a.audio.set_output(Some("Headphones (USB)"));
	a.audio.set_period(64);
	a.audio.set_exclusive(false);
	a.audio.set_exclusive_output(true);
	a.dispose();
	assert!(!fake.s().inited, "no session: the audio engine never started");

	let fake2 = Rc::new(FakeAudioBackend::new(None, None));
	let (_m2, b) = make(fake2.clone());
	let p = b.audio.prefs();
	assert!(p.through);
	assert_eq!(p.gain_db, -12.0);
	assert_eq!(p.output.as_deref(), Some("Headphones (USB)"));
	assert_eq!(p.period, 64);
	assert!(!p.exclusive);
	assert!(p.exclusive_output);
	assert!(p.exclusive_output_noted);
	for _ in 0..4 {
		b.audio.tick();
	}
	assert!(!fake2.last().run, "Through PC on, but no Striso session: nothing opens");
	assert!(!fake2.any_open());
	b.audio.set_route(AudioRoute::Input); // what a Striso session does
	for _ in 0..4 {
		b.audio.tick();
	}
	let want = AudioConfig {
		run: true,
		input: "Striso Synth (Striso Synth)".into(),
		output: "Headphones (USB)".into(),
		period: 64,
		monitor: true,
		exclusive: false,
		exclusive_output: cfg!(windows), // exclusive output on a wired output, Windows only
		..fake2.last()
	};
	assert_eq!(fake2.last(), want);
	assert!((fake2.s().gain - gain_of(-12.0)).abs() < 1e-9);
	b.dispose();
}

#[test]
fn audio_through_pc_plays_the_striso_only_while_it_is_connected() {
	let Some(lib) = need_virtual("through") else { return };
	let r = Rig::new(lib, RigOptions { usb: true, disconnected: false, ..RigOptions::default() });
	r.connect_striso();
	r.ctl.audio.set_through(true);
	for _ in 0..4 {
		r.ctl.audio.tick();
		r.pass(50);
	}
	assert!(r.audio.last().monitor);
	assert!(r.ctl.audio.playing());
	r.audio.run(4800, 1.0);
	r.ctl.audio.tick();
	assert!(r.ctl.audio.level() > 0.9, "full scale");
	r.finish();
}

#[test]
fn audio_a_bluetooth_output_says_so_while_it_plays() {
	let Some(lib) = need_virtual("bluetooth") else { return };
	let r = Rig::new(lib, RigOptions { usb: true, disconnected: false, ..RigOptions::default() });
	let mut dev = AudioDevice::new("Speakers (EDIFIER MR5)");
	dev.id = "bt".into();
	dev.transport = AudioTransport::Bluetooth;
	dev.is_default = true;
	r.audio.s().outputs = vec![dev];
	r.connect_striso();
	for _ in 0..4 {
		r.ctl.audio.tick();
	}
	assert_eq!(r.ctl.output_notice(), None, "the jack plays: nothing goes to Bluetooth");
	r.ctl.audio.set_through(true);
	for _ in 0..4 {
		r.ctl.audio.tick();
		r.pass(50);
	}
	assert_eq!(r.ctl.audio.output_hint().as_deref(), Some(BLUETOOTH_NOTICE));
	assert_eq!(r.ctl.output_notice(), Some(BLUETOOTH_NOTICE));
	assert!(!r.audio.last().exclusive_output);
	r.finish();
}

// --- engines_test ------------------------------------------------------------------------------------

#[test]
fn engines_the_library_a_package_a_zip_the_same_name_replaced_a_build_is_not_an_engine() {
	use std::io::Write;
	let tmp = tempfile::tempdir().unwrap();
	let out = tmp.path().join("engines");
	let built = tmp.path().join("built");
	std::fs::create_dir_all(&built).unwrap();
	let sax = built.join("sax.awvapkg");
	std::fs::write(&sax, [1, 2, 3, 4]).unwrap();
	assert!(is_engine_source(&sax));
	assert_eq!(install_engine(&sax, &out).unwrap(), vec![absolute(&out).join("sax.awvapkg")]);
	let zip_of = |p: &std::path::Path, files: &[(&str, &[u8])]| {
		let mut z = zip::ZipWriter::new(std::fs::File::create(p).unwrap());
		for (n, b) in files {
			z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
			z.write_all(b).unwrap();
		}
		z.finish().unwrap();
	};
	let zf = tmp.path().join("engines.zip");
	zip_of(&zf, &[("pkgs/bowed.awvapkg", &[1, 2, 3, 4]), ("pkgs/sine.awvapkg", &[5, 6]), ("pkgs/readme.txt", b"not a package")]);
	assert!(is_engine_source(&zf));
	assert_eq!(install_engine(&zf, &out).unwrap().len(), 2);
	assert_eq!(find_engines(Some(&out)).iter().map(|e| e.name()).collect::<Vec<_>>(), ["bowed", "sax", "sine"]);
	std::fs::write(&sax, [9, 9]).unwrap();
	install_engine(&sax, &out).unwrap();
	assert_eq!(find_engines(Some(&out)).len(), 3, "replaced, not added");
	assert_eq!(std::fs::read(out.join("sax.awvapkg")).unwrap(), [9, 9]);
	let bare = tmp.path().join("bare.zip");
	zip_of(&bare, &[("x.dll", &[1])]);
	assert!(!is_engine_source(&bare));
	assert!(install_engine(&bare, &out).unwrap_err().0.contains("no engine package"));
	assert!(install_engine(&tmp.path().join("sax.dll"), &out).is_err());
	assert!(!is_engine_source(&tmp.path().join(virtual_lib_name())));
	let rel = tmp.path().join("striso_virtual-v2.zip");
	zip_of(&rel, &[("striso_virtual/manifest.json", b"{}")]);
	assert!(!is_engine_source(&rel));
}

// --- flows_test --------------------------------------------------------------------------------------

#[test]
fn flows_start_screen_a_problem_with_its_fix_virtual_from_the_fix_stop() {
	let Some(lib) = need_virtual("flows") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	// nothing plays: the start screen offers Virtual; the header has no button, the segments act
	let inv = ctl.invite().unwrap();
	assert_eq!(inv.title, "Plug in your Striso");
	assert_eq!(inv.actions, vec![Fix::PlayVirtual]);
	assert_eq!(ctl.connect_label(), "");
	assert_eq!(ctl.status(), "Not connected");
	// the Striso segment without USB: a problem, with its fix
	r.act(|c| async move { c.set_mode(Mode::Striso).await });
	r.pass(300);
	assert!(ctl.state().is_failed());
	assert_eq!(ctl.problem().unwrap().title, "USB is off in this run");
	assert_eq!(ctl.invite().unwrap().title, "USB is off in this run", "the start screen renders the same problem");
	assert_eq!(ctl.status(), "USB is off in this run");
	assert!(ctl.st().banner.is_none(), "no prose banner for a session failure");
	// the chooser's build plays (the chooser shows what the last look at the folder found)
	let c = ctl.clone();
	r.run(10000, async move { c.refresh_library().await });
	let build = ctl.build_list().into_iter().find(|b| b.current).expect("the build chosen");
	let (c, p) = (ctl.clone(), build.path().clone());
	assert!(r.run(20000, async move { c.use_build(&p).await }));
	r.until("Virtual", 15000, || ctl.dot() == Dot::Virtual && !ctl.st().lists_loading);
	assert!(ctl.problem().is_none());
	assert!(ctl.invite().is_none());
	assert_eq!(ctl.mode(), Some(Mode::Virtual));
	assert_eq!(ctl.caps(), Some(&BoardCapabilities::VIRTUAL));
	assert_eq!(ctl.connect_label(), "Stop");
	assert!(ctl.swap_title().is_none(), "no build played before this one");
	// mono: the board's field, switched on the board (key 9), read back
	assert_eq!(ctl.mono(), Some(false), "the firmware starts poly");
	let c = ctl.clone();
	r.run(5000, async move { c.toggle_mono().await });
	r.until("mono", 2000, || ctl.mono() == Some(true));
	// Stop: nothing plays; the start screen offers both
	r.act(|c| async move { c.connect_button().await });
	r.until("idle", 5000, || ctl.state().is_idle());
	r.pass(500);
	assert_eq!(ctl.state(), SessionState::idle(IdleWhy::Stopped));
	assert_eq!(ctl.status(), "Stopped");
	assert_eq!(ctl.connect_label(), "");
	let inv = ctl.invite().unwrap();
	assert_eq!(inv.title, "Stopped");
	assert_eq!(inv.actions, vec![Fix::ConnectStriso, Fix::PlayVirtual]);
	assert!(ctl.session.resources.is_empty(), "nothing runs after Stop: {}", ctl.session.resources);
	r.finish();
}

#[test]
fn flows_the_build_menu_titles_folder_names_greyed_with_why_one_that_loads_plays() {
	let Some(lib) = need_virtual("build menu") else { return };
	let tmp = tempfile::tempdir().unwrap();
	let fw = tmp.path().join("firmware");
	let sax = fw.join("2026-10-24_audition sax v1 (56f7266)");
	std::fs::create_dir_all(&sax).unwrap();
	std::fs::write(sax.join(virtual_lib_name()), "not a library").unwrap();
	let m = json!({"name": "striso_virtual", "version": "2026-10-24_audition sax v1 (56f7266)", "platform": virtual_platform(), "library": virtual_lib_name(), "sha256": "00", "api_version": 2, "firmware_version": "2026-10-25_v2.2.4-299-g56f7266_all", "title": "Sax v1", "description": "Soprano, alto, tenor and baritone on the wind key."});
	std::fs::write(sax.join("manifest.json"), m.to_string()).unwrap();
	let rel = fw.join("2026-10-25_v2.2.4-308-g3e05282_all");
	std::fs::create_dir_all(&rel).unwrap();
	std::fs::write(rel.join(virtual_lib_name()), "not a library either").unwrap();
	let real = fw.join("2026-10-23_this run");
	std::fs::create_dir_all(&real).unwrap();
	std::fs::copy(&lib, real.join(virtual_lib_name())).unwrap();
	let store = Rc::new(Store::open(tmp.path().join("settings.json")));
	// the newest build chosen by hand
	let r = Rig::new(rel.join(virtual_lib_name()), RigOptions { store: Some(store), ..RigOptions::default() });
	let ctl = r.ctl.clone();
	assert_eq!(ctl.firmware_dir.as_deref(), Some(fw.as_path()));
	assert!(ctl.build_list().is_empty(), "nothing read from the disk while drawing");
	let c = ctl.clone();
	r.run(10000, async move { c.refresh_library().await });
	let list = ctl.build_list();
	assert_eq!(list.iter().map(|b| b.title()).collect::<Vec<_>>(), ["2026-10-25_v2.2.4-308-g3e05282_all", "Sax v1", "2026-10-23_this run"]);
	assert!(list[1].build.description().unwrap().starts_with("Soprano"));
	assert_eq!(list.iter().map(|b| b.loadable()).collect::<Vec<_>>(), [false, false, true], "fake bytes are no library");
	let fwv = StrisoVirtualLib::probe(&lib.to_string_lossy()).unwrap().1;
	assert_eq!(list[2].commit, striso_live::controller::commit_of(Some(&fwv)), "the commit its firmware reports");
	assert!(list[0].current, "the build chosen");
	let (c, p) = (ctl.clone(), real.join(virtual_lib_name()));
	assert!(r.run(20000, async move { c.use_build(&p).await }));
	r.until("Virtual", 15000, || ctl.dot() == Dot::Virtual && !ctl.st().lists_loading);
	assert_eq!(ctl.firmware_path().map(PathBuf::from), Some(absolute(&real.join(virtual_lib_name()))));
	assert_eq!(ctl.virtual_rt.build_title().as_deref(), Some("2026-10-23_this run"));
	r.finish();
}

// --- midi_out_test -----------------------------------------------------------------------------------

#[test]
fn midi_out_the_boards_mode_switched_with_its_keys_and_read_back() {
	let Some(lib) = need_virtual("MIDI out") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	assert_eq!(ctl.st().board_state.as_ref().unwrap().midi(), Some("mpe"));
	// the MIDI switches are the board's settings keys (StcX); Poly is key 2, pressed over USB
	assert_eq!(ctl.st().settings_layout.get(2).map(|k| k.group), Some(SettingsGroup::MidiMode));
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.press_settings_key(2).await }));
	r.until("poly", 2000, || ctl.st().board_state.as_ref().and_then(|s| s.midi().map(str::to_string)).as_deref() == Some("poly"));
	r.finish();
}

#[test]
fn midi_out_the_dials_set_and_the_boards_answer_shows() {
	let Some(lib) = need_virtual("dials") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	r.until("dials", 2000, || ctl.st().dials.is_some());
	let dials = ctl.st().dials.clone().unwrap();
	assert_eq!(ctl.dial_value(dials.iter().find(|d| d.name == "vol").unwrap()), Some(90.0));
	assert_eq!(ctl.dial_value(dials.iter().find(|d| d.name == "bend").unwrap()), Some(48.0));
	let (c, d) = (ctl.clone(), dials.iter().find(|d| d.name == "vol").cloned().unwrap());
	assert_eq!(r.run(5000, async move { c.set_dial(&d, 130.0).await }), Some(127.0), "clamped by the board");
	assert_eq!(ctl.dial_value(dials.iter().find(|d| d.name == "vol").unwrap()), Some(127.0));
	r.finish();
}

#[test]
fn midi_out_the_midi_monitors_messages_in_words() {
	assert_eq!(AppController::midi_monitor_line(1, &[0x9, 60, 100], 3), "MIDI in · ch 1 · note on 60 velocity 100");
	assert_eq!(AppController::midi_monitor_line(2, &[0xB, 74, 70], 3), "MIDI in · ch 2 · control 74 = 70");
	assert_eq!(AppController::midi_monitor_line(1, &[0xE, 0x00, 0x48], 3), "MIDI in · ch 1 · pitch bend 1024");
	assert_eq!(AppController::midi_monitor_line(1, &[0xD, 80, 0], 3), "MIDI in · ch 1 · channel pressure 80");
}

// --- presets_ui_test ---------------------------------------------------------------------------------

#[test]
fn presets_on_the_striso_save_as_load_share_install_with_the_report_delete() {
	let Some(lib) = need_virtual("presets ui") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	r.until("presets", 2000, || ctl.st().board_presets.is_some());
	assert_eq!(ctl.st().board_presets.as_ref().unwrap().presets.len(), ctl.st().voices.len(), "the factory presets are the voice entries");
	let c = ctl.clone();
	let mine = r.run(10000, async move { c.save_preset_as("Warm classic", "Slow and dark.").await }).expect("saved");
	assert_eq!(
		(mine.title.as_str(), mine.description.as_deref(), mine.engine.clone()),
		("Warm classic", Some("Slow and dark."), ctl.current_engine())
	);
	// a title the board cannot keep is said before anything is sent
	assert!(AppController::preset_fields_problem("Café", "").unwrap().contains("ASCII"));
	assert!(AppController::preset_fields_problem(&"x".repeat(64), "").unwrap().contains("63"));
	// Load: a preset of this engine's version loads exactly, no report
	let (c, m) = (ctl.clone(), mine.clone());
	assert!(r.run(10000, async move { c.open_board_preset(&m).await }).unwrap().exact);
	assert!(ctl.st().banner.is_none());
	assert_eq!(ctl.open_preset().map(|p| p.id), Some(mine.id), "the preset plays, on the voice the board named");
	assert_eq!(ctl.sound_title(), "Warm classic");
	// another voice: no longer the preset
	let pad = ctl.st().voices.iter().find(|v| v.name == "va:pad").unwrap().index;
	let c = ctl.clone();
	r.run(10000, async move { c.select_voice(pad).await });
	assert!(ctl.open_preset().is_none());
	assert_eq!(ctl.sound_title(), "pad");
	// Share…: the board's text, byte for byte
	let shared = r.tmp.path().join("warm.preset.json");
	let (c, m, s) = (ctl.clone(), mine.clone(), shared.clone());
	assert!(r.run(5000, async move { c.share_preset(&m, &s).await }));
	let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&shared).unwrap()).unwrap();
	assert_eq!(file["title"], "Warm classic");
	assert_eq!(file["format"], "awva-preset/1");
	// Delete
	let (c, m) = (ctl.clone(), mine.clone());
	assert!(r.run(5000, async move { c.delete_board_preset(&m).await }));
	assert_eq!(ctl.st().board_presets.as_ref().unwrap().user().count(), 0);
	r.finish();
}

#[test]
fn presets_a_firmware_without_a_preset_store_factory_presets_only() {
	let Some(lib) = need_virtual("no store") else { return };
	let r = Rig::new(lib, RigOptions { usb: true, intent: Some(UsbIntent::Connected), ..RigOptions::default() });
	r.usb.as_ref().unwrap().answer('J', &["J store off", "J end 0"]);
	r.start();
	r.until("on", 15000, || r.ctl.dot() == Dot::On && !r.ctl.st().lists_loading);
	assert!(!r.ctl.st().board_presets.as_ref().unwrap().store_on);
	r.finish();
}

// --- tuning_widget_test ------------------------------------------------------------------------------

/// The settings key that loads tuning `n`, where the firmware's layout (StcX) has it.
fn tuning_key(ctl: &AppController, n: i32) -> i32 {
	*ctl.st().settings_layout.keys.iter().find(|(_, k)| k.tuning() == Some(n)).unwrap().0
}

/// The button of the key at octaves `c0` and fifths `c1` from D4, as the board's key layout has it.
fn key_at(ctl: &AppController, c0: i32, c1: i32) -> i32 {
	ctl.key_layout().unwrap().keys.iter().find(|k| k.c0 == c0 && k.c1 == c1).unwrap().id
}

#[test]
fn tuning_virtual_reports_its_tuning_a_change_suggests_pitch_labels_once() {
	let Some(lib) = need_virtual("tuning") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	r.until("tuning", 5000, || ctl.st().tuning.is_some());
	assert!(ctl.st().tuning.as_ref().unwrap().is_plain12());
	assert_eq!(ctl.tuning_name(), "12-TET");
	assert!(!ctl.toasts().iter().any(|t| t.action.as_deref() == Some("Pitch labels")));
	// the instrument switches to 31-TET (Settings + its key, on the instrument): the app follows
	settings_key_on_board(&r, tuning_key(&ctl, 1));
	r.until("31-TET", 5000, || ctl.st().tuning.as_ref().is_some_and(|t| t.index == 1));
	r.pass(300);
	assert_eq!(ctl.tuning_name(), "31-TET");
	assert!(ctl.non_twelve());
	let t = ctl.toasts().into_iter().find(|t| t.action.as_deref() == Some("Pitch labels")).expect("the suggestion");
	(t.on_action.unwrap())();
	ctl.dismiss_toast(t.id); // (the toast goes with its action, as the screen does)
	assert_eq!(ctl.st().names, Names::Pitch);
	// 31-TET C♯4 (7 fifths up, 3 octaves down from D4): 16 cents under 12-TET
	let cs_key = key_at(&ctl, -3, 5);
	let cs = ctl.qt_label(cs_key).unwrap();
	assert_eq!(cs.letter, "C");
	assert!((cs.qt - 1.677).abs() < 0.001, "{}", cs.qt);
	assert!((cs.cents_from12 + 16.1).abs() < 0.1, "{}", cs.cents_from12);
	// the key root as reference makes the root exact (C is +6.45 cents absolute in 31-TET on D)
	let c_key = key_at(&ctl, 1, -2);
	assert!((ctl.qt_label(c_key).unwrap().cents_from12 - 6.45).abs() < 0.01);
	ctl.set_pitch_ref(PitchRef::Root);
	assert!(ctl.qt_label(c_key).unwrap().cents_from12.abs() < 1e-6);
	assert!((ctl.qt_label(cs_key).unwrap().cents_from12 + 22.6).abs() < 0.1); // C♯ against the tuning's own C
	ctl.set_pitch_ref(PitchRef::Absolute);
	// the suggestion came once: a second change only reports the name
	ctl.load_tuning(8);
	r.until("tuning 8", 5000, || ctl.st().tuning.as_ref().is_some_and(|t| t.index == 8));
	r.pass(300);
	let just = ctl.board_tunings().into_iter().find(|t| t.0 == 8).unwrap().1;
	assert!(ctl.toasts().iter().any(|t| t.text.contains(&format!("Tuning: {just}"))));
	assert_eq!(ctl.toasts().iter().filter(|t| t.action.as_deref() == Some("Pitch labels")).count(), 0);
	assert_eq!(ctl.tuning_name(), just);
	// cents mode, and the slow poll picks up a fine tune made behind the app's back
	ctl.set_names(Names::Cents);
	r.until("dials", 3000, || ctl.st().dials.is_some());
	let fine = ctl.st().dials.clone().unwrap().into_iter().find(|d| d.name == "fine").unwrap();
	let c = ctl.client().unwrap();
	assert_eq!(r.run(5000, async move { c.set_dial(fine.id, -31.25).await.ok() }), Some(-31.25));
	r.until("the fine tune", 5000, || ctl.st().tuning.as_ref().is_some_and(|t| t.offset_cents() < -30.0));
	// labels are notated relative to that reference: D4 reads exact (just D is +10.4 cents)
	assert!((ctl.qt_label(25).unwrap().qt - 0.207).abs() < 0.001);
	r.finish();
}

#[test]
fn tuning_settings_overlay_without_a_board_does_nothing_virtual_acts_on_the_firmware() {
	let Some(lib) = need_virtual("overlay") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	ctl.set_tab(AppTab::Setup);
	ctl.set_setup_mode(SetupMode::Settings);
	assert!(!ctl.can_send());
	let pulse = ctl.st().led_pulse_t;
	for id in [36, 4, 37, 24] {
		assert!(ctl.settings_click(id), "the click is taken (and nothing else happens)");
		assert_eq!(ctl.st().settings_selected, -1, "no selection ring on key {id}");
	}
	assert_eq!(ctl.st().led_pulse_t, pulse, "no pulse");
	let c = ctl.clone();
	assert!(!r.run(5000, async move { c.press_settings_key(36).await }));
	r.pass(300);
	assert!(ctl.toasts().is_empty(), "no toast pretending something happened");
	assert!(ctl.st().settings_layout.is_empty());
	// Virtual: the same keys act on the firmware
	r.play_virtual();
	r.until("tuning", 5000, || ctl.st().tuning.is_some());
	assert!(ctl.can_send());
	assert!(ctl.st().settings_layout.get(36).unwrap().title.starts_with("Tuning 1"), "the layout the board listed");
	assert!(ctl.settings_click(36));
	r.until("tuning 1", 5000, || ctl.st().tuning.as_ref().is_some_and(|t| t.index == 1));
	let c = ctl.client().unwrap();
	assert_eq!(r.run(5000, async move { c.get_state().await.ok() }).unwrap().tuning(), Some(1), "the board switched");
	assert_eq!(ctl.st().settings_selected, 36);
	assert!(ctl.settings_click(34));
	r.until("tuning 0", 5000, || ctl.st().tuning.as_ref().is_some_and(|t| t.index == 0));
	r.finish();
}

#[test]
fn tuning_settings_overlay_switch_keys_press_the_board_dials_do_not_presets_re_read() {
	let Some(lib) = need_virtual("switch keys") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	r.until("tuning", 5000, || ctl.st().tuning.is_some());
	let touch = |name: &str| board_params(&r, Target::Touch).into_iter().find(|p| p.name == name).unwrap().value;
	ctl.set_tab(AppTab::Setup);
	ctl.set_setup_mode(SetupMode::Settings);
	let k1 = tuning_key(&ctl, 1);
	assert!(ctl.settings_click(k1));
	r.until("tuning 1", 5000, || ctl.st().tuning.as_ref().is_some_and(|t| t.index == 1));
	assert_eq!(ctl.tuning_short(), ctl.st().settings_layout.get(k1).unwrap().short);
	assert_eq!(ctl.st().settings_selected, k1);
	assert!(ctl.clock_ms() - ctl.st().led_pulse_t < 60000.0, "the led pulse was asked for");
	// a dial key only selects
	let dial_key = *ctl.st().settings_layout.keys.iter().find(|(_, k)| k.kind == KeyKind::Dial).unwrap().0;
	let pressure = touch("pressure");
	assert!(ctl.settings_click(dial_key));
	r.pass(500);
	assert_eq!(touch("pressure"), pressure);
	assert_eq!(ctl.st().settings_selected, dial_key);
	// a settings preset: the touch settings are read back, with a toast
	ctl.on_edit(Target::Touch, "pressure", 2.5, "begin", None, None);
	ctl.on_edit(Target::Touch, "pressure", 2.5, "end", None, None);
	r.pass(200);
	assert!((touch("pressure") - 2.5).abs() < 1e-6);
	let (pk, ptitle) = {
		let st = ctl.st();
		let (k, v) =
			st.settings_layout.keys.iter().find(|(_, k)| k.group == SettingsGroup::Preset && k.title == "Load settings preset 1").unwrap();
		(*k, v.title.clone())
	};
	assert!(ctl.settings_click(pk));
	r.until("read back", 5000, || (ctl.find_param(Target::Touch, "pressure").unwrap().value - 2.5).abs() > 1e-6);
	r.pass(300);
	assert!(
		(ctl.find_param(Target::Touch, "pressure").unwrap().value - touch("pressure")).abs() < 1e-6,
		"the preset as the board loaded it"
	);
	assert!(ctl.toasts().iter().any(|t| t.text.contains(&ptitle.replacen("Load ", "Loaded ", 1))));
	// MIDI mode and panic answer ok; the refused keys are not switchable at all
	let mono = *ctl.st().settings_layout.keys.iter().find(|(_, k)| k.group == SettingsGroup::MidiMode && k.short == "Mono").unwrap().0;
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.press_settings_key(mono).await }));
	let c = ctl.client().unwrap();
	assert_eq!(r.run(5000, async move { c.get_state().await.ok() }).unwrap().midi(), Some("midimono"));
	for (id, ok) in [(63, true), (67, false), (dial_key, false)] {
		let c = ctl.clone();
		assert_eq!(r.run(5000, async move { c.press_settings_key(id).await }), ok, "key {id}");
	}
	assert!(ctl.settings_click(tuning_key(&ctl, 0)));
	r.until("tuning 0", 5000, || ctl.st().tuning.as_ref().is_some_and(|t| t.index == 0));
	r.finish();
}

#[test]
fn tuning_colour_modes_and_the_chord_held() {
	let Some(lib) = need_virtual("colours") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	ctl.set_key(Some(0), Some("major"));
	for c in [KeyColour::Degree, KeyColour::Function, KeyColour::Chord] {
		ctl.set_colour(c);
		assert_eq!(ctl.st().colour, c);
	}
	// G7 held on the instrument: root, third, fifth, seventh
	let g7 = [41, 45, 25, 22];
	press(&r, &g7, 0.5, 0.3);
	let mut t = 0;
	while ctl.harmony().shown.as_ref().map(|h| h.name.clone()).as_deref() != Some("G7") && t < 5000 {
		r.pass(20);
		ctl.frame(ctl.clock_ms(), 20.0);
		t += 20;
	}
	let shown = ctl.harmony().shown.clone().expect("a chord");
	assert_eq!(shown.name, "G7");
	assert_eq!(chord_role(&shown, 11), Some(ChordRole::Third)); // B
	assert_eq!(chord_role(&shown, 5), Some(ChordRole::Seventh)); // F
	release(&r, &g7);
	r.finish();
}

// --- voice_keys_ui_test ------------------------------------------------------------------------------

fn free_keys(ctl: &AppController) -> Vec<i32> {
	let mut v: Vec<i32> = ctl.st().voice_keys.slots.iter().filter(|s| s.empty()).map(|s| s.key).collect();
	v.sort();
	v
}

#[test]
fn voice_keys_a_free_key_gets_an_engine_and_a_preset_a_key_back_to_its_factory_engine_or_none() {
	let Some(lib) = need_virtual("voice keys") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	r.until("voice keys", 5000, || !ctl.st().voice_keys.slots.is_empty());
	let free = free_keys(&ctl)[0];
	ctl.set_tab(AppTab::Setup);
	ctl.set_setup_mode(SetupMode::Settings);
	assert!(ctl.settings_click(free));
	assert_eq!(ctl.st().settings_selected, free);
	let modal = ctl.st().voices.iter().find(|v| v.engine == "modal").unwrap().index;
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.put_on_key(free, modal).await }));
	assert_eq!(ctl.st().voice_keys.get(free).and_then(|s| s.engine.clone()).as_deref(), Some("modal"));
	assert_eq!(ctl.st().last_voice_key_undo.as_ref().map(|u| u.0), Some(free));
	assert!(ctl.st().voice_keys.get(free).unwrap().plays());
	// a preset to start on
	let second = ctl.st().voices.iter().filter(|v| v.engine == "modal").nth(1).cloned().unwrap();
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.put_on_key(free, second.index).await }));
	assert_eq!(ctl.st().voice_keys.get(free).unwrap().preset, second.preset);
	let edits: Vec<String> = ctl.st().voice_keys.edits.iter().map(|e| e.key().to_string()).collect();
	for k in [format!("sGv{free}a"), format!("sGv{free}p")] {
		assert!(edits.contains(&k), "{k} in {edits:?}");
	}
	// the accordion's key: no voice, then the factory engine again
	let accordion = ctl.st().voice_keys.keys_of("accordion")[0];
	assert!(ctl.st().voice_keys.get(accordion).unwrap().is_factory());
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.put_on_key(accordion, striso_proto::voice_keys::VOICE_KEY_CLEAR).await }));
	assert!(ctl.st().voice_keys.get(accordion).unwrap().empty());
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.put_on_key(accordion, striso_proto::voice_keys::VOICE_KEY_FACTORY).await }));
	assert_eq!(ctl.st().voice_keys.get(accordion).and_then(|s| s.engine.clone()).as_deref(), Some("accordion"));
	assert!(ctl.st().voice_keys.get(accordion).unwrap().is_factory());
	r.finish();
}

#[test]
fn voice_keys_an_engine_in_place_of_another_with_undo() {
	let Some(lib) = need_virtual("put on key") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	r.until("voice keys", 5000, || !ctl.st().voice_keys.slots.is_empty());
	let bowed = ctl.st().voice_keys.keys_of("bowed")[0];
	let wind = ctl.st().voice_keys.keys_of("wind")[0];
	let entry = ctl.st().voices.iter().find(|v| v.engine == "bowed").unwrap().index;
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.put_on_key(wind, entry).await }));
	let mut both = vec![bowed, wind];
	both.sort();
	assert_eq!(ctl.st().voice_keys.keys_of("bowed"), both);
	assert_eq!(ctl.st().last_voice_key_undo.as_ref().map(|u| u.0), Some(wind));
	let undo = ctl.toasts().into_iter().find(|t| t.action.as_deref() == Some("Undo")).expect("an Undo toast");
	(undo.on_action.unwrap())();
	r.until("the wind back", 5000, || {
		ctl.st().voice_keys.get(wind).and_then(|s| s.engine.clone()).as_deref() == Some("wind") && ctl.st().voice_keys.saved()
	});
	assert!(ctl.st().voice_keys.get(wind).unwrap().is_factory());
	r.finish();
}

/// Power on is strisy, which has no voice parameters: va:classic, whose are continuous.
fn play_va(r: &Rig) {
	let ctl = &r.ctl;
	let i = ctl.st().voices.iter().find(|v| v.name == "va:classic").expect("va:classic").index;
	let c = ctl.clone();
	r.run(10000, async move { c.select_voice(i).await });
	r.until("va:classic's parameters", 10000, || ctl.st().voice_name == "va:classic" && !ctl.params(Target::Voice).is_empty());
}

// --- widget_test -------------------------------------------------------------------------------------

#[test]
fn panels_virtual_fills_voices_now_playing_and_the_lists() {
	let Some(lib) = need_virtual("panels") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	assert_eq!(
		ctl.invite().unwrap().actions,
		vec![Fix::PlayVirtual],
		"the Striso connects by itself: the start screen offers Virtual only"
	);
	assert_eq!(ctl.connect_label(), "");
	assert_eq!(ctl.now_preset(), "No voice");
	r.play_virtual();
	assert!(ctl.invite().is_none());
	let cur = ctl.virtual_rt.instrument().unwrap().board.state().voice;
	let current = ctl.st().voices.iter().find(|v| v.index == cur).cloned().unwrap();
	assert_eq!(ctl.st().voice_name, current.name);
	assert_eq!((current.engine.as_str(), current.preset.as_deref()), ("strisy", None), "power on is strisy, which has no presets");
	assert_eq!(ctl.now_preset(), "Strisy", "a voice without presets: its engine");
	let engines: std::collections::BTreeSet<String> = ctl.st().voices.iter().map(|v| v.engine.clone()).collect();
	assert_eq!(engines, ctl.engines().into_iter().map(|e| e.engine).collect(), "an engine button per engine the board lists");
	play_va(&r);
	assert!(!ctl.main_knobs().is_empty());
	let p0 = board_params(&r, Target::Voice);
	let p1 = board_params(&r, Target::Fx);
	assert_eq!(ctl.params(Target::Voice).iter().map(|p| &p.name).collect::<Vec<_>>(), p0.iter().map(|p| &p.name).collect::<Vec<_>>());
	assert_eq!(ctl.params(Target::Fx).iter().map(|p| &p.name).collect::<Vec<_>>(), p1.iter().map(|p| &p.name).collect::<Vec<_>>());
	r.finish();
}

#[test]
fn panels_switching_voice_reads_the_new_parameters_undo_and_redo() {
	let Some(lib) = need_virtual("switch voice") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	ctl.select_engine("modal");
	r.until("modal", 5000, || ctl.st().voice_name.starts_with("modal:"));
	let wine = ctl.st().voices.iter().find(|v| v.name == "modal:wine glass").unwrap().index;
	let c = ctl.clone();
	r.run(10000, async move { c.select_voice(wine).await });
	r.until("wine glass", 5000, || ctl.st().voice_name == "modal:wine glass" && !ctl.params(Target::Voice).is_empty());
	assert_eq!(ctl.virtual_rt.instrument().unwrap().board.state().voice, wine);
	assert_eq!(ctl.now_preset(), "wine glass");
	let p = ctl.params(Target::Voice).into_iter().find(|q| q.kind == Kind::Continuous).unwrap();
	let before = p.value;
	ctl.on_edit(Target::Voice, &p.name, p.min + (p.max - p.min) * 0.8, "begin", Some(&format!("Change {}", p.name)), None);
	let now = ctl.find_param(Target::Voice, &p.name).unwrap().value;
	ctl.on_edit(Target::Voice, &p.name, now, "end", None, None);
	assert_ne!(now, before);
	// (the board applies a write at its synth's next block: its read-back, waited for)
	r.until("the board has it", 5000, || board_params(&r, Target::Voice)[p.index as usize].value == now);
	ctl.undo();
	r.until("undone", 5000, || ctl.find_param(Target::Voice, &p.name).unwrap().value == before);
	r.until("the board has it back", 5000, || board_params(&r, Target::Voice)[p.index as usize].value == before);
	ctl.redo();
	assert_ne!(ctl.find_param(Target::Voice, &p.name).unwrap().value, before);
	r.finish();
}

#[test]
fn panels_the_settings_overlay_a_voice_key_click_switches_voice() {
	let Some(lib) = need_virtual("overlay voice") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	ctl.toggle_settings(Some(true));
	let modal_key = *ctl.st().settings_layout.keys.iter().find(|(_, k)| k.engine.as_deref() == Some("modal")).unwrap().0;
	assert!(ctl.settings_click(modal_key));
	r.until("modal", 5000, || ctl.st().voice_name.starts_with("modal:"));
	let v = ctl.virtual_rt.instrument().unwrap().board.state().voice;
	assert_eq!(ctl.st().voices[v as usize].engine, "modal");
	ctl.set_setup_mode(SetupMode::Sensitivity);
	assert!(!ctl.st().settings_on);
	r.finish();
}

#[test]
fn panels_the_key_equalizer_live_peaks_and_suggest() {
	let Some(lib) = need_virtual("equalizer") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	assert_eq!(ctl.params(Target::Touch).len(), board_params(&r, Target::Touch).len());
	assert_eq!(ctl.params(Target::Keys).len(), board_params(&r, Target::Keys).len());
	ctl.set_eq_on(true);
	assert!(ctl.st().eq_on);
	// four keys pressed unevenly on the instrument: the peaks are the firmware's, and differ
	let keys = [25, 27, 29, 31];
	let force = [0.22, 0.3, 0.38, 0.3];
	for (k, f) in keys.iter().zip(force) {
		press(&r, &[*k], f, 0.0);
		r.pass(120);
		release(&r, &[*k]);
		r.pass(120);
	}
	r.until("measured", 5000, || ctl.measured_keys().len() >= 4);
	assert_eq!(ctl.st().eq_selected, 31, "follows the last pressed key");
	let s = ctl.eq_suggest().expect("the keys were pressed unevenly, so Suggest has changes");
	ctl.eq_apply(&s);
	assert!(ctl.can_undo());
	r.pass(200);
	let on_board = board_params(&r, Target::Keys);
	let layout = ctl.key_layout().unwrap();
	for id in keys {
		let n = layout.key_number_of(id).unwrap() as usize;
		assert!((on_board[n].value - ctl.key_param(id).unwrap().value).abs() < 1e-6, "key {id}");
	}
	assert!(
		on_board[layout.key_number_of(25).unwrap() as usize].value > on_board[layout.key_number_of(29).unwrap() as usize].value,
		"the softer key gets more"
	);
	r.finish();
}

#[test]
fn panels_the_console_a_command_and_its_reply_blocked_commands() {
	let Some(lib) = need_virtual("console") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	assert!(ctl.diagnostics_text().starts_with("rx "));
	let c = ctl.clone();
	r.run(5000, async move { c.console_send("v").await });
	let voice = ctl.st().voice_name.clone();
	let current = ctl.st().voices.iter().find(|v| v.name == voice).cloned().unwrap();
	let last = ctl.st().voices.last().cloned().unwrap();
	let logged = |t: &str| app_log().lines().iter().any(|l| l.text.trim() == t);
	assert!(logged(&format!("* {} {}", current.index, current.name)));
	assert!(logged("> Stcv"));
	assert!(logged(&format!("{} {}", last.index, last.name)));
	let c = ctl.clone();
	r.run(5000, async move { c.console_send("B").await });
	assert!(app_log().lines().last().unwrap().text.contains("is blocked here"));
	assert!(!ctl.virtual_rt.instrument().unwrap().board.in_bootloader());
	r.finish();
}

#[test]
fn panels_save_to_striso_the_boards_drive_restart_and_read_back() {
	let Some(lib) = need_virtual("save") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	ctl.on_edit(Target::Touch, "pressure", 1.5, "begin", Some("Touch pressure"), None);
	ctl.on_edit(Target::Touch, "pressure", 1.5, "end", None, None);
	r.pass(300); // (the confirmation's dialog)
	let c = ctl.clone();
	r.run(60000, async move { c.do_save().await });
	assert_eq!(ctl.st().save_status.cls, "ok", "{}", ctl.st().save_status.text);
	assert!(ctl.st().save_status.text.starts_with("Saved and read back"));
	r.until("back", 15000, || ctl.client().is_some() && !ctl.st().lists_loading);
	assert!((ctl.find_param(Target::Touch, "pressure").unwrap().value - 1.5).abs() < 1e-6);
	assert!(ctl.virtual_rt.instrument().unwrap().board.state().resets > 0, "the board restarted on its saved flash");
	r.finish();
}

#[test]
fn panels_stage_the_shortcuts_and_a_b() {
	let Some(lib) = need_virtual("A/B") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	ctl.set_stage(true);
	assert!(ctl.st().stage);
	ctl.set_stage(false);
	ctl.set_shortcuts(true);
	assert!(ctl.st().shortcuts_open);
	ctl.set_shortcuts(false);
	play_va(&r);
	// A/B: the preset as loaded, then the edits; the board plays each
	let p = ctl.params(Target::Voice).into_iter().find(|q| q.kind == Kind::Continuous).unwrap();
	ctl.on_edit(Target::Voice, &p.name, p.min + (p.max - p.min) * 0.9, "begin", Some("x"), None);
	let edited = ctl.find_param(Target::Voice, &p.name).unwrap().value;
	ctl.on_edit(Target::Voice, &p.name, edited, "end", None, None);
	ctl.set_ab(true);
	r.pass(100);
	assert!(ctl.ab_on());
	assert_eq!(ctl.find_param(Target::Voice, &p.name).unwrap().value, p.load_value);
	assert_eq!(board_params(&r, Target::Voice)[p.index as usize].value, p.load_value);
	ctl.set_ab(false);
	r.pass(100);
	assert!(!ctl.ab_on());
	assert_eq!(ctl.find_param(Target::Voice, &p.name).unwrap().value, edited);
	assert_eq!(board_params(&r, Target::Voice)[p.index as usize].value, edited);
	assert!(!ctl.can_redo(), "A/B is not an edit");
	r.finish();
}

#[test]
fn panels_the_scale_barry_harris() {
	let Some(lib) = need_virtual("scales") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	ctl.set_key(None, Some("phrygdom"));
	assert_eq!(ctl.st().key_scale, "phrygdom");
	ctl.set_key(Some(0), Some("bh6dim"));
	let t = live_core::harmony::barry_harris_text(ctl.st().current_key.as_ref()).unwrap();
	assert!(t.contains("C6 (C E G A) + B°7"), "{t}");
	r.finish();
}

// --- params_model_test -------------------------------------------------------------------------------

#[test]
fn params_model_edits_undo_and_redo_a_b_the_board_read_back() {
	let Some(lib) = need_virtual("params model") else { return };
	let _one = one_app(); // (a board beside the apps' boards: see one_app)
	let rt_ = RealRuntime::new();
	let rt = rt_.rt();
	let board = start_board(&lib);
	rt_.block_on(async {
		let t0 = std::time::Instant::now();
		while !board.attached() && t0.elapsed() < std::time::Duration::from_secs(10) {
			rt.sleep(std::time::Duration::from_millis(20)).await;
		}
		let c = StrisoClient::new(Rc::new(VirtualBoardTransport::new(board.clone(), rt.clone())), rt.clone());
		c.connect().await.unwrap();
		// (power on is strisy, which has no voice parameters: va:classic, whose are continuous)
		let va = c.list_voices().await.unwrap().into_iter().find(|v| v.name == "va:classic").expect("va:classic").index;
		assert!(c.select_voice(va).await.expect("a reply").ok);
		let mut m = ParamsModel::new(Random::new(1));
		m.client = Some(c.clone());
		let r = c.get_params(Target::Voice).await.unwrap();
		let params = r.params.iter().cloned().map(|mut p| {
			p.load_value = p.value;
			p
		});
		m.load(Target::Voice, ParamSet::new(r.name.clone(), params.collect()));
		let p = m.list(Target::Voice).iter().find(|q| q.kind == Kind::Continuous).cloned().unwrap();
		let (was, to) = (p.value, conform_value(&p, p.min + 0.7 * (p.max - p.min)));
		assert!(!m.is_pending(Target::Voice, &p.name));
		m.on_edit(Target::Voice, &p.name, to, "begin", Some("Edit"), None, 0.0);
		m.on_edit(Target::Voice, &p.name, to, "end", None, None, 0.0);
		assert!(m.is_pending(Target::Voice, &p.name), "sent, not confirmed by the board yet");
		assert_eq!(m.pending_targets(), vec![Target::Voice]);
		assert!(m.edited());
		assert!(m.history.can_undo());
		assert!(m.take_effects().edited);
		rt.sleep(std::time::Duration::from_millis(60)).await; // the write goes out
		assert_eq!(c.get_params(Target::Voice).await.unwrap().params[p.index as usize].value, to, "the board has it");
		let v = |m: &ParamsModel| m.find_param(Target::Voice, &p.name).unwrap().value;
		m.set_ab(true, 0.0);
		assert_eq!(v(&m), was, "A: the preset");
		m.set_ab(false, 0.0);
		assert_eq!(v(&m), to, "B: the edit");
		m.undo(0.0);
		assert_eq!(v(&m), was);
		m.redo(0.0);
		assert_eq!(v(&m), to);
		rt.sleep(std::time::Duration::from_millis(60)).await;
		// the board's word: a value changed on the board replaces the app's; the preset value stays
		let back = c.get_params(Target::Voice).await.unwrap();
		m.read_back_one(Target::Voice, &back.name, back.params, &back.stale);
		assert!(!m.is_pending(Target::Voice, &p.name), "the board read it back");
		assert_eq!(v(&m), to);
		c.set_param(Target::Voice, p.index, p.min); // a console write the model did not make
		rt.sleep(std::time::Duration::from_millis(60)).await;
		let back = c.get_params(Target::Voice).await.unwrap();
		m.read_back_one(Target::Voice, &back.name, back.params, &back.stale);
		assert_eq!(v(&m), conform_value(&p, p.min));
		assert_eq!(m.find_param(Target::Voice, &p.name).unwrap().load_value, was);
		// an edit the board gets after a read-back's request (its write waits for the next turn):
		// the answer is older for it, so the app's value stays, pending, until the next read-back
		m.on_edit(Target::Voice, &p.name, to, "begin", Some("Edit"), None, 0.0);
		m.on_edit(Target::Voice, &p.name, to, "end", None, None, 0.0);
		let back = c.get_params(Target::Voice).await.unwrap();
		assert_eq!(back.stale, vec![p.index], "written after the request");
		m.read_back_one(Target::Voice, &back.name, back.params, &back.stale);
		assert_eq!(v(&m), to, "not the older answer");
		assert!(m.is_pending(Target::Voice, &p.name));
		rt.sleep(std::time::Duration::from_millis(60)).await;
		let back = c.get_params(Target::Voice).await.unwrap();
		assert!(back.stale.is_empty());
		m.read_back_one(Target::Voice, &back.name, back.params, &back.stale);
		assert_eq!(v(&m), to);
		assert!(!m.is_pending(Target::Voice, &p.name), "the next read-back confirms it");
		// an answer older than a write made before its request (the board applies a write at its
		// synth's next block): the app's value stays, pending, until an answer has it; the third
		// that disagrees is the board's word
		let old = c.get_params(Target::Voice).await.unwrap();
		m.on_edit(Target::Voice, &p.name, was, "begin", Some("Edit"), None, 0.0);
		m.on_edit(Target::Voice, &p.name, was, "end", None, None, 0.0);
		for _ in 0..2 {
			m.read_back_one(Target::Voice, &old.name, old.params.clone(), &[]);
			assert_eq!(v(&m), was, "not the older answer");
			assert!(m.is_pending(Target::Voice, &p.name));
		}
		m.read_back_one(Target::Voice, &old.name, old.params.clone(), &[]);
		assert_eq!(v(&m), to, "the board's word");
		assert!(!m.is_pending(Target::Voice, &p.name));
		c.disconnect().await;
	});
	board.dispose();
}

/// An edit is kept on this computer for its voice (the board forgets edits at a restart), also when
/// another voice is chosen before the edit's 800 ms are up.
#[test]
fn an_edit_just_before_another_voice_is_chosen_is_kept_for_its_voice() {
	let Some(lib) = need_virtual("edits kept") else { return };
	let r = vrig(lib);
	let ctl = r.ctl.clone();
	r.play_virtual();
	play_va(&r);
	let voice = ctl.st().voice_name.clone();
	let p = ctl.params(Target::Voice).into_iter().find(|p| p.kind == Kind::Continuous).unwrap();
	let to = conform_value(&p, p.min + 0.7 * (p.max - p.min));
	assert_ne!(to, p.value);
	for phase in ["begin", "change", "end"] {
		ctl.on_edit(Target::Voice, &p.name, to, phase, None, None);
	}
	let other = ctl.st().voices.iter().find(|v| v.name != voice).unwrap().index;
	let c = ctl.clone();
	r.run(10000, async move { c.select_voice(other).await });
	assert_ne!(ctl.st().voice_name, voice);
	let edits = r.store.raw("edits").expect("edits kept");
	assert_eq!(edits[&voice][Target::Voice.code().to_string()][&p.name].as_f64(), Some(to), "{edits}");
}
