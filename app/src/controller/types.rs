//! What the controller tells the UI, as plain values: the status dot, the problems and their fixes,
//! the start screen, the builds, the view's choices, toasts, banners, the options of this run.
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;
use striso_proto::modules::InstallStep;
use striso_proto::save_touch::FakeSave;

use crate::firmware_library::FirmwareBuild;
use crate::store::named;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dot {
	Off,
	On,
	Virtual,
	Busy,
}

/// A fix the user can click on a problem or the start screen (docs/flows.md 7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fix {
	ConnectStriso,
	ConnectNow,
	PlayVirtual,
	PickBuild,
	InstallBuild,
	OpenFolder,
	CopyVersion,
	GetRuntime,
	ClearQuarantine,
}

impl Fix {
	pub fn label(self) -> &'static str {
		match self {
			Fix::ConnectStriso => "Connect Striso",
			Fix::ConnectNow => "Connect now",
			Fix::PlayVirtual => "Play Virtual…",
			Fix::PickBuild => "Pick a build…",
			Fix::InstallBuild => "Install a release zip…",
			Fix::OpenFolder => "Open the firmware folder",
			Fix::CopyVersion => "Copy version",
			Fix::GetRuntime => "Get the runtime",
			Fix::ClearQuarantine => "Clear quarantine",
		}
	}

	/// The stored name (the UI's keys: `fix-playVirtual`).
	pub fn name(self) -> &'static str {
		match self {
			Fix::ConnectStriso => "connectStriso",
			Fix::ConnectNow => "connectNow",
			Fix::PlayVirtual => "playVirtual",
			Fix::PickBuild => "pickBuild",
			Fix::InstallBuild => "installBuild",
			Fix::OpenFolder => "openFolder",
			Fix::CopyVersion => "copyVersion",
			Fix::GetRuntime => "getRuntime",
			Fix::ClearQuarantine => "clearQuarantine",
		}
	}
}

/// A problem of the session: a title, the sentence that says what to do, and the fixes. The
/// banner strip and the start screen render the same one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
	pub title: String,
	pub detail: String,
	pub actions: Vec<Fix>,
}

impl Problem {
	pub fn new(title: impl Into<String>, detail: impl Into<String>, actions: &[Fix]) -> Self {
		Self { title: title.into(), detail: detail.into(), actions: actions.to_vec() }
	}
}

/// The start screen over the dimmed board: a title, a sentence, the actions; `busy` is the
/// accent line while something is under way (connecting, saving).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
	pub title: String,
	pub body: String,
	pub actions: Vec<Fix>,
	pub busy: Option<String>,
}

impl Invite {
	pub fn new(title: impl Into<String>, body: impl Into<String>, actions: &[Fix]) -> Self {
		Self { title: title.into(), body: body.into(), actions: actions.to_vec(), busy: None }
	}

	pub fn busy(busy: impl Into<String>) -> Self {
		Self { title: String::new(), body: String::new(), actions: Vec::new(), busy: Some(busy.into()) }
	}

	pub fn with_busy(mut self, busy: impl Into<String>) -> Self {
		self.busy = Some(busy.into());
		self
	}
}

/// A firmware build as the build menu lists it (docs/flows.md 5).
#[derive(Clone, Debug, PartialEq)]
pub struct BuildInfo {
	pub build: FirmwareBuild,
	pub current: bool,
	pub on_striso: bool,
	/// The commit from the firmware version the library reports, if it was readable.
	pub commit: Option<String>,
	/// Why it cannot be chosen (None: it loads).
	pub reason: Option<String>,
}

impl BuildInfo {
	pub fn loadable(&self) -> bool {
		self.reason.is_none()
	}
	pub fn title(&self) -> String {
		self.build.title()
	}
	pub fn path(&self) -> &PathBuf {
		&self.build.path
	}
}

/// What Virtual plays: a build, and the voice it was on (for ⇄).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualSetup {
	pub build: PathBuf,
	pub voice: Option<String>,
}

impl VirtualSetup {
	pub fn same(&self, o: &VirtualSetup) -> bool {
		o.build == self.build
	}
}

/// An engine install under way: the package, the bytes the firmware has, of how many.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleUpload {
	pub name: String,
	/// The board's progress: the bytes it has, then the slot it writes.
	pub step: InstallStep,
}

/// The oldest firmware this app works with: next5 1532ce2, the first with everything it uses
/// (StcG, the key layout; StcX, StcY with mono= and midikey=, Stcy, StcH, StcW, StcT, the voice
/// keys, the presets and the engine slots). There is no older path: an older firmware is told to
/// update.
pub const MIN_FIRMWARE: &str = "v2.2.4-338-93";

/// "2026-10-25_v2.2.4-308-g3e05282_all" or "strisoboard_v2.2.4-308-g3e05282" -> "3e05282".
pub fn commit_of(v: Option<&str>) -> Option<String> {
	static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-g([0-9a-f]{7,})").expect("a valid regex"));
	RE.captures(v?).map(|c| c[1].to_string())
}

/// Key labels: spelled names (with or without the octave), degrees, solfège, the pitch as the
/// board plays it in quarter-tone notation, its cents from 12-TET, or none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Names {
	Octave,
	Letters,
	Degrees,
	Solfege,
	Pitch,
	Cents,
	Off,
}

/// Key colouring by tonal function (rims only; the pressure fill stays the hero).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyColour {
	Off,
	Degree,
	Function,
	Chord,
}

/// What pitch labels are measured against: A = 440 Hz (the board's D is exact), or the key's root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PitchRef {
	Absolute,
	Root,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AppTab {
	Play,
	Sound,
	Setup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SetupMode {
	Sensitivity,
	Equalizer,
	Settings,
}

named!(Names { Octave = "octave", Letters = "letters", Degrees = "degrees", Solfege = "solfege", Pitch = "pitch", Cents = "cents", Off = "off" });
named!(KeyColour { Off = "off", Degree = "degree", Function = "function", Chord = "chord" });
named!(PitchRef { Absolute = "absolute", Root = "root" });
named!(AppTab { Play = "play", Sound = "sound", Setup = "setup" });
named!(SetupMode { Sensitivity = "sensitivity", Equalizer = "equalizer", Settings = "settings" });

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineButton {
	pub engine: String,
	/// 0xRRGGBB, the led colour of its voice key
	pub color: u32,
	pub count: usize,
}

/// 0xRRGGBB of a hue at the engine-stripe saturation and lightness.
pub fn hsl_color_of(hue: f64) -> u32 {
	let c = (1.0 - (2.0 * 0.55 - 1.0f64).abs()) * 0.6;
	let x = c * (1.0 - ((hue / 60.0) % 2.0 - 1.0).abs());
	let m = 0.55 - c / 2.0;
	let (r, g, b) = if hue < 60.0 {
		(c, x, 0.0)
	} else if hue < 120.0 {
		(x, c, 0.0)
	} else if hue < 180.0 {
		(0.0, c, x)
	} else if hue < 240.0 {
		(0.0, x, c)
	} else if hue < 300.0 {
		(x, 0.0, c)
	} else {
		(c, 0.0, x)
	};
	let v = |f: f64| ((f + m) * 255.0).round().clamp(0.0, 255.0) as u32;
	(v(r) << 16) | (v(g) << 8) | v(b)
}

#[derive(Clone, Debug, PartialEq)]
pub struct EngineInfo {
	pub label: String,
	pub blurb: String,
	pub hue: f64,
}

/// How the app names an engine: its label, a few words, its hue (an engine it does not know: its
/// id capitalised, a hue of its own from `k`).
pub fn engine_info(e: &str, k: usize) -> EngineInfo {
	let known = match e {
		"strisy" => Some(("Strisy", "the original synth", 44.0)),
		"va" => Some(("Virtual analog", "saws, sync, ladder filter", 18.0)),
		"modal" => Some(("Modal", "bars, bells, glass", 190.0)),
		"bowed" => Some(("Bowed", "bowed string", 340.0)),
		"reed" => Some(("Reed", "blown reed", 100.0)),
		"wind" => Some(("Wind", "clarinets, saxes, flute", 130.0)),
		"brass" => Some(("Brass", "trumpet to tuba", 32.0)),
		"ep" | "epiano" => Some(("Electric piano", "tines and reeds", 260.0)),
		"sine" => Some(("Sine", "test voice", 220.0)),
		_ => None,
	};
	match known {
		Some((l, b, h)) => EngineInfo { label: l.into(), blurb: b.into(), hue: h },
		None => {
			let mut cs = e.chars();
			let label = cs.next().map(|f| f.to_uppercase().collect::<String>() + cs.as_str()).unwrap_or_default();
			EngineInfo { label, blurb: String::new(), hue: ((k * 67 + 30) % 360) as f64 }
		}
	}
}

/// The kind of a toast: plain, a warning, an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
	Plain,
	Warn,
	Error,
}

impl ToastKind {
	/// The words: '' | 'warn' | 'error' ('err' is taken as an error too).
	pub fn of(kind: &str) -> Self {
		match kind {
			"warn" => ToastKind::Warn,
			"error" | "err" => ToastKind::Error,
			_ => ToastKind::Plain,
		}
	}
}

#[derive(Clone)]
pub struct ToastMsg {
	pub id: u64,
	pub text: String,
	pub kind: ToastKind,
	pub action: Option<String>,
	pub on_action: Option<Rc<dyn Fn()>>,
}

impl std::fmt::Debug for ToastMsg {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("ToastMsg")
			.field("id", &self.id)
			.field("text", &self.text)
			.field("kind", &self.kind)
			.field("action", &self.action)
			.finish()
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Banner {
	pub text: String,
	pub info: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SaveStatus {
	pub text: String,
	/// '' | 'ok' | 'err'
	pub cls: String,
}

/// The options of this run (the command line).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppOptions {
	/// --virtual: start Virtual (the build chosen)
	pub virtual_first: bool,
	/// --no-usb: never touch USB (smoke tests, screenshots)
	pub no_usb: bool,
	/// --no-audio: no Through PC / Record (the audio library is not loaded)
	pub no_audio: bool,
	/// --fake-save[=ok|fail]: Save to Striso goes through every step except the drive
	pub fake_save: Option<FakeSave>,
	pub reduced_motion: bool,
	/// Virtual: a firmware build's striso_virtual (--virtual-lib=PATH, else STRISO_VIRTUAL_LIB or
	/// the one found).
	pub virtual_lib: Option<PathBuf>,
	/// --hidden: no window at all (also --board-smoke)
	pub hidden: bool,
	/// --offscreen: the real window, out of sight and not focused
	pub offscreen: bool,
	/// --smoke=<s>: a smoke line, then quit after s seconds
	pub smoke: Option<f64>,
	/// --board-smoke[=<s>]: the real board's check, at most s seconds (default 20); hidden, no
	/// audio, USB on
	pub board_smoke: Option<f64>,
}

impl AppOptions {
	/// The options of the command line; an error for an option it doesn't know or a value an option
	/// doesn't take (a mistyped --no-audio must not open the audio devices). macOS's `-psn_*`
	/// (a process serial number the Finder may add) is not ours and passes.
	pub fn parse<S: AsRef<str>>(args: &[S]) -> Result<Self, String> {
		fn secs(a: &str, v: &str) -> Result<f64, String> {
			v.parse::<f64>().ok().filter(|s| s.is_finite() && *s > 0.0).ok_or_else(|| format!("{a}: takes a number of seconds"))
		}
		let mut o = AppOptions::default();
		for a in args.iter().map(AsRef::as_ref) {
			let (flag, value) = match a.split_once('=') {
				Some((f, v)) => (f, Some(v)),
				None => (a, None),
			};
			match (flag, value) {
				("--virtual", None) => o.virtual_first = true,
				("--no-usb", None) => o.no_usb = true,
				("--no-audio", None) => o.no_audio = true,
				("--reduced-motion", None) => o.reduced_motion = true,
				("--hidden", None) => o.hidden = true,
				("--offscreen", None) => o.offscreen = true,
				("--fake-save", None) => o.fake_save = Some(FakeSave::Ok),
				("--fake-save", Some(v)) => {
					o.fake_save = Some(FakeSave::parse(v).ok_or_else(|| format!("{a}: --fake-save takes ok or fail"))?)
				}
				("--virtual-lib", Some(v)) if !v.is_empty() => o.virtual_lib = Some(PathBuf::from(v)),
				("--smoke", Some(v)) => o.smoke = Some(secs(a, v)?),
				("--board-smoke", None) => o.board_smoke = Some(20.0),
				("--board-smoke", Some(v)) => o.board_smoke = Some(secs(a, v)?),
				_ if a.starts_with("-psn_") => {}
				_ => return Err(format!("{a}: not an option of Striso Live")),
			}
		}
		if o.board_smoke.is_some() {
			// the board's check: never the user's audio devices, never Virtual instead of the board
			o.hidden = true;
			o.no_audio = true;
			o.no_usb = false;
		}
		Ok(o)
	}
}
