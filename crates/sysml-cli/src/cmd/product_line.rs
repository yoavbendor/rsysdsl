//! `product-matrix` and `layer`: which product has which parts, and how to split a model into layers.

use std::path::PathBuf;
use std::process::ExitCode;

use sysml_analyze::layer_proposal::{find_products, layer_proposal_markdown, propose_layers};
use sysml_analyze::product_line::{product_matrix, product_matrix_csv, product_matrix_markdown};

use sysml_ir::products::PlIndex;

use crate::output::{exit, show, show_table, Format, Outcome, TableFormat};
use crate::source::Source;
use crate::tool::Tool;

#[derive(clap::Args)]
pub(crate) struct ProductMatrixArgs {
    #[command(flatten)]
    source: Source,

    /// Output format.
    #[arg(long, value_enum, default_value = "markdown")]
    format: TableFormat,

    /// Also write the output to this file.
    #[arg(short, long)]
    output: Option<PathBuf>,
}

pub(crate) fn cmd_product_matrix(a: ProductMatrixArgs, tool: &Tool) -> Outcome {
    let matrix = product_matrix(&a.source.load(tool)?.model);
    let texts = (product_matrix_markdown as _, product_matrix_csv as _);
    show_table(&matrix, a.format, texts, a.output.as_deref(), tool.pretty)?;
    if matrix.products.is_empty() {
        eprintln!("note: no product-line roles in this model (see PATTERNS.md Pattern 11)");
        return Ok(exit(false));
    }
    Ok(ExitCode::SUCCESS)
}

#[derive(clap::Args)]
pub(crate) struct LayerArgs {
    #[command(flatten)]
    source: Source,

    /// The products (part definitions), comma-separated; default: the variants of a `variation`.
    #[arg(long, value_delimiter = ',')]
    products: Vec<String>,

    /// The `variation part def` that lists the products (default: the one whose variants have the most parts).
    #[arg(long)]
    variation: Option<String>,

    /// Output format.
    #[arg(long, value_enum, default_value = "markdown")]
    format: Format,
}

/// A layering proposal (core, module variants, product feature candidates, product attributes) for
/// a model whose products are still mixed in one place.
pub(crate) fn cmd_layer(a: LayerArgs, tool: &Tool) -> Outcome {
    let model = a.source.load(tool)?.model;
    if PlIndex::new(&model).is_product_line() {
        eprintln!("note: this model is already layered: see `rsysdsl product-matrix`");
    }
    let (products, source) = find_products(&model, &a.products, a.variation.as_deref())?;
    let proposal = propose_layers(&model, &products, &source);
    show(
        &proposal,
        a.format,
        layer_proposal_markdown,
        None,
        tool.pretty,
    )?;
    Ok(ExitCode::SUCCESS)
}
