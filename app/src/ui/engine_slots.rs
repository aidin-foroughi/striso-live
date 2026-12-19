//! The engine slots of the board that plays, and the engine library (docs/flows.md 10).
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div};

use super::Screen;

impl Screen {
	pub fn engine_slots(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}
}
