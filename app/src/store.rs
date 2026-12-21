//! Preferences and saved sounds in a JSON file in the app's support folder. Writes go to a temp
//! file, on the disk before it replaces the file ([`write_atomic`]). A file that can't be read is never written over: it is
//! moved aside (settings.json.bad-<time>) and the app starts fresh, or, when it can't be moved
//! either, nothing is written this run.
use std::cell::RefCell;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::app_log::app_log;

/// The stored names of the choices (the settings file's words).
macro_rules! named {
	($t:ty { $($v:ident = $n:literal),* $(,)? }) => {
		impl $t {
			pub const ALL: &'static [$t] = &[$(<$t>::$v),*];
			pub fn name(self) -> &'static str {
				match self { $(<$t>::$v => $n),* }
			}
			pub fn from_name(n: &str) -> Option<Self> {
				match n { $($n => Some(<$t>::$v),)* _ => None }
			}
		}
	};
}
pub(crate) use named;

/// `bytes` as the file at `path`: written to `<path>.tmp`, synced to the disk, then renamed over
/// it, so the file is the old one or the new one whole, also after a power loss.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
	use std::io::Write as _;
	if let Some(d) = path.parent() {
		std::fs::create_dir_all(d)?;
	}
	let tmp = PathBuf::from(format!("{}.tmp", path.display()));
	{
		let mut f = std::fs::File::create(&tmp)?;
		f.write_all(bytes)?;
		f.sync_all()?;
	}
	std::fs::rename(&tmp, path)
}

pub struct Store {
	/// None: in memory only (tests)
	pub path: Option<PathBuf>,
	data: RefCell<Map<String, Value>>,
	/// The file could not be read and stays as it was: nothing is written this run.
	read_only: bool,
	/// Why the file was not taken, and where it went (None: taken, or there was none).
	pub problem: Option<String>,
}

impl Store {
	pub fn open(path: impl Into<PathBuf>) -> Self {
		let path = path.into();
		let mut s = Self { path: Some(path.clone()), data: RefCell::new(Map::new()), read_only: false, problem: None };
		if !path.exists() {
			return s;
		}
		let read = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| match serde_json::from_str::<Value>(&t) {
			Ok(Value::Object(m)) => Ok(m),
			Ok(_) => Err("not a JSON object".into()),
			Err(e) => Err(e.to_string()),
		});
		match read {
			Ok(m) => *s.data.borrow_mut() = m,
			Err(e) => {
				let aside = PathBuf::from(format!("{}.bad-{}", path.display(), chrono::Local::now().format("%Y%m%d-%H%M%S")));
				s.problem = Some(match std::fs::rename(&path, &aside) {
					Ok(()) => {
						format!("The settings could not be read ({e}): they were moved to {} and the app starts fresh.", aside.display())
					}
					Err(m) => {
						s.read_only = true;
						format!("The settings could not be read ({e}) nor moved aside ({m}): nothing is saved this run.")
					}
				});
				app_log().err(s.problem.as_deref().unwrap_or_default());
			}
		}
		s
	}

	pub fn memory() -> Self {
		Self { path: None, data: RefCell::new(Map::new()), read_only: false, problem: None }
	}

	pub fn raw(&self, key: &str) -> Option<Value> {
		self.data.borrow().get(key).cloned()
	}

	pub fn get_str(&self, key: &str) -> Option<String> {
		self.data.borrow().get(key).and_then(|v| v.as_str()).map(str::to_string)
	}

	pub fn get_bool(&self, key: &str) -> Option<bool> {
		self.data.borrow().get(key).and_then(|v| v.as_bool())
	}

	/// Sets (Value::Null removes) and writes the file; false when it could not be written.
	pub fn set(&self, key: &str, value: impl Into<Value>) -> bool {
		let value = value.into();
		let update = |d: &mut Map<String, Value>| {
			if value.is_null() {
				d.remove(key);
			} else {
				d.insert(key.to_string(), value.clone());
			}
		};
		if let Some(path) = &self.path {
			if self.read_only {
				return false;
			}
			let commit = || -> std::io::Result<()> {
				if let Some(dir) = path.parent() {
					std::fs::create_dir_all(dir)?;
				}
				// The file itself is replaced by rename, so lock a stable sibling.
				let lock =
					std::fs::File::options().read(true).write(true).create(true).truncate(false).open(path.with_added_extension("lock"))?;
				lock.lock()?;
				let mut disk: Map<String, Value> = match std::fs::read(path) {
					Ok(bytes) => serde_json::from_slice(&bytes)?,
					Err(e) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
					Err(e) => return Err(e),
				};
				if disk.get(key) != self.data.borrow().get(key) && disk.get(key) != Some(&value) {
					return Err(std::io::Error::other(format!("another writer changed {key}")));
				}
				update(&mut disk);
				let mut buf = Vec::new();
				let mut ser = serde_json::Serializer::with_formatter(&mut buf, serde_json::ser::PrettyFormatter::with_indent(b" "));
				disk.serialize(&mut ser).map_err(std::io::Error::other)?;
				write_atomic(path, &buf)
			};
			if let Err(e) = commit() {
				app_log().err(&format!("could not save settings: {e}"));
				return false;
			}
		}
		update(&mut self.data.borrow_mut());
		true
	}

	pub fn remove(&self, key: &str) -> bool {
		self.set(key, Value::Null)
	}

	/// The folder the settings file is in (None in memory).
	pub fn dir(&self) -> Option<PathBuf> {
		self.path.as_deref().and_then(Path::parent).map(Path::to_path_buf)
	}
}
