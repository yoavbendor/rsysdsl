//! Ergonomic `#![no_std]`-capable Rust DSL facade for authoring strongly typed SysML v2 models.
//!
//! - On host builds (default feature `reflect`): re-exports `sysml-core`, `sysml-ir`, and `sysml-macros`.
//! - On bare-metal / Ferrocene `#![no_std]` targets (`default-features = false`): depends ONLY on
//!   zero-alloc `sysml-core` + `sysml-macros` while enforcing all compile-time MBSE & ISO 26262 checks.

#![no_std]

pub use sysml_core as core_contracts;
#[cfg(not(feature = "reflect"))]
pub use sysml_core::*;
#[cfg(feature = "reflect")]
pub use sysml_ir as ir;
#[cfg(feature = "reflect")]
pub use sysml_ir::*;
pub use sysml_macros as sysml;

pub use sysml_core::measures;
pub use sysml_core::units::factors as units;
pub mod prelude {
    pub use crate::units::*;
    pub use sysml_core::{
        AnySubject, Asil, AsilA, AsilB, AsilC, AsilD, AsilDecomposable, AsilLevel, Conjugated,
        EvaluableRequirement, IndependentFrom, Machine, NoStdTransitionError, Performs,
        PortConnectable, Qm, Quantity, Receives, SafetyGoal, Satisfies, SatisfiesSubject,
        Specializes, StepOutcome, SymmetricPort, SysmlActionCore, SysmlCalcCore, SysmlEnumCore,
        SysmlInterfaceCore, SysmlItemCore, SysmlMachine, SysmlPartCore, SysmlPortCore,
        SysmlRequirementCore, SysmlStateCore, SysmlVerificationCore, ToScalar, Verifies,
    };
    #[cfg(feature = "reflect")]
    pub use sysml_ir::{
        Model, Package, SysmlAction, SysmlCalc, SysmlEnum, SysmlInterface, SysmlItem, SysmlPart,
        SysmlPort, SysmlRequirement, SysmlState, TransitionError, Verdict, VerificationReport,
        VerificationVerdict,
    };
    pub use sysml_macros as sysml;
}
