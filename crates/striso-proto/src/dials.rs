//! The settings dials set from the console (StcT, striso-control-firmware doc/dials_console.md): the
//! board lists its dials with their ranges (StcT 255), a dial is set to a value it clamps to its own
//! range and steps, and answers with the value it took. The app shows the board's list and values;
//! it keeps no ranges of its own.
//!
//!   StcT <dial:1> <value:float32 LE>  ->  T <name> <value> | T err <dial>
//!   StcT 255                          ->  T dial <n> <name> <min> <max> <step>
//!                                         T dial <n> <name> values <v> <v> ...
//!                                         T end
use std::fmt;

use crate::num_fmt::double_to_string;
use crate::protocol::{RangeError, num, re};

/// The list request's dial number.
pub const DIAL_LIST_ID: i32 = 255;

pub fn dial_set_command(dial: i32, value: f64) -> Result<Vec<u8>, RangeError> {
	if !(0..=255).contains(&dial) {
		return Err(RangeError(format!("bad dial {dial}")));
	}
	let mut c = vec![0x53, 0x74, 0x63, 0x54, dial as u8];
	c.extend_from_slice(&(value as f32).to_le_bytes());
	Ok(c)
}

pub fn dial_list_command() -> Vec<u8> {
	let mut c = vec![0x53, 0x74, 0x63, 0x54, DIAL_LIST_ID as u8];
	c.extend_from_slice(&0f32.to_le_bytes());
	c
}

/// A dial as the board lists it: its number, its StcY name, and its range: `min`..`max` in steps
/// of `step`, or one of `values`.
#[derive(Clone, Debug, PartialEq)]
pub struct DialInfo {
	pub id: i32,
	pub name: String,
	pub min: f64,
	pub max: f64,
	pub step: f64,
	pub values: Option<Vec<f64>>,
}

impl DialInfo {
	/// How many positions a slider of it has (None: continuous).
	pub fn divisions(&self) -> Option<i32> {
		if let Some(v) = &self.values {
			return if v.len() > 1 { Some(v.len() as i32 - 1) } else { None };
		}
		if self.step <= 0.0 {
			return None;
		}
		let n = ((self.max - self.min) / self.step).round();
		if n > 0.0 && n <= 2000.0 { Some(n as i32) } else { None }
	}
}

impl fmt::Display for DialInfo {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let d = double_to_string;
		match &self.values {
			Some(v) => write!(f, "T dial {} {} values {}", self.id, self.name, v.iter().map(|x| d(*x)).collect::<Vec<_>>().join(" ")),
			None => write!(f, "T dial {} {} {} {} {}", self.id, self.name, d(self.min), d(self.max), d(self.step)),
		}
	}
}

re!(DIAL_LINE, r"^T dial (\d+) (\S+) (.+)$");
re!(DIAL_ERR, r"^T err (\d+)$");
re!(DIAL_SET, r"^T (\S+) (-?[\d.]+)$");

pub fn is_dial_line(l: &str) -> bool {
	l.trim().starts_with("T ")
}

/// The StcT 255 reply; None when it is not a whole one.
pub fn parse_dial_list<S: AsRef<str>>(lines: &[S]) -> Option<Vec<DialInfo>> {
	let mut out = Vec::new();
	for raw in lines {
		let l = raw.as_ref().trim();
		if l == "T end" {
			return Some(out);
		}
		let Some(m) = DIAL_LINE.captures(l) else { continue };
		let rest: Vec<&str> = m[3].split(' ').collect();
		let (Some(id), name) = (num::<i32>(&m[1]), m[2].to_string()) else { continue };
		if rest[0] == "values" {
			let v: Vec<f64> = rest[1..].iter().filter_map(|x| x.parse().ok()).collect();
			if v.is_empty() {
				continue;
			}
			out.push(DialInfo { id, name, min: v[0], max: v[v.len() - 1], step: 0.0, values: Some(v) });
		} else if rest.len() == 3 {
			let n: Vec<Option<f64>> = rest.iter().map(|x| x.parse().ok()).collect();
			let (Some(min), Some(max), Some(step)) = (n[0], n[1], n[2]) else { continue };
			out.push(DialInfo { id, name, min, max, step, values: None });
		}
	}
	None
}

/// A set reply: the dial's name and the value it took, or the refused dial.
#[derive(Clone, Debug, PartialEq)]
pub struct DialReply {
	pub name: Option<String>,
	pub value: Option<f64>,
	pub refused: Option<i32>,
}

pub fn parse_dial_reply(line: &str) -> Option<DialReply> {
	let l = line.trim();
	if let Some(e) = DIAL_ERR.captures(l) {
		return Some(DialReply { name: None, value: None, refused: num(&e[1]) });
	}
	let m = DIAL_SET.captures(l)?;
	if &m[1] == "dial" || &m[1] == "end" {
		return None;
	}
	Some(DialReply { name: Some(m[1].to_string()), value: m[2].parse().ok(), refused: None })
}
