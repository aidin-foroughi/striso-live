//! The bench's JSON report (schema "striso-bench/1"), its checks against sane bounds, and a
//! validator the tests and the hardware suite use.
//!
//! {
//!   "schema": "striso-bench/1",
//!   "command": "usb-in" | "out" | "through" | "soak" | "stats" | "targets" | "all",
//!   "started": ISO 8601, "duration_s": number,
//!   "host": {"os": string, "os_version": string, "runtime": string, "audio": string, "sim": bool},
//!   "board": {"console": string, "version": string|null} | null,
//!   "results": {<command>: object, ...},
//!   "checks": [{"name": string, "ok": bool, "value": any, "limit": string}],
//!   "ok": bool,
//!   "notes": [string]
//! }
use serde_json::{Value, json};

pub const SCHEMA_ID: &str = "striso-bench/1";

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
	pub name: String,
	pub ok: bool,
	pub value: Value,
	pub limit: String,
}

impl Check {
	fn new(name: impl Into<String>, ok: bool, value: Value, limit: impl Into<String>) -> Self {
		Self { name: name.into(), ok, value, limit: limit.into() }
	}

	pub fn to_json(&self) -> Value {
		json!({"name": self.name, "ok": self.ok, "value": self.value, "limit": self.limit})
	}
}

/// A value inside a report by its dotted path ("results.usb_in_exclusive.usb_in_ms.median").
pub fn at<'a>(report: &'a Value, path: &str) -> Option<&'a Value> {
	let mut v = report;
	for k in path.split('.') {
		v = match v {
			Value::Object(m) => m.get(k)?,
			Value::Array(l) => l.get(k.parse::<usize>().ok()?)?,
			_ => return None,
		};
	}
	Some(v)
}

/// The time format the report's times are in (local, as Dart's toIso8601String).
pub const TIME_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.6f";

/// The checks the hardware suite asserts (only for what the report has).
pub fn checks_of(results: &Value, sim: bool) -> Vec<Check> {
	let mut out = Vec::new();
	let n = |p: &str| at(results, p).and_then(Value::as_f64);
	let raw = |p: &str| at(results, p).cloned().unwrap_or(Value::Null);
	for k in ["usb_in_exclusive", "usb_in_shared"] {
		// exclusive: the device's own short period; shared: Windows' 10 ms engine buffers on top
		let limit = if k.ends_with("exclusive") { 8.0 } else { 20.0 };
		if let Some(med) = n(&format!("{k}.usb_in_ms.median")) {
			out.push(Check::new(
				format!("{k}: median latency"),
				med < limit,
				raw(&format!("{k}.usb_in_ms.median")),
				format!("< {limit} ms"),
			));
		}
		if let (Some(found), Some(sent)) = (n(&format!("{k}.markers.found")), n(&format!("{k}.markers.sent"))) {
			out.push(Check::new(
				format!("{k}: markers found"),
				sent > 0.0 && found >= sent * 0.9,
				json!(format!("{} of {}", raw(&format!("{k}.markers.found")), raw(&format!("{k}.markers.sent")))),
				">= 90%",
			));
		}
	}
	for k in ["through", "soak"] {
		let u = n(&format!("{k}.board_underruns"));
		let polls = n(&format!("{k}.board_polls")).unwrap_or(0.0);
		if let Some(u) = u
			&& polls > 0.0
		{
			out.push(Check::new(format!("{k}: board underruns"), u == 0.0, raw(&format!("{k}.board_underruns")), "0"));
		}
		if let Some(v) = n(&format!("{k}.silence_violations")) {
			out.push(Check::new(
				format!("{k}: output stayed silent"),
				v == 0.0,
				raw(&format!("{k}.silence_violations")),
				"0 non-zero samples",
			));
		}
	}
	if let Some(Value::Array(cfgs)) = at(results, "out.configs") {
		for c in cfgs.iter().filter_map(Value::as_object) {
			if let Some(raw_v) = c.get("silence_violations").filter(|v| v.is_number())
				&& let Some(v) = raw_v.as_f64()
			{
				let mode = if c.get("exclusive") == Some(&Value::Bool(true)) { "exclusive" } else { "shared" };
				let p = c.get("period_asked").cloned().unwrap_or(Value::Null);
				out.push(Check::new(format!("out {mode} {p}: output stayed silent"), v == 0.0, raw_v.clone(), "0"));
			}
		}
	}
	if at(results, "stats").is_some() && !sim {
		let drv = at(results, "stats.audio_driver").cloned().unwrap_or(Value::Null);
		out.push(Check::new("stats: audio driver", drv == json!("usbaudio2"), drv, "usbaudio2"));
		let midi = at(results, "stats.midi_port").cloned().unwrap_or(Value::Null);
		out.push(Check::new("stats: MIDI port present", !midi.is_null(), midi, "a MIDI input named Striso"));
		let ep = at(results, "stats.audio_input").cloned().unwrap_or(Value::Null);
		out.push(Check::new("stats: audio input present", !ep.is_null(), ep, "the Striso input listed"));
	}
	out
}

fn is_time(s: &str) -> bool {
	chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").is_ok()
		|| chrono::DateTime::parse_from_rfc3339(s).is_ok()
		|| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").is_ok()
}

/// Problems with a report's shape (empty: valid).
pub fn validate_report(r: &Value) -> Vec<String> {
	let mut p = Vec::new();
	let Some(r) = r.as_object() else { return vec!["not an object".into()] };
	let mut need = |k: &str, ok: &dyn Fn(&Value) -> bool, what: &str| match r.get(k) {
		None => p.push(format!("missing \"{k}\"")),
		Some(v) if !ok(v) => p.push(format!("\"{k}\" is not {what}")),
		_ => {}
	};
	need("schema", &|v| v == &json!(SCHEMA_ID), SCHEMA_ID);
	need("command", &|v| v.as_str().is_some_and(|s| !s.is_empty()), "a command");
	need("started", &|v| v.as_str().is_some_and(is_time), "an ISO time");
	need("duration_s", &|v| v.as_f64().is_some_and(|d| d >= 0.0), "a duration");
	need("host", &|v| v.get("os").is_some_and(Value::is_string) && v.get("sim").is_some_and(Value::is_boolean), "a host");
	need("board", &|v| v.is_null() || v.get("console").is_some_and(Value::is_string), "null or a board");
	need("results", &Value::is_object, "an object");
	need(
		"checks",
		&|v| {
			v.as_array().is_some_and(|l| {
				l.iter().all(|c| {
					c.get("name").is_some_and(Value::is_string)
						&& c.get("ok").is_some_and(Value::is_boolean)
						&& c.get("limit").is_some_and(Value::is_string)
				})
			})
		},
		"a list of checks",
	);
	need("ok", &Value::is_boolean, "a bool");
	need("notes", &|v| v.as_array().is_some_and(|l| l.iter().all(Value::is_string)), "a list of strings");
	if let Some(Value::Object(res)) = r.get("results") {
		for (k, v) in res {
			if !v.is_object() {
				p.push(format!("results.{k} is not an object"));
			}
		}
		// every statistic has its numbers
		fn stats(v: &Value, at: &str, p: &mut Vec<String>) {
			match v {
				Value::Object(m) => {
					if m.contains_key("median") {
						for k in ["n", "min", "median", "p95", "max", "mean"] {
							if !m.get(k).is_some_and(Value::is_number) {
								p.push(format!("{at}.{k} is not a number"));
							}
						}
						if let (Some(mn), Some(md), Some(mx)) = (
							m.get("min").and_then(Value::as_f64),
							m.get("median").and_then(Value::as_f64),
							m.get("max").and_then(Value::as_f64),
						) && !(mn <= md && md <= mx)
						{
							p.push(format!("{at}: min <= median <= max fails"));
						}
					}
					for (k, e) in m {
						stats(e, &format!("{at}.{k}"), p);
					}
				}
				Value::Array(l) => {
					for (i, e) in l.iter().enumerate() {
						stats(e, &format!("{at}.{i}"), p);
					}
				}
				_ => {}
			}
		}
		stats(&Value::Object(res.clone()), "results", &mut p);
	}
	p
}
