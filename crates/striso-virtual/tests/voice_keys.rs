//! striso_proto's client against the virtual board's voice keys (Stca, StcA): a built-in engine's
//! preset put on a free key, a factory key cleared and given its factory engine back, the edits the
//! board lists for the save; the board's refusals. An engine from a slot on a key and the save
//! through the board's drive: virtual_board.rs. The reply formats: striso-proto's
//! tests/voice_keys.rs.
mod support;

use striso_proto::protocol::Target;
use striso_proto::voice_keys::{VOICE_KEY_CLEAR, VOICE_KEY_FACTORY};
use support::{boot, boot_empty, run};

#[test]
fn voice_keys_on_the_virtual_board_put_on_a_key_clear_it_its_factory_engine_refusals() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let vk0 = c.get_voice_keys().await.expect("the voice keys");
		assert!(vk0.saved(), "factory settings: nothing to save");
		let free = vk0.slots.iter().find(|s| s.empty()).expect("a free key").key;
		let factory = vk0
			.slots
			.iter()
			.find(|s| s.factory.is_some() && s.is_factory() && s.factory.as_deref() != Some("strisy"))
			.expect("a factory key")
			.clone();
		let voices = c.list_voices().await.expect("the voices");
		let modal =
			voices.iter().find(|v| v.engine == "modal" && v.preset.as_ref().is_some_and(|p| !p.contains(' '))).expect("a modal voice");
		let a = c.assign_voice_key(free, modal.index).await.expect("a reply");
		assert_eq!((a.ok, a.key, a.engine.as_deref(), a.preset.clone()), (true, free, Some("modal"), modal.preset.clone()));
		let vk1 = c.get_voice_keys().await.expect("the voice keys");
		assert_eq!(vk1.get(free).expect("the key").engine.as_deref(), Some("modal"));
		assert!(vk1.get(free).expect("the key").plays());
		let edits: Vec<String> = vk1.edits.iter().map(|e| e.key().to_string()).collect();
		for k in [format!("sGv{free}a"), format!("sGv{free}p")] {
			assert!(edits.contains(&k), "{k} in {edits:?}");
		}
		assert!(c.assign_voice_key(factory.key, VOICE_KEY_CLEAR).await.expect("a reply").ok);
		let vk2 = c.get_voice_keys().await.expect("the voice keys");
		assert!(vk2.get(factory.key).expect("the key").empty());
		let shown: Vec<String> = vk2.edits.iter().map(|e| e.to_string()).collect();
		assert!(shown.contains(&format!("a blank sGv{}a", factory.key)), "{shown:?}");
		assert_eq!(c.assign_voice_key(factory.key, VOICE_KEY_FACTORY).await.expect("a reply").engine, factory.engine);
		// refused: a key that holds no voice, an entry that isn't there
		let not_a_voice_key =
			*c.get_key_layout().await.expect("the layout").key_ids.iter().find(|id| vk0.get(**id).is_none()).expect("a plain key");
		assert_eq!(c.assign_voice_key(not_a_voice_key, 0).await.expect("a reply").why.as_deref(), Some("key"));
		assert_eq!(c.assign_voice_key(free, voices.len() as i32 + 100).await.expect("a reply").why.as_deref(), Some("entry"));
	});
}

/// A board whose engine slots are empty (no module installed): strisy, built in, is its one engine;
/// every voice key of another engine is dark (a key without an engine) and has no entries.
#[test]
fn strisy_alone_on_empty_slots_its_voices_and_the_dark_keys() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot_empty(&rt).await;
		let c = &s.c;
		let voices = c.list_voices().await.expect("the voices");
		assert!(!voices.is_empty(), "strisy's voices");
		assert!(voices.iter().all(|v| v.engine == "strisy"), "{voices:?}");
		let vk = c.get_voice_keys().await.expect("the voice keys");
		// a factory key whose engine isn't installed is a key without one (the firmware's
		// voice_key_find: "empty", its engine still named), not "missing"
		let dark: Vec<_> = vk.slots.iter().filter(|k| !k.plays() && k.engine.is_some()).collect();
		assert!(dark.len() >= 8, "the other engines' keys are dark: {:?}", vk.slots);
		assert!(dark.iter().all(|k| k.empty() && k.engine.as_deref() != Some("strisy")), "{dark:?}");
		assert!(vk.slots.iter().any(|k| k.plays() && k.engine.as_deref() == Some("strisy")), "strisy's key plays");
		if let Ok(slots) = c.list_module_slots().await.map(|m| m.slots) {
			assert!(slots.iter().all(|m| m.id.is_none()), "every slot empty: {slots:?}");
		}
		// strisy's voice has no parameters of its own (its sound is the effects'); the rest are there
		assert_eq!(c.get_params(Target::Voice).await.ok().map(|p| (p.name, p.params.len())), Some(("strisy".to_string(), 0)));
		for t in [Target::Fx, Target::Touch, Target::Keys] {
			assert!(c.get_params(t).await.is_ok_and(|p| p.complete && !p.params.is_empty()), "target {t:?}'s parameters");
		}
		support::shut_down(s).await;
	});
}

/// The factory store: every engine of the board's install, each in its slot.
#[test]
fn the_factory_store_every_engine_installed() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let engines: std::collections::BTreeSet<String> =
			c.list_voices().await.expect("the voices").into_iter().map(|v| v.engine).collect();
		if engines.len() == 1 {
			eprintln!("skipped: this build has no factory store beside it");
			support::shut_down(s).await;
			return;
		}
		for e in ["strisy", "va", "modal", "bowed", "wind", "ep", "brass", "accordion", "clarinet", "reed", "sine"] {
			assert!(engines.contains(e), "{e} in {engines:?}");
		}
		let vk = c.get_voice_keys().await.expect("the voice keys");
		assert!(!vk.slots.iter().any(|k| k.missing()), "no key dark: {:?}", vk.slots);
		support::shut_down(s).await;
	});
}
