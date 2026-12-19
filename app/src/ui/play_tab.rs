//! Play (DESIGN.md 4.1): the engines and their presets, the board with its toolbar and the
//! harmony strip, the hero knobs. Shared with the other tabs: the list row, the sound's name, Save
//! as, a sound's menu, the board's toolbar.
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Context, Div, Stateful, Window, div};
use striso_proto::params::Preset;

use super::controls::MenuItem;
use super::{Act, Screen};

/// Play's own state.
#[derive(Default)]
pub struct PlayUi {
	/// the board moves (keys fading, strikes): the frame loop runs at 60 Hz
	pub animating: bool,
}

/// what builds a menu's items when it opens
pub type MenuOf = Rc<dyn Fn(&Screen) -> Vec<MenuItem>>;

/// A row of a list (voices, presets, your sounds): the current one in text1 with an accent dot,
/// others text2; `pending` faint until the board confirms; `ghost` an action ("+ Save current");
/// `edited` a small accent pip; `menu` its "…" menu.
#[derive(Default)]
pub struct ListRow {
	pub id: String,
	pub label: String,
	pub tooltip: String,
	pub current: bool,
	pub pending: bool,
	pub ghost: bool,
	pub edited: bool,
	pub dot_always: bool,
	/// the dot's colour (0xAARRGGBB), else the accent
	pub dot: Option<u32>,
	pub on: Option<Act>,
	pub menu: Option<MenuOf>,
}

impl Screen {
	pub(super) fn play_tab(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	/// the board's toolbar: the key and scale, the label mode, the colour mode, the tuning chip,
	/// Mono (and the sound's name in the narrow layout)
	pub fn play_toolbar(&mut self, _show_sound: bool, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	pub fn list_row(&mut self, r: ListRow, _window: &mut Window, _cx: &mut Context<Self>) -> Stateful<Div> {
		div().id(gpui::ElementId::Name(r.id.into()))
	}

	/// the current sound's name (sound size, or `size`), its engine in the engine's colour under it
	/// when `stacked`
	pub fn sound_name(&mut self, _size: f32, _stacked: bool, _window: &mut Window, _cx: &mut Context<Self>) -> AnyElement {
		div().into_any_element()
	}

	/// Save the sound as… (a name): the dialog
	pub fn save_sound_as(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

	/// a saved sound's menu: rename, export, delete
	pub fn sound_menu(&self, _p: &Preset) -> Vec<MenuItem> {
		Vec::new()
	}
}
