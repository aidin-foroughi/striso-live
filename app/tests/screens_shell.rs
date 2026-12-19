//! The shell: the header, the start screen, the problem strip, toasts, the console, the shortcut
//! overlay, dialogs; at the design's sizes (1600 x 1000, the 1000 x 700 minimum).
mod ui;

#[test]
fn the_start_screen_without_a_board() {
	let mut s = ui::open(None, 1600.0, 1000.0);
	s.pump(200);
	let img = s.image();
	img.save(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/screens-start.png")).expect("saved");
}
