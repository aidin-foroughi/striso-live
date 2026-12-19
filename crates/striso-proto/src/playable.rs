//! A board the app can play by hand (the board view): the virtual board (striso_virtual), which
//! runs the firmware's own code.

pub trait PlayableBoard {
	/// Key `id` (0..67) down or still down: pressure 0..1, tilt -1..1, a strike velocity 0..1
	/// (the Dart's defaults: pres 0.5, x 0, y 0, strike 0).
	fn press(&self, id: i32, pres: f64, x: f64, y: f64, strike: f64);

	/// Key `id` up, with a lift velocity (the Dart's default: 0.3).
	fn release(&self, id: i32, lift: f64);

	/// An aux control (Idc::*) down or up.
	fn control(&self, id: i32, down: bool);
}
