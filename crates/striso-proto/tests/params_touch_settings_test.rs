//! Parameters (morph, mutate, undo, presets to JSON and C), the key equalizer math, and what the
//! board reports of its settings: StcX as the firmware writes it (tests/fixtures/settings_layout.txt),
//! StcY, Stcy and StcH. The client against the board's lists, settings and hero knobs:
//! crates/striso-virtual's settings tests.
mod support;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;

use striso_proto::*;
use support::{fixture_key_layout, read_fixture};

#[allow(non_snake_case)]
fn P() -> Vec<Param> {
	vec![
		Param::new(0, "gain", "level", 0.0, 4.0, 1.0, Kind::Continuous),
		Param::new(1, "steps", "osc", 0.0, 7.0, 2.0, Kind::Integer),
		Param::new(2, "sync", "osc", 0.0, 1.0, 0.0, Kind::OnOff),
	]
}

fn corner(v: &[(&str, f64)]) -> Snapshot {
	let mut values = BTreeMap::new();
	values.insert(Target::Voice, v.iter().map(|(k, x)| (k.to_string(), *x)).collect());
	values.insert(Target::Fx, BTreeMap::new());
	Snapshot::new("va:pad", values)
}

fn stcx() -> Vec<String> {
	read_fixture("settings_layout.txt").get("X")
}

fn close(a: f64, b: f64, tol: f64) -> bool {
	(a - b).abs() <= tol
}

// params ------------------------------------------------------------------------------------------

#[test]
fn params_corner_weights_exact_at_corners_bilinear_inside_sum_to_one() {
	let all = [true, true, true, true];
	assert!(corner_weights(0.0, 0.0, &all)[0] > 0.999);
	for x in corner_weights(0.5, 0.5, &all) {
		assert!(close(x, 0.25, 1e-3));
	}
	let two = corner_weights(0.25, 0.9, &[true, true, false, false]);
	assert!(close(two[0], 0.75, 0.01));
	assert!(close(two[1], 0.25, 0.01));
	let diag = corner_weights(1.0, 0.0, &[true, false, false, true]);
	assert!(close(diag[0], 0.5, 1e-6));
	assert!(close(diag[3], 0.5, 1e-6));
	let mut r = Random::new(5);
	for _ in 0..200 {
		let ws = corner_weights(r.next_double(), r.next_double(), &[true, r.next_bool(), true, r.next_bool()]);
		assert!(close(ws.iter().sum::<f64>(), 1.0, 1e-9));
	}
}

#[test]
fn params_morph_interpolates_continuous_values_and_snaps_integer_and_on_off_ones() {
	let params = P();
	let mut corners = vec![
		Some(corner(&[("gain", 0.0), ("steps", 0.0), ("sync", 0.0)])),
		Some(corner(&[("gain", 4.0), ("steps", 7.0), ("sync", 1.0)])),
		None,
		None,
	];
	let out = morph_values(&params, &corners, &[0.4, 0.6, 0.0, 0.0], Target::Voice);
	let by: BTreeMap<String, f64> = out.into_iter().map(|(p, v)| (p.name, v)).collect();
	assert_eq!(by["gain"], to_float32(2.4));
	assert_eq!(by["steps"], 4.0);
	assert_eq!(by["sync"], 1.0);
	corners[1] = Some(corner(&[("gain", 4.0)]));
	assert_eq!(
		morph_values(&params, &corners, &[0.4, 0.6, 0.0, 0.0], Target::Voice).into_iter().map(|o| o.0.name).collect::<Vec<_>>(),
		vec!["gain"]
	);
}

#[test]
fn params_mutate_stays_in_range_and_skips_locked_parameters() {
	let mut r = Random::new(1);
	let locked: HashSet<String> = ["steps".to_string()].into();
	for _ in 0..200 {
		for (p, v) in mutate_values(&P(), 0.5, &mut r, &locked) {
			assert!(v >= p.min && v <= p.max);
			assert_ne!(p.name, "steps");
		}
	}
}

#[test]
fn params_history_coalesces_a_gesture_and_undoes_redoes_it() {
	let mut h = History::default();
	h.begin("Change gain", Some("k"));
	h.record(Target::Voice, "gain", 1.0, 1.5);
	h.record(Target::Voice, "gain", 1.5, 2.0);
	h.begin("Change gain", Some("k"));
	h.record(Target::Voice, "gain", 2.0, 2.5);
	h.commit();
	assert!(h.can_undo());
	assert_eq!(h.undo().unwrap().changes, vec![(Target::Voice, "gain".to_string(), 1.0)]);
	assert!(h.undo().is_none(), "one entry");
	assert_eq!(h.redo().unwrap().changes, vec![(Target::Voice, "gain".to_string(), 2.5)]);
	h.begin("noop", None);
	h.record(Target::Voice, "gain", 3.0, 3.0);
	h.commit();
	assert_eq!(h.undo().unwrap().label, "Change gain", "no entry for a change that changed nothing");
}

#[test]
fn params_presets_round_trip_through_json_and_export_to_c() {
	let mut state = BTreeMap::new();
	state.insert(Target::Voice, P());
	state.insert(Target::Fx, vec![Param::new(0, "rv_mix", "reverb", 0.0, 1.0, to_float32(0.22), Kind::Continuous)]);
	let pr = make_preset("Velvet pad #2", "va:pad", &state, None);
	let back = parse_preset_file(&collection_json(std::slice::from_ref(&pr)));
	assert!(back.errors.is_empty());
	assert_eq!(
		back.presets[0].params.iter().map(PresetParam::to_json).collect::<Vec<_>>(),
		pr.params.iter().map(PresetParam::to_json).collect::<Vec<_>>()
	);
	assert_eq!(parse_preset_file(r#"{"name":"x"}"#).errors.len(), 1);
	assert!(parse_preset_file("nope").presets.is_empty());
	let c = preset_to_c(&pr);
	assert!(c.contains("static const float preset_velvet_pad_2_va[3] = {"));
	assert!(regex::Regex::new(r"\t1\.0f, +//  0 gain").unwrap().is_match(&c));
	assert!(regex::Regex::new(r"\t0\.22f, +//  0 rv_mix").unwrap().is_match(&c));
	assert_eq!(c_float(to_float32(0.1)), "0.1f");
	assert_eq!(c_float(46.0), "46.0f");
	assert_eq!(c_float(1e-7), "1e-7f");
	assert_eq!(c_ident("9 lives!"), "p_9_lives");
	assert_eq!(format_value(0.0, 80.0, Kind::Continuous, 46.0), "46.0");
	assert_eq!(format_value(-1.0, 1.0, Kind::Continuous, -0.0001), "0.00");
}

// touch -------------------------------------------------------------------------------------------

#[test]
fn touch_key_numbers_the_per_key_list_is_in_the_key_layout_s_key_number_order_named_as_it_names_them() {
	let kl = fixture_key_layout();
	assert_eq!(kl.keys.len(), 61);
	assert_eq!(kl.keys.iter().map(|k| k.id).collect::<BTreeSet<_>>(), kl.key_ids.iter().copied().collect::<BTreeSet<_>>());
	assert_eq!(kl.key_number_of(kl.keys[27].id), Some(27));
	assert_eq!(parse_param_line(&format!("27 {} keys 3dcccccd 41200000 3f800000 0", kl.keys[27].name)).unwrap().name, kl.keys[27].name);
	assert_eq!(parse_params_header("params 3 keys 61"), Some(ParamsHeader { target: Target::Keys, name: "keys".into(), count: 61 }));
	assert_eq!(parse_params_header("params 2 touch 5"), Some(ParamsHeader { target: Target::Touch, name: "touch".into(), count: 5 }));
	assert_eq!(parse_param_line("27 F#2 keys 3dcccccd 41200000 3f800000 0").unwrap().name, "F#2");
}

#[test]
fn touch_suggest_even_out_measured_keys_toward_their_median_clamp_leave_the_rest() {
	assert_eq!(median([3.0, 1.0, 2.0]), Some(2.0));
	assert_eq!(median([4.0, 1.0, 3.0, 2.0]), Some(2.5));
	let measured = [
		Measured::new(0, 0.40, 1.0),
		Measured::new(1, 0.50, 1.0),
		Measured::new(2, 0.25, 1.2),
		Measured::new(3, 0.80, 1.0),
		Measured::new(4, 0.10, 0.9),
		Measured::new(5, 0.01, 1.0),
		Measured::new(6, 1.8, 1.0),
	];
	let r = suggest_factors(&measured);
	assert_eq!(r.used, 5);
	assert_eq!(r.skipped.iter().map(|m| m.n).collect::<Vec<_>>(), vec![5, 6]);
	assert_eq!(r.median, Some(0.4));
	let by: BTreeMap<i32, &FactorChange> = r.changes.iter().map(|c| (c.key.n, c)).collect();
	assert!(!by.contains_key(&0), "the median key does not change");
	assert_eq!(by[&1].to, 0.8);
	assert_eq!(by[&2].to, 1.6);
	assert!(by[&2].clamped);
	assert_eq!(by[&3].to, 0.6);
	assert_eq!(by[&4].to, 1.6);
	assert!(r.changes.iter().all(|c| c.to >= 0.6 && c.to <= 1.6));
	assert!(r.changes.iter().all(|c| [0, 1, 2, 3, 4].contains(&c.key.n)));
	assert_eq!(suggest_factors(&measured[..2]).median, None);
	assert!(suggest_factors(&[Measured::new(0, 0.4, 1.0), Measured::new(1, 0.401, 1.0), Measured::new(2, 0.399, 1.0)]).changes.is_empty());
}

/// A pressure at full scale or more reaches the app as the firmware clamps it (src/app/wire.hpp:
/// at most 8191): 1.0.
#[test]
fn touch_peaks_of_each_press_and_full_scale_pressure() {
	let kl = fixture_key_layout();
	let (a, b) = (kl.key_ids[25], kl.key_ids[30]);
	let mut live = LiveState::new(Some(kl));
	let f = |live: &mut LiveState, id: i32, p: i32, t: f64| live.apply(Src::Dis, id, &[p, 0, 0, 0], 4, t);
	let presses: Rc<RefCell<Vec<i32>>> = Rc::default();
	let p2 = presses.clone();
	live.press_listeners.push(Box::new(move |id, _| p2.borrow_mut().push(id)));
	f(&mut live, a, 2000, 1.0);
	f(&mut live, a, 4000, 2.0);
	f(&mut live, a, 3000, 3.0);
	f(&mut live, a, 0, 4.0);
	assert_eq!(*presses.borrow(), vec![a]);
	assert!(close(live.last_peak[a as usize] as f64, 4000.0 / 8191.0, 1e-6));
	assert_eq!(live.last_peak_t[a as usize], 4.0);
	f(&mut live, b, 6000, 10.0);
	f(&mut live, b, 8191, 11.0);
	assert_eq!(live.down[b as usize], 1);
	assert_eq!(live.pres[b as usize], 1.0);
	f(&mut live, b, 0, 12.0);
	assert_eq!(live.last_peak[b as usize], 1.0);
}

#[test]
fn touch_pressure_trace_keeps_the_last_two_seconds_in_order() {
	let mut tr = PressureTrace::new(2000.0, 8);
	let mut t = 0;
	while t <= 3000 {
		tr.push(t as f64, t as f64 / 1000.0);
		t += 250;
	}
	assert_eq!(
		tr.points(3000.0).iter().map(|p| p.0).collect::<Vec<_>>(),
		vec![1250.0, 1500.0, 1750.0, 2000.0, 2250.0, 2500.0, 2750.0, 3000.0]
	);
	assert_eq!(tr.max(3000.0), 3.0);
	assert_eq!(tr.points(4900.0).iter().map(|p| p.0).collect::<Vec<_>>(), vec![3000.0]);
	tr.reset();
	assert!(tr.points(3000.0).is_empty());
}

// settings layout (StcX) and state (StcY, Stcy): what the board reports -----------------------------

#[test]
fn settings_layout_and_state_the_stcx_reply_parses_kinds_groups_engines_led_colours_what_k_takes() {
	let x = stcx();
	let kl = fixture_key_layout();
	let l = parse_settings_layout(&x).unwrap();
	assert_eq!(x[0], "X keys 43");
	assert_eq!(l.keys.len(), 43);
	for id in l.keys.keys() {
		assert!(kl.key_ids.contains(id), "key {id} is a key on the board");
	}
	assert_eq!(l.get(0).unwrap().group, SettingsGroup::MidiMode);
	assert!(l.get(0).unwrap().switchable);
	assert_eq!(l.get(6).unwrap().kind, KeyKind::Dial);
	assert!(!l.get(6).unwrap().switchable);
	assert_eq!(l.get(24).unwrap().engine.as_deref(), Some("bowed"));
	assert_eq!(l.get(24).unwrap().led, Some([0x40, 0, 0]));
	assert!(l.get(36).unwrap().title.starts_with("Tuning 1: "));
	// what a tuning and a preset key load, as the board says (not from their titles)
	assert_eq!((l.get(36).unwrap().tuning(), l.get(34).unwrap().tuning()), (Some(1), Some(0)));
	assert_eq!(l.get(30).unwrap().number, Some(7)); // settings preset 7
	assert_eq!((l.get(30).unwrap().tuning(), l.get(24).unwrap().number), (None, None));
	assert!(l.get(67).unwrap().danger);
	assert!(!l.get(67).unwrap().switchable);
	let engines: BTreeSet<String> = l.voice_keys().into_iter().map(|v| v.1).collect();
	for e in ["strisy", "va", "modal", "bowed", "wind", "ep", "brass", "accordion"] {
		assert!(engines.contains(e), "{e}");
	}
	assert_eq!(led_color(&l.get(20).unwrap().led.unwrap()), 0xff5000);
}

#[test]
fn settings_layout_and_state_a_reply_cut_short_is_no_layout_the_firmware_must_answer_all_of_it() {
	assert!(parse_settings_layout(&stcx()[..5]).is_none());
	assert!(parse_settings_layout::<&str>(&[]).is_none());
}

/// `X keys <n>` counts the key lines that follow: a line lost or garbled on the way is not a whole
/// layout.
#[test]
fn settings_layout_and_state_a_key_line_lost_or_garbled_is_no_layout() {
	let x = stcx();
	let mut lost = x.clone();
	lost.remove(3);
	assert!(parse_settings_layout(&lost).is_none(), "a key line lost");
	let mut garbled = x.clone();
	garbled[3] = "X 7 dial".into();
	assert!(parse_settings_layout(&garbled).is_none(), "a key line garbled");
	assert!(parse_settings_layout(&x).is_some());
}

#[test]
fn settings_layout_and_state_stcy_and_stcy_lines() {
	let b = parse_board_state(
		"Y 17 voice=1 midi=midimono midikey=4 ch=2 voices=10 bend=48 tuning=2 fine=-31.77 transpose=1.161 spell=-5 pres=1.000 velo=1.000 tilt=1.000 bendsens=0.500 thres=0.000 vol=90 sustain=0.188 rate=1 alt=1 porta=0 flip=0 led=00AA00 updown=0120",
	)
	.unwrap();
	assert_eq!(b.counter, 17);
	assert_eq!(b.voice(), Some(1));
	assert_eq!(b.midi(), Some("midimono"));
	assert_eq!(b.midi_key(), Some(4));
	assert_eq!(b.tuning(), Some(2));
	assert!(close(b.fine_cents().unwrap(), -31.77, 1e-9));
	assert!(close(b.transpose().unwrap(), 1.161, 1e-9));
	assert_eq!(b.spell(), Some(-5));
	assert!(b.settings_held());
	assert_eq!(b.led(), Some(0x00AA00));
	assert_eq!(b.updown(), vec![0, 1, 2, 0]);
	assert_eq!(parse_change_count("y 42"), Some(42));
	assert_eq!(parse_change_count("Y 42 voice=1"), None);
	assert!(parse_board_state("y 4").is_none());
}

#[test]
fn settings_layout_and_state_stch_the_hero_knobs_as_the_firmware_replies() {
	let va = parse_heroes("H 1 cut_base res cut_env drive saw2_detune sub release vibrato | rvmix dlmix").unwrap();
	assert_eq!(va.voice, 1);
	assert_eq!(va.params, vec!["cut_base", "res", "cut_env", "drive", "saw2_detune", "sub", "release", "vibrato"]);
	assert_eq!(va.fx, vec!["rvmix", "dlmix"]);
	assert_eq!(parse_heroes("H 2 cut_base cut_env release saw2_detune drift res sub vibrato | rvmix dlmix").unwrap().params[4], "drift");
	let strisy = parse_heroes("H 0 | rvmix dlmix\r").unwrap();
	assert!(strisy.params.is_empty());
	assert_eq!(strisy.fx, vec!["rvmix", "dlmix"]);
	assert!(parse_heroes("H 0 |").unwrap().fx.is_empty());
	assert!(parse_heroes("H 1 cut_base res").is_none(), "no bar: not a reply");
	assert!(parse_heroes("Y 1 voice=1").is_none());
}
