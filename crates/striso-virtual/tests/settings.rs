//! striso_proto's client against the virtual board's settings: the touch and key lists, writes the
//! board takes, clamps or refuses; the hero knobs (StcH) of each engine's first voice, all of them
//! parameters of that voice; the settings layout (StcX), the state (StcY) and its change counter
//! (Stcy). The replies' formats as the firmware writes them: striso-proto's
//! tests/params_touch_settings.rs.
mod support;

use std::collections::{BTreeMap, BTreeSet};

use striso_proto::protocol::{QErr, Target};
use support::{boot, collect, run, sleep};

#[test]
fn touch_and_key_lists_through_the_client_writes_and_errors() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let touch = c.get_params(Target::Touch).await.expect("touch");
		assert_eq!(touch.count as usize, touch.params.len());
		for p in &touch.params {
			assert!(p.value >= p.min && p.value <= p.max, "{}", p.name);
		}
		let keys = c.get_params(Target::Keys).await.expect("keys");
		assert_eq!(keys.count, 61);
		assert_eq!(keys.params[0].name, c.get_key_layout().await.expect("layout").keys[0].name);
		let last = touch.params.len() - 1;
		let (errs, sub) = collect(&c.q_errors);
		c.set_param(Target::Touch, 0, 2.5);
		c.set_param(Target::Touch, last as u8, touch.params[last].max + 8.0); // clamped to its max
		c.set_param(Target::Keys, 27, 1.25);
		c.set_param(Target::Keys, 28, keys.params[28].max * 2.0); // out of range: Q err
		c.set_param(Target::Keys, 61, 1.0); // no such key: Q err
		sleep(&rt, 80).await;
		let t2 = c.get_params(Target::Touch).await.unwrap().params;
		assert_eq!(t2[0].value, 2.5);
		assert_eq!(t2[last].value, touch.params[last].max);
		let k2 = c.get_params(Target::Keys).await.unwrap().params;
		assert_eq!(k2[27].value, 1.25);
		assert_eq!(k2[28].value, keys.params[28].value);
		assert_eq!(*errs.borrow(), vec![QErr { target: Target::Keys, index: 28 }, QErr { target: Target::Keys, index: 61 }]);
		drop(sub);
	});
}

#[test]
fn stch_follows_the_voice_each_engines_hero_knobs_are_parameters_of_its_voice_or_the_effects() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let voices = c.list_voices().await.expect("the voices");
		let fx: BTreeSet<String> = c.get_params(Target::Fx).await.expect("fx").params.into_iter().map(|p| p.name).collect();
		let mut firsts = BTreeMap::new();
		for v in &voices {
			firsts.entry(v.engine.clone()).or_insert_with(|| v.clone());
		}
		assert!(firsts.len() > 3);
		for v in firsts.values() {
			assert!(c.select_voice(v.index).await.is_ok_and(|s| s.ok), "{}", v.name);
			let h = c.get_heroes().await.expect("the heroes");
			assert_eq!(h.voice, v.index, "{}", v.name);
			let own: BTreeSet<String> = c.get_params(Target::Voice).await.expect("p").params.into_iter().map(|p| p.name).collect();
			for p in &h.params {
				assert!(own.contains(p), "{}: {p}", v.name);
			}
			for p in &h.fx {
				assert!(fx.contains(p), "{}: {p}", v.name);
			}
		}
	});
}

#[test]
fn x_y_and_y_the_counter_goes_up_when_the_state_changes_not_between_idle_reads() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let layout = c.get_settings_layout().await.expect("the layout");
		assert!(!layout.keys.is_empty());
		let n0 = c.get_change_count().await.expect("the counter");
		assert_eq!(c.get_change_count().await.ok(), Some(n0));
		let s0 = c.get_state().await.expect("the state");
		let (key, k) = layout
			.keys
			.iter()
			.find(|(_, k)| k.switchable && k.tuning().is_some_and(|t| t > 0) && k.tuning() != s0.tuning())
			.expect("a tuning key");
		assert!(c.press_settings_key(*key).await.expect("a reply").ok);
		let n1 = c.get_change_count().await.expect("the counter");
		assert!(n1 > n0);
		let s1 = c.get_state().await.expect("the state");
		assert_eq!(s1.tuning(), k.tuning());
		assert_eq!(s1.counter, n1);
	});
}
