//! Structured SysML v2 Intermediate Representation (IR).
//!
//! Designed for 1:1 deterministic emission (`sysml-emit`) and lossless semantic
//! lifting (`sysml-lift`) over the CoSMA + safety-critical SysML v2 subset.

use serde::{Deserialize, Serialize};

use crate::Formula;

/// A collection of SysML v2 packages forming a model unit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub packages: Vec<Package>,
    /// Its crate checks it with `sysml_checks!` (see [`crate::checked`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checked: bool,
}

impl Model {
    pub fn new(mut packages: Vec<Package>) -> Self {
        crate::rust_names::settle(&mut packages);
        Self {
            packages,
            checked: false,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    #[default]
    Public,
    Private,
    Protected,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportWildcard {
    #[default]
    None,
    /// `::*`
    Star,
    /// `::**`
    RecursiveStar,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Import {
    pub visibility: Visibility,
    pub target: String,
    pub wildcard: ImportWildcard,
}

impl Import {
    pub fn private_star(target: impl Into<String>) -> Self {
        Self {
            visibility: Visibility::Private,
            target: target.into(),
            wildcard: ImportWildcard::Star,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub name: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub name: String,
    pub is_library: bool,
    pub doc: Option<String>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    pub imports: Vec<Import>,
    pub members: Vec<PackageMember>,
    /// What short names mean in a package written in Rust, until it is part of a [`Model`]; see
    /// [`crate::rust_names`].
    #[serde(skip)]
    pub meanings: std::collections::BTreeMap<String, String>,
}

impl Package {
    /// Whether rsysdsl brought the package with it: nobody checks or reports on what is in it.
    pub fn comes_with_the_tool(&self) -> bool {
        self.is_library
            || self.name.starts_with("SysmlStd")
            || self.name == "ISO26262Metadata"
            || self.name == TBD_METADATA_PACKAGE
            || self.name == CUSTOM_UNIT_METADATA_PACKAGE
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
// A model has few members, and nearly all of them are parts, the largest kind.
#[allow(clippy::large_enum_variant)]
pub enum PackageMember {
    Package(Package),
    PartDef(PartDef),
    PartUsage(PartUsage),
    PortDef(PortDef),
    InterfaceDef(InterfaceDef),
    ConnectionDef(ConnectionDef),
    ItemDef(ItemDef),
    EnumDef(EnumDef),
    AttributeDef(AttributeDef),
    ActionDef(ActionDef),
    StateDef(StateDef),
    RequirementDef(RequirementDef),
    RequirementUsage(RequirementUsage),
    VerificationDef(VerificationDef),
    CalcDef(CalcDef),
    CalcUsage(CalcDef),
    AnalysisDef(AnalysisDef),
    AnalysisUsage(AnalysisUsage),
    AttributeUsage(AttributeUsage),
    ViewUsage(ViewUsage),
    ViewDef(ViewDef),
    MetadataDef(MetadataDef),
    Satisfy(SatisfyStmt),
    /// `not satisfy X by y;`: apart from [`Self::Satisfy`], so that nothing takes it for one.
    NotSatisfy(SatisfyStmt),
    /// `concern def`: what somebody cares about. It asks nothing of a design by itself.
    ConcernDef(RequirementDef),
    Derivation(Derivation),
    FlowDef(FlowDef),
    /// Package-level flow usage (e.g. a library's `abstract flow streams : Stream[0..*] nonunique;`).
    FlowUsage(FlowUsage),
    /// Package-level `allocate X to Y;`.
    Allocation(AllocationUsage),
}

/// Name of the auto-included SysML library package that defines the `TBD` metadata.
pub const TBD_METADATA_PACKAGE: &str = "TbdMetadata";
/// Name of the `metadata def` inside [`TBD_METADATA_PACKAGE`] (`@TbdMetadata::TBD { ... }`).
pub const TBD_METADATA_DEF: &str = "TBD";
/// Name of the auto-included SysML library package that declares non-SI `custom_unit` symbols.
pub const CUSTOM_UNIT_METADATA_PACKAGE: &str = "CustomUnitMetadata";

/// Name of the auto-included SysML library package that defines the `BudgetRole` metadata.
/// It carries the `SysmlStd` prefix so it travels with the sysml-std library
/// (`emit --omit-std` leaves it out; `rsysdsl` re-attaches it when a file references it).
pub const BUDGET_METADATA_PACKAGE: &str = "SysmlStdBudget";
/// Name of the `metadata def` inside [`BUDGET_METADATA_PACKAGE`]
/// (`@SysmlStdBudget::BudgetRole { role = "power"; }`).
pub const BUDGET_ROLE_DEF: &str = "BudgetRole";
/// `metadata def` inside [`BUDGET_METADATA_PACKAGE`] marking a requirement attribute bound to a
/// budget rollup total (`@SysmlStdBudget::BudgetTotal { role = "mass"; }`, C3 / D6).
pub const BUDGET_TOTAL_DEF: &str = "BudgetTotal";

/// Name of the auto-included SysML library package that defines the `Unit` metadata. An
/// attribute with a unit but no value yet (a TBD design value) has no `[unit]` suffix to carry
/// its unit, so it is written `attribute mass : Real { @SysmlStdUnits::Unit { symbol = "kg"; } }`.
/// Like [`BUDGET_METADATA_PACKAGE`] it travels with the sysml-std library.
pub const UNITS_METADATA_PACKAGE: &str = "SysmlStdUnits";
/// Name of the `metadata def` inside [`UNITS_METADATA_PACKAGE`].
pub const UNIT_DEF: &str = "Unit";

/// What a numeric attribute contributes to `rsysdsl budget` / `trade-study` / `refute`
/// (`#[sysml::attr(..., budget = "power")]`, or inherited from a sysml-std role attribute
/// such as `PowerElement::ratedPower`). Operators never match attributes by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetRole {
    /// Mass contribution (dimension M, e.g. `kg`).
    Mass,
    /// Electrical / rated power draw (dimension W).
    Power,
    /// Dissipated heat (dimension W).
    WasteHeat,
    /// Unit / BOM cost: a dimensionless amount in the model's single currency (no currency unit
    /// exists in the SI table), or `unit = "<currency>", custom_unit = "reason"`.
    Cost,
    /// Stage latency on the processing path (dimension T, e.g. `s`).
    Latency,
    /// Power-conversion efficiency in `0..1` (dimensionless); waste heat of a part with a power
    /// role and no explicit waste-heat role is derived as `power * (1 - efficiency)`.
    Efficiency,
    /// Explicitly not a budget contributor (e.g. a supply capacity or an external actor's mass):
    /// silences `untracked` for an attribute whose dimension matches a budget domain.
    None,
}

impl BudgetRole {
    pub const ALL: [BudgetRole; 7] = [
        BudgetRole::Mass,
        BudgetRole::Power,
        BudgetRole::WasteHeat,
        BudgetRole::Cost,
        BudgetRole::Latency,
        BudgetRole::Efficiency,
        BudgetRole::None,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            BudgetRole::Mass => "mass",
            BudgetRole::Power => "power",
            BudgetRole::WasteHeat => "waste_heat",
            BudgetRole::Cost => "cost",
            BudgetRole::Latency => "latency",
            BudgetRole::Efficiency => "efficiency",
            BudgetRole::None => "none",
        }
    }

    pub fn parse(s: &str) -> Option<BudgetRole> {
        BudgetRole::ALL.into_iter().find(|r| r.as_str() == s.trim())
    }
}

/// Design phase by which a TBD must be resolved (`resolve_by`). Ordered:
/// `Concept < Preliminary < Detailed < Release`.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TbdPhase {
    Concept,
    Preliminary,
    #[default]
    Detailed,
    Release,
}

impl TbdPhase {
    pub const ALL: [TbdPhase; 4] = [
        TbdPhase::Concept,
        TbdPhase::Preliminary,
        TbdPhase::Detailed,
        TbdPhase::Release,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            TbdPhase::Concept => "concept",
            TbdPhase::Preliminary => "preliminary",
            TbdPhase::Detailed => "detailed",
            TbdPhase::Release => "release",
        }
    }

    pub fn parse(s: &str) -> Option<TbdPhase> {
        TbdPhase::ALL.into_iter().find(|p| p.as_str() == s.trim())
    }
}

/// What a TBD marker leaves open.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TbdKind {
    /// `#[sysml::attr(tbd_unit = "...")]`: the attribute's unit is not in the source yet.
    Unit,
    /// `#[sysml::attr(tbd_value = "...")]`: the parameter exists but its value is not in the source.
    Value,
    /// `#[sysml::tbd(...)]` on a definition, requirement, state, transition or connection.
    #[default]
    Element,
    /// `#[sysml::connect(tbd = "...")]`: an untyped placeholder connection (protocol TBD).
    Channel,
    /// `#[sysml::attr(unit = "...", custom_unit = "...")]`: a unit outside the checked SI table.
    CustomUnit,
}

impl TbdKind {
    pub const ALL: [TbdKind; 5] = [
        TbdKind::Unit,
        TbdKind::Value,
        TbdKind::Element,
        TbdKind::Channel,
        TbdKind::CustomUnit,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            TbdKind::Unit => "unit",
            TbdKind::Value => "value",
            TbdKind::Element => "element",
            TbdKind::Channel => "channel",
            TbdKind::CustomUnit => "custom_unit",
        }
    }

    pub fn parse(s: &str) -> Option<TbdKind> {
        TbdKind::ALL.into_iter().find(|k| k.as_str() == s.trim())
    }
}

/// One escape hatch: emitted as `@TbdMetadata::TBD { category; reason; owner; resolveBy; }`
/// on the element it annotates, and listed in the TBD ledger (`rsysdsl tbd`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TbdMark {
    pub kind: TbdKind,
    pub reason: String,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub resolve_by: TbdPhase,
}

impl TbdMark {
    pub fn new(kind: TbdKind, reason: impl Into<String>) -> Self {
        Self {
            kind,
            reason: reason.into(),
            owner: None,
            resolve_by: TbdPhase::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MetadataDef {
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_abstract: bool,
    pub doc: Option<String>,
    pub attributes: Vec<AttributeUsage>,
    /// `metadata def <short> Name` short name (the user keyword of semantic metadata).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub specializes: Vec<String>,
    /// `ref :>> baseType = <expr>;` of a `SemanticMetadata` (raw expression text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_type: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyGoalMeta {
    pub asil: String,
    pub safe_state: String,
    /// Fault tolerant time interval; `None` when the source gives none (emitted as a TBD, never 0).
    #[serde(default)]
    pub ftti_ms: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FmeaEntry {
    pub failure_mode: String,
    pub effect: String,
    pub severity: u8,
    pub occurrence: u8,
    pub detection: u8,
    pub asil: Option<String>,
}

impl FmeaEntry {
    pub const fn rpn(&self) -> u16 {
        (self.severity as u16) * (self.occurrence as u16) * (self.detection as u16)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsilDecompositionMeta {
    pub goal: String,
    pub left_part: String,
    pub left_asil: String,
    pub right_part: String,
    pub right_asil: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    In,
    Out,
    InOut,
}

impl Direction {
    /// As SysML writes it.
    pub fn keyword(self) -> &'static str {
        match self {
            Self::In => "in",
            Self::Out => "out",
            Self::InOut => "inout",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueKind {
    #[default]
    Bound,
    Initial,
    Default,
    DefaultInitial,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Multiplicity {
    pub lower: Option<String>,
    pub upper: String,
}

impl Multiplicity {
    pub fn new(lower: Option<impl Into<String>>, upper: impl Into<String>) -> Self {
        Self {
            lower: lower.map(Into::into),
            upper: upper.into(),
        }
    }

    pub fn render(&self) -> String {
        match &self.lower {
            Some(l) => format!("[{}..{}]", l, self.upper),
            None => format!("[{}]", self.upper),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AttributeDef {
    pub name: String,
    pub is_abstract: bool,
    pub doc: Option<String>,
    pub specializes: Vec<String>,
    #[serde(default)]
    pub attributes: Vec<AttributeUsage>,
}

/// Doc-comment prefix that marks an evidence attribute in emitted SysML (lifted back into
/// [`AttributeUsage::is_evidence`]).
pub const EVIDENCE_DOC_TAG: &str = "[evidence]";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AttributeUsage {
    pub short_name: Option<String>,
    pub name: Option<String>,
    #[serde(default)]
    pub is_private: bool,
    /// `in` of `in attribute torque : Real;` in a port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    #[serde(default)]
    pub is_nonunique: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_ordered: bool,
    pub type_name: Option<String>,
    pub subsets: Vec<String>,
    pub redefines: Vec<String>,
    pub multiplicity: Option<Multiplicity>,
    pub value_kind: ValueKind,
    /// Raw SysML v2 expression or scalar literal (without trailing unit brackets if `unit` is set).
    pub value: Option<Formula>,
    /// Optional physical unit symbol (e.g. `"kg"`, `"m/s"`, `"kN"`, `"%"`).
    pub unit: Option<String>,
    pub doc: Option<String>,
    /// True for keyword-less SysML v2 feature bindings (e.g. `:> influenceLevel = ...;`).
    #[serde(default)]
    pub is_keywordless: bool,
    #[serde(default)]
    pub nested_attributes: Vec<AttributeUsage>,
    /// `#[sysml::attr(..., evidence)]`: a measured / achieved value inside a requirement,
    /// supplied by a verification case (e.g. a sysml-sim monitor), as opposed to a spec limit.
    /// Its model value, if any, is a placeholder and never counts as verification.
    #[serde(default)]
    pub is_evidence: bool,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
    /// Budget role (`#[sysml::attr(budget = "...")]`), emitted as
    /// `@SysmlStdBudget::BudgetRole { role = "..."; }`. `None` here means "no explicit tag"; the
    /// role may still be inherited from the attribute this one redefines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_role: Option<BudgetRole>,
    /// D7 (`#[sysml::attr(budget = "mass", budget_aggregate)]`): this role value is the total of
    /// the owning part *including* its subtree, so it REPLACES its descendants' contributions of
    /// the same role instead of adding to them. Emitted as `aggregate = true;` in the
    /// `BudgetRole` metadata; inherited by redefinitions like the role itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub budget_aggregate: bool,
}

impl AttributeUsage {
    /// Its name, or that of the feature it redefines or subsets.
    pub fn known_as(&self) -> Option<&str> {
        let other = self.redefines.first().or(self.subsets.first());
        self.name.as_ref().or(other).map(String::as_str)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VariantPart {
    pub name: String,
    pub type_name: String,
    pub doc: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AllocationUsage {
    pub name: Option<String>,
    pub from: String,
    pub to: String,
    pub doc: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PartDef {
    pub name: String,
    pub is_abstract: bool,
    pub is_individual: bool,
    #[serde(default)]
    pub is_variation: bool,
    pub doc: Option<String>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    pub specializes: Vec<String>,
    pub attributes: Vec<AttributeUsage>,
    pub parts: Vec<PartUsage>,
    #[serde(default)]
    pub variants: Vec<VariantPart>,
    pub ports: Vec<PortUsage>,
    pub items: Vec<DirectedItem>,
    pub performs: Vec<PerformAction>,
    pub connections: Vec<ConnectionUsage>,
    #[serde(default)]
    pub allocations: Vec<AllocationUsage>,
    pub exhibit_states: Vec<StateUsage>,
    pub requirements: Vec<RequirementUsage>,
    pub satisfies: Vec<SatisfyStmt>,
    /// `not satisfy X;`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_satisfied: Vec<SatisfyStmt>,
    pub verifies: Vec<VerifyStmt>,
    #[serde(default)]
    pub refinements: Vec<RefinementDependency>,
    #[serde(default)]
    pub fmea: Vec<FmeaEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metadata: Vec<MetadataUsage>,
    #[serde(default)]
    pub asil_decompositions: Vec<AsilDecompositionMeta>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attribute_defs: Vec<AttributeDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enum_defs: Vec<EnumDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<FlowUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<BindingUsage>,
    /// Product-line role (`@SysmlStdProductLine::PlElement`), see [`crate::product_line`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pl: Option<crate::product_line::PlMark>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowUsage {
    pub name: Option<String>,
    pub item_type: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    /// `flow f : Stream ...` — the flow's own definition type (not the payload type).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_name: Option<String>,
    /// `abstract flow ...` (library feature declarations such as `abstract flow streams : Stream[0..*]`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_abstract: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiplicity: Option<Multiplicity>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_nonunique: bool,
    /// `:> streams`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subsets: Vec<String>,
    /// Prefix semantic-metadata keywords (`#stream flow ...` -> `["stream"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metadata: Vec<String>,
    /// Body attribute redefinitions / values (`{ :>> criticality = Criticality::control; }`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<AttributeUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
}

/// `flow def Name :> Base { ... }` (SysML v2 flow definition).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FlowDef {
    pub name: String,
    #[serde(default)]
    pub is_abstract: bool,
    #[serde(default)]
    pub specializes: Vec<String>,
    pub doc: Option<String>,
    #[serde(default)]
    pub attributes: Vec<AttributeUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BindingUsage {
    pub name: Option<String>,
    pub lhs: Formula,
    pub rhs: Formula,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PartUsage {
    pub name: Option<String>,
    pub is_individual: bool,
    pub is_ref: bool,
    pub type_names: Vec<String>,
    pub subsets: Vec<String>,
    pub redefines: Vec<String>,
    pub multiplicity: Option<Multiplicity>,
    pub is_ordered: bool,
    pub default_value: Option<Formula>,
    pub doc: Option<String>,
    pub attributes: Vec<AttributeUsage>,
    pub nested_parts: Vec<PartUsage>,
    pub ports: Vec<PortUsage>,
    #[serde(default)]
    pub items: Vec<DirectedItem>,
    pub performs: Vec<PerformAction>,
    pub connections: Vec<ConnectionUsage>,
    #[serde(default)]
    pub requirements: Vec<RequirementUsage>,
    #[serde(default)]
    pub portions: Vec<PortionUsage>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<FlowUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<BindingUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<Comment>,
    /// `allocate X to Y;` members of this usage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allocations: Vec<AllocationUsage>,
    /// `satisfy R by X;` members of this usage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub satisfies: Vec<SatisfyStmt>,
    /// `not satisfy X;`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_satisfied: Vec<SatisfyStmt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metadata: Vec<MetadataUsage>,
    /// Bare `ref` feature (`ref :>> grandmaster = ecu1.clock;`, `ref inputs : Sensor[1..*];`),
    /// emitted as `ref` rather than `ref part` (requires `is_ref`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_bare_ref: bool,
    /// `default_value` was written with `=` (bound) rather than `default` (overridable).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub value_is_bound: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortionKind {
    #[default]
    Timeslice,
    Snapshot,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PortionUsage {
    pub kind: PortionKind,
    pub is_then: bool,
    pub name: String,
    pub type_names: Vec<String>,
    pub subsets: Vec<String>,
    /// `snapshot :>> done { .. }`
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redefines: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiplicity: Option<Multiplicity>,
    pub doc: Option<String>,
    pub assert_constraints: Vec<Formula>,
    pub attributes: Vec<AttributeUsage>,
    pub parts: Vec<PartUsage>,
    pub performs: Vec<PerformAction>,
    pub portions: Vec<PortionUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewUsage {
    pub name: String,
    pub type_name: Option<String>,
    pub doc: Option<String>,
}

/// `view def Name :> Base;`
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewDef {
    pub name: String,
    pub is_abstract: bool,
    pub doc: Option<String>,
    pub specializes: Vec<String>,
}

/// `@Risk { level = 2.0; }` in a part: metadata of a kind that the model or a library defines.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MetadataUsage {
    pub type_name: String,
    /// The attributes that it gives a value, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<(String, Formula)>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PortDef {
    pub name: String,
    #[serde(default)]
    pub is_abstract: bool,
    pub doc: Option<String>,
    pub specializes: Vec<String>,
    pub is_symmetric: bool,
    pub items: Vec<DirectedItem>,
    pub attributes: Vec<AttributeUsage>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PortUsage {
    pub name: String,
    pub type_name: String,
    /// `port :>> gate;`: `type_name` is that of the redefined port, and is not written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub type_is_inherited: bool,
    pub conjugated: bool,
    pub multiplicity: Option<Multiplicity>,
    #[serde(default)]
    pub redefines: Vec<String>,
    pub doc: Option<String>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
    /// Body attribute redefinitions (`port :>> eth { :>> linkSpeed = 1.0E9 [bit/s]; }`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<AttributeUsage>,
    /// `port p1 :> ports;` subsetting targets.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subsets: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DirectedItem {
    pub direction: Option<Direction>,
    pub name: String,
    pub type_name: String,
    pub multiplicity: Option<Multiplicity>,
    #[serde(default)]
    pub subsets: Vec<String>,
    /// Inherited item features this one redefines (`:>>`), e.g. when a port specializing a
    /// library port narrows the type of an inherited `out item`.
    #[serde(default)]
    pub redefines: Vec<String>,
    #[serde(default)]
    pub doc: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemDef {
    pub name: String,
    pub is_abstract: bool,
    pub doc: Option<String>,
    pub specializes: Vec<String>,
    pub attributes: Vec<AttributeUsage>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EnumDef {
    pub name: String,
    pub doc: Option<String>,
    pub variants: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InterfaceEnd {
    pub name: String,
    pub type_name: String,
    pub conjugated: bool,
    pub multiplicity: Option<Multiplicity>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct InterfaceDef {
    pub name: String,
    #[serde(default)]
    pub is_abstract: bool,
    pub doc: Option<String>,
    pub specializes: Vec<String>,
    #[serde(default)]
    pub attributes: Vec<AttributeUsage>,
    pub ends: Vec<InterfaceEnd>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectionEndDecl {
    /// `end`: one of the things the connection connects, not a part of the connection itself.
    #[serde(default)]
    pub is_end: bool,
    pub is_ref: bool,
    pub kind_keyword: String,
    pub name: String,
    pub type_name: String,
    pub multiplicity: Option<Multiplicity>,
    pub subsets: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectionDef {
    pub name: String,
    pub is_abstract: bool,
    pub doc: Option<String>,
    pub specializes: Vec<String>,
    pub ends: Vec<ConnectionEndDecl>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<AttributeUsage>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionKind {
    #[default]
    Connection,
    Interface,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectionUsage {
    pub kind: ConnectionKind,
    pub is_abstract: bool,
    pub name: Option<String>,
    pub type_name: Option<String>,
    pub multiplicity: Option<Multiplicity>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_nonunique: bool,
    #[serde(default)]
    pub subsets: Vec<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    /// `cause` of `connect cause ::> a to effect ::> b`: which end of its definition `from` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_end: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_end: Option<String>,
    /// The third end and those after it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_ends: Vec<ConnectionEnd>,
    pub doc: Option<String>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
    /// Body attribute usages / redefinitions (`{ attribute :>> propagationDelay = 2.5E-8 [s]; }`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<AttributeUsage>,
}

/// `goal ::> reachOrbit`: an end of the definition of the connection, and what it is here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConnectionEnd {
    pub name: Option<String>,
    pub target: String,
}

impl ConnectionUsage {
    /// What it connects, two by two: the first end with each of the others.
    pub fn pairs(&self) -> impl Iterator<Item = (&str, &str)> {
        let others = self.to.as_deref().into_iter();
        let others = others.chain(self.more_ends.iter().map(|e| e.target.as_str()));
        others.filter_map(|other| Some((self.from.as_deref()?, other)))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RefinementDependency {
    pub client: String,
    pub supplier: String,
}

/// `#derivation connection { end #original ::> a; end #derive ::> b; }`: requirements that come
/// from another one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Derivation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub original: String,
    pub derived: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionUsage {
    pub name: String,
    /// `entry turnOff;`: the action it is, instead of one declared here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub references: Option<String>,
    pub type_name: Option<String>,
    pub multiplicity: Option<Multiplicity>,
    pub redefines: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subsets: Vec<String>,
    /// What its parameters are bound to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<crate::Argument>,
    pub doc: Option<String>,
    /// What it does, in the order of the text.
    #[serde(flatten, with = "crate::stored_body")]
    pub body: Vec<crate::BodyStep>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionDef {
    pub name: String,
    pub is_abstract: bool,
    pub doc: Option<String>,
    pub specializes: Vec<String>,
    /// Its inputs and outputs: attributes with a `direction`, written without the word `attribute`.
    pub params: Vec<AttributeUsage>,
    pub refinements: Vec<RefinementDependency>,
    /// What it does, in the order of the text.
    #[serde(flatten, with = "crate::stored_body")]
    pub body: Vec<crate::BodyStep>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PerformAction {
    pub name: Option<String>,
    pub action_type: Option<String>,
    pub references: Option<String>,
    pub redefines: Vec<String>,
    /// What else it says: its multiplicity, arguments and steps. The name and the type stand above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<ActionUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub name: Option<String>,
    pub source: String,
    pub trigger: Option<String>,
    #[serde(default)]
    pub trigger_payload_name: Option<String>,
    /// A trigger that is a time or a condition (`trigger` is then `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<crate::TimedTrigger>,
    pub guard: Option<Formula>,
    pub effect: Option<String>,
    /// The effect, when it is declared in the transition (`do action a : T`, `do action { ... }`,
    /// `do assign x := 1`) and not the name of an action (`effect`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect_action: Option<ActionUsage>,
    pub target: String,
    pub doc: Option<String>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
}

impl Transition {
    /// The item or the time/condition that starts it, as text.
    pub fn trigger_text(&self) -> Option<String> {
        let timing = self.timing.as_ref().map(|t| t.to_string());
        self.trigger.clone().or(timing)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StateUsage {
    pub name: String,
    pub type_name: Option<String>,
    pub is_exhibit: bool,
    /// `state ... parallel { ... }`: its sub-states are active together.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_parallel: bool,
    /// The sub-state entered first (`entry; then <state>;`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_state: Option<String>,
    pub doc: Option<String>,
    pub entry_action: Option<ActionUsage>,
    pub do_action: Option<ActionUsage>,
    pub exit_action: Option<ActionUsage>,
    pub states: Vec<StateUsage>,
    pub transitions: Vec<Transition>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StateDef {
    pub name: String,
    pub is_abstract: bool,
    /// `state ... parallel { ... }`: its sub-states are active together.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_parallel: bool,
    pub doc: Option<String>,
    pub specializes: Vec<String>,
    #[serde(default)]
    pub subject_type: Option<String>,
    /// Name of the initial sub-state (`#[sysml::initial]`), emitted as `entry; then <state>;`.
    #[serde(default)]
    pub initial_state: Option<String>,
    pub entry_action: Option<ActionUsage>,
    pub do_action: Option<ActionUsage>,
    pub exit_action: Option<ActionUsage>,
    pub states: Vec<StateUsage>,
    pub transitions: Vec<Transition>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubjectDecl {
    pub name: String,
    pub type_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RequirementDef {
    pub short_name: Option<String>,
    pub name: String,
    pub is_abstract: bool,
    pub doc: Option<String>,
    pub rationale: Option<String>,
    #[serde(default)]
    pub safety_goal: Option<SafetyGoalMeta>,
    pub specializes: Vec<String>,
    pub subject: Option<SubjectDecl>,
    pub attributes: Vec<AttributeUsage>,
    pub require_constraints: Vec<Formula>,
    pub assume_constraints: Vec<Formula>,
    pub refinements: Vec<RefinementDependency>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nested_requirements: Vec<RequirementUsage>,
    /// TBD markers on this element (see [`TbdMark`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tbd: Vec<TbdMark>,
    #[serde(default, skip_serializing_if = "Involved::is_empty")]
    pub involved: Involved,
}

/// Who and what a requirement has to do with, besides its subject.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Involved {
    /// `stakeholder pilot : Pilot;`: who wants it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stakeholders: Vec<SubjectDecl>,
    /// `actor env : Environment;`: what is around the subject when it holds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actors: Vec<SubjectDecl>,
    /// `frame concern : Safety;`: why it is there. A concern may be without a name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub concerns: Vec<SubjectDecl>,
}

impl Involved {
    pub fn is_empty(&self) -> bool {
        self.all().next().is_none()
    }

    /// Each with the word that declares it.
    pub fn all(&self) -> impl Iterator<Item = (&'static str, &SubjectDecl)> {
        let stakeholders = self.stakeholders.iter().map(|s| ("stakeholder", s));
        let actors = self.actors.iter().map(|a| ("actor", a));
        let concerns = self.concerns.iter().map(|c| ("concern", c));
        stakeholders.chain(actors).chain(concerns)
    }
}

impl RequirementDef {
    /// What its conditions read of its subject: `mass` for `uav.mass <= 42.0 [kg]`.
    pub fn reads_of_subject(&self) -> Vec<String> {
        let Some(subject) = &self.subject else {
            return Vec::new();
        };
        let conditions = self.require_constraints.iter();
        let conditions = conditions.chain(&self.assume_constraints);
        conditions
            .flat_map(|c| c.features_of(&subject.name))
            .collect()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RequirementUsage {
    /// `ref requirement`: one that belongs to something else.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_ref: bool,
    pub short_name: Option<String>,
    pub name: String,
    pub type_name: Option<String>,
    pub multiplicity: Option<Multiplicity>,
    pub subsets: Vec<String>,
    pub doc: Option<String>,
    pub subject: Option<SubjectDecl>,
    pub nested_requirements: Vec<RequirementUsage>,
    pub satisfies: Vec<SatisfyStmt>,
    pub verifies: Vec<VerifyStmt>,
    /// Attribute redefinitions in the usage body (`:>> maxOffset = 1.0E-6 [s];`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<AttributeUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SatisfyStmt {
    pub asserted: bool,
    #[serde(default)]
    pub is_typed: bool,
    /// `r1` in `satisfy requirement r1 : Req;`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub requirement: String,
    pub by: Option<String>,
    /// C3 / D6: requirement attributes bound to design values of the satisfying part. Emitted as
    /// a typed `satisfy requirement : Req { attribute :>> reqAttr = design.path; }` usage whose
    /// redefinitions bind the requirement's attributes (budget totals carry
    /// `@SysmlStdBudget::BudgetTotal { role = "..."; }` instead of a value).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<RequirementBinding>,
}

/// One requirement-attribute binding of a [`SatisfyStmt`] (`#[sysml::satisfy(..., bind(...))]`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RequirementBinding {
    /// SysML name of the requirement attribute (redefined in the satisfy usage).
    pub attribute: String,
    /// Design value expression, a feature path relative to the satisfying part
    /// (`motor.ratedPower`). `None` when [`Self::total`] is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Formula>,
    /// Budget rollup total of the satisfying part's subtree (`budget(mass)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<BudgetRole>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VerifyStmt {
    pub requirement: String,
    pub by: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VerificationDef {
    pub name: String,
    pub doc: Option<String>,
    pub subject: Option<SubjectDecl>,
    pub verifies: Vec<VerifyStmt>,
    /// `return verdict = VerificationCases::PassIf(x);`: when the test passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_if: Option<Formula>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CalcParam {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    pub type_name: String,
    #[serde(default)]
    pub subsets: Option<String>,
    #[serde(default)]
    pub multiplicity: Option<Multiplicity>,
    /// `in a = 1.0;`: its value. A call may leave the last arguments out when they have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Formula>,
    /// `in a : Real default 1.0;`: a usage may give it another value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_default: bool,
    /// Optional SI unit symbol for this parameter (e.g. `"W"`, `"K"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CalcLocal {
    pub name: String,
    pub expr: Formula,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CalcDef {
    #[serde(default)]
    pub short_name: Option<String>,
    pub name: String,
    /// `calc c : Type { .. }`: the definition that a calculation in a package uses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_name: Option<String>,
    pub doc: Option<String>,
    pub params: Vec<CalcParam>,
    pub locals: Vec<CalcLocal>,
    pub return_name: String,
    pub return_type: String,
    #[serde(default)]
    pub return_subsets: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_multiplicity: Option<Multiplicity>,
    /// Optional SI unit symbol for the return value (e.g. `"K/s"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_unit: Option<String>,
    pub result_expr: Formula,
    /// The feature (`Part::feature`) whose change per second this calc gives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_of: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalysisParam {
    pub direction: Option<Direction>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    pub type_name: Option<String>,
    #[serde(default)]
    pub subsets: Vec<String>,
    /// `:>> maxLoad = 3;`: gives a parameter of the analysis definition its value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redefines: Vec<String>,
    #[serde(default)]
    pub multiplicity: Option<Multiplicity>,
    pub value: Option<Formula>,
    /// `in load : Real default 1.0;`: a usage may give it another value.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_default: bool,
    pub unit: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalysisDef {
    pub name: String,
    pub doc: Option<String>,
    pub specializes: Vec<String>,
    pub subject: Option<SubjectDecl>,
    pub params: Vec<AnalysisParam>,
    pub assert_constraints: Vec<Formula>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AnalysisUsage {
    pub name: String,
    pub type_name: Option<String>,
    pub doc: Option<String>,
    pub subject: Option<SubjectDecl>,
    pub params: Vec<AnalysisParam>,
    pub assert_constraints: Vec<Formula>,
}

/// `true` for packages of the `sysml-std` engineering library (`SysmlStdFlows`, ...).
pub fn is_sysml_std_package(pkg: &Package) -> bool {
    pkg.name.starts_with("SysmlStd")
}
