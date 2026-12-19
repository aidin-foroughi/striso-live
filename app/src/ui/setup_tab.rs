//! Setup (DESIGN.md 4.3): touch sensitivity, the key equalizer, the settings keys, Save, audio, MIDI
//! out, firmware, the engine slots.
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div};

use super::Screen;

/// Setup's own state.
#[derive(Default)]
pub struct SetupUi {}

impl Screen {
	pub(super) fn setup_tab(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}
}
