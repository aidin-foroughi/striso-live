//! The window's furniture (the Flutter chrome.dart's): the brand mark, the status dot, the problem
//! strip under the header, toasts, the invite on the board while nothing plays, dialogs, the
//! shortcut overlay; and the app's keys (home.dart's).
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Stateful, Div, Window, div};

use super::{Act, Screen};

/// The shell's own state (the console's scroll, a toast's hover…).
#[derive(Default)]
pub struct ShellUi {}

/// A dialog over everything (StrisoDialog): bg1, radius 12, the shadow, a scrim behind; its title,
/// its body (drawn by `body`) and its buttons (the last one the primary). Esc or a click on the
/// scrim closes it (`on_close`).
pub struct Dialog {
	pub id: String,
	pub title: String,
	pub body: Rc<dyn Fn(&mut Screen, &mut Window, &mut Context<Screen>) -> AnyElement>,
	/// label, whether it is the primary one, what it does (None: disabled)
	pub actions: Vec<(String, bool, Option<Act>)>,
	pub width: f32,
	pub on_close: Option<Act>,
}

impl Screen {
	pub fn open_dialog(&mut self, d: Dialog) {
		self.menu = None;
		self.dialog = Some(d);
	}

	pub fn close_dialog(&mut self) {
		self.dialog = None;
	}

	/// the app's keys on the root (home.dart's)
	pub(super) fn bind_keys(&mut self, root: Stateful<Div>, _cx: &mut Context<Self>) -> Stateful<Div> {
		root
	}

	pub(super) fn banner_bar(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	pub(super) fn toast_layer(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	pub(super) fn shortcut_overlay(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	pub(super) fn dialog_layer(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	/// On the board while nothing plays (no card): the title, one sentence, the actions (the
	/// controller's Invite); nothing while a board plays.
	pub fn invite_card(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}
}
