//! Setup on Virtual (the firmware's own code): the screenshots in each mode (sensitivity, the key
//! equalizer with a key selected, the settings keys with key 24 clicked; at the design's size and
//! the minimum; the output menu open), and as a user works it: the touch sliders, the key
//! equalizer (keys pressed unevenly, Suggest, Apply), Save to Virtual (confirmed, restarted, read
//! back), MIDI out switched with its keys, the dials, the audio section's buffer, the engine slots
//! (test/widget_test.dart's Setup parts, audio_test.dart, midi_out_test.dart, engines_test.dart,
//! shot_test.dart's setup, equalizer and settings).
mod ui;

use striso_live::controller::{AppTab, SetupMode};

fn setup(lib: &std::path::Path, w: f32, h: f32) -> ui::Shot {
	let mut s = ui::open(Some(&lib.to_path_buf()), w, h);
	s.play_virtual(lib);
	s.ctl.set_tab(AppTab::Setup);
	s.pump(400);
	s
}

#[test]
fn setup_screenshots() {
	let Some(lib) = ui::need_virtual("setup_screenshots") else { return };
	for (w, h, suffix) in [(1600.0, 1000.0, ""), (1000.0, 700.0, "_narrow")] {
		let mut s = setup(&lib, w, h);
		assert!(s.has("setup-mode-sensitivity") && s.has("btn-save-board"), "the mode control and Save");
		assert!(s.has("touch-pressure"), "the touch sliders");
		let img = s.image();
		ui::sane("setup", &img);
		ui::check(&format!("setup{suffix}"), &img, 0.01);
		s.ctl.set_setup_mode(SetupMode::Equalizer);
		s.ctl.eq_select(27);
		s.pump(300);
		assert!(s.has("eq-suggest") && s.has("eq-factor"), "the key equalizer");
		let img = s.image();
		ui::check(&format!("setup_equalizer{suffix}"), &img, 0.01);
		s.ctl.set_setup_mode(SetupMode::Settings);
		s.ctl.settings_click(24);
		s.pump(300);
		let img = s.image();
		ui::check(&format!("setup_settings{suffix}"), &img, 0.01);
	}
	// the output menu, open
	let mut s = setup(&lib, 1600.0, 1000.0);
	s.click_on("audio-output");
	assert!(s.read(|s| s.menu.as_deref() == Some("audio-output")), "the output menu opens");
	let img = s.image();
	ui::check("setup_output_menu", &img, 0.01);
}

#[test]
fn touch_sliders_and_the_key_equalizer() {
	let Some(lib) = ui::need_virtual("touch_and_equalizer") else { return };
	let mut s = setup(&lib, 1600.0, 1000.0);
	// a drag on the pressure slider: the board takes the value
	let b = s.bounds("touch-pressure").expect("the pressure slider");
	let (x0, y) = (f32::from(b.origin.x), f32::from(b.origin.y + b.size.height / 2.0));
	let w = f32::from(b.size.width);
	s.down(x0 + w * 0.5, y, 1);
	s.drag(x0 + w * 0.8, y);
	s.up(x0 + w * 0.8, y, 1);
	s.pump(400);
	let p = s.ctl.find_param(2, "pressure").expect("pressure");
	assert!(p.value > 1.0, "the slider turned pressure up: {}", p.value);
	assert!(s.ctl.can_undo(), "one undo entry");
	// the key equalizer, its toggle and four keys pressed unevenly on the instrument
	s.click_on("setup-mode-equalizer");
	assert_eq!(s.ctl.setup_mode(), SetupMode::Equalizer);
	let board = s.ctl.play_board().expect("Virtual plays by hand");
	for (id, force) in [(25, 0.22), (27, 0.3), (29, 0.38), (31, 0.3)] {
		board.press(id, force, 0.0, 0.0, 0.0);
		s.pump(150);
		board.release(id, 0.0);
		s.pump(150);
	}
	s.until("four keys measured", 5.0, |c| c.measured_keys().len() >= 4);
	assert_eq!(s.ctl.st().eq_selected, 31, "follows the last pressed key");
	s.click_on("eq-suggest");
	assert_eq!(s.dialog().as_deref(), Some("Suggested key factors"), "the keys were pressed unevenly, so Suggest has changes");
	s.dialog_action(1);
	s.pump(300);
	assert!(s.dialog().is_none());
	let layout = s.ctl.key_layout().expect("the key layout");
	let c = s.ctl.client().expect("a board");
	let on_board = s.rt.block_on(async move { c.get_params(3).await }).expect("the key factors").params;
	let n = |id: i32| layout.key_number_of(id).expect("a key") as usize;
	for id in [25, 27, 29, 31] {
		assert!((on_board[n(id)].value - s.ctl.key_param(id).expect("a factor").value).abs() < 1e-6, "key {id}");
	}
	assert!(on_board[n(25)].value > on_board[n(29)].value, "the softer key gets more");
	// the factor's buttons
	let before = s.ctl.key_param(31).expect("a factor").value;
	s.click_on("eq-plus");
	s.until("× 2% on key 31", 5.0, move |c| c.key_param(31).is_some_and(|p| p.value > before));
}

#[test]
fn save_to_virtual_confirmed_and_its_status() {
	let Some(lib) = ui::need_virtual("save") else { return };
	let mut s = setup(&lib, 1600.0, 1000.0);
	s.ctl.on_edit(2, "pressure", 1.5, "begin", Some("Touch pressure"), None);
	s.ctl.on_edit(2, "pressure", 1.5, "end", None, None);
	s.pump(200);
	s.click_on("btn-save-board");
	assert_eq!(s.dialog().as_deref(), Some("Save touch settings to the Striso?"));
	s.dialog_action(1);
	assert!(s.dialog().is_none(), "the dialog closed");
	assert!(s.ctl.st().saving || !s.ctl.st().save_status.text.is_empty(), "the save started");
	assert!(!s.has("btn-save-board") || s.bounds("btn-save-board").is_some(), "Save stays on the screen (disabled while saving)");
	s.until("the save's end", 40.0, |c| !c.st().saving && !c.st().save_status.cls.is_empty());
	let st = s.ctl.st().save_status.clone();
	assert!(st.text.starts_with("Saved and read back"), "the save's status: [{}] {}", st.cls, st.text);
}

#[test]
fn midi_out_switched_with_its_keys_and_the_dials() {
	let Some(lib) = ui::need_virtual("midi_out") else { return };
	let mut s = setup(&lib, 1600.0, 1000.0);
	s.until("the dials", 3.0, |c| c.st().dials.is_some());
	let names: Vec<String> = s.ctl.st().dials.clone().unwrap_or_default().iter().map(|d| d.name.clone()).collect();
	assert_eq!(names, ["ch", "voices", "bend", "vol", "sustain", "rate", "fine"], "as the board lists them");
	s.pump(200);
	assert!(s.has("midi-mode-0") && s.has("midi-mode-2"), "the MIDI modes as the board's settings keys");
	assert!(s.has("dial-rate"), "the dials as sliders");
	// Poly: the board's settings key 2, pressed over USB; what the board then reports
	s.click_on("midi-mode-2");
	s.until("poly", 3.0, |c| c.st().board_state.as_ref().and_then(|b| b.midi().map(str::to_string)).as_deref() == Some("poly"));
	// the key's toast (what Poly is) lies over the last dials, the rate's among them: read, let go
	s.until("the key's toast", 5.0, |c| c.toasts().iter().any(|t| t.text.starts_with("Normal MIDI mode")));
	for t in s.ctl.toasts() {
		s.ctl.dismiss_toast(t.id);
	}
	s.pump(20);
	// a drag on the rate's slider to its end: the value at the release goes to the board
	let b = s.bounds("dial-rate").expect("the rate's slider");
	let (x0, y) = (f32::from(b.origin.x), f32::from(b.origin.y + b.size.height / 2.0));
	let w = f32::from(b.size.width);
	s.down(x0 + 12.0, y, 1);
	s.drag(x0 + w + 200.0, y);
	s.up(x0 + w + 200.0, y, 1);
	s.until("the rate at its maximum", 5.0, |c| c.st().board_state.as_ref().and_then(|b| b.rate()) == Some(15));
}

#[test]
fn audio_buffer_and_the_engine_slots_in_virtual() {
	let Some(lib) = ui::need_virtual("audio") else { return };
	let mut s = setup(&lib, 1600.0, 1000.0);
	assert!(!s.has("audio-through"), "Virtual has no Through PC: its output alone");
	assert!(s.has("audio-output") && !s.has("audio-record"), "the output; no Record in Virtual");
	s.click_on("audio-buffer-128");
	s.pump(300);
	assert_eq!(s.ctl.audio.prefs().period, 128);
	s.click_on("audio-buffer-0");
	s.pump(300);
	assert!(s.ctl.audio.prefs().is_auto());
	assert!(s.has("slots-add"), "Add an engine…");
	s.until("the slots", 5.0, |c| c.st().module_slots.is_some());
	s.pump(200);
	assert!(s.ctl.st().module_slots.as_ref().is_some_and(|v| !v.is_empty()), "the firmware's slots");
}

/// USB whose Striso is a virtual board (test/support/virtual.dart's VirtualUsb).
struct VirtualUsb {
	board: striso_virtual::VirtualBoard,
	rt: striso_proto::rt::Rt,
}

impl striso_live::session::session::UsbBackend for VirtualUsb {
	fn probe(&self) -> futures::future::LocalBoxFuture<'static, Result<striso_live::session::session::Probe, String>> {
		let present = self.board.attached();
		Box::pin(async move { Ok(striso_live::session::session::Probe { present, at: "virtual".into() }) })
	}

	fn transport(&self) -> std::rc::Rc<dyn striso_proto::Transport> {
		std::rc::Rc::new(striso_virtual::VirtualBoardTransport::new(self.board.clone(), self.rt.clone()))
	}

	fn dispose(&self) -> futures::future::LocalBoxFuture<'static, ()> {
		Box::pin(async {})
	}
}

#[test]
fn through_pc_and_record_with_the_striso() {
	let Some(lib) = ui::need_virtual("through_pc") else { return };
	use std::rc::Rc;
	let board = striso_virtual::VirtualBoard::new(striso_virtual::BoardOptions {
		lib_path: Some(lib.to_string_lossy().into_owned()),
		..Default::default()
	})
	.expect("a virtual board");
	board.start_realtime(0);
	let rt = striso_proto::rt::RealRuntime::new();
	let audio = Rc::new(striso_audio::FakeAudioBackend::new(None, None));
	let docs = std::env::temp_dir().join(format!("striso-live-rec-{}", std::process::id()));
	std::fs::create_dir_all(&docs).expect("a temp folder");
	audio.s().documents = Some(docs.to_string_lossy().into_owned());
	let options = striso_live::controller::AppOptions { no_usb: false, ..Default::default() };
	let mut deps = striso_live::controller::AppDeps::new(rt.rt(), options, Rc::new(striso_live::store::Store::memory()));
	deps.audio_backend = Some(audio.clone());
	deps.usb = Some(Rc::new(VirtualUsb { board: board.clone(), rt: rt.rt() }));
	let ctl = striso_live::controller::AppController::new(deps);
	let mut s = ui::open_on(rt, ctl, audio.clone(), 1600.0, 1000.0);
	s.until("the Striso plays", 15.0, |c| c.dot() == striso_live::controller::Dot::On && !c.st().lists_loading);
	s.ctl.set_tab(AppTab::Setup);
	s.pump(400);
	assert!(s.has("audio-through"), "the Through PC toggle (its sentence is a tooltip)");
	assert!(audio.s().enumerations > 0, "the pickers ask for the devices");
	s.click_on("audio-through");
	for _ in 0..10 {
		audio.run(1920, 0.3);
		s.pump(60);
	}
	assert!(s.ctl.audio.playing(), "Through PC plays: {}", s.ctl.audio.message());
	// a manual buffer, then Auto again
	s.click_on("audio-buffer-128");
	s.pump(200);
	assert_eq!(audio.last().period, 128);
	s.click_on("audio-buffer-0");
	s.pump(200);
	assert!(s.ctl.audio.prefs().is_auto());
	// (Auto reopened the devices: Through PC plays again before Record, once the fake devices run)
	for _ in 0..100 {
		if s.ctl.audio.playing() {
			break;
		}
		audio.run(1920, 0.3);
		s.pump(50);
	}
	assert!(s.ctl.audio.playing(), "Through PC plays again: {}", s.ctl.audio.message());
	// the Striso's own counters (StcU, every 2 s while Through PC plays: the first reply is the
	// baseline) change the audio section's lines when they come: they have come
	s.until("the Striso's own counters", 10.0, |c| c.audio.core().board.as_ref().is_some_and(|b| b.ring_min.is_some()));
	// a recording of 1:02
	s.click_on("audio-record");
	s.until("recording", 5.0, |c| c.audio.recording());
	s.pump(200); // (the screenshot's moment, as its golden's)
	let path = audio.s().record_paths.last().cloned().expect("a file");
	assert!(path.contains("Striso Live Recordings"), "{path}");
	audio.run(48000 * 62, 0.3);
	s.pump(300);
	assert!(s.has("audio-record"), "Stop");
	// the pointer off Record: its tooltip would show after the hover delay (time on the GPUI clock)
	s.hover(60.0, 980.0);
	s.pump(20);
	let img = s.image();
	ui::sane("setup_recording", &img);
	ui::check("setup_recording", &img, 0.01);
	s.click_on("audio-record");
	s.until("stopped", 5.0, |c| !c.audio.recording());
	assert!(s.has("audio-reveal"), "Show in folder");
	drop(s);
	board.dispose();
	let _ = std::fs::remove_dir_all(docs);
}
