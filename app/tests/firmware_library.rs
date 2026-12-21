//! How a firmware build is named for the user (docs/flows.md 5 and 8), and installing one for
//! Virtual: a release zip checked against its manifest.json (the platform, the C API, the
//! library's sha256), kept in the firmware folder; a library copied in; macOS's quarantine cleared
//! on what is installed.
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use striso_live::controller::commit_of;
use striso_live::engine_library::{find_engines, install_engine, is_engine_source};
use striso_live::firmware_library::*;

/// the C API the tests install for (the app's is striso_virtual's SV_API_VERSION)
const API: i64 = 2;

fn folder(tmp: &Path, name: &str, manifest: Option<&Value>, raw: Option<&str>) -> PathBuf {
	let d = tmp.join(name);
	std::fs::create_dir_all(&d).unwrap();
	std::fs::write(d.join(virtual_lib_name()), "bytes").unwrap();
	if let Some(m) = manifest {
		std::fs::write(d.join("manifest.json"), m.to_string()).unwrap();
	}
	if let Some(r) = raw {
		std::fs::write(d.join("manifest.json"), r).unwrap();
	}
	d.join(virtual_lib_name())
}

fn base() -> Value {
	json!({
		"name": "striso_virtual",
		"version": "2026-10-24_audition sax v1 (56f7266)",
		"platform": "windows-x64",
		"library": "striso_virtual.dll",
		"sha256": "ab",
		"api_version": 2,
		"firmware_version": "2026-10-25_v2.2.4-299-g56f7266_all",
	})
}

fn with(mut v: Value, k: &str, x: Value) -> Value {
	v[k] = x;
	v
}

#[test]
fn the_manifest_carries_a_title_and_a_description_blank_ones_count_as_none() {
	let m = FirmwareManifest::parse(
		&with(with(base(), "title", json!(" Sax v1 ")), "description", json!("Four saxes on the wind key.")).to_string(),
	)
	.unwrap();
	assert_eq!(m.title.as_deref(), Some("Sax v1"));
	assert_eq!(m.description.as_deref(), Some("Four saxes on the wind key."));
	let none = FirmwareManifest::parse(&with(with(base(), "title", json!("  ")), "description", json!(7)).to_string()).unwrap();
	assert_eq!(none.title, None);
	assert_eq!(none.description, None);
}

#[test]
fn a_build_is_titled_by_its_manifest_else_by_its_folder_a_broken_manifest_names_nothing() {
	let tmp = tempfile::tempdir().unwrap();
	let sax = build_of(&folder(
		tmp.path(),
		"2026-10-24_audition sax v1 (56f7266)",
		Some(&with(with(base(), "title", json!("Sax v1")), "description", json!("Four saxes."))),
		None,
	));
	assert_eq!(sax.title(), "Sax v1");
	assert_eq!(sax.description().as_deref(), Some("Four saxes."));
	assert_eq!(sax.name, "2026-10-24_audition sax v1 (56f7266)");
	let bare = build_of(&folder(tmp.path(), "2026-10-25_v2.2.4-308-g3e05282_all", None, None));
	assert_eq!(bare.title(), "2026-10-25_v2.2.4-308-g3e05282_all");
	assert_eq!(bare.description(), None);
	let broken = build_of(&folder(tmp.path(), "odd", None, Some("{not json")));
	assert_eq!(broken.title(), "odd");
	assert!(broken.manifest.is_none());
	let untitled = build_of(&folder(tmp.path(), "plain", Some(&base()), None));
	assert_eq!(untitled.title(), "plain", "a manifest without a title names nothing");
	assert!(untitled.manifest.is_some());
}

#[test]
fn the_folder_is_listed_newest_name_first_each_with_its_manifest() {
	let tmp = tempfile::tempdir().unwrap();
	folder(tmp.path(), "2026-10-24_audition sax v1 (56f7266)", Some(&with(base(), "title", json!("Sax v1"))), None);
	folder(tmp.path(), "2026-10-25_v2.2.4-308-g3e05282_all", None, None);
	std::fs::create_dir_all(tmp.path().join("empty")).unwrap(); // no library: not a build
	let list = find_firmware_builds(Some(tmp.path()));
	assert_eq!(list.iter().map(|b| b.title()).collect::<Vec<_>>(), vec!["2026-10-25_v2.2.4-308-g3e05282_all", "Sax v1"]);
}

#[test]
fn the_commit_of_a_firmware_version_as_the_board_or_a_library_reports_it() {
	assert_eq!(commit_of(Some("2026-10-25_v2.2.4-308-g3e05282_all")).as_deref(), Some("3e05282"));
	assert_eq!(commit_of(Some("strisoboard_v2.2.4-308-g3e05282")).as_deref(), Some("3e05282"));
	assert_eq!(commit_of(Some("v2.2.4")), None);
	assert_eq!(commit_of(None), None);
}

// installing ---------------------------------------------------------------------------------------

const LIB_BYTES: &[u8] = b"not really a library, but bytes with a hash";

fn sha(b: &[u8]) -> String {
	Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn zip_of(tmp: &Path, platform: &str, api: i64, sha_: Option<&str>, manifest: bool) -> PathBuf {
	let top = format!("striso_virtual-v2.3.0-{platform}");
	let p = tmp.join(format!("{top}.zip"));
	let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
	let o = zip::write::SimpleFileOptions::default();
	z.start_file(format!("{top}/{}", virtual_lib_name()), o).unwrap();
	z.write_all(LIB_BYTES).unwrap();
	z.start_file(format!("{top}/striso_virtual.h"), o).unwrap();
	z.write_all(b"/* header */").unwrap();
	if manifest {
		z.start_file(format!("{top}/manifest.json"), o).unwrap();
		let m = json!({
			"name": "striso_virtual",
			"version": "2026-10-24 v2.3.0",
			"platform": platform,
			"library": virtual_lib_name(),
			"sha256": sha_.map(str::to_string).unwrap_or_else(|| sha(LIB_BYTES)),
			"api_version": api,
			"firmware_version": "2026-10-24_v2.3.0_all",
		});
		z.write_all(m.to_string().as_bytes()).unwrap();
	}
	z.finish().unwrap();
	p
}

#[test]
fn a_release_zip_is_checked_unpacked_as_folder_version_quarantine_cleared() {
	let tmp = tempfile::tempdir().unwrap();
	let calls = RefCell::new(Vec::<Vec<String>>::new());
	let xattr = |exe: &str, args: &[&str]| {
		let mut c = vec![exe.to_string()];
		c.extend(args.iter().map(|s| s.to_string()));
		calls.borrow_mut().push(c);
		(0, String::new())
	};
	let fw = tmp.path().join("firmware");
	let p = install_firmware(&zip_of(tmp.path(), "windows-x64", API, None, true), &fw, API, Some("windows-x64"), Some(&xattr)).unwrap();
	assert!(p.ends_with(Path::new("2026-10-24 v2.3.0").join(virtual_lib_name())));
	assert_eq!(std::fs::read(&p).unwrap(), LIB_BYTES);
	assert!(p.parent().unwrap().join("manifest.json").is_file());
	assert_eq!(
		calls.borrow().as_slice(),
		&[vec!["xattr".to_string(), "-dr".into(), "com.apple.quarantine".into(), p.parent().unwrap().to_string_lossy().into_owned()]]
	);
	assert_eq!(find_firmware_builds(Some(&fw))[0].path, absolute(&p), "the picker lists it");
	// installed again: replaced, not doubled
	install_firmware(&zip_of(tmp.path(), "windows-x64", API, None, true), &fw, API, Some("windows-x64"), Some(&xattr)).unwrap();
	assert_eq!(find_firmware_builds(Some(&fw)).len(), 1);
}

#[test]
fn refused_with_the_reason_another_platform_api_sha_no_manifest_not_a_zip() {
	let tmp = tempfile::tempdir().unwrap();
	let fw = tmp.path().join("firmware");
	let xattr = |_: &str, _: &[&str]| (0, String::new());
	let why = |zip: PathBuf| match install_firmware(&zip, &fw, API, Some("windows-x64"), Some(&xattr)) {
		Ok(_) => "installed".to_string(),
		Err(e) => e.0,
	};
	assert!(why(zip_of(tmp.path(), "macos-universal", API, None, true)).contains("this computer needs windows-x64"));
	assert!(why(zip_of(tmp.path(), "windows-x64", API + 1, None, true)).contains("use a firmware build for this app"));
	assert!(why(zip_of(tmp.path(), "windows-x64", API, Some(&"ab".repeat(32)), true)).contains("does not match its manifest"));
	assert!(why(zip_of(tmp.path(), "windows-x64", API, None, false)).contains("no manifest.json"));
	let junk = tmp.path().join("junk.zip");
	std::fs::write(&junk, "no zip").unwrap();
	assert!(why(junk).contains("is not a zip"));
	assert!(find_firmware_builds(Some(&fw)).is_empty(), "nothing half-installed");
}

/// A zip whose manifest is at its root and that holds `extra` (name, bytes) as well.
fn zip_with(tmp: &Path, version: &str, extra: &[(&str, &[u8])]) -> PathBuf {
	let p = tmp.join(format!("crafted-{}.zip", extra.len()));
	let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
	let o = zip::write::SimpleFileOptions::default();
	z.start_file(virtual_lib_name(), o).unwrap();
	z.write_all(LIB_BYTES).unwrap();
	for (n, b) in extra {
		z.start_file(*n, o).unwrap();
		z.write_all(b).unwrap();
	}
	z.start_file("manifest.json", o).unwrap();
	let m =
		json!({"version": version, "platform": "windows-x64", "library": virtual_lib_name(), "sha256": sha(LIB_BYTES), "api_version": API});
	z.write_all(m.to_string().as_bytes()).unwrap();
	z.finish().unwrap();
	p
}

/// A zip names its files: one that names a file outside itself (an absolute path) is refused, and
/// nothing is written there.
#[test]
fn a_zip_with_a_file_outside_itself_is_refused_and_writes_nothing_there() {
	let tmp = tempfile::tempdir().unwrap();
	let outside = tmp.path().join("outside").join("evil.txt");
	let name = outside.to_string_lossy().replace('\\', "/");
	let xattr = |_: &str, _: &[&str]| (0, String::new());
	let zip = zip_with(tmp.path(), "v1", &[(&name, b"evil")]);
	let r = install_firmware(&zip, &tmp.path().join("firmware"), API, Some("windows-x64"), Some(&xattr));
	assert!(r.as_ref().is_err_and(|e| e.0.contains("outside itself")), "{r:?}");
	assert!(!outside.exists());
}

/// A build's version names its folder in the firmware folder: ".." would name the folder above it
/// (the app's own, with its settings), and the install replaces what is there.
#[test]
fn a_version_that_names_no_folder_of_its_own_is_refused_and_deletes_nothing() {
	let tmp = tempfile::tempdir().unwrap();
	let home = tmp.path().join("home");
	let fw = home.join("firmware");
	std::fs::create_dir_all(&fw).unwrap();
	std::fs::write(home.join("settings.json"), "{}").unwrap();
	let xattr = |_: &str, _: &[&str]| (0, String::new());
	for v in ["..", ".", " ", ".hidden"] {
		let r = install_firmware(&zip_with(tmp.path(), v, &[]), &fw, API, Some("windows-x64"), Some(&xattr));
		assert!(r.as_ref().is_err_and(|e| e.0.contains("not a name for a folder")), "{v:?}: {r:?}");
		assert!(home.join("settings.json").is_file(), "{v:?}: the app's folder kept");
		assert!(fw.is_dir(), "{v:?}: the firmware folder kept");
	}
}

/// A library installed again over the one Virtual has loaded (macOS, Linux: mapped) is a new file,
/// not the loaded one rewritten under it (a code-signed library rewritten in place is killed at its
/// next page-in).
#[cfg(unix)]
#[test]
fn a_library_installed_again_is_a_new_file_not_the_old_one_rewritten() {
	use std::os::unix::fs::MetadataExt;
	let tmp = tempfile::tempdir().unwrap();
	let d = tmp.path().join("my build");
	std::fs::create_dir_all(&d).unwrap();
	let f = d.join(virtual_lib_name());
	std::fs::write(&f, LIB_BYTES).unwrap();
	let xattr = |_: &str, _: &[&str]| (0, String::new());
	let fw = tmp.path().join("firmware");
	let p = install_firmware(&f, &fw, API, None, Some(&xattr)).unwrap();
	let before = std::fs::metadata(&p).unwrap().ino();
	install_firmware(&f, &fw, API, None, Some(&xattr)).unwrap();
	assert_ne!(std::fs::metadata(&p).unwrap().ino(), before);
	let z = zip_of(tmp.path(), "linux-x64", API, None, true);
	let q = install_firmware(&z, &fw, API, Some("linux-x64"), Some(&xattr)).unwrap();
	let before = std::fs::metadata(&q).unwrap().ino();
	install_firmware(&z, &fw, API, Some("linux-x64"), Some(&xattr)).unwrap();
	assert_ne!(std::fs::metadata(&q).unwrap().ino(), before);
}

#[test]
fn a_library_file_is_copied_into_the_firmware_folder_under_its_folders_name() {
	let tmp = tempfile::tempdir().unwrap();
	let d = tmp.path().join("my build");
	std::fs::create_dir_all(&d).unwrap();
	let f = d.join(virtual_lib_name());
	std::fs::write(&f, LIB_BYTES).unwrap();
	let xattr = |_: &str, _: &[&str]| (0, String::new());
	let p = install_firmware(&f, &tmp.path().join("firmware"), API, None, Some(&xattr)).unwrap();
	assert!(p.ends_with(Path::new("my build").join(virtual_lib_name())));
	assert_ne!(p, absolute(&f));
	assert_eq!(std::fs::read(&p).unwrap(), LIB_BYTES);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_a_quarantined_download_is_installed_without_its_quarantine() {
	fn quarantined(p: &Path) -> bool {
		let o = std::process::Command::new("xattr").arg("-l").arg(p).output().unwrap();
		String::from_utf8_lossy(&o.stdout).contains("com.apple.quarantine")
	}
	fn mark(p: &Path) {
		let s = std::process::Command::new("xattr").args(["-w", "com.apple.quarantine", "0081;00000000;Safari;"]).arg(p).status().unwrap();
		assert!(s.success());
	}
	let tmp = tempfile::tempdir().unwrap();
	let fw = tmp.path().join("firmware");
	// a library a browser downloaded: copied in, the copy cleared
	let d = tmp.path().join("downloaded build");
	std::fs::create_dir_all(&d).unwrap();
	let f = d.join(virtual_lib_name());
	std::fs::write(&f, LIB_BYTES).unwrap();
	mark(&f);
	assert!(quarantined(&f));
	let p = install_firmware(&f, &fw, API, None, None).unwrap();
	assert!(!quarantined(&p), "installed without the quarantine");
	// a release zip from the browser: quarantined itself, what it unpacks is not
	let zip = zip_of(tmp.path(), "macos-universal", API, None, true);
	mark(&zip);
	let q = install_firmware(&zip, &fw, API, Some("macos-universal"), None).unwrap();
	assert!(!quarantined(&q));
	assert!(!quarantined(q.parent().unwrap()));
}

// the engine library ---------------------------------------------------------------------------

#[test]
fn engines_are_copied_into_the_library_from_a_package_or_a_zip() {
	let tmp = tempfile::tempdir().unwrap();
	let lib = tmp.path().join("engines");
	let pkg = tmp.path().join("va-fit.awvapkg");
	std::fs::write(&pkg, b"NSCP package").unwrap();
	assert!(is_engine_source(&pkg));
	let got = install_engine(&pkg, &lib).unwrap();
	assert_eq!(got.len(), 1);
	assert_eq!(std::fs::read(&got[0]).unwrap(), b"NSCP package");
	let zip = tmp.path().join("engines.zip");
	let mut z = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
	let o = zip::write::SimpleFileOptions::default();
	z.start_file("x/bowed-1.awvapkg", o).unwrap();
	z.write_all(b"bowed").unwrap();
	z.start_file("x/readme.txt", o).unwrap();
	z.write_all(b"no").unwrap();
	z.finish().unwrap();
	assert!(is_engine_source(&zip));
	install_engine(&zip, &lib).unwrap();
	assert_eq!(find_engines(Some(&lib)).iter().map(|e| e.name()).collect::<Vec<_>>(), vec!["bowed-1", "va-fit"]);
	// a firmware release zip is no engine source
	assert!(!is_engine_source(&zip_of(tmp.path(), "windows-x64", API, None, true)));
	assert!(install_engine(&tmp.path().join("nothing.awvapkg"), &lib).is_err());
}

/// A new build that can't take the place of the one there (moved aside first) puts that one back:
/// the folder holds the build it held, and nothing else is listed.
#[test]
fn a_build_that_cant_take_its_place_puts_the_old_one_back() {
	let tmp = tempfile::tempdir().unwrap();
	let fw = tmp.path().join("firmware");
	let dest = folder(&fw, "v1", Some(&base()), None);
	let dest = dest.parent().unwrap().to_path_buf();
	let new = fw.join(STAGING).join("v1");
	std::fs::create_dir_all(&new).unwrap();
	std::fs::write(new.join(virtual_lib_name()), "new bytes").unwrap();
	let old = fw.join(STAGING).join("v1.old");
	let refuse_new = |a: &Path, b: &Path| if a == new.as_path() { Err(std::io::Error::other("refused")) } else { std::fs::rename(a, b) };
	assert!(replace_dir(&new, &dest, &old, &refuse_new).is_err());
	assert_eq!(std::fs::read_to_string(dest.join(virtual_lib_name())).unwrap(), "bytes", "the build that was there");
	let names: Vec<String> = find_firmware_builds(Some(&fw)).iter().map(|b| b.name.clone()).collect();
	assert_eq!(names, ["v1"]);
}

/// Windows: the build Virtual has loaded can't be replaced; the install fails and leaves no second
/// entry beside it (what it unpacked is in STAGING, never listed).
#[cfg(windows)]
#[test]
fn windows_a_loaded_build_installed_again_fails_and_lists_once() {
	use std::os::windows::fs::OpenOptionsExt;
	let tmp = tempfile::tempdir().unwrap();
	let fw = tmp.path().join("firmware");
	let xattr = |_: &str, _: &[&str]| (0, String::new());
	let zip = zip_with(tmp.path(), "v1", &[]);
	let lib = install_firmware(&zip, &fw, API, Some("windows-x64"), Some(&xattr)).unwrap();
	// held as a loaded library is: no sharing
	let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&lib).unwrap();
	assert!(install_firmware(&zip, &fw, API, Some("windows-x64"), Some(&xattr)).is_err());
	drop(held);
	let names: Vec<String> = find_firmware_builds(Some(&fw)).iter().map(|b| b.name.clone()).collect();
	assert_eq!(names, ["v1"]);
	assert!(install_firmware(&zip, &fw, API, Some("windows-x64"), Some(&xattr)).is_ok(), "installed once it is let go");
}

/// A build moved aside whose way back failed is put back by the next install (the error's promise);
/// what earlier installs left is cleared, and a file in STAGING that can't be deleted never stops
/// an install.
#[test]
fn the_next_install_puts_back_a_build_left_aside_and_clears_the_rest() {
	let tmp = tempfile::tempdir().unwrap();
	let fw = tmp.path().join("firmware");
	let xattr = |_: &str, _: &[&str]| (0, String::new());
	// a failed install's folder: v0 aside, its place empty
	let failed = fw.join(STAGING).join("1").join("v0.old");
	std::fs::create_dir_all(&failed).unwrap();
	std::fs::write(failed.join(virtual_lib_name()), "v0 bytes").unwrap();
	// a finished one's leftover (a loaded library's folder): never put back
	let done = fw.join(STAGING).join("2");
	std::fs::create_dir_all(done.join("v9.old")).unwrap();
	std::fs::write(done.join("done"), "").unwrap();
	install_firmware(&zip_with(tmp.path(), "v1", &[]), &fw, API, Some("windows-x64"), Some(&xattr)).unwrap();
	assert_eq!(std::fs::read_to_string(fw.join("v0").join(virtual_lib_name())).unwrap(), "v0 bytes");
	assert!(!fw.join("v9").exists());
	assert_eq!(std::fs::read_dir(fw.join(STAGING)).unwrap().count(), 0, "STAGING cleared");
}

/// A library file is put in place as a zip's build is: through STAGING, nothing left beside it.
#[test]
fn a_library_file_goes_through_staging_and_leaves_nothing_beside_it() {
	let tmp = tempfile::tempdir().unwrap();
	let d = tmp.path().join("my build");
	std::fs::create_dir_all(&d).unwrap();
	let f = d.join(virtual_lib_name());
	std::fs::write(&f, LIB_BYTES).unwrap();
	let xattr = |_: &str, _: &[&str]| (0, String::new());
	let fw = tmp.path().join("firmware");
	let p = install_firmware(&f, &fw, API, None, Some(&xattr)).unwrap();
	install_firmware(&f, &fw, API, None, Some(&xattr)).unwrap();
	let names: Vec<String> =
		std::fs::read_dir(p.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
	assert_eq!(names, [virtual_lib_name()]);
	assert_eq!(std::fs::read_dir(fw.join(STAGING)).unwrap().count(), 0);
}
