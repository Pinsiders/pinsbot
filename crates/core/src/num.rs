//! Number helpers that match Python's semantics exactly, so prices and sizes computed
//! here are bit-identical to the reference implementation.

/// Decimal places of a step such as a tick or lot (`f"{step:.12f}".rstrip("0")`).
pub fn decimals(step: f64) -> usize {
    let s = format!("{step:.12}");
    let s = s.trim_end_matches('0');
    s.split_once('.').map_or(0, |(_, frac)| frac.len())
}

/// Python's `round(x, d)`: correctly rounded on the exact binary value, ties to even.
/// Rust's precision formatting rounds the same way, so format and parse back.
pub fn round_dp(x: f64, d: usize) -> f64 {
    format!("{x:.d$}").parse().unwrap_or(x)
}

/// Round down to a multiple of `step` (with the reference's 1e-9 tolerance).
pub fn floor_to(x: f64, step: f64) -> f64 {
    round_dp((x / step + 1e-9).floor() * step, decimals(step))
}

/// Round up to a multiple of `step` (with the reference's 1e-9 tolerance).
pub fn ceil_to(x: f64, step: f64) -> f64 {
    round_dp((x / step - 1e-9).ceil() * step, decimals(step))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_matches_python() {
        assert_eq!(decimals(1.0), 0);
        assert_eq!(decimals(0.1), 1);
        assert_eq!(decimals(0.0001), 4);
        assert_eq!(floor_to(7256.94, 0.1), 7256.9);
        assert_eq!(ceil_to(7256.91, 0.1), 7257.0);
        assert_eq!(round_dp(0.25, 1), 0.2); // ties to even, like Python
        assert_eq!(floor_to(100.0, 1.0), 100.0);
    }
}
