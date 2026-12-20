//! The settings file: what can't be read is never written over.
use striso_live::store::Store;

/// A settings file that can't be read (damaged, or written by something else) is moved aside whole
/// and the app starts fresh; the next setting written does not wipe what the user had.
#[test]
fn a_settings_file_that_cannot_be_read_is_moved_aside_not_written_over() {
	let tmp = tempfile::tempdir().unwrap();
	let path = tmp.path().join("settings.json");
	std::fs::write(&path, "{\"usbIntent\": \"off\", \"presets\": [1, 2").unwrap();
	let s = Store::open(&path);
	assert!(s.problem.as_deref().is_some_and(|p| p.contains("moved to")), "{:?}", s.problem);
	assert!(s.set("virtualOn", true));
	let aside: Vec<_> = std::fs::read_dir(tmp.path())
		.unwrap()
		.flatten()
		.filter(|e| e.file_name().to_string_lossy().starts_with("settings.json.bad-"))
		.collect();
	assert_eq!(aside.len(), 1);
	assert_eq!(std::fs::read_to_string(aside[0].path()).unwrap(), "{\"usbIntent\": \"off\", \"presets\": [1, 2");
	assert_eq!(Store::open(&path).get_bool("virtualOn"), Some(true));
}

#[test]
fn a_settings_file_is_read_back_as_written() {
	let tmp = tempfile::tempdir().unwrap();
	let path = tmp.path().join("settings.json");
	let s = Store::open(&path);
	assert!(s.problem.is_none());
	assert!(s.set("usbIntent", "off"));
	let again = Store::open(&path);
	assert!(again.problem.is_none());
	assert_eq!(again.get_str("usbIntent").as_deref(), Some("off"));
	assert!(!tmp.path().join("settings.json.tmp").exists());
}
