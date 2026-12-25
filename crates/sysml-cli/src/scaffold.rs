//! `rsysdsl new`: scaffold a compiling, audit-clean, lint-clean model crate with the
//! layered `Types -> Requirements -> Subsystems -> Context` package structure.

use serde::Serialize;
use std::fs;
use std::path::{Component, Path, PathBuf};

const LIB_TEMPLATE: &str = include_str!("../templates/new/lib.rs.tmpl");
const EMIT_TEMPLATE: &str = include_str!("../templates/new/emit.rs.tmpl");
const PRODUCT_LINE_TEMPLATE: &str = include_str!("../templates/new/product_line.rs.tmpl");
const NETWORK_TEMPLATE: &str = include_str!("../templates/network/lib.rs.tmpl");
const NETWORK_CARGO: &str = include_str!("../templates/network/Cargo.toml.tmpl");
const NETWORK_REPORT: &str = include_str!("../templates/network/net-watch-report.rs.tmpl");
const NETWORK_EMIT: &str = include_str!("../templates/network/emit.rs.tmpl");

/// Names derived from the user-supplied system name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScaffoldNames {
    /// `my_system` (Rust crate / module identifier, default directory name).
    pub snake: String,
    /// `my-system` (Cargo package name).
    pub kebab: String,
    /// `MySystem` (SysML package prefix).
    pub pascal: String,
}

/// JSON summary printed on stdout after a successful scaffold.
#[derive(Debug, Serialize)]
pub struct ScaffoldReport {
    pub ok: bool,
    pub package: String,
    pub crate_name: String,
    pub dir: String,
    pub sysml_packages: Vec<String>,
    pub files: Vec<String>,
    pub workspace_member: Option<String>,
    pub next_steps: Vec<String>,
}

/// Split `name` into lowercase words on `_`, `-`, spaces and camelCase boundaries.
pub fn derive_names(name: &str) -> Result<ScaffoldNames, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("system name must not be empty".into());
    }
    if let Some(bad) = trimmed
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ' ')))
    {
        return Err(format!(
            "invalid character `{bad}` in system name `{trimmed}` (use ASCII letters, digits, `_` or `-`)"
        ));
    }
    let mut words: Vec<String> = Vec::new();
    for chunk in trimmed.split(['_', '-', ' ']).filter(|s| !s.is_empty()) {
        let mut cur = String::new();
        let chars: Vec<char> = chunk.chars().collect();
        for (i, &c) in chars.iter().enumerate() {
            let boundary = c.is_ascii_uppercase()
                && i > 0
                && (chars[i - 1].is_ascii_lowercase()
                    || chars[i - 1].is_ascii_digit()
                    || chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase()));
            if boundary && !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            cur.push(c.to_ascii_lowercase());
        }
        if !cur.is_empty() {
            words.push(cur);
        }
    }
    if !words[0].starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(format!("system name `{trimmed}` must start with a letter"));
    }
    let snake = words.join("_");
    let kebab = words.join("-");
    let pascal = words
        .iter()
        .map(|w| {
            let mut cs = w.chars();
            match cs.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + cs.as_str(),
                None => String::new(),
            }
        })
        .collect();
    Ok(ScaffoldNames {
        snake,
        kebab,
        pascal,
    })
}

/// Verify commands written into the generated `lib.rs` header, relative to the directory the
/// author runs them from (the crate itself when standalone, or the workspace root for repo examples).
fn local_verify_cmds(names: &ScaffoldNames, in_repo_example: bool) -> (String, String) {
    let out = format!("target/{}.sysml", names.snake);
    let bin_name = format!("emit-{}", names.kebab);
    if !in_repo_example {
        (
            "cargo test            # run inside this crate's directory".to_string(),
            format!("cargo run -q --bin {bin_name} -- -o {out} --omit-std"),
        )
    } else {
        (
            format!("cargo test -p {}", names.kebab),
            format!(
                "cargo run -q -p {} --bin {bin_name} -- -o {out} --omit-std",
                names.kebab
            ),
        )
    }
}

fn render(template: &str, names: &ScaffoldNames, in_repo_example: bool) -> String {
    let (test_cmd, emit_cmd) = local_verify_cmds(names, in_repo_example);
    template
        .replace("{{TEST_CMD}}", &test_cmd)
        .replace("{{EMIT_CMD}}", &emit_cmd)
        .replace("{{PASCAL}}", &names.pascal)
        .replace("{{SNAKE}}", &names.snake)
        .replace("{{KEBAB}}", &names.kebab)
}

fn cargo_toml_workspace(names: &ScaffoldNames) -> String {
    format!(
        r#"[package]
name = "{kebab}"
version.workspace = true
edition.workspace = true
license.workspace = true
repository.workspace = true
description = "{pascal} system model (scaffolded by `rsysdsl new --in-repo-example`)"

[[bin]]
name = "emit-{kebab}"
path = "src/bin/emit.rs"

[dependencies]
sysml-dsl = {{ workspace = true }}
sysml-std = {{ workspace = true }}
sysml-emit = {{ workspace = true }}

[dev-dependencies]
sysml-analyze = {{ workspace = true }}
"#,
        kebab = names.kebab,
        pascal = names.pascal
    )
}

fn cargo_toml_standalone(names: &ScaffoldNames, rsysdsl_root: &Path) -> String {
    let dep = |krate: &str| {
        rsysdsl_root
            .join("crates")
            .join(krate)
            .display()
            .to_string()
            .replace('\\', "/")
    };
    format!(
        r#"[package]
name = "{kebab}"
version = "0.1.0"
edition = "2021"
description = "{pascal} system model (out-of-source standalone crate scaffolded by `rsysdsl new`)"

# Out-of-source standalone crate (kept separate from the rsysdsl repository's official examples/).
[workspace]

[[bin]]
name = "emit-{kebab}"
path = "src/bin/emit.rs"

# Absolute path dependencies on the rsysdsl checkout that ran `rsysdsl new`; update them if
# that checkout moves.
[dependencies]
sysml-dsl = {{ path = "{dsl}" }}
sysml-std = {{ path = "{std}" }}
sysml-emit = {{ path = "{emit}" }}

[dev-dependencies]
sysml-analyze = {{ path = "{analyze}" }}
"#,
        kebab = names.kebab,
        pascal = names.pascal,
        dsl = dep("sysml-dsl"),
        std = dep("sysml-std"),
        emit = dep("sysml-emit"),
        analyze = dep("sysml-analyze"),
    )
}

/// Is `dir` an rsysdsl workspace root (root `Cargo.toml` with `[workspace]` + `crates/sysml-dsl`)?
fn is_rsysdsl_root(dir: &Path) -> bool {
    dir.join("crates/sysml-dsl/Cargo.toml").is_file()
        && fs::read_to_string(dir.join("Cargo.toml"))
            .map(|t| t.contains("[workspace]"))
            .unwrap_or(false)
}

/// Find the rsysdsl workspace root: walk up from the current directory, else fall back to the
/// workspace this binary was built from.
pub fn find_rsysdsl_root() -> Option<PathBuf> {
    if let Ok(cwd) = std::env::current_dir() {
        let mut cur: Option<&Path> = Some(cwd.as_path());
        while let Some(dir) = cur {
            if is_rsysdsl_root(dir) {
                return Some(dir.to_path_buf());
            }
            cur = dir.parent();
        }
    }
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if is_rsysdsl_root(&built) {
        return fs::canonicalize(&built).ok();
    }
    None
}

/// Lexically normalize an absolute path (resolve `.`/`..` without touching the filesystem).
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn absolute(path: &Path) -> Result<PathBuf, String> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("failed to read current directory: {e}"))?
            .join(path)
    };
    Ok(normalize(&abs))
}

/// Insert `member` into the `members = [...]` array of a workspace `Cargo.toml`, preserving
/// the existing formatting. Returns `Ok(None)` when the member is already listed.
pub fn add_workspace_member(toml: &str, member: &str) -> Result<Option<String>, String> {
    let quoted = format!("\"{member}\"");
    let ws_start = toml
        .find("[workspace]")
        .ok_or("root Cargo.toml has no `[workspace]` table")?;
    let members_rel = toml[ws_start..]
        .find("members")
        .ok_or("root Cargo.toml `[workspace]` has no `members` array")?;
    let members_at = ws_start + members_rel;
    let open = members_at
        + toml[members_at..]
            .find('[')
            .ok_or("malformed `members` array (missing `[`)")?;
    let close = open
        + toml[open..]
            .find(']')
            .ok_or("malformed `members` array (missing `]`)")?;
    let body = &toml[open + 1..close];
    if body.contains(&quoted) {
        return Ok(None);
    }

    let mut out = String::with_capacity(toml.len() + member.len() + 16);
    if body.contains('\n') {
        // Multi-line array: append a new line using the indentation of the last entry.
        let entries_end = open + 1 + body.trim_end().len();
        let last_line = body.trim_end().lines().last().unwrap_or("");
        let indent: String = last_line
            .chars()
            .take_while(|c| c.is_whitespace())
            .collect();
        let indent = if indent.is_empty() {
            "    ".to_string()
        } else {
            indent
        };
        let needs_comma = !body.trim().is_empty() && !body.trim_end().ends_with(',');
        out.push_str(&toml[..entries_end]);
        if needs_comma {
            out.push(',');
        }
        out.push('\n');
        out.push_str(&indent);
        out.push_str(&quoted);
        out.push(',');
        out.push_str(&toml[entries_end..]);
    } else {
        // Single-line array: `members = ["a", "b"]`.
        let trimmed = body.trim_end();
        let entries_end = open + 1 + trimmed.len();
        out.push_str(&toml[..entries_end]);
        if trimmed.trim().is_empty() {
            out.push_str(&quoted);
        } else if trimmed.ends_with(',') {
            out.push(' ');
            out.push_str(&quoted);
        } else {
            out.push_str(", ");
            out.push_str(&quoted);
        }
        out.push_str(&toml[entries_end..]);
    }
    Ok(Some(out))
}

/// Default out-of-source directory for user models: `~/my_sys/<snake_name>`.
fn default_out_of_source_dir(snake: &str, root: &Path) -> PathBuf {
    let base = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| root.parent().unwrap_or(root).to_path_buf());
    normalize(&base.join("my_sys").join(snake))
}

/// Generate the crate. Defaults to an out-of-source standalone crate at `~/my_sys/<snake_name>`.
/// Pass `in_repo_example = true` only when adding an official example inside `<root>/examples/`.
/// The four layer modules, in `build_model` order: (Rust module, SysML package suffix).
pub const LAYERS: [(&str, &str); 4] = [
    ("types", "Types"),
    ("requirements", "Requirements"),
    ("subsystems", "Subsystems"),
    ("context", "Context"),
];

/// The product-line layer modules (`rsysdsl new --product-line`), in `build_model` order.
pub const PRODUCT_LINE_LAYERS: [(&str, &str); 4] = [
    ("modules", "Modules"),
    ("core", "Core"),
    ("features", "Features"),
    ("products", "Products"),
];

/// Tests for a split crate: generic (audit + lint + TBD ledger), so they keep passing once
/// the placeholders are replaced by the real model.
const SPLIT_TESTS: &str = r#"#[cfg(test)]
mod tests {
    use super::*;
    use sysml_analyze::{audit_model_with_stdlib, lint_model};
    use sysml_emit::emit_model;

    #[test]
    fn model_emits_and_audits_zero_errors_zero_warnings() {
        let model = build_model();
        let sysml = emit_model(&model);
        assert!(sysml.contains("package {{PASCAL}}Context"));

        let audit = audit_model_with_stdlib("{{SNAKE}}", &model, None, None, true);
        assert!(audit.stdlib_loaded, "OMG sysml.library must be loaded");
        assert!(
            audit.ok && audit.validation_errors == 0 && audit.validation_warnings == 0,
            "{{SNAKE}} audit failed: {audit:#?}\n--- SYSML ---\n{sysml}"
        );
    }

    #[test]
    fn model_is_lint_clean() {
        let report = lint_model("{{SNAKE}}", &build_model());
        assert!(report.clean, "lint findings: {:#?}", report.findings);
    }

    #[test]
    fn every_tbd_has_a_reason() {
        for t in sysml_analyze::collect_tbd_ledger(&build_model()) {
            assert!(!t.reason.trim().is_empty(), "TBD without a reason: {t:#?}");
        }
    }
}
"#;

/// Cut each `#[sysml::package]` module (with the doc comment above it) out of the rendered
/// single-file `lib.rs` into its own file, leave `include!("<module>.rs");` in its place, and
/// swap the placeholder-specific tests for [`SPLIT_TESTS`]. Every package gets
/// `require_source`, so a valued attribute without a `/// Source:` line is a compile error.
pub fn split_lib(
    lib: &str,
    names: &ScaffoldNames,
) -> Result<(String, Vec<(String, String)>), String> {
    split_lib_layers(lib, names, &LAYERS, false)
}

/// [`split_lib`] over any set of layer modules. `product_line` keeps the template's own tests
/// (they are generic already) and writes the product-line note.
pub fn split_lib_layers(
    lib: &str,
    names: &ScaffoldNames,
    layers: &[(&str, &str)],
    product_line: bool,
) -> Result<(String, Vec<(String, String)>), String> {
    let mut out = lib.to_string();
    let mut files = Vec::new();
    for (module, suffix) in layers {
        let marker = format!("#[sysml::package(name = \"{}{}\"", names.pascal, suffix);
        let at = out
            .find(&marker)
            .ok_or_else(|| format!("scaffold template has no `{marker}`"))?;
        // start of the doc comment block directly above the package attribute
        let mut start = out[..at].rfind('\n').map_or(0, |i| i + 1);
        while start > 0 {
            let prev = out[..start - 1].rfind('\n').map_or(0, |i| i + 1);
            if out[prev..start].trim_start().starts_with("///") {
                start = prev;
            } else {
                break;
            }
        }
        let open_pat = format!("pub mod {module} {{");
        let open = at
            + out[at..]
                .find(&open_pat)
                .ok_or_else(|| format!("scaffold template has no `{open_pat}`"))?
            + open_pat.len();
        let mut depth = 1usize;
        let mut end = open;
        for (i, c) in out[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        if depth != 0 {
            return Err(format!("unbalanced braces in `{module}` module"));
        }
        let body = out[start..end].replacen(&marker, &format!("{marker}, require_source"), 1);
        // placeholder payload values have no source: make them TBDs so `require_source` holds
        let body = body.replace(
            "#[sysml::attr(default = 0.0, unit = \"W\")]",
            "#[sysml::attr(unit = \"W\", tbd_value = \"placeholder: replace with the value from the source\")]",
        );
        files.push((format!("src/{module}.rs"), format!("{body}\n")));
        out.replace_range(start..end, &format!("include!(\"{module}.rs\");"));
    }
    if !product_line {
        let tests_at = out
            .find("#[cfg(test)]")
            .ok_or("scaffold template has no tests module")?;
        out.truncate(tests_at);
        out.push_str(
            &SPLIT_TESTS
                .replace("{{PASCAL}}", &names.pascal)
                .replace("{{SNAKE}}", &names.snake),
        );
    }
    let listed = layers
        .iter()
        .map(|(m, _)| format!("`src/{m}.rs`"))
        .collect::<Vec<_>>()
        .join(", ");
    let note = format!(
        "//! Split layout: each package lives in its own file ({listed}); edit those, not this\n\
         //! file. Every attribute with a value needs a `/// Source: <doc> › <section> (line N): \"quote\"` line.\n\n"
    );
    let first_code = out.find("\nuse ").map_or(0, |i| i + 1);
    out.insert_str(first_code, &note);
    Ok((out, files))
}

/// The directory of a user's new crate: free, and outside of the rsysdsl checkout.
fn user_dir(names: &ScaffoldNames, dir: Option<PathBuf>, root: &Path) -> Result<PathBuf, String> {
    let target = match dir {
        Some(d) => absolute(&d)?,
        None => default_out_of_source_dir(&names.snake, root),
    };
    if target.starts_with(root) {
        return Err(format!(
            "refusing to scaffold user model inside the rsysdsl repository ('{}'): user models must live out-of-source (default: ~/my_sys/{}, or pass --dir <path-outside-rsysdsl>). Maintainers adding an official example must pass --in-repo-example.",
            target.display(),
            names.snake
        ));
    }
    free(target)
}

fn free(target: PathBuf) -> Result<PathBuf, String> {
    if target.exists() {
        return Err(format!(
            "refusing to overwrite existing path '{}'",
            target.display()
        ));
    }
    Ok(target)
}

fn checkout() -> Result<PathBuf, String> {
    let root = find_rsysdsl_root().ok_or(
        "could not locate the rsysdsl workspace (run `rsysdsl new` from inside the rsysdsl checkout)",
    )?;
    Ok(normalize(&root))
}

fn write_files(files: &[(PathBuf, String)]) -> Result<(), String> {
    for (path, content) in files {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
        }
        fs::write(path, content)
            .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
    }
    Ok(())
}

/// Scaffold a network: a crate with a camera, a switch and an ECU, and the two binaries that
/// `net-watch` and `net-sim` need.
pub fn scaffold_network(name: &str, dir: Option<PathBuf>) -> Result<ScaffoldReport, String> {
    let names = derive_names(name)?;
    let root = checkout()?;
    let target = user_dir(&names, dir, &root)?;
    let sysml_net = root.join("crates/sysml-net").display().to_string();
    let files: Vec<(PathBuf, String)> = [
        ("Cargo.toml", NETWORK_CARGO),
        ("src/lib.rs", NETWORK_TEMPLATE),
        ("src/bin/net-watch-report.rs", NETWORK_REPORT),
        ("src/bin/emit.rs", NETWORK_EMIT),
    ]
    .map(|(path, template)| {
        let text = render(template, &names, false);
        let text = text.replace("{{SYSML_NET}}", &sysml_net.replace('\\', "/"));
        (target.join(path), text)
    })
    .into();
    write_files(&files)?;
    Ok(ScaffoldReport {
        ok: true,
        package: names.kebab.clone(),
        crate_name: names.snake.clone(),
        dir: target.display().to_string(),
        sysml_packages: vec![format!("{}Model", names.pascal)],
        files: files.iter().map(|(p, _)| p.display().to_string()).collect(),
        workspace_member: None,
        next_steps: vec![
            format!("cd {}", target.display()),
            "rsysdsl net-watch --once".into(),
            format!("cargo run -q --bin emit > {}.sysml", names.snake),
            format!("rsysdsl net-sim {}.sysml --out run", names.snake),
            "rsysdsl net-view run -o run.html".into(),
        ],
    })
}

/// Scaffold a model crate; `split` gives the one-file-per-package layout, `product_line` the
/// four product-line layers (modules, product core, product features, products).
pub fn scaffold_with(
    name: &str,
    dir: Option<PathBuf>,
    in_repo_example: bool,
    split: bool,
    product_line: bool,
) -> Result<ScaffoldReport, String> {
    let names = derive_names(name)?;
    let norm_root = checkout()?;
    let target = match dir {
        Some(d) if in_repo_example => free(absolute(&d)?)?,
        None if in_repo_example => free(norm_root.join("examples").join(&names.snake))?,
        dir => user_dir(&names, dir, &norm_root)?,
    };

    // Validate workspace registration before writing anything.
    let mut new_root_toml: Option<(PathBuf, String, String)> = None;
    if in_repo_example {
        let rel = target.strip_prefix(&norm_root).map_err(|_| {
            format!(
                "'{}' is outside the rsysdsl workspace '{}'; omit `--in-repo-example` for a standalone crate",
                target.display(),
                norm_root.display()
            )
        })?;
        let member = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let toml_path = norm_root.join("Cargo.toml");
        let toml = fs::read_to_string(&toml_path)
            .map_err(|e| format!("failed to read '{}': {e}", toml_path.display()))?;
        if let Some(updated) = add_workspace_member(&toml, &member)? {
            new_root_toml = Some((toml_path, updated, member));
        }
    }

    let cargo_toml = if in_repo_example {
        cargo_toml_workspace(&names)
    } else {
        cargo_toml_standalone(&names, &norm_root)
    };
    let template = if product_line {
        PRODUCT_LINE_TEMPLATE
    } else {
        LIB_TEMPLATE
    };
    let lib = render(template, &names, in_repo_example);
    let mut files: Vec<(PathBuf, String)> = vec![(target.join("Cargo.toml"), cargo_toml)];
    if split {
        let (lib, parts) = if product_line {
            split_lib_layers(&lib, &names, &PRODUCT_LINE_LAYERS, true)?
        } else {
            split_lib(&lib, &names)?
        };
        files.push((target.join("src/lib.rs"), lib));
        files.extend(parts.into_iter().map(|(p, c)| (target.join(p), c)));
    } else {
        files.push((target.join("src/lib.rs"), lib));
    }
    files.push((
        target.join("src/bin/emit.rs"),
        render(EMIT_TEMPLATE, &names, in_repo_example),
    ));
    write_files(&files)?;

    let workspace_member = match new_root_toml {
        Some((path, updated, member)) => {
            fs::write(&path, updated)
                .map_err(|e| format!("failed to update '{}': {e}", path.display()))?;
            Some(member)
        }
        None => None,
    };

    let bin_name = format!("emit-{}", names.kebab);
    let (test_cmd, emit_cmd, out) = if !in_repo_example {
        let manifest = target.join("Cargo.toml").display().to_string();
        let out = target
            .join(format!("target/{}.sysml", names.snake))
            .display()
            .to_string();
        (
            format!("cargo test --manifest-path {manifest}"),
            format!(
                "cargo run -q --manifest-path {manifest} --bin {bin_name} -- -o {out} --omit-std"
            ),
            out,
        )
    } else {
        let out = format!("target/{}.sysml", names.snake);
        (
            format!("cargo test -p {}", names.kebab),
            format!(
                "cargo run -q -p {} --bin {bin_name} -- -o {out} --omit-std",
                names.kebab
            ),
            out,
        )
    };

    Ok(ScaffoldReport {
        ok: true,
        package: names.kebab.clone(),
        crate_name: names.snake.clone(),
        dir: target.display().to_string(),
        sysml_packages: if product_line {
            ["Modules", "Core", "Features", "Products"]
        } else {
            ["Types", "Requirements", "Subsystems", "Context"]
        }
        .iter()
        .map(|l| format!("{}{l}", names.pascal))
        .collect(),
        files: files.iter().map(|(p, _)| p.display().to_string()).collect(),
        workspace_member,
        next_steps: vec![
            test_cmd,
            emit_cmd,
            format!("rsysdsl audit --files {out} --stdlib --strict --pretty"),
            format!("rsysdsl lint --files {out} --strict --format markdown"),
        ]
        .into_iter()
        .chain(
            product_line.then(|| format!("rsysdsl product-matrix --files {out} --format markdown")),
        )
        .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_names_from_any_case() {
        for input in [
            "my_system",
            "my-system",
            "MySystem",
            "mySystem",
            "My System",
        ] {
            let n = derive_names(input).unwrap();
            assert_eq!(n.snake, "my_system", "{input}");
            assert_eq!(n.kebab, "my-system", "{input}");
            assert_eq!(n.pascal, "MySystem", "{input}");
        }
        assert_eq!(derive_names("HVACUnit2").unwrap().snake, "hvac_unit2");
        assert!(derive_names("2fast").is_err());
        assert!(derive_names("bad/name").is_err());
        assert!(derive_names("").is_err());
    }

    #[test]
    fn adds_member_to_multiline_array_preserving_format() {
        let toml = "[workspace]\nresolver = \"2\"\nmembers = [\n    \"crates/a\",\n    \"examples/b\",\n]\nexclude = [\n    \"x\",\n]\n";
        let out = add_workspace_member(toml, "examples/new_one")
            .unwrap()
            .unwrap();
        assert_eq!(
            out,
            "[workspace]\nresolver = \"2\"\nmembers = [\n    \"crates/a\",\n    \"examples/b\",\n    \"examples/new_one\",\n]\nexclude = [\n    \"x\",\n]\n"
        );
        assert!(add_workspace_member(&out, "examples/new_one")
            .unwrap()
            .is_none());

        let no_trailing = "[workspace]\nmembers = [\n  \"a\"\n]\n";
        assert_eq!(
            add_workspace_member(no_trailing, "b").unwrap().unwrap(),
            "[workspace]\nmembers = [\n  \"a\",\n  \"b\",\n]\n"
        );
    }

    #[test]
    fn adds_member_to_single_line_array() {
        let toml = "[workspace]\nmembers = [\"a\", \"b\"]\n";
        assert_eq!(
            add_workspace_member(toml, "c").unwrap().unwrap(),
            "[workspace]\nmembers = [\"a\", \"b\", \"c\"]\n"
        );
        assert_eq!(
            add_workspace_member("[workspace]\nmembers = []\n", "c")
                .unwrap()
                .unwrap(),
            "[workspace]\nmembers = [\"c\"]\n"
        );
    }
}
