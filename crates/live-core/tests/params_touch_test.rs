//! Parameters (morph, mutate, undo, presets to JSON and C) and the key equalizer math, on the key
//! layout the firmware reports (striso-proto's fixtures).
#[path = "../../striso-proto/tests/support/mod.rs"]
mod support;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::rc::Rc;

use live_core::live_state::*;
use live_core::params::*;
use live_core::touch::*;
use striso_proto::protocol::*;
use support::fixture_key_layout;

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
fn my_sounds_are_awva_presets_and_round_trip() {
	let mut state = BTreeMap::new();
	state.insert(Target::Voice, P());
	state.insert(Target::Fx, vec![Param::new(0, "rv_mix", "reverb", 0.0, 1.0, to_float32(0.22), Kind::Continuous)]);
	let pr = make_preset("Velvet pad #2", "va:pad", &state).unwrap();
	let text = pr.to_file();
	let v: serde_json::Value = serde_json::from_str(&text).unwrap();
	assert_eq!(v["format"], "awva-preset/1");
	assert_eq!(v["engine"]["id"], "va");
	assert_eq!(v["title"], "Velvet pad #2");
	assert_eq!(v["fx"]["rv_mix"].to_string(), "0.22", "a float32 written with the fewest digits");
	let back = parse_preset_file(&text).unwrap();
	assert_eq!(back.name, pr.name);
	assert_eq!(back.voice, "va:pad");
	let f32s = |l: &[PresetParam]| l.iter().map(|p| (p.name.clone(), p.value as f32)).collect::<Vec<_>>();
	assert_eq!(f32s(&back.params), f32s(&pr.params));
	assert_eq!(f32s(&back.fx), f32s(&pr.fx));
	assert_eq!(preset_file_name(&pr), "Velvet pad #2.json");
	// a board's preset file reads as one (no fx, the engine's voice), and what it holds beside the
	// sound (awva's description, tags, heroes; the engine's version and params_hash) is written back
	let board = parse_preset_file(
		r#"{"format":"awva-preset/1","engine":{"id":"va","version":"v2","params_hash":"0123abcd"},"title":"Lead","description":"bright","tags":["lead"],"heroes":["gain"],"params":{"gain":0.5}}"#,
	)
	.unwrap();
	assert_eq!(board.voice, "va");
	assert!(board.fx.is_empty());
	let out = board.to_json();
	assert_eq!(
		(out["description"].as_str(), out["engine"]["params_hash"].as_str(), out["engine"]["version"].as_str()),
		(Some("bright"), Some("0123abcd"), Some("v2"))
	);
	assert_eq!((out["tags"][0].as_str(), out["heroes"][0].as_str()), (Some("lead"), Some("gain")));
	// refused with the reason: not a preset, a list of them (awva reads one a file), over awva's limits
	assert_eq!(parse_preset_file(r#"{"name":"x"}"#).err().unwrap(), "not an awva-preset/1 preset");
	assert_eq!(parse_preset_file(r#"{"format":"awva-preset/1","engine":{"id":"va"},"title":"t"}"#).err().unwrap(), "t: no params");
	assert!(parse_preset_file("nope").is_err());
	assert!(parse_preset_file(&format!("[{text}]")).is_err());
	let long = "x".repeat(PRESET_MAX_TITLE + 1);
	assert!(make_preset(&long, "va:pad", &state).unwrap_err().contains("title"));
	assert!(make_preset(&"x".repeat(PRESET_MAX_TITLE), "va:pad", &state).is_ok());
	assert_eq!(make_preset("t", ":pad", &state).unwrap_err(), "no engine");
	let mut many = state.clone();
	many.insert(
		Target::Voice,
		(0..=PRESET_MAX_PARAMS as u8).map(|i| Param::new(i, &format!("p{i}"), "g", 0.0, 1.0, 0.5, Kind::Continuous)).collect(),
	);
	assert!(make_preset("t", "va:pad", &many).unwrap_err().contains("more than"));
	let mut long_name = state.clone();
	long_name.insert(Target::Voice, vec![Param::new(0, &"n".repeat(PRESET_MAX_NAME + 1), "g", 0.0, 1.0, 0.5, Kind::Continuous)]);
	assert!(make_preset("t", "va:pad", &long_name).is_err());
	let over = format!(r#"{{"format":"awva-preset/1","engine":{{"id":"va"}},"title":"{long}","params":{{"gain":0.5}}}}"#);
	assert!(parse_preset_file(&over).is_err(), "a file over awva's limits is refused on import");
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

#[test]
fn settings_overlay_a_led_colour_at_full_brightness() {
	assert_eq!(live_core::settings_overlay::led_color(&[0x40, 0x14, 0x00]), 0xff5000);
}
