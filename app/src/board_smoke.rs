//! `--board-smoke`: the real board's check, unattended and in seconds (main.rs): wait for the
//! Striso on USB to connect, report the connect time, the firmware, the voice, preset, parameter
//! and slot counts and the console's round trips, then let go of it cleanly. The same check runs
//! in the tests on Virtual as the USB Striso (tests/board_smoke.rs).
use std::rc::Rc;
use std::time::Duration;

use striso_proto::protocol::Target;

use crate::controller::{AppController, Dot};
/// The board's check: connected, read and let go of (true: it answered throughout). `limit`: the
/// seconds it may take to connect; `since_start`: how long the app had run when this began (the
/// connect time is counted from the app's start); `say`: where each line goes.
pub async fn check(c: &Rc<AppController>, limit: f64, since_start: Duration, say: &dyn Fn(&str)) -> bool {
	let rt = c.rt.clone();
	let start = rt.now();
	// connected and its lists read (the app connects a Striso on USB by itself at the start)
	loop {
		if c.dot() == Dot::On && !c.st().lists_loading && c.client().is_some() {
			break;
		}
		if (rt.now() - start).as_secs_f64() > limit {
			let why = c.problem().map(|p| format!(" ({})", p.title)).unwrap_or_default();
			say(&format!("FAIL: no Striso connected within {limit} s: {}{why}", c.status_line()));
			return false;
		}
		rt.sleep(Duration::from_millis(20)).await;
	}
	let live_ms = (since_start + (rt.now() - start)).as_millis();
	let mut trace: Vec<(String, i64)> = c.st().trace.clone().unwrap_or_default().into_iter().collect();
	trace.sort_by_key(|(_, v)| *v);
	let steps: Vec<String> = trace.iter().map(|(k, v)| format!("{k} +{v}")).collect();
	say(&format!("connected {live_ms} ms after the start; the connect's steps (ms): {}", steps.join(", ")));
	let fw = c.st().version.as_ref().map(|v| v.line.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_else(|| "?".into());
	say(&format!("firmware: {fw}"));
	let Some(client) = c.client() else {
		say("FAIL: the board went away");
		return false;
	};
	// the board presets (StcJ), asked now
	c.refresh_board_presets().await;
	let (voices, voice) = {
		let st = c.st();
		(st.voices.len(), st.voice_name.clone())
	};
	let (factory, user, store) = match &c.st().board_presets {
		Some(l) => (l.presets.iter().filter(|p| p.factory()).count(), l.user().count(), l.store_on),
		None => (0, 0, false),
	};
	let params: Vec<String> = Target::ALL.iter().map(|&t| format!("{}", c.params(t).len())).collect();
	let slots = c
		.st()
		.module_slots
		.as_ref()
		.map(|s| format!("{} of {} installed", s.iter().filter(|m| m.id.is_some()).count(), s.len()))
		.unwrap_or_else(|| "none (this firmware has none)".into());
	say(&format!(
		"{voices} voices (now {voice}); presets {factory} factory, {user} user (store {}); parameters voice/fx/touch/keys {}; engine slots {slots}",
		if store { "on" } else { "off" },
		params.join("/")
	));
	// the console's round trips: the change counter (Stcy), 20 times
	let mut ms = Vec::new();
	for _ in 0..20 {
		let t = rt.now();
		if client.get_change_count().await.ok().is_none() {
			say("FAIL: the board did not answer Stcy");
			return false;
		}
		ms.push((rt.now() - t).as_secs_f64() * 1000.0);
	}
	ms.sort_by(|a, b| a.total_cmp(b));
	say(&format!("console round trips (Stcy, 20): min {:.2} ms, median {:.2} ms, max {:.2} ms", ms[0], ms[ms.len() / 2], ms[ms.len() - 1]));
	let d = client.diagnostics();
	say(&format!("stream: {} bytes received, {} restarts", d.rx_bytes, d.restarts));
	// let go of it: the stream off, the interface released
	let t = rt.now();
	c.user_disconnect().await;
	let mut gone = false;
	for _ in 0..150 {
		if c.client().is_none() && !c.session.resources.has("console") {
			gone = true;
			break;
		}
		rt.sleep(Duration::from_millis(20)).await;
	}
	if !gone {
		say(&format!("FAIL: the console was not released ({})", c.session.resources));
		return false;
	}
	say(&format!("disconnected in {} ms; ok", (rt.now() - t).as_millis()));
	true
}
