//! Sound on Virtual (the firmware's own code): the screenshots (the morph pad open, at the design's
//! size and the minimum), and the knobs as a user turns them: a drag, the wheel, the keys, a double
//! click, Alt+click; undo and redo; Mutate; the morph pad's corners.
mod ui;

use gpui::Modifiers;
use striso_live::controller::AppTab;
use striso_proto::protocol::Target;
use striso_proto::protocol::{Kind, Param};

/// the board's value of parameter `index` of target `t` (Stcp), read now
fn on_board(s: &mut ui::Shot, t: Target, index: u8) -> f64 {
	let c = s.ctl.client().expect("a board plays");
	let l = s.rt.block_on(async move { c.get_params(t).await.ok() }).expect("the board lists its parameters");
	l.params[index as usize].value
}

fn first_continuous(s: &ui::Shot, t: Target) -> Param {
	s.ctl.params(t).into_iter().find(|p| p.kind == Kind::Continuous && p.max > p.min).expect("a continuous parameter")
}

#[test]
fn sound_screenshots() {
	let Some(lib) = ui::need_virtual("sound_screenshots") else { return };
	for (w, h, name) in [(1600.0, 1000.0, "sound"), (1000.0, 700.0, "sound_narrow")] {
		let mut s = ui::open(Some(&lib), w, h);
		s.play_virtual(&lib);
		s.play_voice("va:classic");
		s.ctl.save_current("Warm classic");
		s.ctl.set_tab(AppTab::Sound);
		s.ctl.set_morph_open(true);
		s.pump(400);
		assert!(s.has("btn-undo") && s.has("btn-mutate") && s.has("btn-save-sound"), "the top row");
		assert!(s.has("morph-capture-0") && s.has("morph-pad"), "the morph tool, open");
		let p = first_continuous(&s, Target::Voice);
		assert!(s.has(&format!("knob-0-{}", p.index)), "the voice's knobs");
		let img = s.image();
		ui::sane(name, &img);
		assert!(ui::count(&img, striso_live::theme::ACCENT, 8) > 200, "{name}: the knobs' arcs");
		ui::check(name, &img, 0.01);
	}
}

#[test]
fn a_knob_turned_by_drag_wheel_keys_reset_and_lock() {
	let Some(lib) = ui::need_virtual("knobs") else { return };
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	s.play_virtual(&lib);
	s.play_voice("va:classic");
	s.ctl.set_tab(AppTab::Sound);
	s.pump(300);
	let p = first_continuous(&s, Target::Voice);
	let id = format!("knob-0-{}", p.index);
	let before = p.value;
	// a drag up: the value grows (200 px for the whole range), the board has it at the release
	let (x, y) = s.centre(&id);
	s.down(x, y, 1);
	for k in 1..=6 {
		s.drag(x, y - 10.0 * k as f32);
	}
	s.up(x, y - 60.0, 1);
	s.pump(300);
	let after = s.ctl.find_param(Target::Voice, &p.name).expect("the parameter").value;
	assert!(after > before || before >= p.max, "the drag turned it up: {before} -> {after}");
	assert!((on_board(&mut s, Target::Voice, p.index) - after).abs() < 1e-3, "the board has the dragged value");
	// undo and redo from the buttons
	s.click_on("btn-undo");
	let name = p.name.clone();
	s.until("undo", 5.0, move |c| c.find_param(Target::Voice, &name).is_some_and(|q| q.value == before));
	assert!((on_board(&mut s, Target::Voice, p.index) - before).abs() < 1e-3, "the board has it back");
	s.click_on("btn-redo");
	let name = p.name.clone();
	s.until("redo", 5.0, move |c| c.find_param(Target::Voice, &name).is_some_and(|q| q.value == after));
	// the wheel: a step of a hundredth of the range, down
	let (x, y) = s.centre(&id);
	s.wheel(x, y, -1.0);
	s.pump(900);
	let wheeled = s.ctl.find_param(Target::Voice, &p.name).expect("the parameter").value;
	assert!(wheeled < after, "the wheel turned it down: {after} -> {wheeled}");
	// the keys (a click gives it the focus): Home, then Delete back to the board's value
	s.click(x, y);
	assert_eq!(s.focused().as_deref(), Some(id.as_str()), "a press focuses the knob");
	let v0 = s.ctl.find_param(Target::Voice, &p.name).expect("the parameter").value;
	s.key("up");
	s.pump(100);
	let v1 = s.ctl.find_param(Target::Voice, &p.name).expect("the parameter").value;
	assert!(v1 > v0 || v0 >= p.max, "Up: a step up ({v0} -> {v1})");
	s.key("pageup");
	s.pump(100);
	let v2 = s.ctl.find_param(Target::Voice, &p.name).expect("the parameter").value;
	assert!(v2 > v1 || v1 >= p.max, "Page Up: ten steps up ({v1} -> {v2})");
	s.key("home");
	s.pump(100);
	assert_eq!(s.ctl.find_param(Target::Voice, &p.name).expect("the parameter").value, p.min, "Home: the minimum");
	s.key("delete");
	s.pump(100);
	let p2 = s.ctl.find_param(Target::Voice, &p.name).expect("the parameter");
	assert_eq!(p2.value, p2.load_value, "Delete: the value read from the board");
	// a double click resets too
	s.key("end");
	s.pump(100);
	let (x, y) = s.centre(&id);
	s.down(x, y, 2);
	s.up(x, y, 2);
	s.pump(200);
	let p3 = s.ctl.find_param(Target::Voice, &p.name).expect("the parameter");
	assert_eq!(p3.value, p3.load_value, "a double click: the value read from the board");
	// Alt+click locks against Mutate
	s.down_with(x, y, Modifiers { alt: true, ..Modifiers::default() });
	s.up(x, y, 1);
	s.pump(50);
	assert!(s.ctl.is_locked(Target::Voice, &p.name), "Alt+click locks");
	s.click_on("btn-mutate");
	s.pump(300);
	assert_eq!(
		s.ctl.find_param(Target::Voice, &p.name).expect("the parameter").value,
		p3.value,
		"a locked knob keeps its value through Mutate"
	);
	assert!(s.ctl.edited(), "Mutate changed the others");
}

#[test]
fn the_morph_pad_captures_corners_and_blends() {
	let Some(lib) = ui::need_virtual("morph") else { return };
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	s.play_virtual(&lib);
	s.play_voice("va:classic");
	s.ctl.set_tab(AppTab::Sound);
	s.pump(200);
	s.click_on("morph-toggle");
	assert!(s.ctl.st().morph_open, "the bar opens the tool");
	s.click_on("morph-capture-0");
	let p = first_continuous(&s, Target::Voice);
	s.ctl.set_value(Target::Voice, &p.name, p.max, true, true);
	s.pump(100);
	s.click_on("morph-capture-3");
	let voice = s.ctl.st().voice_name.clone();
	assert!(s.ctl.morph().ready(&voice), "two corners: ready");
	// a drag on the pad to the top-left corner: the sound of corner A
	let b = s.bounds("morph-pad").expect("the pad");
	let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
	let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
	s.down(x0 + w * 0.5, y0 + h * 0.5, 1);
	s.drag(x0 + w * 0.1, y0 + h * 0.1);
	s.up(x0 + w * 0.1, y0 + h * 0.1, 1);
	s.pump(400);
	let v = s.ctl.find_param(Target::Voice, &p.name).expect("the parameter").value;
	assert!((v - p.value).abs() < (p.max - p.value).abs() / 2.0 + 1e-9, "near corner A's value: {v} (A {}, D {})", p.value, p.max);
}
