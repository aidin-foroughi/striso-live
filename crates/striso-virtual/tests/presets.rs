//! striso_proto's client against the virtual board's sound presets (doc/presets_console.md): save
//! as, list, read back, open, delete; a preset file from elsewhere installed and opened by name,
//! with what the board clamped and skipped; the board's refusals in its own words. The reply
//! formats: striso-proto's tests/presets.rs.
mod support;

use striso_proto::presets::describe_preset_file;
use support::{boot, run};

#[test]
fn save_as_list_read_back_open_delete() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let (b, c) = (&s.b, &s.c);
		let voices = c.list_voices().await.expect("the voices");
		let pad = voices.iter().find(|v| v.name == "va:pad").expect("va:pad");
		let _ = c.select_voice(pad.index).await;
		let l = c.list_presets().await.expect("the presets");
		assert!(l.store_on);
		assert_eq!(l.presets.len(), voices.len(), "the factory presets are the voice entries");
		assert_eq!(l.presets.iter().find(|p| p.title == "pad" && p.engine == "va").expect("pad").id, 33025, "the spec's example id");
		let saved = c.save_preset_as("Warm pad", "Slow attack, dark.").await.expect("saved");
		assert!(saved.ok);
		let list = c.list_presets().await.expect("the presets");
		let mine: Vec<_> = list.user().collect();
		assert_eq!(mine.len(), 1);
		let m = mine[0];
		assert_eq!(
			(Some(m.id), m.engine.as_str(), m.title.as_str(), m.description.as_deref()),
			(saved.id, "va", "Warm pad", Some("Slow attack, dark."))
		);
		let id = saved.id.expect("an id");
		let text = c.preset_text(id).await.expect("its text").text.expect("a text");
		assert_eq!(describe_preset_file(&text).title.as_deref(), Some("Warm pad"));
		assert_eq!(describe_preset_file(&text).engine.as_deref(), Some("va"));
		let _ = c.select_voice(0).await;
		let o = c.open_preset(id).await.expect("opened");
		assert!(o.ok);
		assert!(o.exact);
		assert_eq!(o.voice, voices.iter().find(|v| v.engine == "va").map(|v| v.index), "its engine's first voice");
		assert_eq!(Some(b.state().voice), o.voice);
		assert!(c.delete_preset(id).await.expect("deleted").ok);
		assert_eq!(c.list_presets().await.expect("the presets").user().count(), 0);
		assert_eq!(c.delete_preset(id).await.expect("a reply").why, Some(format!("no preset {id}")));
		assert_eq!(c.delete_preset(33025).await.expect("a reply").why.as_deref(), Some("factory 33025"));
	});
}

#[test]
fn install_a_file_from_elsewhere_loads_by_name_with_what_was_clamped_and_skipped() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let file = serde_json::json!({
			"format": "awva-preset/1",
			"engine": {"id": "va", "version": "v2.2.4-200", "params_hash": "00000000"},
			"title": "From an older va",
			"params": {"gain": 99, "release": 0.3, "old_knob": 1},
		})
		.to_string();
		let r = c.install_preset(file.as_bytes()).await.expect("installed");
		assert!(r.ok);
		let id = r.id.expect("an id");
		assert_eq!(c.preset_text(id).await.expect("its text").text.as_deref(), Some(file.as_str()), "stored byte for byte");
		let o = c.open_preset(id).await.expect("opened");
		assert!(o.ok);
		assert!(!o.exact);
		assert_eq!(o.clamped_names, vec!["gain"]);
		assert_eq!(o.skipped_names, vec!["old_knob"]);
		assert!(o.missing > 0);
		// refused, with the board's reason
		assert_eq!(c.install_preset(b"{not json").await.expect("a reply").why.as_deref(), Some("syntax"));
		assert_eq!(
			c.install_preset(file.replace("\"va\"", "\"nosuch\"").as_bytes()).await.expect("a reply").why.as_deref(),
			Some("engine nosuch")
		);
		assert_eq!(c.install_preset(&[]).await.expect("a reply").why.as_deref(), Some("empty"));
		assert_eq!(c.save_preset_as(&"x".repeat(64), "").await.expect("a reply").why.as_deref(), Some("fields"));
		assert_eq!(c.preset_text(32768).await.expect("a reply").why.as_deref(), Some("no text 32768"), "strisy has no presets");
		let factory = c.preset_text(33025).await.expect("a reply").text.expect("a text");
		assert_eq!(describe_preset_file(&factory).title.as_deref(), Some("pad"), "a factory preset's text");
	});
}
