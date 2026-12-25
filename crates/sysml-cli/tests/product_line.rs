//! Product lines on `.sysml` input: `product-matrix`, the PL lint rules, and the per-product,
//! split and variation views all validate against the OMG standard library.

use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture() -> PathBuf {
    root().join("tests/fixtures/product-line/pump_line.sysml")
}

fn rsysdsl(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_rsysdsl"))
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn lifted(text: &str) -> sysml_ir::Model {
    let l = sysml_lift::lift_sysml_units(&[("m.sysml".to_string(), text.to_string())]);
    assert!(l.parse_errors.is_empty(), "{:?}", l.parse_errors);
    l.model
}

fn assert_valid(label: &str, units: &[(String, String)]) {
    let units: Vec<(String, String)> = units.to_vec();
    let r = sysml_emit::validate::validate_sysml_units_with_lib(
        &units,
        sysml_emit::validate::discover_omg_stdlib().as_deref(),
    );
    assert!(
        r.valid && r.warning_count == 0,
        "{label}: {}\n{}",
        serde_json::to_string_pretty(&r).unwrap(),
        units
            .iter()
            .map(|u| u.1.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn product_matrix_resolves_core_features_variants_and_specific_parts() {
    let f = fixture();
    let (code, out, err) = rsysdsl(&[
        "product-matrix",
        "--files",
        f.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(code, 0, "{err}");
    let m: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        m["products"],
        serde_json::json!(["ProductA", "ProductB", "ProductC"])
    );
    let row = |u: &str| {
        m["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["usage"] == u)
            .unwrap()
            .clone()
    };
    assert_eq!(
        row("baseA")["cells"],
        serde_json::json!(["core", "core -> BaseAVariantB", "core"])
    );
    assert_eq!(
        row("modA")["cells"],
        serde_json::json!(["FeatA", "-", "FeatAVariantX -> ModAVariantX"])
    );
    assert_eq!(row("modCRight")["layer"], "FeatB");
    assert_eq!(
        row("approvalSticker")["cells"],
        serde_json::json!(["specific", "-", "-"])
    );
}

#[test]
fn fixture_lints_clean_with_product_specific_parts_reported() {
    let f = fixture();
    let (code, out, err) = rsysdsl(&["lint", "--files", f.to_str().unwrap(), "--strict"]);
    assert_eq!(code, 0, "{out}{err}");
    let rep: serde_json::Value = serde_json::from_str(&out).unwrap();
    let codes: Vec<&str> = rep["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["code"].as_str())
        .filter(|c| c.starts_with("PL"))
        .collect();
    assert_eq!(codes, ["PL004"]);
}

#[test]
fn per_product_split_and_variation_views_validate() {
    let model = lifted(&std::fs::read_to_string(fixture()).unwrap());
    for p in ["ProductA", "ProductB", "ProductC"] {
        let slice = sysml_emit::product_line::product_slice(&model, p).unwrap();
        let text = sysml_emit::emit_model(&slice);
        assert_valid(p, &[(format!("{p}.sysml"), text.clone())]);
        for other in ["ProductA", "ProductB", "ProductC"]
            .iter()
            .filter(|o| **o != p)
        {
            assert!(
                !text.contains(&format!("part def {other}")),
                "{p} slice still has {other}"
            );
        }
    }
    let b = sysml_emit::emit_model(
        &sysml_emit::product_line::product_slice(&model, "ProductB").unwrap(),
    );
    assert!(
        !b.contains("part def ModA ") && !b.contains("part def FeatA "),
        "{b}"
    );
    assert!(b.contains("part def BaseAVariantB"));

    let split = sysml_emit::emit_packages_separately(&model);
    let names: Vec<&str> = split.iter().map(|(n, _)| n.as_str()).collect();
    assert!(
        names.starts_with(&[
            "PumpLineModules",
            "PumpLineCore",
            "PumpLineFeatures",
            "PumpLineProducts"
        ]),
        "{names:?}"
    );
    assert_valid(
        "split",
        &split
            .iter()
            .map(|(n, t)| (format!("{n}.sysml"), t.clone()))
            .collect::<Vec<_>>(),
    );

    let var = sysml_emit::product_line::with_product_variation(&model).unwrap();
    let text = sysml_emit::emit_model(&var);
    assert!(
        text.contains("variation part def PumpCoreProducts"),
        "{text}"
    );
    assert_valid("variation", &[("variation.sysml".to_string(), text)]);
}

const BAD: &str = r#"
package Bad {
    private import SysmlStdProductLine::*;
    part def BaseA { @SysmlStdProductLine::PlElement { role = "module"; } }
    part def Spare { @SysmlStdProductLine::PlElement { role = "module"; } }
    part def Same :> BaseA { @SysmlStdProductLine::PlElement { role = "module_variant"; variantOf = "BaseA"; } }
    abstract part def Core { @SysmlStdProductLine::PlElement { role = "core"; } part baseA : BaseA; }
    abstract part def Empty :> Core { @SysmlStdProductLine::PlElement { role = "feature"; } }
    abstract part def Needy :> Core { @SysmlStdProductLine::PlElement { role = "feature"; requires = "Other"; } part x : Same; }
    abstract part def Other :> Core { @SysmlStdProductLine::PlElement { role = "feature"; } part baseA : BaseA; }
    part def P1 :> Core, Needy { @SysmlStdProductLine::PlElement { role = "product"; } }
    part def P2 :> Core, Needy { @SysmlStdProductLine::PlElement { role = "product"; } }
    part def P3 :> Core, Other { @SysmlStdProductLine::PlElement { role = "product"; } }
}
"#;

#[test]
fn pl_rules_fire_on_a_broken_product_line() {
    let model = lifted(BAD);
    let f = sysml_emit::product_line::pl_lint_findings(&model);
    let has = |code: &str, el: &str| f.iter().any(|x| x.code == code && x.element == el);
    assert!(has("PL001", "Spare"), "{f:#?}");
    assert!(has("PL006", "Same"), "{f:#?}");
    let hint = format!("{:?}", f.iter().find(|x| x.code == "PL006"));
    assert!(hint.contains("add an enum attribute"), "{hint}");
    assert!(has("PL002", "Empty"), "{f:#?}");
    assert!(has("PL003", "Other"), "{f:#?}");
    assert!(has("PL007", "P1"), "{f:#?}");
    assert!(has("PL008", "P2"), "{f:#?}");
    assert!(!has("PL001", "BaseA"));
}
