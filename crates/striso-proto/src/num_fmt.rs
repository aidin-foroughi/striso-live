//! Numbers as the Dart wrote them, so the texts the app shows stay what they were:
//! `toStringAsFixed` and `toStringAsPrecision` (a tie rounds away from zero, as JavaScript's
//! `toFixed`; Rust's formatting rounds a tie to even) and `double.toString` (the shortest digits,
//! `46.0` for a whole number, an exponent below 1e-6 and from 1e21 on).

/// The digits of an exact tie at this precision: `5` then zeros, as far as a double can carry.
fn is_tie(long: &str) -> bool {
	let tail = &long[long.len().saturating_sub(25)..];
	tail.len() == 25 && tail.starts_with('5') && tail[1..].bytes().all(|b| b == b'0')
}

/// Dart's `x.toStringAsFixed(d)`.
pub fn to_fixed(x: f64, d: usize) -> String {
	if !x.is_finite() {
		return double_to_string(x);
	}
	let long = format!("{:.*}", d + 25, x.abs());
	if is_tie(&long) {
		let r = format!("{:.*}", d, x.abs() + 0.25 * 10f64.powi(-(d as i32)));
		return if x.is_sign_negative() { format!("-{r}") } else { r };
	}
	format!("{:.*}", d, x)
}

/// Dart's `x.toStringAsPrecision(p)` (p significant digits; an exponent when the number's own is
/// below -6 or at least p).
pub fn to_precision(x: f64, p: usize) -> String {
	if !x.is_finite() {
		return double_to_string(x);
	}
	let p = p.max(1);
	if x == 0.0 {
		let z = if p > 1 { format!("0.{}", "0".repeat(p - 1)) } else { "0".to_string() };
		return if x.is_sign_negative() { format!("-{z}") } else { z };
	}
	// the mantissa's digits and the exponent, rounded at p digits with ties away from zero
	let long = format!("{:.*e}", p - 1 + 25, x.abs());
	let (mant, _) = long.split_once('e').unwrap_or((&long, "0"));
	let mut s = if is_tie(mant) {
		let e: i32 = long.split_once('e').map_or(0, |(_, e)| e.parse().unwrap_or(0));
		format!("{:.*e}", p - 1, x.abs() + 0.25 * 10f64.powi(e - (p as i32 - 1)))
	} else {
		format!("{:.*e}", p - 1, x.abs())
	};
	let (m, e) = s.split_once('e').map(|(m, e)| (m.to_string(), e.parse::<i32>().unwrap_or(0))).unwrap_or((s.clone(), 0));
	if e < -6 || e >= p as i32 {
		let sign = if e < 0 { "-" } else { "+" };
		s = format!("{m}e{sign}{}", e.abs());
	} else {
		let digits: String = m.chars().filter(|c| c.is_ascii_digit()).collect();
		if e >= 0 {
			let int_len = e as usize + 1;
			s = if digits.len() > int_len { format!("{}.{}", &digits[..int_len], &digits[int_len..]) } else { digits };
		} else {
			s = format!("0.{}{}", "0".repeat((-e - 1) as usize), digits);
		}
	}
	if x.is_sign_negative() { format!("-{s}") } else { s }
}

/// Dart's `x.toString()`: the shortest digits that read back the same double; a whole number
/// keeps `.0`; an exponent below 1e-6 and from 1e21 on (`1e-7`, `1e+21`).
pub fn double_to_string(x: f64) -> String {
	if x.is_nan() {
		return "NaN".into();
	}
	if x.is_infinite() {
		return if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
	}
	let a = x.abs();
	if a != 0.0 && !(1e-6..1e21).contains(&a) {
		let s = format!("{x:e}");
		return match s.split_once('e') {
			Some((m, e)) if !e.starts_with('-') => format!("{m}e+{e}"),
			_ => s,
		};
	}
	if x == x.trunc() {
		return format!("{x:.1}");
	}
	format!("{x}")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn as_the_dart_writes_them() {
		assert_eq!(to_fixed(2.5, 0), "3");
		assert_eq!(to_fixed(-2.5, 0), "-3");
		assert_eq!(to_fixed(0.125, 2), "0.13");
		assert_eq!(to_fixed(696.7742, 1), "696.8");
		assert_eq!(to_fixed(-0.0001, 2), "-0.00");
		assert_eq!(to_fixed(46.0, 1), "46.0");
		assert_eq!(to_precision(0.1, 1), "0.1");
		assert_eq!(to_precision(46.0, 1), "5e+1");
		assert_eq!(to_precision(46.0, 2), "46");
		assert_eq!(to_precision(1e-7, 1), "1e-7");
		assert_eq!(to_precision(0.000123, 2), "0.00012");
		assert_eq!(to_precision(123.456, 4), "123.5");
		assert_eq!(double_to_string(46.0), "46.0");
		assert_eq!(double_to_string(0.1), "0.1");
		assert_eq!(double_to_string(1e-7), "1e-7");
		assert_eq!(double_to_string(1.5e21), "1.5e+21");
		assert_eq!(double_to_string(-3.25), "-3.25");
	}
}
