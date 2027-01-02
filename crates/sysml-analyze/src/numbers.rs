//! Numbers as a report shows them.

/// `v` without the noise of a calculation: to 6 decimals, a small one to 6 digits (`3E-7` s stay
/// what they are). Less than `1E-12` is nothing.
pub(crate) fn rounded(v: f64) -> f64 {
    if v.abs() < 1e-12 {
        return 0.0;
    }
    if v.abs() >= 0.1 {
        return (v * 1e6).round() / 1e6;
    }
    format!("{v:.5e}").parse().unwrap_or(v)
}

#[cfg(test)]
mod tests {
    use super::rounded;

    #[test]
    fn small_numbers_keep_their_digits() {
        assert_eq!(rounded(2.345_678_912), 2.345_679);
        assert_eq!(rounded(0.1 + 0.2), 0.3);
        assert_eq!(rounded(0.1), 0.1);
        assert_eq!(rounded(-0.012_345_678_9), -0.012_345_7);
        assert_eq!(rounded(3.000_000_4e-7), 3e-7);
        assert_eq!(rounded(1e-12), 1e-12);
        assert_eq!(rounded(-9e-13).to_string(), "0");
        assert!(rounded(f64::NAN).is_nan());
    }
}
