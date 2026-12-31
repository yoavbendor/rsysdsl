//! AST for the `.msysml` Hybrid Declarative + Incremental Patch Micro-DSL.

use sysml_ir::product_line::PlRole;
use sysml_ir::{BudgetRole, Direction, FmeaEntry, SafetyGoalMeta, TbdPhase};

use crate::source_map::SourceMap;

/// A parsed `.msysml` script (full model or incremental patch).
#[derive(Debug, Clone, Default)]
pub(crate) struct MicroScript {
    pub use_std: bool,
    pub items: Vec<ScriptItem>,
    pub source: SourceMap,
}

#[derive(Debug, Clone)]
pub(crate) enum ScriptItem {
    Pkg(PkgStmt),
}

/// Either `pkg Name (...) { ... }`, `upsert pkg Name (...) { ... }`, or `in pkg Name { ... }`.
#[derive(Debug, Clone)]
pub(crate) struct PkgStmt {
    pub name: String,
    pub mode: PkgMode,
    pub is_library: bool,
    pub layer: Option<String>,
    pub doc: Option<String>,
    pub items: Vec<PkgItem>,
    /// The line of the package, and that of each item.
    pub line: usize,
    pub item_lines: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PkgMode {
    Declare,
    Upsert,
    Patch,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum PkgItem {
    Import(String),
    SubPkg(PkgStmt),
    Port(PortDecl),
    Item(ItemDecl),
    Enum(EnumDecl),
    AttrDef(AttrDefDecl),
    Interface(InterfaceDecl),
    ConnectionDef(ConnDefDecl),
    FlowDef(FlowDefDecl),
    FlowUsage(FlowUsageDecl),
    Part(PartDecl),
    PkgPartUsage(PartUsageDecl),
    Variation(VariationDecl),
    Req(ReqDecl),
    Concern(ReqDecl),
    Verify(VerifyDecl),
    Analysis(AnalysisDecl),
    Calc(CalcDecl),
    Action(ActionDecl),
    State(StateDecl),
    ViewDef(ViewDefDecl),
    ViewUsage(ViewUsageDecl),
    MetadataDef(MetadataDefDecl),
    Alloc(String, String),
    LogicClause(LogicClauseDecl),
    SetAttr(SetAttrPatch),
    Remove(RemovePatch),
}

impl PkgItem {
    /// The name that the item declares in its package.
    pub fn name(&self) -> Option<&str> {
        Some(match self {
            Self::SubPkg(d) => &d.name,
            Self::Port(d) => &d.name,
            Self::Item(d) => &d.name,
            Self::Enum(d) => &d.name,
            Self::AttrDef(d) => &d.name,
            Self::Interface(d) => &d.name,
            Self::ConnectionDef(d) => &d.name,
            Self::FlowDef(d) => &d.name,
            Self::Part(d) => &d.name,
            Self::PkgPartUsage(d) => &d.name,
            Self::Variation(d) => &d.name,
            Self::Req(d) | Self::Concern(d) => &d.name,
            Self::Verify(d) => &d.passes.name,
            Self::Analysis(d) => &d.name,
            Self::Calc(d) => &d.name,
            Self::Action(d) => &d.name,
            Self::State(d) => &d.name,
            Self::ViewDef(d) => &d.name,
            Self::ViewUsage(d) => &d.name,
            Self::MetadataDef(d) => &d.name,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct EnumDecl {
    pub name: String,
    pub doc: Option<String>,
    pub variants: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct AttrDefDecl {
    pub name: String,
    pub is_abstract: bool,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub attrs: Vec<AttrDecl>,
}

#[derive(Debug, Clone)]
pub(crate) struct ConnDefDecl {
    pub name: String,
    pub is_abstract: bool,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub ends: Vec<(String, String)>,
    pub attrs: Vec<AttrDecl>,
}

#[derive(Debug, Clone)]
pub(crate) struct FlowDefDecl {
    pub name: String,
    pub is_abstract: bool,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub attrs: Vec<AttrDecl>,
}

#[derive(Debug, Clone)]
pub(crate) struct FlowUsageDecl {
    pub name: Option<String>,
    pub type_name: Option<String>,
    pub item_type: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PortionDecl {
    pub is_snapshot: bool,
    pub name: String,
    pub type_name: String,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct VerifyDecl {
    /// Its name, its subject and `pass if`, as if that were a requirement.
    pub passes: ReqDecl,
    pub verifies: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone)]
pub(crate) struct AnalysisDecl {
    pub name: String,
    pub subject: Option<String>,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub asserts: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ViewDefDecl {
    pub name: String,
    pub is_abstract: bool,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ViewUsageDecl {
    pub name: String,
    pub type_name: Option<String>,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct MetadataDefDecl {
    pub name: String,
    pub is_abstract: bool,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub attrs: Vec<AttrDecl>,
}

#[derive(Debug, Clone)]
pub(crate) struct LogicClauseDecl {
    pub is_rule: bool,
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub(crate) struct SetAttrPatch {
    pub target_def: String,
    pub attr_name: String,
    pub value: AttrValue,
    pub unit: Option<UnitSpec>,
}

#[derive(Debug, Clone)]
pub(crate) struct RemovePatch {
    pub target_def: String,
    pub member: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TbdSpec {
    pub reason: String,
    pub owner: Option<String>,
    pub resolve_by: TbdPhase,
    pub raw_phase: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum UnitSpec {
    Symbol(String),
    Dimensionless,
    Tbd(TbdSpec),
}

#[derive(Debug, Clone)]
pub(crate) enum AttrValue {
    None,
    Expr(String),
    Tbd(TbdSpec),
    /// Error case: `TBD(...)` combined with a concrete default value.
    TbdWithDefault(TbdSpec, String),
}

#[derive(Debug, Clone)]
pub(crate) struct AttrDecl {
    pub name: String,
    pub redefines: bool,
    /// `out attr`: seen from outside.
    pub direction: Option<Direction>,
    /// `private attr`: hidden inside.
    pub is_private: bool,
    pub type_name: Option<String>,
    pub value: AttrValue,
    pub unit: Option<UnitSpec>,
    pub custom_unit: Option<String>,
    pub budget_role: Option<BudgetRole>,
    pub budget_aggregate: bool,
    pub is_evidence: bool,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct DirectedItemDecl {
    pub direction: Direction,
    pub name: String,
    pub type_name: String,
    pub redefines: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct PortDecl {
    pub name: String,
    pub is_symmetric: bool,
    pub is_abstract: bool,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub items: Vec<DirectedItemDecl>,
    pub attrs: Vec<AttrDecl>,
    pub tbd: Option<TbdSpec>,
}

#[derive(Debug, Clone)]
pub(crate) struct ItemDecl {
    pub name: String,
    pub is_abstract: bool,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub attrs: Vec<AttrDecl>,
    pub tbd: Option<TbdSpec>,
}

#[derive(Debug, Clone)]
pub(crate) struct EndDecl {
    pub name: String,
    pub type_name: String,
    pub conjugated: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct InterfaceDecl {
    pub name: String,
    pub is_abstract: bool,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub ends: Vec<EndDecl>,
    pub attrs: Vec<AttrDecl>,
    pub tbd: Option<TbdSpec>,
}

#[derive(Debug, Clone)]
pub(crate) struct VariationDecl {
    pub name: String,
    pub base: String,
    pub variants: Vec<(String, String)>,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PartUsageDecl {
    pub name: String,
    pub type_name: String,
    pub redefines: bool,
    pub multiplicity: Option<sysml_ir::Multiplicity>,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PortUsageDecl {
    pub name: String,
    pub type_name: Option<String>,
    pub conjugated: bool,
    pub redefines: bool,
    pub multiplicity: Option<sysml_ir::Multiplicity>,
    pub doc: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ConnectDecl {
    pub name: Option<String>,
    pub via: Option<String>,
    pub from: String,
    pub to: String,
    pub tbd: Option<TbdSpec>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BindDecl {
    pub attr: String,
    pub expr: Option<String>,
    pub total: Option<BudgetRole>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SatisfyDecl {
    pub req: String,
    pub id: Option<String>,
    pub by: Option<String>,
    pub bindings: Vec<BindDecl>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AsilDecompDecl {
    pub goal: String,
    pub left_part: String,
    pub left_asil: String,
    pub right_part: String,
    pub right_asil: String,
}

#[derive(Debug, Clone)]
pub(crate) struct PartDecl {
    pub name: String,
    pub is_abstract: bool,
    pub is_individual: bool,
    pub pl_role: Option<PlRole>,
    pub core: Option<String>,
    pub variant_of: Option<String>,
    pub features: Vec<String>,
    pub requires: Vec<String>,
    pub excludes: Vec<String>,
    pub adapts: Vec<(String, String)>,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub attrs: Vec<AttrDecl>,
    pub parts: Vec<PartUsageDecl>,
    pub ports: Vec<PortUsageDecl>,
    pub connects: Vec<ConnectDecl>,
    pub flows: Vec<FlowUsageDecl>,
    pub bindings: Vec<(String, String)>,
    pub portions: Vec<PortionDecl>,
    pub allocates: Vec<(String, String)>,
    pub performs: Vec<String>,
    pub exhibits: Vec<String>,
    pub satisfies: Vec<SatisfyDecl>,
    pub not_satisfied: Vec<SatisfyDecl>,
    pub independent: Vec<(String, String)>,
    pub fmea: Vec<FmeaEntry>,
    pub asil_decomps: Vec<AsilDecompDecl>,
    pub tbd: Option<TbdSpec>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ReqDecl {
    pub name: String,
    pub id: Option<String>,
    pub subject: Option<String>,
    pub strength: Option<String>,
    pub rationale: Option<String>,
    pub safety_goal: Option<SafetyGoalMeta>,
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    pub attrs: Vec<AttrDecl>,
    pub requires: Vec<String>,
    /// When it applies: where one of these is not given, it asks for nothing.
    pub assumes: Vec<String>,
    pub logic_lines: Vec<String>,
    /// `exposes Battery.temperature;`: values that have to be seen from outside.
    pub exposes: Vec<Vec<String>>,
    pub tbd: Option<TbdSpec>,
    /// The requirements that this one comes from.
    pub refines: Vec<String>,
    /// Name and type of each.
    pub stakeholders: Vec<(String, String)>,
    pub actors: Vec<(String, String)>,
    pub concerns: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct CalcDecl {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub locals: Vec<(String, String)>,
    pub return_unit: String,
    pub rate_of: Option<String>,
    pub doc: Option<String>,
    pub body: String,
}

/// `h: &mut Heater`: what an action changes.
#[derive(Debug, Clone)]
pub(crate) struct ActionParam {
    pub name: String,
    pub type_name: String,
    /// `h: &Heater`
    pub read_only: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ActionDecl {
    pub name: String,
    pub subject_param: Option<ActionParam>,
    pub doc: Option<String>,
    /// In the order of the text.
    pub lines: Vec<ActionLine>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ActionLine {
    /// `step warmUp`: something that is done here, without saying how.
    Step { name: String, doc: Option<String> },
    /// `h.power = 5.0`
    Assign { target: String, value: String },
}

#[derive(Debug, Clone)]
pub(crate) struct ModeDecl {
    pub name: String,
    pub entry: Option<String>,
    pub do_action: Option<String>,
    pub exit: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TransDecl {
    pub trigger: Option<String>,
    pub after_expr: Option<String>,
    pub after_unit: Option<String>,
    pub when_expr: Option<String>,
    pub from: String,
    pub to: String,
    pub guard: Option<String>,
    pub effect: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct StateDecl {
    pub name: String,
    pub subject: Option<String>,
    pub initial: Option<String>,
    pub doc: Option<String>,
    pub modes: Vec<ModeDecl>,
    pub transitions: Vec<TransDecl>,
    pub tbd: Option<TbdSpec>,
}
