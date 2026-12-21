//! Drawing: the UI's icons (chevrons, close, more, undo and redo, lock, swap, stop, record, add and
//! remove, delete, copy, the window's buttons), with awva's pen (awva-icons: lines with round ends
//! and joins, arcs, discs), and the parameters' icons: awva-icons', the same ones the awva app and
//! plugins draw.
use std::f32::consts::PI;

pub use awva_icons::has_param_icon;
pub use awva_icons::pen::Pen;
use gpui::{App, Bounds, IntoElement, Pixels, Styled, Window, canvas, px};

use crate::theme::c;

/// The UI's icons, drawn at 16 px in 1.6 px lines with round ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
	ChevronDown,
	ChevronRight,
	Close,
	/// three dots
	More,
	/// an arrow back round
	Replay,
	Lock,
	Undo,
	Redo,
	/// two arrows, left and right
	Swap,
	Stop,
	/// a filled dot
	Record,
	Add,
	Remove,
	FullscreenExit,
	Delete,
	Copy,
	/// a tick (a chosen item of a menu)
	Check,
	/// the window's own buttons: a line, a frame, a frame before another
	WindowMinimize,
	WindowMaximize,
	WindowRestore,
}

pub fn paint_icon(icon: Icon, pen: &mut Pen, s: f32) {
	let w = 1.6;
	match icon {
		Icon::ChevronDown => pen.line(&[(s * 0.28, s * 0.40), (s * 0.5, s * 0.62), (s * 0.72, s * 0.40)], w),
		Icon::ChevronRight => pen.line(&[(s * 0.40, s * 0.28), (s * 0.62, s * 0.5), (s * 0.40, s * 0.72)], w),
		Icon::Close => {
			pen.line(&[(s * 0.3, s * 0.3), (s * 0.7, s * 0.7)], w);
			pen.line(&[(s * 0.7, s * 0.3), (s * 0.3, s * 0.7)], w);
		}
		Icon::More => {
			for x in [0.25, 0.5, 0.75] {
				pen.disc(s * x, s * 0.5, 1.4);
			}
		}
		Icon::Replay | Icon::Undo | Icon::Redo => {
			// an arc of most of a circle and its arrow head; redo is undo mirrored
			let (cx, cy, r) = (s / 2.0, s * 0.54, s * 0.28);
			let mirror = icon == Icon::Redo;
			let m = |p: (f32, f32)| if mirror { (s - p.0, p.1) } else { p };
			let (start, sweep) = if icon == Icon::Replay { (-PI * 0.75, PI * 1.6) } else { (-PI, PI * 1.1) };
			let pts: Vec<(f32, f32)> = Pen::arc_points(cx, cy, r, start, sweep).into_iter().map(m).collect();
			pen.line(&pts, w);
			let (ex, ey) = (cx + start.cos() * r, cy + start.sin() * r);
			pen.line(&[m((ex - 0.5, ey - 3.5)), m((ex, ey)), m((ex + 3.5, ey - 0.5))], w);
		}
		Icon::Lock => {
			pen.rrect(s * 0.27, s * 0.46, s * 0.73, s * 0.82, 1.5, w);
			let mut shackle = vec![(s * 0.36, s * 0.46)];
			shackle.extend(Pen::arc_points(s * 0.5, s * 0.34, s * 0.14, PI, PI));
			shackle.push((s * 0.64, s * 0.46));
			pen.line(&shackle, w);
		}
		Icon::Swap => {
			pen.line(&[(s * 0.22, s * 0.38), (s * 0.78, s * 0.38)], w);
			pen.line(&[(s * 0.64, s * 0.26), (s * 0.78, s * 0.38), (s * 0.64, s * 0.50)], w);
			pen.line(&[(s * 0.78, s * 0.64), (s * 0.22, s * 0.64)], w);
			pen.line(&[(s * 0.36, s * 0.52), (s * 0.22, s * 0.64), (s * 0.36, s * 0.76)], w);
		}
		Icon::Stop => {
			let h = s * 0.22;
			pen.rrect(s / 2.0 - h, s / 2.0 - h, s / 2.0 + h, s / 2.0 + h, 2.0, w);
		}
		Icon::Record => pen.disc(s / 2.0, s / 2.0, s * 0.25),
		Icon::Add => {
			pen.line(&[(s * 0.25, s * 0.5), (s * 0.75, s * 0.5)], w);
			pen.line(&[(s * 0.5, s * 0.25), (s * 0.5, s * 0.75)], w);
		}
		Icon::Remove => pen.line(&[(s * 0.25, s * 0.5), (s * 0.75, s * 0.5)], w),
		Icon::FullscreenExit => {
			for (x, y, dx, dy) in [(0.4, 0.4, -1.0, -1.0), (0.6, 0.4, 1.0, -1.0), (0.4, 0.6, -1.0, 1.0), (0.6, 0.6, 1.0, 1.0)] {
				let (x, y) = (s * x, s * y);
				let l = s * 0.16;
				pen.line(&[(x + dx * l, y), (x, y), (x, y + dy * l)], w);
			}
		}
		Icon::Delete => {
			pen.line(&[(s * 0.24, s * 0.3), (s * 0.76, s * 0.3)], w);
			pen.line(&[(s * 0.42, s * 0.3), (s * 0.42, s * 0.22), (s * 0.58, s * 0.22), (s * 0.58, s * 0.3)], w);
			pen.line(&[(s * 0.3, s * 0.3), (s * 0.34, s * 0.8), (s * 0.66, s * 0.8), (s * 0.7, s * 0.3)], w);
		}
		Icon::Copy => {
			pen.rrect(s * 0.36, s * 0.36, s * 0.78, s * 0.80, 1.5, w);
			pen.line(&[(s * 0.62, s * 0.36), (s * 0.62, s * 0.22), (s * 0.22, s * 0.22), (s * 0.22, s * 0.64), (s * 0.36, s * 0.64)], w);
		}
		Icon::Check => pen.line(&[(s * 0.25, s * 0.52), (s * 0.42, s * 0.68), (s * 0.76, s * 0.33)], w),
		Icon::WindowMinimize => pen.line(&[(s * 0.28, s * 0.5), (s * 0.72, s * 0.5)], w),
		Icon::WindowMaximize => pen.rrect(s * 0.28, s * 0.28, s * 0.72, s * 0.72, 1.5, w),
		Icon::WindowRestore => {
			pen.rrect(s * 0.27, s * 0.39, s * 0.61, s * 0.73, 1.5, w);
			let mut back = vec![(s * 0.41, s * 0.27)];
			back.extend(Pen::arc_points(s * 0.65, s * 0.35, s * 0.08, -PI / 2.0, PI / 2.0));
			back.push((s * 0.73, s * 0.59));
			pen.line(&back, w);
		}
	}
}

/// an icon as an element, `size` square
pub fn icon(i: Icon, color: u32, sz: f32) -> impl IntoElement {
	canvas(
		|_, _, _| (),
		move |b: Bounds<Pixels>, _, window: &mut Window, _: &mut App| {
			let mut pen = Pen { window, origin: b.origin, color: c(color) };
			paint_icon(i, &mut pen, sz);
		},
	)
	.size(px(sz))
	.flex_none()
}

/// a parameter's icon as an element (an empty square without a drawing): awva's, in the theme's
/// colours
pub fn param_icon(name: &str, color: u32, background: u32, sz: f32) -> impl IntoElement {
	awva_icons::pen::param_icon(name, c(color), c(background), sz)
}
