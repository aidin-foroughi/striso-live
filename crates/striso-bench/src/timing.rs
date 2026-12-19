//! Timestamp alignment: the audio library's timing marks (striso_audio.h, sa_mark) turned into
//! "when did the device capture frame f", "when did the app get it", "when does output frame f
//! play", and the offset between the USB reader's clock (striso_usb::now_micros, where the
//! console's transfers are stamped) and the audio library's clock (sa_clock_us). They are
//! different clocks (the process's Instant against QueryPerformanceCounter or mach time), so the
//! offset is measured.
use striso_audio::{MarkKind, ProbeMark};

/// Offset (b - a, us) between two clocks read back to back: the reading of b bracketed by two of
/// a with the narrowest bracket of `n` tries. Returns (offset, uncertainty).
pub fn clock_offset(mut a: impl FnMut() -> i64, mut b: impl FnMut() -> i64, n: usize) -> (i64, i64) {
	let mut best_w = i64::MAX;
	let mut best = 0;
	for _ in 0..n {
		let a1 = a();
		let bv = b();
		let a2 = a();
		let w = a2 - a1;
		if w < best_w {
			best_w = w;
			best = bv - (a1 + a2) / 2;
		}
	}
	(best, (best_w + 1) / 2)
}

/// The input side, from capture marks of one device session.
#[derive(Clone, Debug)]
pub struct CaptureTimeline {
	pub rate: f64,
	pub packets: Vec<ProbeMark>,
	pub callbacks: Vec<ProbeMark>,
	pub session: i64,
}

fn containing(l: &[ProbeMark], frame: f64) -> Option<&ProbeMark> {
	// binary search on the first frame (marks arrive in order)
	let (mut lo, mut hi) = (0i64, l.len() as i64 - 1);
	while lo <= hi {
		let mid = (lo + hi) >> 1;
		let m = &l[mid as usize];
		if frame < m.frame as f64 {
			hi = mid - 1;
		} else if frame >= (m.frame + m.n) as f64 {
			lo = mid + 1;
		} else {
			return Some(m);
		}
	}
	None
}

impl CaptureTimeline {
	pub fn new(rate: f64) -> Self {
		Self { rate, packets: Vec::new(), callbacks: Vec::new(), session: -1 }
	}

	/// Adds marks (other kinds and other sessions than the newest are dropped: frames restart).
	pub fn add<'a>(&mut self, marks: impl IntoIterator<Item = &'a ProbeMark>) {
		for m in marks {
			if m.kind != MarkKind::CAP_PACKET && m.kind != MarkKind::CAP_CALLBACK {
				continue;
			}
			if m.session != self.session {
				if m.session < self.session {
					continue;
				}
				self.session = m.session;
				self.packets.clear();
				self.callbacks.clear();
			}
			if m.kind == MarkKind::CAP_PACKET { self.packets.push(*m) } else { self.callbacks.push(*m) }
		}
	}

	/// When the device captured frame `frame` (its own timestamp of its buffer, plus the frames
	/// before it in that buffer); None when the device gives no time.
	pub fn device_us(&self, frame: f64) -> Option<f64> {
		let m = containing(&self.packets, frame)?;
		if m.dev_us == 0 || (m.flags & 2) != 0 {
			return None;
		}
		Some(m.dev_us as f64 + (frame - m.frame as f64) / self.rate * 1e6)
	}

	/// When the app's capture callback that carried frame `frame` started.
	pub fn callback_us(&self, frame: f64) -> Option<i64> {
		containing(&self.callbacks, frame).map(|m| m.t_us)
	}

	/// When the buffer with frame `frame` was handed over by the system (GetBuffer returned it).
	pub fn packet_us(&self, frame: f64) -> Option<i64> {
		containing(&self.packets, frame).map(|m| m.t_us)
	}

	/// The first frame of the first callback at or after `t_us` (to search from), or None.
	pub fn frame_at(&self, t_us: i64) -> Option<i64> {
		self.callbacks.iter().find(|m| m.t_us >= t_us).map(|m| m.frame)
	}

	pub fn discontinuities(&self) -> usize {
		self.packets.iter().skip(1).filter(|m| m.flags & 1 != 0).count()
	}
}

/// The output side, from playback marks of one device session.
#[derive(Clone, Debug)]
pub struct PlayTimeline {
	pub rate: f64,
	pub callbacks: Vec<ProbeMark>,
	pub session: i64,
}

impl PlayTimeline {
	pub fn new(rate: f64) -> Self {
		Self { rate, callbacks: Vec::new(), session: -1 }
	}

	pub fn add<'a>(&mut self, marks: impl IntoIterator<Item = &'a ProbeMark>) {
		for m in marks {
			if m.kind != MarkKind::PLAY_CALLBACK {
				continue;
			}
			if m.session != self.session {
				if m.session < self.session {
					continue;
				}
				self.session = m.session;
				self.callbacks.clear();
			}
			self.callbacks.push(*m);
		}
	}

	/// When frame `frame` plays, by the output's clock in the mark nearest it (Windows:
	/// IAudioClock's position at its QPC time; macOS: Core Audio's presentation time); None when
	/// not reported.
	pub fn play_us(&self, frame: f64) -> Option<f64> {
		let mut best = None;
		for m in self.callbacks.iter().rev() {
			if m.dev_us == 0 {
				continue;
			}
			best = Some(m);
			if m.frame as f64 <= frame {
				break;
			}
		}
		let b = best?;
		Some(b.dev_us as f64 + (frame - b.dev_pos as f64) / self.rate * 1e6)
	}

	/// Per callback: how long until its first frame plays (ms), by the output's clock.
	pub fn first_frame_latency_ms(m: &ProbeMark, rate: f64) -> Option<f64> {
		if m.dev_us == 0 {
			return None;
		}
		let playing_at_callback = m.dev_pos as f64 + (m.t_us - m.dev_us) as f64 * rate / 1e6;
		Some((m.frame as f64 - playing_at_callback) / rate * 1e3)
	}

	/// first_frame_latency_ms of every callback that has the output's clock.
	pub fn first_frame_latencies(&self) -> Vec<f64> {
		self.callbacks.iter().filter_map(|m| Self::first_frame_latency_ms(m, self.rate)).collect()
	}
}
