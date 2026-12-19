//! The shell: the header (the window's bar), the start screen's way in, the problem strip, the
//! build chooser, toasts, the console, the shortcut overlay, dialogs; at the design's size (1600 x
//! 1000) and the 1000 x 700 minimum. (The Flutter flows_test, title_bar_test and the shell's part of
//! sizes_test.)
mod ui;

use striso_live::controller::{AppTab, Dot};

const W: f32 = 1600.0;
const H: f32 = 1000.0;

#[test]
fn shots_without_a_board() {
	let mut s = ui::open(None, W, H);
	s.pump(150);
	let img = s.image();
	ui::sane("start", &img);
	ui::check("shell_start", &img, 0.002);
}
