/// Format an `f64` following ECMAScript `Number::toString(x, 10)` rules (ECMA-262 §6.1.6.1.20).
pub fn js_f64_to_string(n: f64) -> String {
    format_number(n, false)
}

/// Format a finite `n` as `toExponential` does. Without `places`, use the shortest digits.
pub fn js_f64_to_exponential(n: f64, places: Option<usize>) -> String {
    let Some(places) = places else {
        return format_number(n, true);
    };
    let (digits, exp) = significant_digits(n, places + 1);
    let mut out = String::with_capacity(places + 8);
    if n < 0.0 {
        out.push('-');
    }
    push_exponential(&mut out, &digits, exp);
    out
}

/// Format a finite `n` with `precision` significant digits (at least one) as `toPrecision` does.
pub fn js_f64_to_precision(n: f64, precision: usize) -> String {
    let (digits, exp) = significant_digits(n, precision);
    let mut out = String::with_capacity(precision + 8);
    if n < 0.0 {
        out.push('-');
    }
    if exp < -6 || exp >= precision as i32 {
        push_exponential(&mut out, &digits, exp);
    } else if exp < 0 {
        out.push_str("0.");
        out.extend((exp + 1..0).map(|_| '0'));
        out.push_str(&digits);
    } else {
        let (int, frac) = digits.split_at(exp as usize + 1);
        out.push_str(int);
        if !frac.is_empty() {
            out.push('.');
            out.push_str(frac);
        }
    }
    out
}

/// Format a finite `n` with `places` decimal places, rounded as in `toFixed`.
pub fn js_f64_to_fixed(n: f64, places: usize) -> String {
    // Negative zero has no sign. Other negative values keep it, also when they round to zero.
    let n = if n == 0.0 { 0.0 } else { n };
    let mut out = format!("{n:.places$}");
    if rounds_tie_down(n, places as i32) {
        increment_last(&mut out);
    }
    out
}

/// The first `count` significant digits of |n|, and the decimal exponent of the first digit.
fn significant_digits(n: f64, count: usize) -> (String, i32) {
    let sci = format!("{:.*e}", count - 1, n.abs());
    let (mantissa, exp) = sci.split_once('e').expect("scientific format contains 'e'");
    let exp: i32 = exp.parse().expect("valid exponent");
    let mut digits = mantissa.replace('.', "");
    if rounds_tie_down(n, count as i32 - 1 - exp) {
        increment_last(&mut digits);
    }
    (digits, exp)
}

fn push_exponential(out: &mut String, digits: &str, exp: i32) {
    out.push_str(&digits[..1]);
    if digits.len() > 1 {
        out.push('.');
        out.push_str(&digits[1..]);
    }
    out.push_str(if exp < 0 { "e-" } else { "e+" });
    out.push_str(&exp.unsigned_abs().to_string());
}

/// Whether Rust rounds `n` down from an exact tie at `places` decimal places.
///
/// Rust rounds ties to even, but ECMAScript chooses the larger integer. If |n| = odd * 2^e,
/// scaling by 10^places gives a half-integer exactly when e + places == -1 and, for a negative
/// `places`, 5^-places divides odd. Since 5^k is 1 mod 4, odd mod 4 tells which way Rust rounded.
/// Zero is never a tie, and a tie of a subnormal has about 700 digits, so both are excluded.
// @ref LLP 0007.019#25-high-frequency-c-builtins--op_add-str--i32-dispatch_fast_w16c-dispatch_nativec-dispatch_arithincc — exact toFixed ties
fn rounds_tie_down(n: f64, places: i32) -> bool {
    let bits = n.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32;
    let significand = (bits & ((1 << 52) - 1)) | (1 << 52);
    let zeros = significand.trailing_zeros();
    let odd = significand >> zeros;
    exponent != 0
        && exponent - 1075 + zeros as i32 + places == -1
        && odd & 3 == 1
        && (places >= 0
            || 5u64
                .checked_pow(places.unsigned_abs())
                .is_some_and(|power| odd.is_multiple_of(power)))
}

/// A tie that was rounded down ends in an even digit, so there is no carry.
fn increment_last(digits: &mut String) {
    let last = digits.pop().expect("at least one digit") as u8;
    digits.push(char::from(last + 1));
}

fn format_number(n: f64, exponential: bool) -> String {
    if n.is_nan() {
        return "NaN".to_owned();
    }
    if n == 0.0 {
        return if exponential { "0e+0" } else { "0" }.to_owned();
    }
    if n.is_infinite() {
        return if n.is_sign_positive() {
            "Infinity".to_owned()
        } else {
            "-Infinity".to_owned()
        };
    }
    let i = n as i64;
    if !exponential && (i as f64) == n && i.unsigned_abs() < 1_000_000_000_000_000 {
        return i.to_string();
    }

    // Use the shortest scientific digits, then apply decimal tie handling
    // and the ECMAScript thresholds for fixed-point notation.
    let neg = n.is_sign_negative();
    let abs = n.abs();
    let sci = format!("{abs:e}");
    let (mantissa, exp_str) = sci.split_once('e').expect("scientific format contains 'e'");
    let exp: i32 = exp_str.parse().expect("valid exponent");
    let mut digits = String::with_capacity(24);
    for b in mantissa.bytes() {
        if b != b'.' {
            digits.push(b as char);
        }
    }
    let k = digits.len() as i32;
    let dec_exp = exp + 1;
    round_even(abs, k - dec_exp, &mut digits);

    let mut out = String::with_capacity(32);
    if neg {
        out.push('-');
    }
    if !exponential && k <= dec_exp && dec_exp <= 21 {
        out.push_str(&digits);
        for _ in 0..(dec_exp - k) {
            out.push('0');
        }
    } else if !exponential && dec_exp > 0 && dec_exp <= 21 {
        let split = dec_exp as usize;
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    } else if !exponential && dec_exp > -6 && dec_exp <= 0 {
        out.push_str("0.");
        for _ in 0..(-dec_exp) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        push_exponential(&mut out, &digits, exp);
    }
    out
}

// @ref LLP 0001#3.1 — shortest exponential digits and the independent decimal reference.
//
// A shortest decimal reported by LowerExp may round a tie upward even when
// the last digit becomes odd. At decimal scale p, a binary fraction v is
// exactly halfway iff v * 10^p has a single factor of two in its denominator.
// For a coarser-than-integer scale the binary spacing would be too small
// for both neighbors to round back.
fn round_even(abs: f64, places: i32, digits: &mut String) {
    let bits = abs.to_bits();
    let exponent = (bits >> 52) as i32;
    if places < 0 || exponent == 0 {
        return;
    }
    let significand = (bits & ((1 << 52) - 1)) | (1 << 52);
    if exponent - 1075 + significand.trailing_zeros() as i32 + places != -1 {
        return;
    }
    let last = digits.as_bytes()[digits.len() - 1];
    if last & 1 == 0 {
        return;
    }
    digits.pop();
    digits.push(char::from(last - 1));
    // At a power of two the lower midpoint lies closer than the upper
    // midpoint. The lower decimal may fall outside the rounding interval.
    if significand.is_power_of_two() && format!("{digits}e-{places}").parse::<f64>() != Ok(abs) {
        digits.pop();
        digits.push(char::from(last));
    }
}

#[cfg(test)]
mod tests {
    use super::{js_f64_to_exponential, js_f64_to_fixed, js_f64_to_precision, js_f64_to_string};

    #[test]
    fn halfway_decimal_prefers_even_only_when_it_round_trips() {
        // The inputs must be exact. Miri can perturb powi by one ULP,
        // which at 2^50 is the entire distance to the first test value.
        let two_to_50 = (1_u64 << 50) as f64;
        for (n, expected) in [
            (two_to_50 + 0.25, "1125899906842624.2"),
            (two_to_50 + 0.75, "1125899906842624.8"),
            (1.0 / (1_u64 << 24) as f64, "5.960464477539063e-8"),
            (1.0 / (1_u64 << 25) as f64, "2.9802322387695312e-8"),
        ] {
            assert_eq!(js_f64_to_string(n), expected);
            assert_eq!(js_f64_to_string(-n), format!("-{expected}"));
            assert_eq!(expected.parse::<f64>(), Ok(n));
        }
    }

    // Expected output from Node.
    #[test]
    fn exact_ties_round_away_from_zero() {
        for (n, precision, expected) in [
            (1.25, 2, "1.3"),
            (1.75, 2, "1.8"),
            (2.5, 1, "3"),
            (9.5, 1, "1e+1"),
            (0.125, 2, "0.13"),
            (0.000_030_517_578_125, 10, "0.00003051757813"),
            (25.0, 1, "3e+1"),
            (1_250.0, 2, "1.3e+3"),
            (2_500_000_000_000_000_000_000.0, 1, "3e+21"),
            // Not ties: the binary value is just below or above the decimal one.
            (1.005, 3, "1.00"),
            (1.45, 2, "1.4"),
            (8.345, 3, "8.35"),
        ] {
            assert_eq!(js_f64_to_precision(n, precision), expected);
            assert_eq!(js_f64_to_precision(-n, precision), format!("-{expected}"));
            assert_eq!(
                js_f64_to_exponential(n, Some(precision - 1)).parse::<f64>(),
                expected.parse()
            );
        }

        for (n, places, expected) in [
            (0.0, 2, "0.00"),
            (-0.0, 2, "0.00"),
            (-0.001, 2, "-0.00"),
            (0.5, 0, "1"),
            (2.5, 0, "3"),
            (0.125, 2, "0.13"),
            (1.005, 2, "1.00"),
        ] {
            assert_eq!(js_f64_to_fixed(n, places), expected);
        }
    }

    #[test]
    fn precision_selects_fixed_or_exponential_notation() {
        for (n, precision, expected) in [
            (0.0, 1, "0"),
            (-0.0, 3, "0.00"),
            (123.456, 3, "123"),
            (123.456, 2, "1.2e+2"),
            (99.99, 3, "100"),
            (999.9, 3, "1.00e+3"),
            (0.000_001_234, 2, "0.0000012"),
            (0.000_000_123_4, 2, "1.2e-7"),
        ] {
            assert_eq!(js_f64_to_precision(n, precision), expected);
        }
        assert_eq!(js_f64_to_exponential(0.0, Some(2)), "0.00e+0");
        assert_eq!(js_f64_to_exponential(-1234.5, Some(0)), "-1e+3");
        assert_eq!(js_f64_to_exponential(1234.5, None), "1.2345e+3");
    }

    // The digits after the last one start with 49999, so an earlier rounding would give a 9.
    #[test]
    fn long_output_is_rounded_once() {
        let n = 8.113_339_374_077_586e-156;
        assert!(js_f64_to_exponential(n, Some(99)).ends_with("3789008e-156"));
        assert!(js_f64_to_precision(n, 100).ends_with("3789008e-156"));
    }
}
