//! Striso Live's folder on this computer (its settings, logs and backups): one definition for the
//! app and for the tools that read what it stored (striso-bench reads its audio settings).
use std::path::PathBuf;

/// The app's folder: $STRISO_LIVE_HOME, else the OS's place for an app's settings.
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

/// The app's settings file (JSON) in [`app_support_dir`].
pub const SETTINGS_FILE: &str = "settings.json";
