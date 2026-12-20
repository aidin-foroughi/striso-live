//! The voice keys (Stca, StcA): the replies as the firmware writes them
//! (striso-control-firmware virtual/tests/transcripts/voice_keys.txt) and the save that writes the
//! board's edits as they are. The client against the board's voice keys: crates/striso-virtual's
//! voice keys tests.
use striso_proto::{protocol::*, voice_keys::*};

/// the firmware's Stca after "bowed:cello on key 12, key 24 cleared" (its transcript)
const FIRMWARE_STCA: [&str; 18] = [
	"a slots 12",
	"a 10 empty - - - - - - -",
	"a 12 ok 400000 bowed cello 15 9 17 -",
	"a 13 ok 402800 brass - 47 9 47 brass",
	"a 14 empty - - - - - - -",
	"a 15 ok 402800 brass trumpet 47 9 47 brass",
	"a 16 ok 401024 accordion - 56 9 56 accordion",
	"a 18 ok 282828 strisy - 0 1 0 strisy",
	"a 20 ok 401400 va - 1 8 1 va",
	"a 22 ok 001840 modal - 9 6 9 modal",
	"a 24 empty - - - - - - bowed",
	"a 26 missing - sax - - - - wind",
	"a 28 ok 280040 ep - 33 14 33 ep",
	"a set sGv12a bowed",
	"a set sGv12p cello",
	"a blank sGv24a",
	"a set sGv26a sax",
	"a end",
];

#[test]
fn stca_as_the_firmware_writes_it_the_keys_their_states_the_edits() {
	let vk = parse_voice_keys(&FIRMWARE_STCA).unwrap();
	assert_eq!(vk.slots.len(), 12);
	let k12 = vk.get(12).unwrap();
	assert_eq!(k12.state, VoiceKeyState::Ok);
	assert!(k12.plays());
	assert_eq!(k12.colour, Some(0x400000));
	assert_eq!(k12.engine.as_deref(), Some("bowed"));
	assert_eq!(k12.preset.as_deref(), Some("cello"));
	assert_eq!((k12.first, k12.count, k12.at), (Some(15), Some(9), Some(17)));
	assert_eq!(k12.factory, None);
	assert!(!k12.is_factory());
	assert!(vk.get(24).unwrap().empty());
	assert_eq!(vk.get(24).unwrap().factory.as_deref(), Some("bowed"));
	assert!(vk.get(26).unwrap().missing());
	assert_eq!(vk.get(26).unwrap().engine.as_deref(), Some("sax"));
	assert_eq!(vk.get(26).unwrap().colour, None);
	assert!(vk.get(18).unwrap().is_factory());
	assert_eq!(vk.keys_of("bowed"), vec![12]);
	assert!(!vk.saved());
	assert_eq!(
		vk.edits.iter().map(ToString::to_string).collect::<Vec<_>>(),
		vec!["a set sGv12a bowed", "a set sGv12p cello", "a blank sGv24a", "a set sGv26a sax"]
	);
	// the lines read back as they came
	assert_eq!(vk.slots.iter().map(ToString::to_string).collect::<Vec<_>>(), FIRMWARE_STCA[1..13].to_vec());
	// a cut reply is none
	assert!(parse_voice_keys(&FIRMWARE_STCA[..5]).is_none());
	assert!(parse_voice_keys(&[FIRMWARE_STCA[0], FIRMWARE_STCA[1], FIRMWARE_STCA[2], "a end"]).is_none());
}

#[test]
fn stca_replies() {
	let ok = parse_voice_key_reply("A ok 12 bowed cello").unwrap();
	assert_eq!((ok.ok, ok.key, ok.engine.as_deref(), ok.preset.as_deref()), (true, 12, Some("bowed"), Some("cello")));
	let none = parse_voice_key_reply("A ok 24 - -").unwrap();
	assert_eq!((none.ok, none.engine.as_deref(), none.preset.as_deref()), (true, None, None));
	let err = parse_voice_key_reply("A err entry 12").unwrap();
	assert_eq!((err.ok, err.key, err.why.as_deref()), (false, 12, Some("entry")));
	assert!(parse_voice_key_reply("K ok 12").is_none());
	assert_eq!(voice_key_command(12, 0x1234).unwrap(), vec![0x53, 0x74, 0x63, 0x41, 12, 0x34, 0x12]);
	assert!(voice_key_command(12, 0x10000).is_err());
}
