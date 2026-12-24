//! Compile-time checks of `#[sysml::flows(..)]` and `#[sysml::bind(..)]`: both ends exist, and
//! what flows, or is bound, has the same type at both. The functions only check types.

use crate::{Conjugated, Quantity, SysmlPortCore};

/// Something `T` can flow from or to: an item of that type, or a port that has one.
#[diagnostic::on_unimplemented(
    message = "`{T}` does not flow through `{Self}`",
    label = "this end carries no `{T}`",
    note = "an end is an item of the type after `of`, or a port with such an item"
)]
pub trait FlowEnd<T> {}

impl FlowEnd<f64> for f64 {}
impl FlowEnd<i64> for i64 {}
impl FlowEnd<bool> for bool {}
impl FlowEnd<Quantity<f64>> for Quantity<f64> {}
impl<T, P: SysmlPortCore + FlowEnd<T>> FlowEnd<T> for Conjugated<P> {}

pub const fn assert_flow<T, A: FlowEnd<T>, B: FlowEnd<T>>(_from: &A, _to: &B) {}

pub const fn assert_bound<T>(_one: &T, _other: &T) {}

/// One step of a feature path. A conjugated port has the features of its port.
pub struct Step<'a, T>(pub &'a T);

pub trait StepConjugated<'a> {
    type To;
    fn step(&self) -> &'a Self::To;
}

impl<'a, P: SysmlPortCore> StepConjugated<'a> for Step<'a, Conjugated<P>> {
    type To = P;
    fn step(&self) -> &'a P {
        unreachable!("only for type checks")
    }
}

pub trait StepAny<'a> {
    type To;
    fn step(&self) -> &'a Self::To;
}

impl<'a, T> StepAny<'a> for &Step<'a, T> {
    type To = T;
    fn step(&self) -> &'a T {
        self.0
    }
}
