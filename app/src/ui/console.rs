//! The console drawer: the log, the board's replies, a command line (the Flutter console.dart).
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div};

use super::Screen;

impl Screen {
	pub(super) fn console_drawer(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}
}
