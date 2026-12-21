//! The factory store: the board's install of the engine modules (every awva engine a module, slots
//! 0..9), as the firmware's release ships it beside the library (`factory.store`; macOS one per
//! architecture, `factory.store.arm64` and `.x86_64`; manifest.json's `factory_store` names them).
//! A board started on a copy of it (sv_options.module_store) has the engines the real board has
//! installed; a board on an empty store has strisy alone (its slots empty, the keys of the other
//! engines dark).
use std::path::{Path, PathBuf};

/// This machine's architecture as the manifest names it.
pub fn arch() -> &'static str {
	match std::env::consts::ARCH {
		"aarch64" => "arm64",
		a => a,
	}
}

/// The factory store beside the library `lib` for this machine: the one its manifest.json's
/// `factory_store` names for this architecture, else none (no names are guessed: a build without a
/// manifest, or without this architecture's store, has none).
pub fn factory_store(lib: &Path) -> Option<PathBuf> {
	let dir = lib.parent()?;
	let t = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
	let m = serde_json::from_str::<serde_json::Value>(&t).ok()?;
	let p = dir.join(m.get("factory_store")?.get(arch())?.as_str()?);
	p.is_file().then_some(p)
}

/// A copy of the factory store beside `lib` at `to` (made when `to` is not there yet; an
/// existing store is the board's own and is kept). True: `to` holds a store now.
pub fn seed_store(lib: &Path, to: &Path) -> bool {
	if to.exists() {
		return true;
	}
	let Some(f) = factory_store(lib) else { return false };
	if let Some(d) = to.parent() {
		let _ = std::fs::create_dir_all(d);
	}
	let tmp = to.with_extension("incoming");
	let ok = sparse_copy(&f, &tmp).is_ok() && std::fs::rename(&tmp, to).is_ok();
	if !ok {
		let _ = std::fs::remove_file(&tmp);
	}
	ok
}

/// `from` copied to `to` as a sparse file: a store is its slots' fixed room (150 MB for the
/// factory's ten engines), mostly zeros; only the 64 KB pieces that are not all zeros are written,
/// the rest is a hole (Windows: the file marked sparse first; macOS and Linux make holes of what
/// is skipped).
pub fn sparse_copy(from: &Path, to: &Path) -> std::io::Result<()> {
	use std::io::{Read, Seek, SeekFrom, Write};
	let mut src = std::fs::File::open(from)?;
	let len = src.metadata()?.len();
	let mut dst = std::fs::File::create(to)?;
	mark_sparse(&dst);
	dst.set_len(len)?;
	let mut buf = vec![0u8; 64 * 1024];
	let mut at = 0u64;
	loop {
		let n = src.read(&mut buf)?;
		if n == 0 {
			break;
		}
		if buf[..n].iter().any(|&b| b != 0) {
			dst.seek(SeekFrom::Start(at))?;
			dst.write_all(&buf[..n])?;
		}
		at += n as u64;
	}
	dst.flush()
}

#[cfg(windows)]
fn mark_sparse(f: &std::fs::File) {
	use std::os::windows::io::AsRawHandle;
	#[link(name = "kernel32")]
	unsafe extern "system" {
		fn DeviceIoControl(
			h: *mut core::ffi::c_void,
			code: u32,
			inb: *const core::ffi::c_void,
			insz: u32,
			outb: *mut core::ffi::c_void,
			outsz: u32,
			ret: *mut u32,
			ov: *mut core::ffi::c_void,
		) -> i32;
	}
	const FSCTL_SET_SPARSE: u32 = 0x0009_00c4;
	let mut ret = 0u32;
	// SAFETY: an open file's handle, no buffers (FSCTL_SET_SPARSE with none sets the flag); a
	// file system without sparse files refuses and the copy is a plain one
	unsafe {
		DeviceIoControl(
			f.as_raw_handle(),
			FSCTL_SET_SPARSE,
			core::ptr::null(),
			0,
			core::ptr::null_mut(),
			0,
			&mut ret,
			core::ptr::null_mut(),
		);
	}
}

#[cfg(not(windows))]
fn mark_sparse(_: &std::fs::File) {}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_manifest_names_the_store_for_this_architecture_and_nothing_is_guessed() {
		let d = std::env::temp_dir().join(format!("sv-factory-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&d);
		std::fs::create_dir_all(&d).unwrap();
		let lib = d.join("striso_virtual.dll");
		assert_eq!(factory_store(&lib), None);
		std::fs::write(d.join("factory.store"), b"x").unwrap();
		assert_eq!(factory_store(&lib), None, "no manifest: no store, whatever the files are called");
		std::fs::write(d.join("manifest.json"), "{\"factory_store\": {\"another-arch\": \"factory.store\"}}").unwrap();
		assert_eq!(factory_store(&lib), None, "none for this architecture");
		std::fs::write(d.join("other.store"), b"y").unwrap();
		std::fs::write(d.join("manifest.json"), format!("{{\"factory_store\": {{\"{}\": \"other.store\"}}}}", arch())).unwrap();
		assert_eq!(factory_store(&lib), Some(d.join("other.store")));
		let to = d.join("stores/a.bin");
		assert!(seed_store(&lib, &to));
		assert_eq!(std::fs::read(&to).unwrap(), b"y");
		std::fs::write(&to, b"mine").unwrap();
		assert!(seed_store(&lib, &to));
		assert_eq!(std::fs::read(&to).unwrap(), b"mine", "a store there is kept");
		let _ = std::fs::remove_dir_all(&d);
	}

	#[test]
	fn a_sparse_copy_is_the_same_bytes() {
		let d = std::env::temp_dir().join(format!("sv-sparse-{}", std::process::id()));
		std::fs::create_dir_all(&d).unwrap();
		let mut v = vec![0u8; 1 << 20];
		v[5] = 1;
		v[300_000] = 7;
		v[(1 << 20) - 1] = 9;
		std::fs::write(d.join("a"), &v).unwrap();
		sparse_copy(&d.join("a"), &d.join("b")).unwrap();
		assert_eq!(std::fs::read(d.join("b")).unwrap(), v);
		let _ = std::fs::remove_dir_all(&d);
	}
}
