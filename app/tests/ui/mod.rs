//! The screens' tests (tests/screens_*.rs): the app's screen over a controller, drawn by the OS's
//! own renderer without a window (Direct3D 11, Metal, wgpu) and text system, at 1x; the
//! controller on real time on this thread ([`RealRuntime`], pumped between frames), with Virtual
//! (the firmware's own code: $STRISO_VIRTUAL_LIB) when a test needs a board, the fake audio
//! backend (no device is opened) and no USB.
//!   - [`Shot::image`]: the screenshot; [`check`] writes it to target/screens/<os>/<name>.png and
//!     compares it with its golden (tests/goldens/<os>/: STRISO_UPDATE_GOLDENS=1 writes them);
//!   - [`Shot::click`], [`Shot::key`], [`Shot::drag`]: the pointer and the keys, as a user;
//!   - [`Shot::pump`]: real time passes (the board plays, the controller answers), then a frame.
#![allow(dead_code)]
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
	AnyWindowHandle, AppContext, Entity, HeadlessAppContext, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
	MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent, TouchPhase, WindowHandle, point, px, size,
};
use image::RgbaImage;
use striso_audio::FakeAudioBackend;
use striso_live::controller::{AppController, AppDeps, AppOptions};
use striso_live::store::Store;
use striso_live::theme;
use striso_live::ui::{Chrome, Screen};
use striso_proto::protocol::Target;
use striso_proto::rt::RealRuntime;

/// the chrome of the screenshots: the window's own buttons drawn (as on Windows and Linux)
pub const CHROME: Chrome = Chrome { draws_controls: true, traffic_lights: false, window_bar: true };

/// The striso_virtual library ($STRISO_VIRTUAL_LIB), or None when it is not set; set to a file that
/// is not there fails the test.
pub fn virtual_lib() -> Option<PathBuf> {
	let p = std::env::var("STRISO_VIRTUAL_LIB").ok().filter(|s| !s.is_empty()).map(PathBuf::from)?;
	assert!(p.exists(), "STRISO_VIRTUAL_LIB={} is not there", p.display());
	Some(p)
}

/// The library, or None after saying the test is skipped.
pub fn need_virtual(test: &str) -> Option<PathBuf> {
	let l = virtual_lib();
	if l.is_none() {
		eprintln!("{test}: skipped: striso_virtual not built (set STRISO_VIRTUAL_LIB)");
	}
	l
}

/// A controller as the app makes it, on real time: no USB, the fake audio backend, a store in
/// memory, Virtual's library `lib` (None: no builds).
pub fn controller(lib: Option<&PathBuf>) -> (RealRuntime, Rc<AppController>, Rc<FakeAudioBackend>) {
	let rt = RealRuntime::new();
	let options = AppOptions { no_usb: true, virtual_lib: lib.cloned(), ..AppOptions::default() };
	let audio = Rc::new(FakeAudioBackend::new(None, None));
	let mut deps = AppDeps::new(rt.rt(), options, Rc::new(Store::memory()));
	deps.audio_backend = Some(audio.clone());
	let ctl = AppController::new(deps);
	(rt, ctl, audio)
}

pub struct Shot {
	pub cx: HeadlessAppContext,
	pub window: AnyWindowHandle,
	pub screen: Entity<Screen>,
	pub rt: RealRuntime,
	pub ctl: Rc<AppController>,
	pub audio: Rc<FakeAudioBackend>,
}

/// The app's screen at `w` x `h` over a new controller (started), with Virtual's library `lib`.
pub fn open(lib: Option<&PathBuf>, w: f32, h: f32) -> Shot {
	let (rt, ctl, audio) = controller(lib);
	open_on(rt, ctl, audio, w, h)
}

/// The app's screen at `w` x `h` over a new controller (started), with no board and the window's
/// `chrome` (the screenshots' own is [`CHROME`]).
pub fn open_chrome(w: f32, h: f32, chrome: Chrome) -> Shot {
	let (rt, ctl, audio) = controller(None);
	open_with(rt, ctl, audio, w, h, chrome)
}

/// The app's screen at `w` x `h` over a controller made by the test (started here).
pub fn open_on(rt: RealRuntime, ctl: Rc<AppController>, audio: Rc<FakeAudioBackend>, w: f32, h: f32) -> Shot {
	open_with(rt, ctl, audio, w, h, CHROME)
}

fn open_with(rt: RealRuntime, ctl: Rc<AppController>, audio: Rc<FakeAudioBackend>, w: f32, h: f32, chrome: Chrome) -> Shot {
	let mut cx =
		HeadlessAppContext::with_platform(gpui_platform::current_text_system(), Arc::new(()), gpui_platform::current_headless_renderer);
	cx.text_system().add_fonts(vec![std::borrow::Cow::Borrowed(theme::INTER)]).expect("Inter");
	cx.update(striso_live::ui::text_input::bind_keys);
	let c = ctl.clone();
	let handle: WindowHandle<Screen> =
		cx.open_window(size(px(w), px(h)), move |window, cx| cx.new(|cx| Screen::new(c, chrome, false, window, cx))).expect("a window");
	let screen = cx.update(|cx| handle.entity(cx)).expect("the screen");
	let window: AnyWindowHandle = handle.into();
	cx.simulate_window_scale_factor_change(window, 1.0);
	let c = ctl.clone();
	rt.rt().spawn(async move { c.start().await }).detach();
	let mut s = Shot { cx, window, screen, rt, ctl, audio };
	s.pump(50);
	s
}

impl Drop for Shot {
	fn drop(&mut self) {
		// let go of the board, the audio and the timers before the runtime goes
		let c = self.ctl.clone();
		let _ = self.rt.block_on(async move { c.rt.timeout(Duration::from_secs(3), c.shutdown()).await });
		self.ctl.dispose();
		self.rt.run_until_stalled();
	}
}

impl Shot {
	/// `ms` of real time, and then as long as the app waits for the board ([`settled`]): the
	/// controller and the board run, then a frame is drawn
	pub fn pump(&mut self, ms: u64) {
		self.run_for(ms);
		let end = Instant::now() + SETTLE;
		while !settled(&self.ctl) {
			assert!(Instant::now() < end, "the app still waits for the board after {} s", SETTLE.as_secs());
			self.run_for(5);
		}
		self.draw();
	}

	/// `ms` of real time: the controller and the board run, the screen ticks
	fn run_for(&mut self, ms: u64) {
		let end = Instant::now() + Duration::from_millis(ms);
		let mut last = Instant::now();
		loop {
			// (GPUI's own timers, on its test clock, keep pace with real time)
			let now = Instant::now();
			self.cx.advance_clock(now - last);
			last = now;
			self.rt.run_until_stalled();
			let screen = self.screen.clone();
			self.cx.update(|cx| screen.update(cx, |s, cx| s.tick(cx)));
			self.cx.run_until_parked();
			if Instant::now() >= end {
				break;
			}
			std::thread::sleep(Duration::from_millis(5));
		}
	}

	/// pumps until `f` holds (or `secs` pass: then it panics with `what`)
	pub fn until(&mut self, what: &str, secs: f64, f: impl Fn(&AppController) -> bool) {
		let end = Instant::now() + Duration::from_secs_f64(secs);
		while !f(&self.ctl) {
			assert!(Instant::now() < end, "waited {secs} s for {what}");
			self.pump(20);
		}
		self.pump(30);
	}

	pub fn draw(&mut self) {
		// (the controls' marks are this frame's)
		let screen = self.screen.clone();
		self.cx.update(|cx| screen.read(cx).layout.borrow_mut().clear());
		for _ in 0..2 {
			self.cx
				.update_window(self.window, |_, window, cx| {
					window.refresh();
					window.draw(cx).clear(cx);
				})
				.expect("a draw");
			self.cx.run_until_parked();
			self.rt.run_until_stalled();
		}
	}

	pub fn update(&mut self, f: impl FnOnce(&mut Screen)) {
		let screen = self.screen.clone();
		self.cx.update(|cx| screen.update(cx, |s, _| f(s)));
		self.draw();
	}

	pub fn read<R>(&mut self, f: impl FnOnce(&Screen) -> R) -> R {
		let screen = self.screen.clone();
		self.cx.update(|cx| f(screen.read(cx)))
	}

	pub fn key(&mut self, k: &'static str) {
		self.cx
			.update_window(self.window, |_, window, cx| {
				window.dispatch_keystroke(Keystroke::parse(k).expect("a key"), cx);
			})
			.expect("a key");
		self.cx.run_until_parked();
		self.pump(10);
	}

	pub fn input(&mut self, e: PlatformInput) {
		self.cx.update_window(self.window, |_, window, cx| window.dispatch_event(e, cx)).expect("an event");
		self.cx.run_until_parked();
		self.rt.run_until_stalled();
		self.draw();
	}

	pub fn hover(&mut self, x: f32, y: f32) {
		let position = point(px(x), px(y));
		self.input(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers: Modifiers::default() }));
	}

	pub fn down(&mut self, x: f32, y: f32, clicks: usize) {
		let position = point(px(x), px(y));
		self.hover(x, y);
		self.input(PlatformInput::MouseDown(MouseDownEvent {
			button: MouseButton::Left,
			position,
			modifiers: Modifiers::default(),
			click_count: clicks,
			first_mouse: false,
		}));
	}

	pub fn drag(&mut self, x: f32, y: f32) {
		let position = point(px(x), px(y));
		self.input(PlatformInput::MouseMove(MouseMoveEvent {
			position,
			pressed_button: Some(MouseButton::Left),
			modifiers: Modifiers::default(),
		}));
	}

	pub fn up(&mut self, x: f32, y: f32, clicks: usize) {
		let position = point(px(x), px(y));
		self.input(PlatformInput::MouseUp(MouseUpEvent {
			button: MouseButton::Left,
			position,
			modifiers: Modifiers::default(),
			click_count: clicks,
		}));
	}

	/// A click at (x, y) on the frame drawn last: the pointer's move, press and release reach the
	/// window one after the other, nothing running between them (what the app does meanwhile could
	/// move the control from under the pointer), then the app runs.
	pub fn click(&mut self, x: f32, y: f32) {
		let position = point(px(x), px(y));
		let modifiers = Modifiers::default();
		for e in [
			PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }),
			PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position, modifiers, click_count: 1, first_mouse: false }),
			PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position, modifiers, click_count: 1 }),
		] {
			self.cx.update_window(self.window, |_, window, cx| window.dispatch_event(e, cx)).expect("an event");
		}
		self.cx.run_until_parked();
		self.rt.run_until_stalled();
		self.draw();
		self.pump(10);
	}

	/// a wheel turn up (+1) or down (-1), in lines
	pub fn wheel(&mut self, x: f32, y: f32, lines: f32) {
		let position = point(px(x), px(y));
		self.hover(x, y);
		self.input(PlatformInput::Scroll(ScrollEvent {
			position,
			delta: ScrollDelta::Lines(point(0.0, lines)),
			modifiers: Modifiers::default(),
			touch_phase: TouchPhase::Moved,
			source: Default::default(),
		}));
	}

	pub fn focused(&mut self) -> Option<String> {
		let screen = self.screen.clone();
		self.cx.update_window(self.window, |_, window, cx| screen.read(cx).focused(window).map(|s| s.to_string())).expect("the window")
	}

	/// where a control (by its id: a button's, a toggle's, a select's, a knob's) was last drawn
	pub fn bounds(&mut self, id: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
		let screen = self.screen.clone();
		self.cx.update(|cx| screen.read(cx).layout.borrow().get(id).copied())
	}

	/// whether a control was drawn in the last frame
	pub fn has(&mut self, id: &str) -> bool {
		self.bounds(id).is_some()
	}

	/// the centre of a control (it must have been drawn)
	pub fn centre(&mut self, id: &str) -> (f32, f32) {
		let b = self.bounds(id).unwrap_or_else(|| panic!("no control {id} on the screen"));
		(f32::from(b.origin.x + b.size.width / 2.0), f32::from(b.origin.y + b.size.height / 2.0))
	}

	/// a click on a control, by its id, where the frame drawn just before has it
	pub fn click_on(&mut self, id: &str) {
		self.draw();
		let (x, y) = self.centre(id);
		self.click(x, y);
	}

	/// a press with modifiers (Alt+click, Shift+drag)
	pub fn down_with(&mut self, x: f32, y: f32, modifiers: Modifiers) {
		let position = point(px(x), px(y));
		self.hover(x, y);
		self.input(PlatformInput::MouseDown(MouseDownEvent {
			button: MouseButton::Left,
			position,
			modifiers,
			click_count: 1,
			first_mouse: false,
		}));
	}

	/// the open dialog's title, if one is open
	pub fn dialog(&mut self) -> Option<String> {
		self.read(|s| s.dialog.as_ref().map(|d| d.title.clone()))
	}

	/// presses the open dialog's `n`-th button, as a click on it does
	pub fn dialog_action(&mut self, n: usize) {
		let screen = self.screen.clone();
		let f = self
			.cx
			.update(|cx| screen.read(cx).dialog.as_ref().and_then(|d| d.actions.get(n).and_then(|a| a.2.clone())))
			.expect("a dialog button");
		self.cx.update_window(self.window, |_, window, cx| screen.update(cx, |s, cx| f(s, window, cx))).expect("the window");
		self.pump(20);
	}

	pub fn image(&mut self) -> RgbaImage {
		let img = self.cx.capture_screenshot(self.window).expect("a screenshot");
		let size = img.size();
		let mut px = img.into_bytes();
		for p in px.as_chunks_mut::<4>().0 {
			p.swap(0, 2);
		}
		RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, px).expect("the screenshot's pixels")
	}

	/// Virtual from the start screen's way in: the build chosen ([`virtual_lib`]), its lists read.
	pub fn play_virtual(&mut self, lib: &std::path::Path) {
		let c = self.ctl.clone();
		let p = lib.to_path_buf();
		self.rt
			.rt()
			.spawn(async move {
				c.use_build(&p).await;
			})
			.detach();
		self.until("Virtual plays with its lists read", 20.0, |c| {
			c.dot() == striso_live::controller::Dot::Virtual && !c.st().lists_loading && !c.params(Target::Keys).is_empty()
		});
	}

	/// The voice `name` chosen, its parameters read (power on is strisy, which has no voice
	/// parameters and no presets).
	pub fn play_voice(&mut self, name: &str) {
		let n = self.ctl.st().voices.iter().find(|v| v.name == name).unwrap_or_else(|| panic!("{name}")).index;
		let c = self.ctl.clone();
		self.rt.block_on(async move { c.select_voice(n).await });
		let name = name.to_string();
		self.until("the voice plays, its parameters read", 10.0, move |c| {
			c.st().voice_name == name && !c.st().lists_loading && !c.params(Target::Voice).is_empty()
		});
	}
}

/// How long [`Shot::pump`] waits for the app to settle before it fails the test.
const SETTLE: Duration = Duration::from_secs(30);

/// Nothing the app asked of the board is under way: no command sent or queued, no write unsent, no
/// value the board has not read back, the lists read. A screen drawn then shows the board's answers
/// however slow the machine.
pub fn settled(c: &AppController) -> bool {
	c.client().is_none_or(|cl| !cl.busy()) && !c.sound().any_pending() && !c.st().lists_loading
}

pub fn os() -> &'static str {
	if cfg!(windows) {
		"windows"
	} else if cfg!(target_os = "macos") {
		"macos"
	} else {
		"linux"
	}
}

fn crate_dir() -> PathBuf {
	PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// the share of pixels that differ by more than 48 in a channel
pub fn differ(a: &RgbaImage, b: &RgbaImage) -> f64 {
	if a.dimensions() != b.dimensions() {
		return 1.0;
	}
	let n = a.pixels().zip(b.pixels()).filter(|(p, q)| p.0.iter().zip(q.0.iter()).any(|(x, y)| x.abs_diff(*y) > 48)).count();
	n as f64 / (a.width() * a.height()) as f64
}

/// The screenshot into target/screens/<os>/<name>.png, against its golden (a share of the pixels
/// may differ: `tolerance`, e.g. 0.002; the board's live readouts move between runs).
pub fn check(name: &str, img: &RgbaImage, tolerance: f64) {
	let out = crate_dir().join("../target/screens").join(os());
	std::fs::create_dir_all(&out).expect("the screens folder");
	img.save(out.join(format!("{name}.png"))).expect("a screenshot written");
	let golden = crate_dir().join("tests/goldens").join(os()).join(format!("{name}.png"));
	if std::env::var_os("STRISO_UPDATE_GOLDENS").is_some() {
		std::fs::create_dir_all(golden.parent().expect("a folder")).expect("the goldens folder");
		img.save(&golden).expect("a golden written");
		return;
	}
	let Ok(want) = image::open(&golden) else {
		panic!("{}: no golden: STRISO_UPDATE_GOLDENS=1 writes it (the screenshot: {})", golden.display(), out.display());
	};
	let d = differ(img, &want.into_rgba8());
	assert!(d < tolerance, "{name}: {:.3} % of the pixels differ from {} (see {})", d * 100.0, golden.display(), out.display());
}

fn rgb(argb: u32) -> [u8; 3] {
	[(argb >> 16) as u8, (argb >> 8) as u8, argb as u8]
}

pub fn near(p: &image::Rgba<u8>, c: u32, tol: u8) -> bool {
	p.0[..3].iter().zip(rgb(c)).all(|(a, b)| a.abs_diff(b) <= tol)
}

/// how many pixels are near a colour
pub fn count(img: &RgbaImage, c: u32, tol: u8) -> usize {
	img.pixels().filter(|p| near(p, c, tol)).count()
}

/// what every screenshot must show: the window's colour in a corner, and text
pub fn sane(name: &str, img: &RgbaImage) {
	let (w, h) = img.dimensions();
	assert!(near(img.get_pixel(2, h - 3), theme::BG0, 3), "{name}: the corner is not the window's colour: {:?}", img.get_pixel(2, h - 3));
	let _ = w;
	let text = count(img, theme::TEXT1, 24) + count(img, theme::TEXT2, 16);
	assert!(text > 100, "{name}: no text drawn ({text} pixels of text1 and text2)");
}
