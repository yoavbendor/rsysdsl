//! Which ports can be connected: a port and the other side (`~`) of the same port, or of one that is a
//! special kind of it. Two different special kinds of one port do not fit.
//!
//! A rule of Rust lets a trait be implemented twice only if no type could ever be in both. So each way to
//! fit is a type of its own (`How`), which the compiler finds by itself.

use core::marker::PhantomData;

use crate::traits::{Conjugated, SymmetricPort, SysmlInterfaceCore, SysmlPortCore};

/// The ports that a port is a special kind of, as a list: `(Usb, (Powered, ()))`.
#[diagnostic::on_unimplemented(
    message = "a port does not fit the end of the interface",
    label = "the port here is neither of the type of the `end` nor a special kind of it",
    note = "use an interface whose `end` types are those of the ports, or add #[sysml::specializes(..)] to the port"
)]
pub trait PortBases {
    type Bases;
}

/// The type itself.
pub struct Itself;
/// A base of it, or a base of that one.
pub struct ABase<How>(PhantomData<How>);
/// The first of a list.
pub struct First<How>(PhantomData<How>);
/// One of the rest of a list.
pub struct Later<How>(PhantomData<How>);
/// Both are the other side (`~`) of such ports.
pub struct Turned<How>(PhantomData<How>);

/// `Self` is `Base`, or a special kind of it.
#[diagnostic::on_unimplemented(
    message = "a port is neither the `{Base}` at the end of the interface nor a special kind of it",
    label = "this port does not fit the end of the interface",
    note = "use an interface whose `end` types are those of the ports, or add #[sysml::specializes(..)] to the port"
)]
pub trait PortKind<Base, How> {}

impl<P: PortBases> PortKind<P, Itself> for P {}
impl<P: PortBases, Base, How> PortKind<Base, ABase<How>> for P where P::Bases: PortKind<Base, How> {}
impl<Base, How, T: PortKind<Base, How>, Rest> PortKind<Base, First<How>> for (T, Rest) {}
impl<Base, How, T, Rest: PortKind<Base, How>> PortKind<Base, Later<How>> for (T, Rest) {}
impl<P, Base, How> PortKind<Conjugated<Base>, Turned<How>> for Conjugated<P>
where
    P: SysmlPortCore + PortKind<Base, How>,
    Base: SysmlPortCore,
{
}

/// Both are the same port.
pub struct Same;
/// The first is a special kind of the second.
pub struct FirstIsSpecial<How>(PhantomData<How>);
/// The second is a special kind of the first.
pub struct SecondIsSpecial<How>(PhantomData<How>);
/// The same side of a symmetric port and of a special kind of it.
pub struct Even<How>(PhantomData<How>);

/// Compile-time port compatibility relation.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be connected to `{Other}`",
    label = "these two ports do not fit",
    note = "connect a port `P` to a `Conjugated<P>`, or to the `Conjugated` of a port that is a special kind of `P`"
)]
pub trait PortConnectable<Other: SysmlPortCore, How = Same>: SysmlPortCore {}

impl<P: SysmlPortCore> PortConnectable<P> for Conjugated<P> {}
impl<P: SymmetricPort> PortConnectable<Conjugated<P>> for Conjugated<P> {}

macro_rules! special_kinds_fit {
    ($($how:ty: $port:ident $first:ty, $second:ty;)*) => {
        $(impl<S, B, How> PortConnectable<$second, $how> for $first
        where
            S: SysmlPortCore + PortBases,
            S::Bases: PortKind<B, How>,
            B: $port,
        {
        })*
    };
}

special_kinds_fit! {
    FirstIsSpecial<How>: SysmlPortCore S, Conjugated<B>;
    Turned<FirstIsSpecial<How>>: SysmlPortCore Conjugated<S>, B;
    SecondIsSpecial<How>: SysmlPortCore B, Conjugated<S>;
    Turned<SecondIsSpecial<How>>: SysmlPortCore Conjugated<B>, S;
    Even<FirstIsSpecial<How>>: SymmetricPort S, B;
    Even<SecondIsSpecial<How>>: SymmetricPort B, S;
    Turned<Even<FirstIsSpecial<How>>>: SymmetricPort Conjugated<S>, Conjugated<B>;
    Turned<Even<SecondIsSpecial<How>>>: SymmetricPort Conjugated<B>, Conjugated<S>;
}

/// An interface whose two ports have to fit each other.
pub struct Direct;
/// An interface that says itself how two unlike ports fit: `#[sysml::interface(adapts)]`.
pub struct Adapting;

/// Whether the two ports fit, where the interface asks for it.
#[diagnostic::on_unimplemented(
    message = "`{A}` cannot be connected to `{B}`",
    label = "these two ports fit the interface, but not each other",
    note = "two different special kinds of one port do not fit"
)]
pub trait Links<A, B, How> {}
impl<A, B, How> Links<A, B, How> for Direct
where
    A: PortConnectable<B, How>,
    B: SysmlPortCore,
{
}
impl<A, B> Links<A, B, Itself> for Adapting {}

pub const fn assert_ports_connect_core<A, B, How>(_a: &A, _b: &B)
where
    A: PortConnectable<B, How>,
    B: SysmlPortCore,
{
}

/// Each port is of the kind of its end of the interface, and both fit each other.
pub const fn assert_interface_connect_core<I, A, B, HowA, HowB, How>(_a: &A, _b: &B)
where
    I: SysmlInterfaceCore,
    A: PortKind<I::EndA, HowA>,
    B: PortKind<I::EndB, HowB>,
    I::Link: Links<A, B, How>,
{
}

pub const fn assert_interface_ends_core<A, B, How>()
where
    A: PortConnectable<B, How>,
    B: SysmlPortCore,
{
}
