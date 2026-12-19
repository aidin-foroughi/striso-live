//! Audio (the Flutter audio.dart): Setup's audio section; the header's Through PC toggle, its level
//! pip and the recording time.
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div};

use super::Screen;

impl Screen {
	/// Setup › Audio
	pub fn audio_section(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	/// the header's Through PC: a toggle (with its label when `label`) and the input's level pip
	pub fn through_toggle(&mut self, _label: bool, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	/// the header's recording time while recording (a click stops it); nothing otherwise
	pub fn rec_indicator(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}
}
