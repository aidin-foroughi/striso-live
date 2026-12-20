//! Save to Striso: the config the firmware built (Stcc: its user page with the live touch settings,
//! key factors and voice keys) copied to the board's UF2 bootloader drive as NEWCFG.UF2. The app
//! builds no config: it has asked the board for Stcc, put it into the bootloader (console command
//! B) and let go of it.
//!
//! Safety: only a drive whose INFO_UF2.TXT mentions the Striso is used, and only when there is
//! exactly one; the current CONFIG.UF2 is backed up first; every block written must be a Striso
//! config block inside the config area (0x08020000-0x08040000).
use std::fmt;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::protocol::{latin1, re};
use crate::rt::Rt;

pub const CONFIG_START: u32 = 0x08020000;
pub const CONFIG_END: u32 = 0x08040000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
	pub message: String,
}

impl ConfigError {
	pub fn new(message: impl Into<String>) -> Self {
		Self { message: message.into() }
	}
}

impl fmt::Display for ConfigError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.message)
	}
}

impl std::error::Error for ConfigError {}

re!(C_HEAD, r"^c uf2 (\d+)$");

/// The bytes of a Stcc reply (`c uf2 <bytes>`, hex lines, `c end`); a ConfigError with the
/// board's reason ("c err ...") or for a reply that is not whole.
pub fn parse_config_reply<S: AsRef<str>>(lines: &[S]) -> Result<Vec<u8>, ConfigError> {
	if let Some(err) = lines.iter().map(AsRef::as_ref).find(|l| l.starts_with("c err")) {
		return Err(ConfigError::new(format!("the board did not build its config: {}", err[5..].trim())));
	}
	let not_whole = || ConfigError::new("the board\u{2019}s config did not arrive whole");
	let head = lines.first().and_then(|l| C_HEAD.captures(l.as_ref())).ok_or_else(not_whole)?;
	let size: usize = head[1].parse().map_err(|_| not_whole())?;
	if lines.last().map(AsRef::as_ref) != Some("c end") || lines.len() < 2 {
		return Err(not_whole());
	}
	let mut out = Vec::new();
	for l in &lines[1..lines.len() - 1] {
		let l = l.as_ref();
		if l.len() % 2 == 1 || !l.bytes().all(|b| b.is_ascii_hexdigit()) {
			return Err(ConfigError::new("the board\u{2019}s config has a line that is not hex"));
		}
		for i in (0..l.len()).step_by(2) {
			out.push(u8::from_str_radix(&l[i..i + 2], 16).map_err(|_| not_whole())?);
		}
	}
	if out.len() != size {
		return Err(not_whole());
	}
	check_config_uf2(&out)?;
	Ok(out)
}

const MAGIC0: u32 = 0x0A324655;
const MAGIC1: u32 = 0x9E5D5157;
const MAGIC_END: u32 = 0x0AB16F30;
const FAMILY: u32 = 0xA21E1295;

fn u32_at(d: &[u8], o: usize) -> u32 {
	u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

/// Every block of a UF2 written to the drive must be a Striso config block inside the config area.
pub fn check_config_uf2(data: &[u8]) -> Result<(), ConfigError> {
	if data.is_empty() || !data.len().is_multiple_of(512) {
		return Err(ConfigError::new("REFUSED: not a UF2 file"));
	}
	for o in (0..data.len()).step_by(512) {
		let (m0, m1, fam) = (u32_at(data, o), u32_at(data, o + 4), u32_at(data, o + 28));
		let (addr, size) = (u32_at(data, o + 12), u32_at(data, o + 16));
		if m0 != MAGIC0 || m1 != MAGIC1 || fam != FAMILY || u32_at(data, o + 508) != MAGIC_END {
			return Err(ConfigError::new(format!("REFUSED: block {} is not a Striso UF2 block", o / 512)));
		}
		if !(CONFIG_START <= addr && (addr as u64 + size as u64) <= CONFIG_END as u64) {
			return Err(ConfigError::new(format!("REFUSED: block {} writes 0x{addr:x}, outside the config area", o / 512)));
		}
	}
	Ok(())
}

/// Roots where an update drive can appear.
pub fn candidate_roots() -> Vec<String> {
	if cfg!(windows) {
		return "CDEFGHIJKLMNOPQRSTUVWXYZ".chars().map(|l| format!("{l}:\\")).collect();
	}
	let mut roots = Vec::new();
	let mut list = |dir: &str| {
		if let Ok(rd) = std::fs::read_dir(dir) {
			for e in rd.flatten() {
				if e.path().is_dir() {
					roots.push(e.path().to_string_lossy().into_owned());
				}
			}
		}
	};
	if cfg!(target_os = "macos") {
		list("/Volumes");
	} else {
		let user = std::env::var("USER").unwrap_or_default();
		list(&format!("/media/{user}"));
		list(&format!("/run/media/{user}"));
		list("/media");
	}
	roots
}

pub fn is_striso_drive(root: &str) -> bool {
	std::fs::read(Path::new(root).join("INFO_UF2.TXT")).is_ok_and(|b| latin1(&b).contains("Striso"))
}

/// The Striso update drives among `roots` (None: [`candidate_roots`]). It reads every root's
/// INFO_UF2.TXT: blocking (a hung network drive blocks it for seconds), so the app runs it away
/// from its thread ([`save_touch`]).
pub fn find_striso_drives(roots: Option<&[String]>) -> Vec<String> {
	let all = match roots {
		Some(r) => r.to_vec(),
		None => candidate_roots(),
	};
	all.into_iter().filter(|r| is_striso_drive(r)).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveResult {
	pub ok: bool,
	pub message: String,
	pub backup_path: Option<String>,
}

/// The local time as `yyyy-mm-dd_HHMMSS` (UTC where the OS gives no zone here: the name only has
/// to sort and differ).
fn stamp(t: SystemTime) -> String {
	let c = crate::civil::Civil::from_system_time(t);
	format!("{:04}-{:02}-{:02}_{:02}{:02}{:02}", c.year, c.month, c.day, c.hour, c.minute, c.second)
}

/// Writes NEWCFG.UF2 to the update drive and waits until the drive has every block (`sync_all`): the
/// bootloader reads blocks as they reach the drive, and on macOS and Linux they would reach it only
/// at the page cache's write-back. The bootloader restarts the board once it has the last block,
/// which can take the drive away under the sync: a failed sync with the drive gone is the board
/// having taken the file (the restart is waited for next, and the values are read back after it).
fn write_to_drive(root: &str, config: &[u8]) -> std::io::Result<()> {
	let mut f = std::fs::File::create(Path::new(root).join("NEWCFG.UF2"))?;
	f.write_all(config)?;
	match f.sync_all() {
		Err(e) if is_striso_drive(root) => Err(e),
		_ => Ok(()),
	}
}

/// A step of the save, for the user.
pub type SaveProgress = Box<dyn Fn(&str)>;

/// [`save_touch`]'s options, with their defaults.
pub struct SaveTouchOptions {
	pub backup_dir: String,
	pub progress: Option<SaveProgress>,
	/// None, "ok" or "fail": no drive is touched.
	pub fake: Option<String>,
	pub roots: Option<Box<dyn Fn() -> Vec<String>>>,
	pub drive_timeout: Duration,
	pub reboot_timeout: Duration,
}

impl SaveTouchOptions {
	pub fn new(backup_dir: impl Into<String>) -> Self {
		Self {
			backup_dir: backup_dir.into(),
			progress: None,
			fake: None,
			roots: None,
			drive_timeout: Duration::from_secs(30),
			reboot_timeout: Duration::from_secs(60),
		}
	}
}

/// Writes `config` (the board's Stcc) to the one Striso update drive, after a backup of its
/// CONFIG.UF2. `fake`: every step but the drive (its CONFIG.UF2 is then `config` itself). Every
/// step that touches a drive or a file runs away from the runtime's thread ([`Rt::blocking`]).
pub async fn save_touch(rt: &Rt, config: &[u8], o: SaveTouchOptions) -> SaveResult {
	let mut backup_path: Option<String> = None;
	match save_steps(rt, config, &o, &mut backup_path).await {
		Ok(r) => r,
		Err(e) => SaveResult { ok: false, message: e.message, backup_path },
	}
}

async fn save_steps(rt: &Rt, config: &[u8], o: &SaveTouchOptions, backup_path: &mut Option<String>) -> Result<SaveResult, ConfigError> {
	let say = |t: &str| {
		if let Some(p) = &o.progress {
			p(t);
		}
	};
	let io = |e: std::io::Error| ConfigError::new(e.to_string());
	let drives = || {
		let roots = o.roots.as_ref().map(|f| f());
		rt.blocking(move || find_striso_drives(roots.as_deref()))
	};
	check_config_uf2(config)?;
	say("Waiting for the Striso\u{2019}s update drive\u{2026}");
	let mut root: Option<String> = None;
	let current: Vec<u8>;
	if o.fake.is_some() {
		rt.sleep(Duration::from_millis(600)).await;
		current = config.to_vec();
	} else {
		let t0 = rt.now();
		let mut found = drives().await;
		while found.is_empty() {
			if rt.now() - t0 > o.drive_timeout {
				return Err(ConfigError::new("timed out waiting for the Striso update drive"));
			}
			rt.sleep(Duration::from_millis(500)).await;
			found = drives().await;
		}
		if found.len() > 1 {
			return Err(ConfigError::new(format!("more than one Striso update drive ({}): unplug the others", found.join(", "))));
		}
		let r = found.remove(0);
		let at = Path::new(&r).join("CONFIG.UF2");
		current = rt.blocking(move || std::fs::read(at)).await.map_err(io)?;
		root = Some(r);
	}
	say("Backing up the current settings\u{2026}");
	let bp: PathBuf = Path::new(&o.backup_dir).join(format!("config_{}.uf2", stamp(SystemTime::now())));
	*backup_path = Some(bp.to_string_lossy().into_owned());
	let (dir, b) = (o.backup_dir.clone(), bp.clone());
	rt.blocking(move || {
		std::fs::create_dir_all(dir)?;
		let mut f = std::fs::File::create(b)?;
		f.write_all(&current)?;
		f.sync_all()
	})
	.await
	.map_err(io)?;
	say("Writing the new settings\u{2026}");
	if let Some(fake) = &o.fake {
		rt.sleep(Duration::from_millis(600)).await;
		if fake == "fail" {
			return Err(ConfigError::new("fake save failure (--fake-save=fail)"));
		}
	} else {
		let (r, config) = (root.clone().unwrap_or_default(), config.to_vec());
		rt.blocking(move || {
			if !is_striso_drive(&r) {
				return Err(ConfigError::new("the update drive changed: nothing written"));
			}
			write_to_drive(&r, &config).map_err(io)
		})
		.await?;
	}
	say("Waiting for the Striso to restart\u{2026}");
	if let Some(r) = &root {
		let t0 = rt.now();
		let info = Path::new(r).join("INFO_UF2.TXT");
		let still_there = || {
			let i = info.clone();
			rt.blocking(move || i.exists())
		};
		while still_there().await {
			if rt.now() - t0 > o.reboot_timeout {
				return Err(ConfigError::new("timed out waiting for the Striso to restart"));
			}
			rt.sleep(Duration::from_millis(500)).await;
		}
	}
	let name = bp.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
	Ok(SaveResult {
		ok: true,
		message: format!("config: {} blocks written (the previous config backed up to {name})", config.len() / 512),
		backup_path: backup_path.clone(),
	})
}
