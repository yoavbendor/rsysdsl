//! `rsysdsl check` and the line `sysml_checks!`, with a fake cargo (nothing is compiled here).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const EMIT: &str = "fn main() -> std::process::ExitCode {\n    lab::emit_sysml()\n}\n";
const BUILDER: &str = "pub fn build_model() -> Model {\n    todo!()\n}\n";

/// Lint has one warning about it: nothing leads to the state `lost`.
const LAMP: &str = "package Lab {
    requirement def <'R-1'> Bright { doc /* It is bright. */ }
    state def Modes {
        entry; then off;
        state off; state on; state lost;
        transition first off then on;
        transition first on then off;
    }
    part def Lamp { doc /* It gives light. */ satisfy requirement bright : Bright; }
    part def Room { doc /* One lamp. */ part lamp : Lamp; exhibit state modes : Modes; }
}
";

/// A crate with this `lib.rs`, whose program writes `sysml` and allows `allowed`.
fn lab(dir: &Path, lib: &str, sysml: &str, allowed: &str) {
    fs::create_dir_all(dir.join("src/bin")).unwrap();
    fs::write(dir.join("Cargo.toml"), "[package]\nname = \"lab\"\n").unwrap();
    fs::write(dir.join("src/lib.rs"), lib).unwrap();
    fs::write(dir.join("src/bin/emit.rs"), EMIT).unwrap();
    fs::write(dir.join("lab.sysml"), sysml).unwrap();
    fs::write(dir.join("allowed"), allowed).unwrap();
    let here = dir.display();
    // `cargo check`; `cargo run .. -- --allowed`; `cargo run .. -- -o <file> --omit-std`.
    let script = format!(
        "#!/bin/sh\n\
         [ \"$1\" = check ] && {{ [ -f {here}/errors ] && cat {here}/errors && exit 1; exit 0; }}\n\
         case \"$*\" in *--allowed*) cat {here}/allowed; exit 0;; esac\n\
         while [ \"$1\" != -o ]; do shift; done\n\
         cp {here}/lab.sysml \"$2\"\n"
    );
    fs::write(dir.join("cargo"), script).unwrap();
    fs::set_permissions(dir.join("cargo"), fs::Permissions::from_mode(0o755)).unwrap();
}

/// The exit code and the text of `rsysdsl check`.
fn check(dir: &Path) -> (i32, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rsysdsl"));
    let command = command.arg("check").arg(dir).args(["--format", "markdown"]);
    let out = command.env("CARGO", dir.join("cargo")).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    (out.status.code().unwrap(), text)
}

fn good() -> String {
    LAMP.replace(" state lost;", "")
}

#[test]
fn a_model_without_the_line_does_not_compile_and_is_told_the_line() {
    let dir = tempfile::tempdir().unwrap();
    lab(dir.path(), BUILDER, &good(), "");
    let error = serde_json::json!({"reason": "compiler-message", "message": {
        "level": "error", "spans": [],
        "message": "cannot find function `emit_sysml` in crate `lab`"}});
    fs::write(dir.path().join("errors"), format!("{error}\n")).unwrap();
    let (code, text) = check(dir.path());
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("fix: add the line `sysml_emit::sysml_checks!(build_model);`"),
        "{text}"
    );
}

#[test]
fn a_crate_from_before_the_line_passes_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let network = "// sysml_checks! is not here\npub fn net() -> Network {\n}\n";
    lab(dir.path(), network, &good(), "");
    let (code, text) = check(dir.path());
    assert_eq!(code, 0, "{text}");
    assert!(text.starts_with("PASS"), "{text}");
    assert!(
        text.contains("fix: add the line `sysml_net::sysml_checks!(net);`"),
        "{text}"
    );
}

#[test]
fn an_allowed_warning_passes_and_any_other_fails() {
    let dir = tempfile::tempdir().unwrap();
    let lib = format!("{BUILDER}sysml_emit::sysml_checks!(build_model);\n");
    lab(dir.path(), &lib, LAMP, "");
    let (code, text) = check(dir.path());
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("[unreachable_state] "), "{text}");
    let element = text.split("[unreachable_state] ").nth(1).unwrap();
    let element = element.split(": ").next().unwrap().to_string();

    let allowed = |rule: &str| format!("{rule}\t{element}\ta later stage\n");
    lab(dir.path(), &lib, LAMP, &allowed("unreachable_state"));
    let (_, text) = check(dir.path());
    assert!(!text.contains("[unreachable_state]"), "{text}");

    lab(dir.path(), &lib, &good(), &allowed("W001"));
    let (code, text) = check(dir.path());
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("allows the warning W001"), "{text}");
}

/// The code line belongs to the modeler: its `unit = ..` must not lead to advice about units.
#[test]
fn a_compiler_error_shows_the_code_and_the_advice_for_that_error() {
    let dir = tempfile::tempdir().unwrap();
    lab(dir.path(), BUILDER, &good(), "");
    let line = "    #[sysml::attr(default = 45.0, unit = \"W\", tbd_value = \"later\")]";
    let error = serde_json::json!({"reason": "compiler-message", "message": {
        "level": "error", "children": [],
        "rendered": format!("error: both\n{line}\nunit = ..."),
        "spans": [{"is_primary": true, "file_name": "src/lib.rs", "line_start": 7,
                   "label": null, "text": [{"text": line}]}],
        "message": "`draw` has both `tbd_value` and `default`\nhelp: remove one of the two"}});
    fs::write(dir.path().join("errors"), format!("{error}\n{error}\n")).unwrap();
    let (code, text) = check(dir.path());
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("(1 issue(s))"), "told once: {text}");
    let expected = format!(
        "`src/lib.rs:7` — `draw` has both `tbd_value` and `default`\n   code: `{}`\n   fix: remove one of the two\n",
        line.trim()
    );
    assert!(text.contains(&expected), "{text}");
}
