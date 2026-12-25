//! Pattern 11 (product line): a product line on a whiteboard, in Rust.
//! Modules (Base A, Base B, Mod A/B/C and named variants) build a product core and product
//! features; each product is the core + the product features it has + the variants it picks
//! (+ product-specific parts). Compiles here, passes the strict OMG audit, and the snippet
//! text is checked against PATTERNS.md.

use sysml_dsl::prelude::*;

// --- BEGIN PATTERN 11 ---
/// The module library: every module once, and named variants of modules.
#[sysml::package(name = "PumpLineModules", layer = "modules")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
pub mod pump_line_modules {
    use super::*;

    #[sysml::port]
    #[derive(Debug, Clone, Copy)]
    pub struct FluidPort {}

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseA {
        #[sysml::attr(budget = "mass", default = 1.0, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub fluid_out: FluidPort,
        #[sysml::port]
        pub aux_in: Conjugated<FluidPort>,
    }

    /// Base A for hot media: a heavier housing.
    #[sysml::module(variant_of = BaseA)]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseAVariantB {
        #[sysml::attr(redefines = "mass", default = 1.3, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct BaseB {
        #[sysml::attr(budget = "mass", default = 2.0, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub inlet: Conjugated<FluidPort>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct ModA {
        #[sysml::attr(budget = "mass", default = 0.5, unit = "kg")]
        pub mass: Quantity<f64>,
        #[sysml::port]
        pub fluid_out: FluidPort,
    }

    #[sysml::module(variant_of = ModA)]
    #[derive(Debug, Clone, Copy)]
    pub struct ModAVariantX {
        #[sysml::attr(redefines = "mass", default = 0.6, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct ModB {
        #[sysml::attr(budget = "mass", default = 0.3, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::module]
    #[derive(Debug, Clone, Copy)]
    pub struct ModC {
        #[sysml::attr(budget = "mass", default = 0.2, unit = "kg")]
        pub mass: Quantity<f64>,
    }
}

/// The product core: the base modules every product has, wired once.
#[sysml::package(name = "PumpLineCore", layer = "core")]
#[sysml::import("PumpLineModules::*")]
pub mod pump_line_core {
    use super::pump_line_modules::*;
    use super::*;

    #[sysml::product_core]
    #[sysml::connect(from = base_a.fluid_out, to = base_b.inlet)]
    #[derive(Debug, Clone, Copy)]
    pub struct PumpCore {
        #[sysml::part]
        pub base_a: BaseA,
        #[sysml::part]
        pub base_b: BaseB,
    }
}

/// Product features: optional modules and their wiring to the core, written once.
#[sysml::package(name = "PumpLineFeatures", layer = "features")]
#[sysml::import("PumpLineModules::*")]
#[sysml::import("PumpLineCore::*")]
pub mod pump_line_features {
    use super::pump_line_core::*;
    use super::pump_line_modules::*;
    use super::*;

    /// Feat A: auxiliary feed into Base A.
    #[sysml::feature(core = PumpCore)]
    #[sysml::connect(from = mod_a.fluid_out, to = core.base_a.aux_in)]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatA {
        #[sysml::part]
        pub mod_a: ModA,
    }

    /// Feat A with the larger Mod A.
    #[sysml::feature(variant_of = FeatA, adapt(mod_a = ModAVariantX))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatAVariantX {}

    /// Feat B: Mod B and two Mod C (one module, two named usages).
    #[sysml::feature(core = PumpCore, excludes(FeatA))]
    #[derive(Debug, Clone, Copy)]
    pub struct FeatB {
        #[sysml::part]
        pub mod_b: ModB,
        #[sysml::part]
        pub mod_c_left: ModC,
        #[sysml::part]
        pub mod_c_right: ModC,
    }
}

/// Products: core + product features + the variants they pick (+ product-specific parts).
#[sysml::package(name = "PumpLineProducts", layer = "products")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("SI::*")]
#[sysml::import("PumpLineModules::*")]
#[sysml::import("PumpLineCore::*")]
#[sysml::import("PumpLineFeatures::*")]
pub mod pump_line_products {
    use super::pump_line_core::*;
    use super::pump_line_features::*;
    use super::pump_line_modules::*;
    use super::*;

    /// A product-specific part: the regulatory approval sticker only Product A carries.
    #[sysml::part]
    #[derive(Debug, Clone, Copy)]
    pub struct ApprovalSticker {
        #[sysml::attr(budget = "mass", default = 0.001, unit = "kg")]
        pub mass: Quantity<f64>,
    }

    #[sysml::product(core = PumpCore, features(FeatA))]
    #[derive(Debug, Clone, Copy)]
    pub struct ProductA {
        #[sysml::part]
        pub approval_sticker: ApprovalSticker,
    }

    #[sysml::product(core = PumpCore, features(FeatB), adapt(base_a = BaseAVariantB))]
    #[derive(Debug, Clone, Copy)]
    pub struct ProductB {}

    #[sysml::product(core = PumpCore, features(FeatAVariantX))]
    #[derive(Debug, Clone, Copy)]
    pub struct ProductC {}
}
// --- END PATTERN 11 ---

fn model() -> Model {
    Model::new(vec![
        pump_line_modules::sysml_package(),
        pump_line_core::sysml_package(),
        pump_line_features::sysml_package(),
        pump_line_products::sysml_package(),
    ])
}

#[test]
fn pattern11_snippet_matches_patterns_md() {
    let src = include_str!("patterns_pl.rs");
    let snippet = src
        .split("// --- BEGIN PATTERN 11 ---\n")
        .nth(1)
        .and_then(|s| s.split("// --- END PATTERN 11 ---").next())
        .unwrap();
    let doc = include_str!("../../../.agents/skills/rsysdsl-modeling/references/PATTERNS.md");
    assert!(
        doc.contains(snippet.trim()),
        "PATTERNS.md Pattern 11 differs from the compiled snippet"
    );
}

#[test]
fn pattern11_emits_the_layers_and_audits_strict() {
    let model = model();
    let sysml = sysml_emit::emit_model(&model);
    for needle in [
        "part def BaseAVariantB :> BaseA {",
        "@SysmlStdProductLine::PlElement { role = \"module_variant\"; variantOf = \"BaseA\"; }",
        "abstract part def PumpCore {",
        "@SysmlStdProductLine::PlElement { role = \"core\"; }",
        "abstract part def FeatA :> PumpCore {",
        "connection connect modA.fluidOut to baseA.auxIn;",
        "abstract part def FeatAVariantX :> FeatA {",
        "part : ModAVariantX :>> modA;",
        "@SysmlStdProductLine::PlElement { role = \"feature\"; excludes = \"FeatA\"; }",
        "part def ProductB :> PumpCore, FeatB {",
        "part : BaseAVariantB :>> baseA;",
        "part def ProductC :> PumpCore, FeatAVariantX {",
        "library package SysmlStdProductLine {",
    ] {
        assert!(sysml.contains(needle), "missing `{needle}` in:\n{sysml}");
    }
    let audit = sysml_analyze::audit_model_with_stdlib("pump_line", &model, None, None, true);
    assert!(
        audit.ok && audit.validation_warnings == 0,
        "{audit:#?}\n{sysml}"
    );
}

#[test]
fn pattern11_traits_carry_the_layering() {
    use pump_line_features::*;
    use sysml_dsl::core_contracts::PlFeature;
    assert_eq!(
        <FeatAVariantX as PlFeature>::PATHS,
        [
            <FeatAVariantX as PlFeature>::PATH,
            <FeatA as PlFeature>::PATH
        ]
    );
    let excluded = <FeatB as PlFeature>::EXCLUDES;
    assert_eq!(excluded, [<FeatA as PlFeature>::PATH]);
    assert!(<FeatAVariantX as PlFeature>::EXCLUDES.is_empty());
}

/// The emitted model is the fixture of the lift round trip (`sysml-lift/tests/product_line_roundtrip.rs`).
/// `UPDATE_PL_FIXTURE=1 cargo test -p sysml-dsl --test patterns_pl` rewrites it.
#[test]
fn pattern11_matches_the_lift_fixture() {
    let sysml = sysml_emit::emit_model(&model());
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/product-line/pump_line.sysml"
    );
    if std::env::var_os("UPDATE_PL_FIXTURE").is_some() {
        std::fs::create_dir_all(std::path::Path::new(path).parent().unwrap()).unwrap();
        std::fs::write(path, &sysml).unwrap();
    }
    let fixture = std::fs::read_to_string(path).unwrap_or_default();
    assert_eq!(
        fixture, sysml,
        "fixture is stale: rerun with UPDATE_PL_FIXTURE=1"
    );
}
