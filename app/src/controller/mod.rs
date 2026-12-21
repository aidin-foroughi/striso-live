//! Striso Live's state and behaviour: connection (with the reconnect rules), voices, parameters
//! with undo, mutate and morph, user presets, synth load, key and harmony, the key equalizer,
//! saving touch settings to the board, the settings overlay and the console. The screens only
//! show this and call into it.
//!
//! It runs on `striso_proto::rt` (the Rt it is given): the same under GPUI's executor, fake time
//! (tests) and real time (the tests on the virtual board). The UI listens to its signals:
//! - [`AppController::changed`]: anything the screens show;
//! - `audio_state` (Through PC's state and choices), `audio_levels` (levels, ~20 times a second),
//!   `values` (parameter values), `stats` (120 ms readouts), `toasts_changed`, `morph_pulse`,
//!   `live_changed` (a stream message from the board: the board view repaints), and the log's
//!   (`crate::app_log::app_log().changed`).
//!
//! It reads its state through [`AppController::st`] (a `Ref` of [`St`]), the parameters through
//! [`AppController::sound`], the live state through [`AppController::live`], the morph pad through
//! [`AppController::morph`], the chord readout through [`AppController::harmony`]: never hold one of
//! those across a call into the controller.
mod board_ops;
mod builds;
mod host;
mod sound;
pub mod types;

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use live_core::harmony::{MusicKey, make_key, scale_def};
use live_core::live_state::LiveState;
use live_core::params::{Preset, Random, parse_preset_file};
use serde_json::Value;
use striso_audio::{AudioBackend, AudioPrefs, AudioRoute, MidiBackend, MidiInputs, MidiInputsOptions, ThroughPc, ThroughPcOptions};
use striso_proto::board_state::{BoardState, HeroKnobs, SettingsLayout};
use striso_proto::client::StrisoClient;
use striso_proto::dials::DialInfo;
use striso_proto::layout::{KeyLayout, parse_key_layout};
use striso_proto::modules::ModuleSlot;
use striso_proto::playable::PlayableBoard;
use striso_proto::presets::{BoardPreset, OpenReport, PresetList};
use striso_proto::protocol::{LoadReading, Target, VersionInfo, VoiceEntry};
use striso_proto::rt::{Rt, Signal, Subscription, Task};
use striso_proto::tuning::TuningInfo;
use striso_proto::voice_keys::{VoiceKeySlot, VoiceKeys};

pub use self::board_ops::SettingsVoice;
pub use self::builds::BuildProbe;
pub use self::types::*;
use crate::app_log::{LogKind, app_log};
use crate::engine_library::EnginePackage;
use crate::firmware_library::{FirmwareBuild, build_of, find_firmware_builds};
use crate::harmony_tracker::HarmonyTracker;
use crate::morph_model::MorphModel;
use crate::params_model::{Effects, MutateScope, ParamsModel};
use crate::session::board::BoardCapabilities;
use crate::session::session::{RECONNECT_DELAY, Session, UsbBackend, UsbIntent};
use crate::session::sound_routing::SoundRouting;
use crate::session::{FailKind, IdleWhy, Mode, RebootWhy, SessionState};
use crate::store::Store;
use crate::virtual_support::{VirtualRuntimeHandle, VirtualStrisoRuntime};
use live_core::app_home::app_support_dir;

/// The engine slots' last word: what the last install or erase came to, and whether it went wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleNote {
	pub text: String,
	pub error: bool,
}

/// The last preset opened and what the board said it did with it.
#[derive(Clone, Debug, PartialEq)]
pub struct LastOpen {
	pub preset: BoardPreset,
	pub report: OpenReport,
}

/// The controller's state, as the screens read it.
pub struct St {
	pub saving: bool,
	pub lists_loading: bool,
	pub version: Option<VersionInfo>,
	/// The Striso's firmware as it reported it the last time it was connected in this run (the
	/// build list marks the build that matches it; a too-old Striso's problem names it).
	pub striso_version: Option<VersionInfo>,
	/// What every key does with Settings held, as the board lists it (StcX).
	pub settings_layout: SettingsLayout,
	/// The voice keys as the board reports them (Stca): which engine is on which key, and the
	/// config edits a save needs to keep them. Empty until the board answered.
	pub voice_keys: VoiceKeys,
	/// The current voice's hero knobs as the board names them (StcH).
	pub heroes: Option<HeroKnobs>,
	/// The board's state as it last reported it (StcY), and its change counter (Stcy).
	pub board_state: Option<BoardState>,
	state_count: Option<i64>,
	state_busy: bool,
	pub banner: Option<Banner>,
	/// connect +ms for each step of the last connect (the console)
	pub trace: Option<BTreeMap<String, i64>>,
	trace_t0: Option<Duration>,

	// voices and parameters
	pub voices: Vec<VoiceEntry>,
	pub current: i32,
	pub voice_name: String,
	pub last_sound: Option<String>,
	pub pending_voice: i32,

	// load
	pub load_hist: Vec<LoadReading>,
	pub load: Option<LoadReading>,
	load_misses: u32,
	load_busy: bool,
	pub load_na: bool,

	// view state
	pub names: Names,
	pub colour: KeyColour,
	pub pitch_ref: PitchRef,
	pub key_root: i32,
	pub key_scale: String,
	pub current_key: Option<MusicKey>,
	pub settings_on: bool,
	pub settings_selected: i32,
	pub hover: i32,
	pub hover_control: i32,
	pub wave_t: f64,

	// key equalizer
	pub eq_on: bool,
	pub eq_follow: bool,
	pub eq_selected: i32,
	pub eq_since_t: f64,
	pub eq_median: Option<f64>,
	pub eq_meter_reset: u64,

	pub save_status: SaveStatus,

	// presets (your sounds) and morph corners
	pub presets: Vec<Preset>,
	morph_store: serde_json::Map<String, Value>,

	// the firmware builds (docs/flows.md 5)
	/// What played before the current setup, for the ⇄ swap (this run only), and what plays (or
	/// played last): a build that did not load counts for neither.
	pub previous_setup: Option<VirtualSetup>,
	played_setup: Option<VirtualSetup>,
	/// The firmware folder's builds and the engine library as the last look at the disk found them
	/// (refresh_library: away from this thread), and what each build's probe said.
	builds: Vec<FirmwareBuild>,
	engines: Vec<EnginePackage>,
	probes: BTreeMap<PathBuf, BuildProbe>,
	/// The last library scan started (refresh_library): only its result is kept.
	library_scan: u64,
	/// A build's install under way (install_and_use_firmware): one at a time.
	installing_build: bool,

	// engine slots
	/// The slots of the board that plays, as its firmware listed them (Stco); None: nothing plays,
	/// or its firmware has no engine slots.
	pub module_slots: Option<Vec<ModuleSlot>>,
	/// An install under way (the firmware's progress), else None.
	pub module_upload: Option<ModuleUpload>,
	pub module_note: Option<ModuleNote>,
	erasing: bool,

	// tuning
	/// The tuning as the board last reported it; None before its first reply.
	pub tuning: Option<TuningInfo>,
	tuning_suggested: bool,
	tuning_busy: bool,

	// voice keys
	/// The key and what it held before the last put_on_key (for Undo); None after none.
	pub last_voice_key_undo: Option<(i32, VoiceKeySlot)>,

	// dials, MIDI monitor, the led
	/// The dials the board lets the console set, with their ranges, as it lists them (StcT 255);
	/// None: not read yet, or no reply.
	pub dials: Option<Vec<DialInfo>>,
	/// The board's MIDI monitor is on: every MIDI message the firmware gets is logged.
	pub midi_monitor: bool,
	/// When the indicator led was last made to pulse by an app action (ms, app clock).
	pub led_pulse_t: f64,

	// tabs
	pub tab: AppTab,
	pub morph_open: bool,

	// board presets
	/// The board's presets as it last listed them (StcJ); None: not read yet, or no reply.
	pub board_presets: Option<PresetList>,
	/// The last preset opened and what the board said it did with it; it goes when the board plays
	/// another voice.
	pub last_open: Option<LastOpen>,
	pub preset_busy: bool,

	// stage, console, shortcuts
	pub stage: bool,
	pub console_open: bool,
	pub shortcuts_open: bool,

	// readouts
	last_stats: f64,
	last_rx: u64,
	last_rx_t: f64,

	disposed: bool,
	toast_id: u64,
}

impl St {
	fn new() -> Self {
		Self {
			saving: false,
			lists_loading: false,
			version: None,
			striso_version: None,
			settings_layout: SettingsLayout::empty(),
			voice_keys: VoiceKeys::empty(),
			heroes: None,
			board_state: None,
			state_count: None,
			state_busy: false,
			banner: None,
			trace: None,
			trace_t0: None,
			voices: Vec::new(),
			current: -1,
			voice_name: String::new(),
			last_sound: None,
			pending_voice: -1,
			load_hist: Vec::new(),
			load: None,
			load_misses: 0,
			load_busy: false,
			load_na: false,
			names: Names::Octave,
			colour: KeyColour::Off,
			pitch_ref: PitchRef::Absolute,
			key_root: 0,
			key_scale: "off".into(),
			current_key: None,
			settings_on: false,
			settings_selected: -1,
			hover: -1,
			hover_control: -1,
			wave_t: -1e9,
			eq_on: false,
			eq_follow: true,
			eq_selected: -1,
			eq_since_t: 0.0,
			eq_median: None,
			eq_meter_reset: 0,
			save_status: SaveStatus::default(),
			presets: Vec::new(),
			morph_store: serde_json::Map::new(),
			previous_setup: None,
			played_setup: None,
			builds: Vec::new(),
			engines: Vec::new(),
			probes: BTreeMap::new(),
			library_scan: 0,
			installing_build: false,
			module_slots: None,
			module_upload: None,
			module_note: None,
			erasing: false,
			tuning: None,
			tuning_suggested: false,
			tuning_busy: false,
			last_voice_key_undo: None,
			dials: None,
			midi_monitor: false,
			led_pulse_t: -1e9,
			tab: AppTab::Play,
			morph_open: false,
			board_presets: None,
			last_open: None,
			preset_busy: false,
			stage: false,
			console_open: false,
			shortcuts_open: false,
			last_stats: 0.0,
			last_rx: 0,
			last_rx_t: 0.0,
			disposed: false,
			toast_id: 0,
		}
	}
}

/// A key pressed or released on the board, seen by the live state (handled after its update).
#[derive(Clone, Copy, Debug)]
enum KeyEvent {
	Press(i32),
	Release,
}

/// What the app is built from: the run's options, its settings, USB, the audio library.
pub struct AppDeps {
	pub rt: Rt,
	pub options: AppOptions,
	pub store: Rc<Store>,
	pub usb: Option<Rc<dyn UsbBackend>>,
	pub audio_backend: Option<Rc<dyn AudioBackend>>,
	pub midi_backend: Option<Rc<dyn MidiBackend>>,
	/// Where Save to Striso backs up the board's settings (default: <app data>/backups).
	pub backup_dir: Option<PathBuf>,
	/// Mutate's random source (tests give a seeded one).
	pub random: Option<Random>,
}

impl AppDeps {
	pub fn new(rt: Rt, options: AppOptions, store: Rc<Store>) -> Self {
		Self { rt, options, store, usb: None, audio_backend: None, midi_backend: None, backup_dir: None, random: None }
	}
}

pub struct AppController {
	pub rt: Rt,
	pub options: AppOptions,
	pub store: Rc<Store>,
	pub usb: Option<Rc<dyn UsbBackend>>,
	pub backup_dir: PathBuf,
	/// The audio engine: Through PC and Record in Striso mode, the virtual Striso's output in
	/// Virtual. What it opens is the session's decision (SoundRouting), never a toggle's alone.
	pub audio: ThroughPc,
	/// MIDI inputs for the virtual Striso (None without the native library).
	pub midi: Option<MidiInputs>,
	/// The connection: its state machine, the board, the pollers (session/session.rs).
	pub session: Rc<Session>,
	/// The audio route, the virtual board's clock, MIDI into the virtual Striso.
	pub routing: Rc<SoundRouting>,
	/// The virtual Striso (the striso_virtual library chosen).
	pub virtual_rt: Rc<VirtualStrisoRuntime>,
	/// The firmware folder in the app data: a folder per build (None with a memory store).
	pub firmware_dir: Option<PathBuf>,
	/// The engine library in the app data: the packages to put on a board (None with a memory
	/// store).
	pub engine_dir: Option<PathBuf>,

	/// anything the screens show changed (notifyListeners)
	pub changed: Signal<()>,
	/// Through PC's state and choices changed (toggle, status line, pickers).
	pub audio_state: Signal<()>,
	/// About 20 times a second while audio runs: levels, latency, the recording's time.
	pub audio_levels: Signal<()>,
	/// Parameter values changed (knobs, sliders, readouts).
	pub values: Signal<()>,
	/// 120 ms readouts: stats, probe, diagnostics, live meter text.
	pub stats: Signal<()>,
	pub toasts_changed: Signal<()>,
	/// The morph pad moved or changed.
	pub morph_pulse: Signal<()>,
	/// A stream message from the board (keys, controls, motion): the board view repaints.
	pub live_changed: Signal<()>,

	st: RefCell<St>,
	sound: RefCell<ParamsModel>,
	morph: RefCell<MorphModel>,
	live: RefCell<LiveState>,
	harmony: RefCell<HarmonyTracker>,
	toasts: RefCell<Vec<ToastMsg>>,
	key_events: Rc<RefCell<Vec<KeyEvent>>>,
	/// the morph pad's "include the effects", as it was at its last frame (read while the pad is busy)
	morph_fx: Cell<bool>,
	/// one voice change at a time
	voice_lock: futures::lock::Mutex<()>,
	confirm_timer: RefCell<Option<Task<()>>>,
	/// the voice whose edits are kept when it fires, and the timer
	edits_timer: RefCell<Option<(String, Task<()>)>>,
	subs: RefCell<Vec<Subscription>>,
	/// the listeners on the board's console (its errors, text, restreams), for as long as it plays
	board_subs: RefCell<Vec<Subscription>>,
	me: Weak<AppController>,
}

impl AppController {
	pub fn new(d: AppDeps) -> Rc<Self> {
		let AppDeps { rt, options, store, usb, audio_backend, midi_backend, backup_dir, random } = d;
		// a store in memory (tests, screenshots) never writes into this computer's app data: its
		// backups go to a temporary folder of this process
		let backup_dir = backup_dir.unwrap_or_else(|| match store.path {
			Some(_) => app_support_dir().join("backups"),
			None => std::env::temp_dir().join(format!("striso-live-backups-{}", std::process::id())),
		});
		let data_dir = store.dir();
		let firmware_dir = data_dir.as_ref().map(|d| d.join("firmware"));
		let engine_dir = data_dir.as_ref().map(|d| d.join("engines"));
		let virtual_dir = data_dir.as_ref().map(|d| d.join("virtual"));
		if let Some(v) = &virtual_dir {
			let _ = std::fs::create_dir_all(v);
		}
		let ctl = Rc::new_cyclic(|me: &Weak<AppController>| {
			let audio_json = store.raw(AudioPrefs::STORE_KEY).unwrap_or(Value::Null);
			let w = me.clone();
			let store_ = store.clone();
			let w3 = me.clone();
			let audio = ThroughPc::new(ThroughPcOptions {
				backend: audio_backend.clone(),
				prefs: AudioPrefs::from_json(&audio_json),
				board_on_usb: Some(Box::new(move || {
					w.upgrade().is_some_and(|c| c.session.board().is_some_and(|b| b.caps().usb) || c.session.last_present() == Some(true))
				})),
				on_prefs: Some(Box::new(move |p: &AudioPrefs| {
					store_.set(AudioPrefs::STORE_KEY, p.to_json());
				})),
				log: Some(Box::new(|s: &str| app_log().info(s))),
				warn: Some(Box::new(move |s: &str| {
					if let Some(c) = w3.upgrade() {
						c.toast(s, "warn");
					}
				})),
				route: AudioRoute::Off,
				rt: Some(rt.clone()),
				..ThroughPcOptions::default()
			});
			let midi = midi_backend.clone().map(|mb| {
				let st2 = store.clone();
				let o = MidiInputsOptions {
					on_prefs: Some(Box::new(move |j: &Value| {
						st2.set("midi", j.clone());
					})),
					log: Some(Box::new(|s: &str| app_log().info(s))),
					rt: Some(rt.clone()),
					..MidiInputsOptions::default()
				};
				MidiInputs::from_json(mb, &store.raw("midi").unwrap_or(Value::Null), o)
			});
			let chosen = store.get_str("virtualLib").map(PathBuf::from).filter(|p| p.exists());
			let lib_path: Option<PathBuf> = options
				.virtual_lib
				.clone()
				.or(chosen)
				.or_else(|| std::env::var("STRISO_VIRTUAL_LIB").ok().filter(|s| !s.is_empty()).map(PathBuf::from))
				.or_else(|| find_firmware_builds(firmware_dir.as_deref()).first().map(|b| b.path.clone()));
			let virtual_rt = Rc::new(VirtualStrisoRuntime::new(
				rt.clone(),
				lib_path.as_deref(),
				lib_path.as_deref().map(|p| build_of(p).title()),
				virtual_dir.as_ref().map(|d| d.join("flash.bin")),
				virtual_dir.as_ref().map(|d| d.join("module_store.bin")),
				|s| app_log().info(s),
			));
			let host: Weak<dyn crate::session::session::SessionHost> = me.clone();
			let session = Session::new(
				rt.clone(),
				host,
				store.clone(),
				if options.no_usb { None } else { usb.clone() },
				Some(Rc::new(VirtualRuntimeHandle(virtual_rt.clone()))),
			);
			let routing = SoundRouting::new(audio.clone(), session.resources.clone(), midi.clone());
			let random = random.unwrap_or_else(Random::from_time);
			AppController {
				rt: rt.clone(),
				options: options.clone(),
				store: store.clone(),
				usb: usb.clone(),
				backup_dir,
				audio,
				midi,
				session,
				routing,
				virtual_rt,
				firmware_dir,
				engine_dir,
				changed: Signal::new(),
				audio_state: Signal::new(),
				audio_levels: Signal::new(),
				values: Signal::new(),
				stats: Signal::new(),
				toasts_changed: Signal::new(),
				morph_pulse: Signal::new(),
				live_changed: Signal::new(),
				st: RefCell::new(St::new()),
				sound: RefCell::new(ParamsModel::new(random)),
				morph: RefCell::new(MorphModel::default()),
				live: RefCell::new(LiveState::new(None)),
				harmony: RefCell::new(HarmonyTracker::default()),
				toasts: RefCell::new(Vec::new()),
				key_events: Rc::new(RefCell::new(Vec::new())),
				morph_fx: Cell::new(true),
				voice_lock: futures::lock::Mutex::new(()),
				confirm_timer: RefCell::new(None),
				edits_timer: RefCell::new(None),
				subs: RefCell::new(Vec::new()),
				board_subs: RefCell::new(Vec::new()),
				me: me.clone(),
			}
		});
		ctl.wire();
		ctl
	}

	/// The listeners between the parts, once the controller exists.
	fn wire(self: &Rc<Self>) {
		self.load_prefs();
		if let Some(note) = AudioPrefs::repair_note(&self.store.raw(AudioPrefs::STORE_KEY).unwrap_or(Value::Null)) {
			self.log(&note);
			self.store.set(AudioPrefs::STORE_KEY, self.audio.prefs().to_json()); // once: saved as the current version
		}
		let mut subs = Vec::new();
		let w = self.me.clone();
		subs.push(self.audio.add_listener(move |_| {
			if let Some(c) = w.upgrade() {
				c.routing.audio_changed();
				c.audio_state.ping();
			}
		}));
		let w = self.me.clone();
		subs.push(self.audio.add_level_listener(move |_| {
			if let Some(c) = w.upgrade() {
				c.audio_levels.ping();
			}
		}));
		if let Some(m) = &self.midi {
			let w = self.me.clone();
			subs.push(m.add_listener(move |_| {
				if let Some(c) = w.upgrade() {
					c.audio_state.ping();
				}
			}));
		}
		let w = self.me.clone();
		self.virtual_rt.set_on_changed(move || {
			if let Some(c) = w.upgrade() {
				c.route();
			}
		});
		{
			let mut live = self.live.borrow_mut();
			let q = self.key_events.clone();
			live.press_listeners.push(Box::new(move |id, _| q.borrow_mut().push(KeyEvent::Press(id))));
			let q = self.key_events.clone();
			live.release_listeners.push(Box::new(move |_, _| q.borrow_mut().push(KeyEvent::Release)));
		}
		*self.subs.borrow_mut() = subs;
	}

	fn me(&self) -> Rc<AppController> {
		self.me.upgrade().expect("the controller")
	}

	// the state, as the screens read it -------------------------------------------------------

	pub fn st(&self) -> Ref<'_, St> {
		self.st.borrow()
	}

	fn st_mut(&self) -> RefMut<'_, St> {
		self.st.borrow_mut()
	}

	/// The live parameters with undo, A/B, Mutate (params_model.rs).
	pub fn sound(&self) -> Ref<'_, ParamsModel> {
		self.sound.borrow()
	}

	/// The live state of the board (keys, controls, motion) and its key layout.
	pub fn live(&self) -> Ref<'_, LiveState> {
		self.live.borrow()
	}

	pub fn morph(&self) -> Ref<'_, MorphModel> {
		self.morph.borrow()
	}

	pub fn harmony(&self) -> Ref<'_, HarmonyTracker> {
		self.harmony.borrow()
	}

	pub fn toasts(&self) -> Vec<ToastMsg> {
		self.toasts.borrow().clone()
	}

	/// The board's keys as it last reported them (StcG; remembered from the last board until one
	/// reports): None before any board has, then the board view draws no keys.
	pub fn key_layout(&self) -> Option<KeyLayout> {
		self.live.borrow().layout().cloned()
	}

	/// Milliseconds since the app started (the runtime's clock): the one clock for the live state
	/// and the animation.
	pub fn clock_ms(&self) -> f64 {
		self.rt.now().as_secs_f64() * 1000.0
	}

	fn notify(&self) {
		if !self.st.borrow().disposed {
			self.changed.ping();
		}
	}

	/// Tell the screens that something changed.
	pub fn ping(&self) {
		self.notify();
	}

	// ---------------------------------------------------------------------------------- lifecycle

	fn load_prefs(&self) {
		// the last board's key layout (its StcG reply as it sent it), for the picture until a board reports
		if let Some(Value::Array(kl)) = self.store.raw("keyLayout") {
			let lines: Vec<String> = kl.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
			self.live.borrow_mut().set_layout(parse_key_layout(&lines));
		}
		let mut st = self.st.borrow_mut();
		st.names = self.store.get_str("names").and_then(|n| Names::from_name(&n)).unwrap_or(Names::Octave);
		st.colour = self.store.get_str("colour").and_then(|n| KeyColour::from_name(&n)).unwrap_or(KeyColour::Off);
		st.pitch_ref = self.store.get_str("pitchRef").and_then(|n| PitchRef::from_name(&n)).unwrap_or(PitchRef::Absolute);
		match self.store.raw("key") {
			Some(Value::Object(k)) => {
				st.key_root = k.get("root").and_then(Value::as_f64).map(|x| x as i32).unwrap_or(0);
				st.key_scale = k.get("scale").and_then(Value::as_str).unwrap_or("off").to_string();
				if st.key_scale != "off" && scale_def(&st.key_scale).is_none() {
					st.key_scale = "off".into();
				}
			}
			_ => {
				if self.options.virtual_first {
					st.key_scale = "major".into();
				}
			}
		}
		st.current_key = make_key(st.key_root, &st.key_scale);
		self.harmony.borrow_mut().key = st.current_key.clone();
		if let Some(Value::Object(eq)) = self.store.raw("eq") {
			st.eq_on = eq.get("on") == Some(&Value::Bool(true));
			st.eq_follow = eq.get("follow") != Some(&Value::Bool(false));
		}
		st.settings_on = self.store.get_bool("settingsOverlay").unwrap_or(false);
		st.tab = self.store.get_str("tab").and_then(|t| AppTab::from_name(&t)).unwrap_or(AppTab::Play);
		st.morph_open = self.store.get_bool("morphOpen").unwrap_or(false);
		if let Some(ps @ Value::Array(_)) = self.store.raw("presets") {
			st.presets = parse_preset_file(&ps.to_string()).presets;
		}
		if let Some(Value::Object(ms)) = self.store.raw("morph") {
			st.morph_store = ms;
		}
	}

	/// What the user left the Striso as; None: never chosen.
	pub fn intent(&self) -> Option<UsbIntent> {
		self.session.intent()
	}

	/// At start: what the user left on (the Striso connected, or Virtual), else nothing.
	pub async fn start(&self) {
		if let Some(p) = &self.store.problem {
			self.toast(p, "err");
		}
		self.audio.start();
		// (the builds probed meanwhile: the board's connect doesn't wait for them)
		self.refresh_library_soon();
		self.session.start(self.options.virtual_first).await;
	}

	pub fn dispose(&self) {
		self.st.borrow_mut().disposed = true;
		self.confirm_timer.borrow_mut().take();
		self.edits_timer.borrow_mut().take();
		self.routing.dispose();
		let s = self.session.clone();
		self.rt.spawn(async move { s.dispose().await }).detach();
		if let Some(m) = &self.midi {
			m.dispose();
		}
		self.audio.dispose();
		if let Some(u) = self.usb.clone() {
			self.rt.spawn(async move { u.dispose().await }).detach();
		}
	}

	/// Let go of everything before the window closes.
	pub async fn shutdown(&self) {
		let s = self.session.clone();
		let _ = self.rt.timeout(Duration::from_secs(3), async move { s.disconnect(IdleWhy::Start).await }).await;
		self.routing.dispose();
		if let Some(m) = &self.midi {
			m.dispose();
		}
		self.audio.dispose(); // finishes a recording's file, closes the audio devices
		if let Some(u) = &self.usb {
			u.dispose().await;
		}
	}

	// ------------------------------------------------------------------- status, banner, toasts, log

	pub fn log(&self, text: &str) {
		app_log().add(text, LogKind::Info);
	}

	pub fn log_kind(&self, text: &str, kind: LogKind) {
		app_log().add(text, kind);
	}

	pub fn show_banner(&self, text: &str, info: bool) {
		self.st_mut().banner = Some(Banner { text: text.to_string(), info });
		app_log().add(text, LogKind::Err);
		self.notify();
	}

	pub fn hide_banner(&self) {
		if self.st_mut().banner.take().is_none() {
			return;
		}
		self.notify();
	}

	/// A toast: kind "" (plain), "warn" or "error".
	pub fn toast(&self, text: &str, kind: &str) {
		self.toast_with(text, ToastKind::of(kind), None, None);
	}

	/// A toast with an action button.
	pub fn toast_action(&self, text: &str, action: &str, on_action: Rc<dyn Fn()>) {
		self.toast_with(text, ToastKind::Plain, Some(action.to_string()), Some(on_action));
	}

	fn toast_with(&self, text: &str, kind: ToastKind, action: Option<String>, on_action: Option<Rc<dyn Fn()>>) {
		let id = {
			let mut st = self.st_mut();
			st.toast_id += 1;
			st.toast_id
		};
		let long = kind == ToastKind::Error || action.is_some();
		{
			let mut t = self.toasts.borrow_mut();
			t.push(ToastMsg { id, text: text.to_string(), kind, action, on_action });
			let n = t.len();
			if n > 4 {
				t.drain(0..n - 4);
			}
		}
		self.toasts_changed.ping();
		let w = self.me.clone();
		self.rt
			.timer(Duration::from_millis(if long { 6000 } else { 2600 }), move || {
				if let Some(c) = w.upgrade() {
					c.dismiss_toast(id);
				}
			})
			.detach();
	}

	pub fn dismiss_toast(&self, id: u64) {
		if self.st.borrow().disposed {
			return;
		}
		self.toasts.borrow_mut().retain(|t| t.id != id);
		self.toasts_changed.ping();
	}

	fn trace(&self, label: &str, start: bool) {
		let now = self.rt.now();
		let ms = {
			let mut st = self.st_mut();
			if start || st.trace_t0.is_none() {
				st.trace_t0 = Some(now);
				st.trace = Some(BTreeMap::new());
			}
			let ms = now.saturating_sub(st.trace_t0.unwrap_or(now)).as_millis() as i64;
			if let Some(t) = st.trace.as_mut() {
				t.insert(label.to_string(), ms);
			}
			ms
		};
		self.log(&format!("connect +{ms} ms: {label}"));
	}

	// ------------------------------------------------------------------------------- the session

	pub fn state(&self) -> SessionState {
		self.session.state()
	}

	/// The mode of the session (connecting, live, rebooting, failed), or None when idle.
	pub fn mode(&self) -> Option<Mode> {
		self.session.mode()
	}

	/// What the board that plays can do (None: none plays).
	pub fn caps(&self) -> Option<&'static BoardCapabilities> {
		self.session.board().map(|b| b.caps())
	}

	/// The line under the header while the computer's output plays to Bluetooth (Virtual, or the
	/// Striso Through PC): None otherwise.
	pub fn output_notice(&self) -> Option<&'static str> {
		let c = self.caps()?;
		if !self.state().live() || !self.audio.core().output_bluetooth() {
			return None;
		}
		if !c.usb || self.audio.through() { Some(striso_audio::BLUETOOTH_NOTICE) } else { None }
	}

	/// The instrument that plays (or is starting, or restarts): what the header's control fills.
	/// None when nothing does, a failed one included.
	pub fn playing(&self) -> Option<Mode> {
		match self.state() {
			SessionState::Connecting { mode, .. } | SessionState::Live { mode } | SessionState::Rebooting { mode, .. } => Some(mode),
			_ => None,
		}
	}

	/// The console of the active board.
	pub fn client(&self) -> Option<Rc<StrisoClient>> {
		self.session.client()
	}

	fn is_client(&self, c: &Rc<StrisoClient>) -> bool {
		self.client().is_some_and(|x| Rc::ptr_eq(&x, c))
	}

	pub fn connecting(&self) -> bool {
		self.state().is_connecting()
	}

	pub fn reconnect_pending(&self) -> bool {
		self.state().is_waiting()
	}

	/// A session is up (the UI shows the board's things).
	pub fn connected(&self) -> bool {
		let s = self.state();
		self.client().is_some() && (s.live() || s.is_connecting())
	}

	/// The app may send to the board: the session is live. Every control that acts on the board
	/// checks this; without it they do nothing and say so.
	pub fn can_send(&self) -> bool {
		self.client().is_some() && self.state().live()
	}

	/// What a control that sends to the board says while it cannot.
	pub fn send_hint(&self) -> &'static str {
		if self.connecting() { "Connecting…" } else { "Connect to switch this from the app" }
	}

	/// A Striso is on USB (from the last probe).
	pub fn board_present(&self) -> bool {
		self.session.last_present() == Some(true)
	}

	/// The connection was lost (unplugged or a USB error), not ended by the user.
	pub fn lost(&self) -> bool {
		self.state().lost()
	}

	pub fn led_on(&self) -> bool {
		self.connected()
	}

	/// The status dot, from the state.
	pub fn dot(&self) -> Dot {
		match self.state() {
			SessionState::Live { mode: Mode::Virtual } => Dot::Virtual,
			SessionState::Live { .. } => Dot::On,
			SessionState::Connecting { .. } | SessionState::Waiting { .. } | SessionState::Rebooting { .. } => Dot::Busy,
			SessionState::Failed { kind: FailKind::Busy, .. } => Dot::Busy,
			_ => Dot::Off,
		}
	}

	/// The status in a few words, from the state (docs/flows.md 3).
	pub fn status(&self) -> String {
		let delay = RECONNECT_DELAY.as_secs();
		match self.state() {
			SessionState::Idle { why: IdleWhy::Unplugged, .. } => "Unplugged".into(),
			SessionState::Idle { why: IdleWhy::Lost, .. } => "Connection lost".into(),
			SessionState::Idle { why: IdleWhy::User, .. } => "Disconnected".into(),
			SessionState::Idle { why: IdleWhy::Stopped, .. } => "Stopped".into(),
			SessionState::Idle { why: IdleWhy::ModeSwitch, .. } => "Switching…".into(),
			SessionState::Idle { .. } => if self.board_present() { "Striso found" } else { "Not connected" }.into(),
			SessionState::Waiting { why, .. } if why.starts_with("Board busy") => "Striso busy · trying again".into(),
			SessionState::Waiting { .. } => format!("Striso found · connecting in {delay} s"),
			SessionState::Connecting { mode: Mode::Virtual, .. } => "Starting Virtual…".into(),
			SessionState::Connecting { .. } => "Connecting…".into(),
			SessionState::Live { mode: Mode::Striso } => {
				if self.st().lists_loading { "Connected · reading parameters" } else { "Connected" }.into()
			}
			SessionState::Live { .. } => self.virtual_rt.label(),
			SessionState::Rebooting { mode: Mode::Virtual, why: RebootWhy::Reset } => "Virtual restarts…".into(),
			SessionState::Rebooting { .. } => "Saving to the Striso…".into(),
			SessionState::Failed { .. } => self.problem().map(|p| p.title).unwrap_or_else(|| "Not connected".into()),
		}
	}

	/// The sound line: what makes the sound and where it is heard.
	pub fn sound_line(&self) -> String {
		let s = self.state();
		let out = || self.audio.core().output_device().map(|d| d.name.clone()).unwrap_or_else(|| "the default output".into());
		if s.mode() == Some(Mode::Virtual) && !s.is_failed() {
			let input = self.input_line();
			return match self.routing.silent_why() {
				Some(why) => format!("{} · No sound: {why}{input}", self.virtual_rt.label()),
				None => format!("{} → {}{input}", self.virtual_rt.label(), out()),
			};
		}
		if s == (SessionState::Live { mode: Mode::Striso }) {
			if !self.audio.through() {
				return "Striso · heard from its jack".into();
			}
			return if self.audio.playing() {
				format!("Striso · Through PC → {}", out())
			} else {
				format!("Striso · Through PC: {}", self.audio.message())
			};
		}
		String::new()
	}

	/// The header's one line: the sound line while a session plays, else the status.
	pub fn status_line(&self) -> String {
		let l = self.sound_line();
		if !l.is_empty() && self.state().live() { l } else { self.status() }
	}

	fn input_line(&self) -> String {
		let Some(m) = &self.midi else { return " · input: on-screen".into() };
		let open: Vec<String> = m
			.devices()
			.into_iter()
			.filter(|d| d.state == striso_audio::MidiInputState::Open)
			.map(|d| if d.midi2 { format!("{} (MIDI 2.0)", d.name) } else { d.name })
			.collect();
		if open.is_empty() { " · input: on-screen".into() } else { format!(" · input: {}", open.join(", ")) }
	}

	// the start screen and the problems -----------------------------------------------------------

	/// The start screen over the dimmed board (docs/flows.md 4 and 7): None while a session is up.
	pub fn invite(&self) -> Option<Invite> {
		if self.connected() {
			return None;
		}
		if let Some(p) = self.problem() {
			return Some(Invite::new(p.title, p.detail, &p.actions));
		}
		let delay = RECONNECT_DELAY.as_secs();
		Some(match self.state() {
			SessionState::Idle { why: IdleWhy::User, .. } => {
				Invite::new("Disconnected", "You let go of the Striso.", &[Fix::ConnectStriso, Fix::PlayVirtual])
			}
			SessionState::Idle { why: IdleWhy::Stopped, .. } => {
				Invite::new("Stopped", "Nothing plays.", &[Fix::ConnectStriso, Fix::PlayVirtual])
			}
			SessionState::Idle { why: IdleWhy::Unplugged, .. } => {
				Invite::new("Striso unplugged", "It reconnects by itself a few seconds after it is back.", &[Fix::PlayVirtual])
			}
			SessionState::Idle { why: IdleWhy::Lost, note } => {
				Invite::new("Connection lost", note.unwrap_or_default(), &[Fix::ConnectStriso, Fix::PlayVirtual])
			}
			SessionState::Idle { why: IdleWhy::ModeSwitch, .. } => Invite::busy("Switching…"),
			SessionState::Idle { .. } if self.board_present() => Invite::new("Striso found", "", &[]).with_busy("Connecting…"),
			SessionState::Idle { .. } => Invite::new(
				"Plug in your Striso",
				"It connects by itself. Or play Virtual: the Striso firmware on this computer.",
				&[Fix::PlayVirtual],
			),
			SessionState::Waiting { why, .. } if why.starts_with("Board busy") => {
				Invite::new("Your Striso is busy", "Another program holds it: trying again.", &[Fix::PlayVirtual])
					.with_busy("Trying again…")
			}
			SessionState::Waiting { .. } => {
				Invite::new("Striso found", "", &[Fix::ConnectNow, Fix::PlayVirtual]).with_busy(format!("Connecting in {delay} s…"))
			}
			SessionState::Connecting { mode: Mode::Striso, .. } => Invite::busy("Connecting to your Striso…"),
			SessionState::Connecting { .. } => Invite::busy("Starting Virtual…"),
			SessionState::Rebooting { mode: Mode::Virtual, why: RebootWhy::Reset } => Invite::busy("Virtual restarts…"),
			SessionState::Rebooting { .. } => Invite::busy("Saving to the Striso…"),
			_ => return None,
		})
	}

	/// The session's problem and its fix (docs/flows.md 7), while the state is Failed; else None.
	pub fn problem(&self) -> Option<Problem> {
		let SessionState::Failed { mode, kind, message } = self.state() else { return None };
		let title = self.virtual_rt.build_title().unwrap_or_else(|| "This build".into());
		use striso_virtual::LoadFailureKind as K;
		Some(match kind {
			FailKind::NoUsb => Problem::new("USB is off in this run", "The app was started with --no-usb.", &[Fix::PlayVirtual]),
			FailKind::NotBack => Problem::new(
				"The Striso did not come back",
				"Saved. Plug it in again, or connect it.",
				&[Fix::ConnectStriso, Fix::PlayVirtual],
			),
			FailKind::NotFound => {
				Problem::new("No Striso on USB", "Plug it in and switch it on; it connects by itself.", &[Fix::PlayVirtual])
			}
			FailKind::Busy => Problem::new(
				"Your Striso is busy",
				"Another program holds it: the striso tool, a flash tool. Close it, then connect.",
				&[Fix::ConnectStriso, Fix::PlayVirtual],
			),
			FailKind::NoDriver => Problem::new(
				"No driver for the Striso",
				if cfg!(windows) {
					"Interface 2 needs the WinUSB driver. Zadig sets it: Options › List all devices, Striso (Interface 2), WinUSB."
						.to_string()
				} else {
					message
				},
				&[Fix::ConnectStriso],
			),
			FailKind::NeedsUpdate => {
				if mode == Mode::Virtual {
					Problem::new(
						format!("{title} is too old for Striso Live"),
						format!(
							"It runs {}; Striso Live needs firmware {MIN_FIRMWARE} or newer (it reports its key layout, settings layout, state and hero knobs). Pick a newer build.",
							self.virtual_rt.version().unwrap_or_else(|| "an old firmware".into())
						),
						&[Fix::PickBuild],
					)
				} else {
					let fw = self.st().striso_version.as_ref().map(|v| v.fw.clone());
					match fw {
						None => Problem::new(
							"This Striso needs a firmware update",
							format!(
								"Striso Live needs firmware {MIN_FIRMWARE} or newer, and this Striso did not say which it runs. Flash a newer firmware, then plug it in again."
							),
							&[Fix::PlayVirtual],
						),
						Some(fw) => Problem::new(
							"This Striso needs a firmware update",
							format!(
								"Striso Live needs firmware {MIN_FIRMWARE} or newer (it reports its key layout, settings layout, state and hero knobs); this Striso runs {fw}. Flash a newer firmware, then plug it in again."
							),
							&[Fix::CopyVersion, Fix::PlayVirtual],
						),
					}
				}
			}
			FailKind::Library => match self.virtual_rt.failure() {
				None => {
					if self.virtual_rt.lib_path().is_none() && self.build_list().is_empty() {
						Problem::new(
							"No firmware builds for Virtual",
							"Install a release zip, or put a build in the firmware folder.",
							&[Fix::InstallBuild, Fix::OpenFolder],
						)
					} else {
						Problem::new("Virtual did not start", message, &[Fix::PlayVirtual, Fix::PickBuild])
					}
				}
				Some(f) => match f.kind {
					K::ApiMismatch => Problem::new(
						format!("{title} was built for another Striso Live"),
						format!(
							"Its C API is {}; this app speaks {}. Ask for a rebuild, or pick another build.",
							f.api.map(|a| a.to_string()).unwrap_or_default(),
							striso_virtual::SV_API_VERSION
						),
						&[Fix::PickBuild, Fix::OpenFolder],
					),
					K::NotLibrary => {
						Problem::new(format!("{title} is not a striso_virtual library"), f.message, &[Fix::PickBuild, Fix::OpenFolder])
					}
					K::RuntimeMissing => {
						Problem::new("Virtual needs the Microsoft C++ runtime", f.message, &[Fix::GetRuntime, Fix::PickBuild])
					}
					K::Quarantined => Problem::new(
						format!("macOS keeps {title} in quarantine"),
						"Downloaded files are quarantined and refused. Striso Live can clear it.",
						&[Fix::ClearQuarantine, Fix::PickBuild],
					),
					K::NotFound => Problem::new(
						format!("{title} is gone"),
						format!("Its library is no longer at {}.", f.path),
						&[Fix::PickBuild, Fix::OpenFolder],
					),
					K::Other => Problem::new("Virtual did not start", f.message, &[Fix::PlayVirtual, Fix::PickBuild]),
				},
			},
			FailKind::Other => {
				if mode == Mode::Virtual {
					Problem::new("Virtual did not start", message, &[Fix::PlayVirtual, Fix::PickBuild])
				} else {
					Problem::new("Could not connect", message, &[Fix::ConnectStriso, Fix::PlayVirtual])
				}
			}
		})
	}

	/// A fix the controller can do itself (the UI does the ones that need a dialog or a menu).
	pub async fn fix(&self, f: Fix) {
		match f {
			Fix::ConnectStriso | Fix::ConnectNow => self.user_connect().await,
			Fix::PlayVirtual => {
				self.play_virtual().await;
			}
			Fix::ClearQuarantine => {
				let Some(p) = self.virtual_rt.lib_path() else { return };
				let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
				if !crate::firmware_library::clear_quarantine(&dir, None) {
					self.toast("xattr could not clear the quarantine", "warn");
					return;
				}
				self.use_build(&p).await;
			}
			// the UI's
			Fix::PickBuild | Fix::InstallBuild | Fix::OpenFolder | Fix::CopyVersion | Fix::GetRuntime => {}
		}
	}

	// connect, stop, switch -------------------------------------------------------------------------

	/// The Striso, now (the header's Striso segment, Connect Striso, Connect now).
	pub async fn user_connect(&self) {
		if self.st().saving {
			return;
		}
		self.trace("click", true);
		self.session.connect(Mode::Striso, false).await;
	}

	/// Disconnect: everything ends; the Striso stays away until it is connected by hand (also
	/// Cancel while a connect waits).
	pub async fn user_disconnect(&self) {
		self.session.disconnect(IdleWhy::User).await;
	}

	/// Stop (Virtual): everything ends; nothing plays. The Striso's standing is untouched: one
	/// plugged in from now on connects by itself.
	pub async fn user_stop(&self) {
		self.session.disconnect(IdleWhy::Stopped).await;
	}

	/// Virtual on the build chosen (a Striso session ends first).
	pub async fn play_virtual(&self) -> bool {
		if self.st().saving {
			return false;
		}
		self.session.connect(Mode::Virtual, false).await
	}

	/// The header's instrument control.
	pub async fn set_mode(&self, m: Mode) {
		if m == Mode::Virtual {
			self.play_virtual().await;
		} else {
			self.user_connect().await;
		}
	}

	/// The header's trailing button: what [`AppController::connect_label`] says.
	pub async fn connect_button(&self) {
		let s = self.state();
		if s.is_waiting() {
			return self.user_disconnect().await;
		}
		if s.live() || s.is_connecting() {
			if s.mode() == Some(Mode::Virtual) {
				self.user_stop().await;
			} else {
				self.user_disconnect().await;
			}
		}
	}

	/// The trailing button's label: Cancel (a connect waits), Disconnect (the Striso), Stop
	/// (Virtual); empty when there is nothing to end (the segments are the actions then).
	pub fn connect_label(&self) -> &'static str {
		let s = self.state();
		if s.is_waiting() {
			return "Cancel";
		}
		if s.live() || s.is_connecting() {
			return if s.mode() == Some(Mode::Virtual) { "Stop" } else { "Disconnect" };
		}
		""
	}

	/// Ends the session (tests, the window closing).
	pub async fn end_session(&self) {
		self.session.disconnect(IdleWhy::User).await;
	}

	/// The board the board view plays by hand (Virtual).
	pub fn play_board(&self) -> Option<Rc<dyn PlayableBoard>> {
		if self.connected() { self.session.board().and_then(|b| b.hand()) } else { None }
	}

	pub fn playable(&self) -> bool {
		self.play_board().is_some()
	}

	fn route(&self) {
		if self.st.borrow().disposed {
			return;
		}
		self.routing.apply(&self.state(), self.virtual_rt.sound());
	}

	// the effects of the parameters' model ---------------------------------------------------------

	/// Runs `f` on the parameters' model (its console made current), then does what it asked for.
	fn with_sound<R>(&self, f: impl FnOnce(&mut ParamsModel) -> R) -> R {
		let client = self.client();
		let (r, fx) = {
			let mut s = self.sound.borrow_mut();
			s.client = client;
			let r = f(&mut s);
			(r, s.take_effects())
		};
		self.apply_effects(fx);
		r
	}

	fn apply_effects(&self, fx: Effects) {
		if fx.values {
			self.values.ping();
		}
		if fx.edited {
			self.edited_by_user();
		}
		if fx.state {
			self.notify();
		}
		for (t, k) in fx.toasts {
			self.toast(&t, &k);
		}
	}

	/// The user edited (the edits are kept on this computer soon after).
	fn edited_by_user(&self) {
		self.remember_edits_soon();
		self.confirm_soon();
	}

	/// The values just sent show as pending until the board reads them back: after the gesture
	/// (the state poll does it when the board's counter moves; this makes sure it happens).
	fn confirm_soon(&self) {
		let w = self.me.clone();
		let t = self.rt.timer(Duration::from_millis(500), move || {
			let Some(c) = w.upgrade() else { return };
			if let Some(t) = c.confirm_timer.borrow_mut().take() {
				t.detach();
			}
			if c.st().disposed || !c.can_send() || !c.sound().any_pending() {
				return;
			}
			if c.clock_ms() - c.sound().edit_t < 400.0 {
				c.confirm_soon(); // still moving
				return;
			}
			let targets = c.sound().pending_targets();
			let c2 = c.clone();
			c.rt.spawn(async move { c2.read_back(&targets).await }).detach();
		});
		*self.confirm_timer.borrow_mut() = Some(t);
	}
}
