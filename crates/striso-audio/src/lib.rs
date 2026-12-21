//! The Striso's USB audio input through the computer for Striso Live: play it through an output
//! device with low latency (drift-compensated duplex passthrough) and record it to WAV, and
//! Virtual's output and MIDI inputs, on a small native library (native/striso_audio, C on ioquay)
//! loaded at run time. Rust only sets the wanted state and reads the status; the audio stays on
//! the native threads.
//!   backend.rs      what the engine needs of the library: devices, the wanted state, the status
//!   native.rs       the library itself (libloading over striso_audio.h)
//!   fake.rs         a scriptable backend for tests (no audio, no files)
//!   through_pc.rs   Through PC and Record: the state machine over a backend
//!   auto_buffer.rs  Auto buffering: the output's period and the board's ring target
//!   midi.rs, midi_native.rs, midi_inputs.rs   MIDI inputs into Virtual (ioquay's MIDI)
//!   board_link.rs   the board's side of Through PC (its USB audio counters, its ring target)
//!   source.rs       what the native threads call (the output's source, the MIDI inputs' sinks),
//!                   kept while they may call it
//!   ioq             ioquay's integer constants, from its headers (build.rs)
pub mod auto_buffer;
pub mod backend;
pub mod board_link;
pub mod fake;
pub mod midi;
pub mod midi_inputs;
pub mod midi_native;
pub mod native;
pub mod source;
pub mod through_pc;

/// ioquay's `#define IOQ_*` integer constants, read from its headers when this crate is built.
pub mod ioq {
	include!(concat!(env!("OUT_DIR"), "/ioquay_consts.rs"));
}

pub use auto_buffer::*;
pub use backend::*;
pub use board_link::*;
pub use fake::*;
pub use midi::*;
pub use midi_inputs::*;
pub use midi_native::*;
pub use native::{
	BACKEND_NULL, BACKEND_SYSTEM, MarkKind, NativeAudioBackend, ProbeAudio, ProbeMark, StrisoAudioLib, StrisoAudioTesting,
	striso_audio_candidates,
};
pub use source::{MidiSinks, OutputSource};
pub use through_pc::*;
