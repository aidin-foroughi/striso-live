//! A parameter's controls: the knob (drag, wheel, keys, double click resets, Alt+click locks) and
//! the on/off toggle.
use gpui::prelude::*;
use gpui::{AnyElement, Context, Window, div};
use striso_proto::protocol::Param;

use super::Screen;

impl Screen {
	/// a knob for parameter `p` of target `t`, `size` px; `enable`: the effect's on/off it depends on
	pub fn knob(
		&mut self,
		_t: i32,
		_p: &Param,
		_size: f32,
		_enable: Option<&Param>,
		_window: &mut Window,
		_cx: &mut Context<Self>,
	) -> AnyElement {
		div().into_any_element()
	}

	/// an on/off parameter: a pill toggle with its name at the right (`show_name`)
	pub fn toggle_ctl(&mut self, _t: i32, _p: &Param, _show_name: bool, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}
}
