//! The board's sound presets on the console (striso-control-firmware doc/presets_console.md): the
//! list (factory then the user's), one preset's text, an upload (a file to install, or the current
//! voice saved under a title), a delete, and one opened as the sound with the firmware's report
//! of what it clamped and skipped. The app keeps no preset data: it sends files and titles and
//! shows what the board reads back.
use regex::Regex;
use std::fmt;
use std::sync::LazyLock;

use serde_json::Value;

use crate::protocol::{RangeError, num};

/// The commands' code letters, in one place.
pub struct PresetCodes;
impl PresetCodes {
	pub const LIST: char = 'J';
	pub const TEXT: char = 'j';
	pub const UPLOAD: char = 'F';
	pub const DELETE: char = 'x';
	pub const OPEN: char = 'O';
}

/// Ids at and above this are factory presets (the voice entries); below, the user's.
pub const FACTORY_PRESET_BASE: i32 = 0x8000;

/// A preset text's limit (bytes).
pub const PRESET_MAX_TEXT: usize = 8192;
/// A title's limit (bytes).
pub const PRESET_MAX_TITLE: usize = 63;
/// A description's limit (bytes).
pub const PRESET_MAX_DESCRIPTION: usize = 255;
/// Kind 2's fields' limit (bytes).
pub const PRESET_MAX_FIELDS: usize = 1024;

fn cmd(code: char, payload: &[u8]) -> Vec<u8> {
	let mut c = vec![0x53, 0x74, 0x63, code as u8];
	c.extend_from_slice(payload);
	c
}

fn u16_id(id: i32) -> Result<[u8; 2], RangeError> {
	if !(1..=0xffff).contains(&id) {
		return Err(RangeError(format!("bad preset id {id}")));
	}
	Ok([(id & 0xff) as u8, (id >> 8) as u8])
}

pub fn preset_list_command() -> Vec<u8> {
	cmd(PresetCodes::LIST, &[])
}
pub fn preset_text_command(id: i32) -> Result<Vec<u8>, RangeError> {
	Ok(cmd(PresetCodes::TEXT, &u16_id(id)?))
}
pub fn preset_delete_command(id: i32) -> Result<Vec<u8>, RangeError> {
	Ok(cmd(PresetCodes::DELETE, &u16_id(id)?))
}
pub fn preset_open_command(id: i32) -> Result<Vec<u8>, RangeError> {
	Ok(cmd(PresetCodes::OPEN, &u16_id(id)?))
}

/// An upload: kind 1 a preset's text (a file to install), kind 2 the current voice saved with a
/// title and a description (the fields as JSON; the board writes the preset). The bytes follow
/// the 5-byte payload.
pub fn preset_upload_command(kind: u8, bytes: &[u8]) -> Vec<u8> {
	let n = bytes.len() as u32;
	let mut c = cmd(PresetCodes::UPLOAD, &[kind]);
	c.extend_from_slice(&n.to_le_bytes());
	c.extend_from_slice(bytes);
	c
}

/// Kind 2's bytes: `{"title": ..., "description": ...}`.
pub fn save_as_bytes(title: &str, description: &str) -> Vec<u8> {
	serde_json::json!({"title": title.trim(), "description": description.trim()}).to_string().into_bytes()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardPreset {
	pub id: i32,
	/// The engine's id, '?' for a user preset that no longer reads.
	pub engine: String,
	/// The firmware version it was saved with (None: a factory preset, or none given).
	pub version: Option<String>,
	pub title: String,
	pub description: Option<String>,
}

impl BoardPreset {
	pub fn factory(&self) -> bool {
		self.id >= FACTORY_PRESET_BASE
	}
	pub fn readable(&self) -> bool {
		self.engine != "?"
	}
}

impl fmt::Display for BoardPreset {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "J {} {} {} {}", self.id, self.engine, self.version.as_deref().unwrap_or("-"), self.title)
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetList {
	pub presets: Vec<BoardPreset>,
	/// False: this firmware has no preset store (factory presets only).
	pub store_on: bool,
}

impl PresetList {
	pub fn user(&self) -> impl Iterator<Item = &BoardPreset> {
		self.presets.iter().filter(|p| !p.factory())
	}
}

static J_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^J (\d+) (\S+) (\S+) (.*)$").expect("a valid regex"));
static J_END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^J end (\d+)$").expect("a valid regex"));

pub fn is_preset_list_line(l: &str) -> bool {
	l.trim().starts_with("J ")
}

/// The StcJ reply; None when it is not a whole one (a line it can't read, a count in `J end` that
/// does not match). The title runs to the first `|`, the description is the rest (factory presets
/// have none).
pub fn parse_preset_list<S: AsRef<str>>(lines: &[S]) -> Option<PresetList> {
	let mut out = Vec::new();
	let mut store_on = true;
	let mut ended = false;
	for raw in lines {
		let l = raw.as_ref().trim_end();
		if let Some(e) = J_END.captures(l) {
			if num::<usize>(&e[1])? != out.len() {
				return None;
			}
			ended = true;
			break;
		}
		if l == "J store off" {
			store_on = false;
			continue;
		}
		let m = J_LINE.captures(l)?;
		let id = num(&m[1])?;
		let rest = &m[4];
		let (title, desc) = match rest.find('|') {
			None => (rest.trim(), None),
			Some(b) => (rest[..b].trim(), Some(rest[b + 1..].trim())),
		};
		out.push(BoardPreset {
			id,
			engine: m[2].to_string(),
			title: title.to_string(),
			version: if &m[3] == "-" { None } else { Some(m[3].to_string()) },
			description: desc.filter(|d| !d.is_empty()).map(str::to_string),
		});
	}
	if ended { Some(PresetList { presets: out, store_on }) } else { None }
}

/// A short reply: `<code> ok <id>` or `<code> err <why>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetReply {
	pub ok: bool,
	pub id: Option<i32>,
	pub why: Option<String>,
}

impl PresetReply {
	pub fn ok(id: i32) -> Self {
		Self { ok: true, id: Some(id), why: None }
	}
	pub fn err(why: &str) -> Self {
		Self { ok: false, id: None, why: Some(why.to_string()) }
	}
}

impl fmt::Display for PresetReply {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		if self.ok {
			write!(f, "ok {}", self.id.map_or("null".into(), |i| i.to_string()))
		} else {
			write!(f, "err {}", self.why.as_deref().unwrap_or("null"))
		}
	}
}

pub fn parse_preset_reply(code: char, line: &str) -> Option<PresetReply> {
	let l = line.trim();
	let head = format!("{code} ");
	let rest = l.strip_prefix(&head)?;
	if let Some(id) = rest.strip_prefix("ok ")
		&& !id.is_empty()
		&& id.bytes().all(|b| b.is_ascii_digit())
	{
		return Some(PresetReply { ok: true, id: num(id), why: None });
	}
	let why = rest.strip_prefix("err ")?;
	if why.is_empty() {
		return None;
	}
	Some(PresetReply::err(why.trim()))
}

/// Stcj's reply: the text as it was stored, or the firmware's reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresetText {
	pub text: Option<String>,
	pub why: Option<String>,
}

static J_ERR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^j err (.+)$").expect("a valid regex"));
static J_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^j (\d+) (\d+)$").expect("a valid regex"));

/// Stcj's reply: the text as it was stored (the lines joined with \n, the final \n when the byte
/// count has it), or the firmware's reason.
pub fn parse_preset_text<S: AsRef<str>>(lines: &[S]) -> Option<PresetText> {
	let mut want: Option<usize> = None;
	let mut body: Vec<String> = Vec::new();
	for raw in lines {
		let l = raw.as_ref().replace('\r', "");
		if want.is_none() {
			if let Some(e) = J_ERR.captures(l.trim()) {
				return Some(PresetText { text: None, why: Some(e[1].trim().to_string()) });
			}
			if let Some(h) = J_HEAD.captures(l.trim()) {
				want = num(&h[2]);
			}
			continue;
		}
		if l == "j end" {
			let mut t = body.join("\n");
			if Some(t.len() + 1) == want {
				t.push('\n');
			} else if Some(t.len()) != want {
				return None;
			}
			return Some(PresetText { text: Some(t), why: None });
		}
		if let Some(e) = J_ERR.captures(l.trim()) {
			return Some(PresetText { text: None, why: Some(e[1].trim().to_string()) });
		}
		body.push(l);
	}
	None
}

/// What StcO did: the voice it plays, and when the preset was not exact for this engine, how many
/// values were clamped, skipped and missing, and which (up to 16 names each).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenReport {
	pub ok: bool,
	pub id: Option<i32>,
	pub voice: Option<i32>,
	pub exact: bool,
	pub clamped: i32,
	pub skipped: i32,
	pub missing: i32,
	pub clamped_names: Vec<String>,
	pub skipped_names: Vec<String>,
	pub why: Option<String>,
}

static O_EXACT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^O ok (\d+) voice (\d+) exact$").expect("a valid regex"));
static O_REPORT: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"^O ok (\d+) voice (\d+) clamped (\d+) skipped (\d+) missing (\d+)$").expect("a valid regex"));
static O_ERR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^O err (.+)$").expect("a valid regex"));

pub fn is_open_line(l: &str) -> bool {
	l.trim().starts_with("O ")
}

/// Whether an open reply is complete with these lines: an error, exact, or a report whose name
/// lines (clamped, skipped) have come.
pub fn open_done<S: AsRef<str>>(lines: &[S]) -> bool {
	let Some(r) = parse_open_report(lines) else { return false };
	if !r.ok || r.exact {
		return true;
	}
	(r.clamped == 0 || !r.clamped_names.is_empty()) && (r.skipped == 0 || !r.skipped_names.is_empty())
}

pub fn parse_open_report<S: AsRef<str>>(lines: &[S]) -> Option<OpenReport> {
	let mut head: Option<OpenReport> = None;
	let mut clamped_names = Vec::new();
	let mut skipped_names = Vec::new();
	let words = |s: &str| s.trim().split(' ').map(str::to_string).collect::<Vec<_>>();
	for raw in lines {
		let l = raw.as_ref().trim();
		if let Some(e) = O_ERR.captures(l) {
			return Some(OpenReport { ok: false, why: Some(e[1].trim().to_string()), ..Default::default() });
		}
		if let Some(e) = O_EXACT.captures(l) {
			return Some(OpenReport { ok: true, id: num(&e[1]), voice: num(&e[2]), exact: true, ..Default::default() });
		}
		if let Some(r) = O_REPORT.captures(l) {
			head = Some(OpenReport {
				ok: true,
				id: num(&r[1]),
				voice: num(&r[2]),
				clamped: num(&r[3]).unwrap_or(0),
				skipped: num(&r[4]).unwrap_or(0),
				missing: num(&r[5]).unwrap_or(0),
				..Default::default()
			});
			continue;
		}
		if let Some(n) = l.strip_prefix("O clamped ") {
			clamped_names = words(n);
		}
		if let Some(n) = l.strip_prefix("O skipped ") {
			skipped_names = words(n);
		}
	}
	let mut h = head?;
	h.clamped_names = clamped_names;
	h.skipped_names = skipped_names;
	Some(h)
}

/// What the app shows of a preset file before it is installed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PresetFileInfo {
	pub title: Option<String>,
	pub engine: Option<String>,
	pub description: Option<String>,
	pub preset: bool,
}

/// What the app shows of a preset file before it is installed: its title, engine, description
/// (JSON for display only; the board checks and stores the text as it is).
pub fn describe_preset_file(text: &str) -> PresetFileInfo {
	let Ok(Value::Object(j)) = serde_json::from_str::<Value>(text) else { return PresetFileInfo::default() };
	let s = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
	PresetFileInfo {
		title: s(j.get("title")),
		engine: j.get("engine").and_then(Value::as_object).and_then(|e| s(e.get("id"))),
		description: s(j.get("description")),
		preset: j.get("format").and_then(Value::as_str) == Some("awva-preset/1"),
	}
}
