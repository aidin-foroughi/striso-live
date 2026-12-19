// One source for the app's look: the generated Rust of
//   the design tokens (design/tokens.json)                   -> app/src/tokens.rs
//   the parameters' icons (awva's assets/icons/*.svg at the  -> app/src/param_icons.rs
//   commit tool/AWVA_COMMIT pins: the awva the firmware is built on; read from git, never copied here)
//
//   cargo run -p live-gen [AWVA_CHECKOUT]   writes both; the icons from a local awva clone that has the
//                                           pinned commit, else from GitHub (into a temporary directory)
//   cargo test -p live-gen                  checks tokens.rs is current and param_icons.rs is the pin's
//
// Each icon becomes a list of shapes on its 24 x 24 grid, drawn with round caps and joins at a line of
// 1.5 grid units (the SVGs' own): a polyline (a path, its curves and arcs flattened; a dashed one as its
// dashes), a stroked circle or a filled disc. Encoded as one list of numbers:
//   0 n x0 y0 .. x(n-1) y(n-1)   a polyline of n points
//   1 cx cy r                    a circle
//   2 cx cy r                    a disc
// A parameter's icon "concept+modifier" is the concept, a disc of the background at (19, 19) r 5.5,
// then "mod-<modifier>" (awva's docs/icons.md).
use std::path::{Path, PathBuf};
use std::process::Command;

mod icons;
mod tokens;

/// the repository's root (crates/live-gen/../..)
pub fn root() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

pub const TOKENS_OUT: &str = "app/src/tokens.rs";
pub const ICONS_OUT: &str = "app/src/param_icons.rs";

/// the awva commit the icons come from (tool/AWVA_COMMIT)
pub fn pinned_commit() -> String {
	let p = root().join("tool/AWVA_COMMIT");
	std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())).lines().next().unwrap_or("").trim().to_string()
}

pub fn tokens_rs() -> String {
	tokens::rust(&tokens::read(&root().join("design/tokens.json")))
}

fn run(cmd: &mut Command) {
	let st = cmd.status().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
	assert!(st.success(), "{cmd:?}: {st}");
}

/// the pinned commit's assets/icons in a temporary directory: from `checkout`, else fetched
fn fetch_icons(commit: &str, checkout: Option<&str>) -> PathBuf {
	let tmp = std::env::temp_dir().join(format!("live-gen-icons-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&tmp);
	std::fs::create_dir_all(&tmp).expect("a temporary directory");
	let repo = match checkout {
		Some(r) => PathBuf::from(r),
		None => {
			let r = tmp.join("awva");
			run(Command::new("git").args(["init", "-q"]).arg(&r));
			run(Command::new("git").arg("-C").arg(&r).args([
				"fetch",
				"-q",
				"--depth",
				"1",
				"https://github.com/sorbet-ai/awva.git",
				commit,
			]));
			r
		}
	};
	let tar = tmp.join("icons.tar");
	run(Command::new("git").arg("-C").arg(&repo).args(["archive", "--format=tar", "-o"]).arg(&tar).args([commit, "assets/icons"]));
	run(Command::new("tar").arg("-xf").arg(&tar).arg("-C").arg(&tmp));
	tmp.join("assets/icons")
}

fn main() {
	let checkout = std::env::args().nth(1);
	std::fs::write(root().join(TOKENS_OUT), tokens_rs()).expect(TOKENS_OUT);
	println!("wrote {TOKENS_OUT}");
	let commit = pinned_commit();
	let dir = fetch_icons(&commit, checkout.as_deref());
	let i = icons::read(&dir);
	std::fs::write(root().join(ICONS_OUT), icons::rust(&i, &commit)).expect(ICONS_OUT);
	println!("wrote {ICONS_OUT}: {} icons from awva {commit}", i.len());
	let _ = std::fs::remove_dir_all(dir.join("../.."));
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn tokens_rs_is_current() {
		let have = std::fs::read_to_string(root().join(TOKENS_OUT)).expect(TOKENS_OUT).replace("\r\n", "\n");
		assert!(have == tokens_rs(), "{TOKENS_OUT} is stale: run `cargo run -p live-gen`");
	}

	#[test]
	fn param_icons_rs_is_from_the_pinned_awva() {
		let have = std::fs::read_to_string(root().join(ICONS_OUT)).expect(ICONS_OUT);
		let want = format!("pub const COMMIT: &str = {:?};", pinned_commit());
		assert!(have.contains(&want), "{ICONS_OUT} is not from tool/AWVA_COMMIT: run `cargo run -p live-gen [AWVA_CHECKOUT]`");
	}
}
