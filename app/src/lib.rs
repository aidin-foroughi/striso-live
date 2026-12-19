//! Striso Live: the app (the window, the screens, the controller) over the crates that talk to the board.
//!
//! The controller and everything under it run on `striso_proto::rt` (one thread, an `Rt` given to
//! them) with no GPUI: the screens listen to its signals and call its actions.
pub mod app_log;
pub mod controller;
pub mod engine_library;
pub mod firmware_library;
pub mod session;
pub mod store;
