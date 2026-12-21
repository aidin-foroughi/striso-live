//! What the native threads call on their own: the output's source (sa_set_source: Virtual's sound
//! rendered in the output's callback) and the MIDI inputs' sinks (ioq_midi_set_sinks: Virtual's
//! MIDI inputs, on the driver's thread). Each is a C function with a user pointer, and the value
//! that keeps both valid: a backend keeps that value for as long as the native side may call it,
//! from the attach until a later attach or detach has returned with the native side out of it. So
//! whoever gives a source or sinks may drop its own share at any time; a virtual board's
//! ([`striso_virtual::BoardHold`]) is the one the app plays, and the board is not destroyed while
//! the output or the MIDI inputs hold it.
use std::rc::Rc;

use striso_virtual::BoardHold;

/// A source for the output alone ([`crate::AudioRoute::Source`]).
///
/// # Safety
/// [`OutputSource::source`] gives an `sa_source_fn` (striso_audio.h) and a user pointer it takes,
/// the same pair every time, that the output's thread may call with each other for as long as the
/// value lives.
pub unsafe trait OutputSource {
	/// The function and its user pointer, as addresses.
	fn source(&self) -> (usize, usize);
}

/// The sinks of the MIDI inputs.
///
/// # Safety
/// [`MidiSinks::sinks`] gives, the same every time, `int32_t (*)(void* user, const uint8_t*
/// packets, int32_t n)` for MIDI 1.0 inputs (or 0: none), `int32_t (*)(void* user, const uint32_t*
/// words, int32_t n)` for MIDI 2.0 inputs (or 0: none) and the user pointer both take, that the MIDI
/// driver's thread may call for as long as the value lives.
pub unsafe trait MidiSinks {
	/// The MIDI 1.0 sink, the UMP sink and their user pointer, as addresses.
	fn sinks(&self) -> (usize, usize, usize);
}

// SAFETY: sv_audio_source with its board, which the hold keeps (striso_virtual: its calls may come
// from any thread)
unsafe impl OutputSource for BoardHold {
	fn source(&self) -> (usize, usize) {
		(self.audio_source() as usize, self.board() as usize)
	}
}

// SAFETY: sv_midi_write and sv_ump_write with their board, which the hold keeps
unsafe impl MidiSinks for BoardHold {
	fn sinks(&self) -> (usize, usize, usize) {
		(self.midi_sink() as usize, self.ump_sink() as usize, self.board() as usize)
	}
}

/// A backend's keeping of what it gave the native side: the one attached, and one that the native
/// side may still be inside (a detach that did not wait it out).
pub(crate) struct Kept<T: ?Sized> {
	on: Option<Rc<T>>,
	leaving: Option<Rc<T>>,
}

impl<T: ?Sized> Default for Kept<T> {
	fn default() -> Self {
		Self { on: None, leaving: None }
	}
}

impl<T: ?Sized> Kept<T> {
	/// After the native call that attached `new` (None: detached). `out`: it returned with the native
	/// side out of everything before (the previous ones are let go of); else nothing is attached and
	/// the previous one is kept until a later call is out of it.
	pub(crate) fn after(&mut self, new: Option<Rc<T>>, out: bool) {
		if out {
			self.leaving = None;
			self.on = new;
		} else if let Some(o) = self.on.take() {
			self.leaving = Some(o);
		}
	}
}
