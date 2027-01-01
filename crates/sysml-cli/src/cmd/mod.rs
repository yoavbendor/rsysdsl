//! The commands on models, one function each, with the options it takes.

use clap::ValueEnum;
use sysml_analyze::ModelAspect;
use sysml_view::{ViewerTheme, ViewerView};

mod analysis;
mod explain;
mod io;
mod product_line;
mod quality;
mod requirements;
mod sim;

pub(crate) use analysis::*;
pub(crate) use explain::*;
pub(crate) use io::*;
pub(crate) use product_line::*;
pub(crate) use quality::*;
pub(crate) use sim::*;

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum CliAspect {
    Thermal,
    Power,
    Comms,
    Safety,
    Latency,
    Mechanics,
    Hmi,
}

impl From<CliAspect> for ModelAspect {
    fn from(a: CliAspect) -> Self {
        match a {
            CliAspect::Thermal => ModelAspect::Thermal,
            CliAspect::Power => ModelAspect::Power,
            CliAspect::Comms => ModelAspect::Comms,
            CliAspect::Safety => ModelAspect::Safety,
            CliAspect::Latency => ModelAspect::Latency,
            CliAspect::Mechanics => ModelAspect::Mechanics,
            CliAspect::Hmi => ModelAspect::Hmi,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum CliPhase {
    Concept,
    Preliminary,
    Detailed,
    Release,
}

impl From<CliPhase> for sysml_ir::TbdPhase {
    fn from(p: CliPhase) -> Self {
        match p {
            CliPhase::Concept => sysml_ir::TbdPhase::Concept,
            CliPhase::Preliminary => sysml_ir::TbdPhase::Preliminary,
            CliPhase::Detailed => sysml_ir::TbdPhase::Detailed,
            CliPhase::Release => sysml_ir::TbdPhase::Release,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum CliViewerView {
    General,
    Interconnection,
    State,
    Activity,
    Sequence,
    Usecase,
    Tree,
    Package,
    Graph,
    Hierarchy,
}

impl From<CliViewerView> for ViewerView {
    fn from(v: CliViewerView) -> Self {
        match v {
            CliViewerView::General => ViewerView::General,
            CliViewerView::Interconnection => ViewerView::Interconnection,
            CliViewerView::State => ViewerView::State,
            CliViewerView::Activity => ViewerView::Activity,
            CliViewerView::Sequence => ViewerView::Sequence,
            CliViewerView::Usecase => ViewerView::UseCase,
            CliViewerView::Tree => ViewerView::Tree,
            CliViewerView::Package => ViewerView::Package,
            CliViewerView::Graph => ViewerView::Graph,
            CliViewerView::Hierarchy => ViewerView::Hierarchy,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum CliViewerTheme {
    Dark,
    Light,
}

impl From<CliViewerTheme> for ViewerTheme {
    fn from(t: CliViewerTheme) -> Self {
        match t {
            CliViewerTheme::Dark => ViewerTheme::Dark,
            CliViewerTheme::Light => ViewerTheme::Light,
        }
    }
}

/// `slice` / `view --aspect`: list the elements no structural rule could classify (never guessed).
fn report_unclassified(unclassified: &[String]) {
    if !unclassified.is_empty() {
        eprintln!(
            "note: {} element(s) match no aspect structurally (no std flow-item port, std base, or classifying unit) and are left out of every slice: {}",
            unclassified.len(),
            unclassified.join(", ")
        );
    }
}
