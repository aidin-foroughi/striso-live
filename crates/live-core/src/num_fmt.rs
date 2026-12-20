//! Numbers for people: a fixed number of decimals, ties rounded away from zero as people round
//! (`2.5` -> `3`).

/// The digits of an exact tie at this precision: `5` then zeros, as far as a double can carry.
fn is_tie(long: &str) -> bool {
	let tail = &long[long.len().saturating_sub(25)..];
	tail.len() == 25 && tail.starts_with('5') && tail[1..].bytes().all(|b| b == b'0')
}

/// `x` with `d` decimals, a tie rounded away from zero (`0.125` -> `0.13`; Rust's formatting
/// rounds an exact tie to even).
pub fn to_fixed(x: f64, d: usize) -> String {
	if !x.is_finite() {
		return format!("{x}");
	}
	let long = format!("{:.*}", d + 25, x.abs());
	if is_tie(&long) {
		let r = format!("{:.*}", d, x.abs() + 0.25 * 10f64.powi(-(d as i32)));
		return if x.is_sign_negative() { format!("-{r}") } else { r };
	}
	format!("{:.*}", d, x)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn ties_round_away_from_zero() {
		assert_eq!(to_fixed(2.5, 0), "3");
		assert_eq!(to_fixed(-2.5, 0), "-3");
		assert_eq!(to_fixed(0.125, 2), "0.13");
		assert_eq!(to_fixed(696.7742, 1), "696.8");
		assert_eq!(to_fixed(-0.0001, 2), "-0.00");
		assert_eq!(to_fixed(46.0, 1), "46.0");
	}
}
