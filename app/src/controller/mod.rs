//! Striso Live's state and behaviour: connection (with the reconnect rules), voices, parameters
//! with undo, mutate and morph, user presets, synth load, key and harmony, the key equalizer,
//! saving touch settings to the board, the settings overlay and the console. The screens only
//! show this and call into it.
pub mod types;

pub use types::*;
