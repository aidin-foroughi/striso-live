//! Through PC (DESIGN.md 4.5 components): the header's compact toggle with a level pip and the
//! recording time, and the Audio section of Setup (devices, buffer and latency, gain, the input
//! meter, the status line, Record and Show in folder). The audio itself runs natively
//! (native/striso_audio); these show ThroughPc and call into it.
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Bounds, Context, Div, ElementId, Pixels, SharedString, Window, canvas, div, px};
use striso_audio::{AudioPrefs, DropSide, RtFlags, ThroughPc, ThroughState, Tone};

use super::controls::{BtnKind, MenuItem, micro, pip, tip};
use super::icons::Icon;
use super::paint::Painter;
use super::{Act, Screen, act};
use crate::controller::AppTab;
use crate::theme::{self, c, t, text};

/// Input peak (0..1) to 0..1 on a dB scale from -48 dBFS.
pub fn level_pos(peak: f64) -> f64 {
	if peak <= 0.0 { 0.0 } else { ((20.0 * peak.log10() + 48.0) / 48.0).clamp(0.0, 1.0) }
}

/// m:ss (h:mm:ss from an hour).
pub fn clock_text(seconds: f64) -> String {
	let s = seconds.floor().max(0.0) as i64;
	if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn tone_color(t: Tone) -> u32 {
	match t {
		Tone::Ok => theme::OK,
		Tone::Busy => theme::ACCENT,
		Tone::Problem => theme::ERROR,
		Tone::Quiet => theme::TEXT3,
	}
}

fn ms(v: f64) -> String {
	format!("{v:.1}")
}

fn base(path: &str) -> String {
	path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

/// a row of the section: an 84 px label in text2, then the control
fn row(label: &str, child: impl IntoElement) -> Div {
	div()
		.h(px(theme::ROW + 4.0))
		.flex()
		.items_center()
		.child(text(div(), theme::BODY, theme::TEXT2).w(px(84.0)).flex_none().child(label.to_string()))
		.child(div().flex_1().min_w_0().flex().items_center().child(child))
}

/// a row whose value has a second line under it (micro type): the label stays on the first
fn row_tall(label: &str, child: impl IntoElement) -> Div {
	div()
		.py(px(theme::XS + 2.0))
		.flex()
		.items_start()
		.child(text(div(), theme::BODY, theme::TEXT2).w(px(84.0)).flex_none().child(label.to_string()))
		.child(div().flex_1().min_w_0().child(child))
}

/// a quiet line under a row: indented to the controls, small text3
fn under(s: String) -> Div {
	text(div(), theme::SMALL, theme::TEXT3).pl(px(84.0)).pb(px(theme::XS)).child(s)
}

/// a row with a tooltip
fn tipped(id: &str, el: Div, s: &str) -> AnyElement {
	tip(el.id(ElementId::Name(id.to_string().into())), s.to_string()).into_any_element()
}

impl Screen {
	fn audio(&self) -> ThroughPc {
		self.ctl.audio.clone()
	}

	/// The compact header control: a toggle ("Through PC" when there is room) and a 6 px level pip
	/// (a click on it opens Setup).
	pub fn through_toggle(&mut self, label: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let a = self.audio();
		let enabled = a.available();
		let state = a.state();
		let mut lines = vec!["Through PC: hear the Striso on this computer (its USB audio). Its jack keeps working.".to_string()];
		if state != ThroughState::Off {
			lines.push(a.message());
		}
		if let Some(n) = a.output_note() {
			lines.push(n);
		}
		lines.push("Devices, buffer and gain: Setup › Audio".into());
		let tooltip = if enabled { lines.join("\n") } else { a.message() };
		let toggle = self.toggle(
			"through-toggle",
			a.through(),
			if label { Some("Through PC") } else { None },
			&tooltip,
			enabled.then(|| -> super::BoolAct {
				Rc::new(|s, v, _, cx| {
					s.ctl.audio.set_through(v);
					cx.notify();
				})
			}),
			window,
			cx,
		);
		let pip = div().id("through-pip").cursor_pointer().child(self.level_pip()).on_click(cx.listener(|s: &mut Screen, _, _, cx| {
			s.ctl.set_tab(AppTab::Setup);
			cx.notify();
		}));
		div()
			.flex()
			.flex_none()
			.items_center()
			.gap(px(theme::S))
			.when(!enabled, |el| el.opacity(0.35))
			.child(toggle)
			.child(pip)
			.into_any_element()
	}

	/// 6 px: hollow when off, the input level as brightness while running, accent while looking,
	/// error when the input is gone or will not open.
	pub fn level_pip(&self) -> Div {
		let a = self.audio();
		let s = a.state();
		if matches!(s, ThroughState::Off | ThroughState::Unavailable | ThroughState::NoUsbAudio) {
			return pip(theme::TEXT3, 6.0, true);
		}
		if s == ThroughState::Running && a.output_note().is_none() {
			let v = level_pos(a.level()) as f32;
			return if v > 0.995 {
				pip(theme::ERROR, 6.0, false)
			} else {
				div().size(px(6.0)).flex_none().rounded_full().bg(t(0.2 + 0.8 * v))
			};
		}
		pip(tone_color(a.tone()), 6.0, false)
	}

	/// While recording: a red dot and the time; a click stops.
	pub fn rec_indicator(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let a = self.audio();
		if !a.recording() {
			return div().into_any_element();
		}
		let el = div()
			.id("rec-indicator")
			.ml(px(theme::M))
			.flex()
			.items_center()
			.gap(px(theme::XS + 2.0))
			.cursor_pointer()
			.child(pip(theme::ERROR, 8.0, false))
			.child(text(div(), theme::SMALL, theme::TEXT1).child(clock_text(a.record_seconds())))
			.on_click(cx.listener(|s: &mut Screen, _, _, cx| {
				s.ctl.audio.stop_recording();
				cx.notify();
			}));
		tip(el, format!("Recording the Striso to {}\nClick to stop", a.recording_path().unwrap_or_default())).into_any_element()
	}

	/// Setup › Audio
	pub fn audio_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let a = self.audio();
		let p = a.prefs();
		let enabled = a.available();
		let rec = a.recording();
		// Virtual: the output alone (its source is the virtual Striso); Through PC is the Striso's
		let virt = self.ctl.caps().is_some_and(|c| !c.usb);
		let (inputs, outputs) = {
			let core = a.core();
			(core.inputs.clone(), core.outputs.clone())
		};
		let mut col = div().flex().flex_col();
		let mut head = div().flex().items_center().child(micro("Audio", theme::TEXT3)).child(div().flex_1());
		if !virt {
			let tg = self.toggle(
				"audio-through",
				p.through,
				Some("Through PC"),
				"Hear the Striso on this computer (its USB audio) while it plays. Its jack keeps working.",
				Some(Rc::new(|s, v, _, cx| {
					s.ctl.audio.set_through(v);
					cx.notify();
				})),
				window,
				cx,
			);
			head = head.child(tg);
		}
		col = col.child(head).child(div().h(px(theme::S)));
		if !virt {
			let found = striso_audio::pick_input(&inputs, None).map(|d| d.name.clone());
			let mut items = vec![(String::new(), found.map_or("Automatic (the Striso)".to_string(), |n| format!("Automatic: {n}")))];
			items.extend(inputs.iter().map(|d| (d.name.clone(), d.name.clone())));
			if let Some(i) = &p.input
				&& !inputs.iter().any(|d| &d.name == i)
			{
				items.push((i.clone(), format!("{i} (not connected)")));
			}
			let sel = self.device_select("audio-input", &items, p.input.clone().unwrap_or_default(), true, !rec, window, cx);
			col = col.child(tipped(
				"row-input",
				row("Input", sel),
				if rec { "Stop the recording to change the input" } else { "Automatic finds the Striso by its USB IDs or its name" },
			));
		}
		let def = outputs.iter().find(|d| d.is_default).map(|d| d.name.clone());
		let mut items = vec![(String::new(), def.map_or("Default output".to_string(), |n| format!("Default ({n})")))];
		items.extend(outputs.iter().map(|d| (d.name.clone(), d.name.clone())));
		if let Some(o) = &p.output
			&& !outputs.iter().any(|d| &d.name == o)
		{
			items.push((o.clone(), format!("{o} (not connected)")));
		}
		let sel = self.device_select("audio-output", &items, p.output.clone().unwrap_or_default(), false, true, window, cx);
		col = col.child(tipped(
			"row-output",
			row("Output", sel),
			if virt { "Virtual plays to this output" } else { "Through PC plays to this output" },
		));
		if let Some(h) = a.output_hint() {
			let warn = a.core().output_bluetooth();
			col = col.child(
				div()
					.pl(px(84.0))
					.pb(px(theme::XS))
					.flex()
					.items_start()
					.child(div().pt(px(5.0)).child(pip(if warn { theme::ACCENT } else { theme::TEXT3 }, 6.0, false)))
					.child(div().w(px(theme::S)))
					.child(text(div(), theme::SMALL, if warn { theme::TEXT1 } else { theme::TEXT2 }).flex_1().child(h)),
			);
		}
		// the buffer: Auto or a size
		let mut sizes = vec![AudioPrefs::AUTO];
		sizes.extend(AudioPrefs::PERIODS);
		let tips: Vec<String> = sizes
			.iter()
			.map(|f| {
				if *f == AudioPrefs::AUTO {
					"Recommended. Starts safe, gets quicker while it plays without a dropout, steps back at the first one, and remembers the best for each output".into()
				} else {
					format!("{f} frames per period ({:.1} ms): smaller is quicker, larger survives a busy computer", *f as f64 / 48.0)
				}
			})
			.collect();
		let labels: Vec<String> = sizes.iter().map(|f| if *f == AudioPrefs::AUTO { "Auto".into() } else { f.to_string() }).collect();
		let keys: Vec<String> = sizes.iter().map(|f| f.to_string()).collect();
		let segs: Vec<(&str, &str, &str)> = (0..sizes.len()).map(|i| (keys[i].as_str(), labels[i].as_str(), tips[i].as_str())).collect();
		let seg = self.seg(
			"audio-buffer",
			&segs,
			sizes.iter().position(|f| *f == p.period),
			Rc::new(move |s, i, _, cx| {
				if !s.ctl.audio.recording() {
					s.ctl.audio.set_period(sizes[i]);
				}
				cx.notify();
			}),
			window,
			cx,
		);
		col = col.child(tipped("row-buffer", row("Buffer", seg), if rec { "Stop the recording to change the buffer" } else { "" }));
		if p.is_auto() {
			let st = a.st();
			let dev = if a.playing() && st.playback_buffer > 0 && st.playback_rate > 0 {
				format!(" · the output wakes every {} ms", ms(st.playback_buffer as f64 / st.playback_rate as f64 * 1000.0))
			} else {
				String::new()
			};
			let phase = a.core().auto_buffer.phase();
			col = col.child(under(format!(
				"Recommended · now {} frames{dev}{}",
				a.period(),
				if phase.is_empty() { String::new() } else { format!(" · {phase}") }
			)));
		}
		col = col.child(tipped("row-latency", row_tall("Latency", self.latency_view()), &self.latency_tip()));
		let g = a.granted_line();
		col = col.child(tipped(
			"row-granted",
			row("Granted", text(div(), theme::SMALL, theme::TEXT2).truncate().child(if g.is_empty() { "–".to_string() } else { g })),
			"What the system granted for the input and the output, whatever the toggles ask",
		));
		col = col.child(tipped("row-dropouts", row_tall("Dropouts", self.dropouts_view()), &self.dropouts_tip()));
		if a.board_target_supported() == Some(true) && !virt {
			let mut sizes = vec![AudioPrefs::AUTO];
			sizes.extend(AudioPrefs::BOARD_BUFFERS);
			let labels: Vec<String> = sizes.iter().map(|f| if *f == AudioPrefs::AUTO { "Auto".into() } else { f.to_string() }).collect();
			let keys: Vec<String> = sizes.iter().map(|f| f.to_string()).collect();
			let tips: Vec<String> = sizes
				.iter()
				.map(|f| {
					if *f == AudioPrefs::AUTO {
						"The smallest that keeps the Striso at no underruns (its own counters, every 2 s)".into()
					} else {
						format!("{f} frames ({:.2} ms) in the Striso before each USB packet: smaller is quicker", *f as f64 / 48.0)
					}
				})
				.collect();
			let segs: Vec<(&str, &str, &str)> =
				(0..sizes.len()).map(|i| (keys[i].as_str(), labels[i].as_str(), tips[i].as_str())).collect();
			let seg = self.seg(
				"audio-board",
				&segs,
				sizes.iter().position(|f| *f == p.board_buffer),
				Rc::new(move |s, i, _, cx| {
					s.ctl.audio.set_board_buffer(sizes[i]);
					cx.notify();
				}),
				window,
				cx,
			);
			col = col.child(tipped(
				"row-board",
				row("Striso buffer", seg),
				"The Striso’s own buffer before USB. Set from the app on every connection (the Striso does not keep it).",
			));
			let (b, wanted) = (a.core().board.clone(), a.board_target_wanted());
			let tgt = b.as_ref().and_then(|b| b.ring_target).unwrap_or(wanted);
			let low = b.as_ref().and_then(|b| b.ring_min);
			col = col.child(under(format!(
				"{}now {tgt} frames ({:.2} ms){}",
				if p.board_buffer == AudioPrefs::AUTO { "Recommended · " } else { "" },
				tgt as f64 / 48.0,
				low.map_or(String::new(), |l| format!(" · lowest before a packet {l}"))
			)));
		}
		if cfg!(windows) && !virt {
			let tg = self.toggle(
				"audio-exclusive",
				p.exclusive,
				Some("Exclusive input"),
				"",
				Some(Rc::new(|s, v, _, cx| {
					if !s.ctl.audio.recording() {
						s.ctl.audio.set_exclusive(v);
					}
					cx.notify();
				})),
				window,
				cx,
			);
			col = col.child(tipped(
				"row-excl-in",
				row("", tg),
				"On: the Striso’s input opens for Striso Live alone, with its own 24-bit samples and short periods (about 3 ms). Off: shared with other programs, in 10 ms periods. Falls back to shared when another program holds it.",
			));
		}
		if cfg!(windows) {
			let tg = self.toggle(
				"audio-exclusive-output",
				p.exclusive_output,
				Some("Exclusive output"),
				"",
				Some(Rc::new(|s, v, _, cx| {
					s.ctl.audio.set_exclusive_output(v);
					cx.notify();
				})),
				window,
				cx,
			);
			col = col.child(tipped(
				"row-excl-out",
				row("", tg),
				"On: a wired output plays only the Striso, for the lowest latency (shared, most outputs allow no less than 10 ms). Other programs cannot play to it meanwhile; it falls back to shared when another program holds it. Bluetooth outputs always play shared. Off (the default): shared, at the Windows volume as every program.",
			));
		}
		let gain = self.gain_row(&p, window, cx);
		col = col.child(row("Gain", gain));
		if !virt {
			col = col.child(row("Level", self.level_bars()));
		}
		col = col.child(div().h(px(theme::XS))).child(self.audio_status(window, cx));
		if !virt {
			col = col.child(div().h(px(theme::M))).child(self.record_row(window, cx));
		}
		col.when(!enabled, |el| el.opacity(0.5)).into_any_element()
	}

	/// a device select filling its row: '' is automatic / the default
	#[allow(clippy::too_many_arguments)]
	fn device_select(
		&mut self,
		id: &str,
		items: &[(String, String)],
		value: String,
		input: bool,
		enabled: bool,
		window: &mut Window,
		cx: &mut Context<Self>,
	) -> AnyElement {
		let label = items.iter().find(|(v, _)| *v == value).map(|(_, l)| l.clone()).unwrap_or_default();
		let menu: Vec<MenuItem> = items
			.iter()
			.map(|(v, l)| {
				let v2 = v.clone();
				MenuItem::item(
					l.clone(),
					act(move |s, _, _| {
						let name = if v2.is_empty() { None } else { Some(v2.as_str()) };
						if input {
							s.ctl.audio.set_input(name);
						} else {
							s.ctl.audio.set_output(name);
						}
					}),
				)
				.selected(*v == value)
			})
			.collect();
		let w = if f32::from(window.viewport_size().width) >= 1200.0 { theme::SETUP_RIGHT - 84.0 } else { 300.0 - 84.0 };
		self.select(id, &label, menu, Some(w), "", enabled, window, cx).into_any_element()
	}

	fn latency_tip(&self) -> String {
		let a = self.audio();
		let st = a.st();
		if !(a.playing() && st.latency_ms > 0.0) {
			return "The latency shows while Through PC plays".into();
		}
		let b = a.breakdown();
		let in_rate = if st.capture_rate > 0 { st.capture_rate } else { 48000 } as f64;
		let out_rate = if st.playback_rate > 0 { st.playback_rate } else { 48000 } as f64;
		let per = |min: i64, def: i64, rate: f64| {
			if min > 0 {
				format!("{} ms minimum, {} ms default", ms(min as f64 / rate * 1000.0), ms(def as f64 / rate * 1000.0))
			} else {
				"not reported".into()
			}
		};
		let input_extra = if cfg!(windows) {
			if st.capture_exclusive { " + about 1 ms the USB driver adds (measured)".to_string() } else { String::new() }
		} else if st.capture_stream_latency > 0 {
			format!(" + {} ms the system reports", ms(st.capture_stream_latency as f64 / in_rate * 1000.0))
		} else {
			String::new()
		};
		let out_extra = if st.playback_clock {
			", measured by the output’s own clock".to_string()
		} else if st.playback_stream_latency > 0 {
			format!(" + {} ms the system reports", ms(st.playback_stream_latency as f64 / out_rate * 1000.0))
		} else {
			String::new()
		};
		[
			format!("Through the computer, {} ms:", ms(b.total())),
			format!("· input {} ms: half its {} ms wake-up interval{input_extra}", ms(b.input), ms(st.cap_nominal_us as f64 / 1000.0)),
			format!("· ring {} ms: the passthrough (it aims at {} ms; margin {} ms)", ms(b.ring), ms(st.target_ms), ms(st.margin_ms)),
			format!(
				"· output {} ms: {} frames per wake-up{}{out_extra}",
				ms(b.output),
				st.playback_buffer,
				if st.playback_exclusive {
					format!(" (exclusive, volume {} %)", (st.playback_volume * 100.0).round())
				} else {
					" (shared)".into()
				}
			),
			format!(
				"· USB {} ms: the board’s ring before each 1 ms packet, {}",
				ms(b.usb),
				if b.usb_measured { "as it reports it" } else { "its target (estimated)" }
			),
			format!(
				"Device periods: input {}; output {}.",
				per(st.capture_dev_min, st.capture_dev_default, in_rate),
				per(st.playback_dev_min, st.playback_dev_default, out_rate)
			),
			format!(
				"The synth itself adds its block before USB, as at the headphone jack. Clock drift corrected: {:.0} ppm.",
				st.drift_ppm
			),
		]
		.join("\n")
	}

	/// The total through the computer and, always next to it in micro type, its parts.
	fn latency_view(&self) -> Div {
		let a = self.audio();
		let st = a.st();
		let on = a.playing() && st.latency_ms > 0.0;
		let b = a.breakdown();
		let mut col = div().flex().flex_col().child(text(div(), theme::BODY, theme::TEXT1).child(if on {
			format!("{} ms", ms(b.total()))
		} else {
			"–".into()
		}));
		if on {
			col = col.child(div().h(px(2.0))).child(
				text(div(), theme::MICRO, theme::TEXT3).child(
					format!(
						"in {} · ring {} · out {} · usb {}{}",
						ms(b.input),
						ms(b.ring),
						ms(b.output),
						if b.usb_measured { "" } else { "~" },
						ms(b.usb)
					)
					.to_uppercase(),
				),
			);
		}
		col
	}

	fn dropouts_tip(&self) -> String {
		let st = self.audio().st();
		[
			"Dropouts heard in the last minute, by where they happened:".to_string(),
			"· board: its ring ran dry or overflowed (its own counters, read every 2 s)".into(),
			"· input: the Striso’s audio reached the computer late, or the ring was full".into(),
			"· output: the output woke up late, or took more than the ring held".into(),
			format!(
				"Input wakes every {} ms (longest {} ms lately, {} late); output every {} ms (longest {} ms, {} late).",
				ms(st.cap_nominal_us as f64 / 1000.0),
				ms(st.cap_recent_gap_us as f64 / 1000.0),
				st.in_late,
				ms(st.play_nominal_us as f64 / 1000.0),
				ms(st.play_recent_gap_us as f64 / 1000.0),
				st.out_late
			),
			format!(
				"Threads: input {}; output {}. Each dropout is in the console with its cause.",
				RtFlags::text(st.rt_capture),
				RtFlags::text(st.rt_playback)
			),
		]
		.join("\n")
	}

	/// "0 in the last minute" and where they happened: board · input · output.
	fn dropouts_view(&self) -> Div {
		let a = self.audio();
		if !a.playing() {
			return text(div(), theme::BODY, theme::TEXT3).child("–");
		}
		let m = a.dropouts_last_minute();
		let n: i64 = m.values().sum();
		let g = |s: DropSide| m.get(&s).copied().unwrap_or(0);
		div()
			.flex()
			.flex_col()
			.child(text(div(), theme::BODY, if n > 0 { theme::TEXT1 } else { theme::TEXT2 }).child(format!("{n} in the last minute")))
			.child(div().h(px(2.0)))
			.child(text(div(), theme::MICRO, theme::TEXT3).child(
				format!("board {} · input {} · output {}", g(DropSide::Board), g(DropSide::Input), g(DropSide::Output)).to_uppercase(),
			))
	}

	/// The gain: −40 to +6 dB in half dB; while dragged the value shows, set at the release; a
	/// reset to −6 dB.
	fn gain_row(&mut self, p: &AudioPrefs, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let db = self.setup.gain_drag.unwrap_or(p.gain_db);
		let span = AudioPrefs::MAX_DB - AudioPrefs::MIN_DB;
		let shown = if db <= AudioPrefs::MIN_DB {
			"off".to_string()
		} else {
			format!(
				"{}{:.1} dB",
				if db > 0.0 {
					"+"
				} else if db < 0.0 {
					"−"
				} else {
					""
				},
				db.abs()
			)
		};
		let slider = self.slider(
			"audio-gain",
			(db - AudioPrefs::MIN_DB) / span,
			"Gain",
			Some(Rc::new(move |s, v, phase, _, cx| {
				let db = ((AudioPrefs::MIN_DB + v * span) * 2.0).round() / 2.0;
				if phase == "end" {
					s.ctl.audio.set_gain_db(db);
					s.setup.gain_drag = None;
				} else {
					s.setup.gain_drag = Some(db);
				}
				cx.notify();
			})),
			window,
			cx,
		);
		let mut r = div()
			.flex()
			.flex_1()
			.items_center()
			.child(div().flex_1().child(slider))
			.child(text(div(), theme::BODY, theme::TEXT1).w(px(56.0)).flex_none().text_right().child(shown));
		let reset: Option<Act> = (db != -6.0).then(|| -> Act {
			Rc::new(|s, _, cx| {
				s.ctl.audio.set_gain_db(-6.0);
				cx.notify();
			})
		});
		let slot = div().w(px(theme::CONTROL)).flex_none();
		r = r.child(match reset {
			Some(f) => slot.child(self.icon_btn("audio-gain-reset", Icon::Replay, "Back to −6 dB", false, Some(f), window, cx)),
			None => slot,
		});
		r.into_any_element()
	}

	/// The input, left and right: 4 px bars (bg3 track, accent; error at full scale).
	fn level_bars(&self) -> AnyElement {
		let st = self.audio().st();
		let (l, r) = (level_pos(st.level_l) as f32, level_pos(st.level_r) as f32);
		let clip = st.level_l >= 0.999 || st.level_r >= 0.999;
		canvas(
			|_, _, _| (),
			move |b: Bounds<Pixels>, _, window: &mut Window, cx: &mut App| {
				let mut g = Painter { window, cx };
				let (x0, y0) = (f32::from(b.origin.x), f32::from(b.origin.y));
				let (w, h) = (f32::from(b.size.width) - 28.0, f32::from(b.size.height));
				for (i, v) in [l, r].into_iter().enumerate() {
					let y = if i == 0 { y0 + 2.0 } else { y0 + h - 2.0 - 4.0 };
					g.rrect(x0, y, x0 + w, y + 4.0, 2.0, c(theme::BG3));
					if v > 0.0 {
						g.rrect(x0, y, x0 + w * v, y + 4.0, 2.0, c(if clip { theme::ERROR } else { theme::ACCENT }));
					}
				}
			},
		)
		.h(px(14.0))
		.w_full()
		.into_any_element()
	}

	fn audio_status(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let a = self.audio();
		let tone = a.tone();
		let mut col = div().flex().flex_col().child(
			div()
				.flex()
				.items_start()
				.child(div().pt(px(5.0)).child(pip(tone_color(tone), 6.0, false)))
				.child(div().w(px(theme::S)))
				.child(
					text(div(), theme::SMALL, if tone == Tone::Problem { theme::TEXT1 } else { theme::TEXT2 }).flex_1().child(a.message()),
				),
		);
		let live = a.live_line();
		if !live.is_empty() {
			col = col.child(text(div(), theme::SMALL, theme::TEXT3).pl(px(14.0)).child(live));
		}
		if let Some(n) = a.output_note() {
			col = col.child(text(div(), theme::SMALL, theme::ERROR).pl(px(14.0)).child(n));
		}
		if a.state() == ThroughState::Denied && cfg!(target_os = "macos") {
			let b = self.btn(
				"audio-privacy",
				"Open Privacy settings",
				None,
				BtnKind::Ghost,
				false,
				"",
				act(|_, _, _| {
					let _ = std::process::Command::new("open")
						.arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
						.spawn();
				}),
				window,
				cx,
			);
			col = col.child(div().pl(px(6.0)).pt(px(theme::XS)).child(b));
		}
		col.into_any_element()
	}

	fn record_row(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
		let a = self.audio();
		let rec = a.recording();
		let last = a.last_recording();
		let b = self.btn(
			"audio-record",
			if rec { "Stop" } else { "Record" },
			Some(if rec { Icon::Stop } else { Icon::Record }),
			if rec { BtnKind::Danger } else { BtnKind::Secondary },
			false,
			if rec {
				"Stop and finish the file"
			} else {
				"Records the Striso’s input to a WAV file (48 kHz stereo, 24 bit when the Striso sends 24) in Documents › Striso Live Recordings"
			},
			act(move |s, _, _| {
				if rec {
					s.ctl.audio.stop_recording();
				} else {
					s.ctl.audio.start_recording();
				}
			}),
			window,
			cx,
		);
		let mut top = div().flex().items_center().child(b).child(div().w(px(theme::M)));
		if rec {
			let bits = striso_audio::ThroughCore::bits_text(a.st().record_bits);
			top = top.child(text(div(), theme::BODY, theme::TEXT1).id("audio-rec-time").child(format!(
				"{}{}",
				clock_text(a.record_seconds()),
				if bits.is_empty() { String::new() } else { format!(" · {bits}") }
			)));
		}
		let mut col = div().flex().flex_col().child(top);
		if !rec && let Some(last) = last {
			let path = std::path::PathBuf::from(&last);
			let reveal = self.btn(
				"audio-reveal",
				"Show in folder",
				None,
				BtnKind::Ghost,
				false,
				"",
				Some(Rc::new(move |_: &mut Screen, _: &mut Window, cx: &mut Context<Screen>| cx.reveal_path(&path))),
				window,
				cx,
			);
			let name = tip(
				text(div(), theme::SMALL, theme::TEXT2)
					.id(ElementId::Name(SharedString::from("audio-last")))
					.flex_1()
					.min_w_0()
					.truncate()
					.child(base(&last)),
				last.clone(),
			);
			col = col.child(div().pt(px(theme::XS)).flex().items_center().child(name).child(reveal));
		}
		if let Some(n) = a.record_note() {
			col = col.child(text(div(), theme::SMALL, theme::ERROR).pt(px(theme::XS)).child(n));
		}
		col.into_any_element()
	}
}
