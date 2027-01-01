//! Product lines survive the round trip: the layered Pattern 11 model (`.sysml`, emitted by
//! `sysml-dsl/tests/patterns_pl.rs`) lifts to Rust that uses `#[sysml::module]`,
//! `#[sysml::product_core]`, `#[sysml::feature]` and `#[sysml::product]`, compiles with their
//! `rustc` checks, and re-emits the same SysML (0 missing, 0 extra facts).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sysml_lift::{compare_sysml_roundtrip, generate_rust_dsl, lift_sysml_units, CodegenOptions};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn product_line_lifts_to_layered_attributes_and_round_trips() {
    let path = workspace_root().join("tests/fixtures/product-line/pump_line.sysml");
    let units = vec![(
        "pump_line.sysml".to_string(),
        fs::read_to_string(&path).unwrap(),
    )];
    let lifted = lift_sysml_units(&units);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    assert!(lifted.unsupported.is_empty(), "{:?}", lifted.unsupported);

    let rs = generate_rust_dsl(
        &lifted.model,
        &CodegenOptions {
            emit_model_fn: true,
            emit_main_emitter: true,
        },
    );
    for needle in [
        "#[sysml::module]",
        "#[sysml::module(variant_of = BaseA)]",
        "#[sysml::product_core]",
        "#[sysml::feature(core = PumpCore)]",
        "#[sysml::feature(variant_of = FeatA)]",
        "#[sysml::feature(core = PumpCore, excludes(FeatA))]",
        "#[sysml::product(core = PumpCore, features(FeatB))]",
        "to = core.base_a.aux_in",
    ] {
        assert!(
            rs.contains(needle),
            "missing `{needle}` in generated Rust:\n{rs}"
        );
    }

    let root = workspace_root();
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("src")).unwrap();
    fs::write(
        tmp.path().join("Cargo.toml"),
        format!(
            "[package]\nname = \"pl-lifted-roundtrip\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n\
             sysml-dsl = {{ path = \"{r}/crates/sysml-dsl\" }}\nsysml-ir = {{ path = \"{r}/crates/sysml-ir\" }}\n\
             sysml-emit = {{ path = \"{r}/crates/sysml-emit\" }}\n",
            r = root.display()
        ),
    )
    .unwrap();
    fs::write(tmp.path().join("src/main.rs"), &rs).unwrap();
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or(root.join("target"), PathBuf::from);
    let out = Command::new("cargo")
        .args(["run", "--quiet", "--manifest-path"])
        .arg(tmp.path().join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", target.join("roundtrip-check"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "lifted product line failed to compile/run:\n{}\n{rs}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reemitted = String::from_utf8(out.stdout).unwrap();
    let diff = compare_sysml_roundtrip(
        &units,
        &[("reemitted.sysml".to_string(), reemitted.clone())],
    );
    assert!(
        diff.fidelity_ok && diff.missing_count == 0 && diff.extra_count == 0,
        "{}\n{reemitted}",
        serde_json::to_string_pretty(&diff).unwrap()
    );
}
