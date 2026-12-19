//! Striso Live's core: the console protocol, the stream parser, the client, the board's layouts
//! and live state, harmony, parameters, touch math, the settings map, config/UF2, presets, the
//! engine-module slots, tuning (a port of the Dart package striso_core, one module per Dart file).
//!
//! It all runs on one thread, as the Dart did on its event loop: [`rt`] gives the time, timers and
//! tasks (the app's runtime is GPUI's foreground executor; the tests' is [`rt::ManualRuntime`], fake
//! time; the tools' is [`rt::RealRuntime`]). Bytes reach it through a [`transport::Transport`]:
//! the USB console (striso-usb), the virtual board (striso-virtual), or a test double.
//!
//! The firmware is the source of truth: everything here parses what the board reports and keeps
//! no copy of the firmware's tables.
//!
//! Everything public is also at the crate's root (as the Dart package exported it all from one
//! library): `use striso_proto::*`.
pub mod board_state;
pub mod civil;
pub mod client;
pub mod dials;
pub mod harmony;
pub mod layout;
pub mod live_state;
pub mod modules;
pub mod num_fmt;
pub mod params;
pub mod playable;
pub mod presets;
pub mod protocol;
pub mod rt;
pub mod save_touch;
pub mod settings_map;
pub mod touch;
pub mod transport;
pub mod tuning;
pub mod usb_audio_stats;
pub mod voice_keys;

pub use board_state::*;
pub use client::*;
pub use dials::*;
pub use harmony::*;
pub use layout::*;
pub use live_state::*;
pub use modules::*;
pub use params::*;
pub use playable::*;
pub use presets::*;
pub use protocol::*;
pub use save_touch::*;
pub use settings_map::*;
pub use touch::*;
pub use transport::*;
pub use tuning::*;
pub use usb_audio_stats::*;
pub use voice_keys::*;
