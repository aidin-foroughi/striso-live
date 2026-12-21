//! The Striso's console protocol: the commands and their replies, the binary key stream, the
//! client that runs them over a byte transport, and what the board reports (its key layout, settings
//! keys, voices and parameters, presets, tuning, engine-module slots, voice keys, dials, its USB
//! audio counters, its config for Save to Striso).
//!
//! The firmware is the source of truth: everything here parses what the board reports and keeps no
//! copy of the firmware's tables. A reply is read as the firmware writes it, or not at all.
//!
//! It all runs on one thread: [`rt`] gives the time, timers and tasks. The client runs on this
//! crate's single-threaded runtime ([`Rt`]), never on another executor: a program on tokio (or any
//! other) gives the board a thread of its own with a [`RealRuntime`] and talks to it through
//! channels. Bytes reach the client through a [`Transport`]: the USB console (striso-usb), the
//! virtual board (striso-virtual), or a test double.
//!
//! ```no_run
//! # use std::rc::Rc;
//! use striso_proto::{RealRuntime, StrisoClient, Transport};
//!
//! fn version(transport: Rc<dyn Transport>) -> Result<String, Box<dyn std::error::Error>> {
//!     let rt = RealRuntime::new();
//!     let client = StrisoClient::new(transport, rt.rt());
//!     rt.block_on(client.connect())?; // the transport's error: UsbError
//!     let v = rt.block_on(client.get_version())?; // a request's: ClientError
//!     rt.block_on(client.disconnect());
//!     Ok(v.fw)
//! }
//! ```
//!
//! The root has what every program needs; the rest is in its module.
pub mod board_state;
pub mod civil;
pub mod client;
pub mod dials;
pub mod layout;
pub mod modules;
pub mod playable;
pub mod presets;
pub mod protocol;
pub mod rt;
pub mod save_touch;
pub mod transport;
pub mod tuning;
pub mod uf2;
pub mod usb_audio_stats;
pub mod voice_keys;

pub use client::{ClientError, StrisoClient};
pub use protocol::{Kind, Param, Src, Target};
pub use rt::{ManualRuntime, RealRuntime, Rt};
pub use transport::{Transport, UsbError, UsbErrorCode};
