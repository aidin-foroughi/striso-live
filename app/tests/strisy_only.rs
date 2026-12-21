//! A Striso whose engine slots are empty (no module installed: strisy, built in, alone; the voice
//! keys default to the installed engines, so strisy's key alone), on USB and as Virtual; and the board's check (`--board-smoke`) on
//! the virtual board as the USB Striso, with every engine and with strisy alone.
mod support;

use std::time::Duration;
use striso_proto::protocol::Target;

use striso_live::controller::Dot;
use striso_live::session::session::UsbIntent;
use support::*;

fn rig(lib: std::path::PathBuf, usb: bool, empty_slots: bool) -> Rig {
	Rig::new(lib, RigOptions { usb, disconnected: !usb, empty_slots, ..RigOptions::default() })
}

/// strisy alone: its voices, its effects, touch and keys, its key alone set (none dark), no error
fn strisy_alone(r: &Rig) {
	let st = r.ctl.st();
	assert!(!st.voices.is_empty() && st.voices.iter().all(|v| v.engine == "strisy"), "{:?}", st.voices);
	assert!(st.voice_name.starts_with("strisy"), "{}", st.voice_name);
	let set: Vec<_> = st.voice_keys.slots.iter().filter(|k| k.engine.is_some()).collect();
	assert!(
		set.len() == 1 && set[0].plays() && set[0].engine.as_deref() == Some("strisy"),
		"the voice keys default to the installed engines: strisy's alone: {:?}",
		st.voice_keys.slots
	);
	assert_eq!(st.voice_keys.keys_of("strisy"), vec![18]);
	if let Some(slots) = &st.module_slots {
		assert!(slots.iter().all(|m| m.id.is_none()), "every slot empty: {slots:?}");
	}
	drop(st);
	for t in [Target::Fx, Target::Touch, Target::Keys] {
		assert!(!r.ctl.params(t).is_empty(), "target {t:?}'s parameters");
	}
	assert!(r.ctl.hero_missing().is_empty(), "{:?}", r.ctl.hero_missing());
	assert!(r.ctl.problem().is_none(), "{:?}", r.ctl.problem().map(|p| p.title));
}

#[test]
fn the_striso_on_usb_with_empty_slots_plays_strisy_its_key_alone() {
	let Some(lib) = need_virtual("strisy alone on USB") else { return };
	let r = rig(lib, true, true);
	r.start();
	r.connect_striso();
	assert_eq!(r.ctl.dot(), Dot::On);
	strisy_alone(&r);
	r.finish();
}

#[test]
fn virtual_with_empty_slots_plays_strisy_its_key_alone() {
	let Some(lib) = need_virtual("strisy alone as Virtual") else { return };
	let r = rig(lib, false, true);
	r.start();
	r.play_virtual();
	strisy_alone(&r);
	r.finish();
}

#[test]
fn virtual_starts_on_the_factory_store_every_engine_installed() {
	let Some(lib) = need_virtual("Virtual's factory store") else { return };
	if striso_virtual::factory_store(&lib).is_none() {
		eprintln!("skipped: the build has no factory store beside it");
		return;
	}
	let r = rig(lib, false, false);
	r.start();
	r.play_virtual();
	let engines: std::collections::BTreeSet<String> = r.ctl.st().voices.iter().map(|v| v.engine.clone()).collect();
	for e in ["strisy", "va", "modal", "bowed", "wind", "ep", "brass", "accordion", "clarinet", "reed", "sine"] {
		assert!(engines.contains(e), "{e} in {engines:?}");
	}
	assert!(!r.ctl.st().voice_keys.slots.iter().any(|k| k.engine.is_some() && !k.plays()), "no key dark");
	r.finish();
}

/// `--board-smoke`'s check, on the virtual board as the USB Striso: connected, counted, the
/// console's round trips timed, let go of.
fn board_smoke(empty_slots: bool) {
	let Some(lib) = need_virtual("the board's check") else { return };
	let r = Rig::new(lib, RigOptions { usb: true, intent: Some(UsbIntent::Connected), empty_slots, ..RigOptions::default() });
	r.start();
	let lines = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
	let l = lines.clone();
	let c = r.ctl.clone();
	let ok = r.run(30000, async move {
		striso_live::board_smoke::check(&c, 20.0, Duration::ZERO, &move |s| l.borrow_mut().push(s.to_string())).await
	});
	let out = lines.borrow().join("\n");
	assert!(ok, "{out}");
	for want in ["connected ", "firmware: ", " voices (now ", "console round trips (Stcy, 20): min ", "disconnected in "] {
		assert!(out.contains(want), "{want:?} in\n{out}");
	}
	assert!(r.ctl.client().is_none(), "let go of");
	eprintln!("{out}");
	r.finish();
}

#[test]
fn the_board_check_every_engine() {
	board_smoke(false);
}

#[test]
fn the_board_check_strisy_alone() {
	board_smoke(true);
}

/// no Striso on USB: the check says so in its limit and fails
#[test]
fn the_board_check_without_a_board_fails_in_its_limit() {
	let Some(lib) = need_virtual("the board's check, none there") else { return };
	let r = Rig::new(lib, RigOptions { usb: true, intent: Some(UsbIntent::Connected), absent: true, ..RigOptions::default() });
	r.start();
	let lines = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
	let l = lines.clone();
	let c = r.ctl.clone();
	let ok =
		r.run(
			5000,
			async move { striso_live::board_smoke::check(&c, 1.0, Duration::ZERO, &move |s| l.borrow_mut().push(s.to_string())).await },
		);
	assert!(!ok);
	assert!(lines.borrow().join("\n").contains("FAIL: no Striso connected within 1 s"), "{:?}", lines.borrow());
	r.finish();
}
