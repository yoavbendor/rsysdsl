//! Zero-allocation `#![no_std]` SysML v2 compile-time contracts & ISO 26262 safety witnesses.
//!
//! Designed for safety-critical embedded targets (including Ferrocene bare-metal builds):
//! carries zero `std` or `alloc` dependencies while enforcing port polarity, specialization
//! chains, requirement IDs, modeled calc purity, and ISO 26262 ASIL decomposition at `rustc`
//! compile time.

#![no_std]

pub mod keywords;
pub mod links;
pub mod machine;
pub mod measures;
pub mod numbers;
pub mod one_unit;
pub mod port_fit;
pub mod product_line;
pub mod quantity;
pub mod safety;
pub mod traits;
pub mod units;

pub use keywords::*;
pub use links::*;
pub use machine::*;
pub use port_fit::{
    assert_interface_connect_core, assert_interface_ends_core, assert_ports_connect_core,
    PortConnectable,
};
pub use product_line::{
    assert_pl_adapt, assert_pl_core, assert_pl_feature_of, assert_pl_module, pl_all_selected,
    pl_inherited, pl_none_selected, PlCore, PlFeature, PlModule, PlProduct, PlUsage,
};
pub use quantity::Quantity;
pub use safety::{
    assert_asil_decomposition, Asil, AsilA, AsilB, AsilC, AsilD, AsilDecomposable, AsilLevel,
    IndependentFrom, Qm, SafetyGoal,
};
pub use traits::{
    assert_action_core, assert_calc_core, assert_interface_core, assert_item_core,
    assert_part_core, assert_port_core, assert_requirement_core, assert_satisfies_subject,
    assert_specializes, assert_state_core, const_str_eq, field_entry, fields_of, unit_at,
    AnySubject, Conjugated, EvaluableRequirement, FieldNames, Fields, NoInterfaceEnds,
    NoStdTransitionError, PartField, Performs, Satisfies, SatisfiesSubject, SetScalar, Specializes,
    StepOutcome, SymmetricPort, SysmlActionCore, SysmlCalcCore, SysmlEnumCore,
    SysmlEnumLabelFallback, SysmlField, SysmlFields, SysmlInterfaceCore, SysmlItemCore,
    SysmlPartCore, SysmlPortCore, SysmlRequirementCore, SysmlStateCore, SysmlVerificationCore,
    ToScalar, UnitOfField, Verifies,
};
