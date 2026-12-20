//! striso_proto's client against the virtual board's settings keys (StcK) and its tuning (StcN):
//! the keys switch the tuning, the MIDI mode, a settings preset and the voice as the board's
//! settings layout (StcX) says, and are refused where it says they don't switch; the tuning read
//! back is named from that layout. The tuning reply's parsing and the quarter-tone notation:
//! striso-proto's tests/tuning.rs.
mod support;

use striso_proto::board_state::SettingsGroup;
use striso_proto::protocol::SettingsKeyReply;
use support::{boot, run};

fn ok(id: i32) -> Option<SettingsKeyReply> {
	Some(SettingsKeyReply { ok: true, id })
}

#[test]
fn the_client_reads_the_boards_tuning_named_by_its_settings_layout() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let layout = c.get_settings_layout().await.expect("the layout");
		let (pyth, k) = layout.keys.iter().find(|(_, k)| k.tuning() == Some(3)).expect("tuning 3");
		assert!(c.press_settings_key(*pyth).await.expect("a reply").ok);
		let t = c.get_tuning().await.expect("the tuning");
		assert_eq!(t.notes.len(), 61);
		assert_eq!(t.index, 3);
		assert_eq!(k.title, "Tuning 3: Pythagorean", "the key that loads it names it");
	});
}

#[test]
fn the_keys_switch_tuning_midi_mode_preset_and_voice_dials_actions_and_keys_without_a_function_are_refused() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let (b, c) = (&s.b, &s.c);
		let layout = c.get_settings_layout().await.expect("the layout");
		let tuning_key = |n: i32| *layout.keys.iter().find(|(_, k)| k.tuning() == Some(n)).expect("a tuning key").0;
		assert_eq!(c.press_settings_key(tuning_key(1)).await.ok(), ok(tuning_key(1)));
		assert_eq!(c.get_state().await.expect("the state").tuning(), Some(1));
		assert_eq!(c.get_tuning().await.expect("the tuning").index, 1);
		assert!(layout.get(tuning_key(1)).expect("its key").title.ends_with("31-TET"));
		assert_eq!(c.press_settings_key(tuning_key(0)).await.ok(), ok(tuning_key(0)));
		assert_eq!(c.get_state().await.expect("the state").tuning(), Some(0));
		// MIDI mono (key 4 on the settings card)
		assert_eq!(layout.get(4).expect("key 4").group, SettingsGroup::MidiMode);
		assert_eq!(c.press_settings_key(4).await.ok(), ok(4));
		assert_eq!(c.get_state().await.expect("the state").midi(), Some("midimono"));
		// a settings preset
		let preset = *layout.keys.iter().find(|(_, k)| k.group == SettingsGroup::Preset).expect("a preset key").0;
		assert_eq!(c.press_settings_key(preset).await.ok(), ok(preset));
		// a voice key: its engine plays
		let (vk, engine, _) = layout.voice_keys().into_iter().find(|v| v.1 != "va").expect("a voice key");
		let voices = c.list_voices().await.expect("the voices");
		assert_eq!(c.press_settings_key(vk).await.ok(), ok(vk));
		let b2 = b.clone();
		support::until10(&rt, move || voices[b2.state().voice as usize].engine == engine).await;
		// panic
		assert_eq!(c.press_settings_key(63).await.ok(), ok(63));
		// refused: what the layout says doesn't switch, and a key without a settings function
		for (id, k) in layout.keys.iter().filter(|(_, k)| !k.switchable) {
			assert_eq!(c.press_settings_key(*id).await.ok(), Some(SettingsKeyReply { ok: false, id: *id }), "{id} {}", k.title);
		}
		let none =
			*c.get_key_layout().await.expect("the key layout").key_ids.iter().find(|id| layout.get(**id).is_none()).expect("a plain key");
		assert_eq!(c.press_settings_key(none).await.ok(), Some(SettingsKeyReply { ok: false, id: none }));
	});
}
