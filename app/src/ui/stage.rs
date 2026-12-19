//! Stage mode (DESIGN.md 4.5): the board and the chord, big, with a 24 px strip for a header.
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div};

use super::Screen;

impl Screen {
	pub(super) fn stage_view(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().size_full().into_any_element()
	}
}
