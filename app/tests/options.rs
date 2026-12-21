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
