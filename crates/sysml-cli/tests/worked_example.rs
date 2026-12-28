//! `docs/WORKED_EXAMPLE.md` shows real files and the real output of the tool: this test makes
//! every generated block again and compares. `UPDATE_DOCS=1` writes the page.

use std::path::{Path, PathBuf};
use std::process::Command;

use sysml_net::net::Network;

#[path = "worked_example/fixed.rs"]
mod fixed;
#[path = "worked_example/start.rs"]
mod start;
#[path = "worked_example/two_cameras.rs"]
mod two_cameras;

type Step = (&'static str, fn() -> Network);

const STEPS: [Step; 3] = [
    ("start", start::network),
    ("two_cameras", two_cameras::network),
    ("fixed", fixed::network),
];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn source(step: &str) -> PathBuf {
    repo().join(format!("crates/sysml-cli/tests/worked_example/{step}.rs"))
}

/// What a command prints, the messages for people after the data.
fn shell(dir: &Path, program: &str, args: &[&str]) -> (String, String) {
    let out = Command::new(program).current_dir(dir).args(args).output();
    let out = out.unwrap_or_else(|e| panic!("{program}: {e}"));
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
    (text(out.stdout), text(out.stderr))
}

fn rsysdsl(dir: &Path, args: &[&str]) -> (String, String) {
    shell(dir, env!("CARGO_BIN_EXE_rsysdsl"), args)
}

/// Writes a step without its line `sysml_checks!`: `two_cameras` is wrong on purpose and has none.
fn network_only(dir: &Path, step: &str) {
    let text = std::fs::read_to_string(source(step)).unwrap();
    let model = text.split("\n// Checks this network").next().unwrap();
    std::fs::write(dir.join(format!("{step}.model")), model).unwrap();
}

#[test]
#[should_panic(expected = "[buffer_overflow_risk] parking.sw")]
fn the_line_finds_the_mistake_of_the_example() {
    sysml_net::model_checks::expect_no_errors(two_cameras::network);
}

/// The block that `<!-- generated: WHAT -->` asks for.
fn block(dir: &Path, what: &str) -> String {
    let words: Vec<&str> = what.split(' ').collect();
    match words[..] {
        ["file", path] => std::fs::read_to_string(repo().join(path)).unwrap(),
        ["diff", a, b] => {
            network_only(dir, a);
            network_only(dir, b);
            let args = ["-U1", &format!("{a}.model"), &format!("{b}.model")];
            let diff = shell(dir, "diff", &args).0;
            let lines = diff.lines().skip(2).filter(|l| !l.starts_with("@@"));
            lines.map(|l| format!("{l}\n")).collect()
        }
        ["watch", step] => {
            let report = format!("cat {step}.txt");
            let args = ["net-watch", "--once", "--state", "last.json"];
            let commands = ["--check-cmd", "true", "--report-cmd", &report];
            rsysdsl(dir, &[&args[..], &commands].concat()).0
        }
        ["sim", step] => {
            let (_, messages) =
                rsysdsl(dir, &["net-sim", &format!("{step}.sysml"), "--out", "run"]);
            messages
        }
        ["query", state, at] => {
            let (data, _) = rsysdsl(dir, &["net-query", "run", state, "--at", at, "--pretty"]);
            data
        }
        ["sysml", step] => {
            let sysml = std::fs::read_to_string(dir.join(format!("{step}.sysml"))).unwrap();
            let from = sysml.find("        #stream flow rear_video").unwrap();
            let to = from + sysml[from..].find("\n        }\n").unwrap();
            sysml[from..to].to_string() + "\n        }\n"
        }
        _ => panic!("unknown block `{what}`"),
    }
}

/// `page` with every generated block made again, in the order of the page.
fn regenerate(dir: &Path, page: &str) -> String {
    let mut out = String::new();
    let mut lines = page.lines();
    while let Some(line) = lines.next() {
        out += line;
        out.push('\n');
        let what = line.strip_prefix("<!-- generated: ");
        if let Some(what) = what.and_then(|l| l.strip_suffix(" -->")) {
            let fence = lines.next().expect("a code block follows");
            out += &format!("{fence}\n{}\n```\n", block(dir, what).trim_end());
            assert!(lines.by_ref().any(|l| l == "```"), "`{what}` has no end");
        }
    }
    out
}

#[test]
fn the_page_shows_what_the_tool_prints() {
    let dir = tempfile::tempdir().unwrap();
    for (step, network) in STEPS {
        let mut network = network();
        // The crate of the example has the line; the step with the mistake leaves it out here.
        network.checked = true;
        let write = |name: String, text: String| std::fs::write(dir.path().join(name), text);
        write(format!("{step}.sysml"), network.to_sysml().unwrap()).unwrap();
        let report = serde_json::to_string(&sysml_net::watch::report(&network, 1.0)).unwrap();
        let line = format!("{}{report}\n", sysml_net::watch::REPORT_PREFIX);
        write(format!("{step}.txt"), line).unwrap();
    }
    let path = repo().join("docs/WORKED_EXAMPLE.md");
    let page = std::fs::read_to_string(&path).unwrap();
    let made = regenerate(dir.path(), &page);
    if std::env::var_os("UPDATE_DOCS").is_some() {
        std::fs::write(&path, &made).unwrap();
    } else {
        assert_eq!(page, made, "run with UPDATE_DOCS=1");
    }
}

/// The example starts from what `rsysdsl new --network` writes.
#[test]
fn the_example_starts_from_the_scaffold() {
    let dir = tempfile::tempdir().unwrap();
    let args = ["new", "parking", "--network", "--dir", "parking"];
    rsysdsl(dir.path(), &args);
    let made = std::fs::read_to_string(dir.path().join("parking/src/lib.rs")).unwrap();
    let start = std::fs::read_to_string(source("start")).unwrap();
    assert_eq!(
        start,
        made,
        "copy the scaffold's lib.rs to {:?}",
        source("start")
    );
}

/// The camera that is added breaks the requirements, and the fix repairs them.
#[test]
fn the_second_camera_fails_until_it_is_shifted() {
    let passes = STEPS.map(|(_, network)| {
        let spec = network().to_spec().unwrap();
        let (summary, _) = sysml_net::sim::simulate(spec).unwrap();
        summary.status.is_pass()
    });
    assert_eq!(passes, [true, false, true]);
}
