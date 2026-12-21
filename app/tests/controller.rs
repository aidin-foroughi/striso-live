//! The reconnect rules and the session logic of the controller against the real firmware: a fake
//! USB backend whose Striso is the virtual board (striso_virtual; no window). Unplugged: USB says
//! nothing is there and the board restarts. What it cannot be (busy, an old firmware, a reply its
//! firmware never gives) is a canned reply (support).
mod support;

use std::rc::Rc;
use striso_proto::protocol::Target;

use striso_live::controller::{Dot, Fix, MIN_FIRMWARE, commit_of};
use striso_live::session::Mode;
use striso_live::session::session::UsbIntent;
use striso_live::store::Store;
use striso_live::virtual_support::short_version;
use striso_proto::protocol::{Kind, conform_value, parse_version};
use support::*;

fn usb_rig(lib: std::path::PathBuf, intent: Option<UsbIntent>) -> Rig {
	Rig::new(lib, RigOptions { usb: true, intent, disconnected: false, ..RigOptions::default() })
}

fn live_on(r: &Rig) {
	r.until("connected, the lists read", 15000, || r.ctl.dot() == Dot::On && !r.ctl.st().lists_loading);
}

#[test]
fn at_start_connects_right_away_when_the_user_left_the_board_connected() {
	let Some(lib) = need_virtual("at start") else { return };
	let r = usb_rig(lib, Some(UsbIntent::Connected));
	r.start();
	live_on(&r);
	assert_eq!(r.ctl.mode(), Some(Mode::Striso));
	assert_eq!(r.ctl.status(), "Connected");
	let trace = r.ctl.st().trace.clone().expect("the connect's trace");
	for k in ["connect", "version", "live"] {
		assert!(trace.contains_key(k), "{k} in {trace:?}");
	}
	assert_eq!(r.ctl.st().voices.len() as i32, r.board.as_ref().unwrap().state().voices);
	r.finish();
}

// The firmware release (v2.2.4-335, tagged) reports "2026-10-25_v2.2.4-335-0-g<sha>_all"; the app
// needs v2.2.4-338-93 or newer. It compares no version numbers: what it needs is that the firmware
// answers StcG, StcX, Stcy and StcH, so a tagged build's string is taken as it is, and its commit
// read.
#[test]
fn a_tagged_firmware_releases_version_string_parsed_its_commit_read() {
	let tagged = "2026-10-25_v2.2.4-335-0-g1a2b3c4_all";
	let v = parse_version(&format!("striso_control_strisoboard_{tagged} 0043002B3132510A33383339 STRISO")).unwrap();
	assert_eq!(v.fw, format!("strisoboard_{tagged}"));
	assert_eq!(commit_of(Some(&v.fw)).as_deref(), Some("1a2b3c4"));
	assert_eq!(commit_of(Some(tagged)).as_deref(), Some("1a2b3c4"));
	assert_eq!(short_version(tagged), "1a2b3c4");
	assert_eq!(MIN_FIRMWARE, "v2.2.4-338-93");
}

#[test]
fn the_firmware_release_connects_the_app_asks_for_what_it_needs_not_a_number() {
	let Some(lib) = need_virtual("release") else { return };
	let r = usb_rig(lib, Some(UsbIntent::Connected));
	// the board as it is, but StcV answers with the release's string
	r.usb
		.as_ref()
		.unwrap()
		.answer('V', &["striso_control_strisoboard_2026-10-25_v2.2.4-335-0-g1a2b3c4_all 0043002B3132510A33383339 STRISO"]);
	r.start();
	live_on(&r);
	assert!(r.ctl.problem().is_none());
	let fw = r.ctl.st().striso_version.clone().unwrap().fw;
	assert_eq!(fw, "strisoboard_2026-10-25_v2.2.4-335-0-g1a2b3c4_all");
	assert_eq!(commit_of(Some(&fw)).as_deref(), Some("1a2b3c4"));
	r.finish();
}

#[test]
fn an_older_firmware_no_session_the_problem_says_which_firmware_and_what_to_do() {
	let lib = virtual_lib().unwrap_or_default();
	// the firmware as released upstream: it answers StcV, not StcG, StcX, Stcy or StcH
	let usb = ScriptedUsb::new(&[('V', &["striso_control_strisoboard_v2.2.4 0043002B3132510A33383339 STRISO"])]);
	let r = Rig::new(lib, RigOptions { scripted: Some(usb), intent: Some(UsbIntent::Connected), ..RigOptions::default() });
	r.start();
	r.until("a problem", 10000, || r.ctl.problem().is_some());
	assert!(!r.ctl.connected());
	let p = r.ctl.problem().unwrap();
	assert_eq!(p.title, "This Striso needs a firmware update");
	assert!(p.detail.contains(MIN_FIRMWARE));
	assert!(p.detail.contains("runs strisoboard_v2.2.4."), "{}", p.detail);
	assert!(p.detail.contains("Flash a newer firmware"));
	assert!(p.actions.contains(&Fix::CopyVersion) && p.actions.contains(&Fix::PlayVirtual));
	r.finish();
}

#[test]
fn a_firmware_without_the_key_layout_needs_an_update_no_keys_guessed() {
	let Some(lib) = need_virtual("no StcG") else { return };
	let r = usb_rig(lib, Some(UsbIntent::Connected));
	r.usb.as_ref().unwrap().answer('G', &[]);
	assert!(r.ctl.key_layout().is_none());
	r.start();
	r.until("a problem", 10000, || r.ctl.problem().is_some());
	assert!(!r.ctl.connected());
	let p = r.ctl.problem().unwrap();
	assert_eq!(p.title, "This Striso needs a firmware update");
	assert!(p.detail.contains(MIN_FIRMWARE));
	assert!(r.ctl.key_layout().is_none());
	r.finish();
}

#[test]
fn the_key_layout_is_the_boards_kept_as_it_sent_it_for_the_next_start() {
	let Some(lib) = need_virtual("key layout") else { return };
	let r = usb_rig(lib.clone(), Some(UsbIntent::Connected));
	assert!(r.ctl.key_layout().is_none(), "no board has reported: no keys");
	r.start();
	live_on(&r);
	let c = r.ctl.client().unwrap();
	let board = r.run(5000, async move { c.get_key_layout().await.ok() }).expect("StcG");
	let l = r.ctl.key_layout().unwrap();
	assert_eq!(l.lines, board.lines);
	assert_eq!(l.keys.len(), board.keys.len());
	assert_eq!(r.ctl.live().pres.len() as i32, board.buttons);
	assert_eq!(r.store.raw("keyLayout"), Some(serde_json::json!(board.lines)));
	let store = r.store.clone();
	r.finish();
	// the next start: the last board's keys before any board reports
	let next = Rig::new(lib, RigOptions { scripted: Some(ScriptedUsb::new(&[])), store: Some(store), ..RigOptions::default() });
	let l = next.ctl.key_layout().unwrap();
	assert_eq!(l.lines, board.lines);
	assert_eq!(l.key_ids, board.key_ids);
	next.finish();
}

#[test]
fn first_launch_a_striso_on_usb_connects_by_itself_one_plugged_in_later_after_4_s() {
	let Some(lib) = need_virtual("first launch") else { return };
	let r = usb_rig(lib.clone(), None);
	r.start();
	r.until("on", 10000, || r.ctl.dot() == Dot::On);
	assert!(r.ctl.connected());
	assert_eq!(r.ctl.intent(), Some(UsbIntent::Connected));
	r.finish();

	let r2 = Rig::new(lib, RigOptions { usb: true, disconnected: false, absent: true, ..RigOptions::default() });
	r2.start();
	r2.pass(100);
	let inv = r2.ctl.invite().unwrap();
	assert_eq!(inv.title, "Plug in your Striso");
	assert_eq!(inv.actions, vec![Fix::PlayVirtual]);
	assert_eq!(r2.ctl.connect_label(), "", "nothing to end");
	r2.usb.as_ref().unwrap().present.set(true);
	r2.pass(1500);
	assert!(r2.ctl.reconnect_pending());
	assert_eq!(r2.ctl.invite().unwrap().title, "Striso found");
	assert_eq!(r2.ctl.connect_label(), "Cancel");
	r2.until("on", 10000, || r2.ctl.dot() == Dot::On);
	assert!(r2.ctl.connected());
	assert_eq!(r2.ctl.connect_label(), "Disconnect");
	r2.finish();
}

#[test]
fn at_start_stays_away_after_a_disconnect_and_when_the_board_is_plugged_in() {
	let Some(lib) = need_virtual("stays away") else { return };
	let r = usb_rig(lib, Some(UsbIntent::Off));
	r.start();
	r.pass(100);
	assert!(!r.ctl.connected());
	assert!(r.ctl.status().starts_with("Disconnected"));
	let usb = r.usb.clone().unwrap();
	usb.present.set(false);
	r.pass(2000);
	usb.present.set(true);
	r.pass(7000);
	assert!(!r.ctl.connected());
	assert!(!r.ctl.reconnect_pending());
	assert_eq!(usb.opened(), 0);
	r.finish();
}

/// The cable pulled, and the board back after its restart.
fn unplug(r: &Rig) {
	let usb = r.usb.clone().unwrap();
	let g = usb.board.usb_generation();
	pull_cable(&usb);
	let t0 = std::time::Instant::now();
	while (usb.board.usb_generation() == g || !usb.board.attached()) && t0.elapsed() < std::time::Duration::from_secs(10) {
		std::thread::sleep(std::time::Duration::from_millis(10));
	}
	assert!(usb.board.attached(), "the virtual board restarted");
}

#[test]
fn unplug_then_replug_reconnects_4_s_after_the_board_is_back() {
	let Some(lib) = need_virtual("replug") else { return };
	let r = usb_rig(lib, Some(UsbIntent::Connected));
	r.start();
	r.until("on", 10000, || r.ctl.dot() == Dot::On);
	unplug(&r);
	r.until("gone", 5000, || !r.ctl.connected());
	assert_eq!(r.ctl.status(), "Unplugged");
	assert_eq!(r.ctl.st().banner.as_ref().map(|b| b.info), Some(true));
	r.pass(3000);
	assert!(!r.ctl.connected());
	let usb = r.usb.clone().unwrap();
	usb.present.set(true);
	r.pass(1500); // the next presence poll
	assert!(r.ctl.reconnect_pending());
	assert_eq!(r.ctl.connect_label(), "Cancel");
	r.pass(2000);
	assert!(!r.ctl.connected(), "waits 4 s: a flash tool gets the board first");
	r.until("on", 10000, || r.ctl.dot() == Dot::On);
	assert!(r.ctl.connected());
	assert_eq!(usb.opened(), 2);
	r.finish();
}

#[test]
fn a_busy_board_is_retried_quietly_then_connects() {
	let Some(lib) = need_virtual("busy") else { return };
	let r = Rig::new(lib, RigOptions { usb: true, intent: Some(UsbIntent::Connected), absent: true, ..RigOptions::default() });
	r.start();
	r.pass(100);
	let usb = r.usb.clone().unwrap();
	usb.busy.set(2);
	usb.present.set(true);
	r.pass(1500);
	assert!(r.ctl.reconnect_pending());
	r.pass(4100); // first try: busy
	r.pass(50);
	assert_eq!(r.ctl.status(), "Striso busy · trying again");
	assert!(r.ctl.st().banner.is_none(), "quiet while retrying");
	r.until("on", 12000, || r.ctl.dot() == Dot::On);
	assert!(r.ctl.connected());
	assert_eq!(usb.busy.get(), 0);
	r.finish();
}

#[test]
fn cancel_while_a_reconnect_waits_no_connection_intent_off() {
	let Some(lib) = need_virtual("cancel") else { return };
	let r = Rig::new(lib, RigOptions { usb: true, intent: Some(UsbIntent::Connected), absent: true, ..RigOptions::default() });
	r.start();
	let usb = r.usb.clone().unwrap();
	usb.present.set(true);
	r.pass(1500);
	assert!(r.ctl.reconnect_pending());
	let c = r.ctl.clone();
	r.run(5000, async move { c.connect_button().await }); // Cancel
	assert!(!r.ctl.reconnect_pending());
	assert_eq!(r.ctl.intent(), Some(UsbIntent::Off));
	r.pass(6000);
	assert!(!r.ctl.connected());
	assert_eq!(usb.opened(), 0);
	r.finish();
}

#[test]
fn connect_with_no_board_a_problem_with_its_fix_no_session() {
	let Some(lib) = need_virtual("no board") else { return };
	let r = Rig::new(lib, RigOptions { usb: true, disconnected: false, absent: true, ..RigOptions::default() });
	r.start();
	let c = r.ctl.clone();
	r.run(5000, async move { c.user_connect().await });
	assert!(!r.ctl.connected());
	let p = r.ctl.problem().unwrap();
	assert_eq!(p.title, "No Striso on USB");
	assert_eq!(p.actions, vec![Fix::PlayVirtual]);
	assert_eq!(r.ctl.status(), "No Striso on USB");
	assert!(r.ctl.st().banner.is_none());
	r.usb.as_ref().unwrap().present.set(true);
	let c = r.ctl.clone();
	r.run(10000, async move { c.user_connect().await });
	r.until("on", 10000, || r.ctl.dot() == Dot::On);
	assert_eq!(r.ctl.intent(), Some(UsbIntent::Connected));
	let c = r.ctl.clone();
	r.run(5000, async move { c.user_disconnect().await });
	assert_eq!(r.ctl.intent(), Some(UsbIntent::Off));
	assert!(!r.ctl.connected());
	r.finish();
}

/// Power on is strisy, which has no voice parameters: va:classic, whose are continuous.
fn play_va(r: &Rig) {
	r.until("lists", 15000, || r.ctl.dot() == Dot::On && !r.ctl.st().lists_loading);
	let i = r.ctl.st().voices.iter().find(|v| v.name == "va:classic").expect("va:classic").index;
	let c = r.ctl.clone();
	r.run(10000, async move { c.select_voice(i).await });
	r.until("va:classic's parameters", 10000, || r.ctl.st().voice_name == "va:classic" && !r.ctl.params(Target::Voice).is_empty());
}

fn first_continuous(r: &Rig) -> striso_proto::protocol::Param {
	r.ctl.params(Target::Voice).into_iter().find(|q| q.kind == Kind::Continuous).expect("a continuous parameter")
}

#[test]
fn presets_save_recall_onto_another_voice_export_and_import() {
	let Some(lib) = need_virtual("presets") else { return };
	let r = usb_rig(lib, Some(UsbIntent::Connected));
	r.start();
	play_va(&r);
	let p = first_continuous(&r);
	r.ctl.on_edit(Target::Voice, &p.name, (p.min + p.max) / 2.0, "begin", Some("x"), None);
	let now = r.ctl.find_param(Target::Voice, &p.name).unwrap().value;
	r.ctl.on_edit(Target::Voice, &p.name, now, "end", None, None);
	let want = r.ctl.find_param(Target::Voice, &p.name).unwrap().value;
	r.ctl.save_current("Velvet");
	assert_eq!(r.ctl.st().presets.len(), 1);
	assert_eq!(r.ctl.st().presets[0].name, "Velvet");
	let files: Vec<String> = r.ctl.export_presets().into_iter().map(|(_, t)| t).collect();
	let only = r.ctl.st().presets[0].clone();
	r.ctl.delete_preset(&only);
	assert!(r.ctl.st().presets.is_empty());
	r.ctl.import_presets(&files);
	assert_eq!(r.ctl.st().presets[0].voice, r.ctl.st().voice_name);
	// to another voice and back by recalling the sound
	let other = r.ctl.st().voices.iter().find(|v| v.engine == "modal").cloned().unwrap();
	let c = r.ctl.clone();
	let i = other.index;
	r.run(10000, async move { c.select_voice(i).await });
	assert_eq!(r.ctl.st().voice_name, other.name);
	let (c, pr) = (r.ctl.clone(), r.ctl.st().presets[0].clone());
	r.run(10000, async move { c.recall_preset(&pr).await });
	assert_eq!(r.ctl.st().voice_name.split(':').next(), Some("va"));
	assert_eq!(r.ctl.find_param(Target::Voice, &p.name).unwrap().value, want);
	r.pass(200);
	let c = r.ctl.client().unwrap();
	let got = r.run(5000, async move { c.get_params(Target::Voice).await.ok() }).unwrap();
	assert!((got.params[p.index as usize].value - want).abs() < 1e-6, "on the board");
	r.finish();
}

#[test]
fn the_edited_sound_comes_back_after_a_reconnect_with_a_restore_action() {
	let Some(lib) = need_virtual("restore") else { return };
	let r = usb_rig(lib, Some(UsbIntent::Connected));
	r.start();
	// (the board restarts on strisy, its power-on voice: an effect of it is edited)
	r.until("lists", 15000, || r.ctl.dot() == Dot::On && !r.ctl.st().lists_loading && r.ctl.st().voice_name == "strisy");
	let p = r.ctl.params(Target::Fx).into_iter().find(|q| q.kind == Kind::Continuous && q.max > q.min).expect("a continuous effect");
	let v = (p.min + p.max) / 2.0 + (p.max - p.min) * 0.1;
	r.ctl.on_edit(Target::Fx, &p.name, v, "begin", Some("x"), None);
	let now = r.ctl.find_param(Target::Fx, &p.name).unwrap().value;
	r.ctl.on_edit(Target::Fx, &p.name, now, "end", None, None);
	r.ctl.frame(r.ctl.clock_ms(), 16.0);
	let want = r.ctl.find_param(Target::Fx, &p.name).unwrap().value;
	r.pass(1000); // the edits are kept after 0.8 s
	// the board restarts: its preset's values again
	unplug(&r);
	r.until("gone", 5000, || !r.ctl.connected());
	r.usb.as_ref().unwrap().present.set(true);
	r.until("back", 15000, || r.ctl.dot() == Dot::On && !r.ctl.st().lists_loading);
	assert_ne!(r.ctl.find_param(Target::Fx, &p.name).unwrap().value, want);
	let t = r.ctl.toasts().into_iter().find(|x| x.action.as_deref() == Some("Restore")).expect("a Restore toast");
	assert!(t.text.contains("is back"));
	(t.on_action.unwrap())();
	assert_eq!(r.ctl.find_param(Target::Fx, &p.name).unwrap().value, want);
	assert!(r.ctl.can_undo());
	r.pass(200);
	let c = r.ctl.client().unwrap();
	let got = r.run(5000, async move { c.get_params(Target::Fx).await.ok() }).unwrap();
	assert!((got.params[p.index as usize].value - want).abs() < 1e-6, "restored on the board");
	r.finish();
}

#[test]
fn an_edit_shows_pending_until_the_board_reads_it_back() {
	let Some(lib) = need_virtual("pending") else { return };
	let r = usb_rig(lib, Some(UsbIntent::Connected));
	r.start();
	play_va(&r);
	let p = first_continuous(&r);
	let v = conform_value(&p, p.min + 0.8 * (p.max - p.min));
	r.ctl.on_edit(Target::Voice, &p.name, v, "begin", Some("x"), None);
	r.ctl.on_edit(Target::Voice, &p.name, v, "end", None, None);
	assert!(r.ctl.sound().is_pending(Target::Voice, &p.name));
	r.until("confirmed by the board", 4000, || !r.ctl.sound().is_pending(Target::Voice, &p.name));
	assert!((r.ctl.find_param(Target::Voice, &p.name).unwrap().value - v).abs() < 1e-6);
	let c = r.ctl.client().unwrap();
	let got = r.run(5000, async move { c.get_params(Target::Voice).await.ok() }).unwrap();
	assert!((got.params[p.index as usize].value - v).abs() < 1e-6);
	r.finish();
}

#[test]
fn hero_knobs_are_the_boards_a_name_it_does_not_list_is_an_error_not_a_guess() {
	let Some(lib) = need_virtual("heroes") else { return };
	let r = usb_rig(lib, Some(UsbIntent::Connected));
	r.start();
	play_va(&r);
	r.until("heroes", 15000, || !r.ctl.main_knobs().is_empty());
	assert_eq!(r.ctl.st().voice_name, "va:classic");
	let names = |v: Vec<striso_proto::protocol::Param>| v.into_iter().map(|p| p.name).collect::<Vec<_>>();
	assert_eq!(names(r.ctl.main_knobs()), ["cut_base", "res", "cut_env", "drive", "saw2_detune", "sub", "release", "vibrato"]);
	assert_eq!(names(r.ctl.main_fx()), ["rvmix", "dlmix"]);
	assert!(r.ctl.hero_missing().is_empty());
	// a board that names a knob its list does not have (no firmware does: a canned StcH)
	let cur = r.ctl.st().current;
	let line = format!("H {cur} cut_base no_such_knob res | rvmix");
	r.usb.as_ref().unwrap().answer('H', &[&line]);
	let c = r.ctl.clone();
	r.run(10000, async move { c.sync_voice().await });
	assert_eq!(names(r.ctl.main_knobs()), ["cut_base", "res"], "only what the board lists");
	assert_eq!(r.ctl.hero_missing(), vec!["no_such_knob".to_string()]);
	r.finish();
}

#[allow(dead_code)]
fn _uses(_: Rc<Store>) {}
