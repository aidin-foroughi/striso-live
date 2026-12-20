//! The app's controller against the virtual Striso (the firmware's own code, striso_virtual): as
//! the USB board (a fake USB backend whose transport is a virtual board) and as Virtual: connect,
//! the lists, voice switch, a live parameter and its undo, A/B, touch and key parameters, StcK
//! tunings and the quarter-tone labels, the settings overlay's clicks, Save to Striso through the
//! virtual board's bootloader drive, a reset and the reconnect; builds switched and installed; the
//! board's presets; the dials. With the native audio library ($STRISO_AUDIO_LIB, its null backend:
//! no device opened): Virtual's sound and its MIDI inputs.
mod support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;
use striso_proto::protocol::Target;

use serde_json::json;
use sha2::{Digest, Sha256};
use striso_audio::{AudioRoute, BACKEND_NULL, MidiBackend, NativeAudioBackend, NativeMidiBackend};
use striso_live::app_log::app_log;
use striso_live::controller::{AppController, AppDeps, AppOptions, Dot, Fix};
use striso_live::firmware_library::{absolute, virtual_platform};
use striso_live::session::Mode;
use striso_live::session::session::UsbIntent;
use striso_live::store::Store;
use striso_proto::playable::PlayableBoard;
use striso_proto::presets::describe_preset_file;
use striso_proto::protocol::{Idc, Kind, conform_value, select_voice_command, settings_key_command};
use striso_proto::rt::ManualRuntime;
use striso_virtual::{SV_API_VERSION, StrisoVirtualLib, VirtualPlayer};
use support::*;

/// One test at a time here: the native audio library and the builds loaded and unloaded are the
/// process's (a library let go of while another test's board runs on it would crash).
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn one() -> std::sync::MutexGuard<'static, ()> {
	ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn names(v: Vec<striso_proto::protocol::Param>) -> Vec<String> {
	v.into_iter().map(|p| p.name).collect()
}

fn board_value(r: &Rig, t: Target, index: u8) -> f64 {
	let c = r.ctl.client().expect("a console");
	r.run(5000, async move { c.get_params(t).await.ok() }).expect("the list").params[index as usize].value
}

fn virtual_rig(lib: PathBuf, on_disk: bool) -> Rig {
	Rig::new(lib, RigOptions { on_disk, ..RigOptions::default() })
}

fn virtual_live(r: &Rig) {
	r.until("Virtual live", 15000, || r.ctl.dot() == Dot::Virtual && !r.ctl.st().lists_loading);
}

#[test]
fn the_controller_on_the_virtual_board_as_the_usb_striso() {
	let _one = one();
	let Some(lib) = need_virtual("usb striso") else { return };
	let r = Rig::new(lib, RigOptions { usb: true, intent: Some(UsbIntent::Connected), ..RigOptions::default() });
	let b = r.board.clone().unwrap();
	let ctl = r.ctl.clone();
	r.start();
	r.until("on", 15000, || ctl.dot() == Dot::On && !ctl.st().lists_loading);
	assert_eq!(ctl.mode(), Some(Mode::Striso));
	assert!(ctl.st().version.as_ref().unwrap().line.starts_with(&b.firmware_version()));
	assert_eq!(ctl.st().voices.len() as i32, b.state().voices);
	assert_eq!(ctl.st().voice_name, "va:classic");

	// voice switch
	let voice = |n: &str| ctl.st().voices.iter().find(|v| v.name == n).map(|v| v.index).unwrap();
	let violin = voice("bowed:violin");
	let c = ctl.clone();
	r.run(10000, async move { c.select_voice(violin).await });
	r.until("violin", 5000, || ctl.st().voice_name == "bowed:violin" && !ctl.params(Target::Voice).is_empty());
	// the hero knobs are the firmware's (StcH): the engine's list, a preset's own, every name listed
	r.until("heroes", 5000, || !ctl.main_knobs().is_empty());
	assert_eq!(names(ctl.main_knobs()), ["force_hi", "pos", "rosin", "bright", "body_amt", "damp", "vibrato", "ensemble"]);
	assert_eq!(names(ctl.main_fx()), ["rvmix", "dlmix"]);
	assert!(ctl.hero_missing().is_empty());
	let section = voice("bowed:section");
	let c = ctl.clone();
	r.run(10000, async move { c.select_voice(section).await });
	r.until("section", 5000, || ctl.st().voice_name == "bowed:section" && !ctl.main_knobs().is_empty());
	assert_eq!(ctl.main_knobs()[0].name, "ensemble", "the preset's own heroes");
	let c = ctl.clone();
	r.run(10000, async move { c.select_voice(violin).await });
	r.until("violin again", 5000, || ctl.st().voice_name == "bowed:violin" && !ctl.main_knobs().is_empty());

	// a live parameter and its undo: the board has the value, then the old one again
	let p = ctl.params(Target::Voice).into_iter().find(|x| x.kind == Kind::Continuous).unwrap();
	let was = p.value;
	let to = p.min + 0.3 * (p.max - p.min);
	ctl.on_edit(Target::Voice, &p.name, to, "begin", Some("Edit"), None);
	ctl.on_edit(Target::Voice, &p.name, to, "end", None, None);
	r.pass(200);
	assert_eq!(board_value(&r, Target::Voice, p.index), conform_value(&p, to));
	assert!(ctl.edited());
	// A/B: A is the preset on the board, B the edit
	ctl.set_ab(true);
	r.pass(200);
	assert_eq!(board_value(&r, Target::Voice, p.index), was);
	ctl.set_ab(false);
	r.pass(200);
	assert_ne!(board_value(&r, Target::Voice, p.index), was);
	ctl.undo();
	r.pass(200);
	assert_eq!(board_value(&r, Target::Voice, p.index), was);

	// touch and key parameters
	ctl.set_value(Target::Touch, "pressure", 1.6, true, true);
	ctl.set_value(Target::Keys, "D_3", 1.3, true, true);
	r.pass(200);
	assert!((board_value(&r, Target::Touch, 0) - 1.6).abs() < 1e-6);
	assert!((board_value(&r, Target::Keys, 30) - 1.3).abs() < 1e-6);

	// StcK: a tuning from the settings overlay, StcN, the quarter-tone labels
	ctl.toggle_settings(Some(true));
	assert!(ctl.settings_click(38)); // tuning 2
	r.until("tuning 2", 5000, || ctl.st().tuning.as_ref().is_some_and(|t| t.index == 2));
	assert!(!ctl.st().tuning.as_ref().unwrap().is_plain12());
	let ids = ctl.key_layout().unwrap().key_ids.clone();
	let id = ids.into_iter().find(|k| ctl.qt_label(*k).is_some_and(|q| q.cents_from12.abs() > 1.0)).expect("a key off 12-TET");
	assert!(!ctl.qt_label(id).unwrap().name().is_empty());
	// a voice key on the overlay picks the engine (24: bowed, 20: va)
	assert!(ctl.settings_click(20));
	r.until("va", 5000, || ctl.st().voice_name.starts_with("va:"));
	// the panic key is allowed
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.press_settings_key(63).await }));
	ctl.toggle_settings(Some(false));

	// the board changes behind the app's back (a console write the app does not interpret, the
	// instrument's own buttons): the app shows what the board then reports, by its change counter
	assert_eq!(
		ctl.st().settings_layout.get(24).and_then(|k| k.engine.clone()).as_deref(),
		Some("bowed"),
		"the overlay is the firmware's (StcX)"
	);
	let cello = voice("bowed:cello");
	let c = ctl.client().unwrap();
	let _ = r.run(5000, async move { c.send(select_voice_command(cello).unwrap()).await });
	r.until("cello", 5000, || ctl.st().voice_name == "bowed:cello" && ctl.st().board_state.as_ref().and_then(|s| s.voice()) == Some(cello));
	let c = ctl.client().unwrap();
	let _ = r.run(5000, async move { c.send(settings_key_command(36).unwrap()).await }); // tuning 1, pressed by someone else
	r.until("tuning 1", 5000, || {
		ctl.st().board_state.as_ref().and_then(|s| s.tuning()) == Some(1) && ctl.st().tuning.as_ref().is_some_and(|t| t.index == 1)
	});
	let pl = VirtualPlayer::new(b.clone(), r.rt.clone());
	pl.control(Idc::ALT, true);
	std::thread::sleep(Duration::from_millis(30));
	pl.control(Idc::OCT_UP, true);
	std::thread::sleep(Duration::from_millis(30));
	pl.control(Idc::OCT_UP, false);
	pl.control(Idc::ALT, false);
	r.until("transposed", 4000, || ctl.live().transpose == 1);
	assert!(ctl.st().board_state.as_ref().unwrap().transpose().unwrap() > 0.5, "a semitone up, as the board says");

	// a reset of the board: the app sees it go and comes back to it
	pl.control(Idc::ALT, true);
	pl.press(67, 0.4, 0.0, 0.0, 0.0);
	std::thread::sleep(Duration::from_millis(20));
	pl.release(67, 0.0);
	pl.control(Idc::ALT, false);
	r.until("gone", 5000, || ctl.client().is_none());
	r.until("back", 20000, || ctl.dot() == Dot::On && !ctl.st().lists_loading);
	assert_eq!(b.state().resets, 1);
	r.finish();
}

#[test]
fn virtual_played_by_hand_saved_to_its_flash_through_its_drive() {
	let _one = one();
	let Some(lib) = need_virtual("virtual save") else { return };
	let r = virtual_rig(lib, false);
	let ctl = r.ctl.clone();
	r.play_virtual();
	assert!(ctl.status().starts_with("Virtual ·"), "{}", ctl.status());
	assert!(ctl.playable());
	assert_eq!(ctl.st().voices.len() as i32, ctl.virtual_rt.instrument().unwrap().board.state().voices);
	// mono on the firmware itself: key 9 switches it, StcY reports it, the app reads it back
	let was = ctl.mono().expect("this firmware reports mono= in StcY");
	assert_eq!(ctl.st().settings_layout.get(AppController::MONO_KEY).map(|k| k.short.clone()).as_deref(), Some("Mono"));
	assert!(ctl.mono_switchable());
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.toggle_mono().await }));
	r.until("mono switched", 5000, || ctl.mono() == Some(!was));
	let c = ctl.clone();
	assert!(r.run(5000, async move { c.toggle_mono().await }));
	r.until("mono back", 5000, || ctl.mono() == Some(was));
	// playing it by hand: the stream shows the key
	ctl.play_board().unwrap().press(30, 0.5, 0.0, 0.0, 0.6);
	r.until("a key down", 4000, || ctl.live().active_count() > 0);
	ctl.play_board().unwrap().release(30, 0.0);
	// Save to Striso: StcB, the virtual drive, the restart, read back
	ctl.set_value(Target::Touch, "pressure", 2.2, true, true);
	r.pass(200);
	assert!(ctl.can_save().is_none());
	let c = ctl.clone();
	r.run(60000, async move { c.do_save().await });
	assert_eq!(ctl.st().save_status.cls, "ok", "{}", ctl.st().save_status.text);
	r.until("back after the save", 15000, || ctl.client().is_some() && !ctl.st().lists_loading);
	assert!((ctl.find_param(Target::Touch, "pressure").unwrap().value - 2.2).abs() < 1e-6);
	r.finish();
}

fn copy_build(dir: &Path, lib: &Path, name: &str) -> PathBuf {
	let d = dir.join(name);
	std::fs::create_dir_all(&d).unwrap();
	let to = d.join(lib.file_name().unwrap());
	std::fs::copy(lib, &to).unwrap();
	absolute(&to)
}

#[test]
fn the_virtual_firmware_switched_at_run_time_a_bad_file_refused() {
	let _one = one();
	let Some(lib) = need_virtual("switch builds") else { return };
	let dir = tempfile::tempdir().unwrap();
	let a = copy_build(dir.path(), &lib, "2026-10-01 build a");
	let b = copy_build(dir.path(), &lib, "2026-10-24 build b");
	let r = virtual_rig(a.clone(), false);
	let ctl = r.ctl.clone();
	r.play_virtual();
	assert_eq!(ctl.firmware_path().map(PathBuf::from), Some(a.clone()));
	let (c, b2) = (ctl.clone(), b.clone());
	assert!(r.run(20000, async move { c.use_build(&b2).await }));
	virtual_live(&r);
	assert_eq!(ctl.firmware_path().map(PathBuf::from), Some(b.clone()));
	assert!(ctl.st().version.as_ref().unwrap().line.starts_with(&ctl.virtual_rt.version().unwrap()));
	assert!(!StrisoVirtualLib::is_loaded(&a.to_string_lossy()), "the old build is unloaded");
	assert_eq!(ctl.store.get_str("virtualLib").map(PathBuf::from), Some(b.clone()), "remembered");
	// not a library: refused, the problem names the build and offers another, Virtual stays down
	let junk_dir = dir.path().join("junk build");
	std::fs::create_dir_all(&junk_dir).unwrap();
	let junk = junk_dir.join("junk.dll");
	std::fs::write(&junk, "no").unwrap();
	let (c, j) = (ctl.clone(), junk.clone());
	assert!(!r.run(20000, async move { c.use_build(&j).await }));
	assert!(ctl.state().is_failed());
	assert!(ctl.problem().unwrap().actions.contains(&Fix::PickBuild));
	assert_eq!(ctl.virtual_rt.build_title().as_deref(), Some("junk build"));
	let builds = ctl.build_list();
	assert!(!builds.iter().find(|x| *x.path() == absolute(&junk)).unwrap().loadable());
	assert_eq!(ctl.store.get_str("virtualLib").map(PathBuf::from), Some(b.clone()), "a build that did not play is not remembered");
	// and back to a good one, remembered as the one before it for the swap
	let (c, a2) = (ctl.clone(), a.clone());
	assert!(r.run(20000, async move { c.use_build(&a2).await }));
	assert_eq!(ctl.previous_build(), Some(b.clone()));
	let c = ctl.clone();
	assert!(r.run(20000, async move { c.swap_build().await }));
	assert_eq!(ctl.firmware_path().map(PathBuf::from), Some(b));
	virtual_live(&r);
	r.finish();
}

#[test]
fn a_firmware_release_zip_installed_from_the_picker_checked_kept_played() {
	let _one = one();
	let Some(lib) = need_virtual("install a zip") else { return };
	let r = virtual_rig(lib.clone(), true);
	let bytes = std::fs::read(&lib).unwrap();
	let name = lib.file_name().unwrap().to_string_lossy().into_owned();
	let top = format!("striso_virtual-test-{}", virtual_platform());
	let zip = r.tmp.path().join(format!("{top}.zip"));
	{
		let mut z = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
		let o = zip::write::SimpleFileOptions::default();
		z.start_file(format!("{top}/{name}"), o).unwrap();
		z.write_all(&bytes).unwrap();
		z.start_file(format!("{top}/manifest.json"), o).unwrap();
		let sha: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
		let m =
			json!({"version": "test build", "platform": virtual_platform(), "library": name, "sha256": sha, "api_version": SV_API_VERSION});
		z.write_all(m.to_string().as_bytes()).unwrap();
		z.finish().unwrap();
	}
	let (c, z) = (r.ctl.clone(), zip.clone());
	assert!(r.run(30000, async move { c.install_and_use_firmware(&z).await }), "{:?}", r.ctl.st().banner);
	let fw = r.ctl.firmware_path().unwrap();
	assert!(PathBuf::from(&fw).starts_with(absolute(&r.tmp.path().join("firmware").join("test build"))), "{fw}");
	let b = r.ctl.build_list();
	assert!(b.iter().any(|x| x.build.name == "test build" && x.current));
	virtual_live(&r);
	r.finish();
}

#[test]
fn presets_on_the_real_firmware_list_text_save_as_install_load_with_the_report_delete() {
	let _one = one();
	let Some(lib) = need_virtual("board presets") else { return };
	let r = virtual_rig(lib, true);
	let ctl = r.ctl.clone();
	r.play_virtual();
	let mut t = 0;
	while ctl.st().board_presets.is_none() && t < 2000 {
		r.pass(20);
		t += 20;
	}
	let Some(list) = ctl.st().board_presets.clone() else {
		eprintln!("skipped: this build does not answer StcJ");
		return r.finish();
	};
	let c = ctl.client().unwrap();
	// J: the factory presets are the voice entries, in voice order; the store is there
	assert!(list.store_on, "the virtual board always has the store");
	let voices = ctl.st().voices.clone();
	assert_eq!(list.presets.iter().filter(|p| p.factory()).count(), voices.len());
	for v in &voices {
		let f = ctl.factory_preset_of(v.index).unwrap();
		assert_eq!(f.title, v.preset.clone().unwrap_or_else(|| v.engine.clone()), "entry {}", v.index);
		assert_eq!(f.engine, v.engine);
	}
	assert_eq!(list.user().count(), 0);
	// j: a factory preset's file; strisy has none
	let pad = voices.iter().find(|v| v.name == "va:pad").unwrap().index;
	let (cc, fp) = (ctl.clone(), ctl.factory_preset_of(pad).unwrap());
	let pad_text = r.run(5000, async move { cc.preset_file_text(&fp).await }).unwrap();
	let d = describe_preset_file(&pad_text);
	assert_eq!(d.title.as_deref(), Some("pad"));
	assert_eq!(d.engine.as_deref(), Some("va"));
	assert!(d.preset);
	let strisy = ctl.factory_preset_of(voices.iter().find(|v| v.engine == "strisy").unwrap().index).unwrap().id;
	let c2 = c.clone();
	let s = r.run(5000, async move { c2.preset_text(strisy).await.ok() }).unwrap();
	assert!(s.why.as_deref().unwrap().starts_with("no text "));
	assert_eq!(AppController::preset_why(s.why.as_deref()), "this voice has no preset text");
	// F kind 2: save as, with a title and a description; the board writes the preset
	let cc = ctl.clone();
	r.run(10000, async move { cc.select_voice(pad).await });
	let cc = ctl.clone();
	let saved = r.run(10000, async move { cc.save_preset_as("Warm | pad", "Slow, dark.").await }).expect("saved");
	assert_eq!(saved.title, "Warm / pad", "a | in a title is listed as /");
	assert_eq!(saved.description.as_deref(), Some("Slow, dark."));
	assert_eq!(saved.engine, "va");
	let (cc, sv) = (ctl.clone(), saved.clone());
	let saved_text = r.run(5000, async move { cc.preset_file_text(&sv).await }).unwrap();
	assert_eq!(describe_preset_file(&saved_text).title.as_deref(), Some("Warm | pad"), "the file keeps the title as given");
	// O: it loads exactly on this engine
	let (cc, sv) = (ctl.clone(), saved.clone());
	let o = r.run(10000, async move { cc.open_board_preset(&sv).await }).unwrap();
	assert!(o.exact);
	assert_eq!(ctl.open_preset().map(|p| p.id), Some(saved.id));
	// F kind 1: a file from another version of va, stored as sent; O reports what it changed
	let file = json!({
		"format": "awva-preset/1",
		"engine": {"id": "va", "version": "v2.2.4-200", "params_hash": "00000000"},
		"title": "Older lead",
		"params": {"gain": 99, "old_knob": 1},
	})
	.to_string();
	let f = r.tmp.path().join("older.preset.json");
	std::fs::write(&f, &file).unwrap();
	let (cc, ff) = (ctl.clone(), f.clone());
	let inst = r.run(10000, async move { cc.install_preset_file(&ff).await }).expect("installed");
	let (cc, i2) = (ctl.clone(), inst.clone());
	assert_eq!(r.run(5000, async move { cc.preset_file_text(&i2).await }).as_deref(), Some(file.as_str()), "stored byte for byte");
	let (cc, i2) = (ctl.clone(), inst.clone());
	let rep = r.run(10000, async move { cc.open_board_preset(&i2).await }).unwrap();
	assert!(!rep.exact);
	assert_eq!(rep.clamped_names, ["gain"]);
	assert_eq!(rep.skipped_names, ["old_knob"]);
	assert!(rep.missing > 0);
	let banner = ctl.st().banner.clone().unwrap().text;
	assert!(banner.contains("gain") && banner.contains("old_knob"));
	r.until("va plays", 5000, || ctl.st().voices.iter().find(|v| v.current).is_some_and(|v| v.engine == "va"));
	// refusals, in words
	let junk = r.tmp.path().join("junk.json");
	std::fs::write(&junk, "{not json").unwrap();
	let cc = ctl.clone();
	assert!(r.run(5000, async move { cc.install_preset_file(&junk).await }).is_none());
	assert!(ctl.toasts().last().unwrap().text.contains("not a preset file (syntax)"));
	let other = r.tmp.path().join("nosuch.json");
	std::fs::write(&other, file.replace("\"va\"", "\"nosuch\"")).unwrap();
	let cc = ctl.clone();
	assert!(r.run(5000, async move { cc.install_preset_file(&other).await }).is_none());
	assert!(ctl.toasts().last().unwrap().text.contains("its engine (nosuch) is not on this Striso"));
	let cc = ctl.clone();
	assert!(r.run(5000, async move { cc.save_preset_as(&"x".repeat(64), "").await }).is_none(), "refused before it is sent");
	let c2 = c.clone();
	let long = r.run(5000, async move { c2.save_preset_as(&"x".repeat(64), "").await.ok() }).unwrap();
	assert_eq!(long.why.as_deref(), Some("fields"));
	// a byte above 0x80 is refused by the board too (the app refuses it before sending)
	let c2 = c.clone();
	let mut high = b"{\"title\": \"Caf".to_vec();
	high.extend([0xc3, 0xa9]);
	high.extend(b"\"}");
	let h = r.run(5000, async move { c2.install_preset(&high).await.ok() }).unwrap();
	assert_eq!(h.why.as_deref(), Some("not ascii 14"));
	assert!(AppController::preset_why(h.why.as_deref()).contains("beyond plain ASCII (at byte 14)"));
	// x: delete; a factory preset stays
	let (cc, sv) = (ctl.clone(), saved.clone());
	assert!(r.run(5000, async move { cc.delete_board_preset(&sv).await }));
	assert_eq!(ctl.st().board_presets.as_ref().unwrap().user().map(|p| p.title.clone()).collect::<Vec<_>>(), ["Older lead"]);
	let (c2, id) = (c.clone(), saved.id);
	assert_eq!(r.run(5000, async move { c2.delete_preset(id).await.ok() }).unwrap().why, Some(format!("no preset {}", saved.id)));
	let (c2, fid) = (c.clone(), ctl.factory_preset_of(pad).unwrap().id);
	let factory = r.run(5000, async move { c2.delete_preset(fid).await.ok() }).unwrap();
	assert!(factory.why.as_deref().unwrap().starts_with("factory "));
	assert_eq!(AppController::preset_why(factory.why.as_deref()), "factory presets stay");
	r.finish();
}

#[test]
fn the_dials_on_the_real_firmware_list_values_set_clamped_read_back() {
	let _one = one();
	let Some(lib) = need_virtual("dials") else { return };
	let r = virtual_rig(lib, false);
	let ctl = r.ctl.clone();
	r.play_virtual();
	let mut t = 0;
	while ctl.st().dials.is_none() && t < 2000 {
		r.pass(20);
		t += 20;
	}
	if ctl.st().dials.is_none() {
		eprintln!("skipped: this build does not answer StcT");
		return r.finish();
	}
	let dials = ctl.st().dials.clone().unwrap();
	let d = |n: &str| dials.iter().find(|x| x.name == n).cloned().unwrap();
	assert_eq!(dials.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["ch", "voices", "bend", "vol", "sustain", "rate", "fine"]);
	assert_eq!(d("bend").values, Some(vec![12.0, 24.0, 48.0, 96.0]));
	let set = |n: &str, v: f64| {
		let (c, dd) = (ctl.clone(), d(n));
		r.run(5000, async move { c.set_dial(&dd, v).await })
	};
	assert_eq!(set("vol", 100.0), Some(100.0));
	assert_eq!(ctl.st().board_state.as_ref().unwrap().volume(), Some(100));
	assert_eq!(set("vol", 300.0), Some(127.0));
	assert_eq!(set("bend", 30.0), Some(24.0));
	assert_eq!(ctl.st().board_state.as_ref().unwrap().bend(), Some(24));
	assert_eq!(set("sustain", 0.5), Some(0.5));
	assert_eq!(ctl.st().board_state.as_ref().unwrap().sustain(), Some(0.5));
	assert_eq!(set("fine", 10.0), Some(9.38));
	assert_eq!(ctl.st().board_state.as_ref().unwrap().fine_cents(), Some(9.38));
	assert_eq!(set("rate", 0.0), Some(1.0));
	assert_eq!(set("voices", 4.0), Some(4.0));
	assert_eq!(ctl.st().board_state.as_ref().unwrap().voices(), Some(4));
	r.finish();
}

// --- the user's reports: Virtual silent without Through PC; sound changes "locked" ------------------
// with the native audio library on its null backend ($STRISO_AUDIO_LIB): no device is opened

fn audio_lib() -> Option<String> {
	std::env::var("STRISO_AUDIO_LIB").ok().filter(|s| !s.is_empty())
}

/// The app on Virtual with the native audio engine (null backend) and its MIDI inputs.
struct AudioRig {
	m: ManualRuntime,
	ctl: Rc<AppController>,
	midi: Rc<NativeMidiBackend>,
	inner: Rig,
}

fn audio_rig(lib: PathBuf, through: bool, output: Option<&str>) -> Option<AudioRig> {
	let al = audio_lib()?;
	let backend = Rc::new(NativeAudioBackend::try_load(Some(&al), BACKEND_NULL).ok()?);
	let midi = Rc::new(NativeMidiBackend::of(backend.library())?);
	// a plain rig for the runtime and the helpers; its controller is replaced by one on the engine
	let mut inner = Rig::new(lib.clone(), RigOptions::default());
	inner.ctl.dispose();
	let store = Rc::new(Store::memory());
	// no MIDI input of this computer chosen: a real controller playing meanwhile stays out of the tests
	store.set("midi", json!({"inputs": []}));
	let mut d = AppDeps::new(inner.rt.clone(), AppOptions { virtual_lib: Some(lib), no_usb: true, ..AppOptions::default() }, store.clone());
	d.audio_backend = Some(backend);
	d.midi_backend = Some(midi.clone());
	let ctl = AppController::new(d);
	if through {
		ctl.audio.set_through(true);
	}
	if let Some(o) = output {
		ctl.audio.set_output(Some(o));
	}
	inner.ctl = ctl.clone();
	inner.store = store;
	Some(AudioRig { m: inner.m.clone(), ctl, midi, inner })
}

fn frames_in(r: &Rig, ms: u64) -> u64 {
	let b = r.ctl.virtual_rt.instrument().unwrap().board.clone();
	let t0 = b.time_frames();
	r.pass(ms);
	b.time_frames() - t0
}

#[test]
fn virtual_with_through_pc_off_the_output_plays_the_virtual_board() {
	let _one = one();
	let Some(lib) = need_virtual("virtual sound") else { return };
	let Some(a) = audio_rig(lib, false, None) else { return eprintln!("skipped: no $STRISO_AUDIO_LIB") };
	let (r, ctl) = (&a.inner, a.ctl.clone());
	r.start();
	assert!(!ctl.audio.through());
	r.play_virtual();
	r.until("heard", 4000, || ctl.routing.heard());
	let b = ctl.virtual_rt.instrument().unwrap().board.clone();
	assert!(b.realtime(), "on its own thread");
	assert!(frames_in(r, 500) > 4800, "the output plays the virtual board");
	assert!(ctl.sound_line().contains("Virtual ·") && ctl.sound_line().contains('→'), "{}", ctl.sound_line());
	assert_eq!(ctl.audio.route(), AudioRoute::Source);
	// voice, then a preset of it, from the app: the board's synth follows, every time
	for engine in ["bowed", "ep", "va"] {
		let vs: Vec<_> = ctl.st().voices.iter().filter(|x| x.engine == engine).take(2).cloned().collect();
		for v in vs {
			let (c, i) = (ctl.clone(), v.index);
			r.run(10000, async move { c.select_voice(i).await });
			r.until("the voice", 5000, || ctl.st().voice_name == v.name);
			assert_eq!(b.state().voice, v.index, "{}", v.name);
		}
	}
	// a settings key (the overlay): the voice key for bowed (24)
	ctl.toggle_settings(Some(true));
	assert!(ctl.settings_click(24));
	r.until("bowed", 5000, || ctl.st().voice_name.starts_with("bowed:"));
	// Settings + the ep key (28) on the instrument (the on-screen board plays its keys): the
	// firmware switches, the app follows
	let pl = ctl.play_board().unwrap();
	pl.control(Idc::ALT, true);
	r.pass(60);
	pl.press(28, 0.4, 0.0, 0.0, 0.0);
	r.pass(60);
	pl.release(28, 0.0);
	pl.control(Idc::ALT, false);
	r.until("ep", 5000, || ctl.st().voice_name.starts_with("ep:"));
	let c = ctl.clone();
	r.run(5000, async move { c.user_disconnect().await });
	assert_eq!(ctl.audio.route(), AudioRoute::Off);
	assert!(ctl.virtual_rt.instrument().is_none(), "Disconnect stops the virtual Striso");
	drop(a.m);
	a.inner.finish();
}

#[test]
fn virtual_with_through_pc_on_virtual_plays_its_own_output() {
	let _one = one();
	let Some(lib) = need_virtual("through on") else { return };
	let Some(a) = audio_rig(lib, true, None) else { return eprintln!("skipped: no $STRISO_AUDIO_LIB") };
	let (r, ctl) = (&a.inner, a.ctl.clone());
	r.start();
	r.play_virtual();
	r.until("heard", 4000, || ctl.routing.heard());
	assert_eq!(ctl.audio.route(), AudioRoute::Source, "no Striso input in Virtual");
	assert!(ctl.audio.through());
	let c = ctl.clone();
	r.run(5000, async move { c.user_disconnect().await });
	assert!(ctl.audio.through());
	a.inner.finish();
}

#[test]
fn a_dead_output_never_freezes_the_virtual_board() {
	let _one = one();
	let Some(lib) = need_virtual("dead output") else { return };
	let Some(a) = audio_rig(lib, false, Some("no such output")) else { return eprintln!("skipped: no $STRISO_AUDIO_LIB") };
	let (r, ctl) = (&a.inner, a.ctl.clone());
	r.start();
	r.play_virtual();
	r.pass(600);
	assert!(frames_in(r, 500) > 4800, "the board runs on its own clock");
	let b = ctl.virtual_rt.instrument().unwrap().board.clone();
	let violin = ctl.st().voices.iter().find(|x| x.engine == "bowed").cloned().unwrap();
	let (c, i) = (ctl.clone(), violin.index);
	r.run(10000, async move { c.select_voice(i).await });
	r.until("violin", 5000, || ctl.st().voice_name == violin.name);
	assert_eq!(b.state().voice, violin.index);
	let c = ctl.clone();
	r.run(5000, async move { c.user_disconnect().await });
	a.inner.finish();
}

#[test]
fn midi_bytes_from_a_controller_reach_the_virtual_firmwares_own_midi_input_unchanged() {
	let _one = one();
	let Some(lib) = need_virtual("MIDI in") else { return };
	let Some(a) = audio_rig(lib, false, None) else { return eprintln!("skipped: no $STRISO_AUDIO_LIB") };
	let (r, ctl) = (&a.inner, a.ctl.clone());
	r.start();
	r.play_virtual();
	assert!(ctl.midi.as_ref().unwrap().running(), "MIDI runs while Virtual is live");
	// the firmware reports every MIDI message it gets (its MIDI monitor, StcM), into the log
	let c = ctl.clone();
	r.run(5000, async move { c.set_midi_monitor(true).await });
	let logged = |t: &str| app_log().lines().iter().any(|l| l.text == t);
	// a controller (the library's test device: the same parser and sink as a real input)
	let bytes = [0x91, 60, 100, 0xD1, 80, 0xB1, 74, 70, 0xE1, 0x00, 0x48, 74, 71, 0xF8, 0x81, 60, 30];
	assert!(a.midi.inject("test controller", &bytes) >= 0);
	r.until("the monitor's lines", 4000, || logged("MIDI in · ch 1 · note off 60 velocity 30"));
	// running status expanded, the clock (F8) dropped
	for l in [
		"MIDI in · ch 1 · note on 60 velocity 100",
		"MIDI in · ch 1 · channel pressure 80",
		"MIDI in · ch 1 · control 74 = 70",
		"MIDI in · ch 1 · pitch bend 1024",
	] {
		assert!(logged(l), "{l}");
	}
	// and a note plays: the firmware's MIDI note path gives a voice its pressure
	let vb = ctl.virtual_rt.instrument().unwrap().board.clone();
	assert!(a.midi.inject("test controller", &[0xD1, 70, 0x91, 62, 90]) >= 0);
	r.until("a voice sounds", 4000, || vb.state().controls.iter().any(|v| v[1] > 0.0));
	a.midi.inject("test controller", &[0x81, 62, 40]);
	r.until("silent", 4000, || !vb.state().controls.iter().any(|v| v[1] > 0.0));
	// a MIDI 2.0 controller: its UMP words, untouched, into the firmware's MIDI 2.0 input
	assert_eq!(a.midi.inject_ump("test MIDI 2.0 controller", &[0x40D10000, 0x8CCCCCCC, 0x40913E00, 0xB0000000]), 2);
	r.until("a voice sounds", 4000, || vb.state().controls.iter().any(|v| v[1] > 0.0));
	r.until("listed", 3000, || ctl.midi.as_ref().unwrap().status("test MIDI 2.0 controller").is_some());
	assert!(ctl.midi.as_ref().unwrap().status("test MIDI 2.0 controller").unwrap().midi2, "the menu marks it MIDI 2.0");
	a.midi.inject_ump("test MIDI 2.0 controller", &[0x40813E00, 0x50000000]);
	// the monitor off: nothing more
	let c = ctl.clone();
	r.run(5000, async move { c.set_midi_monitor(false).await });
	let n = app_log().lines().iter().filter(|l| l.text.starts_with("MIDI in ·")).count();
	a.midi.inject("test controller", &[0x91, 62, 90]);
	r.pass(400);
	assert_eq!(app_log().lines().iter().filter(|l| l.text.starts_with("MIDI in ·")).count(), n, "off: nothing more");
	let c = ctl.clone();
	r.run(5000, async move { c.user_disconnect().await });
	assert!(!ctl.midi.as_ref().unwrap().running());
	a.inner.finish();
}

// the engine slots on the real firmware (Stci, Stco, Stcz, sv_options.module_store): a package with
// this PC's image put on Virtual (its slots empty) from the library, Virtual started again with it on its first voice,
// kept in the data folder's module store; erased. The package comes from the firmware's build
// ($STRISO_PACKAGE_DIR: <id>.awvapkg); skipped without one.
#[test]
fn engine_slots_on_the_real_firmware_put_on_virtual_then_erased() {
	let _one = one();
	let Some(lib) = need_virtual("engine slots") else { return };
	let pkg = std::env::var("STRISO_PACKAGE_DIR").ok().map(|d| PathBuf::from(d).join("accordion.awvapkg")).filter(|p| p.exists());
	let Some(pkg) = pkg else { return eprintln!("skipped: no $STRISO_PACKAGE_DIR/accordion.awvapkg") };
	let r = virtual_rig(lib, true);
	let ctl = r.ctl.clone();
	// a board whose slots are empty (the factory store's would hold the accordion already)
	ctl.virtual_rt.factory.set(false);
	r.play_virtual();
	if ctl.st().module_slots.is_none() {
		eprintln!("skipped: this build has no engine slots (Stco)");
		return r.finish();
	}
	let own = ctl.st().voices.len();
	let (c, p) = (ctl.clone(), pkg.clone());
	assert!(r.run(120000, async move { c.install_and_add_engine(&p).await }), "{:?}", ctl.st().module_note);
	virtual_live(&r);
	let slot = ctl.st().module_slots.clone().unwrap().into_iter().find(|s| s.holds_engine()).unwrap();
	assert!(ctl.st().voices.len() > own, "listed after the built-in engines");
	let id = slot.id.clone().unwrap();
	let vn = ctl.st().voice_name.clone();
	assert!(vn == id || vn.starts_with(&format!("{id}:")), "its first voice ({vn})");
	assert!(r.tmp.path().join("virtual").join("module_store.bin").exists(), "kept in the data folder");
	let c = ctl.clone();
	assert!(r.run(60000, async move { c.erase_slot(slot.slot).await }), "{:?}", ctl.st().module_note);
	virtual_live(&r);
	assert_eq!(ctl.st().voices.len(), own);
	assert!(!ctl.st().module_slots.clone().unwrap().iter().any(|s| s.holds_engine()));
	r.finish();
}
