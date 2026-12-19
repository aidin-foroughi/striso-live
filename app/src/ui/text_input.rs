//! A one-line text field (DESIGN.md's input: bg0, a hairline, the accent when focused, the
//! placeholder in text3): the sound's name in Save as, a preset's title and description, the
//! console's command. GPUI has no text field of its own; this one is the OS's text input through
//! GPUI's `EntityInputHandler` (so IME and dead keys work), with the keys a field has: the arrows
//! (Shift selects), Home and End, Backspace and Delete, select all, cut, copy and paste, Enter
//! (submit) and Esc (cancel).
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
	App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
	GlobalElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ShapedLine,
	SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, px, relative, size,
};

use crate::theme::{self, c, text};

actions!(
	text_input,
	[Backspace, Delete, Left, Right, SelectLeft, SelectRight, SelectAll, Home, End, Paste, Cut, Copy, Submit, Cancel, WordLeft, WordRight]
);

/// The keys of every text field (bound once, at the start).
pub fn bind_keys(cx: &mut App) {
	let c = Some("TextInput");
	cx.bind_keys([
		KeyBinding::new("backspace", Backspace, c),
		KeyBinding::new("delete", Delete, c),
		KeyBinding::new("left", Left, c),
		KeyBinding::new("right", Right, c),
		KeyBinding::new("shift-left", SelectLeft, c),
		KeyBinding::new("shift-right", SelectRight, c),
		KeyBinding::new("home", Home, c),
		KeyBinding::new("end", End, c),
		KeyBinding::new("enter", Submit, c),
		KeyBinding::new("escape", Cancel, c),
		KeyBinding::new("ctrl-a", SelectAll, c),
		KeyBinding::new("ctrl-v", Paste, c),
		KeyBinding::new("ctrl-c", Copy, c),
		KeyBinding::new("ctrl-x", Cut, c),
		KeyBinding::new("ctrl-left", WordLeft, c),
		KeyBinding::new("ctrl-right", WordRight, c),
		KeyBinding::new("cmd-a", SelectAll, c),
		KeyBinding::new("cmd-v", Paste, c),
		KeyBinding::new("cmd-c", Copy, c),
		KeyBinding::new("cmd-x", Cut, c),
		KeyBinding::new("alt-left", WordLeft, c),
		KeyBinding::new("alt-right", WordRight, c),
	]);
}

type Callback = Rc<dyn Fn(&str, &mut Window, &mut App)>;

pub struct TextInput {
	focus: FocusHandle,
	pub content: String,
	pub placeholder: SharedString,
	/// at most this many bytes (the board's limits), None: any
	pub max_len: Option<usize>,
	/// in the mono font (the console's command)
	pub mono: bool,
	selected: Range<usize>,
	reversed: bool,
	marked: Option<Range<usize>>,
	last_layout: Option<ShapedLine>,
	last_bounds: Option<Bounds<Pixels>>,
	selecting: bool,
	on_change: Option<Callback>,
	on_submit: Option<Callback>,
	on_cancel: Option<Callback>,
}

impl TextInput {
	pub fn new(cx: &mut Context<Self>, content: &str, placeholder: &str) -> Self {
		let n = content.len();
		Self {
			focus: cx.focus_handle().tab_stop(true),
			content: content.to_string(),
			placeholder: SharedString::from(placeholder.to_string()),
			max_len: None,
			mono: false,
			selected: n..n,
			reversed: false,
			marked: None,
			last_layout: None,
			last_bounds: None,
			selecting: false,
			on_change: None,
			on_submit: None,
			on_cancel: None,
		}
	}

	pub fn on_change(mut self, f: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
		self.on_change = Some(Rc::new(f));
		self
	}

	pub fn on_submit(mut self, f: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
		self.on_submit = Some(Rc::new(f));
		self
	}

	pub fn on_cancel(mut self, f: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
		self.on_cancel = Some(Rc::new(f));
		self
	}

	/// The text, replaced (the cursor at its end).
	pub fn set_text(&mut self, s: &str, cx: &mut Context<Self>) {
		self.content = s.to_string();
		self.selected = s.len()..s.len();
		self.marked = None;
		cx.notify();
	}

	/// Everything selected (a field that opens with a name in it).
	pub fn select_everything(&mut self, cx: &mut Context<Self>) {
		self.selected = 0..self.content.len();
		cx.notify();
	}

	fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
		cx.notify();
		if let Some(f) = self.on_change.clone() {
			let s = self.content.clone();
			cx.defer_in(window, move |_, window, cx| f(&s, window, cx));
		}
	}

	fn cursor(&self) -> usize {
		if self.reversed { self.selected.start } else { self.selected.end }
	}

	fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
		self.selected = offset..offset;
		cx.notify();
	}

	fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
		if self.reversed {
			self.selected.start = offset;
		} else {
			self.selected.end = offset;
		}
		if self.selected.end < self.selected.start {
			self.reversed = !self.reversed;
			self.selected = self.selected.end..self.selected.start;
		}
		cx.notify();
	}

	fn prev(&self, offset: usize) -> usize {
		self.content[..offset].char_indices().next_back().map_or(0, |(i, _)| i)
	}

	fn next(&self, offset: usize) -> usize {
		self.content[offset..].chars().next().map_or(self.content.len(), |ch| offset + ch.len_utf8())
	}

	fn word_left(&self, offset: usize) -> usize {
		let s = &self.content[..offset];
		let t = s.trim_end();
		t.rfind(char::is_whitespace).map_or(0, |i| i + 1)
	}

	fn word_right(&self, offset: usize) -> usize {
		let s = &self.content[offset..];
		let skip = s.len() - s.trim_start().len();
		s[skip..].find(char::is_whitespace).map_or(self.content.len(), |i| offset + skip + i)
	}

	fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
		let to = if self.selected.is_empty() { self.prev(self.cursor()) } else { self.selected.start };
		self.move_to(to, cx);
	}

	fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
		let to = if self.selected.is_empty() { self.next(self.cursor()) } else { self.selected.end };
		self.move_to(to, cx);
	}

	fn word_left_action(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
		let to = self.word_left(self.cursor());
		self.move_to(to, cx);
	}

	fn word_right_action(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
		let to = self.word_right(self.cursor());
		self.move_to(to, cx);
	}

	fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
		let to = self.prev(self.cursor());
		self.select_to(to, cx);
	}

	fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
		let to = self.next(self.cursor());
		self.select_to(to, cx);
	}

	fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
		self.select_everything(cx);
	}

	fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
		self.move_to(0, cx);
	}

	fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
		self.move_to(self.content.len(), cx);
	}

	fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
		if self.selected.is_empty() {
			let p = self.prev(self.cursor());
			self.select_to(p, cx);
		}
		self.replace_text_in_range(None, "", window, cx);
	}

	fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
		if self.selected.is_empty() {
			let n = self.next(self.cursor());
			self.select_to(n, cx);
		}
		self.replace_text_in_range(None, "", window, cx);
	}

	fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
		if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
			// one line: a pasted newline becomes a space
			self.replace_text_in_range(None, &t.replace(['\r', '\n'], " "), window, cx);
		}
	}

	fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
		if !self.selected.is_empty() {
			cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected.clone()].to_string()));
		}
	}

	fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
		if !self.selected.is_empty() {
			cx.write_to_clipboard(ClipboardItem::new_string(self.content[self.selected.clone()].to_string()));
			self.replace_text_in_range(None, "", window, cx);
		}
	}

	fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
		if let Some(f) = self.on_submit.clone() {
			let s = self.content.clone();
			cx.defer_in(window, move |_, window, cx| f(&s, window, cx));
		}
	}

	fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
		match self.on_cancel.clone() {
			Some(f) => {
				let s = self.content.clone();
				cx.defer_in(window, move |_, window, cx| f(&s, window, cx));
			}
			None => cx.propagate(),
		}
	}

	fn index_at(&self, p: Point<Pixels>) -> usize {
		let (Some(b), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref()) else { return 0 };
		if p.x <= b.left() {
			return 0;
		}
		line.closest_index_for_x(p.x - b.left()).min(self.content.len())
	}

	fn mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
		window.focus(&self.focus, cx);
		self.selecting = true;
		let i = self.index_at(e.position);
		if e.click_count >= 2 {
			self.select_everything(cx);
		} else if e.modifiers.shift {
			self.select_to(i, cx);
		} else {
			self.move_to(i, cx);
		}
	}

	fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
		self.selecting = false;
	}

	fn mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
		if self.selecting {
			let i = self.index_at(e.position);
			self.select_to(i, cx);
		}
	}

	fn offset_to_utf16(&self, offset: usize) -> usize {
		self.content[..offset.min(self.content.len())].encode_utf16().count()
	}

	fn offset_from_utf16(&self, offset: usize) -> usize {
		let mut n = 0;
		for (i, ch) in self.content.char_indices() {
			if n >= offset {
				return i;
			}
			n += ch.len_utf16();
		}
		self.content.len()
	}

	fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
		self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
	}

	fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
		self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
	}
}

impl EntityInputHandler for TextInput {
	fn text_for_range(
		&mut self,
		r: Range<usize>,
		adjusted: &mut Option<Range<usize>>,
		_: &mut Window,
		_: &mut Context<Self>,
	) -> Option<String> {
		let r = self.range_from_utf16(&r);
		adjusted.replace(self.range_to_utf16(&r));
		Some(self.content[r].to_string())
	}

	fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
		Some(UTF16Selection { range: self.range_to_utf16(&self.selected), reversed: self.reversed })
	}

	fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
		self.marked.as_ref().map(|r| self.range_to_utf16(r))
	}

	fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
		self.marked = None;
	}

	fn replace_text_in_range(&mut self, r: Option<Range<usize>>, new: &str, window: &mut Window, cx: &mut Context<Self>) {
		let r = r.as_ref().map(|r| self.range_from_utf16(r)).or(self.marked.clone()).unwrap_or(self.selected.clone());
		let mut new = new.to_string();
		if let Some(max) = self.max_len {
			let room = max.saturating_sub(self.content.len() - (r.end - r.start));
			while new.len() > room {
				new.pop();
			}
		}
		self.content = format!("{}{}{}", &self.content[..r.start], new, &self.content[r.end..]);
		let at = r.start + new.len();
		self.selected = at..at;
		self.marked = None;
		self.changed(window, cx);
	}

	fn replace_and_mark_text_in_range(
		&mut self,
		r: Option<Range<usize>>,
		new: &str,
		sel: Option<Range<usize>>,
		window: &mut Window,
		cx: &mut Context<Self>,
	) {
		let r = r.as_ref().map(|r| self.range_from_utf16(r)).or(self.marked.clone()).unwrap_or(self.selected.clone());
		self.content = format!("{}{}{}", &self.content[..r.start], new, &self.content[r.end..]);
		self.marked = if new.is_empty() { None } else { Some(r.start..r.start + new.len()) };
		self.selected = sel
			.as_ref()
			.map(|s| {
				let s = r.start + s.start..r.start + s.end;
				s.start.min(self.content.len())..s.end.min(self.content.len())
			})
			.unwrap_or(r.start + new.len()..r.start + new.len());
		self.changed(window, cx);
	}

	fn bounds_for_range(&mut self, r: Range<usize>, b: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
		let line = self.last_layout.as_ref()?;
		let r = self.range_from_utf16(&r);
		Some(Bounds::from_corners(
			point(b.left() + line.x_for_index(r.start), b.top()),
			point(b.left() + line.x_for_index(r.end), b.bottom()),
		))
	}

	fn character_index_for_point(&mut self, p: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
		let b = self.last_bounds?;
		let line = self.last_layout.as_ref()?;
		let i = line.index_for_x(b.localize(&p)?.x)?;
		Some(self.offset_to_utf16(i))
	}
}

impl Focusable for TextInput {
	fn focus_handle(&self, _: &App) -> FocusHandle {
		self.focus.clone()
	}
}

impl Render for TextInput {
	fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
		let focused = self.focus.is_focused(window);
		let base = if self.mono { theme::mono(div(), 12.0, theme::TEXT1) } else { text(div(), theme::BODY, theme::TEXT1) };
		base.id("text-input")
			.key_context("TextInput")
			.track_focus(&self.focus)
			.cursor(CursorStyle::IBeam)
			.on_action(cx.listener(Self::backspace))
			.on_action(cx.listener(Self::delete))
			.on_action(cx.listener(Self::left))
			.on_action(cx.listener(Self::right))
			.on_action(cx.listener(Self::word_left_action))
			.on_action(cx.listener(Self::word_right_action))
			.on_action(cx.listener(Self::select_left))
			.on_action(cx.listener(Self::select_right))
			.on_action(cx.listener(Self::select_all))
			.on_action(cx.listener(Self::home))
			.on_action(cx.listener(Self::end))
			.on_action(cx.listener(Self::paste))
			.on_action(cx.listener(Self::cut))
			.on_action(cx.listener(Self::copy))
			.on_action(cx.listener(Self::submit))
			.on_action(cx.listener(Self::cancel))
			.on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
			.on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
			.on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
			.on_mouse_move(cx.listener(Self::mouse_move))
			.h(px(theme::CONTROL))
			.w_full()
			.px(px(theme::S))
			.flex()
			.items_center()
			.bg(c(theme::BG0))
			.border_1()
			.border_color(c(if focused { theme::ACCENT } else { theme::HAIRLINE }))
			.rounded(px(theme::RADIUS_SMALL))
			.child(TextLine { input: cx.entity() })
	}
}

/// The field's line: its text (or the placeholder), the selection and the caret.
struct TextLine {
	input: Entity<TextInput>,
}

struct Prepainted {
	line: Option<ShapedLine>,
	caret: Option<PaintQuad>,
	selection: Option<PaintQuad>,
}

impl Element for TextLine {
	type RequestLayoutState = ();
	type PrepaintState = Prepainted;

	fn id(&self) -> Option<ElementId> {
		None
	}

	fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
		None
	}

	fn request_layout(
		&mut self,
		_: Option<&GlobalElementId>,
		_: Option<&gpui::InspectorElementId>,
		window: &mut Window,
		cx: &mut App,
	) -> (LayoutId, ()) {
		let mut style = Style::default();
		style.size.width = relative(1.).into();
		style.size.height = window.line_height().into();
		(window.request_layout(style, [], cx), ())
	}

	fn prepaint(
		&mut self,
		_: Option<&GlobalElementId>,
		_: Option<&gpui::InspectorElementId>,
		bounds: Bounds<Pixels>,
		_: &mut (),
		window: &mut Window,
		cx: &mut App,
	) -> Prepainted {
		let input = self.input.read(cx);
		let style = window.text_style();
		let empty = input.content.is_empty();
		let shown: SharedString = if empty { input.placeholder.clone() } else { input.content.clone().into() };
		let run = TextRun {
			len: shown.len(),
			font: style.font(),
			color: if empty { c(theme::TEXT3) } else { style.color },
			background_color: None,
			underline: None,
			strikethrough: None,
		};
		let runs = match (&input.marked, empty) {
			(Some(m), false) => [
				TextRun { len: m.start, ..run.clone() },
				TextRun {
					len: m.end - m.start,
					underline: Some(UnderlineStyle { color: Some(run.color), thickness: px(1.0), wavy: false }),
					..run.clone()
				},
				TextRun { len: shown.len() - m.end, ..run },
			]
			.into_iter()
			.filter(|r| r.len > 0)
			.collect(),
			_ => vec![run],
		};
		let font_size = style.font_size.to_pixels(window.rem_size());
		let line = window.text_system().shape_line(shown, font_size, &runs, None);
		let at = |i: usize| if empty { px(0.0) } else { line.x_for_index(i) };
		let (selection, caret) = if input.selected.is_empty() {
			let x = at(input.cursor());
			(None, Some(fill(Bounds::new(point(bounds.left() + x, bounds.top()), size(px(1.0), bounds.size.height)), c(theme::ACCENT))))
		} else {
			let (a, b) = (at(input.selected.start), at(input.selected.end));
			(
				Some(fill(
					Bounds::from_corners(point(bounds.left() + a, bounds.top()), point(bounds.left() + b, bounds.bottom())),
					theme::alpha(theme::ACCENT, 0.3),
				)),
				None,
			)
		};
		Prepainted { line: Some(line), caret, selection }
	}

	fn paint(
		&mut self,
		_: Option<&GlobalElementId>,
		_: Option<&gpui::InspectorElementId>,
		bounds: Bounds<Pixels>,
		_: &mut (),
		p: &mut Prepainted,
		window: &mut Window,
		cx: &mut App,
	) {
		let focus = self.input.read(cx).focus.clone();
		window.handle_input(&focus, ElementInputHandler::new(bounds, self.input.clone()), cx);
		if let Some(s) = p.selection.take() {
			window.paint_quad(s);
		}
		let Some(line) = p.line.take() else { return };
		let _ = line.paint(bounds.origin, window.line_height(), gpui::TextAlign::Left, None, window, cx);
		if focus.is_focused(window)
			&& let Some(caret) = p.caret.take()
		{
			window.paint_quad(caret);
		}
		self.input.update(cx, |i, _| {
			i.last_layout = Some(line);
			i.last_bounds = Some(bounds);
		});
	}
}
