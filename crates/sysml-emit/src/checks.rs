//! `sysml_checks!`: the one line that checks a model and lets it be written as SysML.
//!
//! ```ignore
//! pub fn build_model() -> Model { .. }
//!
//! sysml_emit::sysml_checks!(build_model);
//! ```
//!
//! It adds the tests every model needs (`sysml_analyze::model_checks` has them) and `emit_sysml`,
//! which the crate's `src/bin/emit.rs` calls. So a crate without the line does not compile its
//! emit program. And it adds `checked_model`: what programs run and draw, so that the run has no
//! warning and the page no watermark ([`sysml_ir::checked`]).

use std::process::ExitCode;
#[doc(hidden)]
pub use sysml_ir::Model;

/// A lint finding that a model keeps on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowed<'a> {
    /// The code of the finding, such as `W001`.
    pub rule: &'a str,
    /// The element that it names.
    pub element: &'a str,
    pub reason: &'a str,
}

/// The option of an emit program that lists what `sysml_checks!` allows, one line for each:
/// rule, element and reason, with tabs between them.
pub const LIST_ALLOWED: &str = "--allowed";

impl<'a> Allowed<'a> {
    pub const fn new(rule: &'a str, element: &'a str, reason: &'a str) -> Self {
        assert!(
            !reason.trim_ascii().is_empty(),
            "allow(rule, element, reason): say the reason"
        );
        Self {
            rule,
            element,
            reason,
        }
    }
}

/// What `emit_sysml` does: [`crate::emit_cli::main`], and the answer to [`LIST_ALLOWED`].
pub fn emit(build: fn() -> Model, allowed: &[Allowed]) -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some(LIST_ALLOWED) {
        for a in allowed {
            println!("{}\t{}\t{}", a.rule, a.element, a.reason);
        }
        return ExitCode::SUCCESS;
    }
    crate::emit_cli::main(&build().with_checks())
}

/// Check the model that a function builds, and let the emit program write it.
///
/// Put it once beside the function that builds the complete model. The crate needs `sysml-emit`
/// as a dependency and `sysml-analyze` as a dev-dependency.
///
/// `cargo test` then runs four tests: the SysML is valid and every requirement has its part, lint
/// has no warning, every gap says why it is open, and every product of a product line is valid on
/// its own.
///
/// - `sysml_checks!(build_model);`
/// - `sysml_checks!(build_model, allow("W001", "BrakeActuator", "the first stage has no
///   allocation yet"));` keeps one lint finding, with its reason. It fails when the model does not
///   have that finding any more.
/// - `sysml_checks!(mod stage1 = build_stage1_model);` for a second model in the same crate; its
///   program calls `stage1::emit_sysml()`.
#[macro_export]
macro_rules! sysml_checks {
    // `$library`: the SysML text that the model imports and does not contain, as (name, text).
    (@importing [$($library:expr),*] $build:ident $(, allow($rule:literal, $element:literal, $reason:literal))* $(,)?) => {
        #[doc(hidden)]
        pub const SYSML_ALLOWED: &[$crate::checks::Allowed] =
            &[$($crate::checks::Allowed::new($rule, $element, $reason)),*];

        /// The model, for a program that runs or draws it.
        #[allow(dead_code)]
        pub fn checked_model() -> $crate::checks::Model {
            $build().with_checks()
        }

        /// Writes the model as SysML; `src/bin/emit.rs` calls it.
        #[allow(dead_code)]
        pub fn emit_sysml() -> ::std::process::ExitCode {
            $crate::checks::emit($build, SYSML_ALLOWED)
        }

        #[cfg(test)]
        mod sysml_checks {
            use ::sysml_analyze::model_checks::ModelChecks;

            fn model() -> ModelChecks {
                ModelChecks {
                    module: module_path!(),
                    build: super::$build,
                    library: &[$($library),*],
                    allowed: super::SYSML_ALLOWED,
                }
            }

            #[test]
            fn valid_sysml_with_every_requirement_met_by_a_part() {
                model().audit();
            }

            #[test]
            fn no_lint_warning() {
                model().lint();
            }

            #[test]
            fn every_gap_has_a_reason() {
                model().gaps();
            }

            #[test]
            fn every_product_is_valid_on_its_own() {
                model().products();
            }
        }
    };
    (mod $name:ident = $build:ident $($rest:tt)*) => {
        pub mod $name {
            use super::$build;
            $crate::sysml_checks!($build $($rest)*);
        }
    };
    ($build:ident $($rest:tt)*) => {
        $crate::sysml_checks!(@importing [] $build $($rest)*);
    };
}
