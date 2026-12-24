//! Numbers in the bodies of `#[sysml::calc]` and `#[sysml::action]` functions mean the same in Rust
//! and in SysML. Rust drops the rest of a division of whole numbers (`7 / 2` is 3) and changes a
//! number that does not fit the type of a cast; in SysML `7 / 2` is 3.5 and there are no casts. The
//! macros put the functions of this module around the operands, and the compiler refuses the rest.

use crate::Quantity;

/// A number that a division does not cut.
#[diagnostic::on_unimplemented(
    message = "a whole number is divided: Rust drops the rest (7 / 2 is 3), SysML does not (3.5)",
    label = "this is `{Self}`",
    note = "write `a as f64 / b as f64`; to drop the rest, `(a as f64 / b as f64).floor() as u32`"
)]
pub trait Divides {}

impl Divides for f64 {}
impl Divides for f32 {}
impl Divides for Quantity<f64> {}

#[doc(hidden)]
#[inline(always)]
pub const fn divides<T: Divides + Copy>(number: T) -> T {
    number
}

/// A number type of which every value is also one of `T`.
#[diagnostic::on_unimplemented(
    message = "a cast from `{Self}` to `{T}` can change the number, and SysML has no casts",
    label = "`{Self}` as `{T}`",
    note = "write `x.floor() as u32` or `x.round() as u32`; between whole numbers use one type"
)]
pub trait FitsInto<T> {}

macro_rules! fits {
    ($($from:ty => $($to:ty)*;)*) => { $($(impl FitsInto<$to> for $from {})*)* };
}

// `f64` holds whole numbers exactly up to 2^53: more than any count or time in ns of a model.
fits! {
    u8 => u8 u16 u32 u64 usize i16 i32 i64 isize f32 f64;
    u16 => u16 u32 u64 usize i32 i64 f32 f64;
    u32 => u32 u64 usize i64 f64;
    u64 => u64 f64;
    usize => usize u64 f64;
    i8 => i8 i16 i32 i64 isize f32 f64;
    i16 => i16 i32 i64 isize f32 f64;
    i32 => i32 i64 isize f64;
    i64 => i64 f64;
    isize => isize i64 f64;
    f32 => f32 f64;
    f64 => f64;
}

#[doc(hidden)]
#[inline(always)]
pub const fn fits<N: FitsInto<T> + Copy, T>(number: N) -> N {
    number
}
