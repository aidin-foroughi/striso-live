//! Quarter-tone accidentals as vector paths (Inter has no such glyphs and font fallback is
//! unreliable), in the Stein–Zimmermann system, with the deviation from the nearest quarter tone
//! drawn into the glyph as a fraction of a quarter tone:
//!
//!   sharps   the vertical strokes count quarter tones: one (half-sharp), two (sharp), three
//!            (sesquisharp). A pitch 1.68 quarter tones above the letter gets one full stroke and a
//!            second at 68% height, growing from the bottom; so "a shade below a sharp" is a sharp
//!            whose second stroke is a little short, and "a shade above" adds a short third stroke.
//!   flats    the nearest glyph: a reversed flat (half-flat), a flat, or both (sesquiflat). Short of
//!            the glyph, its bowl is left open: drawn only as far as the pitch reaches (a flat at
//!            70% is 0.3 quarter tones sharp of a flat). Beyond it, a partial bowl grows on the stem
//!            toward the next glyph: a half-flat sprouts a right bowl on its way to becoming a flat,
//!            a flat sprouts a reversed bowl on its left on its way to the sesquiflat.
//!   natural  a partial stroke (sharp side) or a stem with a partial reversed bowl (flat side).
//!
//! Below QT_DRAW_THRESHOLD (0.1 quarter tone, 5 cents) nothing is added: the readout has the cents.
//! Stems are always full height; only bowls and strokes are partial, so a glyph never looks small,
//! only unfinished. Behind every partial stroke or bowl the complete glyph is drawn as a ghost at
//! 30% so that at key size a small fraction reads as an accidental partly filled, not as a comma.
use gpui::Hsla;
use live_core::tuning_text::{QT_DRAW_THRESHOLD, QtLabel};

use super::paint::{P, Painter, cubic, fade, partial};

// geometry in units of the glyph height h (y down, 0 at the vertical centre)
const STROKE_W: f32 = 0.085;
const STROKE_PITCH: f32 = 0.22;
const BAR_T: f32 = 0.15;
const BAR_RISE: f32 = 0.10;
const BAR_Y: f32 = 0.17;
const BAR_OVER: f32 = 0.12;
const STEM_W: f32 = 0.09;
const BOWL_W: f32 = 0.56;
const BOWL_STROKE: f32 = 0.12;
const ELEMENT_GAP: f32 = 0.14;
const GHOST_ALPHA: f32 = 0.3;
const THRESHOLD: f32 = QT_DRAW_THRESHOLD as f32;

/// The width of the accidental for `qt` quarter tones at height `h` (0 when nothing is drawn).
pub fn qt_accidental_width(h: f32, qt: f32) -> f32 {
	plan(qt).iter().map(Element::width).sum::<f32>() * h
}

/// Draws the accidental for `qt` (continuous quarter tones above the natural letter) with its left
/// edge at `left` and vertical centre at `cy`, glyph height `h`. Returns the width drawn.
pub fn draw_qt_accidental(p: &mut Painter, left: f32, cy: f32, h: f32, qt: f32, color: Hsla) -> f32 {
	let mut x = left;
	for e in plan(qt) {
		e.draw(p, x, cy, h, color);
		x += e.width() * h;
	}
	x - left
}

// the plan: which elements make up the glyph

enum Element {
	/// n full strokes and one partial stroke of height `partial` (0: none)
	Sharp { n: i32, partial: f32 },
	/// a flat (or reversed flat) with its bowl drawn to fraction `bowl`, and an `extra` partial bowl
	/// on the other side of the stem (0: none)
	Flat { reversed: bool, bowl: f32, extra: f32, stem: bool },
}

fn plan(qt: f32) -> Vec<Element> {
	if qt.abs() < THRESHOLD {
		return Vec::new();
	}
	if qt > 0.0 {
		// strokes: floor(qt) full ones, then the fraction as a partial stroke
		let mut n = qt.floor() as i32;
		let mut r = qt - n as f32;
		if r < THRESHOLD {
			r = 0.0;
		}
		if r > 1.0 - THRESHOLD {
			n += 1;
			r = 0.0;
		}
		return vec![Element::Sharp { n: n.clamp(0, 4), partial: r }];
	}
	let a = -qt;
	let m = a.round() as i32; // the nearest flat glyph: 1 half-flat, 2 flat, 3 sesquiflat
	let mut f = a - m as f32; // positive: beyond the glyph (flatter); negative: short of it
	if f.abs() < THRESHOLD {
		f = 0.0;
	}
	let flat = |reversed: bool, bowl: f32, extra: f32| Element::Flat { reversed, bowl, extra, stem: true };
	match m {
		// a natural a little flat: the beginning of a reversed bowl, no stem yet (the stem comes with
		// the half-flat glyph at half a quarter tone, where this bowl is half drawn: no jump)
		0 => vec![Element::Flat { reversed: true, bowl: f, extra: 0.0, stem: false }],
		1 => vec![flat(true, if f < 0.0 { 1.0 + f } else { 1.0 }, f.max(0.0))],
		2 => vec![flat(false, if f < 0.0 { 1.0 + f } else { 1.0 }, f.max(0.0))],
		3 => vec![flat(true, 1.0, 0.0), flat(false, if f < 0.0 { 1.0 + f } else { 1.0 }, 0.0)],
		_ => vec![flat(false, 1.0, 0.0), flat(false, 1.0, 0.0)],
	}
}

impl Element {
	fn strokes(n: i32, partial: f32) -> i32 {
		n + if partial > 0.0 { 1 } else { 0 }
	}

	/// the partial extra bowl's room: its outward reach, at least a third of a bowl
	fn extra_w(extra: f32) -> f32 {
		if extra > 0.0 { BOWL_W * extra.max(0.35) } else { 0.0 }
	}

	/// in units of h
	fn width(&self) -> f32 {
		match *self {
			Element::Sharp { n, partial } => STROKE_W + STROKE_PITCH * (Self::strokes(n, partial) - 1).max(0) as f32 + 2.0 * BAR_OVER,
			Element::Flat { extra, .. } => ELEMENT_GAP + BOWL_W + STEM_W + Self::extra_w(extra),
		}
	}

	fn draw(&self, p: &mut Painter, x: f32, cy: f32, h: f32, color: Hsla) {
		match *self {
			Element::Sharp { partial, .. } => {
				if partial > 0.0 {
					self.paint(p, x, cy, h, fade(color, GHOST_ALPHA), true);
				}
				self.paint(p, x, cy, h, color, false);
			}
			Element::Flat { bowl, extra, stem, .. } => {
				if bowl < 0.999 || extra > 0.0 || !stem {
					self.paint(p, x, cy, h, fade(color, GHOST_ALPHA), true);
				}
				self.paint(p, x, cy, h, color, false);
			}
		}
	}

	fn paint(&self, p: &mut Painter, x: f32, cy: f32, h: f32, color: Hsla, complete: bool) {
		match *self {
			Element::Sharp { n, partial } => {
				let strokes = Self::strokes(n, partial);
				let width = self.width();
				let (sw, pitch) = (STROKE_W * h, STROKE_PITCH * h);
				let x0 = x + BAR_OVER * h + sw / 2.0;
				let mut tops = Vec::new(); // top y of each stroke
				for k in 0..strokes {
					let full = complete || k < n;
					let height = if full { 1.0 } else { partial };
					// engraved sharps lift the right stroke a little above the left
					let lift = if strokes > 1 { (k as f32 / (strokes - 1) as f32 - 0.5) * BAR_RISE } else { 0.0 };
					let bottom = cy + (0.5 - lift) * h;
					let top = bottom - height * h;
					tops.push(top);
					let sx = x0 + k as f32 * pitch;
					p.rect(sx - sw / 2.0, top, sx + sw / 2.0, bottom, color);
				}
				// the two slanted bars span the strokes that reach them
				for by in [-BAR_Y, BAR_Y] {
					let Some(last) = (0..strokes).rev().find(|&k| tops[k as usize] <= cy + (by + BAR_T / 2.0) * h) else { continue };
					let (xa, xb) = (x0 - BAR_OVER * h - sw / 2.0, x0 + last as f32 * pitch + BAR_OVER * h + sw / 2.0);
					let rise = BAR_RISE * h * (xb - xa) / (width * h);
					let (yc, t) = (cy + by * h, BAR_T * h / 2.0);
					p.fill(
						&[(xa, yc + rise / 2.0 - t), (xb, yc - rise / 2.0 - t), (xb, yc - rise / 2.0 + t), (xa, yc + rise / 2.0 + t)],
						color,
					);
				}
			}
			Element::Flat { reversed, bowl, extra, stem } => {
				let extra_w = Self::extra_w(extra);
				let left_w = if reversed { BOWL_W } else { extra_w };
				let sw = STEM_W * h;
				let sx = x + (ELEMENT_GAP / 2.0 + left_w) * h;
				if stem || complete {
					p.rrect(sx, cy - 0.58 * h, sx + sw, cy + 0.5 * h, sw / 3.0, color);
				}
				let stroke = BOWL_STROKE * h;
				if bowl > 0.0 || complete {
					draw_bowl(p, sx + sw / 2.0, cy, h, if reversed { -1.0 } else { 1.0 }, if complete { 1.0 } else { bowl }, stroke, color);
				}
				if extra > 0.0 {
					draw_bowl(
						p,
						sx + sw / 2.0,
						cy,
						h,
						if reversed { 1.0 } else { -1.0 },
						if complete { 1.0 } else { extra },
						stroke,
						color,
					);
				}
			}
		}
	}
}

/// The bowl from the stem's bottom, out to `dir` (1 right, -1 left) and back to the stem at
/// mid-height, drawn to fraction `k` of its length.
fn draw_bowl(p: &mut Painter, sx: f32, cy: f32, h: f32, dir: f32, k: f32, stroke: f32, color: Hsla) {
	let w = BOWL_W * h * dir;
	let y0 = cy + 0.46 * h; // the stem's bottom (inside the cap)
	let start: P = (sx, y0);
	let mid: P = (sx + w * 0.66, y0 - 0.47 * h);
	let mut pts = vec![start];
	pts.extend(cubic(start, (sx + w * 0.62, y0 - 0.06 * h), (sx + w * 1.06, y0 - 0.30 * h), mid));
	pts.extend(cubic(mid, (sx + w * 0.42, y0 - 0.57 * h), (sx + w * 0.14, y0 - 0.5 * h), (sx, y0 - 0.41 * h)));
	let pts = if k >= 0.999 { pts } else { partial(&pts, k.clamp(0.0, 1.0)) };
	p.polyline(&pts, stroke, color, true);
}

// the whole label: letter, accidental, octave digit

/// A box (left, top, width, height) relative to the label's centre.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
	pub l: f32,
	pub t: f32,
	pub w: f32,
	pub h: f32,
}

impl Rect {
	pub fn right(&self) -> f32 {
		self.l + self.w
	}
	pub fn bottom(&self) -> f32 {
		self.t + self.h
	}
	pub fn center_y(&self) -> f32 {
		self.t + self.h / 2.0
	}
}

/// The parts of a pitch label laid out as one run, relative to the label's centre (0, 0): the
/// letter, the accidental glyph (empty when nothing is drawn) and the octave digit (empty without
/// `small`). The drawing and the overlap test share it.
#[derive(Clone, Copy, Debug)]
pub struct QtLabelRun {
	pub letter: Rect,
	pub glyph: Rect,
	pub digit: Rect,
	pub glyph_h: f32,
}

impl QtLabelRun {
	pub fn width(&self) -> f32 {
		self.letter.right().max(self.glyph.right()).max(self.digit.right()) - self.letter.l
	}
}

pub fn qt_label_layout(p: &mut Painter, l: &QtLabel, size: f32, small: Option<f32>) -> QtLabelRun {
	let glyph_h = size * 0.95;
	let acc = qt_accidental_width(glyph_h, l.qt as f32);
	let lw = p.text_width(&l.letter, size, 500);
	let dw = small.map_or(0.0, |s| p.text_width(&l.octave.to_string(), s, 500));
	// gaps: letter to glyph 0.06 em; glyph (or letter) to digit 0.12 em, so a sharp's bars and a
	// flat's bowl never touch the digit
	let gap_a = if acc > 0.0 { 0.06 * size } else { 0.0 };
	let gap_d = if small.is_none() {
		0.0
	} else if acc > 0.0 {
		0.12 * size
	} else {
		0.08 * size
	};
	let total = lw + gap_a + acc + gap_d + dw;
	let x0 = -total / 2.0;
	let letter = Rect { l: x0, t: -size / 2.0, w: lw, h: size };
	let glyph = Rect { l: x0 + lw + gap_a, t: -0.04 * size - glyph_h / 2.0, w: acc, h: if acc > 0.0 { glyph_h } else { 0.0 } };
	let dx = x0 + lw + gap_a + acc + gap_d;
	let digit = match small {
		None => Rect { l: dx, ..Default::default() },
		Some(s) => Rect { l: dx, t: 0.36 * size - s, w: dw, h: s },
	};
	QtLabelRun { letter, glyph, digit, glyph_h }
}

/// The run that fits `max_width`: with the octave digit when there is room, else without it (a
/// double flat with a digit is 3.2 em wide, more than a key disc at label size).
pub fn qt_label_fit(p: &mut Painter, l: &QtLabel, size: f32, small: Option<f32>, max_width: Option<f32>) -> QtLabelRun {
	let run = qt_label_layout(p, l, size, small);
	match (small, max_width) {
		(Some(_), Some(m)) if run.width() > m => qt_label_layout(p, l, size, None),
		_ => run,
	}
}

/// Draws the pitch label centred at `center`: the letter, its quarter-tone accidental and, with
/// `small`, the octave digit baseline-aligned after the run (dropped when the run would pass
/// `max_width`).
pub fn draw_qt_label(p: &mut Painter, l: &QtLabel, center: P, size: f32, color: Hsla, small: Option<f32>, max_width: Option<f32>) {
	let run = qt_label_fit(p, l, size, small, max_width);
	p.text(&l.letter, (center.0 + run.letter.l, center.1), size, color, 500, -1, 0);
	if run.glyph.w > 0.0 {
		// the glyph sits a little high, like a font's accidental against a capital
		draw_qt_accidental(p, center.0 + run.glyph.l, center.1 + run.glyph.center_y(), run.glyph_h, l.qt as f32, color);
	}
	if let Some(s) = small
		&& run.digit.w > 0.0
	{
		p.text(&l.octave.to_string(), (center.0 + run.digit.l, center.1 + run.digit.bottom()), s, color, 500, -1, 1);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn nothing_under_the_threshold_and_wider_glyphs_for_more_quarter_tones() {
		assert_eq!(qt_accidental_width(10.0, 0.05), 0.0);
		let half = qt_accidental_width(10.0, 1.0);
		let sharp = qt_accidental_width(10.0, 2.0);
		let sesqui = qt_accidental_width(10.0, 3.0);
		assert!(0.0 < half && half < sharp && sharp < sesqui);
		assert!(qt_accidental_width(10.0, -2.0) > 0.0);
		assert!(qt_accidental_width(10.0, -3.0) > qt_accidental_width(10.0, -2.0));
	}
}
