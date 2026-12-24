//! `rsysdsl net-export` end to end: SysML in, SysML out with the values changed; and the JSON of a
//! resolved network as SysML.

use std::path::Path;
use std::process::{Command, Output};

const REFERENCE: &str = "crates/sysml-net/sysml/NetSensorsRef.sysml";

fn rsysdsl(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rsysdsl"))
        .args(args)
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .output()
        .expect("run rsysdsl")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("utf-8 output")
}

#[test]
fn exports_the_changed_values_and_again_the_same_text() {
    let out = rsysdsl(&[
        "net-export",
        REFERENCE,
        "--set",
        "trunk.propagationDelay=7e-7",
    ]);
    let (sysml, notes) = (text(&out.stdout), text(&out.stderr));
    assert!(out.status.success(), "{notes}");
    assert!(sysml.contains("propagationDelay = 7E-7 [s]"), "{sysml}");
    assert!(notes.contains("baseline8.sim.replications is not read"));

    let dir = tempfile::tempdir().expect("scratch directory");
    let first = dir.path().join("first.sysml");
    std::fs::write(&first, &sysml).expect("write the export");
    let again = rsysdsl(&["net-export", first.to_str().unwrap()]);
    assert_eq!(text(&again.stderr), "");
    assert_eq!(text(&again.stdout), sysml);
    assert!(rsysdsl(&["net-check", first.to_str().unwrap()])
        .status
        .success());
}

#[test]
fn exports_a_resolved_network_from_json() {
    let units = [
        (
            "SysmlStdNet.sysml".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ),
        (
            "NetSensorsRef.sysml".to_string(),
            sysml_net::NET_SENSORS_REF_SYSML.to_string(),
        ),
    ];
    let spec = sysml_net::elaborate::elaborate_units(&units, &Default::default()).unwrap();
    let dir = tempfile::tempdir().expect("scratch directory");
    let json = dir.path().join("spec.json");
    std::fs::write(&json, serde_json::to_string(&spec).unwrap()).expect("write the spec");
    let out = rsysdsl(&["net-export", json.to_str().unwrap()]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("part ecu1 : Ecu {"));
}
