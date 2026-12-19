//! Striso Live's core: the console protocol, the stream parser, the client, the board's layouts
//! and live state, harmony, parameters, touch math, the settings map, config/UF2, presets, the
//! engine-module slots, tuning (a port of the Dart package striso_core).
//!
//! It all runs on one thread, as the Dart did on its event loop: [`rt`] gives the time, timers and
//! tasks (the app's runtime is GPUI's foreground executor; the tests' is [`rt::ManualRuntime`], fake
//! time; the tools' is [`rt::RealRuntime`]). Bytes reach it through a [`transport::Transport`]:
//! the USB console (striso-usb), the virtual board (striso-virtual), or a test double.
//!
//! The firmware is the source of truth: everything here parses what the board reports and keeps
//! no copy of the firmware's tables.
pub mod rt;
pub mod transport;

pub use transport::{Transport, UsbError, UsbErrorCode};
