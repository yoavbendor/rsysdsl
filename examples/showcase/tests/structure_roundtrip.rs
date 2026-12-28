//! SysML -> Rust -> compiled and run -> SysML: whole models keep every fact, or the generator
//! says which one it leaves out and why.

#[path = "../../../crates/sysml-lift/tests/common/mod.rs"]
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sysml_lift::{
    compare_sysml_roundtrip, generate_rust_dsl_with_drops, lift_sysml_units, CodegenOptions,
};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().is_some_and(|e| e == "sysml") {
            out.push(path);
        }
    }
}

/// The lines of canonical SysML, without the parentheses that change nothing.
fn canonical_lines(units: &[(String, String)]) -> BTreeMap<String, i32> {
    let text = sysml_emit::emit_model(&lift_sysml_units(units).model);
    let mut lines = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim().replace(['(', ')'], "");
        *lines.entry(line).or_default() += 1;
    }
    lines
}

/// The lines that only one of the texts has: `- original` and `+ generated`.
fn text_diff(original: &[(String, String)], generated: &[(String, String)]) -> Vec<String> {
    let (a, b) = (canonical_lines(original), canonical_lines(generated));
    let count = |m: &BTreeMap<String, i32>, line: &String| m.get(line).copied().unwrap_or(0);
    let lines: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    let differ = lines.into_iter().filter(|l| count(&a, l) != count(&b, l));
    differ
        .map(|l| {
            format!(
                "{} {l}",
                if count(&a, l) > count(&b, l) {
                    "-"
                } else {
                    "+"
                }
            )
        })
        .collect()
}

struct Lost {
    facts: Vec<String>,
    /// Lines of text, also of what the facts do not know.
    lines: Vec<String>,
    reports: Vec<String>,
}

/// What is lost on the way, and the reports about it.
fn lost(name: &str, units: &[(String, String)]) -> Lost {
    let lifted = lift_sysml_units(units);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let options = CodegenOptions {
        emit_model_fn: true,
        emit_main_emitter: true,
    };
    let (rust, dropped) = generate_rust_dsl_with_drops(&lifted.model, &options);
    if let Ok(dir) = std::env::var("ROUNDTRIP_OUT") {
        std::fs::write(Path::new(&dir).join(format!("{name}.rs")), &rust).unwrap();
    }
    let sysml = common::run_generated(name, &rust);
    // The generated crate has the line `sysml_checks!`, so its text ends with the mark.
    let mark = format!("\n{}\n", sysml_ir::checked::MARK);
    let unmarked = sysml
        .strip_suffix(&mark)
        .expect("the mark is the last line");
    let sysml = match units.iter().any(|(_, text)| text.ends_with(&mark)) {
        true => sysml,
        false => unmarked.to_string(),
    };
    if let Ok(dir) = std::env::var("ROUNDTRIP_OUT") {
        std::fs::write(Path::new(&dir).join(format!("{name}.sysml")), &sysml).unwrap();
    }
    let generated = [("generated.sysml".to_string(), sysml)];
    let lines = text_diff(units, &generated);
    if let Ok(dir) = std::env::var("ROUNDTRIP_OUT") {
        std::fs::write(
            Path::new(&dir).join(format!("{name}.diff")),
            lines.join("\n"),
        )
        .unwrap();
    }
    let diff = compare_sysml_roundtrip(units, &generated);
    let mut facts = Vec::new();
    for c in &diff.categories {
        facts.extend(c.missing.iter().map(|m| format!("- {}: {m}", c.category)));
        facts.extend(c.extra.iter().map(|m| format!("+ {}: {m}", c.category)));
    }
    let reports = dropped
        .iter()
        .map(|d| format!("{} {}/{}", d.kind, d.owner, d.name))
        .collect();
    Lost {
        facts,
        lines,
        reports,
    }
}

fn fixture(dir: &str) -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let mut files = Vec::new();
    collect(&root.join(dir), &mut files);
    files.sort();
    files
        .into_iter()
        .map(|f| {
            (
                f.display().to_string(),
                std::fs::read_to_string(&f).unwrap(),
            )
        })
        .collect()
}

/// The same model comes back, line by line, and nothing is reported as left out.
fn check(name: &str, dir: &str) {
    check_units(name, &fixture(dir), &[]);
}

/// `renamed` are the lines that say the same with another name for it: `- before`, `+ after`.
fn check_units(name: &str, units: &[(String, String)], renamed: &[&str]) {
    let Lost {
        facts,
        lines,
        reports,
    } = lost(name, units);
    assert!(reports.is_empty(), "the generator leaves out {reports:#?}");
    assert_eq!(lines, renamed, "the text is not the same");
    if renamed.is_empty() {
        assert!(facts.is_empty(), "lost or added: {facts:#?}");
    }
}

#[test]
fn whole_apollo_corpus() {
    // Two definitions are called `PlanetaryProtection`: the Rust form says which one is meant.
    let renamed = [
        "+ #refinement dependency CapabilitiesPackage::PlanetaryProtection to StakeholderNeedsPackage::PlanetaryProtection;",
        "- #refinement dependency PlanetaryProtection to 'SHN-N006';",
        "+ part planetaryProtection : CapabilitiesPackage::PlanetaryProtection :> requiredCapabilites;",
        "- part planetaryProtection : PlanetaryProtection :> requiredCapabilites;",
    ];
    check_units("whole-apollo", &fixture("apollo-11-sysml-v2"), &renamed);
}

#[test]
fn omg_vehicle() {
    check("omg-vehicle", "omg-vehicle");
}

/// A law, a state machine and actions with values of enumerations and words of SysML as names.
#[test]
fn laws_and_enumerations() {
    check("laws", "laws");
}

/// The network library: the switch's controller and everything it is made of.
#[test]
fn network_library() {
    check_file("std-net", "sysml-net/sysml/SysmlStdNet.sysml");
}

/// A network that uses the library, with the library.
#[test]
fn network_example() {
    let units = ["SysmlStdNet", "NetSensorsRef"]
        .map(|name| file(name, &format!("sysml-net/sysml/{name}.sysml")));
    check_units("net-sensors", &units, &[]);
}

/// One of our own example models, with its state machines, actions and safety metadata.
fn example(name: &str, model: &sysml_ir::Model) {
    let text = sysml_emit::emit_model(model);
    check_units(name, &[(format!("{name}.sysml"), text)], &[]);
}

#[test]
fn example_microwave() {
    example("microwave", &microwave::build_model());
}

#[test]
fn example_power_tools() {
    example("power-tools", &power_tools_family::build_model());
}

#[test]
fn example_ptp_switch() {
    example("ptp-switch", &ptp_switch::build_model());
}

#[test]
fn example_dishwasher() {
    example("dishwasher", &dishwasher::build_model());
}

#[test]
fn example_water_cycle() {
    example("water-cycle", &earth_water_cycle::build_model());
}

#[test]
fn example_px4() {
    example("px4", &px4_fmuv6x::build_cycle4_model());
}

/// A file in `crates`, as a unit called `name`.
fn file(name: &str, path: &str) -> (String, String) {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates");
    let text = std::fs::read_to_string(crates.join(path)).unwrap();
    (format!("{name}.sysml"), text)
}

/// The same, as a model of its own.
fn check_file(name: &str, path: &str) {
    check_units(name, &[file(name, path)], &[]);
}

/// Every form of what stands in the `{ ... }` of a usage, and of the definitions around it.
#[test]
fn every_detail() {
    check_file("details", "sysml-lift/tests/models/every_detail.sysml");
}

#[test]
fn every_definition() {
    check_file(
        "everything",
        "sysml-lift/tests/models/every_definition.sysml",
    );
}

#[test]
fn requirement_usages() {
    check_file(
        "requirement-usages",
        "sysml-lift/tests/models/requirement_usages.sysml",
    );
}

#[test]
fn rare_details() {
    check_file("rare", "sysml-lift/tests/models/rare.sysml");
}

/// The ends of a connection definition, what is not an end, and what it specializes.
#[test]
fn connection_definitions() {
    let text = "package M {
        part def P;
        port def Q;
        connection def Base;
        connection def Hose :> Base {
            end part inlet : P[1];
            end ref port outlet : Q;
            end tag : P;
            ref part owner : P;
            part clamp : P;
        }
    }";
    let units = [("m.sysml".to_string(), text.to_string())];
    let written = sysml_emit::emit_model(&lift_sysml_units(&units).model);
    for line in text.lines().map(str::trim) {
        assert!(written.contains(line), "{line} is not in\n{written}");
    }
    check_units("connection-def", &units, &[]);
}

/// Between ports of one type, `~` or not, the ends are paths that `rustc` checks; elsewhere text.
#[test]
fn connected_ports_stay_checked() {
    let text = "package M {
        port def Power;
        part def Cell { port out1 : Power; }
        part def Motor { port in1 : ~Power; }
        part def Car {
            part cell : Cell;
            part motor : Motor;
            connection connect cell.out1 to motor.in1;
            connection connect cell to motor;
        }
    }";
    let units = [("m.sysml".to_string(), text.to_string())];
    let model = lift_sysml_units(&units).model;
    let (rust, _) = generate_rust_dsl_with_drops(&model, &CodegenOptions::default());
    for ends in [
        "from = cell.out1, to = motor.in1",
        "from = \"cell\", to = \"motor\"",
    ] {
        assert!(rust.contains(ends), "`{ends}` is not in\n{rust}");
    }
    check_units("connected-ports", &units, &[]);
}

/// A model has no files, so a comment outside the packages goes into one of them.
#[test]
fn comments_outside_the_packages() {
    let text = "/* First. */ package A { /* In. */ } /* Between. */ package B; /* Last. */";
    let units = [("m.sysml".to_string(), text.to_string())];
    let packages = lift_sysml_units(&units).model.packages;
    let comments = |i: usize| -> Vec<&str> {
        packages[i]
            .comments
            .iter()
            .map(|c| c.body.as_str())
            .collect()
    };
    assert_eq!(comments(0), ["First.", "In."]);
    assert_eq!(comments(1), ["Between.", "Last."]);
    check_units("comments-outside", &units, &[]);

    // The package of another file is not about this comment.
    let other = ("n.sysml".to_string(), "/* Alone. */".to_string());
    let report = lift_sysml_units(&[units[0].clone(), other]);
    let lost: Vec<_> = report.unsupported.iter().map(|u| u.kind.as_str()).collect();
    assert_eq!(lost, ["comment"]);
}
