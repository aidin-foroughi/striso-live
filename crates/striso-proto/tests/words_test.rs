//! Stcw, the parameters' words: the command, the reply's lines, their place on the parameters.
use striso_proto::protocol::*;

#[test]
fn stcw_is_stcw() {
	assert_eq!(String::from_utf8(Cmd::words()).unwrap(), "Stcw");
}

#[test]
fn the_header_and_a_line_index_icon_label_hover_dash_for_none() {
	assert_eq!(
		parse_words_header("words 0 modal:wine glass 21"),
		Some(ParamsHeader { target: Target::Voice, name: "modal:wine glass".into(), count: 21 })
	);
	let w = parse_words_line("3 release+pedal Release with the pedal|How long it rings: 0 off | 1 on. Range 0 to 3.\r").unwrap();
	assert_eq!(
		(w.index, w.icon.as_str(), w.label.as_str(), w.hover.as_str()),
		(3, "release+pedal", "Release with the pedal", "How long it rings: 0 off | 1 on. Range 0 to 3.")
	);
	let none = parse_words_line("7 - |").unwrap();
	assert_eq!((none.index, none.icon.as_str(), none.label.as_str(), none.hover.as_str()), (7, "", "", ""));
	assert!(parse_words_line("params 0 va 3").is_none());
}

#[test]
fn the_words_go_onto_the_parameters_by_index_another_length_leaves_them() {
	let p = |i: u8| Param::new(i, &format!("p{i}"), "g", 0.0, 1.0, 0.0, Kind::Continuous);
	let mut ps = vec![p(0), p(1)];
	apply_words(&mut ps, &[ParamWords::new(0, "level", "Level", "How loud."), ParamWords::new(1, "", "", "")]);
	assert_eq!((ps[0].icon.as_str(), ps[0].label.as_str(), ps[0].hover.as_str(), ps[1].icon.as_str()), ("level", "Level", "How loud.", ""));
	apply_words(&mut ps, &[ParamWords::new(0, "x", "X", "Y")]);
	assert_eq!(ps[0].icon, "level");
}

/// By the parameter's index, not its place in the list (one rule with the app's key lookup).
#[test]
fn the_words_go_onto_the_parameter_with_their_index_wherever_it_is_in_the_list() {
	let p = |i: u8| Param::new(i, &format!("p{i}"), "g", 0.0, 1.0, 0.0, Kind::Continuous);
	let mut ps = vec![p(1), p(0)];
	apply_words(&mut ps, &[ParamWords::new(0, "level", "Level", ""), ParamWords::new(1, "tone", "Tone", "")]);
	assert_eq!((ps[0].label.as_str(), ps[1].label.as_str()), ("Tone", "Level"));
}
