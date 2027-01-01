//! Strongly typed Intermediate Representation (IR), compile-time MBSE marker
//! traits, physical quantities, and verification report types for `rsysdsl`.
//!
//! This crate forms the zero-macro foundation shared by:
//! - `sysml-macros` (generates IR builders and compile-time `rustc` checks)
//! - `sysml-emit` (writes the model as SysML), `sysml-analyze` (checks it), `sysml-view` (draws it)
//! - `sysml-lift` (lifts parsed `.sysml` ASTs into IR and Rust DSL code)
//! - `sysml-cli` (agent-native CLI tooling)

pub mod behavior;
pub mod checked;
pub mod codes;
pub mod expr;
mod formula;
pub mod index;
pub mod ir;
pub mod laws;
pub mod math;
pub mod metadata;
pub mod names;
pub mod probe;
pub mod product_line;
pub mod products;
pub mod quantity;
pub mod rust_names;
pub mod safety_goals;
mod safety_metadata;
pub mod scope;
mod scope_visit;
pub(crate) mod stored_body;
pub mod tbd;
pub mod traits;
pub mod usage;
pub mod values;
pub mod verdict;
pub mod verify;

pub use behavior::*;
pub use formula::{Formula, NameIn};
pub use ir::*;
pub use laws::*;
pub use probe::{CalcProbe, CompiledProbes, RequirementProbe};
pub use product_line::{
    product_line_metadata_package, PlMark, PlRole, PL_ELEMENT_DEF, PRODUCT_LINE_PACKAGE,
};
pub use quantity::Quantity;
pub use safety_metadata::iso26262_metadata_package;
pub use traits::*;
pub use usage::*;
pub use verdict::{Severity, Verdict};
pub use verify::*;

/// `s` as text or a quoted attribute in an HTML page.
pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The SysML value of an enum attribute: `Type::<label>` when the variant has a `#[sysml::name]` label
/// (quoted when it is not a plain name, `WifiStandard::'802.11b'`), else the derived `fallback`.
#[doc(hidden)]
pub fn __enum_value(ty: &str, label: Option<&str>, fallback: &str) -> String {
    match label {
        Some(l)
            if l.chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
                && l.chars().all(|c| c.is_alphanumeric() || c == '_') =>
        {
            format!("{ty}::{l}")
        }
        Some(l) => format!("{ty}::'{}'", l.trim_matches('\'')),
        // `Mode::fast` of the `Mode` that `ty` is.
        None => match fallback.strip_prefix(names::last(ty)) {
            Some(literal) => format!("{ty}{literal}"),
            None => fallback.to_string(),
        },
    }
}

/// What one Rust item adds to its package: one member, or several (`#[sysml::data]` on an enum).
#[doc(hidden)]
pub trait PackageMembers {
    fn add_to(self, members: &mut Vec<PackageMember>);
}
impl PackageMembers for PackageMember {
    fn add_to(self, members: &mut Vec<PackageMember>) {
        members.push(self);
    }
}
impl PackageMembers for Vec<PackageMember> {
    fn add_to(self, members: &mut Vec<PackageMember>) {
        members.extend(self);
    }
}
