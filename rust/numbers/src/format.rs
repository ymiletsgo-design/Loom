const EXACT_INTEGERS: f64 = 9_007_199_254_740_992.0;

#[inline]
pub fn description(d: f64) -> String {
    if d.is_nan() {
        return "nan".into();
    }
    if d.is_infinite() {
        return if d > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let scientific = format!("{:e}", d.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let mut digits = String::with_capacity(mantissa.len());
    if let Some((whole, fraction)) = mantissa.split_once('.') {
        digits.push_str(whole);
        digits.push_str(fraction);
    } else {
        digits.push_str(mantissa);
    }
    let corrected = round_even_halfway(d, exponent, &mut digits);
    let mut out = String::with_capacity(digits.len() + 8);
    if d.is_sign_negative() {
        out.push('-');
    }
    if d == 0.0 || (exponent >= -4 && d.abs() <= EXACT_INTEGERS) {
        if exponent >= 0 {
            let whole = exponent as usize + 1;
            if digits.len() > whole {
                out.push_str(&digits[..whole]);
                out.push('.');
                out.push_str(&digits[whole..]);
            } else {
                out.push_str(&digits);
                out.extend(std::iter::repeat_n('0', whole - digits.len()));
                out.push_str(".0");
            }
        } else {
            out.push_str("0.");
            out.extend(std::iter::repeat_n('0', (-exponent - 1) as usize));
            out.push_str(&digits);
        }
    } else {
        if corrected {
            out.push_str(&digits[..1]);
            if digits.len() > 1 {
                out.push('.');
                out.push_str(&digits[1..]);
            }
        } else {
            out.push_str(mantissa);
        }
        out.push('e');
        out.push(if exponent < 0 { '-' } else { '+' });
        let magnitude = exponent.unsigned_abs();
        if magnitude < 10 {
            out.push('0');
        }
        out.push_str(&magnitude.to_string());
    }
    out
}

fn round_even_halfway(d: f64, exponent: i32, digits: &mut String) -> bool {
    let Some(last) = digits.as_bytes().last().copied() else {
        return false;
    };
    if last & 1 == 0 || d == 0.0 {
        return false;
    }
    let k = exponent - digits.len() as i32 + 1;
    // A shortest f64 has at most 17 decimal digits. Outside this
    // range the required power of five cannot fit either odd significand.
    if !(-24..=22).contains(&k) {
        return false;
    }
    let bits = d.abs().to_bits();
    let raw_exponent = ((bits >> 52) & 0x7ff) as i32;
    let significand = (bits & ((1u64 << 52) - 1)) | if raw_exponent == 0 { 0 } else { 1u64 << 52 };
    let trailing = significand.trailing_zeros();
    let binary_exponent = raw_exponent.max(1) - 1075 + trailing as i32;
    // At the exact midpoint between decimal n*10^k and (n-1)*10^k,
    // the odd binary significand is (2n-1)*5^k and the power of two is k-1.
    if binary_exponent != k - 1 {
        return false;
    }
    let Some(n) = digits.parse::<u64>().ok() else {
        return false;
    };
    let Some(power) = 5u64.checked_pow(k.unsigned_abs()) else {
        return false;
    };
    let Some(midpoint) = n.checked_mul(2).and_then(|n| n.checked_sub(1)) else {
        return false;
    };
    let odd = significand >> trailing;
    let exact = if k >= 0 {
        midpoint.checked_mul(power) == Some(odd)
    } else {
        odd.checked_mul(power) == Some(midpoint)
    };
    // The rounding interval is symmetric except at powers of two.
    // Rust already selected the upper decimal in this interval; the
    // equally distant lower one rounds back too, except at that boundary.
    if !exact
        || (significand.is_power_of_two()
            && format!("{}e{}", n - 1, k).parse::<f64>().ok() != Some(d.abs()))
    {
        return false;
    }
    digits.pop();
    digits.push(char::from(last - 1));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_shortest_ties_round_to_even() {
        let cases = [
            (0x42770efa312d6280_u64, "1584568406742.1562"),
            (0x42a7885cb30db120_u64, "12937219114712.562"),
            (0x42d221a1545efe08_u64, "79742599527416.12"),
            (0x4300eaafbe6b4992_u64, "595205020281138.2"),
            (0x4315555555555555_u64, "1501199875790165.2"),
            (0xc315555555555555_u64, "-1501199875790165.2"),
        ];
        for (bits, expected) in cases {
            let d = f64::from_bits(bits);
            assert_eq!(description(d), expected);
            assert_eq!(expected.parse::<f64>().unwrap().to_bits(), bits);
        }
    }
}
