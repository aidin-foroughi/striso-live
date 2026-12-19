//! The session (docs/architecture.md): the state machine, what runs, the active board, the
//! session that drives them, and where the sound goes.
pub mod machine;
pub mod resources;

pub use machine::*;
pub use resources::{Res, Resources};
