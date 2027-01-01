//! AST -> IR lifter built directly on `sysmlv2-syntax`.
//!
//! Every SysML v2 construct encountered in the parsed AST is either lifted
//! cleanly into `sysml_ir` or recorded in `LiftReport.unsupported` with file,
//! package, element path, kind, and source line — never silently dropped.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use sysml_ir::names::{as_path_name, bare, inside_parentheses, last, quoted_len};
use sysml_ir::*;
use sysmlv2_syntax::ast::{self, Dialect};
use sysmlv2_syntax::parser::parse_source;
use sysmlv2_syntax::print::print_expr_source;
use sysmlv2_syntax::span::LineIndex;

mod definitions;
mod parts;
mod statements;
mod usages;
mod words;

use crate::behavior::{lift_action_usage, lift_body, lift_transition, Dropped};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsupportedConstruct {
    pub file: String,
    pub package: String,
    pub context: String,
    pub kind: String,
    pub detail: String,
    pub line: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiftStats {
    pub files: usize,
    pub packages: usize,
    pub imports: usize,
    pub comments: usize,
    pub part_defs: usize,
    pub part_usages: usize,
    pub attributes: usize,
    pub port_defs: usize,
    pub port_usages: usize,
    pub interface_defs: usize,
    pub connection_defs: usize,
    pub connections: usize,
    pub item_defs: usize,
    pub enum_defs: usize,
    pub action_defs: usize,
    pub perform_actions: usize,
    pub state_defs: usize,
    pub transitions: usize,
    pub requirement_defs: usize,
    pub requirement_usages: usize,
    pub satisfy_links: usize,
    pub verify_links: usize,
    pub refinements: usize,
    pub calc_defs: usize,
    pub analysis_defs: usize,
    pub analysis_usages: usize,
    pub portions: usize,
    pub views: usize,
    pub unsupported_count: usize,
    /// Constructs the generated Rust DSL drops (`rust_dropped`). Not set by `lift_sysml_units`:
    /// it is known only after codegen, so the `lift` command fills it in.
    #[serde(default)]
    pub rust_dropped_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiftReport {
    pub model: Model,
    pub parse_errors: Vec<String>,
    pub unsupported: Vec<UnsupportedConstruct>,
    pub stats: LiftStats,
}

/// Lift a single `.sysml` source string into a `LiftReport`.
pub fn lift_sysml_source(file_name: &str, src: &str) -> LiftReport {
    lift_sysml_units(&[(file_name.to_string(), src.to_string())])
}

/// The packages that `sysml-emit` adds. What refers to them (`@TBD`, custom units, budget and
/// product line roles) has fields of its own in the model.
const EMITTED: [&str; 6] = [
    TBD_METADATA_PACKAGE,
    sysml_ir::LAWS_PACKAGE,
    CUSTOM_UNIT_METADATA_PACKAGE,
    sysml_ir::BUDGET_METADATA_PACKAGE,
    sysml_ir::UNITS_METADATA_PACKAGE,
    sysml_ir::PRODUCT_LINE_PACKAGE,
];

/// Lift multiple `.sysml` source units together into one `LiftReport`.
pub fn lift_sysml_units(units: &[(String, String)]) -> LiftReport {
    let mut ctx = LifterCtx::default();
    let mut packages = Vec::new();

    // Files that hold only library packages do not say whether the model is checked.
    let (mut marked, mut unmarked) = (false, false);
    for (file_name, src) in units {
        let read = ctx.lift_file(file_name, src);
        if !read.iter().all(sysml_ir::is_sysml_std_package) {
            let is_marked = sysml_ir::checked::is_marked(src);
            marked |= is_marked;
            unmarked |= !is_marked;
        }
        packages.extend(read);
    }

    ctx.stats.unsupported_count = ctx.unsupported.len();
    let mut model = Model {
        packages,
        checked: marked && !unmarked,
    };
    if ctx.has_inner {
        sysml_ir::scope::move_inner_definitions(&mut model);
    }
    let ambiguous = sysml_ir::scope::unique_names(&model).ambiguous;
    ctx.parse_errors.extend(ambiguous);
    LiftReport {
        model,
        parse_errors: ctx.parse_errors,
        unsupported: ctx.unsupported,
        stats: ctx.stats,
    }
}

#[derive(Default)]
struct LifterCtx {
    parse_errors: Vec<String>,
    unsupported: Vec<UnsupportedConstruct>,
    stats: LiftStats,
    /// The definitions inside the part definition being read.
    inner: Vec<PackageMember>,
    /// Was there a part definition with definitions inside?
    has_inner: bool,
    /// Where the members start that are on the list, by their offset in the file.
    not_read: BTreeSet<u32>,
}

/// Where the lifter is, for the list of what it could not lift.
#[derive(Clone, Copy)]
struct Place<'a> {
    file: &'a str,
    package: &'a str,
    /// The element being read, such as `Pump` or `Pump.running`.
    owner: &'a str,
    lines: &'a LineIndex,
}

impl<'a> Place<'a> {
    fn inside(self, owner: &'a str) -> Self {
        Self { owner, ..self }
    }
}

impl LifterCtx {
    fn lift_file(&mut self, file: &str, src: &str) -> Vec<Package> {
        let mut packages = Vec::new();
        self.stats.files += 1;
        let lines = LineIndex::new(src);
        let parsed = parse_source(src);
        for d in &parsed.diagnostics {
            let lc = lines.line_col(d.span.start);
            let (line, col) = (lc.line as usize, lc.col as usize);
            self.parse_errors
                .push(format!("{file}:{line}:{col}: {}", d.message));
        }

        self.not_read.clear();
        let root = Place {
            file,
            package: "<root>",
            owner: "<root>",
            lines: &lines,
        };
        // The comments outside the packages. A model has no files, so they go into the package that
        // follows, or else into the last one.
        let mut loose = Vec::new();
        for member in &parsed.unit.members {
            match &member.kind {
                ast::MemberKind::Package(pkg)
                    if name_of(&pkg.id).is_some_and(|n| EMITTED.contains(&n.as_str())) => {}
                ast::MemberKind::Package(pkg) => {
                    let mut package = self.lift_package(file, &lines, pkg);
                    let before = loose.drain(..).map(|(_, comment)| comment);
                    package.comments.splice(0..0, before);
                    packages.push(package);
                }
                ast::MemberKind::Comment(c) => loose.push((member, self.comment(c))),
                other => {
                    let kind = member_kind_label(other);
                    self.not_lifted(root, member, kind, "top-level non-package member");
                }
            }
        }
        self.report_words(root, &parsed.unit.members, words::Holder::Other);
        match packages.last_mut() {
            Some(last) => last.comments.extend(loose.into_iter().map(|(_, c)| c)),
            None => {
                let why = "a comment in a file without a package";
                for (member, _) in loose {
                    self.not_lifted(root, member, "comment", why);
                }
            }
        }
        packages
    }

    /// Lists something the model has no place for, at the offset `start` in the source.
    fn record(
        &mut self,
        at: Place,
        start: u32,
        kind: impl Into<String>,
        detail: impl Into<String>,
    ) {
        self.unsupported.push(UnsupportedConstruct {
            file: at.file.to_string(),
            package: at.package.to_string(),
            context: at.owner.to_string(),
            kind: kind.into(),
            detail: detail.into(),
            line: at.lines.line_col(start).line as usize,
        });
    }

    fn not_lifted(
        &mut self,
        at: Place,
        m: &ast::Member,
        kind: impl Into<String>,
        detail: impl Into<String>,
    ) {
        self.not_read.insert(m.span.start);
        self.record(at, m.span.start, kind, detail);
    }

    /// As [`Self::not_lifted`], with the name of `u` as the detail.
    fn not_lifted_usage(&mut self, at: Place, m: &ast::Member, u: &ast::Usage, kind: String) {
        let name = name_of(&u.declaration.id).unwrap_or_else(|| format!("{:?}", u.kind));
        self.not_lifted(at, m, kind, name);
    }

    /// `m` is not something that a `parent` (such as a "port def") has in the model.
    fn unsupported_member(&mut self, at: Place, m: &ast::Member, parent: &str) {
        let detail = format!("unsupported {parent} member");
        self.not_lifted(at, m, member_kind_label(&m.kind), detail);
    }

    /// Lists what the behavior reader could not place; `start` is where, when it does not know.
    fn log_dropped(&mut self, at: Place, dropped: Dropped, start: u32) {
        for (kind, known) in dropped {
            let start = match known {
                0 => start,
                known => {
                    self.not_read.insert(known as u32);
                    known as u32
                }
            };
            self.record(at, start, kind, "unsupported in an action or transition");
        }
    }

    fn comment(&mut self, c: &ast::Comment) -> Comment {
        self.stats.comments += 1;
        Comment {
            name: name_of(&c.id),
            body: c.body.trim().to_string(),
        }
    }

    fn comment_as_doc(&mut self, c: &ast::Comment, doc: &mut Option<String>) {
        self.stats.comments += 1;
        append_doc(doc, &c.body);
    }

    fn lift_package(&mut self, file: &str, lines: &LineIndex, pkg: &ast::Package) -> Package {
        self.stats.packages += 1;
        let name = name_of(&pkg.id).unwrap_or_else(|| "UnnamedPackage".to_string());
        let at = Place {
            file,
            package: &name,
            owner: &name,
            lines,
        };
        let mut out = Package {
            name: name.clone(),
            is_library: pkg.is_library,
            ..Default::default()
        };
        for m in pkg.body.iter().flatten() {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Import(imp) => {
                    self.stats.imports += 1;
                    out.imports.push(lift_import(m.visibility, imp));
                }
                ast::MemberKind::Package(sub) => {
                    let sub = self.lift_package(file, lines, sub);
                    out.members.push(PackageMember::Package(sub));
                }
                ast::MemberKind::Definition(def) => {
                    out.members.extend(self.lift_definition(at, m, def));
                }
                ast::MemberKind::Usage(u) => out.members.extend(self.lift_top_usage(at, m, u)),
                ast::MemberKind::Comment(c) => out.comments.push(self.comment(c)),
                _ => self.unsupported_member(at, m, "package"),
            }
        }
        self.report_words(
            at,
            pkg.body.as_deref().unwrap_or_default(),
            words::Holder::Other,
        );
        out
    }
}

fn name_of(id: &ast::Identification) -> Option<String> {
    id.name.as_ref().map(|n| n.value.clone())
}

fn short_name_of(id: &ast::Identification) -> Option<String> {
    id.short_name.as_ref().map(|n| n.value.clone())
}

fn type_of(u: &ast::Usage) -> Option<String> {
    first_typed_by(&u.declaration).0
}

fn multiplicity_of(u: &ast::Usage) -> Option<Multiplicity> {
    lift_multiplicity(u.declaration.multiplicity.as_deref())
}

fn formula(e: &ast::Expr) -> Formula {
    print_expr_source(e, Dialect::Sysml).into()
}

fn value_of(u: &ast::Usage) -> Option<Formula> {
    Some(formula(&u.value.as_ref()?.expr))
}

/// `x default 3`
fn is_default(u: &ast::Usage) -> bool {
    let value = u.value.as_ref();
    value.is_some_and(|v| v.kind == ast::ValueKind::Default)
}

/// `attribute x`, or the same without the word: `:>> x = 3;`.
fn is_attribute(u: &ast::Usage) -> bool {
    let is_kind = matches!(u.kind, ast::UsageKind::Attribute | ast::UsageKind::Default);
    is_kind && !u.prefix.is_end
}

/// The `b` of `then b;`.
fn successor(u: &ast::Usage) -> Option<String> {
    match &u.detail {
        ast::UsageDetail::Succession { target, .. } => Some(target_ref_to_string(&target.target)),
        _ => None,
    }
}

fn is_doc(m: &ast::Member) -> bool {
    matches!(m.kind, ast::MemberKind::Doc(_))
}

fn body_doc(u: &ast::Usage) -> Option<String> {
    let mut doc = None;
    for m in u.body.iter().flatten() {
        if let ast::MemberKind::Doc(d) = &m.kind {
            append_doc(&mut doc, &d.body);
        }
    }
    doc
}

pub(crate) fn append_doc(slot: &mut Option<String>, raw: &str) {
    let lines: Vec<_> = raw.lines().map(str::trim).collect();
    let cleaned = lines.join("\n").trim().to_string();
    if cleaned.is_empty() {
        return;
    }
    match slot {
        Some(existing) => {
            existing.push('\n');
            existing.push_str(&cleaned);
        }
        None => *slot = Some(cleaned),
    }
}

fn lift_import(vis: Option<ast::Visibility>, imp: &ast::Import) -> Import {
    let visibility = match vis {
        Some(ast::Visibility::Private) => Visibility::Private,
        Some(ast::Visibility::Protected) => Visibility::Protected,
        Some(ast::Visibility::Public) | None => Visibility::Public,
    };
    let wildcard = if imp.is_recursive {
        ImportWildcard::RecursiveStar
    } else if imp.is_namespace {
        ImportWildcard::Star
    } else {
        ImportWildcard::None
    };
    Import {
        visibility,
        target: imp.target.to_display_string(),
        wildcard,
    }
}

pub(crate) fn target_ref_to_string(tr: &ast::TargetRef) -> String {
    match tr {
        ast::TargetRef::Name(qn) => feature_name(qn),
        ast::TargetRef::Chain(parts) => {
            let names: Vec<_> = parts.iter().map(feature_name).collect();
            names.join(".")
        }
    }
}

/// A name in a path. One that has a `.` in it keeps its quotes.
pub(crate) fn feature_name(name: &ast::QualifiedName) -> String {
    let global = if name.is_global { "$::" } else { "" };
    let names = name.segments.iter().map(|n| as_path_name(&n.value));
    format!("{global}{}", names.collect::<Vec<_>>().join("::"))
}

/// The name of a definition, which is never a chain.
pub(crate) fn type_name(tr: &ast::TargetRef) -> String {
    match tr {
        ast::TargetRef::Name(qn) => qn.to_display_string(),
        chain => target_ref_to_string(chain),
    }
}

pub(crate) fn first_typed_by(decl: &ast::FeatureDeclaration) -> (Option<String>, bool) {
    for spec in &decl.specializations {
        if let ast::FeatureSpecialization::TypedBy(tys) = spec {
            if let Some(first) = tys.first() {
                return (Some(type_name(&first.target)), first.is_conjugated);
            }
        }
    }
    (None, false)
}

fn all_typed_by(decl: &ast::FeatureDeclaration) -> Vec<String> {
    let mut out = Vec::new();
    for spec in &decl.specializations {
        if let ast::FeatureSpecialization::TypedBy(tys) = spec {
            for t in tys {
                out.push(type_name(&t.target));
            }
        }
    }
    out
}

pub(crate) fn all_subsets(decl: &ast::FeatureDeclaration) -> Vec<String> {
    let mut out = Vec::new();
    for spec in &decl.specializations {
        if let ast::FeatureSpecialization::Subsets(targets) = spec {
            for t in targets {
                out.push(target_ref_to_string(t));
            }
        }
    }
    out
}

pub(crate) fn all_redefines(decl: &ast::FeatureDeclaration) -> Vec<String> {
    let mut out = Vec::new();
    for spec in &decl.specializations {
        if let ast::FeatureSpecialization::Redefines(targets) = spec {
            for t in targets {
                out.push(target_ref_to_string(t));
            }
        }
    }
    out
}

fn first_references(decl: &ast::FeatureDeclaration) -> Option<String> {
    for spec in &decl.specializations {
        if let ast::FeatureSpecialization::References(t) = spec {
            return Some(target_ref_to_string(t));
        }
    }
    None
}

pub(crate) fn lift_multiplicity(m: Option<&ast::Multiplicity>) -> Option<Multiplicity> {
    m.map(|mult| Multiplicity {
        lower: mult
            .lower
            .as_ref()
            .map(|e| print_expr_source(e, Dialect::Sysml)),
        upper: print_expr_source(&mult.upper, Dialect::Sysml),
    })
}

pub(crate) fn lift_direction(d: ast::FeatureDirection) -> Direction {
    match d {
        ast::FeatureDirection::In => Direction::In,
        ast::FeatureDirection::Out => Direction::Out,
        ast::FeatureDirection::InOut => Direction::InOut,
    }
}

fn lift_attribute_usage(u: &ast::Usage) -> AttributeUsage {
    let (ty, _) = first_typed_by(&u.declaration);
    let (mut doc, nested_attributes) = lift_body_attributes(u);
    // `doc /* [evidence] ... */` marks an evidence attribute (see `EVIDENCE_DOC_TAG`).
    let mut is_evidence = false;
    if let Some(d) = &doc {
        if let Some(rest) = d.trim_start().strip_prefix(sysml_ir::EVIDENCE_DOC_TAG) {
            is_evidence = true;
            let rest = rest.trim();
            doc = if rest.is_empty() {
                None
            } else {
                Some(rest.to_string())
            };
        }
    }
    let (value_kind, value, unit) = if let Some(fv) = &u.value {
        let vk = match fv.kind {
            ast::ValueKind::Bound => ValueKind::Bound,
            ast::ValueKind::Initial => ValueKind::Initial,
            ast::ValueKind::Default => ValueKind::Default,
            ast::ValueKind::DefaultInitial => ValueKind::DefaultInitial,
        };
        let (value, unit) = value_and_unit(&fv.expr);
        (vk, Some(value), unit)
    } else {
        (ValueKind::Bound, None, None)
    };

    AttributeUsage {
        short_name: short_name_of(&u.declaration.id),
        name: name_of(&u.declaration.id),
        is_private: false,
        direction: u.prefix.direction.map(lift_direction),
        is_nonunique: u.declaration.is_nonunique,
        is_ordered: u.declaration.is_ordered,
        type_name: ty,
        subsets: all_subsets(&u.declaration),
        redefines: all_redefines(&u.declaration),
        multiplicity: multiplicity_of(u),
        value_kind,
        value,
        unit: unit.or_else(|| body_unit_meta(u)),
        doc,
        is_keywordless: u.kind == ast::UsageKind::Default,
        nested_attributes,
        is_evidence,
        tbd: body_tbd_marks(u),
        budget_role: body_budget_role(u),
        budget_aggregate: body_budget_aggregate(u),
    }
}

/// `@Package::name { ... }`
pub(crate) fn is_metadata_of(u: &ast::Usage, name: &str) -> bool {
    u.kind == ast::UsageKind::Metadata
        && first_typed_by(&u.declaration).0.as_deref().map(last) == Some(name)
}

pub(crate) fn is_tbd_metadata(u: &ast::Usage) -> bool {
    is_metadata_of(u, TBD_METADATA_DEF)
}

/// The fields of `@Package::name { field = value; }` in the body of `u`.
fn body_metadata(u: &ast::Usage, name: &str) -> Option<BTreeMap<String, String>> {
    u.body.iter().flatten().find_map(|m| match &m.kind {
        ast::MemberKind::Usage(sub) if is_metadata_of(sub, name) => {
            Some(extract_metadata_fields(sub))
        }
        _ => None,
    })
}

/// `kg` of `@SysmlStdUnits::Unit { symbol = "kg"; }`: the unit of an attribute without a value.
fn body_unit_meta(u: &ast::Usage) -> Option<String> {
    body_metadata(u, sysml_ir::UNIT_DEF)?.remove("symbol")
}

/// `@SysmlStdBudget::BudgetRole { role = "..."; }` (C1.1)
fn body_budget_role(u: &ast::Usage) -> Option<sysml_ir::BudgetRole> {
    body_budget_meta(u, sysml_ir::BUDGET_ROLE_DEF)
}

/// `aggregate = true;` in the same (D7)
fn body_budget_aggregate(u: &ast::Usage) -> bool {
    let role = body_metadata(u, sysml_ir::BUDGET_ROLE_DEF);
    role.is_some_and(|fields| fields.get("aggregate").is_some_and(|v| v == "true"))
}

/// The `role` of `@SysmlStdBudget::name { role = "..."; }`
fn body_budget_meta(u: &ast::Usage, name: &str) -> Option<sysml_ir::BudgetRole> {
    sysml_ir::BudgetRole::parse(body_metadata(u, name)?.get("role")?)
}

/// Names and numbers with operators, as `kg*m/s^2`: anything else in `[ ]` stays part of the value.
fn is_unit(e: &ast::Expr) -> bool {
    match &e.kind {
        ast::ExprKind::Literal(l) => !matches!(l, ast::Literal::String(_)),
        ast::ExprKind::Ref(_) => true,
        ast::ExprKind::Binary { lhs, rhs, .. } => is_unit(lhs) && is_unit(rhs),
        ast::ExprKind::Unary { operand, .. } => is_unit(operand),
        _ => false,
    }
}

/// `2.5 [kg]` as `2.5` and `kg`. SysML reads `-1 [ms]` as minus (1 ms); here it is -1 and `ms`.
fn value_and_unit(e: &ast::Expr) -> (Formula, Option<String>) {
    let (sign, quantity) = match &e.kind {
        ast::ExprKind::Unary {
            op: ast::UnaryOp::Minus,
            operand,
        } => ("-", &**operand),
        _ => ("", e),
    };
    let ast::ExprKind::Bracket { target, arg } = &quantity.kind else {
        return (formula(e), None);
    };
    let is_literal = matches!(target.kind, ast::ExprKind::Literal(_));
    if !is_unit(arg) || !(sign.is_empty() || is_literal) {
        return (formula(e), None);
    }
    let value = print_expr_source(target, Dialect::Sysml);
    // `(a / b) [s]`: the parentheses are there for the unit only.
    let value = inside_parentheses(&value).unwrap_or(&value);
    let unit = clean_lifted_unit(&print_expr_source(arg, Dialect::Sysml));
    (format!("{sign}{value}").into(), Some(unit))
}

pub(crate) fn clean_lifted_unit(raw: &str) -> String {
    let s = raw.trim();
    let prefix = format!("{CUSTOM_UNIT_METADATA_PACKAGE}::");
    let s = s.strip_prefix(&prefix).unwrap_or(s);
    match quoted_len(s) == Some(s.len()) {
        // One name with `::` in it: only the quotes tell that it is not a path.
        true if s.contains("::") => s.to_string(),
        // A quoted unit name (`'pound-force per square inch (psi)'`) keeps its spaces.
        true => sysmlv2_syntax::lexer::unescape(s),
        // An operator expression prints as `kg / s`; rsysdsl writes units as `kg/s`.
        false => without_spaces(s),
    }
}

/// A formula without the spaces between its names.
fn without_spaces(formula: &str) -> String {
    let mut out = String::new();
    let mut rest = formula;
    while let Some(c) = rest.chars().next() {
        let len = quoted_len(rest).unwrap_or(c.len_utf8());
        if !c.is_whitespace() {
            out += &rest[..len];
        }
        rest = &rest[len..];
    }
    out
}

fn lift_directed_item(u: &ast::Usage) -> Option<DirectedItem> {
    let redefines = all_redefines(&u.declaration);
    // `out item :>> reading : T;` has no own name: it takes the redefined feature's name.
    let name = match u.declaration.id.name.as_ref() {
        Some(n) => n.value.clone(),
        None => bare(redefines.first()?).to_string(),
    };
    let (ty, _) = first_typed_by(&u.declaration);
    Some(DirectedItem {
        direction: u.prefix.direction.map(lift_direction),
        name,
        type_name: ty.unwrap_or_default(),
        multiplicity: multiplicity_of(u),
        subsets: all_subsets(&u.declaration),
        redefines,
        doc: body_doc(u),
    })
}

fn lift_port_usage(u: &ast::Usage) -> PortUsage {
    let name = name_of(&u.declaration.id).unwrap_or_default();
    let (ty, conj) = first_typed_by(&u.declaration);
    let (doc, attributes) = lift_body_attributes(u);
    let redefines = all_redefines(&u.declaration);
    PortUsage {
        attributes,
        name: if name.is_empty() {
            bare(redefines.first().map_or("", |r| r)).to_string()
        } else {
            name
        },
        type_name: ty.unwrap_or_default(),
        type_is_inherited: false,
        conjugated: conj,
        multiplicity: multiplicity_of(u),
        subsets: all_subsets(&u.declaration),
        redefines,
        doc,
        tbd: body_tbd_marks(u),
    }
}

fn lift_perform_action(u: &ast::Usage, dropped: &mut Dropped) -> PerformAction {
    let said = lift_action_usage(u, dropped);
    let detail = ActionUsage {
        name: String::new(),
        references: None,
        type_name: None,
        redefines: Vec::new(),
        ..said
    };
    PerformAction {
        name: name_of(&u.declaration.id),
        action_type: said.type_name,
        references: first_references(&u.declaration),
        redefines: said.redefines,
        detail: (detail != ActionUsage::default()).then_some(detail),
    }
}

/// The ends of a connection as `(name, target)`: of `connect cause ::> a to b`, or in its body
/// (`end cause ::> a;`).
fn connection_ends(u: &ast::Usage) -> Vec<(Option<String>, String)> {
    if let ast::UsageDetail::Connector { ends } = &u.detail {
        let end = |e: &ast::ConnectorEnd| {
            let name = e.name.as_ref().map(|n| n.value.clone());
            (name, target_ref_to_string(&e.target))
        };
        return ends.iter().map(end).collect();
    }
    let ends = u.body.iter().flatten().filter_map(|m| match &m.kind {
        ast::MemberKind::Usage(end) => Some((name_of(&end.declaration.id), end_target(end)?)),
        _ => None,
    });
    ends.collect()
}

/// `a` of `end cause ::> a;`
fn end_target(u: &ast::Usage) -> Option<String> {
    let is_plain = u.kind == ast::UsageKind::Default;
    reference_of_end(u).filter(|_| is_plain)
}

/// The same, also for one with a mark: `end #original ::> a;`.
fn reference_of_end(u: &ast::Usage) -> Option<String> {
    let is_end = u.prefix.is_end && u.body.is_none();
    match u.declaration.specializations.as_slice() {
        [ast::FeatureSpecialization::References(target)] if is_end => {
            Some(target_ref_to_string(target))
        }
        _ => None,
    }
}

fn lift_connection_usage(u: &ast::Usage) -> ConnectionUsage {
    let kind = if u.kind == ast::UsageKind::Interface {
        ConnectionKind::Interface
    } else {
        ConnectionKind::Connection
    };
    let (ty, _) = first_typed_by(&u.declaration);
    let mut ends = connection_ends(u).into_iter();
    let (from_end, from) = ends.next().unzip();
    let (to_end, to) = ends.next().unzip();
    let (doc, attributes) = lift_body_attributes(u);
    ConnectionUsage {
        from_end: from_end.flatten(),
        to_end: to_end.flatten(),
        more_ends: ends
            .map(|(name, target)| ConnectionEnd { name, target })
            .collect(),
        kind,
        is_abstract: u.prefix.is_abstract,
        name: name_of(&u.declaration.id),
        type_name: ty,
        multiplicity: multiplicity_of(u),
        is_nonunique: u.declaration.is_nonunique,
        subsets: all_subsets(&u.declaration),
        from,
        to,
        doc,
        tbd: body_tbd_marks(u),
        attributes,
    }
}

fn lift_flow_usage(u: &ast::Usage) -> FlowUsage {
    let name = name_of(&u.declaration.id);
    let (mut item_type, mut from, mut to) = (None, None, None);
    if let ast::UsageDetail::Flow {
        payload,
        source,
        target,
    } = &u.detail
    {
        if let Some(p) = payload {
            for spec in &p.specializations {
                if let ast::FeatureSpecialization::TypedBy(tys) = spec {
                    if let Some(first) = tys.first() {
                        item_type = Some(type_name(&first.target));
                        break;
                    }
                }
            }
            if item_type.is_none() {
                if let Some(id_name) = &p.id.name {
                    item_type = Some(id_name.value.clone());
                }
            }
        }
        if let Some(s) = source {
            from = Some(target_ref_to_string(&s.target));
        }
        if let Some(t) = target {
            to = Some(target_ref_to_string(&t.target));
        }
    }
    let (doc, attributes) = lift_body_attributes(u);
    let (type_name, _) = first_typed_by(&u.declaration);
    FlowUsage {
        name,
        item_type,
        from,
        to,
        type_name,
        is_abstract: u.prefix.is_abstract,
        multiplicity: multiplicity_of(u),
        is_nonunique: u.declaration.is_nonunique,
        subsets: all_subsets(&u.declaration),
        metadata: u
            .prefix
            .metadata
            .iter()
            .map(|q| q.to_display_string())
            .collect(),
        attributes,
        doc,
    }
}

/// Doc text and attribute usages / keyword-less redefinitions (`:>> x = v;`) in a usage body.
fn lift_body_attributes(u: &ast::Usage) -> (Option<String>, Vec<AttributeUsage>) {
    let mut doc = None;
    let mut attrs = Vec::new();
    for m in u.body.iter().flatten() {
        match &m.kind {
            ast::MemberKind::Doc(d) => append_doc(&mut doc, &d.body),
            ast::MemberKind::Usage(sub) if is_attribute(sub) => {
                let mut au = lift_attribute_usage(sub);
                au.is_private = matches!(m.visibility, Some(ast::Visibility::Private));
                attrs.push(au);
            }
            _ => {}
        }
    }
    (doc, attrs)
}

/// `ref <name> : T;`, `ref :>> f = expr;`, `ref f : T default expr;` -> a bare-ref [`PartUsage`].
fn lift_ref_usage(u: &ast::Usage) -> PartUsage {
    let (doc, attributes) = lift_body_attributes(u);
    PartUsage {
        is_ref: true,
        is_bare_ref: true,
        doc,
        attributes,
        ..part_declaration(u)
    }
}

/// What stands before the body of a `part` or a `ref`.
fn part_declaration(u: &ast::Usage) -> PartUsage {
    let is_bound = |v: &ast::FeatureValue| matches!(v.kind, ast::ValueKind::Bound);
    PartUsage {
        name: name_of(&u.declaration.id),
        type_names: all_typed_by(&u.declaration),
        subsets: all_subsets(&u.declaration),
        redefines: all_redefines(&u.declaration),
        multiplicity: multiplicity_of(u),
        is_ordered: u.declaration.is_ordered,
        default_value: value_of(u),
        value_is_bound: u.value.as_deref().is_some_and(is_bound),
        ..Default::default()
    }
}

/// `allocate X to Y;` / `allocation a allocate X to Y;`.
fn lift_allocation(u: &ast::Usage) -> Option<AllocationUsage> {
    if let ast::UsageDetail::Connector { ends } = &u.detail {
        if ends.len() >= 2 {
            return Some(AllocationUsage {
                name: name_of(&u.declaration.id),
                from: target_ref_to_string(&ends[0].target),
                to: target_ref_to_string(&ends[1].target),
                doc: body_doc(u),
            });
        }
    }
    None
}

fn lift_binding_usage(u: &ast::Usage) -> Option<BindingUsage> {
    let name = name_of(&u.declaration.id);
    if let ast::UsageDetail::Binding { ends } = &u.detail {
        if ends.len() >= 2 {
            return Some(BindingUsage {
                name,
                lhs: target_ref_to_string(&ends[0].target).into(),
                rhs: target_ref_to_string(&ends[1].target).into(),
            });
        }
    }
    None
}

fn lift_subject(u: &ast::Usage) -> SubjectDecl {
    let name = name_of(&u.declaration.id).unwrap_or_else(|| "subject".to_string());
    let (ty, _) = first_typed_by(&u.declaration);
    SubjectDecl {
        name,
        type_name: ty.unwrap_or_default(),
    }
}

fn is_negated(u: &ast::Usage) -> bool {
    matches!(u.detail, ast::UsageDetail::Satisfy { negated: true, .. })
}

/// `#derivation connection { end #original ::> a; end #derive ::> b; }`, if it is that and no more.
fn derivation(u: &ast::Usage) -> Option<Derivation> {
    let is_marked = |list: &[ast::QualifiedName], words: [&str; 2]| matches!(list, [m] if words.contains(&last(&m.to_display_string())));
    let is_it = is_marked(&u.prefix.metadata, ["derivation", "DerivationMetadata"]);
    let mut out = Derivation {
        name: name_of(&u.declaration.id).filter(|_| is_it),
        ..Default::default()
    };
    for m in u.body.iter().flatten().filter(|_| is_it) {
        let ast::MemberKind::Usage(end) = &m.kind else {
            return None;
        };
        let (marks, target) = (&end.prefix.metadata, reference_of_end(end)?);
        if is_marked(marks, ["original", "OriginalRequirementMetadata"]) && out.original.is_empty()
        {
            out.original = target;
        } else if is_marked(marks, ["derive", "DerivedRequirementMetadata"]) {
            out.derived.push(target);
        } else {
            return None;
        }
    }
    (!out.original.is_empty() && !out.derived.is_empty()).then_some(out)
}

/// `x` of `return verdict = PassIf(x);`
fn pass_condition(u: &ast::Usage) -> Option<Formula> {
    let value = value_of(u)?;
    let (name, rest) = value.split_once('(')?;
    let of = rest.strip_suffix(')')?;
    let is_it = matches!(value.tree(), Ok(sysml_ir::expr::Expr::Call(_, args)) if args.len() == 1);
    let of = of.trim().strip_prefix("isPassing =").unwrap_or(of).trim();
    (is_it && last(name.trim()) == "PassIf").then(|| of.into())
}

fn lift_satisfy(u: &ast::Usage) -> SatisfyStmt {
    let ref_target = first_references(&u.declaration);
    let typed_target = first_typed_by(&u.declaration).0;
    let is_typed = ref_target.is_none() && typed_target.is_some();
    let mut name = name_of(&u.declaration.id);
    // `satisfy requirement r1;` names nothing else: `r1` is the requirement.
    let req = ref_target
        .or(typed_target)
        .or_else(|| name.take())
        .unwrap_or_default();
    let (asserted, by) = match &u.detail {
        ast::UsageDetail::Satisfy { asserted, by, .. } => {
            (*asserted, by.as_ref().map(target_ref_to_string))
        }
        _ => (false, None),
    };
    // C3 / D6: `attribute :>> reqAttr = design.path;` redefinitions in the satisfy body bind
    // requirement attributes; `@SysmlStdBudget::BudgetTotal` marks a budget rollup total.
    let mut bindings = Vec::new();
    for m in u.body.iter().flatten() {
        if let ast::MemberKind::Usage(sub) = &m.kind {
            // `:>> reqAttr = ...;` alone says the same as with `attribute` before it.
            if !matches!(
                sub.kind,
                ast::UsageKind::Attribute | ast::UsageKind::Default
            ) {
                continue;
            }
            let au = lift_attribute_usage(sub);
            let Some(attribute) = au.name.clone().or_else(|| au.redefines.first().cloned()) else {
                continue;
            };
            let total = body_budget_meta(sub, sysml_ir::BUDGET_TOTAL_DEF);
            bindings.push(sysml_ir::RequirementBinding {
                attribute,
                value: value_of(sub).filter(|_| total.is_none()),
                total,
            });
        }
    }
    SatisfyStmt {
        asserted,
        is_typed,
        name,
        requirement: req,
        by,
        bindings,
    }
}

fn lift_verify(u: &ast::Usage) -> VerifyStmt {
    let req = first_references(&u.declaration)
        .or_else(|| first_typed_by(&u.declaration).0)
        .or_else(|| name_of(&u.declaration.id))
        .unwrap_or_default();
    VerifyStmt {
        requirement: req,
        by: None,
    }
}

/// The condition that a member of a constraint states: `a < b` or `x = 3;`.
fn constraint_expr(m: &ast::Member) -> Option<Formula> {
    match &m.kind {
        ast::MemberKind::Result(expr) => Some(formula(expr)),
        ast::MemberKind::Usage(u) => {
            let (name, value) = (name_of(&u.declaration.id)?, value_of(u)?);
            Some(format!("{name} = {value};").into())
        }
        _ => None,
    }
}

/// The feature of `@LawMetadata::RateOf { feature = "Part::feature"; }`.
fn rate_of(u: &ast::Usage) -> Option<String> {
    is_metadata_of(u, sysml_ir::RATE_OF_DEF)
        .then(|| extract_metadata_fields(u).remove("feature"))?
}

/// Lift `@TbdMetadata::TBD { category = "..."; reason = "..."; owner = "..."; resolveBy = "..."; }`.
fn extract_tbd_mark(u: &ast::Usage) -> Option<TbdMark> {
    if !is_tbd_metadata(u) {
        return None;
    }
    let f = extract_metadata_fields(u);
    Some(TbdMark {
        kind: f
            .get("category")
            .and_then(|k| TbdKind::parse(k))
            .unwrap_or_default(),
        reason: f.get("reason").cloned().unwrap_or_default(),
        owner: f.get("owner").cloned().filter(|o| !o.is_empty()),
        resolve_by: f
            .get("resolveBy")
            .and_then(|p| TbdPhase::parse(p))
            .unwrap_or_default(),
    })
}

/// Lift `@SysmlStdProductLine::PlElement { role = "..."; variantOf = "..."; requires = "..."; excludes = "..."; }`.
fn extract_pl_mark(u: &ast::Usage) -> Option<sysml_ir::PlMark> {
    if !is_metadata_of(u, sysml_ir::PL_ELEMENT_DEF) {
        return None;
    }
    let f = extract_metadata_fields(u);
    let role = sysml_ir::PlRole::parse(f.get("role")?)?;
    let names = |k: &str| -> Vec<String> {
        f.get(k)
            .map(|v| v.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default()
    };
    Some(sysml_ir::PlMark {
        role,
        variant_of: f.get("variantOf").cloned().filter(|v| !v.is_empty()),
        requires: names("requires"),
        excludes: names("excludes"),
    })
}

/// TBD marks among the body members of a usage (attribute, port, connection, transition, ...).
pub(crate) fn body_tbd_marks(u: &ast::Usage) -> Vec<TbdMark> {
    let mut out = Vec::new();
    if let Some(body) = &u.body {
        for m in body {
            if let ast::MemberKind::Usage(sub) = &m.kind {
                out.extend(extract_tbd_mark(sub));
            }
        }
    }
    out
}

fn extract_rationale_text(u: &ast::Usage) -> Option<String> {
    let (ty, _) = first_typed_by(&u.declaration);
    if ty.as_deref() != Some("Rationale") {
        return None;
    }
    extract_metadata_fields(u).get("text").cloned()
}

fn extract_metadata_fields(u: &ast::Usage) -> BTreeMap<String, String> {
    let fields = u.body.iter().flatten().filter_map(|m| match &m.kind {
        ast::MemberKind::Usage(field) => {
            let value = &field.value.as_ref()?.expr;
            let text = match &value.kind {
                ast::ExprKind::Literal(ast::Literal::String(s)) => s.clone(),
                _ => print_expr_source(value, Dialect::Sysml),
            };
            // `occurrence` is a word of SysML too: `occurrence = 3;` is an occurrence without a name.
            let unnamed =
                || (field.kind == ast::UsageKind::Occurrence).then(|| "occurrence".into());
            Some((name_of(&field.declaration.id).or_else(unnamed)?, text))
        }
        _ => None,
    });
    fields.collect()
}

/// The same, with nothing for a field that is not there.
struct Fields(BTreeMap<String, String>);

impl Fields {
    fn of(u: &ast::Usage, name: &str) -> Option<Self> {
        is_metadata_of(u, name).then(|| Self(extract_metadata_fields(u)))
    }

    fn text(&self, field: &str) -> String {
        self.0.get(field).cloned().unwrap_or_default()
    }

    /// From 1 to 10, as FMEA rates.
    fn rating(&self, field: &str) -> Option<u8> {
        let rating = self.0.get(field)?.parse().ok()?;
        (1..=10).contains(&rating).then_some(rating)
    }
}

fn extract_safety_goal_meta(u: &ast::Usage) -> Option<SafetyGoalMeta> {
    let fields = Fields::of(u, "SafetyGoal")?;
    Some(SafetyGoalMeta {
        asil: fields.text("asil"),
        safe_state: fields.text("safeState"),
        ftti_ms: fields.text("fttiMs").parse().ok(),
    })
}

/// Nothing if a rating is missing or impossible: another number in its place would be a wrong risk.
fn extract_fmea_meta(u: &ast::Usage) -> Option<FmeaEntry> {
    let fields = Fields::of(u, "FMEA")?;
    Some(FmeaEntry {
        failure_mode: fields.text("failureMode"),
        effect: fields.text("effect"),
        severity: fields.rating("severity")?,
        occurrence: fields.rating("occurrence")?,
        detection: fields.rating("detection")?,
        asil: fields.0.get("asil").cloned(),
    })
}

fn extract_asil_decomp_meta(u: &ast::Usage) -> Option<AsilDecompositionMeta> {
    let fields = Fields::of(u, "AsilDecomposition")?;
    Some(AsilDecompositionMeta {
        goal: fields.text("goal"),
        left_part: fields.text("leftPart"),
        left_asil: fields.text("leftAsil"),
        right_part: fields.text("rightPart"),
        right_asil: fields.text("rightAsil"),
    })
}

pub(crate) fn member_kind_label(k: &ast::MemberKind) -> String {
    match k {
        ast::MemberKind::Package(_) => "package".to_string(),
        ast::MemberKind::Import(_) => "import".to_string(),
        ast::MemberKind::Alias(_) => "alias".to_string(),
        ast::MemberKind::Comment(_) => "comment".to_string(),
        ast::MemberKind::Doc(_) => "doc".to_string(),
        ast::MemberKind::TextualRep(_) => "textual_rep".to_string(),
        ast::MemberKind::Definition(d) => format!("def:{:?}", d.kind),
        ast::MemberKind::Usage(u) => format!("usage:{:?}", u.kind),
        ast::MemberKind::Filter(_) => "filter".to_string(),
        ast::MemberKind::Dependency(_) => "dependency".to_string(),
        ast::MemberKind::InitialNode(_) => "initial_node".to_string(),
        ast::MemberKind::Subject(_) => "subject".to_string(),
        ast::MemberKind::Actor(_) => "actor".to_string(),
        ast::MemberKind::Stakeholder(_) => "stakeholder".to_string(),
        ast::MemberKind::Objective(_) => "objective".to_string(),
        ast::MemberKind::RequirementConstraint { .. } => "requirement_constraint".to_string(),
        ast::MemberKind::FramedConcern(_) => "framed_concern".to_string(),
        ast::MemberKind::RequirementVerification(_) => "requirement_verification".to_string(),
        ast::MemberKind::StateSubaction { .. } => "state_subaction".to_string(),
        ast::MemberKind::Expose(_) => "expose".to_string(),
        ast::MemberKind::Render(_) => "render".to_string(),
        ast::MemberKind::Return(_) => "return".to_string(),
        ast::MemberKind::Result(_) => "result".to_string(),
        ast::MemberKind::Relationship(_) => "relationship".to_string(),
        ast::MemberKind::MultiplicityDecl(_) => "multiplicity_decl".to_string(),
    }
}
