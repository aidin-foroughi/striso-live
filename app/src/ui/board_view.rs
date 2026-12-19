//! The instrument (DESIGN.md 4.1 and 5): the plate, the keys from the board's key layout, the
//! pressure heat, strikes, motion; the overlays (the key equalizer, the settings keys).
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div};

use super::Screen;

impl Screen {
	/// The board, dimmed while nothing plays (45%) or saving (60%), with the invite over it.
	/// `overlays`: Setup's key equalizer and settings keys; `label_scale`: bigger labels (stage).
	pub fn board_stage(&mut self, _overlays: bool, _label_scale: f32, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().size_full().into_any_element()
	}
}
