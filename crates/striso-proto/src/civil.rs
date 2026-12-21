//! Calendar time in UTC without a date crate: the preset files' timestamps (ISO 8601) and the
//! backups' names.
use std::time::{SystemTime, UNIX_EPOCH};

/// A UTC calendar time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Civil {
	pub year: i64,
	pub month: u32,
	pub day: u32,
	pub hour: u32,
	pub minute: u32,
	pub second: u32,
	pub micros: u32,
}

impl Civil {
	pub fn from_system_time(t: SystemTime) -> Self {
		let (secs, micros) = match t.duration_since(UNIX_EPOCH) {
			Ok(d) => (d.as_secs() as i64, d.subsec_micros()),
			Err(e) => {
				let d = e.duration();
				let us = d.subsec_micros();
				if us == 0 { (-(d.as_secs() as i64), 0) } else { (-(d.as_secs() as i64) - 1, 1_000_000 - us) }
			}
		};
		let days = secs.div_euclid(86_400);
		let rem = secs.rem_euclid(86_400) as u32;
		// Howard Hinnant's civil_from_days
		let z = days + 719_468;
		let era = z.div_euclid(146_097);
		let doe = z.rem_euclid(146_097);
		let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
		let y = yoe + era * 400;
		let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
		let mp = (5 * doy + 2) / 153;
		let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
		let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
		Self { year: if m <= 2 { y + 1 } else { y }, month: m, day: d, hour: rem / 3600, minute: rem / 60 % 60, second: rem % 60, micros }
	}

	pub fn now() -> Self {
		Self::from_system_time(SystemTime::now())
	}

	/// ISO 8601 in UTC: `2026-12-18T17:56:00.123Z`, with the
	/// microseconds when there are any (`.123456Z`).
	pub fn iso8601(&self) -> String {
		let ms = self.micros / 1000;
		let us = self.micros % 1000;
		let frac = if us == 0 { format!("{ms:03}") } else { format!("{ms:03}{us:03}") };
		format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{frac}Z", self.year, self.month, self.day, self.hour, self.minute, self.second)
	}
}

/// `t` as `yyyy-mm-dd_HHMMSS` in UTC: the backups' names (they only have to sort and differ).
pub fn stamp(t: SystemTime) -> String {
	let c = Civil::from_system_time(t);
	format!("{:04}-{:02}-{:02}_{:02}{:02}{:02}", c.year, c.month, c.day, c.hour, c.minute, c.second)
}

#[cfg(test)]
mod tests {
	use std::time::Duration;

	use super::*;

	#[test]
	fn calendar_dates() {
		let c = Civil::from_system_time(UNIX_EPOCH + Duration::from_micros(1_797_616_560_123_000));
		assert_eq!(c.iso8601(), "2026-12-18T17:56:00.123Z");
		assert_eq!(Civil::from_system_time(UNIX_EPOCH).iso8601(), "1970-01-01T00:00:00.000Z");
		assert_eq!(Civil::from_system_time(UNIX_EPOCH + Duration::from_secs(951_782_400)).iso8601(), "2000-02-29T00:00:00.000Z");
	}
}
