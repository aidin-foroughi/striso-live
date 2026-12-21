//! The command line's options: a value an option doesn't take is an error, never another
//! behaviour (a --fake-save with a typo must not save for real, nor pass as ok).
use striso_live::controller::AppOptions;
use striso_proto::save_touch::FakeSave;

#[test]
fn fake_save_takes_ok_or_fail_and_refuses_anything_else() {
	assert_eq!(AppOptions::parse(&["--fake-save"]).unwrap().fake_save, Some(FakeSave::Ok));
	assert_eq!(AppOptions::parse(&["--fake-save=ok"]).unwrap().fake_save, Some(FakeSave::Ok));
	assert_eq!(AppOptions::parse(&["--fake-save=fail"]).unwrap().fake_save, Some(FakeSave::Fail));
	assert_eq!(AppOptions::parse(&["--no-usb"]).unwrap().fake_save, None);
	let e = AppOptions::parse(&["--fake-save=x"]).err().unwrap();
	assert!(e.contains("ok or fail"), "{e}");
}

/// An option it doesn't know, or a value it can't read, is refused: a mistyped --no-audio or
/// --no-usb must not open the audio devices or the board, a --smoke=abc must not run unbounded.
#[test]
fn unknown_options_and_unreadable_values_are_refused() {
	for a in ["--no-audo", "--no-usbb", "--smoke=abc", "--smoke=-1", "--board-smoke=x", "--hidden=1", "--virtual-lib=", "file.txt"] {
		assert!(AppOptions::parse(&[a]).is_err(), "{a}");
	}
	let o = AppOptions::parse(&["--smoke=5", "--hidden", "--offscreen", "-psn_0_12345"]).unwrap();
	assert_eq!((o.smoke, o.hidden, o.offscreen), (Some(5.0), true, true));
	let o = AppOptions::parse(&["--board-smoke", "--no-usb"]).unwrap();
	assert_eq!((o.board_smoke, o.hidden, o.no_audio, o.no_usb), (Some(20.0), true, true, false));
	assert_eq!(AppOptions::parse(&["--board-smoke=7.5"]).unwrap().board_smoke, Some(7.5));
}
