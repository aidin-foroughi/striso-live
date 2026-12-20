//! StcT, the settings dials from the console (doc/dials_console.md): the replies parsed as the
//! firmware writes them (its virtual/tests/transcripts/dials.txt), and a firmware without StcT. The
//! client against the board's dials: crates/striso-virtual's dials tests.
mod support;

use std::rc::Rc;

use striso_proto::rt::ManualRuntime;
use striso_proto::{client::*, dials::*};
use support::SilentTransport;

#[test]
fn the_list_even_steps_fixed_values_a_cut_list_is_none() {
	let l = parse_dial_list(&[
		"T dial 0 ch 1 16 1",
		"T dial 2 bend values 12 24 48 96",
		"T dial 4 sustain 0.000 1.000 0.001",
		"T dial 6 fine -100.00 100.00 3.125",
		"T end",
	])
	.unwrap();
	assert_eq!(l.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), vec!["ch", "bend", "sustain", "fine"]);
	assert_eq!((l[0].min, l[0].max, l[0].divisions()), (1.0, 16.0, Some(15)));
	assert_eq!(l[1].values, Some(vec![12.0, 24.0, 48.0, 96.0]));
	assert_eq!(l[1].divisions(), Some(3));
	assert_eq!(l[2].divisions(), Some(1000));
	assert_eq!(l[3].divisions(), Some(64));
	assert!(parse_dial_list(&["T dial 0 ch 1 16 1"]).is_none());
}

#[test]
fn the_replies_and_the_command() {
	assert_eq!(parse_dial_reply("T vol 100"), Some(DialReply { name: Some("vol".into()), value: Some(100.0), refused: None }));
	assert_eq!(parse_dial_reply("T fine -9.38"), Some(DialReply { name: Some("fine".into()), value: Some(-9.38), refused: None }));
	assert_eq!(parse_dial_reply("T err 7"), Some(DialReply { name: None, value: None, refused: Some(7) }));
	assert_eq!(parse_dial_reply("T end"), None);
	let c = dial_set_command(3, 100.0).unwrap();
	assert_eq!(c[..5], [0x53, 0x74, 0x63, 0x54, 3]);
	assert_eq!(f32::from_le_bytes([c[5], c[6], c[7], c[8]]), 100.0);
	assert_eq!(dial_list_command()[4], 255);
}

#[test]
fn a_firmware_without_stct_does_not_answer_no_dials() {
	let m = ManualRuntime::new();
	let c = StrisoClient::new(Rc::new(SilentTransport::default()), m.rt());
	m.block_on(async move {
		c.connect().await.unwrap();
		assert!(c.list_dials().await.is_err());
		c.disconnect().await;
	});
}
