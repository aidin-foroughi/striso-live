//! striso_proto's client against the virtual board's settings dials (StcT, doc/dials_console.md):
//! the list, a dial set and answered and in StcY after, a dial of fixed values to its nearest, one
//! clamped to its range, and the refusals. The reply formats: striso-proto's tests/dials.rs.
mod support;

use support::{boot, run};

#[test]
fn the_dials_on_the_virtual_board_the_list_set_and_answered_stcy_after_refusals() {
	let _g = support::serial();
	need_library!();
	run(|rt| async move {
		let s = boot(&rt, None).await;
		let c = &s.c;
		let l = c.list_dials().await.expect("the dials");
		assert!(!l.is_empty());
		assert_eq!(l.iter().map(|d| d.id).collect::<Vec<_>>(), (0..l.len() as i32).collect::<Vec<_>>());
		// the volume: its StcY field follows
		let vol = l.iter().find(|d| d.name == "vol").expect("the volume dial");
		assert_eq!(c.set_dial(vol.id, vol.max).await.ok(), Some(vol.max));
		assert_eq!(c.get_state().await.expect("the state").volume().map(|v| v as f64), Some(vol.max));
		// a dial of fixed values takes the nearest
		let fixed = l.iter().find(|d| d.values.as_ref().is_some_and(|v| v.len() >= 3)).expect("a dial of fixed values");
		let v = fixed.values.as_ref().unwrap();
		let near = v[1] + (v[2] - v[1]) * 0.25;
		assert_eq!(c.set_dial(fixed.id, near).await.ok(), Some(v[1]), "the nearest of {}'s values", fixed.name);
		// a range dial past its end: its max
		let ranged = l.iter().find(|d| d.values.is_none() && d.id != vol.id).expect("a range dial");
		assert_eq!(c.set_dial(ranged.id, ranged.max + 50.0).await.ok(), Some(ranged.max));
		// refused: no such dial, no number
		assert_eq!(c.set_dial(l.len() as i32, 1.0).await.ok(), None, "no such dial");
		assert_eq!(c.set_dial(vol.id, f64::NAN).await.ok(), None);
	});
}
