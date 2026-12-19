//! The header (DESIGN.md 3, docs/flows.md 3): brand and name, the instrument (Striso | Virtual),
//! the tabs centred, the CPU sparkline, Through PC while the Striso plays or the MIDI input while
//! Virtual plays, the status line and the one button that ends what plays. It is the window's
//! title bar too.
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div};

use super::Screen;
use crate::theme;

impl Screen {
	pub(super) fn header(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().h(gpui::px(theme::HEADER)).flex_none().into_any_element()
	}
}

/// Linux: the window's edges resize it (the OS gives a window with its own bar no frame of its own)
pub(super) fn resize_edges(_window: &Window) -> AnyElement {
	div().into_any_element()
}
