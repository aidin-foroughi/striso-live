//! The board's sound presets on the console (doc/presets_console.md): the replies parsed as the
//! spec writes them. The client against the board's presets: crates/striso-virtual's presets tests.
use striso_proto::presets::*;

#[test]
fn the_replies_j_factory_then_user_a_description_after_bar_unreadable_store_off() {
	let l = parse_preset_list(&[
		"J 32768 strisy - strisy|",
		"J 33025 va - pad|",
		"J 3 va v2.2.4-340 Warm pad|Slow attack | dark.",
		"J 4 ? - (unreadable)|",
		"J end 4",
	])
	.unwrap();
	assert!(l.store_on);
	assert_eq!(l.presets.iter().map(|p| p.id).collect::<Vec<_>>(), vec![32768, 33025, 3, 4]);
	assert!(l.presets[1].factory());
	assert_eq!(l.presets[1].version, None);
	assert_eq!(l.presets[2].title, "Warm pad");
	assert_eq!(l.presets[2].description.as_deref(), Some("Slow attack | dark."), "the rest of the line, | and all");
	assert_eq!(l.presets[1].description, None);
	assert_eq!(l.presets[2].version.as_deref(), Some("v2.2.4-340"));
	assert!(!l.presets[3].readable());
	assert!(!parse_preset_list(&["J 1 va - x", "J store off", "J end 1"]).unwrap().store_on);
	assert!(parse_preset_list(&["J 1 va - x"]).is_none(), "cut short");
}

/// `J end <n>` counts the presets the board listed: a line lost or garbled on the way is not a
/// whole list.
#[test]
fn the_replies_j_a_list_whose_count_does_not_match_or_with_a_line_it_cannot_read_is_none() {
	assert!(parse_preset_list(&["J 1 va - x", "J end 2"]).is_none(), "a line lost");
	assert!(parse_preset_list(&["J 1 va - x", "J 2 va - y", "J end 1"]).is_none(), "a line more");
	assert!(parse_preset_list(&["J 1 va - x", "J zz", "J end 1"]).is_none(), "a garbled line");
	assert_eq!(parse_preset_list(&["J 1 va - x", "J store off", "J end 1"]).unwrap().presets.len(), 1);
}

#[test]
fn the_replies_o_exact_the_report_with_its_names_errors() {
	let e = parse_open_report(&["O ok 33025 voice 2 exact"]).unwrap();
	assert!(e.exact);
	assert_eq!(e.voice, Some(2));
	let lines = ["O ok 3 voice 2 clamped 2 skipped 1 missing 4", "O clamped gain cutoff", "O skipped old_knob"];
	assert!(!open_done(&lines[..1]), "the names follow");
	assert!(open_done(&lines));
	let r = parse_open_report(&lines).unwrap();
	assert_eq!((r.clamped, r.skipped, r.missing), (2, 1, 4));
	assert_eq!(r.clamped_names, vec!["gain", "cutoff"]);
	assert_eq!(r.skipped_names, vec!["old_knob"]);
	let err = parse_open_report(&["O err engine nosuch"]).unwrap();
	assert!(!err.ok);
	assert_eq!(err.why.as_deref(), Some("engine nosuch"));
}

#[test]
fn the_replies_j_the_text_as_stored_its_final_newline_from_the_byte_count_errors() {
	let t = parse_preset_text(&["j 3 10", "{\"a\": 1", "}", "j end"]).unwrap();
	assert_eq!(t.text.as_deref(), Some("{\"a\": 1\n}\n"));
	assert_eq!(parse_preset_text(&["j 3 9", "{\"a\": 1", "}", "j end"]).unwrap().text.as_deref(), Some("{\"a\": 1\n}"));
	assert_eq!(parse_preset_text(&["j err factory 33025"]).unwrap().why.as_deref(), Some("factory 33025"));
}

#[test]
fn the_replies_the_commands_two_byte_ids_an_upload_with_its_length() {
	assert_eq!(preset_open_command(33025).unwrap(), vec![0x53, 0x74, 0x63, b'O', 0x01, 0x81]);
	let up = preset_upload_command(1, b"Pad");
	assert_eq!(up[..9], [0x53, 0x74, 0x63, b'F', 1, 3, 0, 0, 0]);
	assert_eq!(preset_delete_command(3).unwrap(), vec![0x53, 0x74, 0x63, b'x', 3, 0]);
	assert_eq!(std::str::from_utf8(&up[9..]).unwrap(), "Pad");
	let j: serde_json::Value = serde_json::from_slice(&save_as_bytes(" Pad ", " Dark. ")).unwrap();
	assert_eq!(j, serde_json::json!({"title": "Pad", "description": "Dark."}));
	assert!(preset_delete_command(0).is_err());
}

#[test]
fn a_short_body_with_an_end_marker_is_incomplete() {
	assert!(parse_preset_text(&["j 3 150", "{}", "j end"]).is_none());
}
