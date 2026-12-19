//! Sound (DESIGN.md 4.2): every voice and effect parameter, your sounds, the morph pad.
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div};

use super::Screen;

/// Sound's own state.
#[derive(Default)]
pub struct SoundUi {
	/// something moves (the morph pad's glide): the frame loop runs at 60 Hz
	pub animating: bool,
}

impl Screen {
	pub(super) fn sound_tab(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}
}
