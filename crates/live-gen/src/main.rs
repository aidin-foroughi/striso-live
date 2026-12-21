// The app's design tokens (design/tokens.json) as Rust: app/src/tokens.rs.
//
//   cargo run -p live-gen    writes it
//   cargo test -p live-gen   checks it is current
//
// (The parameters' icons are awva's: the awva-icons crate, at the awva commit Cargo.toml pins.)
use std::path::{Path, PathBuf};

mod tokens;

/// the repository's root (crates/live-gen/../..)
pub fn root() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub const TOKENS_OUT: &str = "app/src/tokens.rs";

pub fn tokens_rs() -> String {
	tokens::rust(&tokens::read(&root().join("design/tokens.json")))
}

fn main() {
	std::fs::write(root().join(TOKENS_OUT), tokens_rs()).expect(TOKENS_OUT);
	println!("wrote {TOKENS_OUT}");
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn tokens_rs_is_current() {
		let have = std::fs::read_to_string(root().join(TOKENS_OUT)).expect(TOKENS_OUT).replace("\r\n", "\n");
		assert!(have == tokens_rs(), "{TOKENS_OUT} is stale: run `cargo run -p live-gen`");
	}
}
