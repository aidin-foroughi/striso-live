//! striso_proto's StrisoClient against the virtual board (the firmware's own code through
//! striso_virtual): connect, lists, voices, live parameters and their undo, touch and key
//! parameters, StcK tunings and StcN's quarter-tone labels, settings keys, saving to the board
//! through its bootloader's drive, A/B of parameter sets, a reset and the reconnect; engine packages
//! in the board's slots; the voice keys. (Its audio: virtual_board_audio.rs.)
//!
//! Needs the library: build it in the firmware checkout (cmake --preset host-virtual && cmake
//! --build --preset host-virtual), found through $STRISO_VIRTUAL_LIB, $STRISO_FW_DIR or
//! ../striso-control-firmware; the tests skip with the reason when it is not there.
mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use striso_proto::client::{ClientError, INSTALL_STALL, StrisoClient};
use striso_proto::modules::{InstallStep, ModuleDone, SlotState};
use striso_proto::playable::PlayableBoard;
use striso_proto::protocol::{Cmd, Idc, Kind, Src, Target, conform_value};
use striso_proto::rt::Rt;
use striso_proto::save_touch::{SaveTouchOptions, save_touch};
use striso_proto::transport::WRITE_TIMEOUT;
use striso_proto::tuning::TuningInfo;
use striso_proto::voice_keys::VoiceKeyState;
use striso_proto::{Transport, UsbErrorCode};
use striso_virtual::{BoardOptions, VirtualBoard, VirtualBoardTransport, VirtualPlayer};
use support::{TempDir, boot, connect, run, sleep, until10};

fn realtime(o: BoardOptions) -> VirtualBoard {
	let b = VirtualBoard::new(&support::library(), o).expect("a board");
	b.start_realtime(0);
	b
}

// --- the client on the virtual board ----------------------------------------------------------------

/// Slow (about 74 s: the board reads its console at about 64 KB/s): `cargo test -p striso-virtual
/// -- --ignored`; the install gate runs it. The refuse-and-resume logic itself: console_write.rs.
#[test]
#[ignore = "slow (minutes): the install gate runs it"]
fn a_write_past_what_the_console_buffers_goes_through_in_pieces_waiting_while_it_drains() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let b = realtime(BoardOptions::default());
		let t = VirtualBoardTransport::new(b.clone(), rt.clone());
		t.open().await.expect("open");
		let mut data = t.take_data();
		// 4.5 MB of zero bytes (no command) in one write: past the 4 MB the host buffers, so a piece
		// is refused (sv_console_write's 0) until the board has read some; the write waits and goes
		// on, and is done when the board has taken the last byte
		let big = vec![0u8; 4608 * 1024];
		let t0 = Instant::now();
		t.write(big, Duration::from_secs(120)).await.expect("written");
		println!("4.5 MB taken by the board in {} ms", t0.elapsed().as_millis());
		t.write(Cmd::version(), WRITE_TIMEOUT).await.expect("StcV");
		let mut text = String::new();
		let w = Instant::now();
		while !text.contains("\n") && w.elapsed() < Duration::from_secs(10) {
			if let Ok(bytes) = data.try_recv() {
				text.extend(bytes.iter().filter(|c| c.is_ascii_graphic() || **c == b' ' || **c == b'\n').map(|c| *c as char));
			}
			sleep(&rt, 20).await;
		}
		assert!(text.contains(&b.firmware_version()), "every byte went through, and the console answers after them: {text:?}");
		t.close().await;
		b.dispose();
	});
}

#[test]
fn connect_the_version_the_voice_list_every_parameter_list() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let (b, c) = (&s.b, &s.c);
		let v = c.get_version().await.expect("the version");
		assert!(v.line.starts_with(&b.firmware_version()));
		assert!(v.line.contains("virtual"));
		let voices = c.list_voices().await.expect("the voices");
		assert_eq!(voices.len() as i32, b.state().voices);
		assert_eq!(voices[0].name, "strisy");
		let current: Vec<_> = voices.iter().filter(|x| x.current).map(|x| x.name.as_str()).collect();
		assert_eq!(current, vec!["strisy"], "power on is strisy");
		for t in [Target::Voice, Target::Fx, Target::Touch, Target::Keys] {
			let p = c.get_params(t).await.expect("a list");
			assert_eq!(p.params.len() as i32, p.count);
		}
		let touch: Vec<String> = c.get_params(Target::Touch).await.unwrap().params.into_iter().map(|p| p.name).collect();
		assert_eq!(touch, ["pressure", "velocity", "tilt", "bend", "threshold"]);
		assert_eq!(c.get_params(Target::Keys).await.unwrap().params.len(), 61);
		assert!(c.get_load().await.is_ok());
	});
}

#[test]
fn voice_switch_the_board_says_so_lists_it_as_current_its_parameters_follow() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let voices = c.list_voices().await.expect("the voices");
		let violin = voices.iter().find(|x| x.name == "bowed:violin").expect("bowed:violin");
		let sel = c.select_voice(violin.index).await.expect("a reply");
		assert!(sel.ok);
		assert_eq!(sel.name.as_deref(), Some("bowed:violin"));
		let current: Vec<_> = c.list_voices().await.expect("the voices").into_iter().filter(|x| x.current).map(|x| x.name).collect();
		assert_eq!(current, ["bowed:violin"]);
		assert_eq!(c.get_params(Target::Voice).await.unwrap().name, "bowed:violin");
		assert!(!c.select_voice(120).await.expect("a reply").ok);
	});
}

#[test]
fn live_parameters_a_write_lands_an_undo_restores_it_exactly() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		// (power on is strisy: an engine with continuous parameters first)
		let va = c.list_voices().await.unwrap().into_iter().find(|v| v.name == "va:classic").expect("va:classic").index;
		assert!(c.select_voice(va).await.expect("a reply").ok);
		let before = c.get_params(Target::Voice).await.unwrap().params;
		let p = before.iter().find(|x| x.kind == Kind::Continuous && x.max > x.min).expect("a continuous parameter").clone();
		let target = conform_value(&p, p.min + 0.25 * (p.max - p.min));
		c.set_param(Target::Voice, p.index, target);
		sleep(&rt, 80).await;
		assert_eq!(c.get_params(Target::Voice).await.unwrap().params[p.index as usize].value, target);
		c.set_param(Target::Voice, p.index, p.value); // undo
		sleep(&rt, 80).await;
		let after = c.get_params(Target::Voice).await.unwrap().params;
		assert_eq!(after.iter().map(|x| x.value).collect::<Vec<_>>(), before.iter().map(|x| x.value).collect::<Vec<_>>());
		// a write the board refuses comes back as Q err
		let err = c.q_errors.next();
		c.set_param(Target::Voice, 250, 1.0);
		let e = rt.timeout(Duration::from_secs(2), err).await.expect("a Q err in time");
		assert_eq!(e.index, 250);
	});
}

#[test]
fn touch_and_key_parameters_clamped_as_the_firmware_does() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		c.set_param(Target::Touch, 0, 2.5);
		c.set_param(Target::Touch, 1, 99.0); // clamped to 4
		c.set_param(Target::Keys, 30, 1.25);
		sleep(&rt, 80).await;
		let t = c.get_params(Target::Touch).await.unwrap().params;
		assert_eq!(t[0].value, 2.5);
		assert_eq!(t[1].value, 4.0);
		assert_eq!(c.get_params(Target::Keys).await.unwrap().params[30].value, 1.25);
	});
}

#[test]
fn stck_tunings_and_stcn_the_pitches_and_the_quarter_tone_labels_follow_the_tuning() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let t12 = c.get_tuning().await.expect("the tuning");
		assert_eq!(t12.notes.len(), 61);
		assert!(t12.is_plain12());
		// the settings card's tunings 1..8: StcK 36 38 23 25 27 29 31 33; one with a fifth off 700 cents
		let mut other: Option<TuningInfo> = None;
		for id in [36, 38, 23, 25, 27, 29, 31, 33] {
			assert!(c.press_settings_key(id).await.expect("a reply").ok);
			let t = c.get_tuning().await.expect("the tuning");
			assert_eq!(t.notes.len(), 61);
			if (t.fifth_cents() - 700.0).abs() > 5.0 {
				other = Some(t);
				break;
			}
		}
		let other = other.expect("a settings card tuning with a fifth other than 700 cents");
		let keys = c.get_key_layout().await.expect("the key layout");
		let n = keys.key_number_of(keys.key_ids[0]).expect("a key number");
		assert_ne!(other.notes[&n], t12.notes[&n], "the key plays the other tuning's pitch");
		// back to 12-TET
		assert!(c.press_settings_key(34).await.expect("a reply").ok);
		assert!(c.get_tuning().await.expect("the tuning").is_plain12());
	});
}

#[test]
fn settings_keys_the_whitelist_answers_ok_the_rest_is_refused() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		for id in [0, 34, 35, 18, 63] {
			assert!(c.press_settings_key(id).await.expect("a reply").ok, "K {id}");
		}
		for id in [67, 65, 11, 17, 51, 1] {
			assert!(!c.press_settings_key(id).await.expect("a reply").ok, "K {id}");
		}
		// the voice keys switch the engine (24: bowed)
		assert!(c.press_settings_key(24).await.expect("a reply").ok);
		let current: Vec<_> = c.list_voices().await.expect("the voices").into_iter().filter(|x| x.current).map(|x| x.name).collect();
		assert_eq!(current.len(), 1);
		assert!(current[0].starts_with("bowed:"));
	});
}

#[test]
fn a_b_two_parameter_sets_swapped_over_the_console_come_back_exactly() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let ps = c.get_params(Target::Voice).await.unwrap().params;
		let a: Vec<f64> = ps.iter().map(|p| p.value).collect();
		let b2: Vec<f64> =
			ps.iter().map(|p| if p.kind == Kind::Continuous { conform_value(p, p.min + 0.7 * (p.max - p.min)) } else { p.value }).collect();
		for _ in 0..2 {
			for set in [&b2, &a] {
				for (i, v) in set.iter().enumerate() {
					c.set_param(Target::Voice, i as u8, *v);
				}
				sleep(&rt, 150).await;
				assert_eq!(c.get_params(Target::Voice).await.unwrap().params.iter().map(|p| p.value).collect::<Vec<_>>(), *set);
			}
		}
	});
}

#[test]
fn the_binary_stream_injected_keys_and_the_boards_motion_arrive_as_stream_messages() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let (b, c) = (&s.b, &s.c);
		let got = Rc::new(RefCell::new(Vec::new()));
		let g = got.clone();
		c.set_on_stream(Some(Rc::new(move |src, id, _v: &[i32], _n| g.borrow_mut().push((src, id)))));
		c.start_stream();
		sleep(&rt, 100).await;
		b.inject_key(30, 3000, 2000, 0, 0);
		sleep(&rt, 100).await;
		b.inject_key(30, 0, 0, 0, 0);
		sleep(&rt, 50).await;
		let got = got.borrow();
		assert!(got.contains(&(Src::Dis, 30)));
		assert!(got.iter().filter(|m| m.0 == Src::Accel).count() > 2); // ~60 a second
	});
}

// --- save, reset, reconnect -----------------------------------------------------------------------

/// Save to Striso: the config through the bootloader's drive (as the app does it).
async fn save_through_the_drive(rt: &Rt, b: &VirtualBoard, c: &Rc<StrisoClient>, backups: &TempDir) {
	let config = c.get_config_uf2().await.expect("the config");
	c.send(Cmd::bootloader()).await.expect("the bootloader asked");
	c.disconnect().await;
	let b2 = b.clone();
	until10(rt, move || b2.in_bootloader()).await;
	let drive = b.drive_path().expect("the update drive");
	let mut o = SaveTouchOptions::new(backups.path().display().to_string());
	o.roots = Some(Box::new(move || vec![drive.clone()]));
	o.drive_timeout = Duration::from_secs(5);
	let res = save_touch(rt, &config, o).await;
	assert!(res.ok, "{}", res.message);
	let b2 = b.clone();
	until10(rt, move || b2.attached()).await;
}

#[test]
fn save_to_striso_stcc_stcb_the_update_drive_save_touch_the_restart_the_values_read_back() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let b = realtime(BoardOptions::default());
		let c = connect(&rt, &b).await;
		let touch = c.get_params(Target::Touch).await.unwrap().params;
		let keys = c.get_params(Target::Keys).await.unwrap().params;
		c.set_param(Target::Touch, touch.iter().position(|p| p.name == "pressure").expect("pressure") as u8, 1.75);
		c.set_param(Target::Keys, keys.iter().position(|p| p.name == "D_3").expect("D_3") as u8, 1.4);
		c.get_params(Target::Keys).await.ok(); // the writes landed
		// the firmware builds the config from what it plays now
		assert_eq!(c.get_config_uf2().await.expect("the config").len() % 512, 0);
		let backups = TempDir::new("sv_backup");
		save_through_the_drive(&rt, &b, &c, &backups).await;
		let c = connect(&rt, &b).await;
		assert!((c.get_params(Target::Touch).await.unwrap().params[0].value - 1.75).abs() < 1e-6);
		let d3 = c.get_params(Target::Keys).await.unwrap().params.into_iter().find(|p| p.name == "D_3").expect("D_3");
		assert!((d3.value - 1.4).abs() < 1e-6);
		c.disconnect().await;
		// kept in the board's flash: a new board from it has them too
		let b2 = realtime(BoardOptions { flash: Some(b.flash()), ..Default::default() });
		let c2 = connect(&rt, &b2).await;
		assert!((c2.get_params(Target::Touch).await.unwrap().params[0].value - 1.75).abs() < 1e-6);
		c2.disconnect().await;
		b2.dispose();
		b.dispose();
	});
}

#[test]
fn a_reset_settings_and_key_67_ends_the_connection_a_new_one_comes_after_the_restart() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let b = realtime(BoardOptions::default());
		let c = connect(&rt, &b).await;
		let closed = c.closed.next();
		let p = VirtualPlayer::new(b.clone(), rt.clone());
		p.control(Idc::ALT, true);
		p.press(67, 0.4, 0.0, 0.0, 0.0);
		sleep(&rt, 30).await;
		p.release(67, 0.3);
		p.control(Idc::ALT, false);
		let why = rt.timeout(Duration::from_secs(3), closed).await.expect("the connection ended in time");
		assert_eq!(why.map(|e| e.code), Some(UsbErrorCode::Unplugged));
		let b2 = b.clone();
		until10(&rt, move || b2.attached()).await;
		assert_eq!(b.state().resets, 1);
		let c2 = connect(&rt, &b).await;
		assert!(c2.get_version().await.expect("the version").line.starts_with(&b.firmware_version()));
		c2.disconnect().await;
		p.dispose();
		b.dispose();
	});
}

// --- engine modules (module_store) ------------------------------------------------------------------
// sv_options.module_store: engine packages put into the board's slots over the console (Stci), listed
// (Stco), loaded after the built-in engines from the next start, erased (Stcz). The packages: this
// PC's, from the firmware's build (virtual/tests/packages, through $STRISO_PACKAGE_DIR or
// $STRISO_FW_DIR), and a board-only one (build/firmware/modules) that Virtual refuses.

#[test]
fn a_package_into_a_slot_its_voices_from_the_next_start_erased_again() {
	let _g = support::serial();
	need_library!();
	let Some(pc) = support::test_package("accordion") else {
		eprintln!("skipped: no engine packages built");
		return;
	};
	let arm_only = support::arm_package("sine");
	run(|rt| async move {
		let dir = TempDir::new("sv-modules");
		let store = dir.file("modules.bin");
		let opts = || BoardOptions { module_store: Some(store.clone()), ..Default::default() };
		let b = realtime(opts());
		let c = connect(&rt, &b).await;
		let Some(slots) = c.list_module_slots().await.ok().map(|m| m.slots) else {
			eprintln!("skipped: this build has no engine slots (Stco)");
			b.dispose();
			return;
		};
		assert!(slots.iter().all(|s| s.state == SlotState::Empty));
		let own = c.list_voices().await.expect("the voices");
		let seen = Rc::new(RefCell::new(Vec::new()));
		let sn = seen.clone();
		let bytes = std::fs::read(&pc).expect("the package");
		let r = c.install_module(&bytes, INSTALL_STALL, Some(Rc::new(move |step| sn.borrow_mut().push(step)))).await;
		let done = r.expect("installed").done;
		// the slot is written once every byte came (and was checked)
		assert_eq!(seen.borrow().last().copied(), Some(InstallStep::Writing { slot: done.slot }));
		let listed: Vec<_> = c.list_module_slots().await.unwrap().slots.into_iter().filter(|s| s.holds_engine()).collect();
		assert_eq!(listed.len(), 1);
		assert_eq!((listed[0].slot, listed[0].id.clone(), listed[0].state), (done.slot, Some(done.id.clone()), SlotState::Ok));
		assert_eq!(c.list_voices().await.expect("the voices").len(), own.len(), "loaded at the next start");
		if let Some(arm) = &arm_only {
			let a = c.install_module(&std::fs::read(arm).expect("the package"), INSTALL_STALL, None).await;
			assert!(matches!(a, Err(ClientError::Refused(why)) if !why.is_empty()), "a board-only package has no image for this PC");
		}
		c.disconnect().await;
		b.dispose();

		let b = realtime(opts());
		let c = connect(&rt, &b).await;
		let voices = c.list_voices().await.expect("the voices");
		let names: Vec<_> = voices.iter().take(own.len()).map(|v| v.name.clone()).collect();
		assert_eq!(names, own.iter().map(|v| v.name.clone()).collect::<Vec<_>>(), "the built-in engines first");
		let added = &voices[own.len()..];
		assert!(!added.is_empty());
		assert!(added.iter().all(|v| v.engine == done.id));
		assert!(c.select_voice(added[0].index).await.is_ok_and(|s| s.ok));
		assert_eq!(c.erase_module_slot(listed[0].slot).await, Ok(()));
		assert!(!c.list_module_slots().await.unwrap().slots.iter().any(|s| s.holds_engine()));
		c.disconnect().await;
		b.dispose();

		let b = realtime(opts());
		let c = connect(&rt, &b).await;
		assert_eq!(c.list_voices().await.expect("the voices").len(), own.len(), "erased: gone at the next start");
		c.disconnect().await;
		b.dispose();
	});
}

/// The voice keys (Stca, StcA): an engine from a slot (a package of an engine the build doesn't link
/// in, the first of these the board takes) put on a free key, played from it, the board's config
/// (Stcc) saved through its drive with save_touch, and the key still holds it after the restart; a
/// board without the module shows the key missing.
#[test]
fn voice_keys_an_engine_from_a_slot_on_a_key_kept_by_save_to_striso_missing_without_it() {
	let _g = support::serial();
	need_library!();
	let candidates: Vec<String> = ["reed", "sine"].iter().filter_map(|id| support::test_package(id)).collect();
	if candidates.is_empty() {
		eprintln!("skipped: no package of an engine the build lacks (reed.awvapkg or sine.awvapkg in $STRISO_PACKAGE_DIR)");
		return;
	}
	run(|rt| async move {
		let dir = TempDir::new("sv-keys");
		let store = dir.file("modules.bin");
		let opts = || BoardOptions { module_store: Some(store.clone()), ..Default::default() };
		let b = realtime(opts());
		let c = connect(&rt, &b).await;
		if c.list_module_slots().await.is_err() {
			eprintln!("skipped: this build has no engine slots (Stco)");
			c.disconnect().await;
			b.dispose();
			return;
		}
		let built_in: std::collections::BTreeSet<String> =
			c.list_voices().await.expect("the voices").into_iter().map(|v| v.engine).collect();
		let mut put: Option<ModuleDone> = None;
		let mut refused = Vec::new();
		for p in &candidates {
			let r = c.install_module(&std::fs::read(p).expect("the package"), INSTALL_STALL, None).await;
			if let Some(d) = r.as_ref().ok().map(|r| r.done.clone()).filter(|d| !built_in.contains(&d.id)) {
				put = Some(d);
				break;
			}
			let name = std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
			refused.push(format!("{name}: {}", r.as_ref().err().map_or_else(|| "built in".into(), |e| e.to_string())));
			if let Ok(r) = &r {
				assert_eq!(c.erase_module_slot(r.done.slot).await, Ok(()));
			}
		}
		let Some(put) = put else {
			eprintln!("skipped: the board takes none of the packages ({})", refused.join("; "));
			c.disconnect().await;
			b.dispose();
			return;
		};
		let id = put.id.clone();
		c.disconnect().await;
		b.dispose();
		let b = realtime(opts()); // a module loads at the next start
		let c = connect(&rt, &b).await;
		let Some(vk0) = c.get_voice_keys().await.ok() else {
			eprintln!("skipped: this build has no voice keys (Stca)");
			c.disconnect().await;
			b.dispose();
			return;
		};
		assert!(vk0.get(14).expect("key 14").empty());
		assert_eq!(vk0.get(26).expect("key 26").engine.as_deref(), Some("wind"));
		let entry = c.list_voices().await.expect("the voices").into_iter().find(|v| v.engine == id).expect("its voice").index;
		let a = c.assign_voice_key(14, entry).await.expect("a reply");
		assert!(a.ok);
		assert_eq!(a.engine.as_deref(), Some(id.as_str()));
		sleep(&rt, 30).await;
		let vk = c.get_voice_keys().await.expect("the voice keys");
		assert_eq!(vk.get(14).expect("key 14").state, VoiceKeyState::Ok);
		assert!(vk.get(14).expect("key 14").colour.is_some_and(|c| c != 0), "its own colour, from its descriptor");
		let short: String = id.chars().take(8).collect();
		assert!(vk.edits.iter().any(|e| e.to_string() == format!("a set sGv14a {short}")));
		let layout = c.get_settings_layout().await.expect("the layout");
		assert_eq!(layout.get(14).expect("key 14").engine.as_deref(), Some(id.as_str()));
		assert!(!layout.get(14).expect("key 14").short.is_empty());
		// played from the key: Settings + key 14 selects it
		assert!(c.press_settings_key(14).await.is_ok_and(|r| r.ok));
		let b2 = b.clone();
		until10(&rt, move || b2.state().voice == entry).await;
		// Save to Striso: the board's edits, through the drive; the restart; the key holds the engine
		assert!(!c.get_params(Target::Touch).await.unwrap().params.is_empty());
		assert!(!c.get_params(Target::Keys).await.unwrap().params.is_empty());
		let backups = TempDir::new("sv_backup");
		save_through_the_drive(&rt, &b, &c, &backups).await;
		let c = connect(&rt, &b).await;
		let after = c.get_voice_keys().await.expect("the voice keys");
		assert_eq!(after.get(14).expect("key 14").engine.as_deref(), Some(id.as_str()));
		assert_eq!(after.get(14).expect("key 14").state, VoiceKeyState::Ok);
		assert!(after.saved(), "nothing left to write");
		c.disconnect().await;
		// the same settings, without the module (empty slots): the key is missing (no other engine on it)
		let b2 = realtime(BoardOptions { flash: Some(b.flash()), empty_slots: true, ..Default::default() });
		let c2 = connect(&rt, &b2).await;
		let bare = c2.get_voice_keys().await.expect("the voice keys");
		assert_eq!(bare.get(14).expect("key 14").state, VoiceKeyState::Missing);
		assert_eq!(bare.get(14).expect("key 14").engine.as_deref(), Some(id.as_str()));
		assert!(c2.get_settings_layout().await.expect("the layout").get(14).is_none());
		assert!(c2.press_settings_key(14).await.is_ok_and(|r| !r.ok));
		c2.disconnect().await;
		b2.dispose();
		b.dispose();
	});
}
