//! The audio route the app's session sets: off opens nothing and lets the timer stop; input is
//! Through PC and Record (the Striso's USB audio); source is the output alone for the virtual
//! board. On fake time (striso_proto's ManualRuntime).
mod support;

use std::rc::Rc;
use std::time::Duration;

use chrono::TimeDelta;
use striso_audio::*;
use striso_proto::rt::{ManualRuntime, Runtime};
use support::at;

fn make(m: &ManualRuntime, fake: &Rc<FakeAudioBackend>, route: AudioRoute, through: bool) -> ThroughPc {
	let t0 = at(2026, 10, 24, 12, 0, 0);
	let clock = m.clone();
	ThroughPc::new(ThroughPcOptions {
		backend: Some(fake.clone()),
		prefs: AudioPrefs { through, ..AudioPrefs::default() },
		route,
		windows: Some(true),
		clock: Some(Box::new(move || t0 + TimeDelta::from_std(clock.now()).expect("a time"))),
		rt: Some(m.rt()),
		..ThroughPcOptions::default()
	})
}

fn secs(m: &ManualRuntime, s: f64) {
	m.advance(Duration::from_secs_f64(s));
}

#[test]
fn off_through_pc_on_but_nothing_opens_no_timer_input_opens_it_off_closes_it_again() {
	let m = ManualRuntime::new();
	let fake = Rc::new(FakeAudioBackend::default());
	let pc = make(&m, &fake, AudioRoute::Off, true);
	pc.start();
	secs(&m, 2.0);
	assert!(!fake.last().run);
	assert!(!fake.any_open());
	assert!(!pc.ticking());
	assert_eq!(m.pending_timers(), 0);
	pc.set_route(AudioRoute::Input);
	secs(&m, 3.0);
	assert!(pc.ticking());
	assert!(fake.last().run);
	assert!(fake.last().monitor);
	assert!(pc.playing());
	pc.set_route(AudioRoute::Off);
	secs(&m, 0.2);
	assert!(!fake.last().run, "the devices are closed");
	assert!(!fake.any_open());
	assert!(!pc.ticking());
	assert_eq!(m.pending_timers(), 0);
	assert!(pc.through(), "the choice stays for the next session");
	pc.dispose();
}

#[test]
fn a_recording_ends_when_the_route_leaves_input_record_outside_input_says_why() {
	let m = ManualRuntime::new();
	let fake = Rc::new(FakeAudioBackend::default());
	fake.s().documents = Some(std::env::temp_dir().to_string_lossy().into_owned());
	let pc = make(&m, &fake, AudioRoute::Input, false);
	pc.start();
	secs(&m, 3.0);
	pc.set_route(AudioRoute::Off);
	secs(&m, 1.0);
	assert!(!pc.recording());
	pc.start_recording();
	assert!(pc.record_note().unwrap().contains("connect the Striso"));
	pc.dispose();
}

#[test]
fn source_the_output_alone_exclusive_on_windows_the_granted_mode_the_source_attached() {
	let m = ManualRuntime::new();
	let fake = Rc::new(FakeAudioBackend::default());
	let pc = make(&m, &fake, AudioRoute::Source, false);
	pc.start();
	secs(&m, 3.0);
	assert!(fake.last().run);
	assert!(fake.last().output_only);
	assert!(!fake.last().monitor);
	assert_eq!(fake.last().input, "");
	assert_eq!(pc.state(), ThroughState::Running);
	assert!(pc.playing());
	assert!(pc.message().starts_with("Playing the virtual Striso"));
	assert!(pc.granted_line().starts_with("Output: "));
	assert!(unsafe { pc.set_source(123, 456) });
	assert_eq!(fake.s().source_fn, 123);
	pc.clear_source();
	assert_eq!(fake.s().source_fn, 0);
	pc.dispose();
}

/// The source's owner frees it once set_source returns: a callback still inside it after the
/// library's wait (SA_ERR_BUSY) is waited for again, never taken as detached.
#[test]
fn source_a_detach_the_callback_has_not_left_yet_is_waited_for() {
	let m = ManualRuntime::new();
	let fake = Rc::new(FakeAudioBackend::default());
	let pc = make(&m, &fake, AudioRoute::Source, false);
	pc.start();
	secs(&m, 3.0);
	assert!(unsafe { pc.set_source(123, 456) });
	let sets = fake.s().source_sets;
	fake.s().source_busy = 2;
	assert!(pc.clear_source());
	assert_eq!(fake.s().source_fn, 0);
	assert_eq!(fake.s().source_sets - sets, 3);
	fake.s().source_busy = 1;
	assert!(unsafe { pc.set_source(321, 654) }, "a swap: the new source set once the old one is left");
	assert_eq!(fake.s().source_fn, 321);
	assert_eq!(fake.s().source_user, 654);
	pc.dispose();
}

#[test]
fn source_an_output_that_will_not_open_is_retried_and_said_so() {
	let m = ManualRuntime::new();
	let fake = Rc::new(FakeAudioBackend::default());
	fake.s().fail_output = true;
	let pc = make(&m, &fake, AudioRoute::Source, true);
	pc.start();
	secs(&m, 1.0);
	assert_eq!(pc.state(), ThroughState::Failed);
	assert!(pc.output_note().unwrap().contains("would not open"));
	let n = fake.configs().len();
	secs(&m, 5.0);
	assert!(fake.configs().len() > n, "retried");
	fake.s().fail_output = false;
	secs(&m, 3.0);
	assert_eq!(pc.state(), ThroughState::Running);
	pc.dispose();
}
