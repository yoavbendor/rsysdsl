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

/// Compile-time multiplicative factors converting common non-SI engineering units into base SI.
///
/// Usable both in `#[sysml::attr(default = 37.0 * WH, unit = "J")]` (evaluated at macro expansion
/// time with SI-unit checking) and in normal Rust expressions / tests.
pub mod units {
    // Length -> m
    pub const MM: f64 = 1e-3;
    pub const CM: f64 = 1e-2;
    pub const KM: f64 = 1e3;
    pub const IN: f64 = 0.0254;
    pub const FT: f64 = 0.3048;
    pub const NM: f64 = 1852.0;

    // Speed -> m/s
    pub const KNOT: f64 = 1852.0 / 3600.0;
    pub const KM_H: f64 = 1000.0 / 3600.0;

    // Mass -> kg
    pub const G: f64 = 1e-3;
    pub const TONNE: f64 = 1e3;
    pub const LB: f64 = 0.45359237;

    // Force -> N
    pub const KN: f64 = 1e3;
    pub const LBF: f64 = 4.4482216152605;

    // Power -> W
    pub const KW: f64 = 1e3;
    pub const MW: f64 = 1e6;
    pub const PS: f64 = 735.49875;
    pub const BHP: f64 = 745.6998715822702;
    pub const HP: f64 = 745.6998715822702;

    // Energy -> J
    pub const KJ: f64 = 1e3;
    pub const MJ: f64 = 1e6;
    pub const WH: f64 = 3600.0;
    pub const KWH: f64 = 3_600_000.0;

    // Pressure -> Pa
    pub const KPA: f64 = 1e3;
    pub const MPA: f64 = 1e6;
    pub const BAR: f64 = 1e5;
    pub const PSI: f64 = 6894.757293168361;
    pub const ATM: f64 = 101_325.0;

    // Time -> s
    pub const MS: f64 = 1e-3;
    pub const MIN: f64 = 60.0;
    pub const HOUR: f64 = 3600.0;
    pub const DAY: f64 = 86_400.0;

    // Angle -> rad
    pub const DEG: f64 = core::f64::consts::PI / 180.0;

    // Frequency -> Hz
    pub const KHZ: f64 = 1e3;
    pub const MHZ: f64 = 1e6;
    pub const GHZ: f64 = 1e9;
}

pub mod prelude {
    pub use crate::units::*;
    pub use sysml_core::{
        AnySubject, Asil, AsilA, AsilB, AsilC, AsilD, AsilDecomposable, AsilLevel, Conjugated,
        EvaluableRequirement, IndependentFrom, Machine, NoStdTransitionError, Performs, StepOutcome, PortConnectable,
        Qm, Quantity, Receives, SafetyGoal, Satisfies, SatisfiesSubject, Specializes, SymmetricPort, SysmlActionCore,
        SysmlCalcCore, SysmlEnumCore, SysmlInterfaceCore, SysmlItemCore, SysmlMachine, SysmlPartCore,
        SysmlPortCore, SysmlRequirementCore, SysmlStateCore, SysmlVerificationCore, ToScalar,
        Verifies,
    };
    #[cfg(feature = "reflect")]
    pub use sysml_ir::{
        Model, Package, SysmlAction, SysmlCalc, SysmlEnum, SysmlInterface, SysmlItem, SysmlPart,
        SysmlPort, SysmlRequirement, SysmlState, TransitionError, VerificationReport,
        VerificationStatus, VerificationVerdict,
    };
    pub use sysml_macros as sysml;
}
