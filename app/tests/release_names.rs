//! The release's file names, the same everywhere: what the packaging scripts write, what the
//! release checks, uploads and sums, what the one-line installers download (the fixed names and
//! their .sha256) and what the README names. A rename in one place fails here, not in a user's
//! install. Also: the version has its section in CHANGELOG.md (the release's notes).
//! (release_names_test.dart; ignored until the packaging scripts are the Rust build's: the
//! coordinator's lane rewrites tool/ and ci/release*.sh, then drops the ignore.)
use std::path::PathBuf;

fn root() -> PathBuf {
	PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn read(p: &str) -> String {
	std::fs::read_to_string(root().join(p)).unwrap_or_else(|e| panic!("{p}: {e}")).replace("\r\n", "\n")
}

fn version() -> String {
	let c = read("Cargo.toml");
	c.lines().find_map(|l| l.strip_prefix("version = \"").and_then(|v| v.strip_suffix('"'))).expect("the workspace's version").to_string()
}

const WIN_ZIP: &str = "StrisoLive-$v-windows-x64.zip";
const WIN_SETUP: &str = "StrisoLive-$v-windows-setup.exe";
const MAC_ZIP: &str = "StrisoLive-$v-macos.zip";
const MAC_DMG: &str = "StrisoLive-$v-macos.dmg";
const FIXED_WIN: &str = "StrisoLive-windows-x64.zip";
const FIXED_MAC: &str = "StrisoLive-macos.zip";

fn workflow() -> String {
	format!("{}\n{}\n{}", read(".github/workflows/release.yml"), read("ci/release_build.sh"), read("ci/release.sh"))
}

#[test]
#[ignore = "the packaging scripts move to the Rust build (the coordinator's lane)"]
fn the_release_workflow_checks_and_uploads_the_four_names() {
	let w = workflow();
	for n in [WIN_ZIP, WIN_SETUP, MAC_ZIP, MAC_DMG] {
		assert!(w.contains(n), "the release checks and uploads {n}");
	}
}

#[test]
#[ignore = "the packaging scripts move to the Rust build (the coordinator's lane)"]
fn the_fixed_names_the_installers_download_are_made_summed_and_uploaded() {
	let w = workflow();
	assert!(read("install-windows.ps1").contains(&format!("$asset = '{FIXED_WIN}'")));
	assert!(read("install-windows.ps1").contains("$sumUrl = \"$zipUrl.sha256\""));
	assert!(read("install-mac.sh").contains(&format!("local asset=\"{FIXED_MAC}\"")));
	assert!(read("install-mac.sh").contains("local sum_url=\"$base/$asset.sha256\""));
	assert!(w.contains(&format!("cp \"dist/{WIN_ZIP}\" dist/{FIXED_WIN}")));
	assert!(w.contains(&format!("cp \"dist/{MAC_ZIP}\" dist/{FIXED_MAC}")));
	assert!(w.contains("SHA256SUMS.txt"));
	assert!(read("install-windows.ps1").contains("releases/latest/download"));
	assert!(read("install-mac.sh").contains("releases/latest/download"));
}

#[test]
#[ignore = "the packaging scripts move to the Rust build (the coordinator's lane)"]
fn the_readme_names_the_same_files() {
	let readme = read("README.md");
	for n in [WIN_ZIP, WIN_SETUP, MAC_ZIP, MAC_DMG] {
		assert!(readme.contains(&n.replace("$v", "<version>")), "{n}");
	}
	assert!(readme.contains(&format!("`{FIXED_MAC}`")));
	assert!(readme.contains(&format!("`{FIXED_WIN}`")));
	assert!(readme.contains("SHA256SUMS.txt"));
}

#[test]
#[ignore = "the packaging scripts move to the Rust build (the coordinator's lane)"]
fn the_version_has_its_notes() {
	let v = version();
	assert!(read("CHANGELOG.md").contains(&format!("\n## {v}\n")), "CHANGELOG.md has a section for {v}: the release notes");
	assert!(read("ci/release.sh").contains("awk -v v=\"$version\" '/^## /{p = ($2 == v); next} p' CHANGELOG.md"));
}
