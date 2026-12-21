//! Striso USB bulk protocol: command encoding, binary stream framing and text reply parsing.
//! Firmware references (striso-control-firmware):
//!   pconnection.c  PExReceiveByte: "Stc" + command byte; 'Q' takes 6 more bytes
//!   main.c         ThreadSend: header 0x80 | src<<3 | (size-2), id, pack() of the 14 bit values
//!   striso.h       source and control ids
use regex::Regex;
use std::fmt;
use std::sync::LazyLock;

/// A capture as a number; None when it is not one (or does not fit).
pub(crate) fn num<T: std::str::FromStr>(s: &str) -> Option<T> {
	s.parse().ok()
}

/// A board's text: every byte one character (Latin-1).
pub(crate) fn latin1(bytes: &[u8]) -> String {
	bytes.iter().map(|&b| b as char).collect()
}

pub struct Usb;
impl Usb {
	pub const VENDOR_ID: u16 = 0xF055;
	pub const PRODUCT_ID: u16 = 0x57C0;
	pub const IFACE: u8 = 2;
	pub const EP_OUT: u8 = 0x02;
	pub const EP_IN: u8 = 0x82;
	pub const PACKET: usize = 64;
}

/// A stream message's source (striso.h): the header's 4 bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Src {
	/// The keys (Dis: the note buttons).
	Dis = 0,
	Bas = 1,
	/// The control buttons and the pedals (Idc).
	Control = 2,
	/// The motion sensor.
	Accel = 3,
	/// The system's reports (SysId).
	Sys = 4,
	Midi = 5,
}

impl Src {
	pub fn from_bits(b: u8) -> Option<Src> {
		[Src::Dis, Src::Bas, Src::Control, Src::Accel, Src::Sys, Src::Midi].into_iter().find(|s| *s as u8 == b)
	}
}

pub struct Idc;
impl Idc {
	pub const PORTAMENTO: i32 = 0;
	pub const OCT_UP: i32 = 1;
	pub const OCT_DOWN: i32 = 2;
	pub const ALT: i32 = 3;
	pub const PEDAL_EXP: i32 = 11;
	pub const PEDAL1: i32 = 12;
	pub const PEDAL2: i32 = 13;
	pub const PEDAL3: i32 = 14;
}

pub struct SysId;
impl SysId {
	pub const OVERFLOW_BB: i32 = 1;
	pub const OVERFLOW_SYNTH: i32 = 2;
	pub const TOO_SHORT: i32 = 3;
	pub const TOO_LONG: i32 = 4;
	pub const BATTERY: i32 = 5;
	pub const TEMPERATURE: i32 = 6;
}

/// A parameter's kind (the firmware's ParamDesc: awva's ParamKind).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
	/// Any value in [min, max].
	Continuous,
	/// Integers (writes are rounded).
	Integer,
	/// On or off: min or max.
	OnOff,
}

impl Kind {
	/// Its number on the wire (Stcp) and in preset files.
	pub fn code(self) -> i32 {
		match self {
			Kind::Continuous => 0,
			Kind::Integer => 1,
			Kind::OnOff => 2,
		}
	}

	pub fn from_code(code: i32) -> Option<Kind> {
		match code {
			0 => Some(Kind::Continuous),
			1 => Some(Kind::Integer),
			2 => Some(Kind::OnOff),
			_ => None,
		}
	}
}

/// What a parameter belongs to: the voice, the effects, the touch, the keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(i32)]
pub enum Target {
	Voice = 0,
	Fx = 1,
	Touch = 2,
	Keys = 3,
}

impl Target {
	pub const ALL: [Target; 4] = [Target::Voice, Target::Fx, Target::Touch, Target::Keys];

	/// Its number on the wire (StcQ, the lists' headers, Q err) and in preset files.
	pub fn code(self) -> i32 {
		self as i32
	}

	pub fn from_code(code: i32) -> Option<Target> {
		Target::ALL.into_iter().find(|t| t.code() == code)
	}
}

/// Key values are 14 bit signed, full scale 8191.
pub const FULL_SCALE: i32 = 0x1fff;

/// Motion: acceleration 1024 per g (LSM6DSL path in motionsensor.c), gyro 8192 = 500 dps.
pub const ACC_PER_G: i32 = 1024;
pub const GYRO_FULL: i32 = 8192;

/// A command's argument outside what the board takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RangeError(pub String);

impl fmt::Display for RangeError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.0)
	}
}

impl std::error::Error for RangeError {}

// ---------------------------------------------------------------------------------------------
// commands

pub fn command(byte: u8) -> Vec<u8> {
	vec![0x53, 0x74, 0x63, byte]
}

/// "Stc" and an ASCII character.
pub fn command_char(c: char) -> Vec<u8> {
	command(c as u8)
}

pub struct Cmd;
impl Cmd {
	pub fn version() -> Vec<u8> {
		command_char('V')
	}
	pub fn load() -> Vec<u8> {
		command_char('L')
	}
	pub fn voices() -> Vec<u8> {
		command_char('v')
	}
	/// p, f, g, k for the voice, the effects, the touch, the keys.
	pub fn params(target: Target) -> Vec<u8> {
		command(b"pfgk"[target.code() as usize])
	}

	/// The current voice's parameters' words: icon, label, hover (firmware with Stcw; older boards
	/// answer with nothing).
	pub fn words() -> Vec<u8> {
		command_char('w')
	}
	pub fn stream_on() -> Vec<u8> {
		command_char('S')
	}
	pub fn stream_off() -> Vec<u8> {
		command_char('s')
	}

	/// The tuning and every key's pitch.
	pub fn tuning() -> Vec<u8> {
		command_char('N')
	}

	/// USB audio status and counters since the last call (firmware with USB audio).
	pub fn usb_audio() -> Vec<u8> {
		command_char('U')
	}

	/// The board's USB audio ring target in frames (49..256), live, not saved; 0 asks for it.
	pub fn usb_audio_target(frames: i32) -> Result<Vec<u8>, RangeError> {
		if frames != 0 && !(49..=256).contains(&frames) {
			return Err(RangeError(format!("bad USB audio target {frames}")));
		}
		let mut c = command_char('t');
		c.extend(format!("{frames:03}").bytes());
		Ok(c)
	}

	pub fn bootloader() -> Vec<u8> {
		command_char('B')
	}
}

/// "StcW" and n, 16 bit little endian: select voice-list entry n, any entry (the list outgrew
/// 0x80 + n; firmware with W, striso-control-firmware a6eedd2). The reply is `voice <n> <name>` or
/// `no voice <n>`.
pub fn select_voice_command(n: i32) -> Result<Vec<u8>, RangeError> {
	if !(0..=0xffff).contains(&n) {
		return Err(RangeError(format!("bad voice index {n}")));
	}
	Ok(vec![0x53, 0x74, 0x63, 0x57, (n & 0xff) as u8, (n >> 8) as u8])
}

/// "StcA" + key + entry (16 bit LE): put voice entry `entry`'s engine and preset on voice key `key`
/// ([`VOICE_KEY_CLEAR`](crate::voice_keys::VOICE_KEY_CLEAR): none,
/// [`VOICE_KEY_FACTORY`](crate::voice_keys::VOICE_KEY_FACTORY): its factory engine). The board
/// answers `A ok <key> <engine|-> <preset|->` or `A err <why> <key>` (src/synth/voice_keys.hpp).
pub fn voice_key_command(key: i32, entry: i32) -> Result<Vec<u8>, RangeError> {
	if !(0..=127).contains(&key) {
		return Err(RangeError(format!("bad key id {key}")));
	}
	if !(0..=0xffff).contains(&entry) {
		return Err(RangeError(format!("bad voice entry {entry}")));
	}
	Ok(vec![0x53, 0x74, 0x63, 0x41, key as u8, (entry & 0xff) as u8, (entry >> 8) as u8])
}

/// "StcK" + one byte: press a settings key (button id) as if Settings were held on the instrument.
/// The board answers `K ok <id>` or `K err <id>`.
pub fn settings_key_command(id: i32) -> Result<Vec<u8>, RangeError> {
	if !(0..=127).contains(&id) {
		return Err(RangeError(format!("bad key id {id}")));
	}
	Ok(vec![0x53, 0x74, 0x63, 0x4b, id as u8])
}

/// The reply to StcK.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsKeyReply {
	pub ok: bool,
	pub id: i32,
}

static K_REPLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^K (ok|err) (\d+)").expect("a valid regex"));

pub fn parse_settings_key_reply(line: &str) -> Option<SettingsKeyReply> {
	let m = K_REPLY.captures(line)?;
	Some(SettingsKeyReply { ok: &m[1] == "ok", id: num(&m[2])? })
}

/// "StcQ" + target + index + float32 little endian: 10 bytes, always in one transfer.
pub const SET_PARAM_LENGTH: usize = 10;

/// A parameter's index is the board's one byte: a [`Param`]'s, as the board lists it.
pub fn write_set_param(out: &mut [u8], at: usize, target: Target, index: u8, value: f64) {
	out[at..at + 4].copy_from_slice(&[0x53, 0x74, 0x63, 0x51]);
	out[at + 4] = target.code() as u8;
	out[at + 5] = index;
	out[at + 6..at + 10].copy_from_slice(&(value as f32).to_le_bytes());
}

pub fn set_param_command(target: Target, index: u8, value: f64) -> Vec<u8> {
	let mut b = vec![0u8; SET_PARAM_LENGTH];
	write_set_param(&mut b, 0, target, index, value);
	b
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamWrite {
	pub target: Target,
	pub index: u8,
	pub value: f64,
}

impl ParamWrite {
	pub fn new(target: Target, index: u8, value: f64) -> Self {
		Self { target, index, value }
	}
}

/// Several set-parameter commands, none crossing a 64 byte packet: 6 per transfer.
pub const SETS_PER_TRANSFER: usize = Usb::PACKET / SET_PARAM_LENGTH;

pub fn pack_set_params(list: &[ParamWrite]) -> Vec<Vec<u8>> {
	list.chunks(SETS_PER_TRANSFER)
		.map(|chunk| {
			let mut buf = vec![0u8; chunk.len() * SET_PARAM_LENGTH];
			for (j, p) in chunk.iter().enumerate() {
				write_set_param(&mut buf, j * SET_PARAM_LENGTH, p.target, p.index, p.value);
			}
			buf
		})
		.collect()
}

// ---------------------------------------------------------------------------------------------
// float32 <-> 8 hex digits of its bits (the firmware prints %08lx of the bits)

/// Not 8 hex digits, or another text that does not parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatError(pub String);

impl fmt::Display for FormatError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.0)
	}
}

impl std::error::Error for FormatError {}

/// The board's float (8 hex digits of its f32 bits) as the value it means: [`f32_value`].
pub fn hex_to_float(hex: &str) -> Result<f64, FormatError> {
	if hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
		return Err(FormatError(format!("bad float hex '{hex}'")));
	}
	let bits = u32::from_str_radix(hex, 16).map_err(|_| FormatError(format!("bad float hex '{hex}'")))?;
	Ok(f32_value(f32::from_bits(bits)))
}

/// The value an f32 of the board means, as an f64: its shortest decimal (0.328, not the
/// 0.328000009059906 its bits widen to). It is the same f32 again (`as f32`): what goes back to the
/// board is what it said. Every value from the board, and every value the app may send
/// ([`to_float32`]), is this one.
pub fn f32_value(x: f32) -> f64 {
	if !x.is_finite() || x == 0.0 {
		return x as f64;
	}
	x.to_string().parse().unwrap_or(x as f64)
}

pub fn float_to_hex(x: f64) -> String {
	format!("{:08x}", (x as f32).to_bits())
}

/// `x` as the board can hold it (an f32), as [`f32_value`] gives it.
pub fn to_float32(x: f64) -> f64 {
	f32_value(x as f32)
}

// ---------------------------------------------------------------------------------------------
// 14 bit values, as main.c pack(): out[0] = 0x7f & (in >> 7), out[1] = 0x7f & in

pub fn decode14(hi: u8, lo: u8) -> i32 {
	let v = (((hi & 0x7f) as i32) << 7) | (lo & 0x7f) as i32;
	if v & 0x2000 != 0 { v - 0x4000 } else { v }
}

pub fn encode14(v: i32) -> [u8; 2] {
	[((v >> 7) & 0x7f) as u8, (v & 0x7f) as u8]
}

/// A whole stream message as the firmware sends it (the tests use it). At most 7 values.
pub fn encode_message(src: Src, id: i32, values: &[f64]) -> Vec<u8> {
	assert!(values.len() <= 7, "at most 7 values");
	let mut out = vec![0u8; 2 + 2 * values.len()];
	out[0] = 0x80 | ((src as u8) << 3) | values.len() as u8;
	out[1] = (id & 0x7f) as u8;
	for (k, v) in values.iter().enumerate() {
		let e = encode14(v.round() as i32);
		out[2 + 2 * k] = e[0];
		out[3 + 2 * k] = e[1];
	}
	out
}

/// [`encode_message`] of whole numbers.
pub fn encode_message_i(src: Src, id: i32, values: &[i32]) -> Vec<u8> {
	let v: Vec<f64> = values.iter().map(|&x| x as f64).collect();
	encode_message(src, id, &v)
}

// ---------------------------------------------------------------------------------------------
// Stream parser. Binary messages start with a byte >= 0x80 and have a known length; payload bytes
// are < 0x80. Any byte outside a message is text; lines end in "\r\n". The firmware writes a
// binary message in one go from a higher priority thread, so a message can split a text line but
// text never splits a message. A byte >= 0x80 inside a message aborts it and starts the next.

/// A stream message: source, id, the values (a reused array of 7) and how many of them count.
/// (A message of a source this app does not know is framed and counted, not handed on.)
pub type MessageHandler = Box<dyn FnMut(Src, i32, &[i32], usize)>;
pub type LineHandler = Box<dyn FnMut(String)>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParserStats {
	pub messages: u64,
	pub lines: u64,
	/// messages cut off by the next one's first byte
	pub truncated: u64,
	pub text_bytes: u64,
	/// lines longer than [`MAX_LINE`], dropped
	pub long_lines: u64,
}

/// The longest text line taken (a preset text's line may be 8 KB, Stcj); a longer one is dropped
/// whole, never handed on cut.
pub const MAX_LINE: usize = 9000;

pub struct StreamParser {
	pub on_message: MessageHandler,
	pub on_line: LineHandler,
	pub stats: ParserStats,
	need: usize,
	src: Option<Src>,
	count: usize,
	pos: usize,
	raw: [u8; 15],
	values: [i32; 7],
	text: Vec<u8>,
	/// the line now is longer than [`MAX_LINE`]
	long: bool,
}

impl Default for StreamParser {
	fn default() -> Self {
		Self::new(Box::new(|_, _, _, _| {}), Box::new(|_| {}))
	}
}

impl StreamParser {
	pub fn new(on_message: MessageHandler, on_line: LineHandler) -> Self {
		Self {
			on_message,
			on_line,
			stats: ParserStats::default(),
			need: 0,
			src: None,
			count: 0,
			pos: 0,
			raw: [0; 15],
			values: [0; 7],
			text: Vec::new(),
			long: false,
		}
	}

	/// Drops the text line so far (what came before a connection's start). A message under way
	/// goes on: its next bytes are its payload, not text (a byte >= 0x80 resyncs anyway).
	pub fn reset(&mut self) {
		self.text.clear();
		self.long = false;
	}

	pub fn push(&mut self, bytes: &[u8]) {
		for &b in bytes {
			if b & 0x80 != 0 {
				if self.need > 0 {
					self.stats.truncated += 1;
				}
				self.src = Src::from_bits((b >> 3) & 0x0f);
				self.count = (b & 0x07) as usize;
				self.need = 1 + 2 * self.count;
				self.pos = 0;
				continue;
			}
			if self.need > 0 {
				self.raw[self.pos] = b;
				self.pos += 1;
				self.need -= 1;
				if self.need == 0 {
					self.emit();
				}
				continue;
			}
			self.stats.text_bytes += 1;
			if b == 0x0a {
				let line = latin1(&self.text);
				self.text.clear();
				if std::mem::take(&mut self.long) {
					self.stats.long_lines += 1;
					continue;
				}
				self.stats.lines += 1;
				(self.on_line)(line);
			} else if b != 0x0d {
				if self.text.len() < MAX_LINE {
					self.text.push(b);
				} else {
					self.long = true;
				}
			}
		}
	}

	fn emit(&mut self) {
		for c in 0..self.count {
			self.values[c] = decode14(self.raw[1 + 2 * c], self.raw[2 + 2 * c]);
		}
		self.stats.messages += 1;
		if let Some(src) = self.src {
			(self.on_message)(src, self.raw[0] as i32, &self.values, self.count);
		}
	}
}

// ---------------------------------------------------------------------------------------------
// text replies

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceEntry {
	pub index: i32,
	pub name: String,
	pub engine: String,
	pub preset: Option<String>,
	pub current: bool,
}

impl fmt::Display for VoiceEntry {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{} {} {}", if self.current { '*' } else { ' ' }, self.index, self.name)
	}
}

/// A voice's name split at its first ':' (engine:preset).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitVoiceName {
	pub engine: String,
	pub preset: Option<String>,
}

pub fn split_voice_name(name: &str) -> SplitVoiceName {
	match name.split_once(':') {
		None => SplitVoiceName { engine: name.to_string(), preset: None },
		Some((e, p)) => SplitVoiceName { engine: e.to_string(), preset: Some(p.to_string()) },
	}
}

static VOICE_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([ *]) (\d+) (.+?)\s*$").expect("a valid regex"));

/// `"<'*' or ' '> <n> <name>"  (name may contain spaces and "engine:preset")`
pub fn parse_voice_line(line: &str) -> Option<VoiceEntry> {
	let m = VOICE_LINE.captures(line)?;
	let name = m[3].to_string();
	let s = split_voice_name(&name);
	Some(VoiceEntry { index: num(&m[2])?, engine: s.engine, preset: s.preset, current: &m[1] == "*", name })
}

/// The reply to StcW: "voice n name" or "no voice n".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceSelect {
	pub ok: bool,
	pub index: i32,
	pub name: Option<String>,
}

static VOICE_SEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^voice (\d+) (.+?)\s*$").expect("a valid regex"));
static NO_VOICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^no voice (\d+)").expect("a valid regex"));

pub fn parse_voice_select(line: &str) -> Option<VoiceSelect> {
	if let Some(m) = VOICE_SEL.captures(line) {
		return Some(VoiceSelect { ok: true, index: num(&m[1])?, name: Some(m[2].to_string()) });
	}
	let m = NO_VOICE.captures(line)?;
	Some(VoiceSelect { ok: false, index: num(&m[1])?, name: None })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadReading {
	pub blocks: i64,
	pub avg: i64,
	pub peak: i64,
	pub budget: i64,
}

impl LoadReading {
	pub fn new(blocks: i64, avg: i64, peak: i64, budget: i64) -> Self {
		Self { blocks, avg, peak, budget }
	}
	pub fn avg_pct(&self) -> f64 {
		if self.budget > 0 { 100.0 * self.avg as f64 / self.budget as f64 } else { 0.0 }
	}
	pub fn peak_pct(&self) -> f64 {
		if self.budget > 0 { 100.0 * self.peak as f64 / self.budget as f64 } else { 0.0 }
	}
}

static LOAD: LazyLock<Regex> =
	LazyLock::new(|| Regex::new(r"synth blocks (\d+) avg (\d+) peak (\d+) budget (\d+)").expect("a valid regex"));

/// "synth blocks N avg A peak P budget B cycles"
pub fn parse_load(line: &str) -> Option<LoadReading> {
	let m = LOAD.captures(line)?;
	Some(LoadReading::new(num(&m[1])?, num(&m[2])?, num(&m[3])?, num(&m[4])?))
}

/// A list's first line: `params <target> <name> <count>` (StcP..), `words <target> <name> <count>`
/// (Stcw).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamsHeader {
	pub target: Target,
	pub name: String,
	pub count: i32,
}

static PARAMS_HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^params ([0-3]) (.+) (\d+)\s*$").expect("a valid regex"));

/// `"params <target> <name> <count>"  (name may contain spaces, e.g. "modal:wine glass")`
pub fn parse_params_header(line: &str) -> Option<ParamsHeader> {
	let m = PARAMS_HEADER.captures(line)?;
	Some(ParamsHeader { target: Target::from_code(num(&m[1])?)?, name: m[2].to_string(), count: num(&m[3])? })
}

/// One live parameter as the board lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
	/// Its index in its target's list: one byte on the wire.
	pub index: u8,
	pub name: String,
	pub group: String,
	pub min: f64,
	pub max: f64,
	pub kind: Kind,
	pub value: f64,
	pub load_value: f64,
	/// Its words for people, from the board's Stcw (awva's label, hover text and icon: "concept" or
	/// "concept+modifier"); empty when the board has none for it.
	pub label: String,
	pub hover: String,
	pub icon: String,
}

impl Param {
	pub fn new(index: u8, name: &str, group: &str, min: f64, max: f64, value: f64, kind: Kind) -> Self {
		Self {
			index,
			name: name.to_string(),
			group: group.to_string(),
			min,
			max,
			kind,
			value,
			load_value: value,
			label: String::new(),
			hover: String::new(),
			icon: String::new(),
		}
	}
}

/// A parameter's words from Stcw (one line `<index> <icon> <label>|<hover>`; icon "-": none).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamWords {
	pub index: u8,
	pub icon: String,
	pub label: String,
	pub hover: String,
}

impl ParamWords {
	pub fn new(index: u8, icon: &str, label: &str, hover: &str) -> Self {
		Self { index, icon: icon.into(), label: label.into(), hover: hover.into() }
	}
}

/// The words of `words` onto `params`, by index (a list for another voice, or of another length,
/// leaves them as they are).
pub fn apply_words(params: &mut [Param], words: &[ParamWords]) {
	if words.len() != params.len() {
		return;
	}
	for w in words {
		let Some(p) = params.iter_mut().find(|p| p.index == w.index) else { continue };
		p.icon = w.icon.clone();
		p.label = w.label.clone();
		p.hover = w.hover.clone();
	}
}

static WORDS_HEADER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^words ([0-3]) (.+) (\d+)\s*$").expect("a valid regex"));

/// `"words <target> <name> <count>"` (name may contain spaces)
pub fn parse_words_header(line: &str) -> Option<ParamsHeader> {
	let m = WORDS_HEADER.captures(line)?;
	Some(ParamsHeader { target: Target::from_code(num(&m[1])?)?, name: m[2].to_string(), count: num(&m[3])? })
}

static WORDS_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+) (\S+) ([^|\r\n]*)\|(.*?)\s*$").expect("a valid regex"));

/// "index icon label|hover" (icon "-" and empty words: the board has none for it)
pub fn parse_words_line(line: &str) -> Option<ParamWords> {
	let m = WORDS_LINE.captures(line)?;
	let icon = if &m[2] == "-" { "" } else { &m[2] };
	Some(ParamWords::new(num(&m[1])?, icon, m[3].trim(), m[4].trim()))
}

static PARAM_LINE: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"^(\d+) (\S+) (\S+) ([0-9a-fA-F]{8}) ([0-9a-fA-F]{8}) ([0-9a-fA-F]{8}) (\d+)\s*$").expect("a valid regex")
});

/// "i name group minhex maxhex valuehex kind"
pub fn parse_param_line(line: &str) -> Option<Param> {
	let m = PARAM_LINE.captures(line)?;
	Some(Param::new(
		num(&m[1])?,
		&m[2],
		&m[3],
		hex_to_float(&m[4]).ok()?,
		hex_to_float(&m[5]).ok()?,
		hex_to_float(&m[6]).ok()?,
		Kind::from_code(num(&m[7])?)?,
	))
}

/// A refused parameter write: `Q err <target> <index>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QErr {
	pub target: Target,
	pub index: u8,
}

static Q_ERR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^Q err (\d+) (\d+)").expect("a valid regex"));

pub fn parse_q_err(line: &str) -> Option<QErr> {
	let m = Q_ERR.captures(line)?;
	Some(QErr { target: Target::from_code(num(&m[1])?)?, index: num(&m[2])? })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionInfo {
	pub line: String,
	pub fw: String,
	pub extra: Vec<String>,
}

static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\S*_v[\w.\-]+)").expect("a valid regex"));

/// The first line of the V reply: `striso_control_<board>_v2.2.4 <uid> <id>`; None for a line
/// with no `_v<version>` (another command's late reply is never taken for the version).
pub fn parse_version(line: &str) -> Option<VersionInfo> {
	let t = line.trim();
	let m = VERSION.captures(t)?;
	let fw = m[1].strip_prefix("striso_control_").unwrap_or(&m[1]).to_string();
	Some(VersionInfo { line: t.to_string(), fw, extra: Vec::new() })
}

/// Clamp and round a value the way the firmware does before writing it (apply_params).
pub fn conform_value(p: &Param, v: f64) -> f64 {
	conform_to(p.min, p.max, p.kind, v, p.value)
}

pub fn conform_to(min: f64, max: f64, kind: Kind, v: f64, fallback: f64) -> f64 {
	if !v.is_finite() {
		return fallback;
	}
	let mut v = if v < min {
		min
	} else if v > max {
		max
	} else {
		v
	};
	if kind != Kind::Continuous {
		v = (v + if v >= 0.0 { 0.5 } else { -0.5 }).trunc();
	}
	to_float32(v)
}
