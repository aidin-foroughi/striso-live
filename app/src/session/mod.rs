//! The session (docs/architecture.md): the state machine, what runs, the active board, the
//! session that drives them, and where the sound goes.
pub mod board;
pub mod machine;
pub mod resources;
#[allow(clippy::module_inception)]
pub mod session;
pub mod sound_routing;

pub use machine::*;
pub use resources::{Res, Resources};
