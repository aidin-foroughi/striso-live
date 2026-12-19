//! Striso Live: the app (the window, the screens, the controller) over the crates that talk to the board.
//!
//! The controller and everything under it run on `striso_proto::rt` (one thread, an `Rt` given to
//! them) with no GPUI: the screens listen to its signals and call its actions.
//!   controller/          the app's state and behaviour (AppController), what the screens read and call
//!   session/             the state machine, what runs, the board, the session, where the sound goes
//!   params_model.rs      the live parameters with undo, A/B, Mutate, Reset
//!   morph_model.rs       the morph pad
//!   harmony_tracker.rs   the chord readout and the key finder
//!   virtual_support.rs   Virtual: the firmware build loaded, its instrument, its flash
//!   firmware_library.rs, engine_library.rs   the builds and engine packages on this computer
//!   store.rs, app_log.rs the settings file and the log
//!   usb.rs               the Striso's USB console on striso-usb (nusb)
pub mod app_log;
pub mod controller;
pub mod engine_library;
pub mod firmware_library;
pub mod harmony_tracker;
pub mod morph_model;
pub mod params_model;
pub mod session;
pub mod store;
pub mod usb;
pub mod virtual_support;
