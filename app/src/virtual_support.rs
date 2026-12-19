//! The virtual Striso: the firmware compiled for the computer (the striso_virtual library, loaded
//! at run time: the app ships no firmware), a standalone soft instrument. It holds no USB session
//! with any board. Its console is a Board like the Striso's; its sound renders in the output's
//! callback (SoundRouting); MIDI controllers play it through its own USB-MIDI input
//! (sv_midi_write). Its config flash is kept on this computer and boots the next one.
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures::FutureExt;
use futures::future::LocalBoxFuture;
use regex::Regex;
use striso_proto::client::StrisoClient;
use striso_proto::playable::PlayableBoard;
use striso_proto::rt::Rt;
use striso_virtual::{BoardOptions, LoadFailure, LoadFailureKind, StrisoVirtualLib, VirtualBoard, VirtualBoardTransport, VirtualPlayer};

use crate::session::board::{Board, BoardCapabilities, close_client};
use crate::session::machine::Mode;
use crate::session::session::{VirtualError, VirtualRuntime};

/// What SoundRouting needs of the instrument: its clock and its render callback.
pub trait VirtualSound {
	fn realtime(&self) -> bool;
	fn start_realtime(&self);
	fn stop_realtime(&self);
	fn time_frames(&self) -> u64;
	/// sv_audio_source and its board, as addresses for sa_set_source.
	fn source_fn(&self) -> usize;
	fn source_user(&self) -> usize;
	/// sv_midi_write and its board, as addresses for the MIDI sink.
	fn midi_fn(&self) -> usize;
	fn midi_user(&self) -> usize;
	/// sv_ump_write and its board, as addresses for the UMP sink (MIDI 2.0 inputs).
	fn ump_fn(&self) -> usize;
	fn alive(&self) -> bool;
}

pub struct VirtualInstrument {
	pub board: VirtualBoard,
	pub player: Rc<VirtualPlayer>,
}

impl VirtualInstrument {
	pub fn new(board: VirtualBoard, rt: Rt) -> Self {
		Self { player: Rc::new(VirtualPlayer::new(board.clone(), rt)), board }
	}
}

impl VirtualSound for VirtualInstrument {
	fn realtime(&self) -> bool {
		self.board.realtime()
	}
	fn start_realtime(&self) {
		if !self.board.disposed() && !self.board.realtime() {
			self.board.start_realtime(0);
		}
	}
	fn stop_realtime(&self) {
		if !self.board.disposed() && self.board.realtime() {
			self.board.stop_realtime();
		}
	}
	fn time_frames(&self) -> u64 {
		if self.board.disposed() { 0 } else { self.board.time_frames() }
	}
	fn source_fn(&self) -> usize {
		self.board.lib().audio_source() as usize
	}
	fn source_user(&self) -> usize {
		self.board.handle() as usize
	}
	fn midi_fn(&self) -> usize {
		self.board.lib().midi_sink() as usize
	}
	fn midi_user(&self) -> usize {
		self.board.handle() as usize
	}
	fn ump_fn(&self) -> usize {
		self.board.lib().ump_sink() as usize
	}
	fn alive(&self) -> bool {
		!self.board.disposed()
	}
}

struct VirtualBoardHandle {
	inst: Rc<VirtualInstrument>,
	label: String,
	rt: Rt,
	client: Rc<StrisoClient>,
}

impl Board for VirtualBoardHandle {
	fn mode(&self) -> Mode {
		Mode::Virtual
	}

	fn caps(&self) -> &'static BoardCapabilities {
		&BoardCapabilities::VIRTUAL
	}

	fn label(&self) -> String {
		self.label.clone()
	}

	fn client(&self) -> Rc<StrisoClient> {
		self.client.clone()
	}

	fn hand(&self) -> Option<Rc<dyn PlayableBoard>> {
		Some(self.inst.player.clone())
	}

	fn save_roots(&self) -> Option<Vec<PathBuf>> {
		Some(self.inst.board.drive_path().map(PathBuf::from).into_iter().collect())
	}

	fn close(&self) -> LocalBoxFuture<'static, ()> {
		self.inst.player.release_all();
		close_client(&self.rt, self.client.clone())
	}
}

#[derive(Default)]
struct RtInner {
	/// The build chosen (its library's path), or None for none.
	lib_path: Option<PathBuf>,
	/// How the user knows the build (its manifest's title, else its folder's name); the label.
	build_title: Option<String>,
	lib: Option<Arc<StrisoVirtualLib>>,
	/// Why `lib_path` did not load (None: it did, or there is none). Set once per choice: a build
	/// that failed is not tried again until it is chosen again.
	failure: Option<LoadFailure>,
	instrument: Option<Rc<VirtualInstrument>>,
}

pub struct VirtualStrisoRuntime {
	rt: Rt,
	/// The file that keeps Virtual's engine-module slots (sv_options.module_store), as the board's
	/// bank 2 keeps its across firmware updates: one for every build. Its first start makes it a
	/// copy of the build's factory store (the board's install: every awva engine a module); from
	/// then on it is the instrument's own (engines put on it, erased). None: a file in a temporary
	/// folder of this runtime (tests), deleted with it.
	pub module_store: Option<PathBuf>,
	/// Start a build's store from its factory store (true); false: from empty slots, strisy alone
	/// (a board none of whose engines is installed).
	pub factory: Cell<bool>,
	/// the temporary folder of `module_stores: None`
	temp_stores: PathBuf,
	/// Where the instrument's config flash is kept (None: not kept, tests).
	pub flash_file: Option<PathBuf>,
	log: Box<dyn Fn(&str)>,
	/// The instrument changed (started, stopped): SoundRouting attaches or detaches it.
	on_changed: RefCell<Option<Box<dyn Fn()>>>,
	inner: RefCell<RtInner>,
}

impl VirtualStrisoRuntime {
	pub fn new(
		rt: Rt,
		lib_path: Option<&Path>,
		title: Option<String>,
		flash_file: Option<PathBuf>,
		module_store: Option<PathBuf>,
		log: impl Fn(&str) + 'static,
	) -> Self {
		static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
		let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		let s = Self {
			rt,
			module_store,
			factory: Cell::new(true),
			temp_stores: std::env::temp_dir().join(format!("striso-live-stores-{}-{n}", std::process::id())),
			flash_file,
			log: Box::new(log),
			on_changed: RefCell::new(None),
			inner: RefCell::new(RtInner::default()),
		};
		s.select_library(lib_path, title);
		s
	}

	/// The engine-slot store, made the first time from the factory store of the build whose
	/// library is `lib` (unless [`Self::factory`] is off: empty slots).
	pub fn store_of(&self, lib: &Path) -> PathBuf {
		let store = self.module_store.clone().unwrap_or_else(|| self.temp_stores.join("module_store.bin"));
		if self.factory.get() {
			if !striso_virtual::seed_store(lib, &store) {
				(self.log)(&format!("virtual: {} has no factory store: its engine slots start empty", lib.display()));
			}
		} else if let Some(d) = store.parent() {
			let _ = std::fs::create_dir_all(d);
		}
		store
	}

	pub fn set_on_changed(&self, f: impl Fn() + 'static) {
		*self.on_changed.borrow_mut() = Some(Box::new(f));
	}

	fn changed(&self) {
		if let Some(f) = self.on_changed.borrow().as_ref() {
			f();
		}
	}

	pub fn lib_path(&self) -> Option<PathBuf> {
		self.inner.borrow().lib_path.clone()
	}

	pub fn build_title(&self) -> Option<String> {
		self.inner.borrow().build_title.clone()
	}

	pub fn failure(&self) -> Option<LoadFailure> {
		self.inner.borrow().failure.clone()
	}

	pub fn instrument(&self) -> Option<Rc<VirtualInstrument>> {
		self.inner.borrow().instrument.clone()
	}

	/// The library chosen and loaded; None with [`VirtualStrisoRuntime::failure`], or when none is
	/// chosen.
	pub fn lib(&self) -> Option<Arc<StrisoVirtualLib>> {
		self.inner.borrow().lib.clone()
	}

	pub fn available(&self) -> bool {
		self.inner.borrow().lib.is_some()
	}

	/// Chooses `path` (None: none) and loads it now; returns why it did not load, if so. The
	/// instrument must be stopped (the session tears down first); the old library is let go of so a
	/// rebuilt file at the same path loads afresh.
	pub fn select_library(&self, path: Option<&Path>, title: Option<String>) -> Option<LoadFailure> {
		let mut i = self.inner.borrow_mut();
		assert!(i.instrument.is_none(), "stop the virtual Striso before switching its firmware");
		let old = i.lib.take();
		i.failure = None;
		if let Some(old) = old {
			let p = old.path().to_string();
			drop(old);
			StrisoVirtualLib::unload(&p);
		}
		i.lib_path = path.map(Path::to_path_buf);
		i.build_title = title;
		let path = path?;
		let p = path.to_string_lossy().into_owned();
		match StrisoVirtualLib::load(Some(&p)) {
			Ok(l) => i.lib = Some(l),
			Err(e) => i.failure = Some(e),
		}
		i.failure.clone()
	}

	/// The firmware the library runs (sv_firmware_version: what StcV says first).
	pub fn version(&self) -> Option<String> {
		self.inner.borrow().lib.as_ref().map(|l| l.firmware_version())
	}

	pub fn sound(&self) -> Option<Rc<dyn VirtualSound>> {
		self.instrument().map(|i| i as Rc<dyn VirtualSound>)
	}

	/// For the status and the log: the build as the user knows it.
	pub fn label(&self) -> String {
		let name = self.build_title().or_else(|| self.version().map(|v| short_version(&v))).unwrap_or_else(|| "no build".into());
		format!("Virtual · {name}")
	}

	fn read_flash(&self) -> Option<Vec<u8>> {
		let f = self.flash_file.as_ref()?;
		if !f.exists() {
			return None;
		}
		match std::fs::read(f) {
			Ok(b) => Some(b),
			Err(e) => {
				(self.log)(&format!("virtual: could not read {}: {e}", f.display()));
				None
			}
		}
	}

	/// The instrument's config flash to disk (after Save, and when it stops).
	pub fn keep_flash(&self, inst: Option<&VirtualInstrument>) {
		let held = self.instrument();
		let Some(b) = inst.map(|i| i.board.clone()).or_else(|| held.map(|i| i.board.clone())) else { return };
		let Some(f) = &self.flash_file else { return };
		if b.disposed() {
			return;
		}
		let r = f.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(f, b.flash()));
		if let Err(e) = r {
			(self.log)(&format!("virtual: could not keep its settings in {}: {e}", f.display()));
		}
	}

	fn open_now(self: &Rc<Self>) -> LocalBoxFuture<'static, Result<Rc<dyn Board>, VirtualError>> {
		let me = self.clone();
		async move {
			let Some(l) = me.lib() else {
				return Err(VirtualError(
					me.failure().map(|f| f.message).unwrap_or_else(|| "No firmware build is chosen for Virtual.".into()),
				));
			};
			let inst = match me.instrument().filter(|i| i.alive()) {
				Some(i) => i,
				None => {
					let flash = me.read_flash();
					let had_flash = flash.is_some();
					let store = me.store_of(Path::new(l.path()));
					let o = BoardOptions { flash, module_store: Some(store.to_string_lossy().into_owned()), ..BoardOptions::default() };
					let b = VirtualBoard::on(l.clone(), o).map_err(|e| VirtualError(e.to_string()))?;
					b.start_realtime(0); // its own clock until the output takes it over
					let inst = Rc::new(VirtualInstrument::new(b, me.rt.clone()));
					me.inner.borrow_mut().instrument = Some(inst.clone());
					(me.log)(&format!(
						"virtual: {}, firmware {}{}, engine slots in {}",
						l.path(),
						l.firmware_version(),
						if had_flash {
							format!(", its settings from {}", me.flash_file.as_ref().map(|f| f.display().to_string()).unwrap_or_default())
						} else {
							String::new()
						},
						store.display()
					));
					me.changed();
					if !me.wait_back_now().await {
						return Err(VirtualError("The virtual Striso did not start.".into()));
					}
					inst
				}
			};
			let t = Rc::new(VirtualBoardTransport::new(inst.board.clone(), me.rt.clone()));
			let client = StrisoClient::new(t, me.rt.clone());
			let b: Rc<dyn Board> = Rc::new(VirtualBoardHandle { inst, label: me.label(), rt: me.rt.clone(), client });
			Ok(b)
		}
		.boxed_local()
	}

	fn wait_back_now(&self) -> LocalBoxFuture<'static, bool> {
		let b = self.instrument().map(|i| i.board.clone());
		let rt = self.rt.clone();
		async move {
			let Some(b) = b else { return false };
			let t0 = rt.now();
			while !b.disposed() && !b.attached() && rt.now() - t0 < Duration::from_secs(20) {
				rt.sleep(Duration::from_millis(50)).await;
			}
			!b.disposed() && b.attached()
		}
		.boxed_local()
	}

	fn stop_now(&self) {
		let Some(inst) = self.inner.borrow_mut().instrument.take() else { return };
		self.changed(); // SoundRouting detaches the source (it waits for the callback to leave it)
		self.keep_flash(Some(&inst));
		inst.player.dispose();
		inst.board.dispose();
		(self.log)("virtual: stopped");
	}
}

/// The runtime as the session holds it (an `Rc`, so open's future can keep it).
pub struct VirtualRuntimeHandle(pub Rc<VirtualStrisoRuntime>);

impl VirtualRuntime for VirtualRuntimeHandle {
	fn open(&self) -> LocalBoxFuture<'static, Result<Rc<dyn Board>, crate::session::session::VirtualError>> {
		self.0.open_now()
	}

	fn wait_back(&self) -> LocalBoxFuture<'static, bool> {
		self.0.wait_back_now()
	}

	fn stop(&self) -> LocalBoxFuture<'static, ()> {
		self.0.stop_now();
		async {}.boxed_local()
	}
}

/// "2026-10-24 v2.2.4-80-ga647e81" -> "a647e81" (the commit), else the version as it is.
pub fn short_version(v: &str) -> String {
	static RE: OnceLock<Regex> = OnceLock::new();
	if let Some(c) = RE.get_or_init(|| Regex::new(r"-g([0-9a-f]{7,})").expect("a regex")).captures(v) {
		return c[1].to_string();
	}
	let parts: Vec<&str> = v.split_whitespace().collect();
	if parts.len() > 1 { parts[1].to_string() } else { v.to_string() }
}

/// The reason a failed load gives in the build menu.
pub fn load_failure_reason(f: &LoadFailure) -> String {
	match f.kind {
		LoadFailureKind::ApiMismatch => format!("built for another Striso Live (API {})", f.api.map(|a| a.to_string()).unwrap_or_default()),
		LoadFailureKind::NotLibrary => "not a striso_virtual library".into(),
		LoadFailureKind::RuntimeMissing => "needs the Microsoft C++ runtime".into(),
		LoadFailureKind::Quarantined => "kept in quarantine by macOS".into(),
		LoadFailureKind::NotFound => "its library is gone".into(),
		LoadFailureKind::Other => "does not load".into(),
	}
}

impl Drop for VirtualStrisoRuntime {
	fn drop(&mut self) {
		let _ = std::fs::remove_dir_all(&self.temp_stores);
	}
}
