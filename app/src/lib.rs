//! Striso Live: the live companion for the Striso board. The app (the window, the screens, the
//! controller) over the crates that talk to the board (striso-proto, striso-usb, striso-virtual,
//! striso-audio).
//!   gpui_rt.rs   the runtime the controller runs on: GPUI's foreground executor
//!   theme.rs     the design tokens (DESIGN.md; tokens.rs generated from design/tokens.json)
//!   ui/          the window and its screens
pub mod gpui_rt;
#[rustfmt::skip]
#[allow(dead_code)]
mod param_icons;
pub mod theme;
#[rustfmt::skip]
#[allow(dead_code)]
mod tokens;
pub mod ui;
