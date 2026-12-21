//! striso_virtual (the firmware repository's virtual/include/striso_virtual.h) loaded at run time.
//! Every call is short (the library serialises them per board); with real time on, a library
//! thread runs the board and the calls only queue bytes and read state.
//!
//! The app ships no firmware: a build is a library file chosen at run time and loaded by its path
//! ([`StrisoVirtualLib::load`]; the app's own resolver picks it, the tests take $STRISO_VIRTUAL_LIB).
//! A library is kept loaded, once per path, until [`StrisoVirtualLib::unload`] and the last board
//! on it are gone.
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// The C API this crate speaks (`SV_API_VERSION`).
pub const SV_API_VERSION: i32 = 3;

// sv_usb_state
pub const SV_USB_DETACHED: i32 = 0;
pub const SV_USB_ATTACHED: i32 = 1;
pub const SV_USB_BOOTLOADER: i32 = 2;
// errors
pub const SV_EINVAL: i32 = -1;
pub const SV_ENODEV: i32 = -2;
pub const SV_EBUSY: i32 = -3;
pub const SV_ELOAD: i32 = -4;
pub const SV_ESTATE: i32 = -5;
// sv_test
pub const SV_TEST_FX_INIT: i32 = 1;
pub const SV_TEST_MOTION_OFF: i32 = 2;
// LEDs
pub const SV_LED_OFF: i32 = 0;
pub const SV_LED_DIM: i32 = 1;
pub const SV_LED_ON: i32 = 2;
/// The config area's size (`SV_FLASH_SIZE`).
pub const SV_FLASH_SIZE: usize = 0x20000;

#[repr(C)]
pub(crate) struct SvOptions {
	pub size: u32,
	pub flash: *const u8,
	pub flash_len: u32,
	pub drive_dir: *const c_char,
	pub port_key_held: i32,
	pub serial: u32,
	pub boot_ms: i32,
	/// Flash bank 2's sectors to start with (sv_get_bank2: the preset store, the modules) and their
	/// length; null: erased (the app keeps the slots in `module_store`).
	pub bank2: *const u8,
	pub bank2_len: u32,
	/// The engine-module slots' file (Stci/Stco/Stcz: the board's bank-2 slots); null: a temporary
	/// one, deleted with the board.
	pub module_store: *const c_char,
	/// Boot with the octave-down key held: the safe boot, no engine module loaded.
	pub octave_down_held: i32,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct SvLeds {
	pub rgb: [i32; 3],
	pub pwm: [i32; 3],
	pub updown: [i32; 4],
	pub led1: i32,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct SvState {
	pub size: u32,
	pub usb: i32,
	pub voice: i32,
	pub voices: i32,
	pub streaming: i32,
	pub midi_mode: i32,
	pub resets: i32,
	pub blocks: i32,
	pub to_block: i32,
	pub underruns: u32,
	pub volume: f32,
	pub controls: [[f32; 5]; 10],
	pub globals: [f32; 8],
}

type B = *mut c_void;

/// The library's functions, looked up once when it loads.
#[allow(dead_code)]
pub(crate) struct Fns {
	pub api_version: unsafe extern "C" fn() -> i32,
	pub firmware_version: unsafe extern "C" fn() -> *const c_char,
	pub last_error: unsafe extern "C" fn() -> *const c_char,
	pub create: unsafe extern "C" fn(*const SvOptions) -> B,
	pub destroy: unsafe extern "C" fn(B),
	pub render: unsafe extern "C" fn(B, *mut f32, i32) -> i32,
	pub render_taps: unsafe extern "C" fn(B, i32, *mut f32, *mut f32, *mut f32) -> i32,
	pub advance_ms: unsafe extern "C" fn(B, i32) -> i32,
	pub time_frames: unsafe extern "C" fn(B) -> u64,
	pub realtime_start: unsafe extern "C" fn(B, i32) -> i32,
	pub realtime_stop: unsafe extern "C" fn(B) -> i32,
	pub read_audio: unsafe extern "C" fn(B, *mut f32, i32) -> i32,
	pub usb_state: unsafe extern "C" fn(B) -> i32,
	pub usb_generation: unsafe extern "C" fn(B) -> u32,
	pub console_write: unsafe extern "C" fn(B, *const u8, i32) -> i32,
	pub console_read: unsafe extern "C" fn(B, *mut u8, i32) -> i32,
	pub console_unsent: unsafe extern "C" fn(B) -> i32,
	pub console_cancel: unsafe extern "C" fn(B) -> i32,
	pub midi_write: unsafe extern "C" fn(B, *const u8, i32) -> i32,
	pub midi_read: unsafe extern "C" fn(B, *mut u8, i32) -> i32,
	/// MIDI 2.0 in (API 2): whole Universal MIDI Packets, 32-bit words.
	pub ump_write: unsafe extern "C" fn(B, *const u32, i32) -> i32,
	pub inject_key: unsafe extern "C" fn(B, i32, i32, i32, i32, i32, i32) -> i32,
	pub inject_control: unsafe extern "C" fn(B, i32, i32) -> i32,
	pub inject_motion: unsafe extern "C" fn(B, *const i16) -> i32,
	pub set_engine_controls: unsafe extern "C" fn(B, i32, *const f32) -> i32,
	pub select_voice: unsafe extern "C" fn(B, i32) -> i32,
	pub get_leds: unsafe extern "C" fn(B, *mut SvLeds) -> i32,
	pub get_state: unsafe extern "C" fn(B, *mut SvState) -> i32,
	pub get_flash: unsafe extern "C" fn(B, *mut u8, i32) -> i32,
	pub drive_path: unsafe extern "C" fn(B, *mut c_char, i32) -> i32,
	pub test: unsafe extern "C" fn(B, i32, i32) -> i32,
	pub audio_source: *mut c_void,
	pub midi_sink: *mut c_void,
	pub ump_sink: *mut c_void,
}

/// The library file's name on this OS.
pub fn library_name() -> &'static str {
	if cfg!(windows) {
		"striso_virtual.dll"
	} else if cfg!(target_os = "macos") {
		"libstriso_virtual.dylib"
	} else {
		"libstriso_virtual.so"
	}
}

/// Why a build's library could not be used (each kind has its own fix in the app).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoadFailureKind {
	/// The file is not there.
	NotFound,
	/// It loads but has no sv_api_version: not a striso_virtual library.
	NotLibrary,
	/// Its C API is another version than this app speaks.
	ApiMismatch,
	/// Windows: the Microsoft C++ runtime it links is missing.
	RuntimeMissing,
	/// macOS: dlopen refused it (quarantined, unsigned).
	Quarantined,
	/// dlopen failed for another reason.
	Other,
}

/// A library that could not be used: the kind of trouble, the file, the message for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadFailure {
	pub kind: LoadFailureKind,
	pub path: String,
	pub message: String,
	/// The C API the library reports (ApiMismatch).
	pub api: Option<i32>,
}

impl LoadFailure {
	fn new(kind: LoadFailureKind, path: &str, message: String) -> Self {
		set_load_error(&message);
		Self { kind, path: path.to_string(), message, api: None }
	}
}

impl fmt::Display for LoadFailure {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(&self.message)
	}
}

impl std::error::Error for LoadFailure {}

/// A loaded striso_virtual library. Boards hold it (`Arc`), so it stays loaded while one runs.
pub struct StrisoVirtualLib {
	pub(crate) f: Fns,
	path: String,
	// last: the functions above point into it
	_lib: libloading::Library,
}

// SAFETY: the library's functions may be called from any thread (striso_virtual.h: "calls may come
// from any thread"); the pointers in `f` are code and data addresses that live as long as `_lib`.
unsafe impl Send for StrisoVirtualLib {}
// SAFETY: as above; nothing here is mutated after loading.
unsafe impl Sync for StrisoVirtualLib {}

impl fmt::Debug for StrisoVirtualLib {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("StrisoVirtualLib").field("path", &self.path).finish()
	}
}

#[derive(Default)]
struct Registry {
	by_path: HashMap<String, Arc<StrisoVirtualLib>>,
	load_error: Option<String>,
}

fn registry() -> std::sync::MutexGuard<'static, Registry> {
	static R: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);
	// (a panic while it was held leaves nothing half done: it holds plain maps)
	R.lock().unwrap_or_else(|e| e.into_inner())
}

fn set_load_error(m: &str) {
	registry().load_error = Some(m.to_string());
}

/// A path made absolute (the current directory joined, nothing
/// resolved).
pub(crate) fn absolute(p: &str) -> String {
	std::path::absolute(p).map(|a| a.display().to_string()).unwrap_or_else(|_| p.to_string())
}

impl StrisoVirtualLib {
	/// The file it was loaded from (absolute).
	pub fn path(&self) -> &str {
		&self.path
	}

	pub fn api_version(&self) -> i32 {
		// SAFETY: a function of the loaded library, no arguments
		unsafe { (self.f.api_version)() }
	}

	/// The firmware version the board reports (FWVERSION, as StcV prints it first).
	pub fn firmware_version(&self) -> String {
		// SAFETY: returns a static NUL-terminated string (or null)
		unsafe { cstr((self.f.firmware_version)()) }
	}

	/// The last error of sv_create on this thread.
	pub fn last_error(&self) -> String {
		// SAFETY: returns a NUL-terminated string owned by the library (or null)
		unsafe { cstr((self.f.last_error)()) }
	}

	/// The message of the last load that failed.
	pub fn load_error() -> Option<String> {
		registry().load_error.clone()
	}

	/// The library at `path` (a firmware build's striso_virtual; a [`LoadFailure`] says what is
	/// wrong with it), loaded once per path.
	pub fn load(path: &str) -> Result<Arc<StrisoVirtualLib>, LoadFailure> {
		let abs = absolute(path);
		if let Some(have) = registry().by_path.get(&abs) {
			return Ok(have.clone());
		}
		let lib = open(&abs)?;
		let api = api_of(&lib, &abs)?;
		if let Some(why) = Self::api_mismatch(api) {
			let mut f = LoadFailure::new(LoadFailureKind::ApiMismatch, &abs, why);
			f.api = Some(api);
			return Err(f);
		}
		let l = Arc::new(Self::from_library(lib, &abs)?);
		registry().by_path.insert(abs, l.clone());
		Ok(l)
	}

	/// What a build at `path` is, without keeping it loaded: its C API and the firmware version it
	/// reports. A [`LoadFailure`] says the kind of trouble. A library that is loaded already is not
	/// reopened.
	pub fn probe(path: &str) -> Result<(i32, String), LoadFailure> {
		let abs = absolute(path);
		let have = {
			let r = registry();
			r.by_path.get(&abs).cloned()
		};
		if let Some(h) = have {
			return Ok((h.api_version(), h.firmware_version()));
		}
		let lib = open(&abs)?;
		let api = api_of(&lib, &abs)?;
		// SAFETY: sv_firmware_version takes nothing and returns a static string
		let fw = unsafe {
			match lib.get::<unsafe extern "C" fn() -> *const c_char>(b"sv_firmware_version\0") {
				Ok(f) => cstr(f()),
				Err(_) => String::new(),
			}
		};
		drop(lib);
		Ok((api, fw))
	}

	/// The Windows build of striso_virtual links the Microsoft C++ runtime, MSVCP140_ATOMIC_WAIT.dll
	/// among it (Visual C++ 2015-2022, 14.28 or later). When one of them is not on this computer the
	/// load fails with a bare "error 126": this says what to install. None when they are all there
	/// (or not on Windows).
	pub fn missing_runtime() -> Option<String> {
		Self::missing_runtime_with(cfg!(windows), |n| {
			// SAFETY: loading a system DLL by name (the C++ runtime), dropped at once
			unsafe { libloading::Library::new(n).is_ok() }
		})
	}

	/// [`StrisoVirtualLib::missing_runtime`] with the OS and the loader given (tests).
	pub fn missing_runtime_with(windows: bool, opens: impl Fn(&str) -> bool) -> Option<String> {
		if !windows {
			return None;
		}
		let missing: Vec<&str> = ["VCRUNTIME140.dll", "VCRUNTIME140_1.dll", "MSVCP140.dll", "MSVCP140_ATOMIC_WAIT.dll"]
			.into_iter()
			.filter(|n| !opens(n))
			.collect();
		if missing.is_empty() {
			return None;
		}
		Some(format!(
			"the virtual Striso needs the Microsoft Visual C++ Redistributable 2015-2022 (x64), 14.28 or later ({} {} missing): install it from https://aka.ms/vs/17/release/vc_redist.x64.exe",
			missing.join(", "),
			if missing.len() == 1 { "is" } else { "are" }
		))
	}

	/// Why a library with C API `api` is refused (None: it fits). Not compatibility: a guard.
	pub fn api_mismatch(api: i32) -> Option<String> {
		if api == SV_API_VERSION {
			None
		} else {
			Some(format!("its C API is version {api}, this app speaks version {SV_API_VERSION}: use a firmware build for this app"))
		}
	}

	/// Lets go of the library at `path`: the next load of that path is a fresh instance. (It is
	/// unloaded once the last board on it is disposed.)
	pub fn unload(path: &str) {
		let abs = absolute(path);
		let mut r = registry();
		r.by_path.remove(&abs);
	}

	/// The library at `path` is loaded (held by this process's registry).
	pub fn is_loaded(path: &str) -> bool {
		let abs = absolute(path);
		let r = registry();
		r.by_path.contains_key(&abs)
	}

	fn from_library(lib: libloading::Library, abs: &str) -> Result<Self, LoadFailure> {
		macro_rules! sym {
			($name:literal) => {
				// SAFETY: the symbol's type is the one striso_virtual.h declares for it
				match unsafe { lib.get($name) } {
					Ok(s) => *s,
					Err(e) => {
						return Err(LoadFailure::new(
							LoadFailureKind::NotLibrary,
							abs,
							format!(
								"{abs} lacks a function of striso_virtual API {SV_API_VERSION} that this app uses ({e}): use a firmware build for this app"
							),
						));
					}
				}
			};
		}
		macro_rules! addr {
			($name:literal) => {{
				// SAFETY: only the address is taken
				let s: libloading::Symbol<*mut c_void> = match unsafe { lib.get($name) } {
					Ok(s) => s,
					Err(e) => {
						return Err(LoadFailure::new(
							LoadFailureKind::NotLibrary,
							abs,
							format!("{abs} is not a striso_virtual library ({e})"),
						));
					}
				};
				*s
			}};
		}
		let f = Fns {
			api_version: sym!(b"sv_api_version\0"),
			firmware_version: sym!(b"sv_firmware_version\0"),
			last_error: sym!(b"sv_last_error\0"),
			create: sym!(b"sv_create\0"),
			destroy: sym!(b"sv_destroy\0"),
			render: sym!(b"sv_render\0"),
			render_taps: sym!(b"sv_render_taps\0"),
			advance_ms: sym!(b"sv_advance_ms\0"),
			time_frames: sym!(b"sv_time_frames\0"),
			realtime_start: sym!(b"sv_realtime_start\0"),
			realtime_stop: sym!(b"sv_realtime_stop\0"),
			read_audio: sym!(b"sv_read_audio\0"),
			usb_state: sym!(b"sv_usb_state\0"),
			usb_generation: sym!(b"sv_usb_generation\0"),
			console_write: sym!(b"sv_console_write\0"),
			console_read: sym!(b"sv_console_read\0"),
			console_unsent: sym!(b"sv_console_unsent\0"),
			console_cancel: sym!(b"sv_console_cancel\0"),
			midi_write: sym!(b"sv_midi_write\0"),
			midi_read: sym!(b"sv_midi_read\0"),
			ump_write: sym!(b"sv_ump_write\0"),
			inject_key: sym!(b"sv_inject_key\0"),
			inject_control: sym!(b"sv_inject_control\0"),
			inject_motion: sym!(b"sv_inject_motion\0"),
			set_engine_controls: sym!(b"sv_set_engine_controls\0"),
			select_voice: sym!(b"sv_select_voice\0"),
			get_leds: sym!(b"sv_get_leds\0"),
			get_state: sym!(b"sv_get_state\0"),
			get_flash: sym!(b"sv_get_flash\0"),
			drive_path: sym!(b"sv_drive_path\0"),
			test: sym!(b"sv_test\0"),
			audio_source: addr!(b"sv_audio_source\0"),
			midi_sink: addr!(b"sv_midi_write\0"),
			ump_sink: addr!(b"sv_ump_write\0"),
		};
		Ok(Self { f, path: abs.to_string(), _lib: lib })
	}
}

fn open(abs: &str) -> Result<libloading::Library, LoadFailure> {
	if !Path::new(abs).is_file() {
		return Err(LoadFailure::new(LoadFailureKind::NotFound, abs, format!("striso_virtual not found: {abs}")));
	}
	// SAFETY: loading a library runs its initialisers (a striso_virtual build's are the firmware's
	// static constructors)
	match unsafe { libloading::Library::new(abs) } {
		Ok(l) => Ok(l),
		Err(e) => {
			if let Some(runtime) = StrisoVirtualLib::missing_runtime() {
				return Err(LoadFailure::new(LoadFailureKind::RuntimeMissing, abs, runtime));
			}
			let text = e.to_string();
			// macOS refuses a quarantined, unsigned library: "code signature ... not valid for use in
			// process", "library load disallowed by system policy"
			let quarantine = cfg!(target_os = "macos") && (text.contains("system policy") || text.contains("code signature"));
			Err(LoadFailure::new(
				if quarantine { LoadFailureKind::Quarantined } else { LoadFailureKind::Other },
				abs,
				format!("{abs} could not be loaded: {text}"),
			))
		}
	}
}

fn api_of(lib: &libloading::Library, abs: &str) -> Result<i32, LoadFailure> {
	// SAFETY: sv_api_version takes nothing and returns an int
	match unsafe { lib.get::<unsafe extern "C" fn() -> i32>(b"sv_api_version\0") } {
		// SAFETY: as above
		Ok(f) => Ok(unsafe { f() }),
		Err(_) => {
			Err(LoadFailure::new(LoadFailureKind::NotLibrary, abs, format!("{abs} is not a striso_virtual library (no sv_api_version)")))
		}
	}
}

/// A C string as a String (lossy), "" for null.
///
/// # Safety
/// `p` is null or a NUL-terminated string that lives for the call.
pub(crate) unsafe fn cstr(p: *const c_char) -> String {
	if p.is_null() {
		return String::new();
	}
	// SAFETY: the caller's promise
	unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// A path for C (`None` for a path with a NUL inside).
pub(crate) fn c_path(p: &str) -> Option<std::ffi::CString> {
	std::ffi::CString::new(PathBuf::from(p).display().to_string()).ok()
}

/// The structs and constants above mirror striso_virtual.h by hand: this test holds them to the
/// header that comes with the library under test (its zip's `header`, beside it), compiled by this
/// machine's C compiler: every struct's size, every field's offset, every constant. It skips
/// without $STRISO_VIRTUAL_LIB (the virtual jobs set it); a library without its header fails it.
#[cfg(test)]
mod layout {
	use std::mem::{offset_of, size_of};
	use std::path::{Path, PathBuf};

	use super::*;

	/// What the Rust side says, as the C program prints it.
	fn ours() -> Vec<String> {
		let mut v = Vec::new();
		macro_rules! s {
			($t:ty, $c:literal, $($f:ident),*) => {
				v.push(format!("sizeof {} {}", $c, size_of::<$t>()));
				$(v.push(format!("offsetof {}.{} {}", $c, stringify!($f), offset_of!($t, $f)));)*
			};
		}
		s!(
			SvOptions,
			"sv_options",
			size,
			flash,
			flash_len,
			drive_dir,
			port_key_held,
			serial,
			boot_ms,
			bank2,
			bank2_len,
			module_store,
			octave_down_held
		);
		s!(SvLeds, "sv_leds", rgb, pwm, updown, led1);
		s!(
			SvState, "sv_state", size, usb, voice, voices, streaming, midi_mode, resets, blocks, to_block, underruns, volume, controls,
			globals
		);
		for (n, c) in [
			("SV_API_VERSION", SV_API_VERSION as i64),
			("SV_USB_DETACHED", SV_USB_DETACHED as i64),
			("SV_USB_ATTACHED", SV_USB_ATTACHED as i64),
			("SV_USB_BOOTLOADER", SV_USB_BOOTLOADER as i64),
			("SV_EINVAL", SV_EINVAL as i64),
			("SV_ENODEV", SV_ENODEV as i64),
			("SV_EBUSY", SV_EBUSY as i64),
			("SV_ELOAD", SV_ELOAD as i64),
			("SV_ESTATE", SV_ESTATE as i64),
			("SV_TEST_FX_INIT", SV_TEST_FX_INIT as i64),
			("SV_TEST_MOTION_OFF", SV_TEST_MOTION_OFF as i64),
			("SV_LED_OFF", SV_LED_OFF as i64),
			("SV_LED_DIM", SV_LED_DIM as i64),
			("SV_LED_ON", SV_LED_ON as i64),
			("SV_FLASH_SIZE", SV_FLASH_SIZE as i64),
		] {
			v.push(format!("const {n} {c}"));
		}
		v
	}

	/// The same lines from the header, by a C program (one printf a line of [`ours`]).
	fn program(lines: &[String]) -> String {
		let mut c = String::from("#include <stdio.h>\n#include <stddef.h>\n#include \"striso_virtual.h\"\nint main(void) {\n");
		for l in lines {
			let mut w = l.split(' ');
			let (kind, what) = (w.next().unwrap(), w.next().unwrap());
			let expr = match kind {
				"sizeof" => format!("sizeof({what})"),
				"offsetof" => {
					let (t, f) = what.split_once('.').unwrap();
					format!("offsetof({t}, {f})")
				}
				_ => what.to_string(),
			};
			c.push_str(&format!("\tprintf(\"{kind} {what} %lld\\n\", (long long)({expr}));\n"));
		}
		c.push_str("\treturn 0;\n}\n");
		c
	}

	fn host() -> &'static str {
		match (std::env::consts::OS, std::env::consts::ARCH) {
			("windows", "x86_64") => "x86_64-pc-windows-msvc",
			("windows", "aarch64") => "aarch64-pc-windows-msvc",
			("macos", "aarch64") => "aarch64-apple-darwin",
			("macos", "x86_64") => "x86_64-apple-darwin",
			("linux", "aarch64") => "aarch64-unknown-linux-gnu",
			_ => "x86_64-unknown-linux-gnu",
		}
	}

	/// The header that came with the library: its manifest's `header`, beside it.
	fn header_of(lib: &Path) -> PathBuf {
		let dir = lib.parent().expect("the library's folder");
		let m: serde_json::Value = std::fs::read_to_string(dir.join("manifest.json"))
			.ok()
			.and_then(|t| serde_json::from_str(&t).ok())
			.unwrap_or_else(|| panic!("{}: no manifest.json beside the library", dir.display()));
		let h = dir.join(m["header"].as_str().expect("the manifest's header"));
		assert!(h.is_file(), "{}: the library's header is missing", h.display());
		h
	}

	#[test]
	fn the_mirrored_structs_and_constants_are_the_headers() {
		let Some(lib) = std::env::var("STRISO_VIRTUAL_LIB").ok().filter(|s| !s.is_empty()) else {
			eprintln!("skipped: STRISO_VIRTUAL_LIB is not set");
			return;
		};
		let header = header_of(Path::new(&lib));
		let dir = std::env::temp_dir().join(format!("sv_layout_{}", std::process::id()));
		std::fs::create_dir_all(&dir).unwrap();
		let want = ours();
		std::fs::write(dir.join("layout.c"), program(&want)).unwrap();
		let tool =
			cc::Build::new().target(host()).host(host()).opt_level(0).cargo_metadata(false).try_get_compiler().expect("a C compiler");
		let exe = dir.join(if cfg!(windows) { "layout.exe" } else { "layout" });
		let inc = header.parent().unwrap();
		let mut cmd = tool.to_command();
		cmd.current_dir(&dir);
		if tool.is_like_msvc() {
			cmd.arg("/nologo").arg(format!("/I{}", inc.display())).arg("layout.c").arg(format!("/Fe{}", exe.display()));
		} else {
			cmd.arg("-I").arg(inc).arg("layout.c").arg("-o").arg(&exe);
		}
		let built = cmd.output().expect("the C compiler runs");
		assert!(
			built.status.success(),
			"the layout program: {}{}",
			String::from_utf8_lossy(&built.stdout),
			String::from_utf8_lossy(&built.stderr)
		);
		let out = std::process::Command::new(&exe).output().expect("the layout program runs");
		let _ = std::fs::remove_dir_all(&dir);
		let got: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(|l| l.trim().to_string()).collect();
		assert_eq!(got, want, "striso_virtual.h ({}) against src/bindings.rs", header.display());
	}
}
