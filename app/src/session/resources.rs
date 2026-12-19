//! What runs right now, by name: the console, the stream, the pollers, the audio engine's devices,
//! the virtual board, MIDI inputs. Everything that holds a device or a timer registers here while it
//! runs, so the status can say what is really open and a test can check that Disconnect left
//! nothing behind.
use std::cell::RefCell;
use std::fmt;

use serde_json::Map;
use striso_proto::rt::Signal;

#[derive(Default)]
pub struct Resources {
	on: RefCell<Vec<(String, String)>>,
	/// What runs changed.
	pub changed: Signal<()>,
}

impl Resources {
	pub fn new() -> Self {
		Self::default()
	}

	/// `name` runs (`what` says how, for the log and the status tooltip).
	pub fn up(&self, name: &str, what: &str) {
		{
			let mut on = self.on.borrow_mut();
			match on.iter_mut().find(|(n, _)| n == name) {
				Some((_, w)) if w == what => return,
				Some((_, w)) => *w = what.to_string(),
				None => on.push((name.to_string(), what.to_string())),
			}
		}
		self.changed.ping();
	}

	pub fn down(&self, name: &str) {
		let removed = {
			let mut on = self.on.borrow_mut();
			let n = on.len();
			on.retain(|(k, _)| k != name);
			on.len() != n
		};
		if removed {
			self.changed.ping();
		}
	}

	pub fn set(&self, name: &str, on: bool, what: &str) {
		if on { self.up(name, what) } else { self.down(name) }
	}

	pub fn has(&self, name: &str) -> bool {
		self.on.borrow().iter().any(|(n, _)| n == name)
	}

	pub fn what(&self, name: &str) -> Option<String> {
		self.on.borrow().iter().find(|(n, _)| n == name).map(|(_, w)| w.clone())
	}

	/// What runs, in the order it started: name and how.
	pub fn active(&self) -> Vec<(String, String)> {
		self.on.borrow().clone()
	}

	pub fn active_map(&self) -> Map<String, serde_json::Value> {
		self.on.borrow().iter().map(|(k, v)| (k.clone(), v.clone().into())).collect()
	}

	pub fn is_empty(&self) -> bool {
		self.on.borrow().is_empty()
	}
}

impl fmt::Display for Resources {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let on = self.on.borrow();
		if on.is_empty() {
			return f.write_str("nothing running");
		}
		let parts: Vec<String> = on.iter().map(|(k, v)| if v.is_empty() { k.clone() } else { format!("{k} ({v})") }).collect();
		f.write_str(&parts.join(", "))
	}
}

/// The names used.
pub struct Res;

impl Res {
	pub const CONSOLE: &'static str = "console";
	pub const STREAM: &'static str = "stream";
	pub const PRESENCE: &'static str = "presence poll";
	pub const RECONNECT: &'static str = "reconnect timer";
	pub const STATE_POLL: &'static str = "state poll";
	pub const LOAD_POLL: &'static str = "load poll";
	pub const USB_AUDIO_POLL: &'static str = "USB audio poll";
	pub const TUNING_POLL: &'static str = "tuning poll";
	pub const AUDIO_INPUT: &'static str = "audio input";
	pub const AUDIO_OUTPUT: &'static str = "audio output";
	pub const AUDIO_ENGINE: &'static str = "audio engine";
	pub const VIRTUAL_BOARD: &'static str = "virtual board";
	pub const MIDI: &'static str = "MIDI inputs";
}
