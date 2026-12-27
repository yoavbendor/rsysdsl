//! `#![no_std]` zero-allocation compile-time MBSE contract traits.

use core::fmt;
use core::marker::PhantomData;

use crate::quantity::Quantity;

/// Zero-alloc compile-time marker trait for SysML `part def` types.
pub trait SysmlPartCore: 'static {
    const SYSML_NAME: &'static str;
}

/// Zero-alloc compile-time marker trait for SysML `port def` types.
pub trait SysmlPortCore: 'static {
    type Conjugate: SysmlPortCore;
    const SYSML_NAME: &'static str;
    const IS_CONJUGATED: bool = false;
}

/// Conjugated port wrapper representing `~P` in SysML v2.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Conjugated<P: SysmlPortCore>(pub PhantomData<P>);

impl<P: SysmlPortCore> Conjugated<P> {
    pub const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<P: SysmlPortCore> SysmlPortCore for Conjugated<P> {
    type Conjugate = P;
    const SYSML_NAME: &'static str = P::SYSML_NAME;
    const IS_CONJUGATED: bool = !P::IS_CONJUGATED;
}

/// Compile-time port compatibility relation.
pub trait PortConnectable<Other: SysmlPortCore>: SysmlPortCore {}

/// Marker trait for symmetric ports whose items are all bidirectional (`inout`).
pub trait SymmetricPort: SysmlPortCore {}

impl<P: SysmlPortCore> PortConnectable<P> for Conjugated<P> {}
impl<P: SymmetricPort> PortConnectable<Conjugated<P>> for Conjugated<P> {}

/// Zero-alloc compile-time marker trait for SysML `interface def` types.
pub trait SysmlInterfaceCore: 'static {
    type EndA: SysmlPortCore;
    type EndB: SysmlPortCore;
    const SYSML_NAME: &'static str;
    /// `false` for an abstract classification interface that declares no `end` ports
    /// (its `EndA`/`EndB` are [`NoInterfaceEnds`]). Concrete specializations must declare ends.
    const HAS_ENDS: bool = true;
}

/// Placeholder end type of an abstract `#[sysml::interface(abstract)]` that declares no `end`
/// fields (a pure taxonomy base). It connects to nothing, so such an interface can only be
/// used through a specialization that declares its own two `#[sysml::end]` ports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct NoInterfaceEnds;

impl SysmlPortCore for NoInterfaceEnds {
    type Conjugate = NoInterfaceEnds;
    const SYSML_NAME: &'static str = "NoInterfaceEnds";
}

/// Zero-alloc compile-time marker trait for SysML `item def` types.
/// The SysML names of the fields of a modeled struct that do not follow from their Rust names.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not modeled",
    label = "its fields have no meaning in SysML",
    note = "make it a #[sysml::part], #[sysml::item], #[sysml::port] or #[sysml::data]"
)]
pub trait FieldNames {
    /// The name that would follow, and the real one.
    const RENAMED: &'static [(&'static str, &'static str)];
    /// The fields that are in a unit.
    const UNITS: &'static [UnitOfField];
    /// The fields that are one part or port, whose own fields can be named too.
    const PARTS: &'static [PartField];
    const ALL: Fields = Fields {
        renamed: Self::RENAMED,
        units: Self::UNITS,
        parts: Self::PARTS,
    };
}

/// What [`FieldNames`] says of one type, to look up a path such as `servo.settings.kp`.
pub struct Fields {
    pub renamed: &'static [(&'static str, &'static str)],
    pub units: &'static [UnitOfField],
    pub parts: &'static [PartField],
}

/// A field that holds a part or a port.
pub struct PartField {
    /// Its name in Rust, the SysML name that follows from it, and the real one.
    pub field: &'static str,
    pub written: &'static str,
    pub sysml: &'static str,
    pub fields: &'static Fields,
}

/// A field that has a unit in the model.
pub struct UnitOfField {
    pub field: &'static str,
    pub sysml: &'static str,
    pub unit: &'static str,
    /// SysML has it as a quantity (`:> ISQ::duration`), not as a number with a note of its unit.
    pub is_quantity: bool,
}

/// The unit of the field at `path`, or `""`.
#[doc(hidden)]
pub const fn unit_at(mut of: &Fields, path: &[&str]) -> &'static str {
    let mut at = 0;
    while at + 1 < path.len() {
        let mut i = 0;
        while i < of.parts.len() && !const_str_eq(of.parts[i].field, path[at]) {
            i += 1;
        }
        if i == of.parts.len() {
            return "";
        }
        of = of.parts[i].fields;
        at += 1;
    }
    unit_of(of.units, path[at])
}

/// The unit of `field`, or `""`.
const fn unit_of(units: &[UnitOfField], field: &str) -> &'static str {
    let mut i = 0;
    while i < units.len() {
        if const_str_eq(units[i].field, field) {
            return units[i].unit;
        }
        i += 1;
    }
    ""
}

pub trait SysmlItemCore: 'static {
    const SYSML_NAME: &'static str;
}

/// Zero-alloc compile-time marker trait for SysML `enum def` types.
pub trait SysmlEnumCore: 'static {
    const SYSML_NAME: &'static str;
}

/// The fallback of an enum value's label: a type that `#[sysml::enum_def]` did not make (so has no inherent
/// `__sysml_label`) has none, and its value keeps the name the attribute macro derived.
#[doc(hidden)]
pub trait SysmlEnumLabelFallback {
    fn __sysml_label(&self) -> Option<&'static str> {
        None
    }
}
impl<T: ?Sized> SysmlEnumLabelFallback for T {}

/// Zero-alloc compile-time marker trait for SysML `action def` types.
pub trait SysmlActionCore: 'static {
    const SYSML_NAME: &'static str;
}

/// Zero-alloc compile-time marker trait for SysML `state def` types.
pub trait SysmlStateCore: 'static {
    const SYSML_NAME: &'static str;
}

/// Default subject marker for requirements that do not declare a typed `#[sysml::subject(ty = Part)]`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct AnySubject;

/// Compile-time witness that part `Self` satisfies a requirement whose subject is `S`
/// (`Self` is `S`, directly specializes `S`, or `S` is `AnySubject`).
#[diagnostic::on_unimplemented(
    message = "part `{Self}` cannot satisfy requirement with subject `{S}`",
    label = "`{Self}` neither is `{S}` nor directly specializes `{S}`",
    note = "satisfy this requirement on `{S}` (or a direct specialization of `{S}`), or delegate with `by = \"child_path\"` on an owning assembly"
)]
pub trait SatisfiesSubject<S: ?Sized> {}

impl<T: SysmlPartCore> SatisfiesSubject<AnySubject> for T {}

pub const fn assert_satisfies_subject<P: SatisfiesSubject<S>, S: ?Sized>() {}

/// Zero-alloc compile-time marker trait for SysML `requirement def` types.
pub trait SysmlRequirementCore: 'static {
    type Subject: ?Sized;
    const REQ_ID: &'static str;
    const SYSML_NAME: &'static str;
    /// How binding the requirement is: `required` (default), `goal`, `option`, `assumption` or `info`.
    const STRENGTH: &'static str = "required";
    /// Whether it is a requirement of its own (`requirement r : R;`), not a definition.
    const IS_USAGE: bool = false;
}

/// Zero-alloc compile-time marker trait for SysML `verification def` types.
pub trait SysmlVerificationCore: 'static {
    const SYSML_NAME: &'static str;
}

/// Executable requirement evaluation generated from `#[sysml::require_constraint(...)]`.
/// Works identically in `#![no_std]` bare-metal firmware and host simulation runners!
pub trait EvaluableRequirement: SysmlRequirementCore {
    fn evaluate(&self) -> bool;

    /// Returns `true` when every compiled `#[sysml::assume_constraint(...)]` holds.
    /// Defaults to `true` when a requirement declares no compiled assumptions.
    fn assumptions_met(&self) -> bool {
        true
    }

    /// Returns `true` when every `#[sysml::attr(..., evidence)]` field has been
    /// populated with a finite value (i.e. not left as the `NaN` default).
    fn evidence_populated(&self) -> bool {
        true
    }
}

/// Zero-alloc compile-time marker trait for modeled `#[sysml::calc]` functions.
pub trait SysmlCalcCore: 'static {
    const SYSML_NAME: &'static str;
    /// The unit of the number it returns, as far as its body says.
    const RESULT: crate::units::DimVal<'static> = crate::units::DimVal::UNKNOWN;
}

/// Compile-time specialization witness (`Sub :> Base`).
pub trait Specializes<Base: ?Sized> {}

/// Compile-time functional allocation witness (`Part` performs `Action`).
pub trait Performs<A: SysmlActionCore> {}

/// Compile-time requirement satisfaction witness (`Element` satisfies `Req`).
pub trait Satisfies<R: SysmlRequirementCore> {}

/// Compile-time requirement verification witness (`Case` verifies `Req`).
pub trait Verifies<R: SysmlRequirementCore> {}

/// Zero-alloc state transition error usable in `#![no_std]` firmware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoStdTransitionError {
    pub state_machine: &'static str,
    pub from: &'static str,
    pub event: &'static str,
}

impl fmt::Display for NoStdTransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "illegal transition in `{}` from `{}` on event `{}`",
            self.state_machine, self.from, self.event
        )
    }
}

/// Outcome of dispatching an event to a state machine with `dispatch_with` / `dispatch_event`.
///
/// In SysML v2 an event that matches no transition from the current state (wrong trigger, or
/// every guard false) is simply not consumed: the machine stays where it is. That is a normal
/// outcome, so it is `Ignored` here rather than an error. (`step_with` / `step_event` keep
/// returning `Err` for it, for callers that treat an unmatched event as a test failure.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepOutcome<S> {
    /// A transition fired; the payload is the new current state (may equal the old one for a
    /// self-transition).
    Moved(S),
    /// No transition matched; the state is unchanged.
    Ignored,
}

impl<S> StepOutcome<S> {
    /// `true` if a transition fired.
    pub fn moved(&self) -> bool {
        matches!(self, StepOutcome::Moved(_))
    }

    /// `true` if no transition matched.
    pub fn is_ignored(&self) -> bool {
        matches!(self, StepOutcome::Ignored)
    }
}

/// One named field of a `#[sysml::part]` / `#[sysml::requirement]` struct:
/// `(Rust field name, SysML feature name, checked unit)`. The unit is `""` when no dimension can
/// be checked (no unit, `tbd_unit`, `custom_unit`), `"1"` for `dimensionless`.
pub type SysmlField = (&'static str, &'static str, &'static str);

/// Field table generated by `#[sysml::part]` and `#[sysml::requirement]`; read at compile time
/// by the `#[sysml::satisfy(..., bind(...))]` checks (C3 / D6) and at run time for SysML names.
pub trait SysmlFields: 'static {
    const SYSML_FIELDS: &'static [SysmlField];
}

/// The field table of the type a projection closure returns (`|s: &Tool| &s.motor` -> `Motor`).
/// The closure is never called: it only names the owner of the next path segment.
pub const fn fields_of<S, T: SysmlFields>(_projection: fn(&S) -> &T) -> &'static [SysmlField] {
    T::SYSML_FIELDS
}

/// Look up a field by its Rust name; panics (a compile error in `const` context) when absent.
pub const fn field_entry(fields: &'static [SysmlField], rust_name: &str) -> SysmlField {
    let mut i = 0;
    while i < fields.len() {
        if const_str_eq(fields[i].0, rust_name) {
            return fields[i];
        }
        i += 1;
    }
    panic!("#[sysml::satisfy(bind(...))]: field is not declared on the struct");
}

/// Compile-time assertion helpers usable in `#![no_std]` crates.
pub const fn assert_part_core<T: SysmlPartCore>() {}
pub const fn assert_port_core<T: SysmlPortCore>() {}
pub const fn assert_interface_core<T: SysmlInterfaceCore>() {}
pub const fn assert_item_core<T: SysmlItemCore>() {}
pub const fn assert_action_core<T: SysmlActionCore>() {}
pub const fn assert_state_core<T: SysmlStateCore>() {}
pub const fn assert_requirement_core<T: SysmlRequirementCore>() {}
pub const fn assert_calc_core<T: SysmlCalcCore>() {}
pub const fn assert_specializes<Sub: Specializes<Base>, Base>() {}

pub const fn assert_ports_connect_core<A, B>(_a: &A, _b: &B)
where
    A: SysmlPortCore + PortConnectable<B>,
    B: SysmlPortCore,
{
}

pub const fn assert_interface_connect_core<I>(_a: &I::EndA, _b: &I::EndB)
where
    I: SysmlInterfaceCore, // its definition checks that its ends fit
{
}

pub const fn assert_interface_ends_core<A, B>()
where
    A: SysmlPortCore + PortConnectable<B>,
    B: SysmlPortCore,
{
}

/// Extracts a scalar `f64` from primitive numbers or `Quantity<f64>` (`#![no_std]`).
pub trait ToScalar {
    fn to_scalar(self) -> f64;
}

impl ToScalar for f64 {
    #[inline]
    fn to_scalar(self) -> f64 {
        self
    }
}

impl ToScalar for f32 {
    #[inline]
    fn to_scalar(self) -> f64 {
        self as f64
    }
}

impl ToScalar for i64 {
    #[inline]
    fn to_scalar(self) -> f64 {
        self as f64
    }
}

impl ToScalar for i32 {
    #[inline]
    fn to_scalar(self) -> f64 {
        self as f64
    }
}

impl ToScalar for u64 {
    #[inline]
    fn to_scalar(self) -> f64 {
        self as f64
    }
}

impl ToScalar for u32 {
    #[inline]
    fn to_scalar(self) -> f64 {
        self as f64
    }
}

impl ToScalar for usize {
    #[inline]
    fn to_scalar(self) -> f64 {
        self as f64
    }
}

impl ToScalar for Quantity<f64> {
    #[inline]
    fn to_scalar(self) -> f64 {
        self.value
    }
}

impl<T: Copy + ToScalar> ToScalar for &T {
    #[inline]
    fn to_scalar(self) -> f64 {
        (*self).to_scalar()
    }
}

/// Assign a scalar field from an `f64` (the inverse of [`ToScalar`]). Used by the generated
/// IR-agreement probes (`__sysml_requirement_probe`) that let tests evaluate a compiled
/// requirement on chosen attribute values; integer fields truncate, `bool` is `v != 0`.
pub trait SetScalar {
    fn set_scalar(&mut self, v: f64);
}

macro_rules! set_scalar_as {
    ($($t:ty),*) => {$(
        impl SetScalar for $t {
            #[inline]
            fn set_scalar(&mut self, v: f64) {
                *self = v as $t;
            }
        }
    )*};
}
set_scalar_as!(f64, f32, i64, i32, u64, u32, usize);

impl SetScalar for bool {
    #[inline]
    fn set_scalar(&mut self, v: f64) {
        *self = v != 0.0;
    }
}

impl SetScalar for Quantity<f64> {
    #[inline]
    fn set_scalar(&mut self, v: f64) {
        self.value = v;
    }
}

/// `const`-evaluable string equality check used by `#[sysml::satisfy(..., id = "...")]`.
pub const fn const_str_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}
