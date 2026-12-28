//! A model without the line `sysml_checks!` says so where it is run and where it is drawn.

use std::path::Path;
use std::process::{Command, Output};

use sysml_ir::checked::{MARK, WARNING, WATERMARK};

const ID: &str = "unchecked-model";

fn rsysdsl(dir: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsysdsl"));
    let out = command.args(args).current_dir(dir).output().unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{args:?}: {error}");
    out
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

/// The warning and the page of a network run from this text.
fn run_and_draw_a_network(text: &str) -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    std::fs::write(dir.join("net.sysml"), text).unwrap();
    let short = [
        "net-sim",
        "net.sysml",
        "--set",
        "sim.duration=0.05 [s]",
        "--out",
        "run",
    ];
    let run = rsysdsl(dir, &short);
    rsysdsl(dir, &["net-view", "run", "-o", "run.html"]);
    let said = String::from_utf8(run.stderr).unwrap();
    (said, read(dir, "run.html"))
}

#[test]
fn a_network_run_warns_and_its_page_has_a_watermark() {
    let checked = sysml_net::NET_SENSORS_REF_SYSML;
    let bundle_has = |page: &str| page.contains("\"watermark\":\"");
    let (said, page) = run_and_draw_a_network(checked);
    assert!(!said.contains("UNCHECKED"), "{said}");
    assert!(!bundle_has(&page));
    let (said, page) = run_and_draw_a_network(&checked.replace(MARK, ""));
    assert_eq!(said.matches(WARNING).count(), 1, "{said}");
    assert!(bundle_has(&page));
}

#[test]
fn a_drawn_model_has_a_watermark() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let text = "package Lab { part def Lamp; }\n";
    std::fs::write(dir.join("a.sysml"), text).unwrap();
    std::fs::write(dir.join("b.sysml"), format!("{text}{MARK}\n")).unwrap();
    rsysdsl(dir, &["view", "a.sysml", "-o", "a.html"]);
    rsysdsl(dir, &["view", "b.sysml", "-o", "b.html"]);
    assert!(read(dir, "a.html").contains(WATERMARK));
    assert!(!read(dir, "b.html").contains(ID));
}

#[test]
fn one_file_without_checks_makes_the_model_unchecked() {
    let unit = |name: &str, text: String| (format!("{name}.sysml"), text);
    let own = |mark: &str| unit("own", format!("package Own {{ part def Lamp; }}\n{mark}\n"));
    let other = |mark: &str| {
        unit(
            "other",
            format!("package Other {{ part def Hat; }}\n{mark}\n"),
        )
    };
    let library = || {
        unit(
            "library",
            "library package SysmlStdLamps { part def Bulb; }\n".into(),
        )
    };
    let checked = |units: &[_]| sysml_lift::lift_sysml_units(units).model.checked;
    assert!(checked(&[own(MARK), other(MARK), library()]));
    assert!(!checked(&[own(MARK), other("")]));
    assert!(!checked(&[library()]));
}
