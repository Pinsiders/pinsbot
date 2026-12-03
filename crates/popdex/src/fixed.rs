//! Exact conversions to PopDEX's 18-decimal fixed point. Never via floating point
//! arithmetic: values go through their decimal string.

use alloy_primitives::{I256, U256};

use crate::error::{Error, Result};

const SCALE: u32 = 18;

/// "60000.5" -> 60000500000000000000000. Rejects more than 18 decimals and signs.
pub fn dec_to_u256(s: &str) -> Result<U256> {
    let s = s.trim();
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    if int.is_empty() && frac.is_empty() {
        return Err(Error::Invalid(format!("empty number {s:?}")));
    }
    if !int.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return Err(Error::Invalid(format!("not an unsigned decimal: {s:?}")));
    }
    let frac = frac.trim_end_matches('0');
    if frac.len() > SCALE as usize {
        return Err(Error::Invalid(format!("more than 18 decimals: {s:?}")));
    }
    let digits = format!("{}{}{}", if int.is_empty() { "0" } else { int }, frac, "0".repeat(SCALE as usize - frac.len()));
    U256::from_str_radix(&digits, 10).map_err(|e| Error::Invalid(format!("{s:?}: {e}")))
}

/// A float already rounded to a tick or lot, written with exactly `decimals` places.
pub fn f64_to_u256(x: f64, decimals: usize) -> Result<U256> {
    if !x.is_finite() || x < 0.0 {
        return Err(Error::Invalid(format!("not a finite non-negative number: {x}")));
    }
    dec_to_u256(&format!("{x:.decimals$}"))
}

/// Fixed point back to a decimal string without trailing zeros ("60000.5").
pub fn u256_to_dec(v: U256) -> String {
    let s = v.to_string();
    let s = format!("{s:0>19}");
    let (int, frac) = s.split_at(s.len() - SCALE as usize);
    let frac = frac.trim_end_matches('0');
    if frac.is_empty() { int.to_string() } else { format!("{int}.{frac}") }
}

pub fn i256_to_dec(v: I256) -> String {
    let (sign, abs) = v.into_sign_and_abs();
    let s = u256_to_dec(abs);
    if sign.is_negative() && abs != U256::ZERO { format!("-{s}") } else { s }
}

pub fn i256_to_f64(v: I256) -> f64 {
    i256_to_dec(v).parse().unwrap_or(f64::NAN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_exactly() {
        let v = dec_to_u256("60000.5").unwrap();
        assert_eq!(v.to_string(), "60000500000000000000000");
        assert_eq!(u256_to_dec(v), "60000.5");
        assert_eq!(dec_to_u256("0.0001").unwrap().to_string(), "100000000000000");
        assert_eq!(dec_to_u256(".5").unwrap(), dec_to_u256("0.5").unwrap());
        assert_eq!(f64_to_u256(7256.9, 1).unwrap(), dec_to_u256("7256.9").unwrap());
        assert_eq!(f64_to_u256(0.1 + 0.2, 1).unwrap(), dec_to_u256("0.3").unwrap());
        assert_eq!(u256_to_dec(U256::ZERO), "0");
        assert!(dec_to_u256("-1").is_err() && dec_to_u256("1e5").is_err());
        assert!(dec_to_u256("0.0000000000000000001").is_err());
        assert_eq!(i256_to_dec(I256::try_from(-1_500_000_000_000_000_000i128).unwrap()), "-1.5");
    }
}
