//! The Striso's USB audio latency, dropouts and Through PC measured headlessly, through the app's
//! own audio engine (striso-audio) and the board's console (striso-usb), with a JSON report (a
//! port of the Dart package striso_bench; the command line is cli.rs).
pub mod bench;
pub mod cli;
pub mod console;
pub mod marker;
pub mod report;
pub mod sim;
pub mod stats;
pub mod system;
pub mod timing;

pub use bench::*;
pub use console::*;
pub use marker::*;
pub use report::*;
pub use sim::*;
pub use stats::*;
pub use system::*;
pub use timing::*;
