//! SysML -> Rust -> compiled and run -> SysML: whole models keep every fact, or the generator
//! says which one it leaves out and why.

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

/// Every fact comes back, but for those of a construct in `reported`; nothing new appears.
fn check(name: &str, dir: &str, reported: &[&str]) {
    check_units(name, &fixture(dir), reported);
}

fn check_units(name: &str, units: &[(String, String)], reported: &[&str]) {
    let Lost {
        facts,
        lines,
        mut reports,
    } = lost(name, units);
    if reported.is_empty() {
        assert!(lines.is_empty(), "the text is not the same: {lines:#?}");
    }
    reports.dedup();
    assert_eq!(reports, reported, "what the generator says it leaves out");
    let names = reported.iter().map(|r| r.split_once(' ').unwrap().1);
    let owners: Vec<(&str, &str)> = names.map(|n| n.split_once('/').unwrap()).collect();
    let silent: Vec<&String> = facts
        .iter()
        .filter(|f| {
            f.starts_with('+') || !owners.iter().any(|(o, n)| f.contains(o) && f.contains(n))
        })
        .collect();
    assert!(
        silent.is_empty(),
        "lost or added without a report: {silent:#?}"
    );
}

#[test]
fn whole_apollo_corpus() {
    const UNITS: &str = "CoSMAQuantitiesAndUnitsPackage";
    // Definitions of units have attributes inside attributes; the connections have ends of
    // their own.
    let reported = [
        "connection_detail Mission/capabilityToGoals".to_string(),
        format!("attribute_usage {UNITS}/per cent"),
        format!("attribute_usage {UNITS}/kilonewton"),
        format!("attribute_usage {UNITS}/kilopascal"),
        format!("attribute_usage {UNITS}/meganewton"),
        format!("attribute_usage {UNITS}/standardgravity"),
        format!("attribute_usage {UNITS}/kilobyte"),
        format!("attribute_usage {UNITS}/year"),
        "attribute_detail CurrencyUnit/currencyPF".to_string(),
        "attribute_detail CurrencyUnit/".to_string(),
        format!("calc_usage {UNITS}/naturalLogarithm"),
        "view CoSMAViewsPackage/RequirementsTableView".to_string(),
        "connection_detail Apollo11Mission/".to_string(),
    ];
    let reported: Vec<&str> = reported.iter().map(String::as_str).collect();
    check("whole-apollo", "apollo-11-sysml-v2", &reported);
}

#[test]
fn omg_vehicle() {
    check("omg-vehicle", "omg-vehicle", &[]);
}

/// A law, a state machine and actions with values of enumerations and words of SysML as names.
#[test]
fn laws_and_enumerations() {
    check("laws", "laws", &[]);
}

/// The network library: the switch's controller and everything it is made of.
#[test]
fn network_library() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../sysml-net/sysml/SysmlStdNet.sysml");
    let units = [(
        "SysmlStdNet.sysml".to_string(),
        std::fs::read_to_string(file).unwrap(),
    )];
    let reported = [
        "flow SysmlStdNet/streams",
        "attribute_detail SwitchManagement/ptpReceive",
        "attribute_detail SwitchManagement/ptpTransmit",
        "attribute_detail SwitchManagement/timestampRead",
        "attribute_detail SwitchManagement/servoUpdate",
        "attribute_detail SwitchManagement/tableWrite",
        "attribute_detail SwitchManagement/flashSectorWrite",
        "attribute_detail Bridge/fabricLatency",
        "metadata_def SysmlStdNet/StreamMetadata",
        "metadata_def SysmlStdNet/Probe",
    ];
    check_units("std-net", &units, &reported);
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
