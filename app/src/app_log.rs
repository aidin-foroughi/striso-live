//! The console drawer's log, also written to a file: every app error ends up here (never in a
//! native dialog).
use std::cell::RefCell;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use chrono::{DateTime, Local};
use striso_proto::rt::Signal;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
	Info,
	Out,
	Err,
}

#[derive(Clone, Debug)]
pub struct LogLine {
	pub t: DateTime<Local>,
	pub text: String,
	pub kind: LogKind,
}

impl LogLine {
	/// hh:mm:ss
	pub fn stamp(&self) -> String {
		self.t.format("%H:%M:%S").to_string()
	}
}

#[derive(Default)]
struct LogInner {
	lines: Vec<LogLine>,
	sink: Option<File>,
	file_path: Option<PathBuf>,
}

#[derive(Default)]
pub struct AppLog {
	inner: RefCell<LogInner>,
	/// A line was added, or the drawer emptied.
	pub changed: Signal<()>,
}

impl AppLog {
	pub const MAX_LINES: usize = 400;

	/// Opens (and rotates at 1 MB) the log file in `dir`.
	pub fn open_file(&self, dir: &Path) {
		let r = (|| -> std::io::Result<PathBuf> {
			std::fs::create_dir_all(dir)?;
			let f = dir.join("striso-live.log");
			if f.metadata().map(|m| m.len() > 1 << 20).unwrap_or(false) {
				let old = dir.join("striso-live.log.1");
				let _ = std::fs::remove_file(&old);
				std::fs::rename(&f, &old)?;
			}
			let mut sink = OpenOptions::new().create(true).append(true).open(&f)?;
			writeln!(sink, "---- Striso Live started {} ----", Local::now().format("%Y-%m-%dT%H:%M:%S%.6f"))?;
			let mut i = self.inner.borrow_mut();
			i.sink = Some(sink);
			i.file_path = Some(f.clone());
			Ok(f)
		})();
		if let Err(e) = r {
			self.add(&format!("could not open the log file in {}: {e}", dir.display()), LogKind::Err);
		}
	}

	pub fn file_path(&self) -> Option<PathBuf> {
		self.inner.borrow().file_path.clone()
	}

	pub fn add(&self, text: &str, kind: LogKind) {
		let l = LogLine { t: Local::now(), text: text.to_string(), kind };
		{
			let mut i = self.inner.borrow_mut();
			if let Some(s) = i.sink.as_mut() {
				let tag = match kind {
					LogKind::Err => "ERR ",
					LogKind::Out => "OUT ",
					LogKind::Info => "",
				};
				let _ = writeln!(s, "{} {tag}{text}", l.t.format("%Y-%m-%dT%H:%M:%S%.6f"));
			}
			i.lines.push(l);
			let n = i.lines.len();
			if n > Self::MAX_LINES {
				i.lines.drain(0..n - Self::MAX_LINES);
			}
		}
		self.changed.ping();
	}

	/// The lines the drawer shows (the last [`AppLog::MAX_LINES`]).
	pub fn lines(&self) -> Vec<LogLine> {
		self.inner.borrow().lines.clone()
	}

	pub fn len(&self) -> usize {
		self.inner.borrow().lines.len()
	}

	pub fn is_empty(&self) -> bool {
		self.len() == 0
	}

	/// Empties the drawer (the file keeps everything).
	pub fn clear(&self) {
		self.inner.borrow_mut().lines.clear();
		self.changed.ping();
	}

	pub fn info(&self, t: &str) {
		self.add(t, LogKind::Info);
	}

	pub fn err(&self, t: &str) {
		self.add(t, LogKind::Err);
	}

	pub fn close(&self) {
		let mut i = self.inner.borrow_mut();
		if let Some(mut s) = i.sink.take() {
			let _ = s.flush();
		}
	}
}

thread_local! {
	static APP_LOG: Rc<AppLog> = Rc::new(AppLog::default());
}

/// The one log of the app (the UI thread's).
pub fn app_log() -> Rc<AppLog> {
	APP_LOG.with(|l| l.clone())
}
