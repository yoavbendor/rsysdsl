//! AST -> IR lifter built directly on `sysmlv2-syntax`.
//!
//! Every SysML v2 construct encountered in the parsed AST is either lifted
//! cleanly into `sysml_ir` or recorded in `LiftReport.unsupported` with file,
//! package, element path, kind, and source line — never silently dropped.

use serde::{Deserialize, Serialize};
use sysml_ir::*;
use sysmlv2_syntax::ast::{self, Dialect};
use sysmlv2_syntax::parser::parse_source;
use sysmlv2_syntax::print::print_expr_source;
use sysmlv2_syntax::span::LineIndex;

use crate::behavior::{is_plain_body, lift_action_usage, lift_body, lift_transition, Dropped};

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

/// Lift multiple `.sysml` source units together into one `LiftReport`.
pub fn lift_sysml_units(units: &[(String, String)]) -> LiftReport {
    let mut ctx = LifterCtx {
        parse_errors: Vec::new(),
        unsupported: Vec::new(),
        stats: LiftStats::default(),
    };
    let mut packages = Vec::new();

    for (file_name, src) in units {
        ctx.stats.files += 1;
        let lines = LineIndex::new(src);
        let parsed = parse_source(src);
        for d in &parsed.diagnostics {
            let lc = lines.line_col(d.span.start);
            let (line, col) = (lc.line as usize, lc.col as usize);
            ctx.parse_errors
                .push(format!("{file_name}:{line}:{col}: {}", d.message));
        }

        for member in &parsed.unit.members {
            match &member.kind {
                // Auto-generated emitter metadata/custom-unit libraries (TBD, custom units, budget
                // roles, product-line roles) are regenerated on emit;
                // `@TBD` usages are lifted into `tbd` fields and `CustomUnitMetadata::` prefixes
                // are stripped back to the raw custom unit symbol.
                ast::MemberKind::Package(pkg)
                    if pkg.id.name.as_ref().is_some_and(|n| {
                        n.value == TBD_METADATA_PACKAGE
                            || n.value == sysml_ir::LAWS_PACKAGE
                            || n.value == CUSTOM_UNIT_METADATA_PACKAGE
                            || n.value == sysml_ir::BUDGET_METADATA_PACKAGE
                            || n.value == sysml_ir::UNITS_METADATA_PACKAGE
                            || n.value == sysml_ir::PRODUCT_LINE_PACKAGE
                    }) => {}
                ast::MemberKind::Package(pkg) => {
                    packages.push(ctx.lift_package(file_name, &lines, pkg));
                }
                ast::MemberKind::Comment(_) | ast::MemberKind::Doc(_) => {}
                other => {
                    let line = lines.line_col(member.span.start).line as usize;
                    ctx.record_unsupported(
                        file_name,
                        "<root>",
                        "<root>",
                        member_kind_label(other),
                        "top-level non-package member",
                        line,
                    );
                }
            }
        }
    }

    ctx.stats.unsupported_count = ctx.unsupported.len();
    LiftReport {
        model: Model { packages },
        parse_errors: ctx.parse_errors,
        unsupported: ctx.unsupported,
        stats: ctx.stats,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastMemberKind {
    Part,
    Requirement,
    Item,
    Connection,
    Other,
}

struct LifterCtx {
    parse_errors: Vec<String>,
    unsupported: Vec<UnsupportedConstruct>,
    stats: LiftStats,
}

impl LifterCtx {
    fn record_unsupported(
        &mut self,
        file: &str,
        package: &str,
        context: &str,
        kind: impl Into<String>,
        detail: impl Into<String>,
        line: usize,
    ) {
        self.unsupported.push(UnsupportedConstruct {
            file: file.to_string(),
            package: package.to_string(),
            context: context.to_string(),
            kind: kind.into(),
            detail: detail.into(),
            line,
        });
    }

    /// Log what the behavior reader could not place; `at` is where, when it does not know.
    fn log_dropped(
        &mut self,
        (file, pkg_name, context): (&str, &str, &str),
        dropped: Dropped,
        lines: &LineIndex,
        at: usize,
    ) {
        for (kind, start) in dropped {
            let start = if start == 0 { at } else { start };
            let line = lines.line_col(start as u32).line as usize;
            let detail = "unsupported in an action or transition";
            self.record_unsupported(file, pkg_name, context, kind, detail, line);
        }
    }

    fn lift_perform(
        &mut self,
        context: (&str, &str, &str),
        lines: &LineIndex,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> PerformAction {
        let mut dropped = Dropped::new();
        let performed = lift_perform_action(u, &mut dropped);
        self.log_dropped(context, dropped, lines, m.span.start as usize);
        performed
    }

    /// Log every body member of `u` that the IR does not carry (so nothing is dropped silently).
    fn log_unconsumed(
        &mut self,
        file: &str,
        pkg_name: &str,
        context: &str,
        what: &str,
        u: &ast::Usage,
        lines: &LineIndex,
    ) {
        for (kind, line) in unconsumed_body_members(u, lines) {
            self.record_unsupported(
                file,
                pkg_name,
                context,
                format!("{what}_member:{kind}"),
                format!("unsupported {what} body member"),
                line,
            );
        }
    }

    fn lift_package(&mut self, file: &str, lines: &LineIndex, pkg: &ast::Package) -> Package {
        self.stats.packages += 1;
        let pkg_name = pkg
            .id
            .name
            .as_ref()
            .map(|n| n.value.clone())
            .unwrap_or_else(|| "UnnamedPackage".to_string());
        let mut out = Package {
            name: pkg_name.clone(),
            is_library: pkg.is_library,
            doc: None,
            comments: Vec::new(),
            imports: Vec::new(),
            members: Vec::new(),
        };

        if let Some(body) = &pkg.body {
            for m in body {
                let line = lines.line_col(m.span.start).line as usize;
                match &m.kind {
                    ast::MemberKind::Doc(d) => {
                        append_doc(&mut out.doc, &d.body);
                    }
                    ast::MemberKind::Import(imp) => {
                        self.stats.imports += 1;
                        out.imports.push(lift_import(m.visibility, imp));
                    }
                    ast::MemberKind::Package(sub) => {
                        out.members
                            .push(PackageMember::Package(self.lift_package(file, lines, sub)));
                    }
                    ast::MemberKind::Definition(def) => {
                        if let Some(pm) = self.lift_definition(file, &pkg_name, lines, def, line) {
                            out.members.push(pm);
                        }
                    }
                    ast::MemberKind::Usage(u) => {
                        if let Some(pm) = self.lift_top_usage(file, &pkg_name, lines, u, line) {
                            out.members.push(pm);
                        }
                    }
                    ast::MemberKind::Comment(c) => {
                        self.stats.comments += 1;
                        out.comments.push(Comment {
                            name: c.id.name.as_ref().map(|n| n.value.clone()),
                            body: c.body.trim().to_string(),
                        });
                    }
                    other => {
                        self.record_unsupported(
                            file,
                            &pkg_name,
                            &pkg_name,
                            member_kind_label(other),
                            "unsupported package member",
                            line,
                        );
                    }
                }
            }
        }
        out
    }

    fn lift_definition(
        &mut self,
        file: &str,
        pkg_name: &str,
        lines: &LineIndex,
        def: &ast::Definition,
        line: usize,
    ) -> Option<PackageMember> {
        let name = def
            .id
            .name
            .as_ref()
            .map(|n| n.value.clone())
            .or_else(|| def.id.short_name.as_ref().map(|n| n.value.clone()))
            .unwrap_or_else(|| "Anonymous".to_string());
        let specs: Vec<String> = def.specializes.iter().map(target_ref_to_string).collect();

        match def.kind {
            ast::DefKind::Part => {
                self.stats.part_defs += 1;
                let mut pd = PartDef {
                    name: name.clone(),
                    is_abstract: def.prefix.is_abstract,
                    is_individual: def.prefix.is_individual,
                    is_variation: def.prefix.is_variation,
                    doc: None,
                    specializes: specs,
                    ..Default::default()
                };
                if let Some(body) = &def.body {
                    let mut last_kind = LastMemberKind::Other;
                    for m in body {
                        last_kind = self.lift_part_def_member(
                            file, pkg_name, &name, lines, m, &mut pd, last_kind,
                        );
                    }
                }
                Some(PackageMember::PartDef(pd))
            }
            ast::DefKind::Port => {
                self.stats.port_defs += 1;
                let mut pd = PortDef {
                    name: name.clone(),
                    is_abstract: def.prefix.is_abstract,
                    doc: None,
                    specializes: specs,
                    is_symmetric: false,
                    items: Vec::new(),
                    attributes: Vec::new(),
                    tbd: Vec::new(),
                };
                if let Some(body) = &def.body {
                    for m in body {
                        let mline = lines.line_col(m.span.start).line as usize;
                        match &m.kind {
                            ast::MemberKind::Doc(d) => append_doc(&mut pd.doc, &d.body),
                            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Item => {
                                if let Some(di) = lift_directed_item(u) {
                                    pd.items.push(di);
                                }
                            }
                            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Attribute => {
                                self.stats.attributes += 1;
                                pd.attributes.push(lift_attribute_usage(u));
                            }
                            ast::MemberKind::Usage(u) if is_tbd_metadata(u) => {
                                pd.tbd.extend(extract_tbd_mark(u));
                            }
                            other => {
                                self.record_unsupported(
                                    file,
                                    pkg_name,
                                    &name,
                                    member_kind_label(other),
                                    "unsupported port def member",
                                    mline,
                                );
                            }
                        }
                    }
                }
                pd.is_symmetric = !pd.items.is_empty()
                    && pd
                        .items
                        .iter()
                        .all(|it| it.direction == Some(Direction::InOut));
                Some(PackageMember::PortDef(pd))
            }
            ast::DefKind::Interface => {
                self.stats.interface_defs += 1;
                let mut id = InterfaceDef {
                    name: name.clone(),
                    is_abstract: def.prefix.is_abstract,
                    doc: None,
                    specializes: specs,
                    attributes: Vec::new(),
                    ends: Vec::new(),
                    tbd: Vec::new(),
                };
                if let Some(body) = &def.body {
                    for m in body {
                        let mline = lines.line_col(m.span.start).line as usize;
                        match &m.kind {
                            ast::MemberKind::Doc(d) => append_doc(&mut id.doc, &d.body),
                            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Attribute => {
                                self.stats.attributes += 1;
                                id.attributes.push(lift_attribute_usage(u));
                            }
                            ast::MemberKind::Usage(u) if u.prefix.is_end => {
                                let ename = u
                                    .declaration
                                    .id
                                    .name
                                    .as_ref()
                                    .map(|n| n.value.clone())
                                    .unwrap_or_else(|| "end".to_string());
                                let (ty, conj) = first_typed_by(&u.declaration);
                                id.ends.push(InterfaceEnd {
                                    name: ename,
                                    type_name: ty.unwrap_or_default(),
                                    conjugated: conj,
                                    multiplicity: lift_multiplicity(
                                        u.declaration.multiplicity.as_deref(),
                                    ),
                                });
                            }
                            ast::MemberKind::Usage(u) if is_tbd_metadata(u) => {
                                id.tbd.extend(extract_tbd_mark(u));
                            }
                            other => {
                                self.record_unsupported(
                                    file,
                                    pkg_name,
                                    &name,
                                    member_kind_label(other),
                                    "unsupported interface def member",
                                    mline,
                                );
                            }
                        }
                    }
                }
                Some(PackageMember::InterfaceDef(id))
            }
            ast::DefKind::Connection => {
                self.stats.connection_defs += 1;
                let mut cd = ConnectionDef {
                    name: name.clone(),
                    is_abstract: def.prefix.is_abstract,
                    doc: None,
                    specializes: specs,
                    ends: Vec::new(),
                };
                if let Some(body) = &def.body {
                    for m in body {
                        let mline = lines.line_col(m.span.start).line as usize;
                        match &m.kind {
                            ast::MemberKind::Doc(d) => append_doc(&mut cd.doc, &d.body),
                            ast::MemberKind::Usage(u) => {
                                let ename = u
                                    .declaration
                                    .id
                                    .name
                                    .as_ref()
                                    .map(|n| n.value.clone())
                                    .unwrap_or_else(|| "end".to_string());
                                let (ty, _) = first_typed_by(&u.declaration);
                                let kw = match u.kind {
                                    ast::UsageKind::Part => "part",
                                    ast::UsageKind::Requirement => "requirement",
                                    ast::UsageKind::Port => "port",
                                    ast::UsageKind::Item => "item",
                                    _ => "part",
                                };
                                cd.ends.push(ConnectionEndDecl {
                                    is_ref: u.prefix.is_ref,
                                    kind_keyword: kw.to_string(),
                                    name: ename,
                                    type_name: ty.unwrap_or_default(),
                                    multiplicity: lift_multiplicity(
                                        u.declaration.multiplicity.as_deref(),
                                    ),
                                    subsets: all_subsets(&u.declaration),
                                });
                            }
                            other => {
                                self.record_unsupported(
                                    file,
                                    pkg_name,
                                    &name,
                                    member_kind_label(other),
                                    "unsupported connection def member",
                                    mline,
                                );
                            }
                        }
                    }
                }
                Some(PackageMember::ConnectionDef(cd))
            }
            ast::DefKind::Item => {
                self.stats.item_defs += 1;
                let mut it = ItemDef {
                    name: name.clone(),
                    is_abstract: def.prefix.is_abstract,
                    doc: None,
                    specializes: specs,
                    attributes: Vec::new(),
                    tbd: Vec::new(),
                };
                if let Some(body) = &def.body {
                    for m in body {
                        let mline = lines.line_col(m.span.start).line as usize;
                        match &m.kind {
                            ast::MemberKind::Doc(d) => append_doc(&mut it.doc, &d.body),
                            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Attribute => {
                                self.stats.attributes += 1;
                                it.attributes.push(lift_attribute_usage(u));
                            }
                            ast::MemberKind::Usage(u) if is_tbd_metadata(u) => {
                                it.tbd.extend(extract_tbd_mark(u));
                            }
                            other => {
                                self.record_unsupported(
                                    file,
                                    pkg_name,
                                    &name,
                                    member_kind_label(other),
                                    "unsupported item def member",
                                    mline,
                                );
                            }
                        }
                    }
                }
                Some(PackageMember::ItemDef(it))
            }
            ast::DefKind::Enum => Some(PackageMember::EnumDef(
                self.lift_enum_def(file, pkg_name, &name, lines, def),
            )),
            ast::DefKind::Attribute => Some(PackageMember::AttributeDef(
                self.lift_attribute_def(&name, specs, def),
            )),
            ast::DefKind::Action => {
                self.stats.action_defs += 1;
                let mut ad = ActionDef {
                    name: name.clone(),
                    is_abstract: def.prefix.is_abstract,
                    doc: None,
                    specializes: specs,
                    ..Default::default()
                };
                let is_param = |m: &ast::Member| matches!(&m.kind, ast::MemberKind::Usage(u) if u.prefix.direction.is_some());
                let is_other = |m: &ast::Member| {
                    is_param(m) || matches!(m.kind, ast::MemberKind::Dependency(_))
                };
                // Anything but a list of actions: keep the steps as they are written.
                let steps: Vec<ast::Member> = (def.body.iter().flatten())
                    .filter(|m| !is_other(m))
                    .cloned()
                    .collect();
                let written_out = !is_plain_action_def(&steps);
                if written_out {
                    let mut dropped = Dropped::new();
                    ad.body = lift_body(&steps, &mut ad.doc, &mut dropped);
                    self.log_dropped((file, pkg_name, &name), dropped, lines, 0);
                }
                if let Some(body) = &def.body {
                    for m in body {
                        if written_out && !is_other(m) {
                            continue;
                        }
                        let mline = lines.line_col(m.span.start).line as usize;
                        match &m.kind {
                            ast::MemberKind::Doc(d) => append_doc(&mut ad.doc, &d.body),
                            ast::MemberKind::Comment(c) => {
                                self.stats.comments += 1;
                                append_doc(&mut ad.doc, &c.body);
                            }
                            ast::MemberKind::InitialNode(qn) => {
                                if qn.to_display_string() == "start" {
                                    ad.has_initial_start = true;
                                }
                            }
                            ast::MemberKind::Dependency(dep) => {
                                if let (Some(c), Some(s)) =
                                    (dep.clients.first(), dep.suppliers.first())
                                {
                                    ad.refinements.push(RefinementDependency {
                                        client: c.to_display_string(),
                                        supplier: s.to_display_string(),
                                    });
                                }
                            }
                            ast::MemberKind::Usage(u) => {
                                if let Some(dir) = u.prefix.direction {
                                    let pname = u
                                        .declaration
                                        .id
                                        .name
                                        .as_ref()
                                        .map(|n| n.value.clone())
                                        .unwrap_or_default();
                                    let (ty, _) = first_typed_by(&u.declaration);
                                    ad.params.push(ActionParam {
                                        direction: lift_direction(dir),
                                        name: pname,
                                        type_name: ty.unwrap_or_default(),
                                    });
                                } else if u.kind == ast::UsageKind::Action {
                                    if m.leading_then {
                                        let sname = u
                                            .declaration
                                            .id
                                            .name
                                            .as_ref()
                                            .map(|n| n.value.clone())
                                            .unwrap_or_default();
                                        let (ty, _) = first_typed_by(&u.declaration);
                                        ad.steps.push(ActionStep {
                                            name: sname,
                                            type_name: ty,
                                            is_then: true,
                                        });
                                    } else {
                                        ad.subactions
                                            .push(lift_action_usage(u, &mut Dropped::new()));
                                    }
                                } else if u.kind == ast::UsageKind::Succession {
                                    if let ast::UsageDetail::Succession { target, .. } = &u.detail {
                                        if target_ref_to_string(&target.target) == "done" {
                                            ad.has_done = true;
                                        }
                                    }
                                } else {
                                    self.record_unsupported(
                                        file,
                                        pkg_name,
                                        &name,
                                        format!("usage:{:?}", u.kind),
                                        "unsupported action def member usage",
                                        mline,
                                    );
                                }
                            }
                            other => {
                                self.record_unsupported(
                                    file,
                                    pkg_name,
                                    &name,
                                    member_kind_label(other),
                                    "unsupported action def member",
                                    mline,
                                );
                            }
                        }
                    }
                }
                Some(PackageMember::ActionDef(ad))
            }
            ast::DefKind::State => {
                self.stats.state_defs += 1;
                let mut sd = StateDef {
                    name: name.clone(),
                    is_abstract: def.prefix.is_abstract,
                    is_parallel: def.is_parallel,
                    doc: None,
                    specializes: specs,
                    ..Default::default()
                };
                if let Some(body) = &def.body {
                    for m in body {
                        // `entry; then <state>;` names the initial sub-state.
                        if let ast::MemberKind::Usage(u) = &m.kind {
                            if u.kind == ast::UsageKind::Succession {
                                if let ast::UsageDetail::Succession { target, .. } = &u.detail {
                                    sd.initial_state = Some(target_ref_to_string(&target.target));
                                    continue;
                                }
                            }
                            // `ref part target : T;` is the subject the emitter writes.
                            let named_target =
                                u.declaration.id.name.as_ref().map(|n| n.value.as_str())
                                    == Some("target");
                            if u.kind == ast::UsageKind::Part && named_target {
                                if let (Some(ty), _) = first_typed_by(&u.declaration) {
                                    sd.subject_type = Some(ty);
                                    continue;
                                }
                            }
                        }
                        self.lift_state_member(
                            file,
                            pkg_name,
                            &name,
                            lines,
                            m,
                            &mut sd.doc,
                            &mut sd.entry_action,
                            &mut sd.do_action,
                            &mut sd.exit_action,
                            &mut sd.states,
                            &mut sd.transitions,
                            &mut sd.tbd,
                        );
                    }
                }
                Some(PackageMember::StateDef(sd))
            }
            ast::DefKind::Requirement => {
                self.stats.requirement_defs += 1;
                let mut rd = RequirementDef {
                    short_name: def.id.short_name.as_ref().map(|n| n.value.clone()),
                    name: name.clone(),
                    is_abstract: def.prefix.is_abstract,
                    doc: None,
                    rationale: None,
                    safety_goal: None,
                    specializes: specs,
                    subject: None,
                    attributes: Vec::new(),
                    require_constraints: Vec::new(),
                    assume_constraints: Vec::new(),
                    refinements: Vec::new(),
                    nested_requirements: Vec::new(),
                    tbd: Vec::new(),
                };
                if let Some(body) = &def.body {
                    for m in body {
                        let mline = lines.line_col(m.span.start).line as usize;
                        match &m.kind {
                            ast::MemberKind::Doc(d) => append_doc(&mut rd.doc, &d.body),
                            ast::MemberKind::Comment(c) => {
                                self.stats.comments += 1;
                                append_doc(&mut rd.doc, &c.body);
                            }
                            ast::MemberKind::Subject(u) => {
                                rd.subject = Some(lift_subject(u));
                            }
                            ast::MemberKind::Dependency(dep) => {
                                if let (Some(c), Some(s)) =
                                    (dep.clients.first(), dep.suppliers.first())
                                {
                                    rd.refinements.push(RefinementDependency {
                                        client: c.to_display_string(),
                                        supplier: s.to_display_string(),
                                    });
                                }
                            }
                            ast::MemberKind::RequirementConstraint { kind, usage } => {
                                if let Some(expr_str) = extract_constraint_expr(usage) {
                                    match kind {
                                        ast::RequirementConstraintKind::Requirement => {
                                            rd.require_constraints.push(expr_str);
                                        }
                                        ast::RequirementConstraintKind::Assumption => {
                                            rd.assume_constraints.push(expr_str);
                                        }
                                    }
                                }
                            }
                            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Attribute => {
                                self.stats.attributes += 1;
                                rd.attributes.push(lift_attribute_usage(u));
                            }
                            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Requirement => {
                                self.stats.requirement_usages += 1;
                                rd.nested_requirements
                                    .push(self.lift_requirement_usage(file, pkg_name, lines, u));
                            }
                            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Metadata => {
                                // Extract `@Rationale { text = "..."; }` or `@SafetyGoal { ... }`
                                if let Some(mark) = extract_tbd_mark(u) {
                                    rd.tbd.push(mark);
                                } else if let Some(txt) = extract_rationale_text(u) {
                                    rd.rationale = Some(txt);
                                } else if let Some(sg) = extract_safety_goal_meta(u) {
                                    rd.safety_goal = Some(sg);
                                } else {
                                    self.record_unsupported(
                                        file,
                                        pkg_name,
                                        &name,
                                        "metadata_usage",
                                        "unsupported requirement metadata annotation",
                                        mline,
                                    );
                                }
                            }
                            other => {
                                self.record_unsupported(
                                    file,
                                    pkg_name,
                                    &name,
                                    member_kind_label(other),
                                    "unsupported requirement def member",
                                    mline,
                                );
                            }
                        }
                    }
                }
                Some(PackageMember::RequirementDef(rd))
            }
            ast::DefKind::Verification => {
                let mut vd = VerificationDef {
                    name: name.clone(),
                    doc: None,
                    subject: None,
                    verifies: Vec::new(),
                };
                if let Some(body) = &def.body {
                    for m in body {
                        match &m.kind {
                            ast::MemberKind::Doc(d) => append_doc(&mut vd.doc, &d.body),
                            ast::MemberKind::Subject(u) => vd.subject = Some(lift_subject(u)),
                            ast::MemberKind::RequirementVerification(u) => {
                                self.stats.verify_links += 1;
                                vd.verifies.push(lift_verify(u));
                            }
                            ast::MemberKind::Objective(obj) => {
                                if let Some(obj_body) = &obj.body {
                                    for om in obj_body {
                                        if let ast::MemberKind::RequirementVerification(u) =
                                            &om.kind
                                        {
                                            self.stats.verify_links += 1;
                                            vd.verifies.push(lift_verify(u));
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Some(PackageMember::VerificationDef(vd))
            }
            ast::DefKind::Calc => {
                self.stats.calc_defs += 1;
                Some(PackageMember::CalcDef(self.lift_calc_body(
                    file,
                    pkg_name,
                    def.id.short_name.as_ref().map(|n| n.value.clone()),
                    &name,
                    lines,
                    def.body.as_deref(),
                )))
            }
            ast::DefKind::Flow => {
                let mut fd = FlowDef {
                    name: name.clone(),
                    is_abstract: def.prefix.is_abstract,
                    specializes: specs,
                    ..Default::default()
                };
                for m in def.body.iter().flatten() {
                    let mline = lines.line_col(m.span.start).line as usize;
                    match &m.kind {
                        ast::MemberKind::Doc(d) => append_doc(&mut fd.doc, &d.body),
                        ast::MemberKind::Usage(u)
                            if u.kind == ast::UsageKind::Attribute
                                || u.kind == ast::UsageKind::Default =>
                        {
                            self.stats.attributes += 1;
                            let mut au = lift_attribute_usage(u);
                            au.is_keywordless = u.kind == ast::UsageKind::Default;
                            fd.attributes.push(au);
                        }
                        other => self.record_unsupported(
                            file,
                            pkg_name,
                            &name,
                            member_kind_label(other),
                            "unsupported flow def member",
                            mline,
                        ),
                    }
                }
                Some(PackageMember::FlowDef(fd))
            }
            ast::DefKind::Metadata => {
                let mut md = MetadataDef {
                    name: name.clone(),
                    short_name: def.id.short_name.as_ref().map(|n| n.value.clone()),
                    specializes: specs,
                    ..Default::default()
                };
                for m in def.body.iter().flatten() {
                    let mline = lines.line_col(m.span.start).line as usize;
                    match &m.kind {
                        ast::MemberKind::Doc(d) => append_doc(&mut md.doc, &d.body),
                        ast::MemberKind::Usage(u)
                            if u.kind == ast::UsageKind::Attribute
                                || u.kind == ast::UsageKind::Default =>
                        {
                            let mut au = lift_attribute_usage(u);
                            au.is_keywordless = u.kind == ast::UsageKind::Default;
                            md.attributes.push(au);
                        }
                        ast::MemberKind::Usage(u)
                            if u.kind == ast::UsageKind::Ref
                                && all_redefines(&u.declaration)
                                    .iter()
                                    .any(|r| r == "baseType")
                                && u.value.is_some() =>
                        {
                            md.base_type = u
                                .value
                                .as_ref()
                                .map(|v| print_expr_source(&v.expr, Dialect::Sysml));
                        }
                        other => self.record_unsupported(
                            file,
                            pkg_name,
                            &name,
                            member_kind_label(other),
                            "unsupported metadata def member",
                            mline,
                        ),
                    }
                }
                Some(PackageMember::MetadataDef(md))
            }
            ast::DefKind::Analysis => {
                self.stats.analysis_defs += 1;
                Some(PackageMember::AnalysisDef(
                    self.lift_analysis_def(file, pkg_name, &name, specs, lines, def),
                ))
            }
            other_kind => {
                self.record_unsupported(
                    file,
                    pkg_name,
                    &name,
                    format!("def:{other_kind:?}"),
                    format!("{other_kind:?} def {name}"),
                    line,
                );
                None
            }
        }
    }

    fn lift_calc_body(
        &mut self,
        file: &str,
        pkg_name: &str,
        short_name: Option<String>,
        name: &str,
        lines: &LineIndex,
        body: Option<&[ast::Member]>,
    ) -> CalcDef {
        let mut cd = CalcDef {
            short_name,
            name: name.to_string(),
            ..Default::default()
        };
        if let Some(body) = body {
            for m in body {
                let mline = lines.line_col(m.span.start).line as usize;
                match &m.kind {
                    ast::MemberKind::Doc(d) => append_doc(&mut cd.doc, &d.body),
                    ast::MemberKind::Return(u) => {
                        cd.return_name = u
                            .declaration
                            .id
                            .name
                            .as_ref()
                            .map(|n| n.value.clone())
                            .unwrap_or_default();
                        let (ty, _) = first_typed_by(&u.declaration);
                        cd.return_type = ty.unwrap_or_default();
                        cd.return_subsets = all_subsets(&u.declaration).into_iter().next();
                        if let Some(fv) = &u.value {
                            cd.result_expr = print_expr_source(&fv.expr, Dialect::Sysml);
                        }
                    }
                    ast::MemberKind::Result(expr) => {
                        cd.result_expr = print_expr_source(expr, Dialect::Sysml);
                    }
                    ast::MemberKind::Usage(u) if rate_of(u).is_some() => cd.rate_of = rate_of(u),
                    ast::MemberKind::Usage(u) => {
                        if u.prefix.direction == Some(ast::FeatureDirection::In) {
                            let pname = u
                                .declaration
                                .id
                                .name
                                .as_ref()
                                .map(|n| n.value.clone())
                                .unwrap_or_default();
                            let (ty, _) = first_typed_by(&u.declaration);
                            cd.params.push(CalcParam {
                                name: pname,
                                type_name: ty.unwrap_or_default(),
                                subsets: all_subsets(&u.declaration).into_iter().next(),
                                multiplicity: lift_multiplicity(
                                    u.declaration.multiplicity.as_deref(),
                                ),
                            });
                        } else if let (Some(lname), Some(fv)) = (
                            u.declaration.id.name.as_ref().map(|n| n.value.clone()),
                            &u.value,
                        ) {
                            cd.locals.push(CalcLocal {
                                name: lname,
                                expr: print_expr_source(&fv.expr, Dialect::Sysml),
                            });
                        } else {
                            self.record_unsupported(
                                file,
                                pkg_name,
                                name,
                                format!("calc_usage:{:?}", u.kind),
                                "unsupported calc def member usage",
                                mline,
                            );
                        }
                    }
                    other => {
                        self.record_unsupported(
                            file,
                            pkg_name,
                            name,
                            member_kind_label(other),
                            "unsupported calc def member",
                            mline,
                        );
                    }
                }
            }
        }
        cd
    }

    #[allow(clippy::too_many_arguments)]
    fn lift_analysis_body(
        &mut self,
        file: &str,
        pkg_name: &str,
        owner: &str,
        lines: &LineIndex,
        body: &[ast::Member],
        doc: &mut Option<String>,
        subject: &mut Option<SubjectDecl>,
        params: &mut Vec<AnalysisParam>,
        assert_constraints: &mut Vec<String>,
    ) {
        for m in body {
            let mline = lines.line_col(m.span.start).line as usize;
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(doc, &d.body),
                ast::MemberKind::Subject(su) => *subject = Some(lift_subject(su)),
                ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::AssertConstraint => {
                    if let Some(expr) = extract_constraint_expr(u) {
                        assert_constraints.push(expr);
                    }
                }
                ast::MemberKind::Usage(u) => {
                    let pname = u
                        .declaration
                        .id
                        .name
                        .as_ref()
                        .map(|n| n.value.clone())
                        .unwrap_or_default();
                    let (ty, _) = first_typed_by(&u.declaration);
                    let (value, unit) = if let Some(fv) = &u.value {
                        match &fv.expr.kind {
                            ast::ExprKind::Bracket { target, arg } if is_unit(arg) => {
                                let val_str = print_expr_source(target, Dialect::Sysml);
                                let unit_raw = print_expr_source(arg, Dialect::Sysml);
                                let unit_clean = clean_lifted_unit(&unit_raw);
                                (Some(val_str), Some(unit_clean))
                            }
                            _ => (Some(print_expr_source(&fv.expr, Dialect::Sysml)), None),
                        }
                    } else {
                        (None, None)
                    };
                    params.push(AnalysisParam {
                        direction: u.prefix.direction.map(lift_direction),
                        name: pname,
                        type_name: ty,
                        subsets: all_subsets(&u.declaration),
                        multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
                        value,
                        unit,
                    });
                }
                other => {
                    self.record_unsupported(
                        file,
                        pkg_name,
                        owner,
                        member_kind_label(other),
                        "unsupported analysis member",
                        mline,
                    );
                }
            }
        }
    }

    fn lift_analysis_def(
        &mut self,
        file: &str,
        pkg_name: &str,
        name: &str,
        specs: Vec<String>,
        lines: &LineIndex,
        def: &ast::Definition,
    ) -> AnalysisDef {
        let mut ad = AnalysisDef {
            name: name.to_string(),
            specializes: specs,
            ..Default::default()
        };
        if let Some(body) = &def.body {
            self.lift_analysis_body(
                file,
                pkg_name,
                name,
                lines,
                body,
                &mut ad.doc,
                &mut ad.subject,
                &mut ad.params,
                &mut ad.assert_constraints,
            );
        }
        ad
    }

    fn lift_analysis_usage(
        &mut self,
        file: &str,
        pkg_name: &str,
        name: &str,
        lines: &LineIndex,
        u: &ast::Usage,
    ) -> AnalysisUsage {
        let (ty, _) = first_typed_by(&u.declaration);
        let mut au = AnalysisUsage {
            name: name.to_string(),
            type_name: ty,
            ..Default::default()
        };
        if let Some(body) = &u.body {
            self.lift_analysis_body(
                file,
                pkg_name,
                name,
                lines,
                body,
                &mut au.doc,
                &mut au.subject,
                &mut au.params,
                &mut au.assert_constraints,
            );
        }
        au
    }

    fn lift_top_usage(
        &mut self,
        file: &str,
        pkg_name: &str,
        lines: &LineIndex,
        u: &ast::Usage,
        line: usize,
    ) -> Option<PackageMember> {
        let name = u
            .declaration
            .id
            .name
            .as_ref()
            .map(|n| n.value.clone())
            .unwrap_or_else(|| "anonymous".to_string());
        match u.kind {
            ast::UsageKind::Requirement => {
                self.stats.requirement_usages += 1;
                Some(PackageMember::RequirementUsage(
                    self.lift_requirement_usage(file, pkg_name, lines, u),
                ))
            }
            ast::UsageKind::Part => {
                self.stats.part_usages += 1;
                Some(PackageMember::PartUsage(
                    self.lift_part_usage(file, pkg_name, &name, lines, u),
                ))
            }
            ast::UsageKind::Analysis => {
                self.stats.analysis_usages += 1;
                Some(PackageMember::AnalysisUsage(
                    self.lift_analysis_usage(file, pkg_name, &name, lines, u),
                ))
            }
            ast::UsageKind::Attribute => {
                self.stats.attributes += 1;
                Some(PackageMember::AttributeUsage(lift_attribute_usage(u)))
            }
            ast::UsageKind::Calc => {
                self.stats.calc_defs += 1;
                Some(PackageMember::CalcUsage(
                    self.lift_calc_body(
                        file,
                        pkg_name,
                        u.declaration
                            .id
                            .short_name
                            .as_ref()
                            .map(|n| n.value.clone()),
                        &name,
                        lines,
                        u.body.as_deref(),
                    ),
                ))
            }
            ast::UsageKind::View => {
                self.stats.views += 1;
                let (ty, _) = first_typed_by(&u.declaration);
                let mut doc = None;
                if let Some(body) = &u.body {
                    for m in body {
                        if let ast::MemberKind::Doc(d) = &m.kind {
                            append_doc(&mut doc, &d.body);
                        }
                    }
                }
                Some(PackageMember::ViewUsage(ViewUsage {
                    name,
                    type_name: ty,
                    doc,
                }))
            }
            ast::UsageKind::Satisfy => {
                self.stats.satisfy_links += 1;
                Some(PackageMember::Satisfy(lift_satisfy(u)))
            }
            ast::UsageKind::Flow => {
                self.log_unconsumed(file, pkg_name, &name, "flow", u, lines);
                Some(PackageMember::FlowUsage(lift_flow_usage(u)))
            }
            ast::UsageKind::Allocation => lift_allocation(u).map(PackageMember::Allocation),
            other => {
                self.record_unsupported(
                    file,
                    pkg_name,
                    &name,
                    format!("top_usage:{other:?}"),
                    format!("{other:?} {name}"),
                    line,
                );
                None
            }
        }
    }

    fn lift_enum_def(
        &mut self,
        file: &str,
        pkg_name: &str,
        name: &str,
        lines: &LineIndex,
        def: &ast::Definition,
    ) -> EnumDef {
        self.stats.enum_defs += 1;
        let mut ed = EnumDef {
            name: name.to_string(),
            doc: None,
            variants: Vec::new(),
        };
        if let Some(body) = &def.body {
            for m in body {
                let mline = lines.line_col(m.span.start).line as usize;
                match &m.kind {
                    ast::MemberKind::Doc(d) => append_doc(&mut ed.doc, &d.body),
                    ast::MemberKind::Comment(c) => {
                        self.stats.comments += 1;
                        append_doc(&mut ed.doc, &c.body);
                    }
                    ast::MemberKind::Usage(u)
                        if u.kind == ast::UsageKind::Enum || u.kind == ast::UsageKind::Default =>
                    {
                        if let Some(vn) = &u.declaration.id.name {
                            ed.variants.push(vn.value.clone());
                        }
                    }
                    other => {
                        self.record_unsupported(
                            file,
                            pkg_name,
                            name,
                            member_kind_label(other),
                            "unsupported enum def member",
                            mline,
                        );
                    }
                }
            }
        }
        ed
    }

    fn lift_attribute_def(
        &mut self,
        name: &str,
        specs: Vec<String>,
        def: &ast::Definition,
    ) -> AttributeDef {
        let mut ad = AttributeDef {
            name: name.to_string(),
            is_abstract: def.prefix.is_abstract,
            doc: None,
            specializes: specs,
            attributes: Vec::new(),
        };
        if let Some(body) = &def.body {
            for m in body {
                match &m.kind {
                    ast::MemberKind::Doc(d) => append_doc(&mut ad.doc, &d.body),
                    ast::MemberKind::Comment(c) => {
                        self.stats.comments += 1;
                        append_doc(&mut ad.doc, &c.body);
                    }
                    ast::MemberKind::Usage(u)
                        if u.kind == ast::UsageKind::Attribute
                            || u.kind == ast::UsageKind::Default =>
                    {
                        self.stats.attributes += 1;
                        let mut au = lift_attribute_usage(u);
                        au.is_private = matches!(m.visibility, Some(ast::Visibility::Private));
                        au.is_keywordless = u.kind == ast::UsageKind::Default;
                        ad.attributes.push(au);
                    }
                    _ => {}
                }
            }
        }
        ad
    }

    #[allow(clippy::too_many_arguments)]
    fn lift_part_def_member(
        &mut self,
        file: &str,
        pkg_name: &str,
        part_name: &str,
        lines: &LineIndex,
        m: &ast::Member,
        pd: &mut PartDef,
        last_kind: LastMemberKind,
    ) -> LastMemberKind {
        let line = lines.line_col(m.span.start).line as usize;
        match &m.kind {
            ast::MemberKind::Doc(d) => {
                append_doc(&mut pd.doc, &d.body);
                LastMemberKind::Other
            }
            ast::MemberKind::Usage(u) => match u.kind {
                ast::UsageKind::Attribute => {
                    self.stats.attributes += 1;
                    pd.attributes.push(lift_attribute_usage(u));
                    LastMemberKind::Other
                }
                ast::UsageKind::Part if u.prefix.is_variant => {
                    // `variant part u1 : OneU;` inside a `variation part def`.
                    let pu = self.lift_part_usage(file, pkg_name, part_name, lines, u);
                    pd.variants.push(VariantPart {
                        name: pu.name.unwrap_or_default(),
                        type_name: pu.type_names.into_iter().next().unwrap_or_default(),
                        doc: pu.doc,
                    });
                    LastMemberKind::Other
                }
                ast::UsageKind::Part => {
                    self.stats.part_usages += 1;
                    pd.parts
                        .push(self.lift_part_usage(file, pkg_name, part_name, lines, u));
                    LastMemberKind::Part
                }
                ast::UsageKind::Port => {
                    self.stats.port_usages += 1;
                    pd.ports.push(lift_port_usage(u));
                    LastMemberKind::Other
                }
                ast::UsageKind::Item => {
                    if let Some(di) = lift_directed_item(u) {
                        pd.items.push(di);
                        LastMemberKind::Item
                    } else {
                        LastMemberKind::Other
                    }
                }
                ast::UsageKind::Perform => {
                    self.stats.perform_actions += 1;
                    pd.performs
                        .push(self.lift_perform((file, pkg_name, &pd.name), lines, m, u));
                    LastMemberKind::Other
                }
                ast::UsageKind::Interface | ast::UsageKind::Connection => {
                    self.stats.connections += 1;
                    pd.connections.push(lift_connection_usage(u));
                    LastMemberKind::Connection
                }
                ast::UsageKind::Allocation => {
                    // `allocation <name> allocate <from> to <to>;` (`#[sysml::allocate]`).
                    if let Some(a) = lift_allocation(u) {
                        pd.allocations.push(a);
                    }
                    LastMemberKind::Other
                }
                ast::UsageKind::Exhibit => {
                    pd.exhibit_states
                        .push(self.lift_state_usage(file, pkg_name, part_name, lines, u, true));
                    LastMemberKind::Other
                }
                ast::UsageKind::Requirement => {
                    self.stats.requirement_usages += 1;
                    pd.requirements
                        .push(self.lift_requirement_usage(file, pkg_name, lines, u));
                    LastMemberKind::Requirement
                }
                ast::UsageKind::Satisfy => {
                    self.stats.satisfy_links += 1;
                    pd.satisfies.push(lift_satisfy(u));
                    LastMemberKind::Other
                }
                ast::UsageKind::Metadata => {
                    if let Some(mark) = extract_tbd_mark(u) {
                        pd.tbd.push(mark);
                    } else if let Some(pl) = extract_pl_mark(u) {
                        pd.pl = Some(pl);
                    } else if let Some(fmea) = extract_fmea_meta(u) {
                        pd.fmea.push(fmea);
                    } else if let Some(decomp) = extract_asil_decomp_meta(u) {
                        pd.asil_decompositions.push(decomp);
                    } else {
                        self.record_unsupported(
                            file,
                            pkg_name,
                            part_name,
                            "part_member:Metadata",
                            "unsupported part metadata annotation",
                            line,
                        );
                    }
                    LastMemberKind::Other
                }
                ast::UsageKind::Default => {
                    let subsets = all_subsets(&u.declaration);
                    let is_trailing_subset = u.declaration.id.name.is_none()
                        && u.value.is_none()
                        && first_typed_by(&u.declaration).0.is_none()
                        && all_redefines(&u.declaration).is_empty()
                        && !subsets.is_empty();
                    if is_trailing_subset {
                        match last_kind {
                            LastMemberKind::Part => {
                                if let Some(last) = pd.parts.last_mut() {
                                    last.subsets.extend(subsets);
                                    return LastMemberKind::Other;
                                }
                            }
                            LastMemberKind::Requirement => {
                                if let Some(last) = pd.requirements.last_mut() {
                                    last.subsets.extend(subsets);
                                    return LastMemberKind::Other;
                                }
                            }
                            LastMemberKind::Item => {
                                if let Some(last) = pd.items.last_mut() {
                                    last.subsets.extend(subsets);
                                    return LastMemberKind::Other;
                                }
                            }
                            LastMemberKind::Connection => {
                                if let Some(last) = pd.connections.last_mut() {
                                    last.subsets.extend(subsets);
                                    return LastMemberKind::Other;
                                }
                            }
                            LastMemberKind::Other => {}
                        }
                    }
                    self.stats.attributes += 1;
                    let mut attr = lift_attribute_usage(u);
                    attr.is_keywordless = true;
                    pd.attributes.push(attr);
                    LastMemberKind::Other
                }
                ast::UsageKind::Enum => {
                    self.stats.attributes += 1;
                    pd.attributes.push(lift_attribute_usage(u));
                    LastMemberKind::Other
                }
                ast::UsageKind::Flow => {
                    self.log_unconsumed(file, pkg_name, part_name, "flow", u, lines);
                    pd.flows.push(lift_flow_usage(u));
                    LastMemberKind::Other
                }
                ast::UsageKind::Ref => {
                    self.stats.part_usages += 1;
                    pd.parts.push(lift_ref_usage(u));
                    LastMemberKind::Part
                }
                ast::UsageKind::Binding => {
                    if let Some(b) = lift_binding_usage(u) {
                        pd.bindings.push(b);
                    }
                    LastMemberKind::Other
                }
                other => {
                    self.record_unsupported(
                        file,
                        pkg_name,
                        part_name,
                        format!("part_member:{other:?}"),
                        u.declaration
                            .id
                            .name
                            .as_ref()
                            .map(|n| n.value.clone())
                            .unwrap_or_else(|| format!("{other:?}")),
                        line,
                    );
                    LastMemberKind::Other
                }
            },
            ast::MemberKind::Definition(def) => {
                let dname = def
                    .id
                    .name
                    .as_ref()
                    .map(|n| n.value.clone())
                    .unwrap_or_default();
                let specs: Vec<String> = def.specializes.iter().map(target_ref_to_string).collect();
                match def.kind {
                    ast::DefKind::Attribute => {
                        pd.attribute_defs
                            .push(self.lift_attribute_def(&dname, specs, def));
                    }
                    ast::DefKind::Enum => {
                        pd.enum_defs
                            .push(self.lift_enum_def(file, pkg_name, &dname, lines, def));
                    }
                    other => {
                        self.record_unsupported(
                            file,
                            pkg_name,
                            part_name,
                            format!("def:{other:?}"),
                            "unsupported part def member",
                            line,
                        );
                    }
                }
                LastMemberKind::Other
            }
            ast::MemberKind::RequirementVerification(u) => {
                self.stats.verify_links += 1;
                pd.verifies.push(lift_verify(u));
                LastMemberKind::Other
            }
            ast::MemberKind::Dependency(dep) => {
                if let (Some(c), Some(s)) = (dep.clients.first(), dep.suppliers.first()) {
                    self.stats.refinements += 1;
                    pd.refinements.push(RefinementDependency {
                        client: c.to_display_string(),
                        supplier: s.to_display_string(),
                    });
                }
                LastMemberKind::Other
            }
            ast::MemberKind::Comment(c) => {
                self.stats.comments += 1;
                pd.comments.push(Comment {
                    name: c.id.name.as_ref().map(|n| n.value.clone()),
                    body: c.body.trim().to_string(),
                });
                LastMemberKind::Other
            }
            other => {
                self.record_unsupported(
                    file,
                    pkg_name,
                    part_name,
                    member_kind_label(other),
                    "unsupported part def member",
                    line,
                );
                LastMemberKind::Other
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lift_portion_usage(
        &mut self,
        file: &str,
        pkg_name: &str,
        parent: &str,
        lines: &LineIndex,
        is_then: bool,
        kind: PortionKind,
        u: &ast::Usage,
    ) -> PortionUsage {
        self.stats.portions += 1;
        let name = u
            .declaration
            .id
            .name
            .as_ref()
            .map(|n| n.value.clone())
            .unwrap_or_default();
        let label = format!("{parent}.{name}");
        let mut po = PortionUsage {
            kind,
            is_then,
            name,
            type_names: all_typed_by(&u.declaration),
            subsets: all_subsets(&u.declaration),
            doc: None,
            assert_constraints: Vec::new(),
            attributes: Vec::new(),
            parts: Vec::new(),
            performs: Vec::new(),
            portions: Vec::new(),
        };
        if let Some(body) = &u.body {
            for m in body {
                let line = lines.line_col(m.span.start).line as usize;
                match &m.kind {
                    ast::MemberKind::Doc(d) => append_doc(&mut po.doc, &d.body),
                    ast::MemberKind::Usage(sub) => {
                        if let Some(p) = sub.prefix.portion {
                            let child_kind = match p {
                                ast::PortionKind::Timeslice => PortionKind::Timeslice,
                                ast::PortionKind::Snapshot => PortionKind::Snapshot,
                            };
                            po.portions.push(self.lift_portion_usage(
                                file,
                                pkg_name,
                                &label,
                                lines,
                                m.leading_then,
                                child_kind,
                                sub,
                            ));
                            continue;
                        }
                        match sub.kind {
                            ast::UsageKind::Attribute => {
                                self.stats.attributes += 1;
                                po.attributes.push(lift_attribute_usage(sub));
                            }
                            ast::UsageKind::Part => {
                                self.stats.part_usages += 1;
                                po.parts
                                    .push(self.lift_part_usage(file, pkg_name, &label, lines, sub));
                            }
                            ast::UsageKind::Perform => {
                                self.stats.perform_actions += 1;
                                po.performs.push(self.lift_perform(
                                    (file, pkg_name, &label),
                                    lines,
                                    m,
                                    sub,
                                ));
                            }
                            ast::UsageKind::AssertConstraint => {
                                if let Some(expr) = extract_constraint_expr(sub) {
                                    po.assert_constraints.push(expr);
                                }
                            }
                            ast::UsageKind::Default => {
                                self.stats.attributes += 1;
                                let mut attr = lift_attribute_usage(sub);
                                attr.is_keywordless = true;
                                po.attributes.push(attr);
                            }
                            other => {
                                self.record_unsupported(
                                    file,
                                    pkg_name,
                                    &label,
                                    format!("portion_member:{other:?}"),
                                    "unsupported portion member usage",
                                    line,
                                );
                            }
                        }
                    }
                    other => {
                        self.record_unsupported(
                            file,
                            pkg_name,
                            &label,
                            member_kind_label(other),
                            "unsupported portion member",
                            line,
                        );
                    }
                }
            }
        }
        po
    }

    fn lift_part_usage(
        &mut self,
        file: &str,
        pkg_name: &str,
        parent: &str,
        lines: &LineIndex,
        u: &ast::Usage,
    ) -> PartUsage {
        let name = u.declaration.id.name.as_ref().map(|n| n.value.clone());
        let label = name.clone().unwrap_or_else(|| parent.to_string());
        let mut pu = PartUsage {
            name,
            is_individual: u.prefix.is_individual,
            is_ref: u.prefix.is_ref,
            type_names: all_typed_by(&u.declaration),
            subsets: all_subsets(&u.declaration),
            redefines: all_redefines(&u.declaration),
            multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
            is_ordered: u.declaration.is_ordered,
            default_value: u
                .value
                .as_ref()
                .map(|v| print_expr_source(&v.expr, Dialect::Sysml)),
            value_is_bound: u
                .value
                .as_ref()
                .is_some_and(|v| matches!(v.kind, ast::ValueKind::Bound)),
            allocations: Vec::new(),
            satisfies: Vec::new(),
            is_bare_ref: false,
            doc: None,
            attributes: Vec::new(),
            nested_parts: Vec::new(),
            ports: Vec::new(),
            items: Vec::new(),
            performs: Vec::new(),
            connections: Vec::new(),
            requirements: Vec::new(),
            portions: Vec::new(),
            tbd: Vec::new(),
            flows: Vec::new(),
            bindings: Vec::new(),
            comments: Vec::new(),
        };

        if let Some(body) = &u.body {
            let mut last_kind = LastMemberKind::Other;
            for m in body {
                let line = lines.line_col(m.span.start).line as usize;
                match &m.kind {
                    ast::MemberKind::Doc(d) => {
                        append_doc(&mut pu.doc, &d.body);
                        last_kind = LastMemberKind::Other;
                    }
                    ast::MemberKind::Usage(sub) => {
                        if let Some(p) = sub.prefix.portion {
                            let kind = match p {
                                ast::PortionKind::Timeslice => PortionKind::Timeslice,
                                ast::PortionKind::Snapshot => PortionKind::Snapshot,
                            };
                            pu.portions.push(self.lift_portion_usage(
                                file,
                                pkg_name,
                                &label,
                                lines,
                                m.leading_then,
                                kind,
                                sub,
                            ));
                            last_kind = LastMemberKind::Other;
                            continue;
                        }
                        if is_tbd_metadata(sub) {
                            pu.tbd.extend(extract_tbd_mark(sub));
                            last_kind = LastMemberKind::Other;
                            continue;
                        }
                        match sub.kind {
                            ast::UsageKind::Attribute => {
                                self.stats.attributes += 1;
                                pu.attributes.push(lift_attribute_usage(sub));
                                last_kind = LastMemberKind::Other;
                            }
                            ast::UsageKind::Part => {
                                self.stats.part_usages += 1;
                                pu.nested_parts
                                    .push(self.lift_part_usage(file, pkg_name, &label, lines, sub));
                                last_kind = LastMemberKind::Part;
                            }
                            ast::UsageKind::Port => {
                                self.stats.port_usages += 1;
                                pu.ports.push(lift_port_usage(sub));
                                last_kind = LastMemberKind::Other;
                            }
                            ast::UsageKind::Item => {
                                if let Some(di) = lift_directed_item(sub) {
                                    pu.items.push(di);
                                    last_kind = LastMemberKind::Item;
                                } else {
                                    last_kind = LastMemberKind::Other;
                                }
                            }
                            ast::UsageKind::Perform => {
                                self.stats.perform_actions += 1;
                                pu.performs.push(self.lift_perform(
                                    (file, pkg_name, &label),
                                    lines,
                                    m,
                                    sub,
                                ));
                                last_kind = LastMemberKind::Other;
                            }
                            ast::UsageKind::Interface | ast::UsageKind::Connection => {
                                self.stats.connections += 1;
                                pu.connections.push(lift_connection_usage(sub));
                                last_kind = LastMemberKind::Connection;
                            }
                            ast::UsageKind::Requirement => {
                                self.stats.requirement_usages += 1;
                                pu.requirements
                                    .push(self.lift_requirement_usage(file, pkg_name, lines, sub));
                                last_kind = LastMemberKind::Requirement;
                            }
                            ast::UsageKind::Default => {
                                let subsets = all_subsets(&sub.declaration);
                                let is_trailing_subset = sub.declaration.id.name.is_none()
                                    && sub.value.is_none()
                                    && first_typed_by(&sub.declaration).0.is_none()
                                    && all_redefines(&sub.declaration).is_empty()
                                    && !subsets.is_empty();
                                let mut attached = false;
                                if is_trailing_subset {
                                    match last_kind {
                                        LastMemberKind::Part => {
                                            if let Some(last) = pu.nested_parts.last_mut() {
                                                last.subsets.extend(subsets.clone());
                                                attached = true;
                                            }
                                        }
                                        LastMemberKind::Item => {
                                            if let Some(last) = pu.items.last_mut() {
                                                last.subsets.extend(subsets.clone());
                                                attached = true;
                                            }
                                        }
                                        LastMemberKind::Requirement => {
                                            if let Some(last) = pu.requirements.last_mut() {
                                                last.subsets.extend(subsets.clone());
                                                attached = true;
                                            }
                                        }
                                        LastMemberKind::Connection => {
                                            if let Some(last) = pu.connections.last_mut() {
                                                last.subsets.extend(subsets.clone());
                                                attached = true;
                                            }
                                        }
                                        LastMemberKind::Other => {}
                                    }
                                }
                                if !attached {
                                    self.stats.attributes += 1;
                                    let mut attr = lift_attribute_usage(sub);
                                    attr.is_keywordless = true;
                                    pu.attributes.push(attr);
                                }
                                last_kind = LastMemberKind::Other;
                            }
                            ast::UsageKind::Enum => {
                                self.stats.attributes += 1;
                                pu.attributes.push(lift_attribute_usage(sub));
                                last_kind = LastMemberKind::Other;
                            }
                            ast::UsageKind::Flow => {
                                self.log_unconsumed(file, pkg_name, &label, "flow", sub, lines);
                                pu.flows.push(lift_flow_usage(sub));
                                last_kind = LastMemberKind::Other;
                            }
                            ast::UsageKind::Allocation => {
                                if let Some(a) = lift_allocation(sub) {
                                    pu.allocations.push(a);
                                } else {
                                    self.record_unsupported(
                                        file,
                                        pkg_name,
                                        &label,
                                        "part_usage_member:Allocation",
                                        "allocation without `allocate X to Y`",
                                        line,
                                    );
                                }
                                last_kind = LastMemberKind::Other;
                            }
                            ast::UsageKind::Satisfy => {
                                self.stats.satisfy_links += 1;
                                pu.satisfies.push(lift_satisfy(sub));
                                last_kind = LastMemberKind::Other;
                            }
                            ast::UsageKind::Ref => {
                                self.stats.part_usages += 1;
                                pu.nested_parts.push(lift_ref_usage(sub));
                                last_kind = LastMemberKind::Part;
                            }
                            ast::UsageKind::Binding => {
                                if let Some(b) = lift_binding_usage(sub) {
                                    pu.bindings.push(b);
                                }
                                last_kind = LastMemberKind::Other;
                            }
                            other => {
                                self.record_unsupported(
                                    file,
                                    pkg_name,
                                    &label,
                                    format!("part_usage_member:{other:?}"),
                                    sub.declaration
                                        .id
                                        .name
                                        .as_ref()
                                        .map(|n| n.value.clone())
                                        .unwrap_or_else(|| format!("{other:?}")),
                                    line,
                                );
                                last_kind = LastMemberKind::Other;
                            }
                        }
                    }
                    ast::MemberKind::Comment(c) => {
                        self.stats.comments += 1;
                        pu.comments.push(Comment {
                            name: c.id.name.as_ref().map(|n| n.value.clone()),
                            body: c.body.trim().to_string(),
                        });
                        last_kind = LastMemberKind::Other;
                    }
                    other => {
                        self.record_unsupported(
                            file,
                            pkg_name,
                            &label,
                            member_kind_label(other),
                            "unsupported part usage member",
                            line,
                        );
                        last_kind = LastMemberKind::Other;
                    }
                }
            }
        }
        pu
    }

    #[allow(clippy::too_many_arguments)]
    fn lift_state_member(
        &mut self,
        file: &str,
        pkg_name: &str,
        state_name: &str,
        lines: &LineIndex,
        m: &ast::Member,
        doc: &mut Option<String>,
        entry_action: &mut Option<ActionUsage>,
        do_action: &mut Option<ActionUsage>,
        exit_action: &mut Option<ActionUsage>,
        states: &mut Vec<StateUsage>,
        transitions: &mut Vec<Transition>,
        tbd: &mut Vec<TbdMark>,
    ) {
        let line = lines.line_col(m.span.start).line as usize;
        match &m.kind {
            ast::MemberKind::Doc(d) => append_doc(doc, &d.body),
            ast::MemberKind::Comment(c) => {
                self.stats.comments += 1;
                append_doc(doc, &c.body);
            }
            ast::MemberKind::StateSubaction { kind, action } => {
                if let Some(act) = action {
                    let mut dropped = Dropped::new();
                    let au = lift_action_usage(act, &mut dropped);
                    let at = m.span.start as usize;
                    self.log_dropped((file, pkg_name, state_name), dropped, lines, at);
                    match kind {
                        ast::StateSubactionKind::Entry => *entry_action = Some(au),
                        ast::StateSubactionKind::Do => *do_action = Some(au),
                        ast::StateSubactionKind::Exit => *exit_action = Some(au),
                    }
                }
            }
            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::State => {
                states.push(self.lift_state_usage(file, pkg_name, state_name, lines, u, false));
            }
            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Transition => {
                let mut dropped = Dropped::new();
                match lift_transition(u, &mut dropped) {
                    Some(tr) => {
                        self.stats.transitions += 1;
                        transitions.push(tr);
                    }
                    None => dropped.push(("transition without a source or target".into(), 0)),
                }
                let at = m.span.start as usize;
                self.log_dropped((file, pkg_name, state_name), dropped, lines, at);
            }
            ast::MemberKind::Usage(u) if is_tbd_metadata(u) => {
                tbd.extend(extract_tbd_mark(u));
            }
            other => {
                self.record_unsupported(
                    file,
                    pkg_name,
                    state_name,
                    member_kind_label(other),
                    "unsupported state member",
                    line,
                );
            }
        }
    }

    fn lift_state_usage(
        &mut self,
        file: &str,
        pkg_name: &str,
        parent: &str,
        lines: &LineIndex,
        u: &ast::Usage,
        is_exhibit: bool,
    ) -> StateUsage {
        let name = u
            .declaration
            .id
            .name
            .as_ref()
            .map(|n| n.value.clone())
            .unwrap_or_else(|| "state".to_string());
        let (ty, _) = first_typed_by(&u.declaration);
        let mut su = StateUsage {
            name: name.clone(),
            type_name: ty,
            is_exhibit,
            is_parallel: u.is_parallel,
            ..Default::default()
        };
        if let Some(body) = &u.body {
            let ctx = format!("{parent}.{name}");
            for m in body {
                if let ast::MemberKind::Usage(ast::Usage {
                    detail: ast::UsageDetail::Succession { target, .. },
                    ..
                }) = &m.kind
                {
                    su.initial_state = Some(target_ref_to_string(&target.target));
                    continue;
                }
                self.lift_state_member(
                    file,
                    pkg_name,
                    &ctx,
                    lines,
                    m,
                    &mut su.doc,
                    &mut su.entry_action,
                    &mut su.do_action,
                    &mut su.exit_action,
                    &mut su.states,
                    &mut su.transitions,
                    &mut su.tbd,
                );
            }
        }
        su
    }

    fn lift_requirement_usage(
        &mut self,
        file: &str,
        pkg_name: &str,
        lines: &LineIndex,
        u: &ast::Usage,
    ) -> RequirementUsage {
        let name = u
            .declaration
            .id
            .name
            .as_ref()
            .map(|n| n.value.clone())
            .unwrap_or_else(|| "requirement".to_string());
        let (ty, _) = first_typed_by(&u.declaration);
        let mut ru = RequirementUsage {
            short_name: u
                .declaration
                .id
                .short_name
                .as_ref()
                .map(|n| n.value.clone()),
            name: name.clone(),
            type_name: ty,
            multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
            subsets: all_subsets(&u.declaration),
            doc: None,
            subject: None,
            nested_requirements: Vec::new(),
            satisfies: Vec::new(),
            verifies: Vec::new(),
            attributes: Vec::new(),
        };
        if let Some(body) = &u.body {
            for m in body {
                let line = lines.line_col(m.span.start).line as usize;
                match &m.kind {
                    ast::MemberKind::Doc(d) => append_doc(&mut ru.doc, &d.body),
                    ast::MemberKind::Subject(su) => ru.subject = Some(lift_subject(su)),
                    ast::MemberKind::RequirementVerification(vu) => {
                        self.stats.verify_links += 1;
                        ru.verifies.push(lift_verify(vu));
                    }
                    ast::MemberKind::Usage(sub) if sub.kind == ast::UsageKind::Requirement => {
                        self.stats.requirement_usages += 1;
                        ru.nested_requirements
                            .push(self.lift_requirement_usage(file, pkg_name, lines, sub));
                    }
                    ast::MemberKind::Usage(sub) if sub.kind == ast::UsageKind::Satisfy => {
                        self.stats.satisfy_links += 1;
                        ru.satisfies.push(lift_satisfy(sub));
                    }
                    ast::MemberKind::Usage(sub)
                        if sub.kind == ast::UsageKind::Attribute
                            || sub.kind == ast::UsageKind::Default =>
                    {
                        self.stats.attributes += 1;
                        let mut au = lift_attribute_usage(sub);
                        au.is_keywordless = sub.kind == ast::UsageKind::Default;
                        ru.attributes.push(au);
                    }
                    other => {
                        self.record_unsupported(
                            file,
                            pkg_name,
                            &name,
                            member_kind_label(other),
                            "unsupported requirement usage member",
                            line,
                        );
                    }
                }
            }
        }
        ru
    }
}

pub(crate) fn append_doc(slot: &mut Option<String>, raw: &str) {
    let cleaned = raw
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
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
        ast::TargetRef::Name(qn) => qn.to_display_string(),
        ast::TargetRef::Chain(parts) => parts
            .iter()
            .map(|p| p.to_display_string())
            .collect::<Vec<_>>()
            .join("."),
    }
}

pub(crate) fn first_typed_by(decl: &ast::FeatureDeclaration) -> (Option<String>, bool) {
    for spec in &decl.specializations {
        if let ast::FeatureSpecialization::TypedBy(tys) = spec {
            if let Some(first) = tys.first() {
                return (
                    Some(target_ref_to_string(&first.target)),
                    first.is_conjugated,
                );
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
                out.push(target_ref_to_string(&t.target));
            }
        }
    }
    out
}

fn all_subsets(decl: &ast::FeatureDeclaration) -> Vec<String> {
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
    let mut doc = None;
    let mut nested_attributes = Vec::new();
    if let Some(body) = &u.body {
        for m in body {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut doc, &d.body),
                ast::MemberKind::Usage(sub)
                    if sub.kind == ast::UsageKind::Attribute
                        || sub.kind == ast::UsageKind::Default =>
                {
                    let mut au = lift_attribute_usage(sub);
                    au.is_private = matches!(m.visibility, Some(ast::Visibility::Private));
                    au.is_keywordless = sub.kind == ast::UsageKind::Default;
                    nested_attributes.push(au);
                }
                _ => {}
            }
        }
    }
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
        match &fv.expr.kind {
            ast::ExprKind::Bracket { target, arg } if is_unit(arg) => {
                let val_str = strip_one_group(print_expr_source(target, Dialect::Sysml));
                let unit_raw = print_expr_source(arg, Dialect::Sysml);
                let unit_clean = clean_lifted_unit(&unit_raw);
                (vk, Some(val_str), Some(unit_clean))
            }
            _ => (vk, Some(print_expr_source(&fv.expr, Dialect::Sysml)), None),
        }
    } else {
        (ValueKind::Bound, None, None)
    };

    AttributeUsage {
        short_name: u
            .declaration
            .id
            .short_name
            .as_ref()
            .map(|n| n.value.clone()),
        name: u.declaration.id.name.as_ref().map(|n| n.value.clone()),
        is_private: false,
        is_nonunique: u.declaration.is_nonunique,
        type_name: ty,
        subsets: all_subsets(&u.declaration),
        redefines: all_redefines(&u.declaration),
        multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
        value_kind,
        value,
        unit: unit.or_else(|| body_unit_meta(u)),
        doc,
        is_keywordless: false,
        nested_attributes,
        is_evidence,
        tbd: body_tbd_marks(u),
        budget_role: body_budget_role(u),
        budget_aggregate: body_budget_aggregate(u),
    }
}

/// Lift the `symbol` of `@SysmlStdUnits::Unit { symbol = "kg"; }`: the unit of an attribute
/// written without a value.
fn body_unit_meta(u: &ast::Usage) -> Option<String> {
    let body = u.body.as_ref()?;
    body.iter().find_map(|m| match &m.kind {
        ast::MemberKind::Usage(sub) if sub.kind == ast::UsageKind::Metadata => {
            let (ty, _) = first_typed_by(&sub.declaration);
            let simple = ty.as_deref().and_then(|t| t.rsplit("::").next())?;
            if simple != sysml_ir::UNIT_DEF {
                return None;
            }
            extract_metadata_fields(sub).get("symbol").cloned()
        }
        _ => None,
    })
}

/// Lift `@SysmlStdBudget::BudgetRole { role = "..."; }` from an attribute body (C1.1).
fn body_budget_role(u: &ast::Usage) -> Option<sysml_ir::BudgetRole> {
    body_budget_meta(u, sysml_ir::BUDGET_ROLE_DEF)
}

/// `aggregate = true;` in an attribute's `@SysmlStdBudget::BudgetRole` metadata (D7).
fn body_budget_aggregate(u: &ast::Usage) -> bool {
    u.body.iter().flatten().any(|m| match &m.kind {
        ast::MemberKind::Usage(sub) if sub.kind == ast::UsageKind::Metadata => {
            let (ty, _) = first_typed_by(&sub.declaration);
            ty.as_deref().and_then(|t| t.rsplit("::").next()) == Some(sysml_ir::BUDGET_ROLE_DEF)
                && extract_metadata_fields(sub)
                    .get("aggregate")
                    .map(|v| v.trim())
                    == Some("true")
        }
        _ => false,
    })
}

/// Lift the `role` of a `@SysmlStdBudget::<def_name> { role = "..."; }` from an attribute body.
fn body_budget_meta(u: &ast::Usage, def_name: &str) -> Option<sysml_ir::BudgetRole> {
    let body = u.body.as_ref()?;
    body.iter().find_map(|m| match &m.kind {
        ast::MemberKind::Usage(sub) if sub.kind == ast::UsageKind::Metadata => {
            let (ty, _) = first_typed_by(&sub.declaration);
            let simple = ty.as_deref().and_then(|t| t.rsplit("::").next())?;
            if simple != def_name {
                return None;
            }
            extract_metadata_fields(sub)
                .get("role")
                .and_then(|r| sysml_ir::BudgetRole::parse(r))
        }
        _ => None,
    })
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

fn clean_lifted_unit(raw: &str) -> String {
    let s = raw.trim();
    let prefix = format!("{CUSTOM_UNIT_METADATA_PACKAGE}::");
    let s = s.strip_prefix(&prefix).unwrap_or(s);
    match s
        .strip_prefix('\'')
        .and_then(|inner| inner.strip_suffix('\''))
    {
        // `'a'::'b'`, or one name with `::` in it: only the quotes tell which.
        Some(inner) if inner.contains("::") => s.to_string(),
        // A quoted unit name (`'pound-force per square inch (psi)'`) keeps its spaces.
        Some(_) => sysmlv2_syntax::lexer::unescape(s),
        // An operator expression prints as `kg / s`; rsysdsl writes units as `kg/s`.
        None => s.chars().filter(|c| !c.is_whitespace()).collect(),
    }
}

fn lift_directed_item(u: &ast::Usage) -> Option<DirectedItem> {
    let redefines = all_redefines(&u.declaration);
    // `out item :>> reading : T;` has no own name: it takes the redefined feature's name.
    let name = match u.declaration.id.name.as_ref() {
        Some(n) => n.value.clone(),
        None => redefines.first()?.clone(),
    };
    let (ty, _) = first_typed_by(&u.declaration);
    let mut doc = None;
    if let Some(body) = &u.body {
        for m in body {
            if let ast::MemberKind::Doc(d) = &m.kind {
                append_doc(&mut doc, &d.body);
            }
        }
    }
    Some(DirectedItem {
        direction: u.prefix.direction.map(lift_direction),
        name,
        type_name: ty.unwrap_or_default(),
        multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
        subsets: all_subsets(&u.declaration),
        redefines,
        doc,
    })
}

fn lift_port_usage(u: &ast::Usage) -> PortUsage {
    let name = u
        .declaration
        .id
        .name
        .as_ref()
        .map(|n| n.value.clone())
        .unwrap_or_default();
    let (ty, conj) = first_typed_by(&u.declaration);
    let (doc, attributes) = lift_body_attributes(u);
    let redefines = all_redefines(&u.declaration);
    PortUsage {
        attributes,
        name: if name.is_empty() {
            redefines.first().cloned().unwrap_or_default()
        } else {
            name
        },
        type_name: ty.unwrap_or_default(),
        conjugated: conj,
        multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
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
        name: u.declaration.id.name.as_ref().map(|n| n.value.clone()),
        action_type: said.type_name,
        references: first_references(&u.declaration),
        redefines: said.redefines,
        detail: (detail != ActionUsage::default()).then_some(detail),
    }
}

fn lift_connection_usage(u: &ast::Usage) -> ConnectionUsage {
    let kind = if u.kind == ast::UsageKind::Interface {
        ConnectionKind::Interface
    } else {
        ConnectionKind::Connection
    };
    let (ty, _) = first_typed_by(&u.declaration);
    let (from, to) = match &u.detail {
        ast::UsageDetail::Connector { ends } if ends.len() >= 2 => (
            Some(target_ref_to_string(&ends[0].target)),
            Some(target_ref_to_string(&ends[1].target)),
        ),
        _ => (None, None),
    };
    let (doc, attributes) = lift_body_attributes(u);
    ConnectionUsage {
        kind,
        is_abstract: u.prefix.is_abstract,
        name: u.declaration.id.name.as_ref().map(|n| n.value.clone()),
        type_name: ty,
        multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
        subsets: all_subsets(&u.declaration),
        from,
        to,
        doc,
        tbd: body_tbd_marks(u),
        attributes,
    }
}

fn lift_flow_usage(u: &ast::Usage) -> FlowUsage {
    let name = u.declaration.id.name.as_ref().map(|n| n.value.clone());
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
                        item_type = Some(target_ref_to_string(&first.target));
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
        multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
        is_nonunique: u.declaration.is_nonunique,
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
            ast::MemberKind::Usage(sub)
                if sub.kind == ast::UsageKind::Attribute || sub.kind == ast::UsageKind::Default =>
            {
                let mut au = lift_attribute_usage(sub);
                au.is_private = matches!(m.visibility, Some(ast::Visibility::Private));
                au.is_keywordless = sub.kind == ast::UsageKind::Default;
                attrs.push(au);
            }
            _ => {}
        }
    }
    (doc, attrs)
}

/// Body members of a usage that [`lift_body_attributes`] does not consume (doc, attribute,
/// keyword-less redefinition, TBD metadata), as `(kind label, line)` for unsupported logging.
fn unconsumed_body_members(u: &ast::Usage, lines: &LineIndex) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for m in u.body.iter().flatten() {
        let consumed = match &m.kind {
            ast::MemberKind::Doc(_) => true,
            ast::MemberKind::Usage(sub) => {
                matches!(
                    sub.kind,
                    ast::UsageKind::Attribute | ast::UsageKind::Default
                ) || is_tbd_metadata(sub)
            }
            _ => false,
        };
        if !consumed {
            out.push((
                member_kind_label(&m.kind),
                lines.line_col(m.span.start).line as usize,
            ));
        }
    }
    out
}

/// `ref <name> : T;`, `ref :>> f = expr;`, `ref f : T default expr;` -> a bare-ref [`PartUsage`].
fn lift_ref_usage(u: &ast::Usage) -> PartUsage {
    let (doc, attributes) = lift_body_attributes(u);
    PartUsage {
        name: u.declaration.id.name.as_ref().map(|n| n.value.clone()),
        is_ref: true,
        is_bare_ref: true,
        type_names: all_typed_by(&u.declaration),
        subsets: all_subsets(&u.declaration),
        redefines: all_redefines(&u.declaration),
        multiplicity: lift_multiplicity(u.declaration.multiplicity.as_deref()),
        is_ordered: u.declaration.is_ordered,
        default_value: u
            .value
            .as_ref()
            .map(|v| print_expr_source(&v.expr, Dialect::Sysml)),
        value_is_bound: u
            .value
            .as_ref()
            .is_some_and(|v| matches!(v.kind, ast::ValueKind::Bound)),
        doc,
        attributes,
        ..Default::default()
    }
}

/// `allocate X to Y;` / `allocation a allocate X to Y;`.
fn lift_allocation(u: &ast::Usage) -> Option<AllocationUsage> {
    if let ast::UsageDetail::Connector { ends } = &u.detail {
        if ends.len() >= 2 {
            return Some(AllocationUsage {
                name: u.declaration.id.name.as_ref().map(|n| n.value.clone()),
                from: target_ref_to_string(&ends[0].target),
                to: target_ref_to_string(&ends[1].target),
                doc: None,
            });
        }
    }
    None
}

fn lift_binding_usage(u: &ast::Usage) -> Option<BindingUsage> {
    let name = u.declaration.id.name.as_ref().map(|n| n.value.clone());
    if let ast::UsageDetail::Binding { ends } = &u.detail {
        if ends.len() >= 2 {
            return Some(BindingUsage {
                name,
                lhs: target_ref_to_string(&ends[0].target),
                rhs: target_ref_to_string(&ends[1].target),
            });
        }
    }
    None
}

/// Does `ActionDef` hold these members as sub-actions and steps? A sub-action may have a plain
/// body of its own; a step (`then action ...`) not.
fn is_plain_action_def(body: &[ast::Member]) -> bool {
    body.iter().all(|m| match &m.kind {
        ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Action && !m.leading_then => {
            is_plain_body(u.body.as_deref().unwrap_or(&[]))
        }
        _ => is_plain_body(std::slice::from_ref(m)),
    })
}

fn lift_subject(u: &ast::Usage) -> SubjectDecl {
    let name = u
        .declaration
        .id
        .name
        .as_ref()
        .map(|n| n.value.clone())
        .unwrap_or_else(|| "subject".to_string());
    let (ty, _) = first_typed_by(&u.declaration);
    SubjectDecl {
        name,
        type_name: ty.unwrap_or_default(),
    }
}

fn lift_satisfy(u: &ast::Usage) -> SatisfyStmt {
    let ref_target = first_references(&u.declaration);
    let typed_target = first_typed_by(&u.declaration).0;
    let is_typed = ref_target.is_none() && typed_target.is_some();
    let mut name = u.declaration.id.name.as_ref().map(|n| n.value.clone());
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
            if sub.kind != ast::UsageKind::Attribute {
                continue;
            }
            let au = lift_attribute_usage(sub);
            let Some(attribute) = au.name.clone().or_else(|| au.redefines.first().cloned()) else {
                continue;
            };
            let total = body_budget_meta(sub, sysml_ir::BUDGET_TOTAL_DEF);
            let value = match (&au.value, &au.unit) {
                (Some(v), Some(u)) => Some(format!("{v} [{u}]")),
                (Some(v), None) => Some(v.clone()),
                _ => None,
            };
            bindings.push(sysml_ir::RequirementBinding {
                attribute,
                value: if total.is_some() { None } else { value },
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
        .or_else(|| u.declaration.id.name.as_ref().map(|n| n.value.clone()))
        .unwrap_or_default();
    VerifyStmt {
        requirement: req,
        by: None,
    }
}

fn extract_constraint_expr(u: &ast::Usage) -> Option<String> {
    if let Some(body) = &u.body {
        for m in body {
            match &m.kind {
                ast::MemberKind::Result(expr) => {
                    return Some(print_expr_source(expr, Dialect::Sysml));
                }
                ast::MemberKind::Usage(sub) => {
                    if let (Some(name), Some(fv)) = (&sub.declaration.id.name, &sub.value) {
                        return Some(format!(
                            "{} = {};",
                            name.value,
                            print_expr_source(&fv.expr, Dialect::Sysml)
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// The feature of `@LawMetadata::RateOf { feature = "Part::feature"; }`.
fn rate_of(u: &ast::Usage) -> Option<String> {
    let (ty, _) = first_typed_by(&u.declaration);
    let is_law = u.kind == ast::UsageKind::Metadata
        && ty?.rsplit("::").next() == Some(sysml_ir::RATE_OF_DEF);
    is_law.then(|| extract_metadata_fields(u).remove("feature"))?
}

/// `true` for an `@TbdMetadata::TBD { ... }` (or `@TBD { ... }`) metadata usage.
fn is_tbd_metadata(u: &ast::Usage) -> bool {
    if u.kind != ast::UsageKind::Metadata {
        return false;
    }
    let (ty, _) = first_typed_by(&u.declaration);
    ty.as_deref()
        .and_then(|t| t.rsplit("::").next())
        .is_some_and(|simple| simple == TBD_METADATA_DEF)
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
    if u.kind != ast::UsageKind::Metadata {
        return None;
    }
    let (ty, _) = first_typed_by(&u.declaration);
    let simple = ty.as_deref().and_then(|t| t.rsplit("::").next())?;
    if simple != sysml_ir::PL_ELEMENT_DEF {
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

fn extract_metadata_fields(u: &ast::Usage) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    if let Some(body) = &u.body {
        for m in body {
            if let ast::MemberKind::Usage(sub) = &m.kind {
                let key = sub
                    .declaration
                    .id
                    .name
                    .as_ref()
                    .map(|n| n.value.trim_matches('\'').to_string());
                if let (Some(k), Some(fv)) = (key, &sub.value) {
                    let val = match &fv.expr.kind {
                        ast::ExprKind::Literal(ast::Literal::String(s)) => s.clone(),
                        ast::ExprKind::Literal(ast::Literal::Integer(i)) => i.to_string(),
                        _ => print_expr_source(&fv.expr, Dialect::Sysml),
                    };
                    map.insert(k, val);
                }
            }
        }
    }
    map
}

fn extract_safety_goal_meta(u: &ast::Usage) -> Option<SafetyGoalMeta> {
    let (ty, _) = first_typed_by(&u.declaration);
    let simple = ty.as_deref()?.rsplit("::").next()?;
    if simple != "SafetyGoal" {
        return None;
    }
    let fields = extract_metadata_fields(u);
    Some(SafetyGoalMeta {
        asil: fields.get("asil").cloned().unwrap_or_default(),
        safe_state: fields.get("safeState").cloned().unwrap_or_default(),
        ftti_ms: fields.get("fttiMs").and_then(|s| s.parse::<u32>().ok()),
    })
}

fn extract_fmea_meta(u: &ast::Usage) -> Option<FmeaEntry> {
    let (ty, _) = first_typed_by(&u.declaration);
    let simple = ty.as_deref()?.rsplit("::").next()?;
    if simple != "FMEA" {
        return None;
    }
    let fields = extract_metadata_fields(u);
    Some(FmeaEntry {
        failure_mode: fields.get("failureMode").cloned().unwrap_or_default(),
        effect: fields.get("effect").cloned().unwrap_or_default(),
        severity: fields
            .get("severity")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1),
        occurrence: fields
            .get("occurrence")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1),
        detection: fields
            .get("detection")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1),
        asil: fields.get("asil").cloned(),
    })
}

fn extract_asil_decomp_meta(u: &ast::Usage) -> Option<AsilDecompositionMeta> {
    let (ty, _) = first_typed_by(&u.declaration);
    let simple = ty.as_deref()?.rsplit("::").next()?;
    if simple != "AsilDecomposition" {
        return None;
    }
    let fields = extract_metadata_fields(u);
    Some(AsilDecompositionMeta {
        goal: fields.get("goal").cloned().unwrap_or_default(),
        left_part: fields.get("leftPart").cloned().unwrap_or_default(),
        left_asil: fields.get("leftAsil").cloned().unwrap_or_default(),
        right_part: fields.get("rightPart").cloned().unwrap_or_default(),
        right_asil: fields.get("rightAsil").cloned().unwrap_or_default(),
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

/// `(a / b) [s]` lifts to value `a / b`, unit `s`: the parentheses only scope the unit suffix.
fn strip_one_group(v: String) -> String {
    let t = v.trim();
    if !(t.starts_with('(') && t.ends_with(')')) {
        return v;
    }
    let mut depth = 0i32;
    for (i, c) in t.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 && i + 1 < t.len() {
                    return v;
                }
            }
            _ => {}
        }
    }
    t[1..t.len() - 1].trim().to_string()
}
