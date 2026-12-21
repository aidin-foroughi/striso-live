//! The firmware builds Virtual can run (docs/flows.md 5), and the engine slots of the board that
//! plays (modules: the firmware's doc/engines.md, "Engine modules").
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use striso_proto::client::{INSTALL_STALL, ProgressHandler};
use striso_proto::modules::{InstallStep, install_recovery};
use striso_virtual::{LoadFailure, LoadFailureKind, SV_API_VERSION, StrisoVirtualLib};

use super::*;
use crate::engine_library::{EnginePackage, find_engines, install_engine, is_engine_source};
use crate::firmware_library::{FirmwareBuild, absolute, install_firmware};
use crate::virtual_support::load_failure_reason;

/// What a probe of a build's library said, with the file's stamp it was true for.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildProbe {
	pub stamp: i64,
	pub api: Option<i32>,
	pub firmware_version: Option<String>,
	pub failure: Option<LoadFailure>,
}

/// What the library at `path` is: `known` again when the file has not changed since (its stamp:
/// the modification time and the length), else a new probe. Reads the disk: never on the UI's
/// thread.
fn probe_build(path: &Path, known: Option<&BuildProbe>) -> BuildProbe {
	let stamp = std::fs::metadata(path)
		.map(|m| {
			let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
			t ^ m.len() as i64
		})
		.unwrap_or(-1);
	if let Some(have) = known
		&& have.stamp == stamp
	{
		return have.clone();
	}
	let p = path.to_string_lossy().into_owned();
	match StrisoVirtualLib::probe(&p) {
		Ok((api, fw)) => BuildProbe {
			stamp,
			api: Some(api),
			firmware_version: Some(fw),
			failure: if api == SV_API_VERSION {
				None
			} else {
				Some(LoadFailure { kind: LoadFailureKind::ApiMismatch, path: p.clone(), message: String::new(), api: Some(api) })
			},
		},
		Err(e) => BuildProbe { stamp, api: e.api, firmware_version: None, failure: Some(e) },
	}
}

impl AppController {
	/// The build ⇄ goes back to.
	pub fn previous_build(&self) -> Option<PathBuf> {
		self.st().previous_setup.as_ref().map(|s| s.build.clone())
	}

	/// Looks at the disk again, away from this thread: the firmware folder's builds (and the one in
	/// use when it is elsewhere), each new or changed library probed once (its C API and firmware
	/// version, not kept loaded), and the engine library. Run at the start, when the build menu or
	/// Setup opens, and after an install or an erase; what draws reads what it found. Scans run
	/// at once may end in any order: the last one started is what is kept (its probes are facts
	/// about their files, kept from any).
	pub async fn refresh_library(&self) {
		let scan = {
			let mut st = self.st_mut();
			st.library_scan += 1;
			st.library_scan
		};
		let (fw_dir, engine_dir) = (self.firmware_dir.clone(), self.engine_dir.clone());
		let cur = self.virtual_rt.lib_path();
		// the build loaded now is the runtime's to describe (build_list), not probed
		let loaded = if self.virtual_rt.lib().is_some() { cur.as_ref().map(|c| absolute(c)) } else { None };
		let known = self.st().probes.clone();
		let (builds, engines, probes) = self
			.rt
			.blocking(move || {
				let mut builds = find_firmware_builds(fw_dir.as_deref());
				if let Some(c) = &cur
					&& !builds.iter().any(|b| b.path == absolute(c))
				{
					builds.push(build_of(c));
				}
				let probes: BTreeMap<PathBuf, BuildProbe> = builds
					.iter()
					.filter(|b| loaded.as_ref() != Some(&b.path))
					.map(|b| (b.path.clone(), probe_build(&b.path, known.get(&b.path))))
					.collect();
				(builds, find_engines(engine_dir.as_deref()), probes)
			})
			.await;
		{
			let mut st = self.st_mut();
			st.probes.extend(probes);
			if st.library_scan == scan {
				st.builds = builds;
				st.engines = engines;
			}
		}
		self.notify();
	}

	/// [`AppController::refresh_library`], not waited for (a menu or a tab opening).
	pub fn refresh_library_soon(&self) {
		let me = self.me();
		self.rt.spawn(async move { me.refresh_library().await }).detach();
	}

	/// The builds as the menu shows them (what [`AppController::refresh_library`] found): title,
	/// the commit it reports, whether it can load and why not. No disk is read here.
	pub fn build_list(&self) -> Vec<BuildInfo> {
		let st = self.st();
		let board = commit_of(st.striso_version.as_ref().map(|v| v.fw.as_str()));
		let cur = self.virtual_rt.lib_path().map(|c| absolute(&c));
		let mut out = Vec::new();
		for b in &st.builds {
			let current = cur.as_ref() == Some(&b.path);
			let probe = if current && self.virtual_rt.lib().is_some() {
				BuildProbe { stamp: 0, api: Some(SV_API_VERSION), firmware_version: self.virtual_rt.version(), failure: None }
			} else if current && let Some(f) = self.virtual_rt.failure() {
				BuildProbe { stamp: 0, api: f.api, firmware_version: None, failure: Some(f) }
			} else {
				// (not probed yet: listed as it is until the probe says otherwise)
				st.probes.get(&b.path).cloned().unwrap_or(BuildProbe { stamp: -1, api: None, firmware_version: None, failure: None })
			};
			let commit = commit_of(probe.firmware_version.as_deref());
			out.push(BuildInfo {
				current,
				on_striso: commit.is_some() && commit == board,
				commit,
				reason: probe.failure.as_ref().map(load_failure_reason),
				build: b.clone(),
			});
		}
		out
	}

	/// The build in use (its library's path), if one is loaded.
	pub fn firmware_path(&self) -> Option<String> {
		self.virtual_rt.lib().map(|l| l.path().to_string())
	}

	/// Plays a build: whatever plays ends, the old library is let go of, this one is loaded and
	/// Virtual starts on it; then the voice key you were on is pressed, so the same key plays the
	/// new build's sound (its firmware picks the preset it remembers for the key). Remembered for
	/// the next start when it plays.
	pub async fn use_build(&self, path: &Path) -> bool {
		self.play(path, None, None).await
	}

	/// `voice`: the entry to go to once it plays, else `first_of`'s first voice (an engine just put
	/// into a slot), else the same voice key. The build list then has the build in use (one from
	/// elsewhere too).
	async fn play(&self, path: &Path, voice: Option<String>, first_of: Option<String>) -> bool {
		let ok = self.play_build(path, voice, first_of).await;
		self.refresh_library().await;
		ok
	}

	async fn play_build(&self, path: &Path, voice: Option<String>, first_of: Option<String>) -> bool {
		if self.st().saving {
			return false;
		}
		let b = build_of(path);
		let on_virtual = self.virtual_rt.instrument().is_some() && self.can_send();
		let key = if on_virtual { self.st().settings_layout.voice_key_of(&self.current_engine()) } else { None };
		let was = self.st().played_setup.clone().or_else(|| {
			if self.virtual_rt.lib().is_some() { self.virtual_rt.lib_path().map(|p| VirtualSetup { build: p, voice: None }) } else { None }
		});
		let voice_now = self.st().voice_name.clone();
		let was_now =
			was.map(|w| VirtualSetup { build: w.build, voice: if on_virtual && !voice_now.is_empty() { Some(voice_now) } else { None } });
		if self.state().mode().is_some() {
			self.session.disconnect(IdleWhy::ModeSwitch).await;
		}
		if let Some(f) = self.virtual_rt.select_library(Some(&b.path), Some(b.title())) {
			self.log_kind(&format!("virtual firmware: {} refused: {}", b.title(), f.message), LogKind::Err);
		}
		self.notify();
		if !self.session.connect(Mode::Virtual, false).await {
			return false;
		}
		self.store.set("virtualLib", b.path.to_string_lossy().into_owned());
		let now = VirtualSetup { build: b.path.clone(), voice: None };
		{
			let mut st = self.st_mut();
			st.played_setup = Some(now.clone());
			if let Some(w) = was_now
				&& !w.same(&now)
			{
				st.previous_setup = Some(w);
			}
		}
		self.log(&format!("virtual firmware: {} ({})", b.title(), self.virtual_rt.version().unwrap_or_default()));
		self.go_to(voice, first_of, key).await;
		true
	}

	async fn go_to(&self, voice: Option<String>, first_of: Option<String>, key: Option<i32>) {
		let (added, back, switchable) = {
			let st = self.st();
			let added = first_of.as_ref().and_then(|e| st.voices.iter().find(|v| &v.engine == e)).map(|v| v.index);
			let back = voice.as_ref().and_then(|n| st.voices.iter().find(|v| &v.name == n)).map(|v| v.index);
			let switchable = key.and_then(|k| st.settings_layout.get(k)).is_some_and(|k| k.switchable);
			(added, back, switchable)
		};
		if let Some(i) = added {
			self.select_voice(i).await;
		} else if let Some(i) = back {
			self.select_voice(i).await;
		} else if let Some(k) = key
			&& switchable
		{
			let me = self.me();
			self.rt
				.spawn(async move {
					me.press_settings_key(k).await;
				})
				.detach();
		}
		self.notify();
	}

	/// ⇄: the build that played before this, on the same key.
	pub async fn swap_build(&self) -> bool {
		let Some(p) = self.previous_build() else { return false };
		self.play(&p, None, None).await
	}

	/// The ⇄ button's words: where it goes back to.
	pub fn swap_title(&self) -> Option<String> {
		let st = self.st();
		let p = st.previous_setup.as_ref()?;
		if st.played_setup.as_ref().is_some_and(|n| n.build == p.build) {
			return None;
		}
		// (a build gone from the list since: its folder's name; no disk is read while drawing)
		let folder = || p.build.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
		let title = st.builds.iter().find(|b| b.path == absolute(&p.build)).map_or_else(folder, FirmwareBuild::title);
		Some(format!("{title}, on the same key"))
	}

	// the engine slots of the board that plays -----------------------------------------------------

	/// The packages in the library, by name (what [`AppController::refresh_library`] found).
	pub fn engine_library(&self) -> Vec<EnginePackage> {
		self.st().engines.clone()
	}

	/// An install or an erase is under way.
	pub fn modules_busy(&self) -> bool {
		let st = self.st();
		st.module_upload.is_some() || st.erasing
	}

	/// The board that plays in words, for the engine slots.
	pub fn slot_target(&self) -> &'static str {
		self.caps().map(|c| c.name).unwrap_or("the Striso")
	}

	pub(super) async fn read_slots(&self, c: &Rc<StrisoClient>) {
		let s = c.list_module_slots().await.ok().map(|m| m.slots);
		if !self.is_client(c) {
			return;
		}
		self.st_mut().module_slots = s;
	}

	fn module_say(&self, text: &str, error: bool) {
		self.st_mut().module_note = Some(ModuleNote { text: text.to_string(), error });
		self.log_kind(&format!("engines: {text}"), if error { LogKind::Err } else { LogKind::Info });
	}

	/// Copies an engine (a package, or a zip of them) into the library, then puts it on the board
	/// that plays, if one does and has slots. False with a toast when it cannot be copied.
	pub async fn install_and_add_engine(&self, source: &Path) -> bool {
		let Some(dir) = self.engine_dir.clone() else {
			self.toast("There is no engine folder in this run", "warn");
			return false;
		};
		let src = source.to_path_buf();
		let paths = match self.rt.blocking(move || install_engine(&src, &dir)).await {
			Ok(p) => p,
			Err(e) => {
				self.toast(&format!("Not installed: {e}"), "err");
				self.log_kind(&format!("engine install: {e}"), LogKind::Err);
				return false;
			}
		};
		self.log(&format!("engine library: {}", paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")));
		self.refresh_library().await;
		if self.client().is_none() || self.st().module_slots.is_none() {
			return true;
		}
		let mut ok = true;
		let n = paths.len();
		for (i, p) in paths.iter().enumerate() {
			ok = self.put_engine(p, i + 1 == n).await && ok;
		}
		ok
	}

	/// Puts a package into a slot of the board that plays (Stci): its firmware checks it and picks
	/// the slot. Virtual then starts again on the same build (`restart`), so its firmware loads
	/// it, on its first voice; the Striso lists it from its next start.
	pub async fn put_engine(&self, package: &Path, restart: bool) -> bool {
		let Some(c) = self.client() else { return false };
		if self.modules_busy() || self.st().saving {
			return false;
		}
		let name = EnginePackage::new(package).name();
		let target = self.slot_target();
		// busy from here, before the read's await: a second put or an erase waits for this one
		self.st_mut().module_upload = Some(ModuleUpload { name: name.clone(), step: InstallStep::Received { bytes: 0, total: 0 } });
		self.notify();
		let file = package.to_path_buf();
		let bytes = match self.rt.blocking(move || std::fs::read(file)).await {
			Ok(b) => b,
			Err(e) => {
				self.st_mut().module_upload = None;
				self.module_say(&format!("{name} could not be read: {e}"), true);
				self.notify();
				return false;
			}
		};
		// the install policy (striso-proto's modules): a real board's flash is written, so what it
		// can lose was confirmed before (the screen's put and add ask, with INSTALL_RISK); Virtual's
		// slots are a file
		let flash = self.caps().is_some_and(|c| c.usb);
		{
			let mut st = self.st_mut();
			st.module_note = None;
			st.module_upload = Some(ModuleUpload { name: name.clone(), step: InstallStep::Received { bytes: 0, total: bytes.len() } });
		}
		self.notify();
		self.log(&format!("engines: {name} ({} bytes) to {target}", bytes.len()));
		let w = self.me.clone();
		let nm = name.clone();
		let progress: ProgressHandler = Rc::new(move |step| {
			if let Some(c) = w.upgrade() {
				c.st_mut().module_upload = Some(ModuleUpload { name: nm.clone(), step });
				c.notify();
			}
		});
		// what the slots held before: the recovery names what a stopped write took
		let before = self.st().module_slots.clone();
		let r = c.install_module(&bytes, INSTALL_STALL, Some(progress)).await;
		// the slot the board had begun to write (`m write`), if it got that far
		let writing = match self.st_mut().module_upload.take().map(|u| u.step) {
			Some(InstallStep::Writing { slot }) => Some(slot),
			_ => None,
		};
		if self.is_client(&c) {
			self.read_slots(&c).await;
		}
		let d = match r {
			Ok(r) => r.done,
			Err(e) => {
				let was = writing.and_then(|k| before.as_ref()?.iter().find(|s| s.slot == k).cloned());
				let recovery = if flash { format!(" {}", install_recovery(&e, writing, was.as_ref())) } else { String::new() };
				self.module_say(&format!("{name} is not on {target}: {e}.{recovery}"), true);
				self.notify();
				return false;
			}
		};
		let restarts = self.caps().is_some_and(|c| c.restarts);
		if restarts && restart && self.is_client(&c) {
			self.module_say(&format!("{} {} is in slot {}; {} started again with it", d.id, d.version, d.slot, self.slot_target()), false);
			return self.restart_virtual(Some(d.id.clone())).await;
		}
		self.module_say(
			&if restarts {
				format!("{} {} is in slot {}", d.id, d.version, d.slot)
			} else {
				format!(
					"{} {} is in slot {}: it plays once {} starts again (unplug it and plug it back in)",
					d.id,
					d.version,
					d.slot,
					self.slot_target()
				)
			},
			false,
		);
		self.notify();
		true
	}

	/// Erases a slot of the board that plays (Stcz). Virtual starts again without its engine; the
	/// Striso drops it at its next start.
	pub async fn erase_slot(&self, slot: i32) -> bool {
		let Some(c) = self.client() else { return false };
		if self.modules_busy() || self.st().saving {
			return false;
		}
		let what = self
			.st()
			.module_slots
			.as_ref()
			.and_then(|s| s.iter().find(|x| x.slot == slot))
			.and_then(|s| s.id.clone())
			.unwrap_or_else(|| "its engine".into());
		{
			let mut st = self.st_mut();
			st.module_note = None;
			st.erasing = true;
		}
		self.notify();
		let why = c.erase_module_slot(slot).await;
		self.st_mut().erasing = false;
		if self.is_client(&c) {
			self.read_slots(&c).await;
		}
		if let Err(why) = why {
			self.module_say(&format!("Slot {slot} is not erased: {why}"), true);
			self.notify();
			return false;
		}
		if self.caps().is_some_and(|c| c.restarts) && self.is_client(&c) {
			self.module_say(&format!("Slot {slot} erased ({what}); {} started again without it", self.slot_target()), false);
			return self.restart_virtual(None).await;
		}
		self.module_say(&format!("Slot {slot} erased: {what} is gone once {} starts again", self.slot_target()), false);
		self.notify();
		true
	}

	/// Virtual again on the build it plays, so its firmware loads the slots as they are now; then
	/// `first_of`'s first voice, else the voice it was on.
	async fn restart_virtual(&self, first_of: Option<String>) -> bool {
		let voice = Some(self.st().voice_name.clone()).filter(|v| !v.is_empty());
		let Some(b) = self.virtual_rt.lib_path() else { return false };
		Box::pin(self.play(&b, voice, first_of)).await
	}

	/// Installs a build (a release zip, or a library) into the firmware folder, then plays it.
	/// macOS: its quarantine cleared. False with a toast when it cannot be.
	pub async fn install_and_use_firmware(&self, source: &Path) -> bool {
		let Some(dir) = self.firmware_dir.clone() else {
			self.toast("There is no firmware folder in this run", "warn");
			return false;
		};
		let src = source.to_path_buf();
		if self.rt.blocking(move || is_engine_source(&src)).await {
			return self.install_and_add_engine(source).await;
		}
		// one install at a time: each clears what earlier ones left in the folder's STAGING
		if std::mem::replace(&mut self.st_mut().installing_build, true) {
			self.toast("A build is being installed: install this one once it is done", "warn");
			return false;
		}
		let src = source.to_path_buf();
		let installed = self.rt.blocking(move || install_firmware(&src, &dir, SV_API_VERSION as i64, None, None)).await;
		self.st_mut().installing_build = false;
		let lib = match installed {
			Ok(l) => l,
			Err(e) => {
				self.toast(&format!("Not installed: {e}"), "err");
				self.log_kind(&format!("firmware install: {e}"), LogKind::Err);
				return false;
			}
		};
		self.log(&format!("virtual firmware installed: {}", lib.display()));
		self.use_build(&lib).await
	}

	/// A little while for the board to settle.
	pub(super) async fn pause(&self, ms: u64) {
		self.rt.sleep(Duration::from_millis(ms)).await;
	}
}
