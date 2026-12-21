//! The board's engine-module slots (the firmware's doc/engines.md, "Engine modules"; research/
//! board_engine_modules.md): an awva engine package (.awvapkg, research/package_format.md) is put
//! into a slot over the console, the firmware checks it, keeps it in flash (Virtual: its module
//! store file) and lists its voices after the built-in engines from the next start. The app sends
//! the package's bytes and shows what the firmware says; it reads nothing of a package itself.
//!
//!   Stci 's' <length u32 LE> <bytes>   m begin ok <tag> <free> (or m err <reason>), then
//!                                      m <bytes> <crc32> every 4 KB; at its end, every check
//!                                      passed, m write <slot> (only now is the slot erased and
//!                                      written: a package refused before it left every slot as
//!                                      it was), then m ok <slot> <id> <version> <abi>; or at the
//!                                      first problem m err <reason> (bytes that stop for the
//!                                      console's gap: m err timeout); a refused upload's bytes are
//!                                      taken and dropped, none read as a command
//!   Stco                               slot limits hot <bytes> stream <bytes> bulk <bytes>
//!                                        stack <bytes> voices <n> abi <n> image <bytes>
//!                                      slot <k> empty | partial
//!                                      slot <k> <id> <version> <abi> <bytes> ok | disabled: <reason>
//!                                      slot end
//!   Stcz <digit>                       m erased <k>, or m err <reason>
use std::fmt;

use crate::protocol::{RangeError, num, re};

pub struct ModuleCodes;
impl ModuleCodes {
	pub const INSTALL: char = 'i';
	pub const SLOTS: char = 'o';
	pub const ERASE: char = 'z';
}

fn cmd(code: char, payload: &[u8]) -> Vec<u8> {
	let mut c = vec![0x53, 0x74, 0x63, code as u8];
	c.extend_from_slice(payload);
	c
}

/// Stci into a slot, the package's bytes after it, in one go (the console's upload stream).
pub fn module_install_command(package: &[u8]) -> Vec<u8> {
	let mut c = module_install_head(package.len());
	c.extend_from_slice(package);
	c
}

/// The install command without the package (Stcm, 's', its length): the package follows it.
pub fn module_install_head(len: usize) -> Vec<u8> {
	let mut c = cmd(ModuleCodes::INSTALL, &[0x73]);
	c.extend_from_slice(&(len as u32).to_le_bytes());
	c
}

pub fn module_slots_command() -> Vec<u8> {
	cmd(ModuleCodes::SLOTS, &[])
}

/// Stcz with the slot as two digits (Stcz07): the firmware's slots are 0..14.
pub fn module_erase_command(slot: i32) -> Result<Vec<u8>, RangeError> {
	if !(0..=99).contains(&slot) {
		return Err(RangeError(format!("bad slot {slot}")));
	}
	Ok(cmd(ModuleCodes::ERASE, &[0x30 + (slot / 10) as u8, 0x30 + (slot % 10) as u8]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SlotState {
	Empty,
	Partial,
	Ok,
	Disabled,
}

impl SlotState {
	pub fn name(self) -> &'static str {
		match self {
			SlotState::Empty => "empty",
			SlotState::Partial => "partial",
			SlotState::Ok => "ok",
			SlotState::Disabled => "disabled",
		}
	}
}

/// One slot as Stco lists it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ModuleSlot {
	pub slot: i32,
	pub state: SlotState,
	/// The engine's id, version, engine ABI and image size (None for an empty or partial slot, or
	/// one whose header does not read).
	pub id: Option<String>,
	pub version: Option<String>,
	pub abi: Option<i32>,
	pub bytes: Option<i64>,
	/// Why a disabled one may not run, in the firmware's words.
	pub reason: Option<String>,
}

impl ModuleSlot {
	/// A slot with nothing but its state (empty, partial).
	pub fn new(slot: i32, state: SlotState) -> Self {
		Self { slot, state, id: None, version: None, abi: None, bytes: None, reason: None }
	}

	pub fn holds_engine(&self) -> bool {
		self.id.is_some()
	}
}

impl fmt::Display for ModuleSlot {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let s = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
		match self.state {
			SlotState::Empty | SlotState::Partial => write!(f, "slot {} {}", self.slot, self.state.name()),
			SlotState::Ok => write!(
				f,
				"slot {} {} {} {} {} ok",
				self.slot,
				s(&self.id),
				s(&self.version),
				self.abi.map_or("-".into(), |a| a.to_string()),
				self.bytes.map_or("-".into(), |b| b.to_string())
			),
			SlotState::Disabled => write!(
				f,
				"slot {} {} {} {} {} disabled: {}",
				self.slot,
				s(&self.id),
				s(&self.version),
				self.abi.map_or("-".into(), |a| a.to_string()),
				self.bytes.map_or("-".into(), |b| b.to_string()),
				self.reason.clone().unwrap_or_default()
			),
		}
	}
}

pub fn is_module_slot_line(line: &str) -> bool {
	line.trim().starts_with("slot ")
}

/// What an engine may take on this board, as Stco's first line says it (the firmware's
/// module_limits: module_host.hpp's arenas, the stack an engine's call may take, the voices it must
/// play, the engine ABI, the largest image a slot holds). A packager and the installer check a
/// package against these; the board checks it again at its install.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SlotLimits {
	/// The arenas, in bytes: hot (DTCM), stream and bulk.
	pub hot: u32,
	pub stream: u32,
	pub bulk: u32,
	/// The stack an engine's call may take, in bytes.
	pub stack: u32,
	/// The voices the board plays (an engine must play at least as many).
	pub voices: u32,
	/// The engine component ABI the board runs.
	pub abi: u32,
	/// The largest image a slot holds, in bytes.
	pub image: u32,
}

/// The slots as Stco lists them: the limits, then every slot.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ModuleSlots {
	pub limits: SlotLimits,
	pub slots: Vec<ModuleSlot>,
}

re!(LIMITS_RE, r"^slot limits hot (\d+) stream (\d+) bulk (\d+) stack (\d+) voices (\d+) abi (\d+) image (\d+)$");

/// Stco's first line; None when it is not one.
pub fn parse_slot_limits(line: &str) -> Option<SlotLimits> {
	let m = LIMITS_RE.captures(line.trim())?;
	let n = |i: usize| m[i].parse::<u32>().ok();
	Some(SlotLimits { hot: n(1)?, stream: n(2)?, bulk: n(3)?, stack: n(4)?, voices: n(5)?, abi: n(6)?, image: n(7)? })
}

re!(SLOT_RE, r"^slot (\d+) (\S+) (\S+) (\S+) (\S+) (ok|disabled: (.*))$");
re!(SLOT_SHORT, r"^slot (\d+) (empty|partial)$");

/// One Stco line; None when it is not one (or is `slot end`).
pub fn parse_module_slot(line: &str) -> Option<ModuleSlot> {
	let t = line.trim();
	if let Some(s) = SLOT_SHORT.captures(t) {
		return Some(ModuleSlot::new(num(&s[1])?, if &s[2] == "empty" { SlotState::Empty } else { SlotState::Partial }));
	}
	let m = SLOT_RE.captures(t)?;
	let word = |s: &str| if s == "-" { None } else { Some(s.to_string()) };
	let ok = &m[6] == "ok";
	Some(ModuleSlot {
		slot: num(&m[1])?,
		state: if ok { SlotState::Ok } else { SlotState::Disabled },
		id: word(&m[2]),
		version: word(&m[3]),
		abi: m[4].parse().ok(),
		bytes: m[5].parse().ok(),
		reason: if ok { None } else { Some(m.get(7).map_or("", |r| r.as_str()).trim().to_string()) },
	})
}

/// The limits and the slots, from Stco's lines as the firmware writes them: the limits first, the
/// slots, `slot end`; None when one of them is not there (a firmware that has no slots does not
/// answer).
pub fn parse_module_slots<S: AsRef<str>>(lines: &[S]) -> Option<ModuleSlots> {
	let limits = parse_slot_limits(lines.first()?.as_ref())?;
	if !lines.iter().any(|l| l.as_ref().trim() == "slot end") {
		return None;
	}
	Some(ModuleSlots { limits, slots: lines[1..].iter().filter_map(|l| parse_module_slot(l.as_ref())).collect() })
}

/// A line of an install (Stci) or an erase (Stcz): what the firmware said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleLine {
	/// The upload is taken: the image tag the board runs (its architecture) and its free slots.
	Begin(ModuleBegin),
	/// So many bytes arrived, and their crc32 (zlib's).
	Progress(ModuleProgress),
	/// Every byte came and was checked: the slot is erased and written now.
	Write(ModuleWrite),
	/// Installed: the slot and the engine in it.
	Done(ModuleDone),
	Erased(ModuleErased),
	/// Refused, with the firmware's reason.
	Error(ModuleError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleBegin {
	pub tag: String,
	pub free: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleProgress {
	pub bytes: i64,
	pub crc: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleDone {
	pub slot: i32,
	pub id: String,
	pub version: String,
	pub abi: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleWrite {
	pub slot: i32,
}

/// Where an install is: the bytes the board has of the package's, then its slot being written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallStep {
	Received { bytes: usize, total: usize },
	Writing { slot: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleErased {
	pub slot: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleError {
	pub reason: String,
}

re!(M_BEGIN, r"^begin ok (\S+) (\d+)$");
re!(M_OK, r"^ok (\d+) (\S+) (\S+) (\d+)$");
re!(M_ERASED, r"^erased (\d+)$");
re!(M_WRITE, r"^write (\d+)$");
re!(M_PROGRESS, r"^(\d+) ([0-9a-fA-F]{1,8})$");

/// An `m ...` line of an install or an erase; None when it is not one.
pub fn parse_module_line(line: &str) -> Option<ModuleLine> {
	let t = line.trim();
	let w = t.strip_prefix("m ")?;
	if let Some(r) = w.strip_prefix("err ") {
		return Some(ModuleLine::Error(ModuleError { reason: r.trim().to_string() }));
	}
	if w == "err" {
		return Some(ModuleLine::Error(ModuleError { reason: String::new() }));
	}
	if let Some(m) = M_BEGIN.captures(w) {
		return Some(ModuleLine::Begin(ModuleBegin { tag: m[1].to_string(), free: num(&m[2])? }));
	}
	if let Some(m) = M_OK.captures(w) {
		return Some(ModuleLine::Done(ModuleDone { slot: num(&m[1])?, id: m[2].to_string(), version: m[3].to_string(), abi: num(&m[4])? }));
	}
	if let Some(m) = M_ERASED.captures(w) {
		return Some(ModuleLine::Erased(ModuleErased { slot: num(&m[1])? }));
	}
	if let Some(m) = M_WRITE.captures(w) {
		return Some(ModuleLine::Write(ModuleWrite { slot: num(&m[1])? }));
	}
	let m = M_PROGRESS.captures(w)?;
	Some(ModuleLine::Progress(ModuleProgress { bytes: num(&m[1])?, crc: u32::from_str_radix(&m[2], 16).ok()? }))
}

/// zlib's crc32 of `bytes[start..end]`, continuing `crc` (crc32(crc32(0, a), b) = crc32(0, a b)), to
/// check the firmware's progress lines against what was sent.
pub fn crc32(bytes: &[u8], crc: u32, start: usize, end: Option<usize>) -> u32 {
	let end = end.unwrap_or(bytes.len()).min(bytes.len());
	let mut h = crc32fast::Hasher::new_with_initial(crc);
	if start < end {
		h.update(&bytes[start..end]);
	}
	h.finalize()
}

/// An install the board did: the slot it went into, and the image tag the board took (its begin
/// line's).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleInstalled {
	pub done: ModuleDone,
	pub tag: Option<String>,
}
