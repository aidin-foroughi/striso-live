//! The window and its screens (DESIGN.md): the header (the window's title bar too), the problem
//! strip, the tab (Play, Sound, Setup) or stage mode, the console drawer, toasts, the shortcut
//! overlay, dialogs. One [`Screen`] entity draws it all from the controller; nothing in it decides
//! what the board does: it reads the controller ([`AppController::st`] and its getters) and calls its
//! actions.
//!   controls.rs     the small components: buttons, segments, the select, the toggle, the slider
//!   icons.rs        the UI's icons and the parameters' (param_icons.rs)
//!   paint.rs        a canvas's painter; accidentals.rs the quarter-tone accidentals
//!   text_input.rs   a one-line text field
//!   chrome.rs       the brand mark, the status dot, the problem strip, toasts, the invite on the
//!                   board, dialogs, the shortcut overlay
//!   header.rs       the header (the window's bar): the instrument, the tabs, CPU, Through PC or the
//!                   MIDI input, the status, the end button, the window's buttons
//!   build_picker.rs the Virtual build chooser, the problems' fixes; midi_picker.rs the Input menu
//!   console.rs      the console drawer
//!   play_tab.rs, board_view.rs, live_panel.rs, voice_keys.rs, scale_picker.rs, presets.rs,
//!   stage.rs        Play: the engines, the board, the harmony strip, the hero knobs; stage mode
//!   sound_tab.rs, knobs.rs, morph.rs   Sound: every parameter, your sounds, the morph pad
//!   setup_tab.rs, audio.rs, engine_slots.rs   Setup: touch, the key equalizer, settings keys,
//!                   Save, audio, MIDI out, firmware, the engine slots
pub mod accidentals;
pub mod audio;
pub mod board_view;
pub mod build_picker;
pub mod chrome;
pub mod console;
pub mod controls;
pub mod engine_slots;
pub mod header;
pub mod icons;
pub mod knobs;
pub mod live_panel;
pub mod midi_picker;
pub mod morph;
pub mod paint;
pub mod play_tab;
pub mod presets;
pub mod scale_picker;
pub mod setup_tab;
pub mod sound_tab;
pub mod stage;
pub mod text_input;
pub mod voice_keys;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::prelude::*;
use gpui::{
	AnyElement, App, Bounds, Context, DispatchPhase, Entity, FocusHandle, Modifiers, MouseMoveEvent, MouseUpEvent, Pixels, Point,
	SharedString, Task, Window, canvas, div,
};
use striso_proto::rt::Subscription;

use crate::controller::AppController;
use crate::theme;

/// what a control does when used: the screen, the window, the context
pub type Act = Rc<dyn Fn(&mut Screen, &mut Window, &mut Context<Screen>)>;

pub fn act(f: impl Fn(&mut Screen, &mut Window, &mut Context<Screen>) + 'static) -> Option<Act> {
	Some(Rc::new(f))
}

/// a value set from a control: the value (a slider's 0..1), the phase ("begin", "change", "end")
pub type ValueAct = Rc<dyn Fn(&mut Screen, f64, &'static str, &mut Window, &mut Context<Screen>)>;
/// an on/off set from a control
pub type BoolAct = Rc<dyn Fn(&mut Screen, bool, &mut Window, &mut Context<Screen>)>;
/// an item of a row chosen (its index)
pub type IndexAct = Rc<dyn Fn(&mut Screen, usize, &mut Window, &mut Context<Screen>)>;
/// an arrow key: the direction (+1, -1) and whether Shift is down (fine)
pub type ArrowAct = Rc<dyn Fn(&mut Screen, i32, bool, &mut Window, &mut Context<Screen>)>;
/// what draws an element (a dialog's body)
pub type Build = Rc<dyn Fn(&mut Screen, &mut Window, &mut Context<Screen>) -> AnyElement>;

/// a pointer drag's moves: where the pointer is, the keys held
pub type DragMove = Rc<dyn Fn(&mut Screen, Point<Pixels>, Modifiers, &mut Window, &mut Context<Screen>)>;

/// a drag in progress (the pointer pressed on a control and moving), wherever the pointer goes
#[derive(Clone)]
pub enum Drag {
	/// a slider: the value under the pointer (0..1), "change" while it moves, "end" at the release
	Slider { on: ValueAct, bounds: Bounds<Pixels>, last: f64 },
	/// anything else (a knob, the board, the morph pad): its moves and its release
	Pointer { on_move: DragMove, on_up: DragMove },
}

/// The window around the screen, as the header needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chrome {
	/// the header draws minimize, maximize and close itself (Windows, Linux); false where the OS
	/// draws its own over the bar (macOS's traffic lights)
	pub draws_controls: bool,
	/// the OS's own buttons sit at the bar's left (macOS)
	pub traffic_lights: bool,
	/// the header is the window's bar (the app's window); false: a header only (tests)
	pub window_bar: bool,
}

impl Chrome {
	/// the app's own window on this OS
	pub fn native() -> Self {
		Self { draws_controls: !cfg!(target_os = "macos"), traffic_lights: cfg!(target_os = "macos"), window_bar: true }
	}
}

pub struct Screen {
	pub ctl: Rc<AppController>,
	pub chrome: Chrome,
	/// the control under the pointer (its id)
	hover: Option<SharedString>,
	/// the open popover menu (the id of what opened it)
	pub menu: Option<SharedString>,
	drag: Option<Drag>,
	/// every control's focus, by its name (the Tab order is the order they are drawn in)
	focus: HashMap<SharedString, FocusHandle>,
	/// where painted controls were last drawn, by id (a slider's track for its drag)
	pub layout: Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
	/// the text fields, by id (made the first time they are asked for)
	inputs: HashMap<SharedString, Entity<text_input::TextInput>>,
	pub root: FocusHandle,
	/// fades and slides (not in the screenshots)
	pub animate: bool,
	/// the dialog over everything, if one is open
	pub dialog: Option<chrome::Dialog>,
	/// the areas' own state (the board's hover and smoothing, the morph pad's drag, menus…)
	pub play: play_tab::PlayUi,
	pub sound: sound_tab::SoundUi,
	pub setup: setup_tab::SetupUi,
	pub shell: chrome::ShellUi,
	/// when the last frame ran (the board's smoothing, the controller's frame)
	last_frame: Option<Instant>,
	/// the controller's signals since the last frame: something to draw
	dirty: Rc<Cell<bool>>,
	_subs: Vec<Subscription>,
	_tasks: Vec<Task<()>>,
}

impl Screen {
	/// The screen over a controller. `poll`: run the app's frame loop (the controller's frame, the
	/// redraws its signals ask for); the tests drive frames themselves ([`Screen::tick`]).
	pub fn new(ctl: Rc<AppController>, chrome: Chrome, poll: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
		let root = cx.focus_handle();
		window.focus(&root, cx);
		let dirty = Rc::new(Cell::new(true));
		let (wake_tx, mut wake_rx) = mpsc::unbounded::<()>();
		let mut subs = Vec::new();
		let mut watch = |sig: &striso_proto::rt::Signal<()>| {
			let d = dirty.clone();
			let tx = wake_tx.clone();
			subs.push(sig.listen(move |_| {
				if !d.replace(true) {
					let _ = tx.unbounded_send(());
				}
			}));
		};
		for sig in [
			&ctl.changed,
			&ctl.audio_state,
			&ctl.audio_levels,
			&ctl.values,
			&ctl.stats,
			&ctl.toasts_changed,
			&ctl.morph_pulse,
			&ctl.live_changed,
		] {
			watch(sig);
		}
		watch(&crate::app_log::app_log().changed);
		let mut tasks = Vec::new();
		if poll {
			// The app's frame loop: while a board plays (or something moves), the controller's frame
			// at 60 Hz (the harmony readout, the morph's glide, the parameters' writes, the readouts)
			// and a redraw when its signals asked for one; while nothing plays it sleeps until a
			// signal wakes it (or 4 times a second).
			tasks.push(cx.spawn(async move |this, cx| {
				loop {
					let busy = this.update(cx, |s, _| s.busy()).unwrap_or(false);
					if busy {
						cx.background_executor().timer(Duration::from_millis(16)).await;
						while wake_rx.try_recv().is_ok() {}
					} else {
						let t = cx.background_executor().timer(Duration::from_millis(250));
						let w = wake_rx.next();
						futures::pin_mut!(t, w);
						let _ = futures::future::select(t, w).await;
					}
					if this.update(cx, |s, cx| s.tick(cx)).is_err() {
						break;
					}
				}
			}));
		}
		Self {
			ctl,
			chrome,
			hover: None,
			menu: None,
			drag: None,
			focus: HashMap::new(),
			layout: Rc::new(RefCell::new(HashMap::new())),
			inputs: HashMap::new(),
			root,
			animate: poll,
			dialog: None,
			play: Default::default(),
			sound: Default::default(),
			setup: Default::default(),
			shell: Default::default(),
			last_frame: None,
			dirty,
			_subs: subs,
			_tasks: tasks,
		}
	}

	/// Something plays or moves: the frame loop runs at 60 Hz.
	fn busy(&self) -> bool {
		self.ctl.connected() || self.play.animating || self.sound.animating || self.drag.is_some()
	}

	/// One frame: the controller's, then a redraw when anything asked for one.
	pub fn tick(&mut self, cx: &mut Context<Self>) {
		let now = Instant::now();
		let dt = self.last_frame.map_or(16.0, |t| (now - t).as_secs_f64() * 1000.0).min(100.0);
		self.last_frame = Some(now);
		self.ctl.frame(self.ctl.clock_ms(), dt);
		if self.dirty.replace(false) || self.play.animating || self.sound.animating {
			cx.notify();
		}
	}

	/// Runs one of the controller's actions (they are async: they talk to the board) on its
	/// runtime; the screen redraws from its signals.
	pub fn run<F, Fut>(&self, f: F)
	where
		F: FnOnce(Rc<AppController>) -> Fut,
		Fut: Future<Output = ()> + 'static,
	{
		let fut = f(self.ctl.clone());
		self.ctl.rt.spawn(fut).detach();
	}

	/// the pointer over a control at once (the screenshots): its id
	pub fn show_hover(&mut self, id: &str) {
		self.hover = Some(SharedString::from(id.to_string()));
	}

	/// the name of the control with the keyboard's focus (the tests walk the Tab order by it)
	pub fn focused(&self, window: &Window) -> Option<SharedString> {
		self.focus.iter().find(|(_, h)| h.is_focused(window)).map(|(n, _)| n.clone())
	}

	/// a control's focus (made the first time it is drawn)
	fn focus_of(&mut self, name: &SharedString, cx: &mut Context<Self>) -> FocusHandle {
		self.focus.entry(name.clone()).or_insert_with(|| cx.focus_handle().tab_stop(true)).clone()
	}

	pub fn is_hover(&self, id: &str) -> bool {
		self.hover.as_ref().is_some_and(|h| h == id)
	}

	pub fn set_hover(&mut self, id: &SharedString, on: bool, cx: &mut Context<Self>) {
		if on {
			if self.hover.as_ref() != Some(id) {
				self.hover = Some(id.clone());
				cx.notify();
			}
		} else if self.hover.as_ref() == Some(id) {
			self.hover = None;
			cx.notify();
		}
	}

	/// opens a popover menu (the id of what opens it), or closes it when it is the one open
	pub fn toggle_menu(&mut self, id: &SharedString) {
		self.menu = if self.menu.as_ref() == Some(id) { None } else { Some(id.clone()) };
	}

	/// A text field by its id (made with `initial` the first time); `setup` configures a new one
	/// (its limits, what Enter and Esc do).
	pub fn text_field(
		&mut self,
		id: &str,
		initial: &str,
		placeholder: &str,
		setup: impl FnOnce(text_input::TextInput) -> text_input::TextInput,
		cx: &mut Context<Self>,
	) -> Entity<text_input::TextInput> {
		let key = SharedString::from(id.to_string());
		if let Some(e) = self.inputs.get(&key) {
			return e.clone();
		}
		let e = cx.new(|cx| setup(text_input::TextInput::new(cx, initial, placeholder)));
		self.inputs.insert(key, e.clone());
		e
	}

	/// a text field's current text (empty when there is none)
	pub fn field_text(&self, id: &str, cx: &App) -> String {
		self.inputs.get(id).map(|e| e.read(cx).content.clone()).unwrap_or_default()
	}

	/// forgets a text field (a dialog that closed: the next one starts fresh)
	pub fn drop_field(&mut self, id: &str) {
		self.inputs.remove(id);
	}

	pub fn start_drag(&mut self, d: Drag, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
		if let Drag::Slider { on, .. } = &d {
			let v = slider_at(&d, at);
			on(self, v, "begin", window, cx);
		}
		self.drag = Some(d);
		self.drag_to(at, Modifiers::default(), window, cx);
	}

	fn drag_to(&mut self, at: Point<Pixels>, mods: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
		let Some(d) = self.drag.clone() else { return };
		match d {
			Drag::Slider { on, bounds, .. } => {
				let v = slider_at(&Drag::Slider { on: on.clone(), bounds, last: 0.0 }, at);
				self.drag = Some(Drag::Slider { on: on.clone(), bounds, last: v });
				on(self, v, "change", window, cx);
			}
			Drag::Pointer { on_move, .. } => on_move(self, at, mods, window, cx),
		}
		cx.notify();
	}

	fn end_drag(&mut self, at: Point<Pixels>, mods: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
		match self.drag.take() {
			Some(Drag::Slider { on, last, .. }) => on(self, last, "end", window, cx),
			Some(Drag::Pointer { on_up, .. }) => on_up(self, at, mods, window, cx),
			None => {}
		}
		cx.notify();
	}

	/// while a drag goes on: the pointer's moves and its release, wherever they are
	fn drag_catcher(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
		self.drag.as_ref()?;
		let view = cx.entity().downgrade();
		Some(
			canvas(
				|_, _, _| (),
				move |_, _, window: &mut Window, _: &mut App| {
					let v = view.clone();
					window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
						if phase == DispatchPhase::Bubble {
							let _ = v.update(cx, |s, cx| s.drag_to(e.position, e.modifiers, window, cx));
						}
					});
					let v = view.clone();
					window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
						if phase == DispatchPhase::Bubble {
							let _ = v.update(cx, |s, cx| s.end_drag(e.position, e.modifiers, window, cx));
						}
					});
				},
			)
			.absolute()
			.size_0()
			.into_any_element(),
		)
	}
}

/// a slider's value under the pointer (its thumb's travel is the track less 9 px at each end)
fn slider_at(d: &Drag, at: Point<Pixels>) -> f64 {
	let Drag::Slider { bounds, .. } = d else { return 0.0 };
	let x0 = f32::from(bounds.origin.x) + 9.0;
	let w = (f32::from(bounds.size.width) - 18.0).max(1.0);
	(((f32::from(at.x) - x0) / w) as f64).clamp(0.0, 1.0)
}

impl Render for Screen {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let (stage, tab, shortcuts) = {
			let st = self.ctl.st();
			(st.stage, st.tab, st.shortcuts_open)
		};
		let mut root = theme::text(div(), theme::BODY, theme::TEXT1)
			.id("striso-live")
			.key_context("StrisoLive")
			.track_focus(&self.root)
			.size_full()
			.relative()
			.overflow_hidden()
			.bg(theme::c(theme::BG0));
		root = self.bind_keys(root, cx);
		root = self.preset_drop_target(root, cx);
		root = if stage {
			root.child(self.stage_view(window, cx))
		} else {
			let header = self.header(window, cx);
			let banner = self.banner_bar(window, cx);
			let body = match tab {
				crate::controller::AppTab::Play => self.play_tab(window, cx),
				crate::controller::AppTab::Sound => self.sound_tab(window, cx),
				crate::controller::AppTab::Setup => self.setup_tab(window, cx),
			};
			let console = self.console_drawer(window, cx);
			root.child(
				div()
					.flex()
					.flex_col()
					.size_full()
					.child(header)
					.child(banner)
					.child(div().flex_1().min_h_0().relative().child(body))
					.child(console),
			)
		};
		root = root.child(self.toast_layer(window, cx));
		if shortcuts {
			root = root.child(self.shortcut_overlay(window, cx));
		}
		if self.dialog.is_some() {
			root = root.child(self.dialog_layer(window, cx));
		}
		if let Some(d) = self.drag_catcher(cx) {
			root = root.child(d);
		}
		if self.chrome.window_bar && cfg!(all(unix, not(target_os = "macos"))) {
			root = root.child(header::resize_edges(window));
		}
		root
	}
}
