//! Shared command-line driver for model crates' `src/bin/emit.rs`.
//!
//! ```text
//! emit [-o <model.sysml>] [--omit-std] [--std-out <sysml_std.sysml>]
//! ```
//! - `-o` / `--output`: write the emitted SysML to a file (default: stdout).
//! - `--omit-std`: leave the `sysml-std` library packages (`SysmlStd*`) out of the output so
//!   the file holds only the model's own packages. `rsysdsl audit|lint|trace-matrix|view
//!   --files ...` load the sysml-std library automatically when a file references it.
//! - `--std-out <path>`: also write the `SysmlStd*` packages the model uses to their own file
//!   (implies `--omit-std`), e.g. for tools other than `rsysdsl`.
//! - `--product <Name>`: only what that product of a product line uses (its core, product
//!   features, modules and variants; other products and unused modules are left out).
//! - `--as-variation`: add the products as one SysML `variation` (for tools and the
//!   design-space operators that expect one).
//! - `--split <dir>`: write each package to `<dir>/<Package>.sysml` (modules, core, product
//!   features, each product package, and the libraries) instead of one file.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use sysml_ir::{Model, Package};

use crate::emit::emit_model;

/// `true` for packages of the `sysml-std` engineering library (`SysmlStdFlows`, ...).
pub fn is_sysml_std_package(pkg: &Package) -> bool {
    pkg.name.starts_with("SysmlStd")
}

/// Split a model into (model packages, sysml-std library packages) and emit each.
/// Requirement references are qualified against the full model before splitting.
pub fn emit_model_split_std(model: &Model) -> (String, String) {
    let full = crate::resolve::qualify_requirement_refs(model);
    let (mut std_pkgs, own): (Vec<Package>, Vec<Package>) =
        full.packages.into_iter().partition(is_sysml_std_package);
    // Budget roles reference `SysmlStdBudget`, which travels with the std half.
    let own_model = Model::new(own);
    if crate::emit::model_has_budget_roles(&own_model)
        && !std_pkgs
            .iter()
            .any(|p| p.name == sysml_ir::BUDGET_METADATA_PACKAGE)
    {
        std_pkgs.push(crate::emit::budget_metadata_package());
    }
    if crate::emit::model_has_pl_roles(&own_model)
        && !std_pkgs
            .iter()
            .any(|p| p.name == sysml_ir::PRODUCT_LINE_PACKAGE)
    {
        std_pkgs.push(sysml_ir::product_line_metadata_package());
    }
    // So does `SysmlStdUnits`, when the model half uses the `Unit` metadata.
    let own_text = crate::emit::emit_model_with(&own_model, false);
    let std_model = Model::new(std_pkgs);
    let mut std_text = emit_model(&std_model);
    if crate::emit::needs_units_package(&std_model, &own_text)
        && !std_text.contains(&format!("package {}", sysml_ir::UNITS_METADATA_PACKAGE))
    {
        std_text.push('\n');
        std_text.push_str(&crate::emit::emit_package(
            &crate::emit::units_metadata_package(),
        ));
    }
    (own_text, std_text)
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create directory '{}': {e}", parent.display()))?;
        }
    }
    fs::write(path, text).map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
    eprintln!("wrote {} ({} bytes)", path.display(), text.len());
    Ok(())
}

/// Parse `std::env::args()` and emit `model` (see the module docs for flags).
pub fn main(model: &Model) -> ExitCode {
    run(std::env::args().skip(1), model)
}

/// Testable core of [`main`].
pub fn run(args: impl IntoIterator<Item = String>, model: &Model) -> ExitCode {
    let mut out_path: Option<PathBuf> = None;
    let mut std_out: Option<PathBuf> = None;
    let mut omit_std = false;
    let mut product: Option<String> = None;
    let mut as_variation = false;
    let mut split: Option<PathBuf> = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-o" | "--output" | "--std-out" => match args.next() {
                Some(p) if arg == "--std-out" => std_out = Some(PathBuf::from(p)),
                Some(p) => out_path = Some(PathBuf::from(p)),
                None => {
                    eprintln!("error: missing path after {arg}");
                    return ExitCode::from(2);
                }
            },
            "--omit-std" => omit_std = true,
            "--as-variation" => as_variation = true,
            "--product" | "--split" => match args.next() {
                Some(v) if arg == "--product" => product = Some(v),
                Some(v) => split = Some(PathBuf::from(v)),
                None => {
                    eprintln!("error: missing value after {arg}");
                    return ExitCode::from(2);
                }
            },
            other => {
                eprintln!(
                    "usage: emit [-o <output.sysml>] [--omit-std] [--std-out <std.sysml>] [--product <Name>] [--as-variation] [--split <dir>] (unexpected argument `{other}`)"
                );
                return ExitCode::from(2);
            }
        }
    }

    let model = match product_line_view(model, product.as_deref(), as_variation) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let model = &model;
    if let Some(dir) = &split {
        return match write_split(dir, model) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(2)
            }
        };
    }
    let (sysml, std_text) = if omit_std || std_out.is_some() {
        emit_model_split_std(model)
    } else {
        (emit_model(model), String::new())
    };

    if let Some(path) = &std_out {
        if let Err(e) = write_file(path, &std_text) {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    }
    if let Some(path) = out_path {
        if let Err(e) = write_file(&path, &sysml) {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    } else {
        print!("{sysml}");
    }
    ExitCode::SUCCESS
}

/// The model `emit` writes: one product's slice and/or the products as a variation.
pub fn product_line_view(
    model: &Model,
    product: Option<&str>,
    as_variation: bool,
) -> Result<Model, String> {
    let mut m = match product {
        Some(p) => crate::product_line::product_slice(model, p)?,
        None => model.clone(),
    };
    if as_variation {
        m = crate::product_line::with_product_variation(&m)?;
    }
    Ok(m)
}

/// `<dir>/<Package>.sysml` per top-level package (`emit --split`).
pub fn write_split(dir: &Path, model: &Model) -> Result<(), String> {
    for (name, text) in crate::emit::emit_packages_separately(model) {
        write_file(&dir.join(format!("{name}.sysml")), &text)?;
    }
    Ok(())
}
