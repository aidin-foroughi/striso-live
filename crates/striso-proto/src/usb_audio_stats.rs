//! The board's USB audio counters (console StcU): packets sent and missed, the 47/48/49 sizes, its
//! ring before each packet, underruns/overruns/primes since the last call, host-skipped frames,
//! frames not ready at SOF, SOF timing, the host's fetch window, the synth's commit timing and lost
//! blocks, the USB audio CPU share and the longest lock (doc/usb_audio.md in the firmware). The
//! reply is text for people; the parser takes each number by its words, line by line, so lines may
//! move, gain words or go missing (a field the firmware does not print stays None).
//!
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
use std::sync::LazyLock;

use regex::Regex;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsbAudioStats {
	pub streaming: Option<bool>,
	pub alt: Option<i64>,
	pub sent: Option<i64>,
	pub missed: Option<i64>,
	pub built: Option<i64>,
	pub size47: Option<i64>,
	pub size48: Option<i64>,
	pub size49: Option<i64>,
	/// The host did not fetch a packet in its frame (a 1 ms gap), or the LLD flushed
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
	/// A packet was not in the FIFO at its frame's SOF; the USB interrupt held off.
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
			"UsbAudioStats({}, sent {} missed {} (host skipped {}), 47/48/49 {}/{}/{}, ring {}..{} (filtered {}, target {}), underruns {} overruns {} not ready {})",
			if self.streaming == Some(true) { "streaming" } else { "idle" },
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

// the head is "usb audio (UAC2):", not the "usb audio marker" or "usb audio echo:" lines of StcL
static USB_AUDIO_LINE: LazyLock<Regex> = LazyLock::new(|| {
	Regex::new(r"(?i)^(usb audio \(uac2\):|since last u|rate:|ring:|faults:|frames:|builds:|synth:|cpu:)").expect("a valid regex")
});

/// Whether a line is one of a StcU reply: they all start with one of its words.
pub fn is_usb_audio_line(l: &str) -> bool {
	USB_AUDIO_LINE.is_match(l)
}

/// The last line of a reply.
pub fn is_last_usb_audio_line(l: &str) -> bool {
	l.trim().to_lowercase().starts_with("cpu:")
}

/// The number `r`'s first group takes in `text`.
fn int(text: &str, r: &Regex) -> Option<i64> {
	r.captures(text)?.get(1)?.as_str().parse().ok()
}

static RANGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(-?\d+)\s*\.\.\s*(-?\d+)").expect("a valid regex"));
static FETCH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)fetch at\s+(\d+)\s*\.\.\s*(\d+)").expect("a valid regex"));
static RATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)=\s*([\d.]+)\s*hz").expect("a valid regex"));
static PCT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"=\s*([\d.]+)\s*%").expect("a valid regex"));
static ALT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\balt\s+(\d+)").expect("a valid regex"));
static SENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bsent\s+(\d+)").expect("a valid regex"));
static MISSED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bmissed\s+(\d+)").expect("a valid regex"));
static BUILT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bbuilt\s+(\d+)").expect("a valid regex"));
static SIZE47: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b47\s*:\s*(\d+)").expect("a valid regex"));
static SIZE48: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b48\s*:\s*(\d+)").expect("a valid regex"));
static SIZE49: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b49\s*:\s*(\d+)").expect("a valid regex"));
static HOST_SKIPPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)host skipped\s+(\d+)").expect("a valid regex"));
static FLUSHED_EARLY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)flushed early\s+(\d+)").expect("a valid regex"));
static LEVEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\blevel\s+(\d+)").expect("a valid regex"));
static FILTERED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(-?\d+)\s+filtered").expect("a valid regex"));
static TARGET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\btarget\s+(\d+)").expect("a valid regex"));
static RING_SIZE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bof\s+(\d+)\s*\)").expect("a valid regex"));
static UNDERRUNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bunderruns\s+(\d+)").expect("a valid regex"));
static OVERRUNS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\boverruns\s+(\d+)").expect("a valid regex"));
static PRIMES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bprimes\s+(\d+)").expect("a valid regex"));
static SILENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)silent packets\s+(\d+)").expect("a valid regex"));
static FAST_STARTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)fast starts\s+(\d+)").expect("a valid regex"));
static NOT_READY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)not ready(?:\s+at\s+sof)?\s+(\d+)").expect("a valid regex"));
static SOF_LATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)sof late(?:\s*\([^)]*\))?\s+(\d+)").expect("a valid regex"));
static SOF_LOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\blost\s+(\d+)").expect("a valid regex"));
static MAX_INTERVAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)max interval\s+(\d+)").expect("a valid regex"));
static COMMIT_MAX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(\d+)\s*(?:us\s+)?max").expect("a valid regex"));
static OFF_CADENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)off cadence\s+(\d+)").expect("a valid regex"));
static BLOCKS_LOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)blocks lost\s+(\d+)").expect("a valid regex"));
static LOCK_THREAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)thread\s+(\d+)\s*us").expect("a valid regex"));
static LOCK_ISR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)isr\s+(\d+)\s*us").expect("a valid regex"));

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
	let faults = line("faults:");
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
		alt: int(&head, &ALT),
		sent: int(&pk, &SENT),
		missed: int(&pk, &MISSED),
		built: int(&pk, &BUILT),
		size47: int(&pk, &SIZE47),
		size48: int(&pk, &SIZE48),
		size49: int(&pk, &SIZE49),
		host_skipped: int(&pk, &HOST_SKIPPED),
		flushed_early: int(&pk, &FLUSHED_EARLY),
		rate_hz: rate,
		ring_now: int(&rm, &LEVEL),
		ring_filtered: int(&rm, &FILTERED),
		ring_min: cap(&range, 1),
		ring_max: cap(&range, 2),
		ring_target: int(&rm, &TARGET),
		ring_size: int(&rm, &RING_SIZE),
		priming: rm.to_lowercase().contains("priming"),
		underruns: int(&faults, &UNDERRUNS),
		overruns: int(&faults, &OVERRUNS),
		primes: int(&faults, &PRIMES),
		silent_packets: int(&faults, &SILENT),
		fast_starts: int(&faults, &FAST_STARTS),
		not_ready: int(&fr, &NOT_READY),
		sof_late: int(&fr, &SOF_LATE),
		sof_lost: int(&fr, &SOF_LOST),
		sof_max_interval_us: int(&fr, &MAX_INTERVAL),
		fetch_min_us: cap(&fetch, 1),
		fetch_max_us: cap(&fetch, 2),
		synth_commit_max_us: int(&sy, &COMMIT_MAX),
		off_cadence: int(&sy, &OFF_CADENCE),
		blocks_lost: int(&sy, &BLOCKS_LOST),
		cpu_percent: pct,
		lock_thread_us: int(&cpu, &LOCK_THREAD),
		lock_isr_us: int(&cpu, &LOCK_ISR),
		lines: mine,
	})
}

static TARGET_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)usb audio target\s+(\d+)\s+frames").expect("a valid regex"));

/// The reply to `Stct<nnn>` (set) or `Stct000` (ask): "usb audio target 96 frames (2000 us)".
pub fn parse_usb_audio_target(l: &str) -> Option<i32> {
	TARGET_LINE.captures(l)?[1].parse().ok()
}
