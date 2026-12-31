//! Functions that give the same number on every computer, to the last digit.
//!
//! `f64::ln`, `exp`, `cos` and the like are the operating system's, or the browser's: their last
//! digit differs between processors, and between the command line and a web page. A simulation
//! that uses them can drift apart from the same simulation elsewhere, so simulators and laws use
//! these. `clippy.toml` refuses the others. `sqrt`, `abs`, `floor`, `round` and the four
//! operations are exact by the standard (IEEE 754) and need no replacement.

pub use libm::{
    acos, asin, atan, atan2, cbrt, cos, cosh, exp, expm1, hypot, log as ln, log10, log1p, log2,
    pow, sin, sinh, tan, tanh,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The bits, not the values: the last digit is what differs. The numbers are what every
    /// computer gives, so this test must pass unchanged on each.
    #[test]
    fn the_last_digit_is_the_same_everywhere() {
        let mut all = 0u64;
        for i in 1..20_000u32 {
            let x = f64::from(i) * 0.000_37;
            let (y, unit) = (x + 0.5, x / 7.5);
            let results = [
                (ln(x), y),
                (exp(-x), cos(x)),
                (sin(x), tan(x)),
                (pow(x, y), log10(x)),
                (log2(x), log1p(x)),
                (expm1(x), atan(x)),
                (atan2(x, y), asin(unit)),
                (acos(unit), sinh(x)),
                (cosh(x), tanh(x)),
                (cbrt(x), hypot(x, y)),
            ];
            for (a, b) in results {
                all = (all ^ a.to_bits())
                    .wrapping_mul(0x100_0000_01b3)
                    .rotate_left(7);
                all = (all ^ b.to_bits())
                    .wrapping_mul(0x100_0000_01b3)
                    .rotate_left(7);
            }
        }
        assert_eq!(format!("{all:016x}"), "c8b8c0da2954bda9");
    }
}
