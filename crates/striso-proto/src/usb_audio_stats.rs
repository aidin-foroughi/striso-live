//! The board's USB audio counters (console StcU, firmware with USB audio): packets sent and missed,
//! the 47/48/49 sizes, its ring before each packet, underruns/overruns/primes since the last call,
//! and in the UAC2 firmware also host-skipped frames, frames not ready at SOF, SOF timing, the
//! host's fetch window, the synth's commit timing and lost blocks, the USB audio CPU share and the
//! longest lock (doc/usb_audio.md in the firmware). The reply is text for people; the parser takes
//! each number by its words, line by line, so lines may move, gain words or go missing (a field the
//! firmware does not print stays None).
//!
//! UAC1 firmware:
//!   usb audio: streaming 48000 Hz 24 bit (alt 1), source synth
//!   since last U: packets sent 2000 missed 0 built 2000 (47:3 48:1994 49:3)
//!   rate: 96000 frames in 2000 ms of host clock = 48000.000 Hz
//!   ring: level 150 now, 146 filtered, 98..190 before packets (target 144 of 512)
//!   underruns 0 overruns 0 primes 0; packet build avg 900 max 1400 cycles
//! UAC2 firmware:
//!   usb audio (UAC2): streaming 48000 Hz 24 bit (alt 1), source synth
//!   since last U: packets sent 30012 missed 0 (host skipped 0, flushed early 0); built 30012 (47:31 48:29950 49:31)
//!   rate: 1440560 frames in 30012 ms of host clock = 48000.266 Hz
//!   ring: level 104 now, 96 filtered, 65..128 before packets (target 96 = 2000 us, of 512)
//!   faults: underruns 0 overruns 0 primes 0 (silent packets 0), fast starts 1
//!   frames: not ready at SOF 0; SOF late (>1.1 ms) 0 lost 0, max interval 1012 us
//!   builds: after fetch 30012, after miss 0, at SOF 1; fetch at 95..140 us (avg 110) after SOF; build avg 1900 max 2600 cycles
//!   synth: commit 210 us avg, 420 max after its DMA interrupt (block 667 us); off cadence 0; since boot: blocks lost 0, repeated 0
//!   cpu: usb audio ISR hooks 9000000 cycles = 0.22% over 30012 ms; longest lock: thread 12 us, ISR 4 us
use std::fmt;

use regex::Regex;

use crate::protocol::re;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsbAudioStats {
	pub streaming: Option<bool>,
	/// 1 or 2 (from "usb audio (UAC2)"); None for firmware that does not say.
	pub uac: Option<i32>,
	pub alt: Option<i64>,
	pub sent: Option<i64>,
	pub missed: Option<i64>,
	pub built: Option<i64>,
	pub size47: Option<i64>,
	pub size48: Option<i64>,
	pub size49: Option<i64>,
	/// UAC2 firmware: the host did not fetch a packet in its frame (a 1 ms gap), or the LLD flushed
	/// one due in the next frame (sent again, nothing lost).
	pub host_skipped: Option<i64>,
	pub flushed_early: Option<i64>,
	pub rate_hz: Option<f64>,
	pub ring_now: Option<i64>,
	pub ring_filtered: Option<i64>,
	pub ring_min: Option<i64>,
	pub ring_max: Option<i64>,
	pub ring_target: Option<i64>,
	pub ring_size: Option<i64>,
	pub priming: bool,
	pub underruns: Option<i64>,
	pub overruns: Option<i64>,
	pub primes: Option<i64>,
	pub silent_packets: Option<i64>,
	pub fast_starts: Option<i64>,
	/// UAC2 firmware: a packet was not in the FIFO at its frame's SOF; the USB interrupt held off.
	pub not_ready: Option<i64>,
	pub sof_late: Option<i64>,
	pub sof_lost: Option<i64>,
	pub sof_max_interval_us: Option<i64>,
	/// The host's fetch window after SOF (us).
	pub fetch_min_us: Option<i64>,
	pub fetch_max_us: Option<i64>,
	pub synth_commit_max_us: Option<i64>,
	pub off_cadence: Option<i64>,
	pub blocks_lost: Option<i64>,
	pub cpu_percent: Option<f64>,
	pub lock_thread_us: Option<i64>,
	pub lock_isr_us: Option<i64>,
	pub lines: Vec<String>,
}

impl UsbAudioStats {
	/// The board's side of the dropouts since the last poll: its ring ran dry, the host skipped a
	/// frame, a packet was not ready at its frame.
	pub fn drops(&self) -> i64 {
		self.underruns.unwrap_or(0) + self.host_skipped.unwrap_or(0) + self.not_ready.unwrap_or(0)
	}
}

impl fmt::Display for UsbAudioStats {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let o = |v: Option<i64>| v.map_or("null".to_string(), |x| x.to_string());
		write!(
			f,
			"UsbAudioStats({}{}, sent {} missed {} (host skipped {}), 47/48/49 {}/{}/{}, ring {}..{} (filtered {}, target {}), underruns {} overruns {} not ready {})",
			if self.streaming == Some(true) { "streaming" } else { "idle" },
			self.uac.map_or(String::new(), |u| format!(" UAC{u}")),
			o(self.sent),
			o(self.missed),
			o(self.host_skipped),
			o(self.size47),
			o(self.size48),
			o(self.size49),
			o(self.ring_min),
			o(self.ring_max),
			o(self.ring_filtered),
			o(self.ring_target),
			o(self.underruns),
			o(self.overruns),
			o(self.not_ready)
		)
	}
}

re!(USB_AUDIO_LINE, r"(?i)^(usb audio|since last u|rate:|ring:|underruns|faults:|frames:|builds:|synth:|cpu:)");

/// Whether a line is one of a StcU reply: they all start with one of its words.
pub fn is_usb_audio_line(l: &str) -> bool {
	USB_AUDIO_LINE.is_match(l)
}

/// The last line of a reply (UAC2 firmware; older firmware ends with the "underruns" line).
pub fn is_last_usb_audio_line(l: &str) -> bool {
	let t = l.trim().to_lowercase();
	t.starts_with("cpu:") || t.starts_with("underruns")
}

fn int(text: &str, pattern: &str) -> Option<i64> {
	let r = Regex::new(&format!("(?i){pattern}")).ok()?;
	r.captures(text)?.get(1)?.as_str().parse().ok()
}

re!(RANGE, r"(-?\d+)\s*\.\.\s*(-?\d+)");
re!(FETCH, r"(?i)fetch at\s+(\d+)\s*\.\.\s*(\d+)");
re!(RATE, r"(?i)=\s*([\d.]+)\s*hz");
re!(PCT, r"=\s*([\d.]+)\s*%");

/// None when nothing in `lines` looks like a StcU reply.
pub fn parse_usb_audio_stats<S: AsRef<str>>(lines: &[S]) -> Option<UsbAudioStats> {
	let mine: Vec<String> = lines.iter().map(|l| l.as_ref().trim().to_string()).filter(|l| USB_AUDIO_LINE.is_match(l)).collect();
	if mine.is_empty() {
		return None;
	}
	let line = |start: &str| mine.iter().find(|l| l.to_lowercase().starts_with(start)).cloned().unwrap_or_default();
	let head = line("usb audio");
	let pk = line("since last u");
	let rm = line("ring:");
	// underruns live on the "faults:" line (UAC2) or a line of their own (UAC1)
	let faults = [line("faults:"), line("underruns")].into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
	let fr = line("frames:");
	let bu = line("builds:");
	let sy = line("synth:");
	let cpu = line("cpu:");
	let range = RANGE.captures(&rm);
	let fetch = FETCH.captures(&bu);
	let rate = RATE.captures(&line("rate:")).and_then(|m| m[1].parse().ok());
	let pct = PCT.captures(&cpu).and_then(|m| m[1].parse().ok());
	let cap = |c: &Option<regex::Captures>, i: usize| c.as_ref().and_then(|m| m[i].parse().ok());
	Some(UsbAudioStats {
		streaming: if head.is_empty() { None } else { Some(head.to_lowercase().contains("streaming")) },
		uac: int(&head, r"\(uac\s*(\d)\)").map(|x| x as i32),
		alt: int(&head, r"\balt\s+(\d+)"),
		sent: int(&pk, r"\bsent\s+(\d+)"),
		missed: int(&pk, r"\bmissed\s+(\d+)"),
		built: int(&pk, r"\bbuilt\s+(\d+)"),
		size47: int(&pk, r"\b47\s*:\s*(\d+)"),
		size48: int(&pk, r"\b48\s*:\s*(\d+)"),
		size49: int(&pk, r"\b49\s*:\s*(\d+)"),
		host_skipped: int(&pk, r"host skipped\s+(\d+)"),
		flushed_early: int(&pk, r"flushed early\s+(\d+)"),
		rate_hz: rate,
		ring_now: int(&rm, r"\blevel\s+(\d+)"),
		ring_filtered: int(&rm, r"(-?\d+)\s+filtered"),
		ring_min: cap(&range, 1),
		ring_max: cap(&range, 2),
		ring_target: int(&rm, r"\btarget\s+(\d+)"),
		ring_size: int(&rm, r"\bof\s+(\d+)\s*\)"),
		priming: rm.to_lowercase().contains("priming"),
		underruns: int(&faults, r"\bunderruns\s+(\d+)"),
		overruns: int(&faults, r"\boverruns\s+(\d+)"),
		primes: int(&faults, r"\bprimes\s+(\d+)"),
		silent_packets: int(&faults, r"silent packets\s+(\d+)"),
		fast_starts: int(&faults, r"fast starts\s+(\d+)"),
		not_ready: int(&fr, r"not ready(?:\s+at\s+sof)?\s+(\d+)"),
		sof_late: int(&fr, r"sof late(?:\s*\([^)]*\))?\s+(\d+)"),
		sof_lost: int(&fr, r"\blost\s+(\d+)"),
		sof_max_interval_us: int(&fr, r"max interval\s+(\d+)"),
		fetch_min_us: cap(&fetch, 1),
		fetch_max_us: cap(&fetch, 2),
		synth_commit_max_us: int(&sy, r"(\d+)\s*(?:us\s+)?max"),
		off_cadence: int(&sy, r"off cadence\s+(\d+)"),
		blocks_lost: int(&sy, r"blocks lost\s+(\d+)"),
		cpu_percent: pct,
		lock_thread_us: int(&cpu, r"thread\s+(\d+)\s*us"),
		lock_isr_us: int(&cpu, r"isr\s+(\d+)\s*us"),
		lines: mine,
	})
}

re!(TARGET_LINE, r"(?i)usb audio target\s+(\d+)\s+frames");

/// The reply to `Stct<nnn>` (set) or `Stct000` (ask): "usb audio target 96 frames (2000 us)".
pub fn parse_usb_audio_target(l: &str) -> Option<i32> {
	TARGET_LINE.captures(l)?[1].parse().ok()
}
