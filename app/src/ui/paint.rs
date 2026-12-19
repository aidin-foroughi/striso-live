//! Painting in a canvas (the Flutter CustomPainters' Canvas): fills and strokes of rectangles,
//! circles, arcs, lines and paths, dashes, text at a point (anchored left, centre or right; top,
//! middle or bottom), and a ring's soft glow (Flutter's radial gradient, as concentric rings).
use std::f32::consts::PI;

use gpui::{
	App, Bounds, Hsla, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, Point, SharedString, StrokeOptions, TextAlign, TextRun, Window,
	point, px, quad, size,
};

use crate::theme::{self, c};

/// A canvas's painter: what the board, the knobs, the meters and the pad draw with.
pub struct Painter<'a> {
	pub window: &'a mut Window,
	pub cx: &'a mut App,
}

/// a point in the canvas
pub type P = (f32, f32);

fn at(p: P) -> Point<Pixels> {
	point(px(p.0), px(p.1))
}

impl Painter<'_> {
	pub fn rect(&mut self, l: f32, t: f32, r: f32, b: f32, color: Hsla) {
		self.rrect(l, t, r, b, 0.0, color);
	}

	pub fn rrect(&mut self, l: f32, t: f32, r: f32, b: f32, radius: f32, color: Hsla) {
		if r <= l || b <= t {
			return;
		}
		let bounds = Bounds { origin: at((l, t)), size: size(px(r - l), px(b - t)) };
		self.window.paint_quad(quad(bounds, px(radius), color, px(0.0), gpui::transparent_black(), Default::default()));
	}

	/// a rounded rectangle's outline, `w` wide, inside its bounds
	pub fn rrect_stroke(&mut self, l: f32, t: f32, r: f32, b: f32, radius: f32, w: f32, color: Hsla) {
		if r <= l || b <= t {
			return;
		}
		let bounds = Bounds { origin: at((l, t)), size: size(px(r - l), px(b - t)) };
		self.window.paint_quad(quad(bounds, px(radius), gpui::transparent_black(), px(w), color, Default::default()));
	}

	pub fn disc(&mut self, cx: f32, cy: f32, r: f32, color: Hsla) {
		if r <= 0.0 {
			return;
		}
		self.rrect(cx - r, cy - r, cx + r, cy + r, r, color);
	}

	/// a circle's line, `w` wide, centred on radius r
	pub fn circle(&mut self, cx: f32, cy: f32, r: f32, w: f32, color: Hsla) {
		if r <= 0.0 {
			return;
		}
		let (o, i) = (r + w / 2.0, (r - w / 2.0).max(0.0));
		let bounds = Bounds { origin: at((cx - o, cy - o)), size: size(px(2.0 * o), px(2.0 * o)) };
		self.window.paint_quad(quad(bounds, px(o), gpui::transparent_black(), px(o - i), color, Default::default()));
	}

	/// the points of an arc: centre, radius, start angle and sweep (radians, clockwise from +x as the
	/// screen's y points down)
	pub fn arc_points(cx: f32, cy: f32, r: f32, start: f32, sweep: f32) -> Vec<P> {
		let n = ((sweep.abs() / (PI / 48.0)).ceil() as usize).max(2);
		(0..=n)
			.map(|i| {
				let a = start + sweep * i as f32 / n as f32;
				(cx + r * a.cos(), cy + r * a.sin())
			})
			.collect()
	}

	pub fn arc(&mut self, cx: f32, cy: f32, r: f32, start: f32, sweep: f32, w: f32, color: Hsla, round: bool) {
		let pts = Self::arc_points(cx, cy, r, start, sweep);
		self.polyline(&pts, w, color, round);
	}

	/// a polyline, `w` wide; `round`: round caps and joins, else butt caps and miter joins
	pub fn polyline(&mut self, pts: &[P], w: f32, color: Hsla, round: bool) {
		if pts.len() < 2 || w <= 0.0 {
			return;
		}
		let mut b = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
			line_width: w,
			line_cap: if round { LineCap::Round } else { LineCap::Butt },
			line_join: if round { LineJoin::Round } else { LineJoin::Miter },
			miter_limit: 4.0,
		}));
		b.move_to(at(pts[0]));
		for p in &pts[1..] {
			b.line_to(at(*p));
		}
		if let Ok(path) = b.build() {
			self.window.paint_path(path, color);
		}
	}

	pub fn line(&mut self, a: P, b: P, w: f32, color: Hsla, round: bool) {
		self.polyline(&[a, b], w, color, round);
	}

	/// a filled polygon
	pub fn fill(&mut self, pts: &[P], color: Hsla) {
		if pts.len() < 3 {
			return;
		}
		let mut b = PathBuilder::fill();
		b.move_to(at(pts[0]));
		for p in &pts[1..] {
			b.line_to(at(*p));
		}
		b.close();
		if let Ok(path) = b.build() {
			self.window.paint_path(path, color);
		}
	}

	/// A dashed circle (dash and gap as arc lengths).
	pub fn dashed_circle(&mut self, cx: f32, cy: f32, r: f32, w: f32, color: Hsla, dash: f32, gap: f32) {
		if r <= 0.0 {
			return;
		}
		let circ = 2.0 * PI * r;
		let n = ((circ / (dash + gap)).floor() as usize).max(1);
		let step = 2.0 * PI / n as f32;
		let sweep = step * dash / (dash + gap);
		for i in 0..n {
			self.arc(cx, cy, r, i as f32 * step, sweep, w, color, false);
		}
	}

	pub fn dashed_line(&mut self, a: P, b: P, w: f32, color: Hsla, dash: f32, gap: f32) {
		let (dx, dy) = (b.0 - a.0, b.1 - a.1);
		let len = (dx * dx + dy * dy).sqrt();
		if len <= 0.0 {
			return;
		}
		let (ux, uy) = (dx / len, dy / len);
		let mut t = 0.0;
		while t < len {
			let e = len.min(t + dash);
			self.line((a.0 + ux * t, a.1 + uy * t), (a.0 + ux * e, a.1 + uy * e), w, color, false);
			t += dash + gap;
		}
	}

	/// A soft ring: from `r0` out to `r1`, `colors` spread evenly between (Flutter's radial gradient
	/// from an inner radius), drawn as thin concentric rings.
	pub fn glow(&mut self, cx: f32, cy: f32, r0: f32, r1: f32, colors: &[Hsla]) {
		if r1 <= r0 || colors.is_empty() {
			return;
		}
		let n = (((r1 - r0) / 1.5).ceil() as usize).clamp(2, 48);
		let w = (r1 - r0) / n as f32;
		for i in 0..n {
			let f = (i as f32 + 0.5) / n as f32;
			let col = lerp_stops(colors, f);
			self.circle(cx, cy, r0 + w * (i as f32 + 0.5), w + 0.3, col);
		}
	}

	/// Text with its anchor at `p`: align -1 left, 0 centre, 1 right; valign -1 top, 0 middle, 1
	/// bottom (the box, line height 1). Returns its width.
	pub fn text(&mut self, s: &str, p: P, size_px: f32, color: Hsla, weight: u16, align: i32, valign: i32) -> f32 {
		self.text_in(s, p, size_px, color, weight, align, valign, theme::FAMILY)
	}

	pub fn text_in(&mut self, s: &str, p: P, size_px: f32, color: Hsla, weight: u16, align: i32, valign: i32, family: &str) -> f32 {
		if s.is_empty() || size_px <= 0.0 {
			return 0.0;
		}
		let line = shape(self.window, s, size_px, color, weight, family);
		let w = f32::from(line.width);
		let dx = match align {
			a if a < 0 => 0.0,
			0 => -w / 2.0,
			_ => -w,
		};
		let dy = match valign {
			v if v < 0 => 0.0,
			0 => -size_px / 2.0,
			_ => -size_px,
		};
		let _ = line.paint(at((p.0 + dx, p.1 + dy)), px(size_px), TextAlign::Left, None, self.window, self.cx);
		w
	}

	pub fn text_width(&mut self, s: &str, size_px: f32, weight: u16) -> f32 {
		text_width(self.window, s, size_px, weight)
	}
}

/// a line of text shaped in Inter (or `family`), at a weight
pub fn shape(window: &mut Window, s: &str, size_px: f32, color: Hsla, weight: u16, family: &str) -> gpui::ShapedLine {
	let mut font = theme::ui_font(weight);
	if family != theme::FAMILY {
		font.family = SharedString::from(family.to_string());
	}
	let run = TextRun { len: s.len(), font, color, background_color: None, underline: None, strikethrough: None };
	window.text_system().shape_line(SharedString::from(s.to_string()), px(size_px), &[run], None)
}

/// the width of a text in Inter at a size and weight
pub fn text_width(window: &mut Window, s: &str, size_px: f32, weight: u16) -> f32 {
	if s.is_empty() {
		return 0.0;
	}
	f32::from(shape(window, s, size_px, c(theme::TEXT1), weight, theme::FAMILY).width)
}

/// the colour at f (0..1) along evenly spread stops
pub fn lerp_stops(colors: &[Hsla], f: f32) -> Hsla {
	if colors.len() == 1 {
		return colors[0];
	}
	let x = f.clamp(0.0, 1.0) * (colors.len() - 1) as f32;
	let i = (x.floor() as usize).min(colors.len() - 2);
	lerp(colors[i], colors[i + 1], x - i as f32)
}

/// two colours mixed in sRGB (t: 0 the first, 1 the second)
pub fn lerp(a: Hsla, b: Hsla, t: f32) -> Hsla {
	let (a, b) = (gpui::Rgba::from(a), gpui::Rgba::from(b));
	let m = |x: f32, y: f32| x + (y - x) * t;
	gpui::Rgba { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: m(a.a, b.a) }.into()
}

/// a colour with its alpha multiplied
pub fn fade(c: Hsla, a: f32) -> Hsla {
	Hsla { a: c.a * a.clamp(0.0, 1.0), ..c }
}

/// a colour lighter towards white by `by` (0..1)
pub fn lighter(c: Hsla, by: f32) -> Hsla {
	lerp(c, gpui::white(), by)
}

/// The points of a cubic Bezier from `p0`, flattened in 24 steps (p0 not included).
pub fn cubic(p0: P, c1: P, c2: P, p3: P) -> Vec<P> {
	(1..=24)
		.map(|k| {
			let t = k as f32 / 24.0;
			let u = 1.0 - t;
			(
				u * u * u * p0.0 + 3.0 * u * u * t * c1.0 + 3.0 * u * t * t * c2.0 + t * t * t * p3.0,
				u * u * u * p0.1 + 3.0 * u * u * t * c1.1 + 3.0 * u * t * t * c2.1 + t * t * t * p3.1,
			)
		})
		.collect()
}

/// The first fraction `k` (0..1) of a polyline, by its length (Flutter's extractPath).
pub fn partial(pts: &[P], k: f32) -> Vec<P> {
	if pts.len() < 2 || k >= 1.0 {
		return pts.to_vec();
	}
	let seg = |a: P, b: P| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
	let total: f32 = pts.windows(2).map(|w| seg(w[0], w[1])).sum();
	let mut left = total * k.max(0.0);
	let mut out = vec![pts[0]];
	for w in pts.windows(2) {
		let l = seg(w[0], w[1]);
		if l >= left {
			let f = if l > 0.0 { left / l } else { 0.0 };
			out.push((w[0].0 + (w[1].0 - w[0].0) * f, w[0].1 + (w[1].1 - w[0].1) * f));
			return out;
		}
		left -= l;
		out.push(w[1]);
	}
	out
}
