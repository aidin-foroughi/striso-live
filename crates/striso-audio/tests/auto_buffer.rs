//! Auto buffering: the policy on its own (a clock and a dropout counter), then through ThroughPc
//! on the fake backend: per-output memory, quiet moments, the device minimum, exclusive output
//! on wired outputs only, and dropouts counted by side.
mod support;

use std::collections::{BTreeSet, HashMap};

use std::time::Duration;
use striso_audio::*;
use support::{Rig, RigOptions, at};

/// The policy alone (the Dart group's set-up and `go`).
struct Policy {
	a: AutoBuffer,
	now: Time,
	mem: AutoMemory,
	drops: i64,
	notes: Vec<String>,
}

impl Policy {
	fn new() -> Self {
		Self { a: AutoBuffer::default(), now: at(2026, 10, 23, 12, 0, 0), mem: AutoMemory::NONE, drops: 0, notes: Vec::new() }
	}

	/// `seconds` of ticks at 50 ms; playing while `playing`; quiet input unless `loud`.
	fn go_with(&mut self, seconds: f64, playing: bool, loud: bool, buffer: i64) {
		let mut t = 0.0;
		while t < seconds * 1000.0 {
			self.now += Duration::from_millis(50);
			let b = if buffer > 0 { buffer } else { self.a.current };
			let s = self.a.step(self.now, "dock|exclusive", &self.mem, playing, self.drops, if loud { 0.3 } else { 0.0 }, b, 0);
			if let Some(r) = s.remember {
				self.mem = r;
			}
			if let Some(n) = s.note {
				self.notes.push(n);
			}
			t += 50.0;
		}
	}

	fn go(&mut self, seconds: f64) {
		self.go_with(seconds, true, false, 0);
	}

	fn loud(&mut self, seconds: f64) {
		self.go_with(seconds, true, true, 0);
	}
}

#[test]
fn continuous_dropouts_do_not_postpone_the_backoff_deadline() {
	let mut p = Policy::new();
	p.loud(3.0);
	for _ in 0..60 {
		p.drops += 1;
		p.loud(0.05);
	}
	assert_eq!(p.a.phase(), "backing off");
	p.drops += 1;
	p.loud(0.05); // three seconds since the first dropout, still loud
	assert_eq!(p.a.current, 512);
	assert_eq!(p.a.pending, None);
	assert_eq!(p.notes.iter().filter(|s| s.contains("backing off")).count(), 1);
}

#[test]
fn a_dropout_cancels_a_queued_tightening_even_at_the_largest_size() {
	for initial in [256, 512] {
		let mut p = Policy::new();
		p.mem.stable = Some(initial);
		p.loud(24.0);
		assert_eq!(p.a.pending, Some(initial / 2));
		p.drops += 1;
		p.loud(6.0);
		p.go(5.0);
		assert_eq!(p.a.current, 512);
		assert_eq!(p.a.pending, None);
		assert_eq!(p.mem.failed, Some(initial));
		assert_eq!(p.mem.floor, None, "no smaller buffer was tried");
	}
}

#[test]
fn policy_starts_safe_on_an_unknown_output_tightens_every_20_s_of_clean_playing() {
	let mut p = Policy::new();
	p.go(0.05);
	assert_eq!(p.a.current, AutoBuffer::SAFE);
	p.go(19.0);
	assert_eq!(p.a.current, 256, "not yet 20 s clean (2 s grace first)");
	p.go(4.0);
	assert_eq!(p.a.current, 128);
	p.go(23.0);
	assert_eq!(p.a.current, 64);
	p.go(100.0);
	assert_eq!(p.a.current, 64, "the smallest step");
	assert_eq!(p.mem.stable, Some(64), "a minute clean: remembered");
}

#[test]
fn policy_backs_off_one_step_at_the_first_dropout_and_never_tries_that_size_again() {
	let mut p = Policy::new();
	p.go(0.05);
	p.go(23.0);
	p.go(23.0);
	assert_eq!(p.a.current, 64);
	p.go(3.0); // past the priming grace at 64
	p.drops += 1; // a dropout at 64
	p.loud(0.1);
	assert_eq!(p.a.pending, Some(128));
	assert_eq!(p.a.current, 64, "waits for a quiet moment ...");
	p.loud(3.1);
	assert_eq!(p.a.current, 128, "... at most 3 s");
	assert_eq!(p.mem.failed, Some(64));
	assert_eq!(p.mem.stable, None, "what was stable dropped out");
	p.drops = 0; // the reopen restarts the native counter
	p.go(200.0);
	assert_eq!(p.a.current, 128, "never 64 again on this output");
	assert_eq!(p.mem.stable, Some(128));
	assert_eq!(p.notes.iter().filter(|n| n.contains("backing off")).count(), 1);
}

#[test]
fn policy_a_dropout_during_priming_does_not_count_one_after_does() {
	let mut p = Policy::new();
	p.go(0.05);
	p.drops = 3; // while priming (2 s grace)
	p.go(1.0);
	assert_eq!(p.a.pending, None);
	p.go(2.0);
	p.drops = 4;
	p.go(0.1);
	assert_eq!(p.a.current, 512, "a quiet input: at once");
	assert_eq!(p.mem.failed, Some(256));
}

#[test]
fn policy_tightening_waits_for_a_quiet_input_a_change_reopens_the_devices() {
	let mut p = Policy::new();
	p.go(0.05);
	p.loud(30.0);
	assert_eq!(p.a.current, 256);
	assert_eq!(p.a.pending, Some(128));
	assert_eq!(p.a.phase(), "tightening");
	p.go(1.0);
	assert_eq!(p.a.current, 128);
}

#[test]
fn policy_remembered_per_output_starts_at_the_stable_size_stays_above_what_failed() {
	let mut p = Policy::new();
	p.mem = AutoMemory { stable: Some(128), failed: Some(64), failed_at: Some(at(2026, 10, 22, 0, 0, 0).wall()), floor: None };
	p.go(0.05);
	assert_eq!(p.a.current, 128);
	p.go(60.0);
	assert_eq!(p.a.current, 128, "64 failed a day ago");
	// another output: its own memory, safe start
	let s = p.a.step(p.now, "speakers|shared", &AutoMemory::NONE, false, 0, 0.0, 0, 0);
	assert_eq!(s.period, AutoBuffer::SAFE);
}

#[test]
fn policy_a_failed_size_is_tried_again_after_a_week() {
	let mut p = Policy::new();
	p.mem = AutoMemory { stable: Some(128), failed: Some(64), failed_at: Some(at(2026, 10, 1, 0, 0, 0).wall()), floor: None };
	p.go(0.05);
	p.go(23.0);
	assert_eq!(p.a.current, 64);
}

/// A failure dated in the future (the wall clock set back since, or a settings file from another
/// computer) can't be aged: it counts as old, never a ban with no end.
#[test]
fn policy_a_failure_dated_in_the_future_is_not_a_ban_without_end() {
	let mut p = Policy::new();
	p.mem = AutoMemory { stable: Some(128), failed: Some(64), failed_at: Some(at(2030, 1, 1, 0, 0, 0).wall()), floor: None };
	p.go(0.05);
	p.go(23.0);
	assert_eq!(p.a.current, 64);
}

#[test]
fn policy_the_device_minimum_a_smaller_request_with_the_same_device_buffer_goes_back_and_is_remembered() {
	let mut p = Policy::new();
	p.go(0.05);
	p.go_with(23.0, true, false, 144); // the device gives 144 frames whatever is asked below it
	assert_eq!(p.a.current, 128);
	p.go_with(3.0, true, false, 144);
	assert_eq!(p.mem.floor, Some(256), "128 gave the same buffer as 256: no point below 256");
	assert_eq!(p.a.current, 256);
	p.go_with(60.0, true, false, 144);
	assert_eq!(p.a.current, 256);
}

#[test]
fn policy_the_device_minimum_from_the_system_sizes_below_it_are_not_tried() {
	assert_eq!(AutoBuffer::floor_of(144), 128, "64 and 128 both give 144 frames");
	assert_eq!(AutoBuffer::floor_of(48), 0);
	assert_eq!(AutoBuffer::floor_of(0), 0);
	let mut p = Policy::new();
	p.go(0.05);
	for _ in 0..120 * 20 {
		p.now += Duration::from_millis(50);
		let buffer = if p.a.current < 144 { 144 } else { p.a.current };
		let s = p.a.step(p.now, "dock|exclusive", &p.mem, true, 0, 0.0, buffer, 144);
		if let Some(r) = s.remember {
			p.mem = r;
		}
	}
	assert_eq!(p.a.current, 128);
	assert_eq!(p.mem.stable, Some(128));
	assert_eq!(p.mem.floor, None, "known from the system, not learned by a wasted reopen");
}

#[test]
fn policy_a_failure_at_the_largest_size_stays_there_and_says_so() {
	let mut p = Policy::new();
	p.mem = AutoMemory { stable: Some(512), ..AutoMemory::NONE };
	p.go(0.05);
	assert_eq!(p.a.current, 512);
	p.go(3.0);
	p.drops += 1;
	p.go(0.1);
	assert_eq!(p.a.current, 512);
	assert!(p.notes.last().unwrap().contains("the largest"));
}

// ------------------------------------------------------------------------ Auto through ThroughPc

fn run_periods(r: &Rig) -> Vec<i64> {
	r.fake.configs().iter().filter(|c| c.run).map(|c| c.period).collect()
}

#[test]
fn through_pc_settles_on_the_smallest_clean_size_for_the_output_and_remembers_it_by_device_id() {
	let dock = || {
		vec![
			AudioDevice::new("Headphones (TBT200 Dock)")
				.with_id("{0.0.0.00000000}.{dock}")
				.with_transport(AudioTransport::Usb)
				.default_device(),
		]
	};
	let r = Rig::with(
		RigOptions { prefs: AudioPrefs { through: true, exclusive_output: true, ..AudioPrefs::default() }, ..RigOptions::default() },
		|f| {
			f.s().outputs = dock();
			f.s().stable_from = HashMap::from([(String::new(), 128)]); // the default output drops out below 128
		},
	);
	r.play(1.0, 0.0);
	assert_eq!(r.fake.last().period, 256);
	assert!(r.fake.last().exclusive_output, "turned on, a wired output: exclusive");
	r.play(24.0, 0.0);
	assert_eq!(r.fake.last().period, 128);
	r.play(20.5, 0.0);
	assert_eq!(r.fake.last().period, 64);
	r.play(4.0, 0.0);
	assert_eq!(r.fake.last().period, 128, "one dropout at 64 after its priming: back one step");
	assert_eq!(run_periods(&r), vec![256, 128, 64, 128]);
	assert!(r.pc.dropouts_last_minute()[&DropSide::Output] > 0);
	assert!(r.logs_with("dropout: ring empty") > 0, "every dropout is logged with its cause");
	r.play(70.0, 0.0);
	assert_eq!(r.fake.last().period, 128);
	let key = "{0.0.0.00000000}.{dock}|exclusive";
	assert_eq!(r.last_saved().auto_memory[key].stable, Some(128));
	assert_eq!(r.last_saved().auto_memory[key].failed, Some(64));

	// the next start: straight to 128
	let again = Rig::with(RigOptions { prefs: r.last_saved(), ..RigOptions::default() }, |f| f.s().outputs = dock());
	again.play(1.0, 0.0);
	assert_eq!(run_periods(&again)[0], 128);
}

#[test]
fn through_pc_input_side_dropouts_do_not_move_auto() {
	let r = Rig::new(AudioPrefs { through: true, ..AudioPrefs::default() });
	r.play(23.0, 0.0);
	assert_eq!(r.fake.last().period, 128);
	for _ in 0..5 {
		r.fake.dropout(true);
		r.play(1.0, 0.0);
	}
	assert!(r.fake.last().period <= 128);
	assert_eq!(r.logs_with("backing off"), 0);
	assert_eq!(r.pc.dropouts_last_minute()[&DropSide::Input], 5);
}

#[test]
fn through_pc_the_board_buffer_auto_sets_the_smallest_target_that_keeps_the_board_at_0_underruns() {
	let r = Rig::new(AudioPrefs { through: true, period: 128, ..AudioPrefs::default() });
	r.play(1.0, 0.0);
	assert_eq!(r.pc.board_target_wanted(), 96, "the firmware default");
	r.pc.set_board_target_known(true);
	let t = std::cell::Cell::new(96);
	let poll = |underruns: i64| {
		r.play(2.0, 0.0);
		r.pc.board_stats(BoardAudioStats {
			underruns: Some(underruns),
			ring_target: Some(t.get()),
			ring_filtered: Some(t.get() as f64),
			streaming: Some(true),
			..BoardAudioStats::default()
		});
		t.set(r.pc.board_target_wanted()); // the app sets it
	};
	for _ in 0..17 {
		poll(0);
	}
	assert_eq!(t.get(), 88, "30 s clean: one step smaller");
	for _ in 0..16 {
		poll(0);
	}
	assert_eq!(t.get(), 80);
	poll(1);
	assert_eq!(t.get(), 88, "an underrun: one step back at once");
	for _ in 0..70 {
		poll(0);
	}
	assert_eq!(t.get(), 88, "80 underran: never again");
	let mem = r.last_saved().auto_memory[BoardBuffer::MEMORY_KEY];
	assert_eq!((mem.failed, mem.stable), (Some(80), Some(88)));
	assert!(r.logs_with("board buffer:") > 0);
	r.pc.set_board_buffer(120);
	assert_eq!(r.pc.board_target_wanted(), 120);
	assert_eq!(AudioPrefs::from_json(&r.pc.prefs().to_json()).board_buffer, 120);
}

#[test]
fn through_pc_a_manual_size_is_used_as_it_is() {
	let r =
		Rig::with(RigOptions { prefs: AudioPrefs { through: true, period: 64, ..AudioPrefs::default() }, ..RigOptions::default() }, |f| {
			f.s().stable_from = HashMap::from([(String::new(), 128)])
		});
	r.play(60.0, 0.0);
	assert_eq!(run_periods(&r).into_iter().collect::<BTreeSet<_>>(), BTreeSet::from([64]));
}

#[test]
fn through_pc_bluetooth_output_shared_and_a_one_line_note() {
	let r = Rig::with(RigOptions { prefs: AudioPrefs { through: true, ..AudioPrefs::default() }, ..RigOptions::default() }, |f| {
		f.s().outputs =
			vec![AudioDevice::new("Headphones (WH-1000XM4)").with_id("bt").with_transport(AudioTransport::Bluetooth).default_device()]
	});
	r.play(1.0, 0.0);
	assert!(!r.fake.last().exclusive_output);
	assert_eq!(r.pc.output_hint().as_deref(), Some(BLUETOOTH_NOTICE));
	assert!(AudioDevice::new("Speakers").with_id(r"SWD\MMDEVAPI\x\BTHENUM\{0000110b}").is_bluetooth());
	assert!(AudioDevice::new("AirPods Pro").is_bluetooth());
	assert!(!AudioDevice::new("Speakers (Realtek)").is_bluetooth());
}

#[test]
fn through_pc_exclusive_output_held_by_another_program_shared_with_a_quiet_note() {
	let r = Rig::with(
		RigOptions { prefs: AudioPrefs { through: true, exclusive_output: true, ..AudioPrefs::default() }, ..RigOptions::default() },
		|f| f.s().exclusive_busy = true,
	);
	r.play(1.0, 0.0);
	assert!(r.fake.last().exclusive_output);
	assert!(!r.pc.st().playback_exclusive);
	assert_eq!(r.pc.output_hint().as_deref(), Some("Shared output: another program holds it exclusively."));
	assert!(r.pc.playing());
}

#[test]
fn through_pc_macos_no_exclusive_mode() {
	let r = Rig::with(
		RigOptions { prefs: AudioPrefs { through: true, ..AudioPrefs::default() }, windows: false, ..RigOptions::default() },
		|_| {},
	);
	r.play(1.0, 0.0);
	assert!(!r.fake.last().exclusive_output);
}

#[test]
fn through_pc_dropouts_by_side_in_the_last_minute_board_input_output() {
	let r = Rig::new(AudioPrefs { through: true, period: 128, ..AudioPrefs::default() });
	r.play(3.0, 0.0);
	r.fake.dropout(true);
	r.fake.dropout(false);
	r.play(0.1, 0.0);
	r.pc.board_stats(BoardAudioStats {
		sent: Some(2000),
		underruns: Some(1),
		host_skipped: Some(1),
		overruns: Some(3),
		ring_min: Some(0),
		ring_max: Some(160),
		ring_filtered: Some(120.0),
		..BoardAudioStats::default()
	});
	assert_eq!(
		r.pc.dropouts_last_minute(),
		HashMap::from([(DropSide::Board, 2), (DropSide::Input, 1), (DropSide::Output, 1)]),
		"board: underruns + host skipped (overruns are not)"
	);
	assert_eq!(r.pc.dropout_line(), "dropouts: 4 in the last minute");
	assert!(r.pc.breakdown().usb_measured);
	assert!((r.pc.breakdown().usb - ((120.0 - 24.0) / 48.0 + 1.23)).abs() < 1e-9);
	assert_eq!(r.logs_with("dropout on the board: 1 underrun (its ring ran dry), 1 frame the host skipped (1 ms gaps)"), 1);
	assert!(r.logs_with("input late") > 0);
	r.play(61.0, 0.0);
	assert!(r.pc.dropouts_last_minute().values().all(|&n| n == 0));
	assert!(!r.pc.breakdown().usb_measured, "old board numbers: the estimate again");
}

#[test]
fn through_pc_the_breakdown_adds_up() {
	let r = Rig::new(AudioPrefs { through: true, period: 128, ..AudioPrefs::default() });
	r.play(1.0, 0.0);
	let b = r.pc.breakdown();
	assert!((b.total() - (b.input + b.ring + b.output + b.usb)).abs() < 1e-9);
	assert!((b.output - 128.0 / 48.0).abs() < 1e-6);
	assert!((b.usb - ((96.0 - 24.0) / 48.0 + 1.23)).abs() < 1e-9, "no board numbers yet: its 2 ms default target, the fetch and the bus");
}

/// The intervals are on the monotonic clock: the wall clock set back an hour while the board plays
/// cleanly (an NTP step, a time zone fix) neither stops the tightening nor makes a window negative.
/// (On the wall clock, 30 s of clean playing measured -59.5 min, and the buffer stayed where it was.)
#[test]
fn a_wall_clock_set_back_does_not_stop_the_board_buffer_tightening() {
	let mut b = BoardBuffer::default();
	let mem = AutoMemory::NONE;
	let t0 = at(2026, 10, 23, 12, 0, 0);
	b.step(t0, &mem, true, 0);
	b.step(t0 + Duration::from_secs(2), &mem, true, 0);
	// the wall clock now reads an hour earlier; the monotonic one went on
	let set_back = Time::starting_at(t0.wall() - chrono::TimeDelta::hours(1)) + Duration::from_secs(2);
	assert!(set_back.wall() < t0.wall() && set_back > t0);
	let mut t = set_back;
	for _ in 0..20 {
		t += Duration::from_secs(2);
		b.step(t, &mem, true, 0);
	}
	assert!(t - t0 >= Duration::from_secs(40));
	assert!(b.current < BoardBuffer::START, "30 s clean: one step tighter ({})", b.current);
}
