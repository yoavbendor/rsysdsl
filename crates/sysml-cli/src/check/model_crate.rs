//! The crate of a model, as `rsysdsl check` uses it: compiled, run and read.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use sysml_analyze::Severity;
use sysml_emit::checks::{Allowed, LIST_ALLOWED};

use super::compiler_advice::{problem_and_fix, CompilerError};
use super::CheckDiagnostic;

/// Discover the emit binary name and package name from a crate's `Cargo.toml`.
fn parse_cargo_emit_info(cargo_toml: &str) -> (String, Option<String>) {
    let mut pkg_name = String::from("model");
    let mut emit_bin: Option<String> = None;
    let mut section = "";
    for raw in cargo_toml.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            section = line;
            continue;
        }
        if let Some(rest) = line.strip_prefix("name") {
            if let Some(val) = rest.trim_start().strip_prefix('=') {
                let val = val.trim().trim_matches('"').trim_matches('\'');
                if section == "[package]" {
                    pkg_name = val.to_string();
                } else if section == "[[bin]]"
                    && (val == "emit" || val.starts_with("emit-") || val.starts_with("emit_"))
                {
                    emit_bin = Some(val.to_string());
                }
            }
        }
    }
    (pkg_name, emit_bin)
}

/// The crate of a model.
pub(super) struct ModelCrate {
    pub dir: PathBuf,
    pub name: String,
    /// The program in it that writes the SysML.
    pub emitter: Option<String>,
}

impl ModelCrate {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let path = fs::canonicalize(dir);
        let dir = path.map_err(|e| format!("cannot access '{}': {e}", dir.display()))?;
        let manifest = dir.join("Cargo.toml");
        if !manifest.is_file() {
            return Err(format!(
                "no Cargo.toml found in '{}' (pass the model crate directory, e.g. `rsysdsl check ~/my_sys/my_model`)",
                dir.display()
            ));
        }
        let text = fs::read_to_string(&manifest);
        let text = text.map_err(|e| format!("failed to read '{}': {e}", manifest.display()))?;
        let (name, declared) = parse_cargo_emit_info(&text);
        let has_usual = dir.join("src/bin/emit.rs").is_file();
        let emitter = declared.or_else(|| has_usual.then(|| "emit".to_string()));
        Ok(Self { dir, name, emitter })
    }

    fn cargo(&self, command: &[&str]) -> Command {
        let mut cargo = Command::new(std::env::var("CARGO").unwrap_or("cargo".into()));
        cargo.args(command).arg("--manifest-path");
        cargo.arg(self.dir.join("Cargo.toml"));
        cargo
    }

    /// Compiles the model. Returns what is wrong with it.
    pub fn compile(&self) -> Result<Vec<CheckDiagnostic>, String> {
        let mut cargo = self.cargo(&["check"]);
        cargo.args(["--message-format=json", "--color=never"]);
        let run = cargo.output();
        let run = run.map_err(|e| format!("failed to invoke cargo check: {e}"))?;
        if run.status.success() {
            return Ok(Vec::new());
        }
        let messages = String::from_utf8_lossy(&run.stdout);
        let mut out: Vec<_> = messages.lines().filter_map(compiler_error).collect();
        // One wrong name in an attribute is an error at every place the macro wrote it to.
        let mut seen = std::collections::HashSet::new();
        out.retain(|e| seen.insert((e.file.clone(), e.line, e.message.clone())));
        for error in out
            .iter_mut()
            .filter(|e| e.message.contains("`emit_sysml`"))
        {
            error.fix = self.line_to_add();
        }
        if out.is_empty() {
            let text = String::from_utf8_lossy(&run.stderr);
            let message = match text.trim() {
                "" => "cargo check failed",
                text => text,
            };
            let fix = "fix: run `cargo check` inside the crate directory to inspect build setup.";
            let severity = Severity::Error;
            out.push(CheckDiagnostic::new(
                "rustc",
                severity,
                message.into(),
                fix.into(),
            ));
        }
        Ok(out)
    }

    pub fn text_file(&self) -> PathBuf {
        let name = self.name.replace('-', "_");
        self.dir.join("target").join(format!("{name}.sysml"))
    }

    /// Lets the model write itself to `file`. Returns what went wrong, if anything did.
    pub fn emit(&self, emitter: &str, file: &Path) -> Result<Option<CheckDiagnostic>, String> {
        if let Some(parent) = file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut cargo = self.cargo(&["run", "-q"]);
        cargo.args(["--bin", emitter, "--", "-o"]);
        let run = cargo.arg(file).arg("--omit-std").output();
        let run = run.map_err(|e| format!("failed to invoke emit binary `{emitter}`: {e}"))?;
        if run.status.success() {
            return Ok(None);
        }
        let message = String::from_utf8_lossy(&run.stderr).trim().to_string();
        let fix =
            format!("fix: verify `{emitter}` builds and writes valid SysML via build_model().");
        Ok(Some(CheckDiagnostic {
            file: Some("src/bin/emit.rs".into()),
            code: Some("emit_failed".into()),
            ..CheckDiagnostic::new("emit", Severity::Error, message, fix)
        }))
    }
}

/// What `sysml_checks!` is about.
impl ModelCrate {
    /// The warnings that the model allows, as its line `sysml_checks!` says.
    pub fn allowed(&self, emitter: &str) -> Vec<Allowed<'static>> {
        if !self.has_line() {
            return Vec::new();
        }
        let mut cargo = self.cargo(&["run", "-q"]);
        let run = cargo.args(["--bin", emitter, "--", LIST_ALLOWED]).output();
        let listed = run.ok().filter(|run| run.status.success());
        let listed = listed.map_or_else(String::new, |run| {
            String::from_utf8_lossy(&run.stdout).into_owned()
        });
        // Kept for the rest of this short program.
        let listed: &'static str = Box::leak(listed.into_boxed_str());
        let columns = listed.lines().map(|l| l.split('\t').collect::<Vec<_>>());
        columns
            .filter_map(|c| match c[..] {
                [rule, element, reason] => Some(Allowed::new(rule, element, reason)),
                _ => None,
            })
            .collect()
    }

    /// A warning about a model without the line. Only a crate from before the line gets here: the
    /// emit program of a newer one does not compile without it.
    pub fn missing_line(&self) -> Option<CheckDiagnostic> {
        let message = "the model has no `sysml_checks!` line, so `cargo test` does not check it";
        let fix = format!(
            "{}; let src/bin/emit.rs call `{}::emit_sysml()`",
            self.line_to_add(),
            self.name.replace('-', "_")
        );
        let warning = || CheckDiagnostic {
            code: Some("unchecked_model".into()),
            ..CheckDiagnostic::new("checks", Severity::Warning, message.into(), fix)
        };
        (!self.has_line()).then(warning)
    }

    fn has_line(&self) -> bool {
        let lines = |text: &str| {
            text.lines()
                .any(|l| l.contains("sysml_checks!") && !is_comment(l))
        };
        self.sources().iter().any(|text| lines(text))
    }

    /// The line for this model, as advice.
    fn line_to_add(&self) -> String {
        let builder = self.sources().iter().find_map(|text| model_builder(text));
        let (function, package) = builder.unwrap_or(("build_model".into(), "sysml_emit"));
        format!(
            "fix: add the line `{package}::sysml_checks!({function});` after the function `{function}`"
        )
    }

    fn sources(&self) -> Vec<String> {
        fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
            let entries = fs::read_dir(dir).into_iter().flatten().flatten();
            for path in entries.map(|e| e.path()) {
                match path.is_dir() {
                    true => collect(&path, out),
                    false if path.extension().is_some_and(|e| e == "rs") => out.push(path),
                    false => {}
                }
            }
        }
        let mut files = Vec::new();
        collect(&self.dir.join("src"), &mut files);
        files.sort();
        let read = |f: &PathBuf| fs::read_to_string(f).ok();
        files.iter().filter_map(read).collect()
    }
}

fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with("//")
}

/// The function in a source file that builds the complete model, and the package whose
/// `sysml_checks!` is for it.
fn model_builder(source: &str) -> Option<(String, &'static str)> {
    source.lines().filter(|l| !is_comment(l)).find_map(|line| {
        let (name, result) = line.split_once("pub fn ")?.1.split_once("()")?;
        let result = result.trim().strip_prefix("->")?;
        let result = result.split(['{', '=', ';']).next()?.trim();
        match result.rsplit(':').next()? {
            "Model" => Some((name.into(), "sysml_emit")),
            "Network" => Some((name.into(), "sysml_net")),
            _ => None,
        }
    })
}

/// The error in a line of the JSON that cargo writes.
fn compiler_error(line: &str) -> Option<CheckDiagnostic> {
    let line: serde_json::Value = serde_json::from_str(line).ok()?;
    let error = &line["message"];
    if line["reason"] != "compiler-message" || error["level"] != "error" {
        return None;
    }
    let message = error["message"].as_str().unwrap_or("compiler error");
    if message.starts_with("aborting due to") || message.starts_with("could not compile") {
        return None;
    }
    let spans = error["spans"].as_array().map_or(&[][..], Vec::as_slice);
    let primary = spans.iter().find(|s| s["is_primary"] == true);
    let at = primary.or(spans.first()).map(place_in_the_model);
    let notes = error["children"].as_array().into_iter().flatten();
    let code = at.and_then(marked_code);
    let (message, fix) = problem_and_fix(&CompilerError {
        message,
        notes: notes.filter_map(|n| n["message"].as_str()).collect(),
        labels: spans.iter().filter_map(|s| s["label"].as_str()).collect(),
        code: code.as_deref(),
    });
    Some(CheckDiagnostic {
        file: at.and_then(|s| Some(s["file_name"].as_str()?.to_string())),
        line: at.and_then(|s| Some(s["line_start"].as_u64()? as u32)),
        code,
        ..CheckDiagnostic::new("rustc", Severity::Error, message, fix)
    })
}

/// Where the crate itself has the error: a check that a macro writes fails inside the standard
/// library, and the span says step by step where that code came from. Cargo gives the files of the
/// crate as relative paths.
fn place_in_the_model(marked: &serde_json::Value) -> &serde_json::Value {
    let outward = std::iter::successors(Some(marked), |s| s["expansion"].get("span"));
    let is_own = |s: &&serde_json::Value| {
        let file = s["file_name"].as_str();
        file.is_some_and(|f| !f.starts_with('<') && Path::new(f).is_relative())
    };
    outward.into_iter().find(is_own).unwrap_or(marked)
}

/// The first line of the marked code. A reader of the report may not see line numbers.
fn marked_code(span: &serde_json::Value) -> Option<String> {
    let line = span["text"][0]["text"].as_str()?.trim();
    (!line.is_empty()).then(|| line.chars().take(160).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_function_that_builds_the_model() {
        let of = |source| model_builder(source).map(|(name, package)| format!("{package} {name}"));
        let model = of("// pub fn old() -> Model\npub fn build_model() -> sysml_ir::Model {\n}");
        assert_eq!(model.as_deref(), Some("sysml_emit build_model"));
        let network = of("    pub fn network() -> Network = \"lab\";");
        assert_eq!(network.as_deref(), Some("sysml_net network"));
        assert_eq!(of("pub fn mass() -> f64 {"), None);
    }

    #[test]
    fn an_error_inside_a_macro_is_placed_in_the_model() {
        let line = serde_json::json!({"reason": "compiler-message", "message": {
            "level": "error", "message": "evaluation panicked: too long", "children": [],
            "spans": [{"file_name": "/rustc/1/library/core/src/panic.rs", "line_start": 62,
                "is_primary": true, "expansion": {"span": {"file_name": "src/lib.rs",
                "line_start": 7, "text": [{"text": "    pub power: f64,"}]}}}],
        }});
        let found = compiler_error(&line.to_string()).unwrap();
        assert_eq!(found.file.as_deref(), Some("src/lib.rs"));
        assert_eq!(found.line, Some(7));
        assert_eq!(found.code.as_deref(), Some("pub power: f64,"));
    }

    #[test]
    fn parses_emit_bin_name_from_cargo_toml() {
        let toml = r#"
[package]
name = "solar-pump"

[[bin]]
name = "emit-solar-pump"
path = "src/bin/emit.rs"
"#;
        let (pkg, bin) = parse_cargo_emit_info(toml);
        assert_eq!(pkg, "solar-pump");
        assert_eq!(bin.as_deref(), Some("emit-solar-pump"));
    }
}
