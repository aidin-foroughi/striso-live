//! Preferences and saved sounds in a JSON file in the app's support folder (the desktop
//! counterpart of the web app's localStorage keys). Writes go to a temp file first.
use std::cell::RefCell;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};

use crate::app_log::app_log;

/// The app's folder for settings, logs and backups.
pub fn app_support_dir() -> PathBuf {
	let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
	if let Some(o) = env("STRISO_LIVE_HOME") {
		return PathBuf::from(o);
	}
	if cfg!(windows) {
		return PathBuf::from(env("APPDATA").or_else(|| env("USERPROFILE")).unwrap_or_else(|| ".".into())).join("Striso Live");
	}
	let home = env("HOME").unwrap_or_else(|| ".".into());
	if cfg!(target_os = "macos") {
		return PathBuf::from(home).join("Library/Application Support/Striso Live");
	}
	PathBuf::from(env("XDG_CONFIG_HOME").unwrap_or_else(|| format!("{home}/.config"))).join("striso-live")
}

pub struct Store {
	/// None: in memory only (tests)
	pub path: Option<PathBuf>,
	data: RefCell<Map<String, Value>>,
}

impl Store {
	pub fn open(path: impl Into<PathBuf>) -> Self {
		let path = path.into();
		let mut data = Map::new();
		if path.exists() {
			match std::fs::read_to_string(&path)
				.map_err(|e| e.to_string())
				.and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()))
			{
				Ok(Value::Object(m)) => data = m,
				Ok(_) => {}
				Err(e) => app_log().err(&format!("settings file unreadable, starting fresh: {e}")),
			}
		}
		Self { path: Some(path), data: RefCell::new(data) }
	}

	pub fn memory() -> Self {
		Self { path: None, data: RefCell::new(Map::new()) }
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
		{
			let mut d = self.data.borrow_mut();
			if value.is_null() {
				d.remove(key);
			} else {
				d.insert(key.to_string(), value);
			}
		}
		self.flush()
	}

	pub fn remove(&self, key: &str) -> bool {
		self.set(key, Value::Null)
	}

	/// The folder the settings file is in (None in memory).
	pub fn dir(&self) -> Option<PathBuf> {
		self.path.as_deref().and_then(Path::parent).map(Path::to_path_buf)
	}

	fn flush(&self) -> bool {
		let Some(p) = &self.path else { return true };
		let r = (|| -> std::io::Result<()> {
			if let Some(d) = p.parent() {
				std::fs::create_dir_all(d)?;
			}
			let mut buf = Vec::new();
			let mut ser = serde_json::Serializer::with_formatter(&mut buf, serde_json::ser::PrettyFormatter::with_indent(b" "));
			self.data.borrow().serialize(&mut ser).map_err(std::io::Error::other)?;
			let tmp = PathBuf::from(format!("{}.tmp", p.display()));
			std::fs::write(&tmp, &buf)?;
			std::fs::rename(&tmp, p)
		})();
		match r {
			Ok(()) => true,
			Err(e) => {
				app_log().err(&format!("could not save settings: {e}"));
				false
			}
		}
	}
}
