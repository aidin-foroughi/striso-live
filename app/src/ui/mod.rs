//! The window and its screens (DESIGN.md): the header (the window's title bar too), the problem
//! strip, the tab (Play, Sound, Setup) or stage mode, the console drawer, toasts, the shortcut
//! overlay. One [`Screen`] entity draws it all from the controller; nothing in it decides what the
//! board does.
//!   controls.rs    the small components: buttons, segments, the select, the toggle, the slider
//!   icons.rs       the UI's icons and the parameters' (param_icons.rs)
//!   text_input.rs  a one-line text field
pub mod accidentals;
pub mod controls;
pub mod icons;
pub mod paint;
pub mod text_input;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
	AnyElement, App, Bounds, Context, DispatchPhase, FocusHandle, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Window, canvas,
	div,
};

/// what a control does when used: the screen, the window, the context
pub type Act = Rc<dyn Fn(&mut Screen, &mut Window, &mut Context<Screen>)>;

pub fn act(f: impl Fn(&mut Screen, &mut Window, &mut Context<Screen>) + 'static) -> Option<Act> {
	Some(Rc::new(f))
}

/// a drag in progress (the pointer pressed on a control and moving)
#[derive(Clone)]
pub enum Drag {
	/// a slider: the value under the pointer (0..1), "change" while it moves, "end" at the release
	Slider { on: Rc<dyn Fn(&mut Screen, f64, &'static str, &mut Window, &mut Context<Screen>)>, bounds: Bounds<Pixels>, last: f64 },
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
	pub root: FocusHandle,
	/// fades and slides (not in the screenshots)
	pub animate: bool,
}

impl Screen {
	pub fn new(chrome: Chrome, animate: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
		let root = cx.focus_handle();
		window.focus(&root, cx);
		Self {
			chrome,
			hover: None,
			menu: None,
			drag: None,
			focus: HashMap::new(),
			layout: Rc::new(RefCell::new(HashMap::new())),
			root,
			animate,
		}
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

	fn set_hover(&mut self, id: &SharedString, on: bool, cx: &mut Context<Self>) {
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

	pub fn start_drag(&mut self, d: Drag, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
		match &d {
			Drag::Slider { on, .. } => {
				let v = slider_at(&d, at);
				on(self, v, "begin", window, cx);
			}
		}
		self.drag = Some(d);
		self.drag_to(at, false, window, cx);
	}

	fn drag_to(&mut self, at: Point<Pixels>, _fine: bool, window: &mut Window, cx: &mut Context<Self>) {
		let Some(d) = self.drag.clone() else { return };
		match d {
			Drag::Slider { on, bounds, .. } => {
				let v = slider_at(&self.drag.clone().unwrap_or(Drag::Slider { on: on.clone(), bounds, last: 0.0 }), at);
				self.drag = Some(Drag::Slider { on: on.clone(), bounds, last: v });
				on(self, v, "change", window, cx);
			}
		}
		cx.notify();
	}

	fn end_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		match self.drag.take() {
			Some(Drag::Slider { on, last, .. }) => on(self, last, "end", window, cx),
			None => {}
		}
		cx.notify();
	}

	/// while a drag goes on: the pointer's moves and its release, wherever they are
	pub fn drag_catcher(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
		self.drag.as_ref()?;
		let view = cx.entity().downgrade();
		Some(
			canvas(
				|_, _, _| (),
				move |_, _, window: &mut Window, _: &mut App| {
					let v = view.clone();
					window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
						if phase == DispatchPhase::Bubble {
							let _ = v.update(cx, |s, cx| s.drag_to(e.position, e.modifiers.shift, window, cx));
						}
					});
					let v = view.clone();
					window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
						if phase == DispatchPhase::Bubble {
							let _ = v.update(cx, |s, cx| s.end_drag(window, cx));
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
	let Drag::Slider { bounds, .. } = d;
	let x0 = f32::from(bounds.origin.x) + 9.0;
	let w = (f32::from(bounds.size.width) - 18.0).max(1.0);
	(((f32::from(at.x) - x0) / w) as f64).clamp(0.0, 1.0)
}

impl Render for Screen {
	fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let mut root = crate::theme::text(div(), crate::theme::BODY, crate::theme::TEXT1)
			.id("striso-live")
			.key_context("StrisoLive")
			.track_focus(&self.root)
			.size_full()
			.relative()
			.overflow_hidden()
			.bg(crate::theme::c(crate::theme::BG0));
		if let Some(d) = self.drag_catcher(cx) {
			root = root.child(d);
		}
		root
	}
}
