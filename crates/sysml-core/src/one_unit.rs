//! Two values in one unit. The macros put [`InUnit`] around the right side of a sum, a comparison or
//! an assignment: `body_kg + payload_g` adds kilograms, as it does in SysML.
//!
//! The compiler finds the factor. Where the units are the same nothing is left of it in the program;
//! where no factor leads from one to the other, the model does not compile.

use crate::units::{rescale, unit_mismatch, DimVal, MsgBuf};
use crate::Quantity;

/// How a number gets from one unit into another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Conversion {
    from: f64,
    to: f64,
    /// The name of the unit it is in then, if it has one.
    unit: &'static str,
}

impl Conversion {
    /// From a unit of `from` base units into one of `to`.
    pub const fn by_scale(from: f64, to: f64, unit: &'static str) -> Self {
        Self { from, to, unit }
    }

    /// From the unit of the right side of `op` into that of the left. A compile error if there is
    /// no way.
    pub const fn between(
        op: &str,
        left: &str,
        to: DimVal<'static>,
        right: &str,
        from: DimVal<'static>,
    ) -> Self {
        if let Some(message) = unit_mismatch(op, left, to, right, from) {
            panic!("{}", message.as_str());
        }
        match (from.unit.scale, to.unit.scale) {
            (Some(a), Some(b)) if !to.same_scale(from) => Self::by_scale(a, b, to.label),
            _ => Self::by_scale(1.0, 1.0, to.label),
        }
    }

    pub const fn is_needed(self) -> bool {
        self.from != self.to
    }
}

/// The check of a sum, a comparison or an assignment with a number that was passed to a calc or an
/// action. The function does not know in which unit, but the call does: there has to be one unit, for
/// nothing is converted inside.
pub const fn assert_one_unit(
    op: &str,
    left: &str,
    to: DimVal<'static>,
    right: &str,
    from: DimVal<'static>,
) {
    let mismatch = match unit_mismatch(op, left, to, right, from) {
        None if to.same_scale(from) => return,
        None => MsgBuf::new()
            .push("mixed units in `")
            .push(op)
            .push("`: ")
            .push_unit(left, to)
            .push(", but ")
            .push_unit(right, from)
            .push("; a number that is passed is not converted\nhelp: pass it in that unit, or pass the object it belongs to"),
        Some(message) => message,
    };
    panic!("{}", mismatch.as_str());
}

/// A number that a factor can be applied to.
#[diagnostic::on_unimplemented(
    message = "a value of type `{Self}` is not converted to another unit",
    label = "the other side has another unit",
    note = "make it an `f64`, which a factor leaves exact enough, or declare both in one unit"
)]
pub trait Rescales: Copy {
    fn rescaled(self, by: Conversion) -> Self;
}

impl Rescales for f64 {
    #[inline(always)]
    fn rescaled(self, by: Conversion) -> Self {
        rescale(self, by.from, by.to)
    }
}

impl Rescales for f32 {
    #[inline(always)]
    fn rescaled(self, by: Conversion) -> Self {
        rescale(self as f64, by.from, by.to) as f32
    }
}

impl Rescales for Quantity<f64> {
    #[inline(always)]
    fn rescaled(self, by: Conversion) -> Self {
        Quantity::new(self.value.rescaled(by), by.unit)
    }
}

/// `NEEDED`: the two sides are in different units. Only then the type has to allow a conversion.
pub struct InUnit<const NEEDED: bool>;

impl InUnit<false> {
    #[inline(always)]
    pub fn of<T>(value: T, _: Conversion) -> T {
        value
    }

    #[inline(always)]
    pub fn equal<A: PartialEq<B>, B>(left: &A, right: &B, _: Conversion) -> bool {
        left == right
    }
}

impl InUnit<true> {
    #[inline(always)]
    pub fn of<T: Rescales>(value: T, by: Conversion) -> T {
        value.rescaled(by)
    }

    #[inline(always)]
    pub fn equal<T: Rescales + PartialEq>(left: &T, right: &T, by: Conversion) -> bool {
        *left == right.rescaled(by)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn between(to: &'static str, from: &'static str) -> Conversion {
        let (to, from) = (DimVal::from_unit(to), DimVal::from_unit(from));
        Conversion::between("+", "a", to, "b", from)
    }

    #[test]
    fn a_number_goes_into_the_unit_of_the_left_side() {
        let by = between("kg", "g");
        assert!(by.is_needed());
        assert_eq!(300.0_f64.rescaled(by), 0.3);
        assert_eq!(300.0_f32.rescaled(by), 0.3);
        let load = Quantity::new(300.0, "g").rescaled(by);
        assert_eq!((load.value, load.unit), (0.3, "kg"));
        assert_eq!(InUnit::<true>::of(2.0, between("s", "min")), 120.0);
        assert!(InUnit::<true>::equal(&0.3, &300.0, by));
        assert!(!InUnit::<true>::equal(&300.0, &300.0, by));
    }

    #[test]
    fn nothing_happens_in_one_unit() {
        for (to, from) in [
            ("kg", "kg"),
            ("W", "J/s"),
            // Their factors differ in the last digit.
            ("mL", "cm^3"),
            ("°C", "°C"),
            ("", "kg"),
            ("kg", ""),
        ] {
            assert!(!between(to, from).is_needed(), "{from} to {to}");
        }
        assert_eq!(InUnit::<false>::of("text", between("s", "s")), "text");
        assert!(InUnit::<false>::equal(&'a', &'a', between("s", "s")));
        assert!(!InUnit::<false>::equal(&1, &2, between("s", "s")));
    }

    #[test]
    #[should_panic(expected = "no factor converts")]
    fn kelvin_are_no_multiple_of_degrees_celsius() {
        between("°C", "K");
    }
}
