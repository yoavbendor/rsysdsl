//! Numbers whose unit is their type, so that rustc refuses a wrong one.
//!
//! ```
//! use sysml_core::measures::*;
//!
//! let delay: Seconds = ms(2.5);
//! assert_eq!(delay, Seconds(0.0025));
//! assert_eq!(delay + us(500.0), ms(3.0));
//! assert_eq!(gbps(1.0), BitsPerSecond(1e9));
//! ```
//!
//! A number without a unit, or in another one, does not compile:
//!
//! ```compile_fail,E0308
//! # use sysml_core::measures::*;
//! let delay: Seconds = 2.5;
//! ```
//! ```compile_fail,E0308
//! # use sysml_core::measures::*;
//! let delay: Seconds = gbps(1.0);
//! ```
//!
//! [`crate::Quantity`] is for units that only the model knows.

use core::fmt;
use core::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub};

/// A function that makes an `M`, with its name.
pub type Maker<M> = (&'static str, fn(f64) -> M);

/// A number whose type says its unit.
pub trait Measure: Copy + 'static {
    /// The unit's SysML symbol.
    const UNIT: &'static str;
    /// The functions that make one, from the largest unit to the smallest.
    const MAKERS: &'static [Maker<Self>];
    fn value(self) -> f64;
}

/// The types of this module with their units, for the macros: they see a type's name only.
pub const UNITS: &[(&str, &str)] = &[
    ("Seconds", Seconds::UNIT),
    ("BitsPerSecond", BitsPerSecond::UNIT),
    ("Bytes", Bytes::UNIT),
    ("Hertz", Hertz::UNIT),
];

/// The type of the SysML library for a value in one of the units of [`UNITS`].
pub fn quantity_type(unit: &str) -> Option<&'static str> {
    Some(match unit {
        "s" => "DurationValue",
        "Hz" => "FrequencyValue",
        "bit/s" => "BinaryDigitRateValue",
        "B" => "StorageCapacityValue",
        _ => return None,
    })
}

/// `$make = / 1e3`: a function for a smaller or larger unit. Dividing by a whole power of ten gives
/// the number closest to the one meant, the same as `2.5e-3` written out; multiplying by `1e-3` does not.
macro_rules! measure {
    ($(#[$doc:meta])* $name:ident($unit:literal) { $($(#[$about:meta])* $make:ident = $op:tt $by:literal;)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Default)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize), serde(transparent))]
        pub struct $name(pub f64);

        impl crate::numbers::Divides for $name {}

        impl crate::ToScalar for $name {
            fn to_scalar(self) -> f64 {
                self.0
            }
        }

        impl Measure for $name {
            const UNIT: &'static str = $unit;
            const MAKERS: &'static [Maker<Self>] =
                &[$((stringify!($make), $make as fn(f64) -> Self)),*];
            fn value(self) -> f64 {
                self.0
            }
        }

        impl $name {
            /// The number alone, for what no unit type can say.
            pub const fn value(self) -> f64 {
                self.0
            }
            pub const fn is_finite(self) -> bool {
                self.0.is_finite()
            }
            pub const fn abs(self) -> Self {
                Self(self.0.abs())
            }
            pub const fn min(self, o: Self) -> Self {
                Self(self.0.min(o.0))
            }
            pub const fn max(self, o: Self) -> Self {
                Self(self.0.max(o.0))
            }
        }

        $($(#[$about])* pub const fn $make(number: f64) -> $name {
            $name(number $op $by)
        })*

        /// The number alone: the text around it says the unit.
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl Add for $name {
            type Output = Self;
            fn add(self, o: Self) -> Self {
                Self(self.0 + o.0)
            }
        }
        impl AddAssign for $name {
            fn add_assign(&mut self, o: Self) {
                self.0 += o.0;
            }
        }
        impl Sub for $name {
            type Output = Self;
            fn sub(self, o: Self) -> Self {
                Self(self.0 - o.0)
            }
        }
        impl Neg for $name {
            type Output = Self;
            fn neg(self) -> Self {
                Self(-self.0)
            }
        }
        impl Mul<f64> for $name {
            type Output = Self;
            fn mul(self, by: f64) -> Self {
                Self(self.0 * by)
            }
        }
        impl Mul<$name> for f64 {
            type Output = $name;
            fn mul(self, m: $name) -> $name {
                $name(self * m.0)
            }
        }
        impl MulAssign<f64> for $name {
            fn mul_assign(&mut self, by: f64) {
                self.0 *= by;
            }
        }
        impl Div<f64> for $name {
            type Output = Self;
            fn div(self, by: f64) -> Self {
                Self(self.0 / by)
            }
        }
        /// How many times the other one it is.
        impl Div for $name {
            type Output = f64;
            fn div(self, o: Self) -> f64 {
                self.0 / o.0
            }
        }
    };
}

measure! {
    /// A time, or a point in time from the start of a run.
    Seconds("s") {
        ms = / 1e3;
        us = / 1e6;
        ns = / 1e9;
    }
}

measure! {
    /// A data rate.
    BitsPerSecond("bit/s") {
        gbps = * 1e9;
        mbps = * 1e6;
        kbps = * 1e3;
    }
}

measure! {
    /// A size.
    Bytes("B") {}
}

/// 1024 bytes.
pub const fn kib(number: f64) -> Bytes {
    Bytes(number * 1024.0)
}

/// 1024 × 1024 bytes.
pub const fn mib(number: f64) -> Bytes {
    Bytes(number * 1_048_576.0)
}

measure! {
    /// How often something happens.
    Hertz("Hz") {}
}

impl Seconds {
    pub const fn as_ns(self) -> f64 {
        self.0 * 1e9
    }
}

impl Bytes {
    pub const fn bits(self) -> f64 {
        self.0 * 8.0
    }
}

impl Hertz {
    /// The time from one to the next.
    pub fn period(self) -> Seconds {
        Seconds(1.0 / self.0)
    }
}

/// How long the bytes take at that rate.
impl Div<BitsPerSecond> for Bytes {
    type Output = Seconds;
    fn div(self, rate: BitsPerSecond) -> Seconds {
        Seconds(self.bits() / rate.0)
    }
}
