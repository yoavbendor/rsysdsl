//! Where a command's model comes from: SysML files, or a model built into the program.

use std::fs;
use std::path::PathBuf;

use sysml_ir::{Model, VerificationReport};
use sysml_lift::lift_sysml_units;

use crate::tool::Tool;

/// Files by name, with their text.
pub(crate) type Units = Vec<(String, String)>;

#[derive(clap::Args)]
#[group(required = true)]
pub(crate) struct Source {
    /// The model: `.msysml` or `.sysml` files.
    #[arg(value_name = "FILE")]
    paths: Vec<PathBuf>,

    /// The model: `.msysml` or `.sysml` files. The same as `FILE`, for after other options.
    #[arg(long, num_args = 1.., value_name = "FILE")]
    files: Vec<PathBuf>,

    /// A model built into this program, instead of files.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["paths", "files"])]
    model: Option<String>,
}

/// A [`Source`], cut down to one product if asked for.
#[derive(clap::Args)]
pub(crate) struct ProductSource {
    #[command(flatten)]
    source: Source,

    /// Product line: analyze only this product (its core, product features, modules and variants).
    #[arg(long)]
    product: Option<String>,
}

pub(crate) struct Loaded {
    /// The file, `3 files`, or the name of the built-in model.
    pub(crate) label: String,
    pub(crate) model: Model,
    /// The files that the model was read from; none for a built-in model.
    pub(crate) units: Option<Units>,
}

impl Source {
    pub(crate) fn files(&self) -> Vec<PathBuf> {
        [&self.paths[..], &self.files[..]].concat()
    }

    /// Whether the model is written as `.msysml`, so that what to do is told in its words.
    pub(crate) fn is_msysml(&self) -> bool {
        self.model.is_none() && self.files().iter().any(|f| is_msysml(f))
    }

    /// The text of the files, with the library packages that they use; `None` for a built-in model.
    pub(crate) fn units(&self) -> Result<Option<Units>, String> {
        match &self.model {
            Some(_) => Ok(None),
            None => read_units_with_std(&self.files()).map(Some),
        }
    }

    pub(crate) fn load(&self, tool: &Tool) -> Result<Loaded, String> {
        let units = self.units()?;
        let model = match (&units, &self.model) {
            (Some(units), _) => lifted_model(units)?,
            (None, name) => (tool.model(name.as_deref().unwrap_or_default())?.model)(),
        };
        let label = match (&self.model, &self.files()[..]) {
            (Some(name), _) => name.clone(),
            (None, [file]) => file.display().to_string(),
            (None, files) => format!("{} files", files.len()),
        };
        Ok(Loaded {
            label,
            model,
            units,
        })
    }

    /// The results of the built-in model's simulations (`--verify`).
    pub(crate) fn verification(&self, tool: &Tool) -> Result<VerificationReport, String> {
        let Some(name) = &self.model else {
            return Err(
                "`--verify` is only supported for executable built-in models, not `--files`".into(),
            );
        };
        tool.model(name)?.verify()
    }
}

impl ProductSource {
    pub(crate) fn load(&self, tool: &Tool) -> Result<Model, String> {
        let model = self.source.load(tool)?.model;
        match &self.product {
            Some(product) => sysml_ir::products::product_slice(&model, product),
            None => Ok(model),
        }
    }
}

/// The model in `units`, unless a part of them cannot be read.
pub(crate) fn lifted_model(units: &[(String, String)]) -> Result<Model, String> {
    let lifted = lift_sysml_units(units);
    match lifted.parse_errors.is_empty() {
        true => Ok(lifted.model),
        false => Err(lifted.parse_errors.join("\nerror: ")),
    }
}

/// The files as they are; a `.msysml` file as the SysML that it says.
pub(crate) fn read_as_sysml(files: &[PathBuf]) -> Result<Units, String> {
    match files.iter().any(|p| is_msysml(p)) {
        true => read_msysml_units(files),
        false => read_units(files),
    }
}

fn read_units(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut units = Vec::with_capacity(files.len());
    for path in files {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
        units.push((path.display().to_string(), content));
    }
    Ok(units)
}

/// Name of the synthetic unit holding the sysml-std library when it is auto-loaded.
const SYSML_STD_UNIT: &str = "<sysml-std>";

/// True when `path` is a `.msysml` micro-DSL source file.
pub(crate) fn is_msysml(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("msysml"))
}

/// Format [`sysml_micro::MicroReport`] diagnostics for CLI error output.
pub(crate) fn format_micro_errors(report: &sysml_micro::MicroReport) -> String {
    report
        .diagnostics
        .iter()
        .filter(|d| d.severity == sysml_ir::Severity::Error)
        .map(|d| match d.line {
            Some(line) => format!("[{}] line {line}: {}\n  fix: {}", d.code, d.problem, d.fix),
            None => format!("[{}] {}\n  fix: {}", d.code, d.problem, d.fix),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Load one or more `.msysml` files into a [`sysml_micro::MicroSession`].
pub(crate) fn load_msysml_session(
    files: &[PathBuf],
    audit_stdlib: bool,
) -> Result<(sysml_micro::MicroSession, sysml_micro::MicroReport), sysml_micro::MicroReport> {
    let mut session = sysml_micro::MicroSession::new();
    let mut last_report = session.apply_patch("", false);
    for (idx, path) in files.iter().enumerate() {
        let content = match fs::read_to_string(path) {
            Ok(c) => c,
            Err(e) => {
                let mut rep = session.apply_patch("", false);
                rep.ok = false;
                rep.error_count = 1;
                rep.diagnostics = vec![sysml_micro::MicroDiagnostic {
                    code: "file_not_read".into(),
                    severity: sysml_ir::Severity::Error,
                    element: path.display().to_string(),
                    problem: format!("failed to read '{}': {e}", path.display()),
                    fix: "pass an existing readable .msysml file path".into(),
                    line: None,
                    col_start: None,
                    col_end: None,
                }];
                return Err(rep);
            }
        };
        let audit_here = audit_stdlib && idx + 1 == files.len();
        last_report = apply_msysml(&mut session, &content, audit_here);
        if !last_report.ok {
            return Err(last_report);
        }
    }
    Ok((session, last_report))
}

/// Add the packages of a `.msysml` text to the session, and check them and its `net Name { ... }`.
pub(crate) fn apply_msysml(
    session: &mut sysml_micro::MicroSession,
    text: &str,
    audit_stdlib: bool,
) -> sysml_micro::MicroReport {
    let (packages, net) = sysml_micro::split_net(text);
    let mut report = session.apply_patch(&packages, audit_stdlib);
    for d in net.iter().flat_map(|net| network_findings(net)) {
        match d.severity {
            sysml_ir::Severity::Error => report.error_count += 1,
            _ => report.warning_count += 1,
        }
        report.ok &= d.severity != sysml_ir::Severity::Error;
        report.diagnostics.push(d);
    }
    report
}

#[cfg(feature = "net")]
fn network_findings(net: &str) -> Vec<sysml_micro::MicroDiagnostic> {
    match sysml_net::net::text::check(net) {
        Err(e) => vec![sysml_micro::net_error(&e)],
        Ok((_, findings)) => findings
            .iter()
            .map(|f| sysml_micro::net_finding(&f.check, f.severity, &f.message, net))
            .collect(),
    }
}

#[cfg(not(feature = "net"))]
fn network_findings(_: &str) -> Vec<sysml_micro::MicroDiagnostic> {
    vec![sysml_micro::net_error(NO_NETWORKS)]
}

#[cfg(not(feature = "net"))]
const NO_NETWORKS: &str = "this `rsysdsl` was built without networks (feature `net`)";

/// The networks of `.msysml` files as SysML.
fn network_units(files: &[PathBuf]) -> Result<Units, String> {
    let mut units = Units::new();
    for (name, text) in read_units(files)? {
        if let (_, Some(net)) = sysml_micro::split_net(&text) {
            let sysml = network_sysml(&net).map_err(|e| format!("'{name}': {e}"))?;
            units.push((format!("{name}#net"), sysml));
        }
    }
    Ok(units)
}

#[cfg(feature = "net")]
fn network_sysml(net: &str) -> Result<String, String> {
    crate::net::network_sysml(net)
}

#[cfg(not(feature = "net"))]
fn network_sysml(_: &str) -> Result<String, String> {
    Err(NO_NETWORKS.into())
}

fn read_msysml_units(files: &[PathBuf]) -> Result<Units, String> {
    let (msysml, other): (Vec<_>, Vec<_>) = files.iter().cloned().partition(|p| is_msysml(p));
    let (session, _) =
        load_msysml_session(&msysml, false).map_err(|rep| format_micro_errors(&rep))?;
    let full = session.sysml_model();
    let (tool_pkgs, user_pkgs): (Vec<_>, Vec<_>) = full
        .packages
        .into_iter()
        .partition(|pkg| pkg.comes_with_the_tool());
    let mut units = Vec::new();
    if !other.is_empty() {
        units.extend(read_units(&other)?);
    }
    let label = msysml[0].display().to_string();
    units.push((label, sysml_emit::emit_model(&Model::new(user_pkgs))));
    units.extend(network_units(&msysml)?);
    if !tool_pkgs.is_empty() {
        units.push((
            SYSML_STD_UNIT.to_string(),
            sysml_emit::emit_model(&Model::new(tool_pkgs)),
        ));
    }
    Ok(units)
}

/// Like [`read_as_sysml`], but when the files reference `SysmlStd*` packages without defining
/// them (emitted with `emit --omit-std`), append the bundled sysml-std library as an extra
/// unit so validation, lint and trace resolve it.
pub(crate) fn read_units_with_std(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut units = read_as_sysml(files)?;
    #[cfg(feature = "net")]
    {
        let references_net = units.iter().any(|(_, t)| t.contains("SysmlStdNet"));
        let defines_net = units.iter().any(|(_, t)| t.contains("package SysmlStdNet"));
        if references_net && !defines_net {
            units.push((
                "<SysmlStdNet>".to_string(),
                sysml_net::STD_NET_SYSML.to_string(),
            ));
        }
    }
    let references_std = units.iter().any(|(_, t)| {
        t.match_indices("SysmlStd")
            .any(|(i, _)| !t[i..].starts_with("SysmlStdNet"))
    });
    let defines_std = units
        .iter()
        .any(|(_, t)| t.contains("library package SysmlStd") || t.contains("package SysmlStd"));
    if references_std && !defines_std {
        let mut std_pkgs = sysml_std::std_packages();
        if units
            .iter()
            .any(|(_, t)| t.contains(sysml_ir::PRODUCT_LINE_PACKAGE))
        {
            std_pkgs.push(sysml_ir::product_line_metadata_package());
        }
        if units
            .iter()
            .any(|(_, t)| t.contains(sysml_ir::UNITS_METADATA_PACKAGE))
        {
            std_pkgs.push(sysml_ir::metadata::units_metadata_package());
        }
        let std_model = sysml_ir::Model::new(std_pkgs);
        units.push((
            SYSML_STD_UNIT.to_string(),
            sysml_emit::emit_model(&std_model),
        ));
    }
    Ok(units)
}
