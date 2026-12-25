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
    /// The model: `.sysml` files.
    #[arg(value_name = "FILE")]
    paths: Vec<PathBuf>,

    /// The model: `.sysml` files. The same as `FILE`, for after other options.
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

pub(crate) fn read_units(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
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

/// Like [`read_units`], but when the files reference `SysmlStd*` packages without defining
/// them (emitted with `emit --omit-std`), append the bundled sysml-std library as an extra
/// unit so validation, lint and trace resolve it.
pub(crate) fn read_units_with_std(files: &[PathBuf]) -> Result<Vec<(String, String)>, String> {
    let mut units = read_units(files)?;
    let references_net = units.iter().any(|(_, t)| t.contains("SysmlStdNet"));
    let defines_net = units.iter().any(|(_, t)| t.contains("package SysmlStdNet"));
    if references_net && !defines_net {
        units.push((
            "<SysmlStdNet>".to_string(),
            sysml_net::STD_NET_SYSML.to_string(),
        ));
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
