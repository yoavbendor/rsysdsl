//! `rsysdsl product-matrix` and the `--product` option of the analysis commands.

use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::OnceLock;

/// The product chosen with `--product` for this run (`budget`, `trade-study`, `what-if`,
/// `refute`): the loaded model is cut down to what that product uses.
static PRODUCT: OnceLock<String> = OnceLock::new();

pub(crate) fn set_product(product: Option<String>) {
    if let Some(p) = product {
        let _ = PRODUCT.set(p);
    }
}

/// The model as the command should see it: one product's slice when `--product` was given.
pub(crate) fn apply_product(model: sysml_ir::Model) -> Result<sysml_ir::Model, String> {
    match PRODUCT.get() {
        Some(p) => sysml_emit::product_line::product_slice(&model, p),
        None => Ok(model),
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum MatrixFormat {
    Json,
    Markdown,
    Csv,
}

pub(crate) fn cmd_product_matrix(
    model_name: &str,
    files: &[PathBuf],
    format: MatrixFormat,
    output: Option<PathBuf>,
    pretty: bool,
) -> ExitCode {
    let model = match crate::load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let matrix = sysml_emit::product_line::product_matrix(&model);
    let text = match format {
        MatrixFormat::Markdown => sysml_emit::product_line::product_matrix_markdown(&matrix),
        MatrixFormat::Csv => sysml_emit::product_line::product_matrix_csv(&matrix),
        MatrixFormat::Json => {
            let r = if pretty {
                serde_json::to_string_pretty(&matrix)
            } else {
                serde_json::to_string(&matrix)
            };
            format!("{}\n", r.unwrap_or_default())
        }
    };
    if let Some(path) = &output {
        if let Err(e) = fs::write(path, &text) {
            eprintln!("error: failed to write '{}': {e}", path.display());
            return ExitCode::from(2);
        }
    }
    print!("{text}");
    if matrix.products.is_empty() {
        eprintln!("note: no product-line roles in this model (see PATTERNS.md Pattern 11)");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum LayerFormat {
    Json,
    Markdown,
}

/// `rsysdsl layer`: a layering proposal (core, module variants, product feature candidates,
/// product attributes) for a model whose products are still mixed in one place.
pub(crate) fn cmd_layer(
    model_name: &str,
    files: &[PathBuf],
    products: &[String],
    variation: Option<&str>,
    format: LayerFormat,
    pretty: bool,
) -> ExitCode {
    let model = match crate::load_files_or_builtin(files, model_name) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    if sysml_emit::product_line::PlIndex::new(&model).is_product_line() {
        eprintln!("note: this model is already layered: see `rsysdsl product-matrix`");
    }
    let (products, source) =
        match sysml_emit::layer_proposal::find_products(&model, products, variation) {
            Ok(found) => found,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
    let proposal = sysml_emit::layer_proposal::propose_layers(&model, &products, &source);
    match format {
        LayerFormat::Markdown => print!(
            "{}",
            sysml_emit::layer_proposal::layer_proposal_markdown(&proposal)
        ),
        LayerFormat::Json => {
            let r = if pretty {
                serde_json::to_string_pretty(&proposal)
            } else {
                serde_json::to_string(&proposal)
            };
            println!("{}", r.unwrap_or_default());
        }
    }
    ExitCode::SUCCESS
}
