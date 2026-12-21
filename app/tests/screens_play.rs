//! Play and the board on Virtual (the firmware's own code: $STRISO_VIRTUAL_LIB; each test skips
//! without it): the screenshots (Play, stage; the pitch labels in the board's tunings, the colour
//! modes; the presets' list and report) against their goldens, and Play as clicks and keys on the
//! screen: presets, tunings, voice keys.
mod ui;

use std::sync::Mutex;

use gpui::{AppContext, Bounds, Pixels, point, px};
use live_core::harmony::{ChordRole, barry_harris_text, chord_role, scale_formula};
use striso_live::controller::{AppController, KeyColour, Names};
use striso_live::ui::accidentals::{qt_label_fit, qt_label_layout};
use striso_live::ui::board_view::key_center;
use striso_live::ui::paint::Painter;
use striso_live::ui::scale_picker::scale_search;
use striso_live::ui::voice_keys::keys_to_offer;
use striso_proto::protocol::Target;

/// one Virtual at a time (the board's library is process-wide)
static ONE: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
	ONE.lock().unwrap_or_else(|e| e.into_inner())
}

fn press(s: &ui::Shot, ids: &[i32], pres: f64, x: f64, y: f64, strike: f64) {
	let b = s.ctl.play_board().expect("a board to play");
	for &id in ids {
		b.press(id, pres, x, y, strike);
	}
}

fn release(s: &ui::Shot, ids: &[i32]) {
	let b = s.ctl.play_board().expect("a board to play");
	for &id in ids {
		b.release(id, 0.3);
	}
}

/// where an element marked `id` (Screen::mark) was drawn last frame
fn bounds(s: &mut ui::Shot, id: &str) -> Option<Bounds<Pixels>> {
	s.update(|sc| sc.layout.borrow_mut().clear());
	s.read(|sc| sc.layout.borrow().get(id).copied())
}

fn center(b: Bounds<Pixels>) -> (f32, f32) {
	(f32::from(b.origin.x + b.size.width / 2.0), f32::from(b.origin.y + b.size.height / 2.0))
}

fn click_on(s: &mut ui::Shot, id: &str) {
	let b = bounds(s, id).unwrap_or_else(|| panic!("{id} is not on the screen"));
	let (x, y) = center(b);
	s.click(x, y);
}

/// a right click at (x, y)
fn right_click(s: &mut ui::Shot, x: f32, y: f32) {
	use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
	let position = point(px(x), px(y));
	s.hover(x, y);
	s.input(PlatformInput::MouseDown(MouseDownEvent {
		button: MouseButton::Right,
		position,
		modifiers: Modifiers::default(),
		click_count: 1,
		first_mouse: false,
	}));
	s.input(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Right, position, modifiers: Modifiers::default(), click_count: 1 }));
	s.pump(20);
}

/// typed into the focused field, a character at a time
fn type_text(s: &mut ui::Shot, t: &str) {
	for ch in t.chars() {
		let k = if ch == ' ' { "space".to_string() } else { ch.to_string() };
		let ks = gpui::Keystroke { modifiers: gpui::Modifiers::default(), key: k, key_char: Some(ch.to_string()) };
		s.cx.update_window(s.window, |_, window, cx| {
			window.dispatch_keystroke(ks, cx);
		})
		.expect("a key");
	}
	s.pump(30);
}

/// key `id`'s centre on the board as drawn
fn key_at(s: &mut ui::Shot, id: i32) -> (f32, f32) {
	let b = s.read(|sc| sc.play.board.borrow().bounds).expect("the board was drawn");
	let layout = s.ctl.key_layout().expect("a key layout");
	key_center(&layout, b, id).expect("the key is on the board")
}

fn played(s: &mut ui::Shot, lib: &std::path::Path) {
	s.ctl.set_key(Some(0), Some("major"));
	s.play_virtual(lib);
}

/// shot_test's Play: C major, "Warm classic" saved, a few keys played, a chord held (1600 x 1000);
/// the paint time of a frame of the board with keys held
#[test]
fn play_with_a_chord_held() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("play_with_a_chord_held") else { return };
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	played(&mut s, &lib);
	s.ctl.save_current("Warm classic");
	for id in [21, 23, 27, 29] {
		press(&s, &[id], 0.4, 0.0, 0.0, 0.0);
		s.pump(90);
		release(&s, &[id]);
		s.pump(90);
	}
	let chord = [25, 29, 32];
	press(&s, &chord, 0.6, 0.3, -0.2, 0.5);
	s.pump(800);
	assert!(s.read(|sc| sc.play.animating), "keys held: the frame loop runs at 60 Hz");
	let img = s.image();
	ui::check("play", &img, 0.02);
	ui::sane("play", &img);
	// the board's paint, keys held: the best of 20 frames
	let mut best = u128::MAX;
	for _ in 0..20 {
		s.draw();
		best = best.min(s.read(|sc| sc.play.board.borrow().paint_us));
	}
	eprintln!("the board's paint with a chord held: {best} µs (best of 20)");
	assert!(best < 8000, "the board's paint takes {best} µs: too slow for 60 Hz");
	release(&s, &chord);
	// the keys fade (110 ms), the strikes' rings go (450 ms): then nothing moves (waited for: the
	// release reaches the app through the board's stream)
	let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
	while s.read(|sc| sc.play.animating) && std::time::Instant::now() < end {
		s.pump(50);
	}
	assert!(!s.read(|sc| sc.play.animating), "nothing moves: the frame loop sleeps");
}

/// 1000 x 700, the minimum: the narrow left column and the knob strip under the board
#[test]
fn play_at_the_minimum_size() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("play_at_the_minimum_size") else { return };
	let mut s = ui::open(Some(&lib), 1000.0, 700.0);
	played(&mut s, &lib);
	press(&s, &[25, 29, 32], 0.6, 0.0, 0.0, 0.0);
	s.pump(700);
	let img = s.image();
	ui::check("play_1000x700", &img, 0.02);
	ui::sane("play_1000x700", &img);
	release(&s, &[25, 29, 32]);
}

/// stage mode: the board big, the chord over the bottom (Barry Harris: dashed rims)
#[test]
fn stage_mode() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("stage_mode") else { return };
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	played(&mut s, &lib);
	s.ctl.set_key(Some(0), Some("bh6dim"));
	press(&s, &[25, 29, 32], 0.7, 0.0, 0.0, 0.3);
	s.ctl.set_stage(true);
	s.pump(700);
	let img = s.image();
	ui::check("stage", &img, 0.02);
	ui::sane("stage", &img);
	release(&s, &[25, 29, 32]);
	s.ctl.set_stage(false);
	s.pump(100);
}

/// qt_shot_test: pitch labels in 31-TET, cents, just intonation, A = 432 Hz; the colour modes (the
/// legend follows the mode, chord tones while a chord is held); tuning_widget_test's legend checks
#[test]
fn quarter_tones_and_colours() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("quarter_tones_and_colours") else { return };
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	played(&mut s, &lib);
	s.until("the tuning and the dials read", 10.0, |c| c.st().tuning.is_some() && c.st().dials.is_some());
	let tuning = |s: &mut ui::Shot, n: i32| {
		s.ctl.load_tuning(n);
		s.until("the tuning", 10.0, |c| c.st().tuning.as_ref().is_some_and(|t| t.index == n));
	};
	let fine = |s: &mut ui::Shot, cents: f64| {
		let d = s.ctl.st().dials.clone().expect("dials").into_iter().find(|d| d.name == "fine").expect("the fine dial");
		let c = s.ctl.client().expect("a client");
		s.rt.block_on(async move { c.set_dial(d.id, cents).await.ok() });
		s.until("the fine tune", 10.0, move |c| c.st().tuning.as_ref().is_some_and(|t| (t.offset_cents() - cents).abs() < 0.01));
	};
	let chord = [25, 29, 32];
	s.ctl.set_names(Names::Pitch);
	tuning(&mut s, 1);
	press(&s, &chord, 0.6, 0.3, -0.2, 0.5);
	s.pump(800);
	ui::check("pitch_31tet", &s.image(), 0.02);
	s.ctl.set_names(Names::Cents);
	s.pump(320);
	ui::check("cents_31tet", &s.image(), 0.02);
	s.ctl.set_names(Names::Pitch);
	tuning(&mut s, 8);
	s.pump(320);
	ui::check("pitch_just", &s.image(), 0.02);
	tuning(&mut s, 0);
	fine(&mut s, -31.25);
	s.pump(320);
	ui::check("pitch_432", &s.image(), 0.02);
	release(&s, &chord);
	fine(&mut s, 0.0);
	// colouring: no legend while the colour is off; then degrees, functions, chord tones
	s.ctl.set_names(Names::Degrees);
	s.pump(100);
	assert!(bounds(&mut s, "colour-legend").is_none());
	s.ctl.set_colour(KeyColour::Degree);
	s.pump(320);
	assert!(bounds(&mut s, "colour-legend").is_some());
	ui::check("colour_degree", &s.image(), 0.02);
	s.ctl.set_key(Some(9), Some("harmonic"));
	s.ctl.set_names(Names::Letters);
	s.ctl.set_colour(KeyColour::Function);
	s.pump(320);
	ui::check("colour_function", &s.image(), 0.02);
	s.ctl.set_key(Some(0), Some("major"));
	s.ctl.set_colour(KeyColour::Chord);
	// G7: G3 B3 D4 F4
	let g7 = [41, 45, 25, 22];
	press(&s, &g7, 0.55, 0.0, 0.0, 0.4);
	s.until("G7 named", 5.0, |c| c.harmony().shown.as_ref().is_some_and(|h| h.name == "G7"));
	s.pump(320);
	let h = s.ctl.harmony().shown.clone().expect("G7");
	assert_eq!(chord_role(&h, 11), Some(ChordRole::Third)); // B
	assert_eq!(chord_role(&h, 5), Some(ChordRole::Seventh)); // F
	ui::check("colour_chord", &s.image(), 0.02);
	release(&s, &g7);
	s.pump(400);
}

/// tuning_widget_test: pitch labels: letter, accidental and octave never overlap, at every key and
/// size, in every tuning of the board; on the board the run fits the key disc (the digit goes first)
#[test]
fn pitch_labels_never_overlap() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("pitch_labels_never_overlap") else { return };
	let mut s = ui::open(Some(&lib), 1200.0, 800.0);
	played(&mut s, &lib);
	s.until("the tuning read", 10.0, |c| c.st().tuning.is_some());
	let tunings = s.ctl.board_tunings();
	assert!(!tunings.is_empty());
	let ids = s.ctl.key_layout().expect("a layout").key_ids.clone();
	for (n, name) in tunings {
		s.ctl.load_tuning(n);
		s.until("the tuning", 10.0, |c| c.st().tuning.as_ref().is_some_and(|t| t.index == n));
		let labels: Vec<_> = ids.iter().filter_map(|&id| s.ctl.qt_label(id).map(|l| (id, l))).collect();
		s.cx.update_window(s.window, |_, window, cx| {
			let mut p = Painter { window, cx };
			for size in [11.0f32, 16.0, 24.0, 31.0] {
				let small = (size * 0.55).round();
				for (id, l) in &labels {
					let run = qt_label_layout(&mut p, l, size, Some(small));
					let why = format!("tuning {n} ({name}) key {id} {} qt {:.2} at {size} px", l.letter, l.qt);
					if run.glyph.w > 0.0 {
						assert!(run.letter.right() <= run.glyph.l + 1e-4, "{why}");
						assert!(run.glyph.right() + 0.1 * size <= run.digit.l + 1e-4, "{why}");
					} else {
						assert!(run.letter.right() <= run.digit.l + 1e-4, "{why}");
					}
					assert!(run.width() <= 3.3 * size, "{why}");
					let disc = 2.0 * size / 0.72 - 3.0;
					let fit = qt_label_fit(&mut p, l, size, Some(small), Some(disc));
					assert!(fit.width() <= disc || fit.digit.w == 0.0, "{why}");
				}
			}
		})
		.expect("the window");
	}
}

/// widget_test: the engine row and the presets; switching voice from a tile reads the new
/// parameters; the hover readout names the key under the pointer
#[test]
fn engines_and_voices_by_click() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("engines_and_voices_by_click") else { return };
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	s.play_virtual(&lib);
	let engines: std::collections::BTreeSet<String> = s.ctl.st().voices.iter().map(|v| v.engine.clone()).collect();
	for e in &engines {
		assert!(bounds(&mut s, &format!("engine-{e}")).is_some(), "the engine row has {e}");
	}
	click_on(&mut s, "engine-modal");
	s.until("a modal voice", 10.0, |c| c.st().voice_name.starts_with("modal:"));
	let glass = s.ctl.st().voices.iter().find(|v| v.name == "modal:wine glass").map(|v| v.index).expect("modal:wine glass");
	s.pump(200);
	click_on(&mut s, &format!("preset-{glass}"));
	s.until("wine glass plays with its parameters", 10.0, |c| {
		c.st().voice_name == "modal:wine glass" && !c.params(Target::Voice).is_empty()
	});
	assert_eq!(s.ctl.sound_title(), "wine glass");
	s.pump(100);
	let (x, y) = key_at(&mut s, 30);
	s.hover(x, y);
	s.pump(150);
	let text = s.read(|sc| sc.hover_readout_text());
	assert!(text.contains("key 30"), "{text}");
}

/// a key played by hand on the board (Virtual): pressed under the pointer, released with it
#[test]
fn the_board_plays_by_hand() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("the_board_plays_by_hand") else { return };
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	s.play_virtual(&lib);
	s.pump(100);
	let (x, y) = key_at(&mut s, 30);
	s.down(x, y, 1);
	s.until("the key sounds", 5.0, |c| c.live().pres.get(30).is_some_and(|p| *p > 0.0));
	s.pump(300);
	assert!(s.read(|sc| sc.play.board.borrow().pointer.is_some()));
	s.up(x, y, 1);
	s.until("the key lets go", 5.0, |c| c.live().pres.get(30).is_some_and(|p| *p == 0.0));
}

/// widget_test: the scale picker: grouped, searched, a formula; Barry Harris shows its two chords
#[test]
fn the_scale_picker() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("the_scale_picker") else { return };
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	s.play_virtual(&lib);
	click_on(&mut s, "key-scale");
	assert!(s.read(|sc| sc.menu.as_ref().is_some_and(|m| m == "key-scale")), "the menu is open");
	assert!(bounds(&mut s, "scale-major").is_some(), "the groups are listed");
	type_text(&mut s, "phrygian dom");
	let found = scale_search("phrygian dom");
	assert!(found.contains(&"phrygdom"), "{found:?}");
	assert_eq!(scale_formula("phrygdom"), "1 ♭2 3 4 5 ♭6 ♭7");
	assert!(bounds(&mut s, "scale-major").is_none(), "the search leaves the matches only");
	click_on(&mut s, "scale-phrygdom");
	assert_eq!(s.ctl.st().key_scale, "phrygdom");
	assert!(s.read(|sc| sc.menu.is_none()));
	s.ctl.set_key(Some(0), Some("bh6dim"));
	s.pump(200);
	assert!(bounds(&mut s, "bh-text").is_some());
	let key = s.ctl.st().current_key.clone();
	assert!(barry_harris_text(key.as_ref()).is_some_and(|t| t.contains("C6 (C E G A) + B°7")));
}

/// voice_keys_ui_test: an engine's Put on key: free keys first; in place of another engine, with
/// Undo
#[test]
fn put_an_engine_on_a_key() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("put_an_engine_on_a_key") else { return };
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	s.play_virtual(&lib);
	s.until("the voice keys read", 10.0, |c| !c.st().voice_keys.slots.is_empty());
	let (bowed, wind) = {
		let st = s.ctl.st();
		(st.voice_keys.keys_of("bowed")[0], st.voice_keys.keys_of("wind")[0])
	};
	let b = bounds(&mut s, "engine-bowed").expect("the bowed engine");
	let (x, y) = center(b);
	right_click(&mut s, x, y);
	assert!(s.read(|sc| sc.play.put_on_key.is_some()), "the menu opened");
	let order: Vec<i32> = keys_to_offer(&s.ctl.st().voice_keys).iter().map(|k| k.key).collect();
	let free: Vec<i32> = s.ctl.st().voice_keys.slots.iter().filter(|k| k.empty()).map(|k| k.key).collect();
	assert!(!free.is_empty());
	let mut first = order[..free.len()].to_vec();
	first.sort();
	let mut fs = free.clone();
	fs.sort();
	assert_eq!(first, fs, "the free keys first");
	// the menu's rows: its heading, then a row of 28 px per key in that order
	let i = order.iter().position(|k| *k == wind).expect("wind's key offered");
	let row_y = y + 4.0 + 26.0 + 28.0 * i as f32 + 14.0;
	s.click(x + 60.0, row_y);
	s.until("bowed on the wind's key", 10.0, move |c| {
		c.st().voice_keys.get(wind).and_then(|k| k.engine.clone()).as_deref() == Some("bowed")
	});
	let mut both = s.ctl.st().voice_keys.keys_of("bowed");
	both.sort();
	let mut want = vec![bowed, wind];
	want.sort();
	assert_eq!(both, want);
	let c = s.ctl.clone();
	s.rt.block_on(async move { c.undo_voice_key().await });
	s.until("the wind back", 10.0, move |c| c.st().voice_keys.get(wind).and_then(|k| k.engine.clone()).as_deref() == Some("wind"));
}

/// presets_shot_test and presets_ui_test: the board's presets in the Play column: Save as (the
/// dialog's fields), the list, Install, Load by click with the board's report, Share, Delete
#[test]
fn presets_on_the_striso() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("presets_on_the_striso") else { return };
	let dir = std::env::temp_dir().join(format!("presets-ui-{}", std::process::id()));
	std::fs::create_dir_all(&dir).expect("a folder");
	let mut s = ui::open(Some(&lib), 1600.0, 1000.0);
	s.play_virtual(&lib);
	s.play_voice("va:classic");
	s.until("the board's presets", 10.0, |c| c.st().board_presets.is_some());
	assert_eq!(
		s.ctl.st().board_presets.as_ref().map(|l| l.presets.len()),
		Some(s.ctl.st().voices.len()),
		"the factory presets are the voice entries"
	);
	// Save as…: the dialog with its two fields, Save
	click_on(&mut s, "preset-save-as");
	assert!(s.read(|sc| sc.dialog.as_ref().is_some_and(|d| d.id == "preset-save-as")));
	let screen = s.screen.clone();
	s.cx.update_window(s.window, |_, window, cx| {
		screen.update(cx, |sc, cx| {
			let t = sc.text_field("preset-title", "", "", |t| t, cx);
			t.update(cx, |f, cx| f.set_text("Warm classic", cx));
			let d = sc.text_field("preset-description", "", "", |t| t, cx);
			d.update(cx, |f, cx| f.set_text("Slow attack, dark, a little detuned.", cx));
			let save = sc.dialog.as_ref().expect("the dialog").actions[1].2.clone().expect("Save");
			save(sc, window, cx);
		})
	})
	.expect("the window");
	s.until("the preset saved", 10.0, |c| c.st().board_presets.as_ref().is_some_and(|l| l.user().count() == 1));
	let mine = s.ctl.st().board_presets.as_ref().expect("presets").user().next().cloned().expect("one");
	assert_eq!((mine.title.as_str(), mine.description.as_deref()), ("Warm classic", Some("Slow attack, dark, a little detuned.")));
	assert!(s.read(|sc| sc.dialog.is_none()));
	assert!(AppController::preset_fields_problem("Café", "").is_some_and(|p| p.contains("ASCII")));
	assert!(AppController::preset_fields_problem(&"x".repeat(64), "").is_some_and(|p| p.contains("63")));
	// Install: a preset from an older engine
	let old = dir.join("old.preset.json");
	std::fs::write(
		&old,
		r#"{"format":"awva-preset/1","engine":{"id":"va","version":"v2.2.4-200","params_hash":"00000000"},"title":"Older lead","params":{"gain":99,"old_knob":1}}"#,
	)
	.expect("written");
	let (c, o2) = (s.ctl.clone(), old.clone());
	let inst = s.rt.block_on(async move { c.install_preset_file(&o2).await }).expect("installed");
	s.pump(3200); // (the toast goes)
	assert!(bounds(&mut s, &format!("board-preset-{}", mine.id)).is_some(), "listed under ON THE STRISO");
	assert!(bounds(&mut s, &format!("board-preset-{}", inst.id)).is_some());
	ui::check("presets_list", &s.image(), 0.02);
	// Load by click: the report of what the board clamped and skipped
	click_on(&mut s, &format!("board-preset-{}", inst.id));
	let iid = inst.id;
	s.until("the older preset plays", 10.0, move |c| c.open_preset().is_some_and(|p| p.id == iid));
	assert_eq!(s.ctl.sound_title(), "Older lead");
	assert!(s.ctl.st().banner.as_ref().is_some_and(|b| b.text.contains("clamped") && b.text.contains("old_knob")));
	s.pump(320);
	ui::check("presets_report", &s.image(), 0.02);
	// Share: the board's text
	let shared = dir.join("warm.preset.json");
	let (c, m2, sh) = (s.ctl.clone(), mine.clone(), shared.clone());
	assert!(s.rt.block_on(async move { c.share_preset(&m2, &sh).await }));
	let text = std::fs::read_to_string(&shared).expect("shared");
	assert!(text.contains("Warm classic") && text.contains("awva-preset/1"));
	// Delete
	let (c, m3) = (s.ctl.clone(), mine.clone());
	assert!(s.rt.block_on(async move { c.delete_board_preset(&m3).await }));
	s.pump(200);
	assert!(bounds(&mut s, &format!("board-preset-{}", mine.id)).is_none());
	let _ = std::fs::remove_dir_all(&dir);
}

#[allow(dead_code)]
fn needs_app_context<T: AppContext>(_: &T) {}

/// A board whose engine slots are empty (Virtual on empty slots): strisy alone in the engine row;
/// the voice keys default to the installed engines, so strisy's key alone, the free keys offered
/// first.
#[test]
fn strisy_alone_the_other_keys_free() {
	let _g = lock();
	let Some(lib) = ui::need_virtual("strisy_alone_the_other_keys_free") else { return };
	let (rt, ctl, audio) = ui::controller(Some(&lib));
	ctl.virtual_rt.factory.set(false);
	let mut s = ui::open_on(rt, ctl, audio, 1600.0, 1000.0);
	s.play_virtual(&lib);
	s.until("the voice keys read", 10.0, |c| !c.st().voice_keys.slots.is_empty());
	assert!(bounds(&mut s, "engine-strisy").is_some(), "strisy's button");
	for e in ["va", "modal", "bowed", "wind", "ep"] {
		assert!(bounds(&mut s, &format!("engine-{e}")).is_none(), "no {e}: it isn't installed");
	}
	let vk = s.ctl.st().voice_keys.clone();
	let order: Vec<(bool, bool)> = keys_to_offer(&vk).iter().map(|k| (k.engine.is_none(), k.plays())).collect();
	let free = order.iter().take_while(|(none, _)| *none).count();
	assert!(free > 0 && order[free..] == [(false, true)], "the free keys, then strisy's: {order:?}");
	assert_eq!(vk.keys_of("strisy"), vec![18], "strisy on its default key");
	s.pump(200);
	let img = s.image();
	ui::sane("strisy-alone", &img);
	let out = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/screens").join(ui::os());
	std::fs::create_dir_all(&out).expect("the screens folder");
	img.save(out.join("strisy-alone.png")).expect("a screenshot written");
}
