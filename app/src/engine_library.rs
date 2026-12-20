//! The engine library (research/package_format.md: awva-package/2): awva engine packages, one
//! file per engine build, `<id>-<slug>.awvapkg`, kept in <app data>/engines/ to put on a board's
//! engine slots, the Striso's or Virtual's, over the console (Stci), e.g.
//!   %APPDATA%\Striso Live\engines\va-fit.awvapkg
//! The app reads nothing of a package: the firmware checks it, keeps it in a slot and says what it
//! is (Stci, Stco); a package carries an image for the board and one for each computer Virtual runs
//! on.
use std::path::{Path, PathBuf};

use crate::firmware_library::{FirmwareInstallError, absolute, read_zip, safe_folder};

/// A package in the library: its file, and its name (the file's, without `.awvapkg`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EnginePackage {
	pub path: PathBuf,
}

impl EnginePackage {
	pub fn new(path: impl Into<PathBuf>) -> Self {
		Self { path: path.into() }
	}

	pub fn name(&self) -> String {
		stem(&base(&self.path.to_string_lossy()))
	}
}

fn base(path: &str) -> String {
	path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

fn stem(file: &str) -> String {
	match file.rfind('.') {
		Some(d) if d > 0 => file[..d].to_string(),
		_ => file.to_string(),
	}
}

/// An engine package's extension (research/package_format.md).
pub const PACKAGE_EXT: &str = "awvapkg";

fn is_package(name: &str) -> bool {
	name.to_lowercase().ends_with(&format!(".{PACKAGE_EXT}"))
}

/// The packages in `dir`, by name.
pub fn find_engines(dir: Option<&Path>) -> Vec<EnginePackage> {
	let Some(dir) = dir else { return Vec::new() };
	let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
	let mut out: Vec<EnginePackage> = rd
		.flatten()
		.filter(|e| e.path().is_file() && is_package(&e.file_name().to_string_lossy()))
		.map(|e| EnginePackage::new(absolute(&e.path())))
		.collect();
	out.sort_by_key(|p| p.name().to_lowercase());
	out
}

/// Whether `source` is an engine to install (not a firmware build): a package, or a zip with
/// packages in it.
pub fn is_engine_source(source: &Path) -> bool {
	let lower = source.to_string_lossy().to_lowercase();
	if !lower.ends_with(".zip") {
		return is_package(&lower);
	}
	read_zip(source).map(|files| files.iter().any(|(n, _)| is_package(n))).unwrap_or(false)
}

/// Copies the packages of `source` (a package, or a zip of them) into `engines_dir`, replacing one
/// of the same name, and returns their paths in the library.
pub fn install_engine(source: &Path, engines_dir: &Path) -> Result<Vec<PathBuf>, FirmwareInstallError> {
	let e = |m: String| FirmwareInstallError(m);
	if !source.is_file() {
		return Err(e(format!("{} is not there", source.display())));
	}
	let mut files: Vec<(String, Vec<u8>)> = Vec::new();
	let src = source.to_string_lossy();
	if src.to_lowercase().ends_with(".zip") {
		let zip = read_zip(source).map_err(|x| e(format!("{} is not a zip: {x}", base(&src))))?;
		for (n, b) in zip {
			if is_package(&n) {
				files.retain(|(k, _)| *k != base(&n));
				files.push((base(&n), b));
			}
		}
		if files.is_empty() {
			return Err(e(format!("the zip has no engine package (.{PACKAGE_EXT})")));
		}
	} else {
		if !is_package(&src) {
			return Err(e(format!("pick an engine package (.{PACKAGE_EXT}) or a zip of them")));
		}
		files.push((base(&src), std::fs::read(source).map_err(|x| e(x.to_string()))?));
	}
	std::fs::create_dir_all(engines_dir).map_err(|x| e(x.to_string()))?;
	let dir = absolute(engines_dir);
	let mut out = Vec::new();
	for (name, bytes) in files {
		// written as <name>.awvapkg.tmp, then renamed: no host sees half of one
		let dest = dir.join(format!("{}.{PACKAGE_EXT}", safe_folder(&stem(&name))?));
		let tmp = PathBuf::from(format!("{}.tmp", dest.display()));
		std::fs::write(&tmp, bytes).map_err(|x| e(x.to_string()))?;
		std::fs::rename(&tmp, &dest).map_err(|x| e(x.to_string()))?;
		out.push(dest);
	}
	Ok(out)
}
