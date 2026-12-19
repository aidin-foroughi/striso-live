//! striso_proto's client against the virtual board's voice keys (Stca, StcA): a built-in engine's
//! preset put on a free key, a factory key cleared and given its factory engine back, the edits the
//! board lists for the save; the board's refusals. An engine from a slot on a key and the save
//! through the board's drive: virtual_board.rs. The reply formats: striso-proto's
//! tests/voice_keys.rs.
mod support;

use striso_proto::voice_keys::{VOICE_KEY_CLEAR, VOICE_KEY_FACTORY};
use support::{boot, run};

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
		let voices = c.list_voices().await;
		let modal =
			voices.iter().find(|v| v.engine == "modal" && v.preset.as_ref().is_some_and(|p| !p.contains(' '))).expect("a modal voice");
		let a = c.assign_voice_key(free, modal.index).await.expect("a reply");
		assert_eq!((a.ok, a.key, a.engine.as_deref(), a.preset.clone()), (true, free, Some("modal"), modal.preset.clone()));
		let vk1 = c.get_voice_keys().await.expect("the voice keys");
		assert_eq!(vk1.get(free).expect("the key").engine.as_deref(), Some("modal"));
		assert!(vk1.get(free).expect("the key").plays());
		let edits: Vec<String> = vk1.edits.iter().map(|e| e.key.clone()).collect();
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
