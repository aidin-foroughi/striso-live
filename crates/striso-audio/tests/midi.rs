//! MIDI input: MidiInputs (the choice, hot-plug, "in use", stop) against FakeMidiBackend on fake
//! time, and the native binding (ioquay's ioquay_midi.h) when the library is there: init and the
//! list (opens nothing), ioq_midi_inject through the recording test sink, the monitor, and the
//! fake's parser against the native one on a random byte stream. No MIDI device needed.
mod support;

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::json;
use striso_audio::*;
use striso_proto::rt::{ManualRuntime, Runtime};

/// Sinks for the fake backend alone (it never calls them).
struct FakeSinks(usize, usize);

// SAFETY: given only to FakeMidiBackend, which never calls a sink
unsafe impl MidiSinks for FakeSinks {
	fn sinks(&self) -> (usize, usize, usize) {
		(self.0, 0, self.1)
	}
}

fn fake_sinks(f: usize, user: usize) -> Rc<dyn MidiSinks> {
	Rc::new(FakeSinks(f, user))
}

struct Rig {
	m: ManualRuntime,
	fake: Rc<FakeMidiBackend>,
	prefs: Rc<RefCell<Vec<serde_json::Value>>>,
	logs: Rc<RefCell<Vec<String>>>,
	inputs: MidiInputs,
	notified: Rc<Cell<usize>>,
	_sub: striso_proto::rt::Subscription,
}

impl Rig {
	fn new(chosen: &[&str]) -> Self {
		let m = ManualRuntime::new();
		let fake = Rc::new(FakeMidiBackend::default());
		let clock = m.clone();
		fake.s().clock = Some(Box::new(move || clock.now().as_micros() as i64));
		let prefs = Rc::new(RefCell::new(Vec::new()));
		let logs = Rc::new(RefCell::new(Vec::new()));
		let (p, l) = (prefs.clone(), logs.clone());
		let inputs = MidiInputs::new(
			fake.clone(),
			MidiInputsOptions {
				chosen: chosen.iter().map(|s| s.to_string()).collect(),
				on_prefs: Some(Box::new(move |j: &serde_json::Value| p.borrow_mut().push(j.clone()))),
				log: Some(Box::new(move |s: &str| l.borrow_mut().push(s.to_string()))),
				rt: Some(m.rt()),
				..MidiInputsOptions::default()
			},
		);
		let notified = Rc::new(Cell::new(0));
		let n = notified.clone();
		let sub = inputs.add_listener(move |_| n.set(n.get() + 1));
		Self { m, fake, prefs, logs, inputs, notified, _sub: sub }
	}

	fn seconds(&self, s: f64) {
		self.m.advance(Duration::from_micros((s * 1e6).round() as u64));
	}

	fn st(&self, id: &str) -> MidiInputStatus {
		self.inputs.status(id).expect("a status")
	}

	fn ids_states(&self) -> Vec<String> {
		self.inputs.devices().iter().map(|d| format!("{}:{}", d.id, d.state.name())).collect()
	}

	fn opens(&self, id: &str) -> usize {
		let o = format!("open {id}");
		self.fake.calls().iter().filter(|c| **c == o).count()
	}

	fn last_prefs(&self) -> serde_json::Value {
		self.prefs.borrow().last().cloned().expect("prefs")
	}
}

fn set(ids: &[&str]) -> BTreeSet<String> {
	ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn nothing_chosen_nothing_opened_select_opens_at_once_and_is_persisted() {
	let r = Rig::new(&[]);
	r.fake.plug("A", Some("LinnStrument"), "");
	r.fake.plug("B", Some("Striso"), "");
	assert!(r.inputs.start());
	assert!(!r.fake.calls().iter().any(|c| c.starts_with("open")));
	assert_eq!(r.ids_states(), ["A:off", "B:off"]);

	r.inputs.select("A", true);
	assert!(r.fake.calls().contains(&"open A".to_string()));
	assert_eq!(r.st("A").state, MidiInputState::Open);
	assert_eq!(r.st("A").text, "open");
	assert_eq!(r.last_prefs(), json!({"inputs": [{"id": "A", "name": "LinnStrument"}]}));
	assert!(r.notified.get() > 0);

	// what the open input plays reaches the sink as USB-MIDI packets, exactly
	r.inputs.set_sinks(Some(fake_sinks(0x1234, 0x5678)));
	assert_eq!(r.fake.s().sink_fn, 0x1234);
	r.fake.play("A", &[0x90, 60, 100, 0xF8, 62, 0, 0xF0, 1, 2, 0xF7, 0xD0, 0x22]);
	assert_eq!(r.fake.s().sink_calls, vec![vec![0x09, 0x90, 60, 100, 0x09, 0x90, 62, 0, 0x0D, 0xD0, 0x22, 0]]);
	assert_eq!(r.fake.play("B", &[0x90, 60, 100]), 0, "B is not chosen: closed");

	r.inputs.select("A", false);
	assert_eq!(r.fake.calls().last().unwrap(), "close A");
	assert_eq!(r.st("A").state, MidiInputState::Off);
	assert_eq!(r.last_prefs(), json!({"inputs": []}));
	r.inputs.stop();
}

#[test]
fn one_device_two_views_listed_once_opened_once_the_2_0_one() {
	let r = Rig::new(&["W"]); // the WinMM port, chosen in an earlier run
	r.fake.plug("W", Some("Striso board #279"), "swd-striso");
	r.fake.plug("K", Some("Keyboard"), "");
	assert!(r.inputs.start());
	assert_eq!(r.inputs.devices().iter().map(|d| d.id.clone()).collect::<Vec<_>>(), ["W", "K"]);
	assert_eq!(r.st("W").state, MidiInputState::Open);
	// the service's MIDI 2.0 endpoint of the same device appears a moment later
	r.fake.plug("U", Some("Striso"), "swd-striso");
	r.fake.s().midi2.insert("U".into());
	r.seconds(1.1);
	assert_eq!(
		r.inputs.devices().iter().map(|d| format!("{}:{}:{}", d.id, d.state.name(), d.midi2)).collect::<Vec<_>>(),
		["K:off:false", "U:open:true"],
		"listed once, the 2.0 view"
	);
	let calls = r.fake.calls();
	let pos = |c: &str| calls.iter().position(|x| x == c).unwrap_or_else(|| panic!("{c} in {calls:?}"));
	assert!(pos("open W") < pos("open U") && pos("open U") < pos("close W"));
	assert_eq!(r.inputs.chosen(), set(&["U"]));
	assert_eq!(r.last_prefs()["inputs"], json!([{"id": "U", "name": "Striso"}]));
	assert!(r.logs.borrow().iter().any(|l| l.contains("is the same device as")));
	// the hidden view is closed: what it plays goes nowhere, nothing arrives twice
	assert_eq!(r.fake.play("W", &[0x90, 60, 100]), 0);
	// choosing either view chooses the device
	r.inputs.select("U", false);
	assert!(r.inputs.chosen().is_empty());
	r.inputs.select("W", true);
	assert_eq!(r.inputs.chosen(), set(&["U"]));
	assert_eq!(r.st("U").state, MidiInputState::Open);
	// the 2.0 view goes (the service stopped): the 1.0 port is the device now
	r.fake.unplug("U");
	r.fake.s().midi2.remove("U");
	r.seconds(1.1);
	assert_eq!(r.ids_states(), ["W:open", "K:off"]);
	assert_eq!(r.inputs.chosen(), set(&["W"]));
	r.inputs.stop();
}

#[test]
fn two_midi_1_0_ports_of_one_device_stay_two_inputs() {
	let r = Rig::new(&["P1", "P2"]);
	r.fake.plug("P1", Some("Interface port 1"), "entity:42");
	r.fake.plug("P2", Some("Interface port 2"), "entity:42");
	assert!(r.inputs.start());
	assert_eq!(r.ids_states(), ["P1:open", "P2:open"], "no MIDI 2.0 view: nothing is hidden");
	assert_eq!(r.fake.play("P2", &[0x90, 60, 100]), 1);
	r.inputs.stop();
}

#[test]
fn unplugged_and_back_not_connected_then_reopened_by_the_next_refresh() {
	let r = Rig::new(&["A"]);
	r.fake.plug("A", Some("Striso"), "");
	r.inputs.start();
	assert_eq!(r.st("A").state, MidiInputState::Open);
	r.inputs.set_sinks(Some(fake_sinks(1, 2)));

	r.fake.unplug("A");
	r.seconds(1.0);
	assert_eq!(r.st("A").state, MidiInputState::NotConnected);
	assert_eq!(r.st("A").text, "not connected");
	assert_eq!(r.st("A").name, "Striso", "the name is kept while it is away");
	let gone = r.fake.devices().into_iter().find(|d| d.id == "A").unwrap();
	assert!(!gone.present);
	assert_eq!(gone.error, MIDI_ERR_GONE);

	r.seconds(3.0);
	assert_eq!(r.opens("A"), 1, "not retried while away");

	r.fake.plug("A", Some("Striso"), "");
	r.seconds(1.0);
	assert_eq!(r.opens("A"), 2);
	assert_eq!(r.st("A").state, MidiInputState::Open);
	r.fake.play("A", &[0xB0, 74, 64]);
	assert_eq!(r.fake.s().sink_calls.last().unwrap(), &vec![0x0B, 0xB0, 74, 64]);
	r.inputs.stop();
}

#[test]
fn in_use_by_another_program_says_so_retries_every_second_opens_when_freed() {
	let r = Rig::new(&["K"]);
	r.fake.plug("K", Some("Keyboard"), "");
	r.fake.s().in_use.insert("K".into());
	r.inputs.start();
	assert_eq!(r.st("K").state, MidiInputState::InUse);
	assert_eq!(r.st("K").text, "in use by another program");
	r.seconds(2.0);
	assert_eq!(r.opens("K"), 3);
	assert_eq!(r.logs.borrow().iter().filter(|l| l.contains("in use")).count(), 1, "logged once, not every retry");

	r.fake.s().in_use.remove("K");
	r.seconds(1.0);
	assert_eq!(r.st("K").state, MidiInputState::Open);

	r.fake.s().open_errors.insert("X".into(), MIDI_ERR_OPEN);
	r.fake.plug("X", Some("Broken"), "");
	r.inputs.select("X", true);
	assert_eq!(r.st("X").state, MidiInputState::Error);
	assert_eq!(r.st("X").text, midi_error_text(MIDI_ERR_OPEN));
	r.inputs.stop();
}

#[test]
fn a_chosen_input_that_is_not_there_is_listed_as_not_connected() {
	let r = Rig::new(&[]);
	r.inputs.select("Z", true);
	assert_eq!(r.st("Z").state, MidiInputState::Stopped);
	r.inputs.start();
	assert_eq!(r.inputs.devices().len(), 1);
	assert_eq!(r.inputs.devices()[0].id, "Z");
	assert_eq!(r.st("Z").state, MidiInputState::NotConnected);
	r.inputs.stop();
}

#[test]
fn stop_closes_everything_and_leaves_no_timer() {
	let r = Rig::new(&["A", "B"]);
	r.fake.plug("A", None, "");
	r.fake.plug("B", None, "");
	r.inputs.start();
	r.m.run_until_stalled();
	assert_eq!(r.m.pending_timers(), 1);
	assert_eq!(r.fake.devices().iter().filter(|d| d.open).count(), 2);

	r.inputs.stop();
	r.m.run_until_stalled();
	assert_eq!(r.fake.calls().last().unwrap(), "closeAll");
	assert_eq!(r.fake.devices().iter().filter(|d| d.open).count(), 0);
	assert_eq!(r.m.pending_timers(), 0);
	let n = r.fake.s().refreshes;
	r.seconds(10.0);
	assert_eq!(r.fake.s().refreshes, n, "nothing runs while stopped");
	assert_eq!(r.st("A").state, MidiInputState::Stopped);

	// start again: reopened
	r.inputs.start();
	assert_eq!(r.fake.devices().iter().filter(|d| d.open).count(), 2);
	r.inputs.dispose();
	r.m.run_until_stalled();
	assert_eq!(r.m.pending_timers(), 0);
	assert!(!r.fake.inited());
}

#[test]
fn no_midi_system_start_says_so_and_runs_nothing() {
	let r = Rig::new(&["A"]);
	r.fake.s().available = false;
	assert!(!r.inputs.start());
	assert!(!r.inputs.available());
	r.m.run_until_stalled();
	assert_eq!(r.m.pending_timers(), 0);
	assert_eq!(r.st("A").state, MidiInputState::Stopped);
	assert_eq!(r.st("A").text, midi_error_text(MIDI_ERR_SYSTEM));
}

#[test]
fn activity_messages_in_the_last_second_per_input_and_total() {
	let r = Rig::new(&["A", "B"]);
	r.fake.plug("A", None, "");
	r.fake.plug("B", None, "");
	r.inputs.start();
	r.seconds(0.5);
	for i in 0..10 {
		r.fake.play("A", &[0xA0, 60, i]);
	}
	r.fake.play("B", &[0x90, 60, 1, 0x80, 60, 0]);
	r.seconds(0.5); // the tick at 1 s
	assert_eq!(r.inputs.activity_of("A"), 10);
	assert_eq!(r.inputs.activity_of("B"), 2);
	assert_eq!(r.inputs.activity(), 12);
	assert_eq!(r.st("A").activity, 10);
	assert_eq!(r.inputs.recent().len(), 12);
	r.seconds(1.0);
	assert_eq!(r.inputs.activity(), 0, "quiet for a second");
	r.inputs.stop();
}

#[test]
fn prefs_to_json_and_back_a_plain_list_too() {
	let fake: Rc<dyn MidiBackend> = Rc::new(FakeMidiBackend::default());
	let a = MidiInputs::new(
		fake.clone(),
		MidiInputsOptions {
			chosen: vec!["b".into(), "a".into()],
			names: [("a".to_string(), "Alpha".to_string())].into_iter().collect(),
			..MidiInputsOptions::default()
		},
	);
	assert_eq!(a.to_json(), json!({"inputs": [{"id": "a", "name": "Alpha"}, {"id": "b"}]}));
	assert_eq!(MidiInputs::from_json(fake.clone(), &a.to_json(), MidiInputsOptions::default()).chosen(), set(&["a", "b"]));
	assert_eq!(MidiInputs::from_json(fake.clone(), &json!(["x", "y"]), MidiInputsOptions::default()).chosen(), set(&["x", "y"]));
	assert!(MidiInputs::from_json(fake.clone(), &serde_json::Value::Null, MidiInputsOptions::default()).chosen().is_empty());
	assert_eq!(MidiInputs::from_json(fake, &a.to_json(), MidiInputsOptions::default()).status("a").unwrap().name, "Alpha");
}

#[test]
fn the_fake_parser_running_status_real_time_sysex_2_byte_messages_velocity_0() {
	let mut p = MidiParser::new();
	assert_eq!(p.feed(&[0x90, 60, 100, 62, 0]), [9, 0x90, 60, 100, 9, 0x90, 62, 0]);
	assert!(p.feed(&[0xF8, 0xFE]).is_empty());
	assert!(p.feed(&[0xF0, 1, 2, 0xF7, 64, 1]).is_empty(), "sysex cancels running status");
	assert_eq!(p.feed(&[0xC2, 5, 0xE0, 0, 0x40]), [0xC, 0xC2, 5, 0, 0xE, 0xE0, 0, 0x40]);
	assert!(p.feed(&[0xF2, 1, 2, 0xB0]).is_empty());
	assert!(p.feed(&[7]).is_empty());
	assert_eq!(p.feed(&[0x7F]), [0xB, 0xB0, 7, 0x7F]);
}

// ------------------------------------------------------------------------ native

/// One native test at a time: the library is one per process (its MIDI is global).
static NATIVE: Mutex<()> = Mutex::new(());

fn native() -> Option<(std::sync::MutexGuard<'static, ()>, NativeMidiBackend)> {
	let g = NATIVE.lock().unwrap_or_else(|e| e.into_inner());
	// Linux: the MIDI inputs are the ALSA sequencer's; a container (the CI's Docker) has none
	if cfg!(target_os = "linux") && !std::path::Path::new("/dev/snd/seq").exists() {
		eprintln!("skipped: no ALSA sequencer here (/dev/snd/seq)");
		return None;
	}
	let Some(path) = support::lib() else {
		eprintln!("skipped: striso_audio is not built");
		return None;
	};
	let l = Rc::new(StrisoAudioLib::load(Some(&path)).expect("the library"));
	Some((g, NativeMidiBackend::of(&l).expect("the library's MIDI")))
}

#[test]
fn native_init_and_list_the_system_inputs_opens_nothing() {
	let Some((_g, m)) = native() else { return };
	assert!(m.init());
	assert!(m.init(), "idempotent");
	let g = m.refresh();
	assert_eq!(m.refresh(), g, "nothing changed");
	let list = m.devices();
	println!(
		"MIDI inputs: {}",
		if list.is_empty() { "none".into() } else { list.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(", ") }
	);
	assert!(!list.iter().any(|d| d.open && !d.is_virtual));
	assert_eq!(m.open("rust test: no such input"), MIDI_ERR_NOT_FOUND);
}

#[test]
fn native_a_sink_that_takes_nothing_waits_then_goes_once_it_drains_past_the_wait_lost_never_cut() {
	let Some((_g, m)) = native() else { return };
	let mt = m.testing().expect("the test build of the library");
	m.init();
	m.set_sinks(Some(mt.sinks(true, false)));
	mt.sink_read();
	// the test sink holds 64 KB, all or none: fill it
	let note = [0x90, 60, 100];
	for _ in 0..16384 {
		m.inject("rust-full", &note);
	}
	let lost0 = m.sink_lost();
	// nobody drains: after the wait the note is lost, and nothing of it went in
	let t = Instant::now();
	m.inject("rust-full", &[0x80, 60, 0]);
	assert!(t.elapsed() >= Duration::from_millis(400));
	assert_eq!(m.sink_lost(), lost0 + 1);
	// another thread drains it 50 ms into the wait: the Note Off gets there
	let path = m.library().path.clone();
	let (tx, rx) = std::sync::mpsc::channel();
	let drain = std::thread::spawn(move || {
		let l = StrisoAudioLib::load(Some(&path)).expect("the library");
		let m2 = NativeMidiBackend::of(&Rc::new(l)).expect("MIDI");
		let t2 = m2.testing().expect("the test build");
		tx.send(()).expect("ready");
		std::thread::sleep(Duration::from_millis(50));
		t2.sink_read();
	});
	rx.recv().expect("ready");
	m.inject("rust-full", &[0x80, 60, 0]);
	assert_eq!(m.sink_lost(), lost0 + 1, "taken once the board had room");
	drain.join().expect("the drain");
	assert_eq!(mt.sink_read(), [0x08, 0x80, 60, 0]);
	m.set_sinks(None);
}

#[test]
fn native_inject_without_a_device_exact_packets_to_the_sink_the_monitor_the_virtual_device() {
	let Some((_g, m)) = native() else { return };
	let mt = m.testing().expect("the test build of the library");
	m.init();
	m.set_sinks(Some(mt.sinks(true, false)));
	mt.sink_read();
	m.events();
	let n = m.inject("rust-test", &[0x90, 60, 100, 0xF8, 62, 0, 0xF0, 1, 2, 0xF7, 0xC3, 5, 0xFE]);
	assert_eq!(n, 3);
	assert_eq!(mt.sink_read(), [0x09, 0x90, 60, 100, 0x09, 0x90, 62, 0, 0x0C, 0xC3, 5, 0]);
	let d = m.devices().into_iter().find(|d| d.id == "rust-test").expect("the virtual device");
	assert!(d.is_virtual);
	assert!(d.open);
	assert_eq!(d.messages, 3);
	let ev = m.events();
	assert_eq!(ev.iter().map(|e| e.bytes.clone()).collect::<Vec<_>>(), vec![vec![0x90, 60, 100], vec![0x90, 62, 0], vec![0xC3, 5]]);
	assert!(ev.iter().all(|e| e.device == d.slot));
	assert_eq!(ev.last().unwrap().t_us, d.last_us);
	assert!(d.last_us >= 1 && d.last_us <= m.clock_us());

	// MidiInputs sees it as an open (virtual) input
	let lib = m.library().clone();
	let inputs = MidiInputs::new(Rc::new(NativeMidiBackend::of(&lib).expect("MIDI")), MidiInputsOptions::default());
	inputs.start();
	assert_eq!(inputs.status("rust-test").unwrap().state, MidiInputState::Open);
	inputs.stop();

	// with no sink: not delivered
	m.set_sinks(None);
	m.inject("rust-test", &[0xB0, 1, 2]);
	assert!(mt.sink_read().is_empty());
	m.close("rust-test");
	assert!(!m.devices().iter().any(|d| d.id == "rust-test"));
}

#[test]
fn native_midi_2_0_ump_words_untouched_to_the_ump_sink_the_input_is_midi_2_0_bytes_stay_on_the_byte_sink() {
	let Some((_g, m)) = native() else { return };
	let mt = m.testing().expect("the test build of the library");
	m.init();
	m.set_sinks(Some(mt.sinks(true, true)));
	mt.sink_read();
	mt.ump_sink_read();
	const WORDS: [u32; 7] = [0x40D10000, 0x8CCCCCCC, 0x40913E00, 0xB0000000, 0x00000000, 0x40813E00, 0x50000000];
	assert_eq!(m.inject_ump("rust-ump", &WORDS), 4, "4 packets");
	assert_eq!(mt.ump_sink_read(), WORDS);
	assert!(mt.sink_read().is_empty(), "no translation to MIDI 1.0");
	let d = m.devices().into_iter().find(|d| d.id == "rust-ump").expect("the device");
	assert!(d.midi2());
	assert_eq!(d.messages, 4);
	let lib = m.library().clone();
	let inputs = MidiInputs::new(Rc::new(NativeMidiBackend::of(&lib).expect("MIDI")), MidiInputsOptions::default());
	inputs.start();
	assert!(inputs.status("rust-ump").unwrap().midi2);
	inputs.stop();
	m.inject("rust-bytes", &[0x90, 60, 100]);
	assert!(mt.ump_sink_read().is_empty());
	assert_eq!(mt.sink_read(), [0x09, 0x90, 60, 100]);
	m.close("rust-ump");
	m.close("rust-bytes");
	m.set_sinks(None);
}

#[test]
fn native_midi_2_0_through_the_system_words_untouched() {
	let Some((_g, m)) = native() else { return };
	let mt = m.testing().expect("the test build of the library");
	m.init();
	let Some(id) = mt.ump_source() else {
		println!("skipped: no MIDI 2.0 source on this system: {}", m.midi2_status());
		return;
	};
	m.refresh();
	let d = m.devices().into_iter().find(|d| d.id == id).expect("the source's input");
	assert!(d.midi2(), "{d}");
	m.set_sinks(Some(mt.sinks(false, true)));
	mt.ump_sink_read();
	assert_eq!(m.open(&id), MIDI_OK);
	const WORDS: [u32; 6] = [0x40D10000, 0x8CCCCCCC, 0x40913E00, 0xB0000000, 0x40813E00, 0x50000000];
	assert_eq!(mt.ump_send(&WORDS), 0);
	let mut got = Vec::new();
	let t = Instant::now();
	while got.len() < WORDS.len() && t.elapsed() < Duration::from_secs(2) {
		got.extend(mt.ump_sink_read());
	}
	println!("MIDI 2.0 through {}: {} words in {} ms", d.name, got.len(), t.elapsed().as_millis());
	assert_eq!(got, WORDS);
	m.close(&id);
	m.set_sinks(None);
}

#[test]
fn native_the_fake_parser_equals_the_native_one_on_20000_random_bytes() {
	let Some((_g, m)) = native() else { return };
	let mt = m.testing().expect("the test build of the library");
	m.init();
	m.set_sinks(Some(mt.sinks(true, false)));
	mt.sink_read();
	// a small fixed generator (xorshift): mostly data, some statuses of every kind, real time and sysex
	let mut x: u32 = 7;
	let mut next = |n: u32| {
		x ^= x << 13;
		x ^= x >> 17;
		x ^= x << 5;
		x % n
	};
	let bytes: Vec<u8> = (0..20000)
		.map(|_| match next(10) {
			0..=5 => next(0x80) as u8,
			6 | 7 => (0x80 + next(0x70)) as u8,
			8 => (0xF0 + next(0x10)) as u8,
			_ => 0xF8,
		})
		.collect();
	let want = MidiParser::new().feed(&bytes);
	let mut got = Vec::new();
	for c in bytes.chunks(500) {
		m.inject("rust-cross", c);
		got.extend(mt.sink_read());
	}
	assert!(want.len() > 1000);
	assert_eq!(got, want);
	m.set_sinks(None);
	m.close("rust-cross");
	m.events();
	m.shutdown();
	assert!(m.devices().is_empty());
}
