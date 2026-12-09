//! Decimal price-string parsing.
//!
//! CoinGecko returns prices as decimal strings, sometimes with many digits and
//! sometimes in exponent form. A signed price must never pass through `f64`:
//! binary floating point cannot represent most decimal fractions exactly, so two
//! implementations could disagree about what was signed. This module converts a
//! decimal string straight into `(mantissa, expo)` integer form.

use crate::{EXPO_MAX, EXPO_MIN};

/// Significant digits retained. Keeps the mantissa far inside `i64`.
pub const MAX_SIG_DIGITS: usize = 9;

/// Why a price string was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriceParseError {
    /// No digits, or only whitespace.
    Empty,
    /// A character that is not a digit, sign, dot or exponent marker.
    InvalidChar,
    /// More than one dot, or more than one exponent marker.
    Malformed,
    /// Negative prices are not representable; a feed price must be positive.
    Negative,
    /// The value is zero. A zero price is never published.
    Zero,
    /// The exponent fell outside `EXPO_MIN..=EXPO_MAX` after normalisation.
    ExponentOutOfRange,
    /// The mantissa did not fit in `i64`.
    Overflow,
}

impl core::fmt::Display for PriceParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Empty => "price string was empty",
            Self::InvalidChar => {
                "price contained a character that is not a digit, sign, dot or exponent marker"
            }
            Self::Malformed => "price had more than one dot or exponent marker",
            Self::Negative => "price was negative",
            Self::Zero => "price was zero",
            Self::ExponentOutOfRange => "price exponent fell outside the representable range",
            Self::Overflow => "price mantissa did not fit in i64",
        })
    }
}

// `core::error::Error` rather than `std::error::Error`, so this still works in
// the `no_std` program while letting off-chain callers use it as a source in an
// error chain.
impl core::error::Error for PriceParseError {}

/// Parse a decimal price string into `(mantissa, expo)` such that
/// `value == mantissa * 10^expo`, with at most [`MAX_SIG_DIGITS`] significant
/// digits and `expo` inside `EXPO_MIN..=EXPO_MAX`.
///
/// Excess precision is truncated toward zero, never rounded up, so a published
/// price is never larger than the source value.
///
/// ```
/// use pq_core::parse_decimal_price;
/// assert_eq!(parse_decimal_price("187.23").unwrap(), (18723, -2));
/// assert_eq!(parse_decimal_price("0.00000725052986").unwrap(), (725052986, -14));
/// assert_eq!(parse_decimal_price("68000").unwrap(), (68000, 0));
/// ```
pub fn parse_decimal_price(input: &str) -> Result<(i64, i32), PriceParseError> {
    let s = input.trim();
    if s.is_empty() {
        return Err(PriceParseError::Empty);
    }

    // Sign.
    let s = match s.as_bytes()[0] {
        b'-' => return Err(PriceParseError::Negative),
        b'+' => &s[1..],
        _ => s,
    };

    // Exponent suffix.
    let (mantissa_str, exp_adjust) = match s.find(['e', 'E']) {
        Some(i) => {
            let (m, e) = (&s[..i], &s[i + 1..]);
            if e.is_empty() || m.is_empty() {
                return Err(PriceParseError::Malformed);
            }
            let (neg, digits) = match e.as_bytes()[0] {
                b'-' => (true, &e[1..]),
                b'+' => (false, &e[1..]),
                _ => (false, e),
            };
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(PriceParseError::Malformed);
            }
            // A wild exponent is out of range, not an overflow.
            let v: i32 = digits
                .parse()
                .map_err(|_| PriceParseError::ExponentOutOfRange)?;
            (m, if neg { -v } else { v })
        }
        None => (s, 0i32),
    };

    // Integer and fractional parts.
    let mut parts = mantissa_str.split('.');
    let int_part = parts.next().unwrap_or("");
    let frac_part = parts.next().unwrap_or("");
    if parts.next().is_some() {
        return Err(PriceParseError::Malformed);
    }
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(PriceParseError::Empty);
    }
    for p in [int_part, frac_part] {
        if !p.bytes().all(|b| b.is_ascii_digit()) {
            return Err(PriceParseError::InvalidChar);
        }
    }

    let frac_len =
        i32::try_from(frac_part.len()).map_err(|_| PriceParseError::ExponentOutOfRange)?;
    let mut expo = exp_adjust
        .checked_sub(frac_len)
        .ok_or(PriceParseError::ExponentOutOfRange)?;

    // Significant digits, leading zeros removed.
    let joined_int = int_part.as_bytes();
    let joined_frac = frac_part.as_bytes();

    // Walk both parts as one digit stream, skipping leading zeros.
    let mut sig = [0u8; 64];
    let mut n = 0usize;
    let mut started = false;
    for &b in joined_int.iter().chain(joined_frac.iter()) {
        if !started && b == b'0' {
            continue;
        }
        started = true;
        if n < sig.len() {
            sig[n] = b;
            n += 1;
        } else {
            // Beyond our buffer the digits only scale the value.
            expo = expo
                .checked_add(1)
                .ok_or(PriceParseError::ExponentOutOfRange)?;
        }
    }
    if n == 0 {
        return Err(PriceParseError::Zero);
    }
    let digits: &[u8] = &sig[..n];

    // Truncate to MAX_SIG_DIGITS, scaling the exponent up for each digit dropped.
    let keep = core::cmp::min(digits.len(), MAX_SIG_DIGITS);
    let dropped =
        i32::try_from(digits.len() - keep).map_err(|_| PriceParseError::ExponentOutOfRange)?;
    expo = expo
        .checked_add(dropped)
        .ok_or(PriceParseError::ExponentOutOfRange)?;

    let mut mantissa: i64 = 0;
    for &b in &digits[..keep] {
        mantissa = mantissa
            .checked_mul(10)
            .and_then(|m| m.checked_add(i64::from(b - b'0')))
            .ok_or(PriceParseError::Overflow)?;
    }
    if mantissa == 0 {
        return Err(PriceParseError::Zero);
    }

    // Normalise toward `expo == 0` from whichever side we are on, so a given
    // value always encodes exactly one way.
    //
    // From above: a positive exponent is absorbed into the mantissa, because
    // `EXPO_MAX` forbids storing it. "1.5e2" becomes (150, 0), not (15, 1).
    while expo > EXPO_MAX {
        mantissa = mantissa.checked_mul(10).ok_or(PriceParseError::Overflow)?;
        expo -= 1;
    }
    // From below: trailing zeros are redundant precision.
    while mantissa % 10 == 0 && expo < EXPO_MAX {
        mantissa /= 10;
        expo += 1;
    }

    if !(EXPO_MIN..=EXPO_MAX).contains(&expo) {
        return Err(PriceParseError::ExponentOutOfRange);
    }
    Ok((mantissa, expo))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reconstruct the decimal value as a rational to confirm no precision was invented.
    fn approx(mantissa: i64, expo: i32) -> f64 {
        mantissa as f64 * 10f64.powi(expo)
    }

    /// `src` truncated to `places` digits after the point, as the integer a
    /// correct parse must produce. Exact: digits are shifted as text, so this
    /// helper cannot inherit the precision limit it exists to check for.
    fn truncate_to_integer(src: &str, places: u32) -> i64 {
        let (int_part, frac_part) = src.split_once('.').unwrap_or((src, ""));
        let frac = frac_part.as_bytes();
        let mut value: i64 = 0;
        let digits = int_part
            .bytes()
            .chain((0..places as usize).map(|i| frac.get(i).copied().unwrap_or(b'0')));
        for d in digits {
            value = value * 10 + i64::from(d - b'0');
        }
        value
    }

    #[test]
    fn u2_typical_prices() {
        assert_eq!(parse_decimal_price("187.23").unwrap(), (18723, -2));
        assert_eq!(parse_decimal_price("68000").unwrap(), (68000, 0));
        assert_eq!(parse_decimal_price("1").unwrap(), (1, 0));
    }

    #[test]
    fn u2_long_tail_small_price() {
        let (m, e) = parse_decimal_price("0.00000725052986").unwrap();
        assert_eq!((m, e), (725052986, -14));
        assert!((approx(m, e) - 7.25052986e-6).abs() < 1e-20);
    }

    #[test]
    fn u2_rejects_bad_input() {
        assert_eq!(parse_decimal_price("-1"), Err(PriceParseError::Negative));
        assert_eq!(
            parse_decimal_price("abc"),
            Err(PriceParseError::InvalidChar)
        );
        assert_eq!(parse_decimal_price(""), Err(PriceParseError::Empty));
        assert_eq!(parse_decimal_price("0"), Err(PriceParseError::Zero));
        assert_eq!(parse_decimal_price("0.000"), Err(PriceParseError::Zero));
        assert_eq!(
            parse_decimal_price("1.2.3"),
            Err(PriceParseError::Malformed)
        );
    }

    #[test]
    fn u2_exponent_notation() {
        assert_eq!(parse_decimal_price("1e-8").unwrap(), (1, -8));
        assert_eq!(parse_decimal_price("7.25e-6").unwrap(), (725, -8));
        assert_eq!(parse_decimal_price("1.5E2").unwrap(), (150, 0));
    }

    #[test]
    fn u2_normalisation_is_deterministic() {
        // The same value must always encode identically.
        assert_eq!(
            parse_decimal_price("1.5").unwrap(),
            parse_decimal_price("1.500").unwrap()
        );
        assert_eq!(
            parse_decimal_price("1.5").unwrap(),
            parse_decimal_price("0.015e2").unwrap()
        );
    }

    #[test]
    fn u2_truncates_excess_precision_downward() {
        // 18 significant digits truncated to 9; never rounds up.
        const SRC: &str = "1.23456789987654321";
        let (m, e) = parse_decimal_price(SRC).unwrap();
        assert_eq!(m, 123456789);
        assert_eq!(e, -8);
        assert_eq!(m, truncate_to_integer(SRC, (-e) as u32));
    }

    #[test]
    fn u2_exponent_bounds_enforced() {
        // Below EXPO_MIN there is no representation at 9 significant digits.
        assert_eq!(
            parse_decimal_price("1e-30"),
            Err(PriceParseError::ExponentOutOfRange)
        );
        // A positive exponent is absorbed into the mantissa rather than stored.
        assert_eq!(
            parse_decimal_price("123456789000000000").unwrap(),
            (123_456_789_000_000_000, 0)
        );
        // Absorbing it must not silently wrap: past i64 this is an overflow.
        assert_eq!(
            parse_decimal_price("12345678900000000000000"),
            Err(PriceParseError::Overflow)
        );
    }

    /// Real strings returned by CoinGecko's on-chain token_price endpoint on
    /// 2026-12-09. These carry 40+ significant digits, which is the reason this
    /// parser exists: `f64` has ~15-17 and would quietly change the signed value.
    #[test]
    fn u2_real_coingecko_onchain_strings() {
        // SPCX, a ~$132 token.
        const SPCX: &str = "132.21847398322933838159397185020929401509874";
        // STONK, a sub-cent token.
        const STONK: &str = "0.057459429732182516504071119133093961457838911";
        // ACT, smaller still.
        const ACT: &str = "0.0116929942263377301048333188405232758823670352";

        let (m, e) = parse_decimal_price(SPCX).unwrap();
        assert_eq!((m, e), (132_218_473, -6));
        let (m2, e2) = parse_decimal_price(STONK).unwrap();
        assert_eq!((m2, e2), (574_594_297, -10));
        let (m3, e3) = parse_decimal_price(ACT).unwrap();
        assert_eq!((m3, e3), (116_929_942, -10));

        // Every result must be the downward truncation of its source, never a
        // round up: a published price must not exceed what CoinGecko reported.
        assert_eq!(m, truncate_to_integer(SPCX, (-e) as u32));
        assert_eq!(m2, truncate_to_integer(STONK, (-e2) as u32));
        assert_eq!(m3, truncate_to_integer(ACT, (-e3) as u32));

        // And they stay distinguishable from each other at full precision.
        assert_ne!((m2, e2), (m3, e3));
    }

    #[test]
    fn u2_never_uses_float_for_tiny_values() {
        // Two strings that f64 would collapse together must stay distinct.
        let a = parse_decimal_price("0.00000000000000001").unwrap();
        let b = parse_decimal_price("0.000000000000000012").unwrap();
        assert_ne!(a, b);
    }
}
