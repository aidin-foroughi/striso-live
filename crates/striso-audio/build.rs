//! ioquay's integer constants (`#define IOQ_<NAME> <integer>` in ioquay.h and ioquay_midi.h, the
//! submodule's) as Rust constants in `ioq` (src/lib.rs): the codes and versions this crate checks are
//! the headers' own, never a copy of their values.
use std::fmt::Write;
use std::path::Path;

fn main() {
	let include = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/striso_audio/third_party/ioquay/include");
	let mut out = String::from("// ioquay's #define IOQ_* integer constants (build.rs)\n");
	for header in ["ioquay.h", "ioquay_midi.h"] {
		let path = include.join(header);
		println!("cargo::rerun-if-changed={}", path.display());
		let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e} (git submodule update --init)", path.display()));
		for line in text.lines() {
			let mut words = line.split_whitespace();
			let (Some("#define"), Some(name), Some(value)) = (words.next(), words.next(), words.next()) else { continue };
			if !name.starts_with("IOQ_") {
				continue;
			}
			let Ok(v) = value.trim_start_matches('(').trim_end_matches(')').parse::<i32>() else { continue };
			let _ = writeln!(out, "pub const {name}: i32 = {v};");
		}
	}
	let dest = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("ioquay_consts.rs");
	std::fs::write(&dest, out).expect("ioquay_consts.rs");
}
