//! The shell: the header (the window's bar), the problem strip, the build chooser, toasts, the
//! console, the shortcut overlay, dialogs, the keys; at the design's size (1600 x 1000) and the
//! 1000 x 700 minimum. (The Flutter flows_test, title_bar_test and the shell's part of sizes_test:
//! a control is found by the place it was last drawn, as Flutter's keys.)
mod ui;

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Bounds, Pixels};
use striso_live::controller::{AppTab, Dot};
use striso_live::session::SessionState;
use striso_live::theme;

const W: f32 = 1600.0;
const H: f32 = 1000.0;

/// the controls drawn in the last frame, by id (each frame records them again)
fn redraw(s: &mut ui::Shot) {
	s.update(|s| s.layout.borrow_mut().clear());
	s.draw();
}

fn at(s: &mut ui::Shot, id: &str) -> Option<Bounds<Pixels>> {
	s.read(|s| s.layout.borrow().get(id).copied())
}

fn has(s: &mut ui::Shot, id: &str) -> bool {
	at(s, id).is_some()
}

fn rect(s: &mut ui::Shot, id: &str) -> (f32, f32, f32, f32) {
	let b = at(s, id).unwrap_or_else(|| panic!("{id} is not on the screen"));
	(f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.origin.x + b.size.width), f32::from(b.origin.y + b.size.height))
}

/// a click in the middle of a control
fn tap(s: &mut ui::Shot, id: &str) {
	let (l, t, r, b) = rect(s, id);
	s.click((l + r) / 2.0, (t + b) / 2.0);
	s.pump(40);
	redraw(s);
}

/// The window's buttons in the corner, as tall as the bar; the header's controls clear of them and
/// of the centred tabs (title_bar_test).
fn the_bar_is_laid_out(s: &mut ui::Shot, w: f32) {
	redraw(s);
	let close = rect(s, "win-close");
	assert_eq!((close.2, close.1, close.3), (w, 0.0, theme::HEADER), "close in the corner, as tall as the bar");
	let min = rect(s, "win-minimize");
	assert_eq!(min.0, w - 3.0 * 46.0, "three 46 px buttons");
	assert!(rect(s, "mode-virtual").2 < rect(s, "tab-play").0, "the instrument control clear of the tabs");
	assert!(rect(s, "status").2 <= w - 3.0 * 46.0, "the status clear of the window's buttons");
	assert!(rect(s, "tab-setup").2 < rect(s, "status").0, "the tabs clear of the status");
}

/// macOS: the OS's traffic lights at the bar's left, the app's controls after their room (the
/// lights end at 76 on macOS 26 and later: 16 in, 14 wide, 23 apart), at the design's size and
/// the minimum; nothing drawn where they are.
#[test]
fn the_macos_bar_leaves_the_traffic_lights_room() {
	use striso_live::ui::Chrome;
	for (w, h, name) in [(W, H, "shell_start_macos_bar"), (1000.0, 700.0, "shell_start_macos_bar_min")] {
		let mut s = ui::open_chrome(w, h, Chrome { draws_controls: false, traffic_lights: true, window_bar: true });
		s.pump(100);
		redraw(&mut s);
		assert!(!has(&mut s, "win-close"), "{name}: no drawn window buttons");
		let room = striso_live::ui::header::LIGHTS_ROOM;
		assert!(rect(&mut s, "mode-striso").0 >= room, "{name}: the first control after the lights' room");
		assert!(rect(&mut s, "mode-virtual").2 < rect(&mut s, "tab-play").0, "{name}: the instrument control clear of the tabs");
		let img = s.image();
		ui::sane(name, &img);
		for x in 0..room as u32 - 4 {
			for y in 4..theme::HEADER as u32 - 4 {
				assert!(ui::near(img.get_pixel(x, y), theme::BG0, 3), "{name}: the traffic lights' room is drawn on at ({x}, {y})");
			}
		}
		ui::check(name, &img, 0.002);
	}
}

#[test]
fn the_shell_without_a_board() {
	let mut s = ui::open(None, W, H);
	s.pump(100);
	redraw(&mut s);
	// nothing plays: the header has no button, the segments act
	assert_eq!(s.ctl.status(), "Not connected");
	assert!(!has(&mut s, "btn-connect"));
	the_bar_is_laid_out(&mut s, W);
	let img = s.image();
	ui::sane("start", &img);
	ui::check("shell_start", &img, 0.002);

	// the close button turns red under the pointer
	let (l, t, r, b) = rect(&mut s, "win-close");
	s.hover((l + r) / 2.0, (t + b) / 2.0);
	let img = s.image();
	assert!(ui::near(img.get_pixel(l as u32 + 4, t as u32 + 4), theme::ERROR, 6), "close is red under the pointer");
	s.hover(W / 2.0, H / 2.0);

	// the tabs: a click, and Ctrl+1..3
	tap(&mut s, "tab-sound");
	assert_eq!(s.ctl.st().tab, AppTab::Sound);
	s.key("ctrl-3");
	assert_eq!(s.ctl.st().tab, AppTab::Setup);
	s.key("ctrl-1");
	assert_eq!(s.ctl.st().tab, AppTab::Play);

	// the Striso segment without USB: a problem in the strip, with its fix; the status says it
	tap(&mut s, "mode-striso");
	s.pump(200);
	redraw(&mut s);
	assert!(matches!(s.ctl.state(), SessionState::Failed { .. }), "{:?}", s.ctl.state());
	assert_eq!(s.ctl.problem().map(|p| p.title), Some("USB is off in this run".to_string()));
	assert_eq!(s.ctl.status(), "USB is off in this run");
	assert!(s.ctl.st().banner.is_none(), "no prose banner for a session failure");
	assert!(has(&mut s, "problem-fix-playVirtual"), "the fix in the strip");
	let img = s.image();
	ui::check("shell_problem", &img, 0.002);

	// the fix opens the build chooser (no builds here); Esc leaves things as they were
	tap(&mut s, "problem-fix-playVirtual");
	assert!(has(&mut s, "build-install") && has(&mut s, "build-folder"), "the chooser");
	// (with $STRISO_VIRTUAL_LIB the chooser lists that build: the golden is the one without it)
	if ui::virtual_lib().is_none() {
		let img = s.image();
		ui::check("shell_chooser_empty", &img, 0.002);
	}
	s.key("escape");
	redraw(&mut s);
	assert!(!has(&mut s, "build-install"));
	assert!(matches!(s.ctl.state(), SessionState::Failed { .. }), "nothing started");
	// the header's Virtual opens the same chooser; a click outside closes it
	tap(&mut s, "mode-virtual");
	assert!(has(&mut s, "build-install"));
	s.click(W / 2.0, H - 100.0);
	redraw(&mut s);
	assert!(!has(&mut s, "build-install"));

	// the console: ` opens it, Esc closes it; a toast, and a click dismisses it
	s.ctl.toast("Copied to the clipboard", "");
	s.key("`");
	assert!(s.ctl.st().console_open);
	redraw(&mut s);
	assert!(has(&mut s, "console-toggle"));
	let img = s.image();
	ui::check("shell_console", &img, 0.01); // (the log lines' times change from run to run)
	let id = s.ctl.toasts()[0].id;
	tap(&mut s, &format!("toast-{id}"));
	assert!(s.ctl.toasts().is_empty(), "a click dismissed the toast");
	s.key("escape");
	assert!(!s.ctl.st().console_open);

	// the shortcut overlay: ? opens it, a click anywhere closes it
	s.key("shift-/");
	assert!(s.ctl.st().shortcuts_open);
	let img = s.image();
	ui::check("shell_shortcuts", &img, 0.002);
	s.click(20.0, H - 20.0);
	assert!(!s.ctl.st().shortcuts_open);

	// stage: F and Esc
	s.key("f");
	assert!(s.ctl.st().stage);
	s.key("escape");
	assert!(!s.ctl.st().stage);

	// a dialog: a name, its field focused with the name selected; the keys type into it (M does
	// not mutate); Esc leaves; Enter gives the name
	let got = Rc::new(RefCell::new(None::<String>));
	let g = got.clone();
	s.update(|sc| {
		sc.ask_name(
			"name",
			"Save the sound as",
			"Warm classic",
			"Save",
			Rc::new(move |_, v, _, _| {
				*g.borrow_mut() = Some(v);
			}),
		)
	});
	s.pump(20);
	let img = s.image();
	ui::check("shell_dialog", &img, 0.002);
	s.key("m");
	s.key("x");
	assert!(s.read(|sc| sc.dialog.is_some()), "typing keeps the dialog open");
	s.key("enter");
	assert_eq!(got.borrow().as_deref(), Some("mx"), "the typed name replaced the selected one");
	assert!(s.read(|sc| sc.dialog.is_none()));
	s.update(|sc| sc.ask_name("name", "Save the sound as", "Warm", "Save", Rc::new(|_, _, _, _| panic!("Esc gives no name"))));
	s.pump(20);
	s.key("escape");
	assert!(s.read(|sc| sc.dialog.is_none()), "Esc closed the dialog");

	// Tab walks the header's controls in the order they are drawn
	let mut seen = Vec::new();
	for _ in 0..8 {
		s.key("tab");
		if let Some(f) = s.focused() {
			seen.push(f);
		}
	}
	let pos = |n: &str| seen.iter().position(|f| f == n);
	assert!(pos("mode-striso").is_some() && pos("mode-virtual").is_some() && pos("tab-play").is_some(), "the Tab order: {seen:?}");
	assert!(pos("mode-striso") < pos("mode-virtual") && pos("mode-virtual") < pos("tab-play"), "the Tab order: {seen:?}");
}

#[test]
fn the_shell_at_the_minimum_size() {
	let mut s = ui::open(None, theme::MIN_WIDTH, theme::MIN_HEIGHT);
	s.pump(100);
	the_bar_is_laid_out(&mut s, theme::MIN_WIDTH);
	let img = s.image();
	ui::sane("start_min", &img);
	ui::check("shell_start_min", &img, 0.002);
	tap(&mut s, "mode-striso");
	s.pump(200);
	redraw(&mut s);
	assert!(has(&mut s, "problem-fix-playVirtual"));
	the_bar_is_laid_out(&mut s, theme::MIN_WIDTH);
	let img = s.image();
	ui::check("shell_problem_min", &img, 0.002);
}

#[test]
fn virtual_from_the_chooser_then_stop() {
	let Some(lib) = ui::need_virtual("virtual_from_the_chooser_then_stop") else { return };
	let mut s = ui::open(Some(&lib), W, H);
	s.pump(100);
	// the header's Virtual opens the chooser with the build; choosing plays it
	tap(&mut s, "mode-virtual");
	let build = striso_live::firmware_library::build_of(&lib);
	let row = format!("build-{}", build.name);
	assert!(has(&mut s, &row), "the build in the chooser");
	let img = s.image();
	ui::check("shell_chooser", &img, 0.01);
	tap(&mut s, &row);
	s.until("Virtual plays with its lists read", 20.0, |c| c.dot() == Dot::Virtual && !c.st().lists_loading);
	s.pump(300);
	redraw(&mut s);
	assert!(s.ctl.problem().is_none());
	assert_eq!(s.ctl.connect_label(), "Stop");
	assert!(has(&mut s, "btn-connect"));
	assert!(has(&mut s, "input-picker"), "Virtual's input in the header");
	let title = s.ctl.virtual_rt.build_title().expect("a title");
	let short: String = if title.chars().count() > 30 { title.chars().take(29).collect::<String>() + "…" } else { title.clone() };
	assert_eq!(s.read(|sc| sc.virtual_label(false)), format!("Virtual · {short} ▾"), "the header names the build");
	assert!(!has(&mut s, "build-swap"), "no build played before this one");
	assert!(s.ctl.status_line().starts_with("Virtual"), "{}", s.ctl.status_line());
	the_bar_is_laid_out(&mut s, W);
	let img = s.image();
	ui::check("shell_virtual", &img, 0.02);

	// Stop: nothing plays; the Striso is not touched; nothing runs
	tap(&mut s, "btn-connect");
	s.until("Virtual stopped", 10.0, |c| matches!(c.state(), SessionState::Idle { .. }));
	s.pump(300);
	redraw(&mut s);
	assert_eq!(s.ctl.status(), "Stopped");
	assert_eq!(s.ctl.connect_label(), "");
	assert!(!has(&mut s, "btn-connect"));
	assert!(s.ctl.session.resources.is_empty(), "nothing runs after Stop: {}", s.ctl.session.resources);
}
