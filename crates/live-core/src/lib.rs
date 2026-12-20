//! Striso Live's own logic, over the board's protocol (striso-proto): what the app makes of what the
//! board reports, kept apart from the protocol so the board's tools (the firmware's `striso`) build
//! the protocol alone.
//! - [`harmony`]: chords, keys and scales of the notes that sound;
//! - [`params`]: the sound's parameters as the app edits them: undo, morph, mutation, user presets;
//! - [`touch`]: the key equaliser's maths;
//! - [`live_state`]: the keys and the motion as the stream reports them, for the board view;
//! - [`settings_overlay`]: the settings overlay's words and colours;
//! - [`tuning_text`]: a tuning's name, its reference pitch, the quarter-tone notation;
//! - [`app_home`]: the app's folder on this computer; [`num_fmt`]: numbers for people.
//!
//! It runs on the app's thread; nothing here talks to the board.
pub mod app_home;
pub mod harmony;
pub mod live_state;
pub mod num_fmt;
pub mod params;
pub mod settings_overlay;
pub mod touch;
pub mod tuning_text;
