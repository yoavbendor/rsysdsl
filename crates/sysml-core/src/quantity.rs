//! `#![no_std]` typed physical quantity values with explicit unit annotations.

use core::cmp::Ordering;
use core::fmt;
use core::ops::{Add, Div, Mul, Sub};

use crate::units::convert;

/// A scalar physical measurement carrying its SysML v2 unit symbol (e.g. `"kg"`, `"m/s"`, `"N"`).
///
/// Two of them are compared and added as what they measure: `1 kN` is more than `2 N`, and
/// `1 kg + 500 g` is `1.5 kg`. A quantity without a unit takes that of the other one. Those that no
/// factor converts (`kg` and `s`, `°C` and `K`) are neither equal, less nor more, and adding them
/// panics.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Quantity<T = f64> {
    pub value: T,
    pub unit: &'static str,
}

impl<T> Quantity<T> {
    pub const fn new(value: T, unit: &'static str) -> Self {
        Self { value, unit }
    }
}

impl Quantity<f64> {
    pub const fn kg(value: f64) -> Self {
        Self::new(value, "kg")
    }

    pub const fn m(value: f64) -> Self {
        Self::new(value, "m")
    }

    pub const fn m_per_s(value: f64) -> Self {
        Self::new(value, "m/s")
    }

    pub const fn newtons(value: f64) -> Self {
        Self::new(value, "N")
    }

    pub const fn kn(value: f64) -> Self {
        Self::new(value, "kN")
    }

    pub const fn watts(value: f64) -> Self {
        Self::new(value, "W")
    }

    pub const fn seconds(value: f64) -> Self {
        Self::new(value, "s")
    }

    pub const fn percent(value: f64) -> Self {
        Self::new(value, "%")
    }

    pub const fn per_hour(value: f64) -> Self {
        Self::new(value, "1/h")
    }

    pub const fn value(self) -> f64 {
        self.value
    }
}

impl Default for Quantity<f64> {
    fn default() -> Self {
        Self {
            value: 0.0,
            unit: "",
        }
    }
}

impl fmt::Display for Quantity<f64> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.unit.is_empty() {
            write!(f, "{}", self.value)
        } else {
            write!(f, "{} [{}]", self.value, self.unit)
        }
    }
}

impl Quantity<f64> {
    /// Both values in one unit, and that unit.
    fn with(self, rhs: Self) -> Option<(f64, f64, &'static str)> {
        if rhs.unit.is_empty() {
            return Some((self.value, rhs.value, self.unit));
        }
        if self.unit.is_empty() {
            return Some((self.value, rhs.value, rhs.unit));
        }
        Some((
            self.value,
            convert(rhs.value, rhs.unit, self.unit)?,
            self.unit,
        ))
    }

    fn sum_of(self, rhs: Self, op: fn(f64, f64) -> f64) -> Self {
        match self.with(rhs) {
            Some((a, b, unit)) => Self::new(op(a, b), unit),
            None => panic!("`{self}` and `{rhs}` do not add up: no factor converts the units"),
        }
    }
}

impl PartialEq for Quantity<f64> {
    fn eq(&self, rhs: &Self) -> bool {
        self.with(*rhs).is_some_and(|(a, b, _)| a == b)
    }
}

impl PartialOrd for Quantity<f64> {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> {
        let (a, b, _) = self.with(*rhs)?;
        a.partial_cmp(&b)
    }
}

impl Add for Quantity<f64> {
    type Output = Self;

    fn add(self, rhs: Self) -> Self::Output {
        self.sum_of(rhs, |a, b| a + b)
    }
}

impl Sub for Quantity<f64> {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self::Output {
        self.sum_of(rhs, |a, b| a - b)
    }
}

impl Mul<f64> for Quantity<f64> {
    type Output = Self;

    fn mul(self, rhs: f64) -> Self::Output {
        Self {
            value: self.value * rhs,
            unit: self.unit,
        }
    }
}

impl Div<f64> for Quantity<f64> {
    type Output = Self;

    fn div(self, rhs: f64) -> Self::Output {
        Self {
            value: self.value / rhs,
            unit: self.unit,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn q(value: f64, unit: &'static str) -> Quantity {
        Quantity::new(value, unit)
    }

    #[test]
    fn value_is_the_number_as_given() {
        assert_eq!(q(2.5, "km").value(), 2.5);
    }

    #[test]
    fn each_shorthand_has_a_unit_of_the_table() {
        type Q = Quantity;
        let force = Q::newtons(1.0) + Q::kn(1.0);
        assert_eq!((force.value, force.unit), (1001.0, "N"));
        assert_eq!(Q::per_hour(3600.0), q(1.0, "1/s"));
        assert_eq!(Q::m_per_s(1.0), q(3.6, "km/h"));
    }

    #[test]
    fn compares_what_is_measured() {
        assert!(q(2.0, "N") < q(1.0, "kN"));
        assert!(q(500.0, "g") < q(1.0, "kg"));
        assert_eq!(q(1.0, "kW"), q(1000.0, "J/s"));
        assert_eq!(q(3.0, ""), q(3.0, "kg"));
        assert_ne!(q(1.0, "kg"), q(1.0, "s"));
        assert_eq!(q(1.0, "kg").partial_cmp(&q(1.0, "s")), None);
        assert_eq!(q(20.0, "°C").partial_cmp(&q(290.0, "K")), None);
    }

    #[test]
    fn calculates_in_the_unit_of_the_first() {
        let sum = q(1.0, "kg") + q(500.0, "g");
        assert_eq!((sum.value, sum.unit), (1.5, "kg"));
        let left = q(500.0, "g") - q(0.25, "kg");
        assert_eq!((left.value, left.unit), (250.0, "g"));
        assert_eq!((q(1.0, "") + q(2.0, "s")).unit, "s");
        assert_eq!((q(6.0, "m") / 2.0).value, 3.0);
        assert_eq!((q(6.0, "m") * 2.0).value, 12.0);
    }

    #[test]
    #[should_panic(expected = "`1 [kg]` and `1 [s]` do not add up")]
    fn mass_and_time_do_not_add_up() {
        let _ = q(1.0, "kg") + q(1.0, "s");
    }
}
