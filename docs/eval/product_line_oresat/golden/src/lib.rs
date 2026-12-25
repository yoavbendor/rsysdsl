//! `OresatBus` product line, scaffolded by `rsysdsl new --product-line`.
//!
//! Four layer packages (keep it this way as the line grows; PATTERNS Pattern 11):
//! 1. `OresatBusModules`  - every module once (`#[sysml::module]`), and named module variants
//!    (`#[sysml::module(variant_of = M)]`, redefining what differs). Ports live here too.
//! 2. `OresatBusCore`     - the product core: the base modules every product has, wired once.
//! 3. `OresatBusFeatures` - product features: optional modules and their wiring to the core
//!    (`core.<usage>.<port>`); `requires(..)` / `excludes(..)`; feature variants with `adapt(..)`.
//! 4. `OresatBusProducts` - each product = core + `features(..)` + `adapt(usage = Variant)`
//!    (+ product-specific parts: a SW capability, an approval sticker).
//!
//! Never put every product in one package. Verify after every change:
//! ```text
//! cargo test            # run inside this crate's directory
//! cargo run -q --bin emit-oresat-bus -- -o target/oresat_bus.sysml --omit-std
//! rsysdsl audit --files target/oresat_bus.sysml --stdlib --strict --pretty
//! rsysdsl lint --files target/oresat_bus.sysml --strict --format markdown
//! rsysdsl product-matrix --files target/oresat_bus.sysml --format markdown
//! ```
//!
//! Gaps in the source are TBDs, never invented values (`tbd_value = "reason"`).

//! Split layout: each package lives in its own file (`src/modules.rs`, `src/core.rs`, `src/features.rs`, `src/products.rs`); edit those, not this
//! file. Every attribute with a value needs a `/// Source: <doc> › <section> (line N): "quote"` line.

use sysml_dsl::prelude::*;

include!("modules.rs");

include!("core.rs");

include!("features.rs");

include!("products.rs");

/// The product line: the four layer packages.
pub fn build_model() -> Model {
    Model::new(vec![
        modules::sysml_package(),
        core::sysml_package(),
        features::sysml_package(),
        products::sysml_package(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_analyze::{audit_model_with_stdlib, lint_model};
    use sysml_emit::emit_model;

    #[test]
    fn model_emits_and_audits_zero_errors_zero_warnings() {
        let model = build_model();
        let audit = audit_model_with_stdlib("oresat_bus", &model, None, None, true);
        assert!(
            audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
            "oresat_bus audit failed: {audit:#?}\n--- SYSML ---\n{}",
            emit_model(&model)
        );
    }

    #[test]
    fn model_is_lint_clean() {
        let report = lint_model("oresat_bus", &build_model());
        assert!(report.clean && report.summary.warning_count == 0, "lint findings: {:#?}", report.findings);
    }

    #[test]
    fn every_product_slice_audits_on_its_own() {
        let model = build_model();
        for p in sysml_analyze::product_line::product_matrix(&model).products {
            let slice = sysml_analyze::product_slice(&model, &p).unwrap();
            let audit = audit_model_with_stdlib(&p, &slice, None, None, true);
            assert!(audit.ok && audit.validation_warnings == 0, "{p}: {audit:#?}");
        }
    }

    #[test]
    fn every_tbd_has_a_reason() {
        for t in sysml_analyze::collect_tbd_ledger(&build_model()) {
            assert!(!t.reason.trim().is_empty(), "TBD without a reason: {t:#?}");
        }
    }
}
