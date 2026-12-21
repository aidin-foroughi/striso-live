//! The virtual Striso's firmware builds on this computer (the app ships none): every folder in
//! <app data>/firmware/ that holds a striso_virtual library, e.g.
//!   %APPDATA%\Striso Live\firmware\2026-10-24 v2.2.4-80\striso_virtual.dll
//!   ~/Library/Application Support/Striso Live/firmware/2026-10-24 v2.2.4-80/libstriso_virtual.dylib
//! A firmware release publishes the library next to its UF2 (striso_virtual-<version>-*.zip).
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

/// The library's file name on this system.
pub fn virtual_lib_name() -> &'static str {
	if cfg!(windows) {
		"striso_virtual.dll"
	} else if cfg!(target_os = "macos") {
		"libstriso_virtual.dylib"
	} else {
		"libstriso_virtual.so"
	}
}

/// A path made absolute (without resolving links).
pub fn absolute(p: &Path) -> PathBuf {
	std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

#[derive(Clone, Debug, PartialEq)]
pub struct FirmwareBuild {
	/// The library file.
	pub path: PathBuf,
	/// Its folder's name (the version it was published as), or the file's folder for one loaded
	/// from elsewhere.
	pub name: String,
	/// What its manifest.json says about it, when the folder has one (a release zip installed by
	/// the app; an audition that was given one).
	pub manifest: Option<FirmwareManifest>,
}

impl FirmwareBuild {
	/// How the user knows it: the manifest's title, else the folder's name.
	pub fn title(&self) -> String {
		self.manifest.as_ref().and_then(|m| m.title.clone()).unwrap_or_else(|| self.name.clone())
	}

	pub fn description(&self) -> Option<String> {
		self.manifest.as_ref().and_then(|m| m.description.clone())
	}
}

/// The builds in `dir` (one per folder; not the installs' [`STAGING`] or any other hidden one),
/// newest name first.
pub fn find_firmware_builds(dir: Option<&Path>) -> Vec<FirmwareBuild> {
	let Some(dir) = dir else { return Vec::new() };
	let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
	let mut out: Vec<FirmwareBuild> = rd
		.flatten()
		.filter(|e| e.path().is_dir() && !e.file_name().to_string_lossy().starts_with('.'))
		.map(|e| e.path().join(virtual_lib_name()))
		.filter(|f| f.is_file())
		.map(|f| build_of(&f))
		.collect();
	out.sort_by(|a, b| b.name.cmp(&a.name));
	out
}

/// A library file anywhere, as a build: its folder's name, and its manifest.json when the folder
/// has a readable one.
pub fn build_of(path: &Path) -> FirmwareBuild {
	let abs = absolute(path);
	let name =
		abs.parent().and_then(|p| p.file_name()).or_else(|| abs.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
	let mf = abs.parent().map(|p| p.join("manifest.json"));
	// a manifest the app cannot read names nothing; the folder's name does
	let manifest = mf.filter(|m| m.is_file()).and_then(|m| std::fs::read_to_string(m).ok()).and_then(|t| FirmwareManifest::parse(&t).ok());
	FirmwareBuild { path: abs, name, manifest }
}

/// The release's platform word for this system (in striso_virtual-VERSION-PLATFORM.zip).
pub fn virtual_platform() -> &'static str {
	if cfg!(windows) {
		"windows-x64"
	} else if cfg!(target_os = "macos") {
		"macos-universal"
	} else {
		"linux-x64"
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirmwareInstallError(pub String);

impl fmt::Display for FirmwareInstallError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.0)
	}
}

impl std::error::Error for FirmwareInstallError {}

fn err<T>(m: impl Into<String>) -> Result<T, FirmwareInstallError> {
	Err(FirmwareInstallError(m.into()))
}

/// What a build says about itself (manifest.json, the firmware's tools/package.sh; an audition's
/// folder gets one too). `title` and `description` are how the user knows the build
/// (docs/flows.md 8); the rest checks the zip at install time.
#[derive(Clone, Debug, PartialEq)]
pub struct FirmwareManifest {
	pub version: String,
	pub platform: String,
	pub library: String,
	pub sha256: String,
	pub api_version: i64,
	pub firmware_version: Option<String>,
	pub runtime: Option<String>,
	pub title: Option<String>,
	pub description: Option<String>,
}

impl FirmwareManifest {
	pub fn parse(json: &str) -> Result<Self, FirmwareInstallError> {
		let j: Value = match serde_json::from_str(json) {
			Ok(j) => j,
			Err(e) => return err(format!("its manifest.json is not JSON: {e}")),
		};
		let Some(m) = j.as_object() else { return err("its manifest.json is not an object") };
		let s = |k: &str| -> Result<String, FirmwareInstallError> {
			match m.get(k).and_then(Value::as_str) {
				Some(v) if !v.is_empty() => Ok(v.to_string()),
				_ => err(format!("its manifest.json has no \"{k}\"")),
			}
		};
		let opt = |k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
		let words = |k: &str| m.get(k).and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
		let api = match m.get("api_version") {
			Some(Value::Number(n)) if n.is_i64() => n.as_i64().unwrap_or_default(),
			_ => return err("its manifest.json has no \"api_version\""),
		};
		Ok(Self {
			version: s("version")?,
			platform: s("platform")?,
			library: s("library")?,
			sha256: s("sha256")?.to_lowercase(),
			api_version: api,
			firmware_version: opt("firmware_version"),
			runtime: opt("runtime"),
			title: words("title"),
			description: words("description"),
		})
	}
}

/// A file or folder name from a version or a name: no path separators or characters Windows
/// refuses; an error for one that names no file of its own ("", ".", "..", or hidden: a leading
/// dot).
pub fn safe_folder(v: &str) -> Result<String, FirmwareInstallError> {
	let f = v.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 0x20 { '_' } else { c }).collect::<String>().trim().to_string();
	if f.is_empty() || f.starts_with('.') {
		return err(format!("\"{v}\" is not a name for a folder"));
	}
	Ok(f)
}

/// How a command is run: (program, arguments) -> (exit code, its stderr). Tests give their own.
pub type RunFn<'a> = &'a dyn Fn(&str, &[&str]) -> (i32, String);

/// macOS: a file downloaded by a browser (and what is unpacked from it by the system) carries the
/// quarantine attribute, and dlopen refuses an unsigned quarantined library. The app clears it on
/// what it installs. Elsewhere nothing to do. Returns false when xattr failed.
pub fn clear_quarantine(path: &Path, run: Option<RunFn>) -> bool {
	if !cfg!(target_os = "macos") && run.is_none() {
		return true;
	}
	let p = path.to_string_lossy().into_owned();
	let args = ["-dr", "com.apple.quarantine", p.as_str()];
	let (code, stderr) = match run {
		Some(r) => r("xattr", &args),
		None => match std::process::Command::new("xattr").args(args).output() {
			Ok(o) => (o.status.code().unwrap_or(-1), String::from_utf8_lossy(&o.stderr).into_owned()),
			Err(e) => (-1, e.to_string()),
		},
	};
	// exit 1 with "No such xattr" is fine: nothing was quarantined
	code == 0 || stderr.contains("No such xattr")
}

/// A zip's files: (name, bytes), directories left out. Every name is a relative path inside the
/// zip (no root, drive, `..` or backslash): a zip with any other is refused, so nothing it holds
/// can be written outside the folder it is unpacked into.
pub fn read_zip(path: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
	let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
	let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
	let mut out = Vec::new();
	for i in 0..z.len() {
		let mut e = z.by_index(i).map_err(|e| e.to_string())?;
		let name = e.name().to_string();
		if e.enclosed_name().is_none() || name.contains('\\') || name.contains(':') || name.starts_with('/') {
			return Err(format!("it holds a file outside itself ({name})"));
		}
		if e.is_dir() {
			continue;
		}
		let mut b = Vec::new();
		e.read_to_end(&mut b).map_err(|e| e.to_string())?;
		out.push((name, b));
	}
	Ok(out)
}

/// The firmware folder's folder where an install unpacks a build and puts the one it replaces
/// aside: hidden (a version never names a hidden folder: [`safe_folder`]), so never listed.
pub const STAGING: &str = ".staging";

/// How a folder is renamed (`std::fs::rename`; tests give one that fails).
pub type RenameFn<'a> = &'a dyn Fn(&Path, &Path) -> std::io::Result<()>;

/// `new` (a folder in [`STAGING`]) becomes `dest`: a `dest` there is moved aside into `old` first,
/// so a folder that can't move (Windows: a library loaded from it) stays whole and the install
/// fails; when `new` can't take its place, `old` goes back, and when even that fails it stays in
/// STAGING and the next install puts it back ([`clear_staging`]). Once `new` is in place the
/// install is done: `old` is deleted, and when it can't be (macOS and Linux keep a loaded
/// library's file until it is unloaded; Windows refuses) it stays in STAGING for the next install
/// to clear.
pub fn replace_dir(new: &Path, dest: &Path, old: &Path, rename: RenameFn) -> std::io::Result<()> {
	if !dest.exists() {
		return rename(new, dest);
	}
	if old.exists() {
		std::fs::remove_dir_all(old)?;
	}
	rename(dest, old)?;
	if let Err(e) = rename(new, dest) {
		// the build that was there goes back (when even that fails, the error says where it is)
		return match rename(old, dest) {
			Ok(()) => Err(e),
			Err(back) => Err(std::io::Error::other(format!(
				"{e}; the build that was there is in {} ({back}): the next install puts it back",
				old.display()
			))),
		};
	}
	let _ = std::fs::remove_dir_all(old); // (see above: kept for the next install)
	Ok(())
}

/// What earlier installs left in `dir`'s [`STAGING`] (a folder each), before the next: a build
/// moved aside whose place is still empty (`<v>.old`: its way back failed) goes back to `dir/<v>`;
/// the rest (a build replaced whose library was loaded, what a failed install unpacked) is deleted.
/// Best effort: what can't be deleted now (a file another program holds) stays for a later install,
/// and the next install unpacks in a folder of its own ([`install_folder`]).
pub fn clear_staging(dir: &Path) {
	let Ok(installs) = std::fs::read_dir(dir.join(STAGING)) else { return };
	for i in installs.flatten().map(|e| e.path()) {
		let failed = !i.join(DONE).exists();
		for p in std::fs::read_dir(&i).into_iter().flatten().flatten().map(|e| e.path()) {
			if let Some(dest) = file_name(&p).strip_suffix(".old").map(|v| dir.join(v))
				&& failed
				&& !dest.exists()
			{
				let _ = std::fs::rename(&p, &dest);
			}
		}
		let _ = if i.is_dir() { std::fs::remove_dir_all(&i) } else { std::fs::remove_file(&i) };
	}
}

/// In an install's folder of STAGING: it finished, nothing in it goes back.
const DONE: &str = "done";

/// A new folder of STAGING for one install (1, 2, ...: one left behind is never written into).
fn install_folder(staging: &Path) -> std::io::Result<PathBuf> {
	std::fs::create_dir_all(staging)?;
	for n in 1u32.. {
		let p = staging.join(n.to_string());
		match std::fs::create_dir(&p) {
			Ok(()) => return Ok(p),
			Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
			Err(e) => return Err(e),
		}
	}
	unreachable!("a free folder")
}

fn file_name(p: &Path) -> String {
	p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Installs a firmware build into `firmware_dir` and returns its library's path:
/// - a release zip (striso_virtual-VERSION-PLATFORM.zip): unpacked, its manifest.json checked
///   (this platform, the C API `api_version`, the library's sha256), kept as DIR/VERSION/;
/// - a library file: copied into DIR/its folder's name/.
///
/// Either is put in place the same way: unpacked in [`STAGING`], then [`replace_dir`].
///
/// macOS: the quarantine attribute is cleared on what is installed.
pub fn install_firmware(
	source: &Path,
	firmware_dir: &Path,
	api_version: i64,
	platform: Option<&str>,
	run: Option<RunFn>,
) -> Result<PathBuf, FirmwareInstallError> {
	if !source.is_file() {
		return err(format!("{} is not there", source.display()));
	}
	let io = |e: std::io::Error| FirmwareInstallError(e.to_string());
	std::fs::create_dir_all(firmware_dir).map_err(io)?;
	let dir = absolute(firmware_dir);
	let (dest, lib);
	let files: Vec<(String, Vec<u8>)> = if source.to_string_lossy().to_lowercase().ends_with(".zip") {
		let files = match read_zip(source) {
			Ok(f) => f,
			Err(e) => return err(format!("{} is not a zip: {e}", file_name(source))),
		};
		if files.is_empty() {
			return err(format!("{} is not a zip (or it is empty)", file_name(source)));
		}
		let mf: Vec<&(String, Vec<u8>)> = files.iter().filter(|(n, _)| n == "manifest.json" || n.ends_with("/manifest.json")).collect();
		if mf.len() != 1 {
			return err("it is not a striso_virtual release (no manifest.json)");
		}
		let top = mf[0].0[..mf[0].0.len() - "manifest.json".len()].to_string();
		let m = FirmwareManifest::parse(&String::from_utf8_lossy(&mf[0].1))?;
		let want: &str = match platform {
			Some(p) => p,
			None => virtual_platform(),
		};
		if m.platform != want {
			return err(format!("it is the build for {}; this computer needs {want}", m.platform));
		}
		if m.api_version != api_version {
			return err(format!(
				"its C API is version {}, this app speaks version {api_version}: use a firmware build for this app",
				m.api_version
			));
		}
		let want_lib = format!("{top}{}", m.library);
		drop(mf);
		let Some((_, bytes)) = files.iter().find(|(n, _)| *n == want_lib) else { return err(format!("the zip has no {}", m.library)) };
		let got: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
		if got != m.sha256 {
			return err(format!("{} does not match its manifest (sha256 {got}, the manifest says {})", m.library, m.sha256));
		}
		dest = dir.join(safe_folder(&m.version)?);
		lib = dest.join(&m.library);
		files
			.into_iter()
			.filter_map(|(name, b)| Some((name.strip_prefix(top.as_str())?.to_string(), b)))
			.filter(|(rel, _)| !rel.is_empty())
			.collect()
	} else {
		if !source.to_string_lossy().ends_with(virtual_lib_name()) {
			return err(format!("pick a release zip or a {}", virtual_lib_name()));
		}
		let src = absolute(source);
		let folder = src.parent().and_then(|p| p.file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "loaded".into());
		dest = dir.join(safe_folder(&folder)?);
		lib = dest.join(virtual_lib_name());
		if absolute(&lib) == src {
			return Ok(src); // (the build installed already, picked again)
		}
		vec![(virtual_lib_name().to_string(), std::fs::read(&src).map_err(io)?)]
	};
	// (safe_folder makes one name of it: what is replaced or deleted is in the firmware folder)
	assert_eq!(dest.parent(), Some(dir.as_path()), "a build's folder is in the firmware folder");
	// unpacked in STAGING, then in the build's place at once (replace_dir): a library loaded from
	// there keeps its own file (macOS and Linux map it; Windows refuses while it is loaded)
	clear_staging(&dir);
	let folder = file_name(&dest);
	let mine = install_folder(&dir.join(STAGING)).map_err(io)?;
	let (tmp, old) = (mine.join(&folder), mine.join(format!("{folder}.old")));
	let r = (|| {
		for (rel, b) in &files {
			let out = tmp.join(rel);
			std::fs::create_dir_all(out.parent().unwrap_or(&tmp))?;
			std::fs::write(&out, b)?;
		}
		replace_dir(&tmp, &dest, &old, &|a, b| std::fs::rename(a, b))
	})();
	if r.is_ok() || !old.exists() {
		// what was unpacked, and the build replaced; what can't go yet is marked done, never put back
		if std::fs::remove_dir_all(&mine).is_err() {
			let _ = std::fs::write(mine.join(DONE), b"");
		}
	}
	r.map_err(io)?;
	if !clear_quarantine(&dest, run) {
		return err(format!("macOS keeps it in quarantine (xattr failed on {})", dest.display()));
	}
	Ok(absolute(&lib))
}
