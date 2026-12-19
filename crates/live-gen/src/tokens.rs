// The design tokens (design/tokens.json) as the app's Rust (app/src/tokens.rs).
use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Map, Value};

pub type Tokens = Map<String, Value>;

pub fn read(path: &Path) -> Tokens {
	let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
	match serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display())) {
		Value::Object(m) => m,
		_ => panic!("{}: not an object", path.display()),
	}
}

/// "#RRGGBB" or "#AARRGGBB" as 0xAARRGGBB
fn argb(v: &Value) -> String {
	let hex = v.as_str().expect("tokens: a colour");
	let h = hex[1..].to_uppercase();
	if h.len() == 6 { format!("0xFF{h}") } else { format!("0x{h}") }
}

fn obj<'a>(v: &'a Value, what: &str) -> &'a Map<String, Value> {
	v.as_object().unwrap_or_else(|| panic!("tokens: {what} is not an object"))
}

fn num(v: &Value) -> f64 {
	v.as_f64().expect("tokens: a number")
}

/// a Rust f32 literal
fn rf(v: f64) -> String {
	format!("{:?}", v as f32)
}

/// bg0 -> bg0, accentInk -> accent_ink
fn snake(k: &str) -> String {
	let mut s = String::new();
	for c in k.chars() {
		if c.is_ascii_uppercase() {
			s.push('_');
			s.push(c.to_ascii_lowercase());
		} else {
			s.push(c);
		}
	}
	s
}

/// radiusSmall -> RADIUS_SMALL
fn screaming(k: &str) -> String {
	snake(k).to_uppercase()
}

pub fn rust(t: &Tokens) -> String {
	let mut b = String::new();
	b += "// GENERATED from design/tokens.json by crates/live-gen: do not edit.\n";
	b += "use crate::theme::TypeToken;\n\n";
	b += "// colours, 0xAARRGGBB\n";
	for (k, v) in obj(&t["colors"], "colors") {
		writeln!(b, "pub const {}: u32 = {};", screaming(k), argb(v)).unwrap();
	}
	b += "\n/// the engines' colours (near-equal lightness), by engine\n";
	b += "pub const ENGINES: &[(&str, u32)] = &[\n";
	for (k, v) in obj(&t["engines"], "engines") {
		writeln!(b, "    ({k:?}, {}),", argb(v)).unwrap();
	}
	b += "];\n\n// the board: plate, keys, rings\n";
	for (k, v) in obj(&t["board"], "board").iter().filter(|(_, v)| v.is_string()) {
		writeln!(b, "pub const BOARD_{}: u32 = {};", screaming(k), argb(v)).unwrap();
	}
	b += "/// the pressure heat, p = 0..1 (sRGB interpolation)\n";
	b += "pub const HEAT: &[(f32, u32)] = &[";
	let heat: Vec<String> =
		t["board"]["heat"].as_array().expect("tokens: the heat").iter().map(|s| format!("({}, {})", rf(num(&s[0])), argb(&s[1]))).collect();
	b += &heat.join(", ");
	b += "];\n\n// tonal colouring (rims only): the functions, the degrees 1..7, the chord tones\n";
	let tonal = obj(&t["tonal"], "tonal");
	for (k, v) in obj(&tonal["functions"], "functions") {
		writeln!(b, "pub const FUNCTION_{}: u32 = {};", screaming(k), argb(v)).unwrap();
	}
	let degrees: Vec<String> = tonal["degrees"].as_array().expect("tokens: the degrees").iter().map(argb).collect();
	writeln!(b, "pub const DEGREES: [u32; {}] = [{}];", degrees.len(), degrees.join(", ")).unwrap();
	for (k, v) in obj(&tonal["chord"], "chord") {
		writeln!(b, "pub const CHORD_{}: u32 = {};", screaming(k), argb(v)).unwrap();
	}
	b += "\n// type\n";
	let ty = obj(&t["type"], "type");
	for (k, v) in ty.iter().filter(|(_, v)| v.is_string()) {
		writeln!(
			b,
			"pub const {}: &str = {:?};",
			if k == "family" { "FAMILY".to_string() } else { screaming(k) },
			v.as_str().unwrap_or("")
		)
		.unwrap();
	}
	for (k, v) in ty.iter().filter(|(_, v)| v.is_object()) {
		let s = obj(v, k);
		writeln!(
			b,
			"pub const {}: TypeToken = TypeToken {{ size: {}, line: {}, weight: {}, spacing: {} }};",
			screaming(k),
			rf(num(&s["size"])),
			rf(num(&s["line"])),
			s["weight"],
			rf(num(&s["spacing"]))
		)
		.unwrap();
	}
	b += "\n// sizes and spacing (px)\n";
	for (k, v) in obj(&t["sizes"], "sizes") {
		writeln!(b, "pub const {}: f32 = {};", screaming(k), rf(num(v))).unwrap();
	}
	b += "\n// motion (ms)\n";
	for (k, v) in obj(&t["motion"], "motion") {
		writeln!(b, "pub const {}_MS: u64 = {};", screaming(k), v.as_u64().expect("tokens: whole ms")).unwrap();
	}
	b
}
