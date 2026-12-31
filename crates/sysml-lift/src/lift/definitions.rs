//! `part def`, `port def`, ...: one function for each kind of definition.

use super::parts::is_attribute_metadata;
use super::*;

/// The members of a body.
fn members(body: &Option<Vec<ast::Member>>) -> impl Iterator<Item = &ast::Member> {
    body.iter().flatten()
}

fn bases(def: &ast::Definition) -> Vec<String> {
    def.specializes.iter().map(type_name).collect()
}

impl LifterCtx {
    /// `at` is the package; `m` is the member of it that holds `def`. The definitions inside a part
    /// come in a package with its name, for [`sysml_ir::scope::move_inner_definitions`].
    pub(super) fn lift_definition(
        &mut self,
        at: Place,
        m: &ast::Member,
        def: &ast::Definition,
    ) -> Vec<PackageMember> {
        let outer = std::mem::take(&mut self.inner);
        let mut found = self.definition(at, m, def);
        let mut members = std::mem::replace(&mut self.inner, outer);
        if members.is_empty() {
            return found.into_iter().collect();
        }
        self.has_inner = true;
        let mut inner = Package::default();
        if let Some(PackageMember::PartDef(part)) = &mut found {
            inner.name.clone_from(&part.name);
            let attributes = part.attribute_defs.drain(..);
            members.extend(attributes.map(PackageMember::AttributeDef));
            members.extend(part.enum_defs.drain(..).map(PackageMember::EnumDef));
        }
        inner.members = members;
        let inner = PackageMember::Package(inner);
        found.into_iter().chain([inner]).collect()
    }

    fn definition(
        &mut self,
        at: Place,
        m: &ast::Member,
        def: &ast::Definition,
    ) -> Option<PackageMember> {
        let name = name_of(&def.id)
            .or_else(|| short_name_of(&def.id))
            .unwrap_or_else(|| "Anonymous".to_string());
        let at = at.inside(&name);
        Some(match def.kind {
            ast::DefKind::Part => PackageMember::PartDef(self.part_def(at, def)),
            ast::DefKind::Port => PackageMember::PortDef(self.port_def(at, def)),
            ast::DefKind::Interface => PackageMember::InterfaceDef(self.interface_def(at, def)),
            ast::DefKind::Connection => PackageMember::ConnectionDef(self.connection_def(at, def)),
            ast::DefKind::Item => PackageMember::ItemDef(self.item_def(at, def)),
            ast::DefKind::Enum => PackageMember::EnumDef(self.enum_def(at, def)),
            ast::DefKind::Attribute => PackageMember::AttributeDef(self.attribute_def(at, def)),
            ast::DefKind::Action => PackageMember::ActionDef(self.action_def(at, def)),
            ast::DefKind::State => PackageMember::StateDef(self.state_def(at, def)),
            ast::DefKind::Requirement => {
                self.stats.requirement_defs += 1;
                PackageMember::RequirementDef(self.requirement_def(at, def))
            }
            ast::DefKind::Concern => PackageMember::ConcernDef(self.requirement_def(at, def)),
            ast::DefKind::Verification => {
                PackageMember::VerificationDef(self.verification_def(at, def))
            }
            ast::DefKind::Calc => {
                self.stats.calc_defs += 1;
                PackageMember::CalcDef(self.calc(at, short_name_of(&def.id), &def.body))
            }
            ast::DefKind::Flow => PackageMember::FlowDef(self.flow_def(at, def)),
            ast::DefKind::Metadata => PackageMember::MetadataDef(self.metadata_def(at, def)),
            ast::DefKind::View => PackageMember::ViewDef(self.view_def(at, def)),
            ast::DefKind::Analysis => {
                self.stats.analysis_defs += 1;
                let read = self.analysis(at, &def.body);
                PackageMember::AnalysisDef(AnalysisDef {
                    name: name.clone(),
                    doc: read.doc,
                    specializes: bases(def),
                    subject: read.subject,
                    params: read.params,
                    assert_constraints: read.assert_constraints,
                })
            }
            other => {
                let detail = format!("{other:?} def {name}");
                self.not_lifted(at, m, format!("def:{other:?}"), detail);
                return None;
            }
        })
    }

    fn part_def(&mut self, at: Place, def: &ast::Definition) -> PartDef {
        self.stats.part_defs += 1;
        let mut out = PartDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            is_individual: def.prefix.is_individual,
            is_variation: def.prefix.is_variation,
            specializes: bases(def),
            ..Default::default()
        };
        let mut last = usages::LastMember::Other;
        for m in members(&def.body) {
            self.part_def_member(at, m, &mut out, &mut last);
        }
        out
    }

    fn port_def(&mut self, at: Place, def: &ast::Definition) -> PortDef {
        self.stats.port_defs += 1;
        let mut out = PortDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            ..Default::default()
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Item => {
                    out.items.extend(self.item(at, m, u));
                }
                ast::MemberKind::Usage(u) if is_attribute(u) => {
                    out.attributes.push(self.attribute(at, m, u));
                }
                ast::MemberKind::Usage(u) if is_tbd_metadata(u) => {
                    out.tbd.extend(extract_tbd_mark(u));
                }
                _ => self.unsupported_member(at, m, "port def"),
            }
        }
        let both_ways = |i: &DirectedItem| i.direction == Some(Direction::InOut);
        out.is_symmetric = !out.items.is_empty() && out.items.iter().all(both_ways);
        out
    }

    fn interface_def(&mut self, at: Place, def: &ast::Definition) -> InterfaceDef {
        self.stats.interface_defs += 1;
        let mut out = InterfaceDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            ..Default::default()
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Usage(u) if is_attribute(u) => {
                    out.attributes.push(self.attribute(at, m, u));
                }
                ast::MemberKind::Usage(u) if u.prefix.is_end => {
                    self.check_body(at, "end", u, |_| false);
                    let (type_name, conjugated) = first_typed_by(&u.declaration);
                    out.ends.push(InterfaceEnd {
                        name: name_of(&u.declaration.id).unwrap_or_else(|| "end".to_string()),
                        type_name: type_name.unwrap_or_default(),
                        conjugated,
                        multiplicity: multiplicity_of(u),
                    });
                }
                ast::MemberKind::Usage(u) if is_tbd_metadata(u) => {
                    out.tbd.extend(extract_tbd_mark(u));
                }
                _ => self.unsupported_member(at, m, "interface def"),
            }
        }
        out
    }

    fn connection_def(&mut self, at: Place, def: &ast::Definition) -> ConnectionDef {
        self.stats.connection_defs += 1;
        let mut out = ConnectionDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            ..Default::default()
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Usage(u) => match end_keyword(u) {
                    Some(keyword) => {
                        self.check_body(at, "end", u, |_| false);
                        out.ends.push(connection_end(u, keyword));
                    }
                    None if is_attribute(u) => out.attributes.push(self.attribute(at, m, u)),
                    None => self.unsupported_member(at, m, "connection def"),
                },
                _ => self.unsupported_member(at, m, "connection def"),
            }
        }
        out
    }

    fn item_def(&mut self, at: Place, def: &ast::Definition) -> ItemDef {
        self.stats.item_defs += 1;
        let mut out = ItemDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            ..Default::default()
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Usage(u) if is_attribute(u) => {
                    out.attributes.push(self.attribute(at, m, u));
                }
                ast::MemberKind::Usage(u) if is_tbd_metadata(u) => {
                    out.tbd.extend(extract_tbd_mark(u));
                }
                _ => self.unsupported_member(at, m, "item def"),
            }
        }
        out
    }

    pub(super) fn enum_def(&mut self, at: Place, def: &ast::Definition) -> EnumDef {
        self.stats.enum_defs += 1;
        let mut out = EnumDef {
            name: at.owner.to_string(),
            ..Default::default()
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Comment(c) => self.comment_as_doc(c, &mut out.doc),
                ast::MemberKind::Usage(u)
                    if matches!(u.kind, ast::UsageKind::Enum | ast::UsageKind::Default) =>
                {
                    self.check_body(at, "variant", u, |_| false);
                    out.variants.extend(name_of(&u.declaration.id));
                }
                _ => self.unsupported_member(at, m, "enum def"),
            }
        }
        out
    }

    pub(super) fn attribute_def(&mut self, at: Place, def: &ast::Definition) -> AttributeDef {
        let mut out = AttributeDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            ..Default::default()
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Comment(c) => self.comment_as_doc(c, &mut out.doc),
                ast::MemberKind::Usage(u) if is_attribute(u) => {
                    let attribute = self.attribute(at, m, u);
                    out.attributes.push(attribute);
                }
                _ => self.unsupported_member(at, m, "attribute def"),
            }
        }
        out
    }

    fn action_def(&mut self, at: Place, def: &ast::Definition) -> ActionDef {
        self.stats.action_defs += 1;
        let mut out = ActionDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            ..Default::default()
        };
        let is_step = |m: &ast::Member| match &m.kind {
            ast::MemberKind::Usage(u) => u.prefix.direction.is_none(),
            ast::MemberKind::Dependency(_) => false,
            _ => true,
        };
        let (steps, others): (Vec<_>, Vec<_>) = members(&def.body).cloned().partition(is_step);
        let mut dropped = Dropped::new();
        out.body = lift_body(&steps, &mut out.doc, &mut dropped);
        self.log_dropped(at, dropped, 0);
        for m in &others {
            self.action_def_other(at, m, &mut out);
        }
        out
    }

    /// The members of an action that are not steps.
    fn action_def_other(&mut self, at: Place, m: &ast::Member, out: &mut ActionDef) {
        match &m.kind {
            ast::MemberKind::Dependency(dep) => out.refinements.extend(self.dependency(at, m, dep)),
            ast::MemberKind::Usage(u) => {
                self.check_attributes(at, "parameter", u, is_attribute_metadata);
                out.params.push(AttributeUsage {
                    is_private: m.visibility == Some(ast::Visibility::Private),
                    is_keywordless: false,
                    ..lift_attribute_usage(u)
                });
            }
            _ => self.unsupported_member(at, m, "action def"),
        }
    }

    fn state_def(&mut self, at: Place, def: &ast::Definition) -> StateDef {
        self.stats.state_defs += 1;
        let mut out = StateDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            is_parallel: def.is_parallel,
            specializes: bases(def),
            ..Default::default()
        };
        let mut read = StateUsage::default();
        for m in members(&def.body) {
            // `ref part target : T;` is the subject the emitter writes.
            if let ast::MemberKind::Usage(u) = &m.kind {
                let is_target = name_of(&u.declaration.id).as_deref() == Some("target");
                if u.kind == ast::UsageKind::Part && is_target {
                    if let Some(subject) = type_of(u) {
                        out.subject_type = Some(subject);
                        continue;
                    }
                }
            }
            self.state_member(at, m, &mut read);
        }
        StateDef {
            initial_state: read.initial_state,
            doc: read.doc,
            entry_action: read.entry_action,
            do_action: read.do_action,
            exit_action: read.exit_action,
            states: read.states,
            transitions: read.transitions,
            tbd: read.tbd,
            ..out
        }
    }

    fn requirement_def(&mut self, at: Place, def: &ast::Definition) -> RequirementDef {
        let mut out = RequirementDef {
            short_name: short_name_of(&def.id),
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            ..Default::default()
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Comment(c) => self.comment_as_doc(c, &mut out.doc),
                ast::MemberKind::Subject(u) => out.subject = Some(self.subject(at, u)),
                ast::MemberKind::Dependency(dep) => {
                    out.refinements.extend(self.dependency(at, m, dep))
                }
                ast::MemberKind::RequirementConstraint { kind, usage } => {
                    let constraints = match kind {
                        ast::RequirementConstraintKind::Requirement => &mut out.require_constraints,
                        ast::RequirementConstraintKind::Assumption => &mut out.assume_constraints,
                    };
                    constraints.extend(self.constraint(at, m, usage));
                }
                ast::MemberKind::Usage(u) => match u.kind {
                    ast::UsageKind::Attribute => out.attributes.push(self.attribute(at, m, u)),
                    ast::UsageKind::Requirement => {
                        out.nested_requirements.push(self.requirement_usage(at, u));
                    }
                    ast::UsageKind::Metadata => self.requirement_metadata(at, m, u, &mut out),
                    _ => self.unsupported_member(at, m, "requirement def"),
                },
                _ => self.involved(at, m, &mut out.involved),
            }
        }
        out
    }

    /// `stakeholder pilot : Pilot;`, `actor env : Weather;` or `frame concern : Safety;`.
    fn involved(&mut self, at: Place, m: &ast::Member, to: &mut Involved) {
        let (what, u, list) = match &m.kind {
            ast::MemberKind::Stakeholder(u) => ("stakeholder", u, &mut to.stakeholders),
            ast::MemberKind::Actor(u) => ("actor", u, &mut to.actors),
            ast::MemberKind::FramedConcern(u) => ("concern", u, &mut to.concerns),
            _ => return self.unsupported_member(at, m, "requirement def"),
        };
        // One without a type refers to a usage, which is not kept.
        let Some(type_name) = first_typed_by(&u.declaration).0 else {
            return self.unsupported_member(at, m, "requirement def");
        };
        self.check_body(at, what, u, |_| false);
        let name = name_of(&u.declaration.id).unwrap_or_default();
        list.push(SubjectDecl { name, type_name });
    }

    /// `@TBD { ... }`, `@Rationale { text = "..."; }` or `@SafetyGoal { ... }`.
    fn requirement_metadata(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
        out: &mut RequirementDef,
    ) {
        if let Some(mark) = extract_tbd_mark(u) {
            out.tbd.push(mark);
        } else if let Some(text) = extract_rationale_text(u) {
            out.rationale = Some(text);
        } else if let Some(goal) = extract_safety_goal_meta(u) {
            out.safety_goal = Some(goal);
        } else {
            let detail = "unsupported requirement metadata annotation";
            self.not_lifted(at, m, "metadata_usage", detail);
        }
    }

    fn verification_def(&mut self, at: Place, def: &ast::Definition) -> VerificationDef {
        let mut out = VerificationDef {
            name: at.owner.to_string(),
            ..Default::default()
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Subject(u) => out.subject = Some(self.subject(at, u)),
                ast::MemberKind::RequirementVerification(u) => {
                    out.verifies.push(self.verify(at, u))
                }
                ast::MemberKind::Objective(objective) => {
                    for m in members(&objective.body) {
                        match &m.kind {
                            ast::MemberKind::RequirementVerification(u) => {
                                out.verifies.push(self.verify(at, u));
                            }
                            _ => self.unsupported_member(at, m, "objective"),
                        }
                    }
                }
                ast::MemberKind::Return(u) if pass_condition(u).is_some() => {
                    out.pass_if = pass_condition(u);
                }
                _ => self.unsupported_member(at, m, "verification def"),
            }
        }
        out
    }

    fn flow_def(&mut self, at: Place, def: &ast::Definition) -> FlowDef {
        let mut out = FlowDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            ..Default::default()
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Usage(u) if is_attribute(u) => {
                    out.attributes.push(self.attribute(at, m, u));
                }
                _ => self.unsupported_member(at, m, "flow def"),
            }
        }
        out
    }

    fn view_def(&mut self, at: Place, def: &ast::Definition) -> ViewDef {
        let mut out = ViewDef {
            name: at.owner.to_string(),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            doc: None,
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                _ => self.unsupported_member(at, m, "view def"),
            }
        }
        out
    }

    fn metadata_def(&mut self, at: Place, def: &ast::Definition) -> MetadataDef {
        let mut out = MetadataDef {
            name: at.owner.to_string(),
            short_name: short_name_of(&def.id),
            is_abstract: def.prefix.is_abstract,
            specializes: bases(def),
            ..Default::default()
        };
        let is_base_type = |u: &ast::Usage| {
            u.kind == ast::UsageKind::Ref
                && all_redefines(&u.declaration).contains(&"baseType".to_string())
        };
        for m in members(&def.body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Usage(u) if is_attribute(u) => {
                    self.check_attributes(at, "attribute", u, parts::is_attribute_metadata);
                    out.attributes.push(lift_attribute_usage(u));
                }
                ast::MemberKind::Usage(u) if is_base_type(u) && u.value.is_some() => {
                    out.base_type = value_of(u).map(|v| v.to_string());
                }
                _ => self.unsupported_member(at, m, "metadata def"),
            }
        }
        out
    }

    /// A `calc def` or a `calc`.
    pub(super) fn calc(
        &mut self,
        at: Place,
        short_name: Option<String>,
        body: &Option<Vec<ast::Member>>,
    ) -> CalcDef {
        let mut out = CalcDef {
            short_name,
            name: at.owner.to_string(),
            ..Default::default()
        };
        for m in members(body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Return(u) => {
                    self.check_body(at, "parameter", u, |_| false);
                    out.return_name = name_of(&u.declaration.id).unwrap_or_default();
                    out.return_type = type_of(u).unwrap_or_default();
                    out.return_subsets = all_subsets(&u.declaration).into_iter().next();
                    out.return_multiplicity = multiplicity_of(u);
                    if let Some(result) = value_of(u) {
                        out.result_expr = result;
                    }
                }
                ast::MemberKind::Result(e) => out.result_expr = formula(e),
                ast::MemberKind::Usage(u) => self.calc_usage(at, m, u, &mut out),
                _ => self.unsupported_member(at, m, "calc def"),
            }
        }
        out
    }

    fn calc_usage(&mut self, at: Place, m: &ast::Member, u: &ast::Usage, out: &mut CalcDef) {
        let name = name_of(&u.declaration.id);
        if let Some(feature) = rate_of(u) {
            out.rate_of = Some(feature);
            return;
        }
        // What is said of a result or a step has no place in the model.
        let is_param = u.prefix.direction == Some(ast::FeatureDirection::In);
        self.check_body(at, "parameter", u, |m| is_param && is_doc(m));
        if is_param {
            out.params.push(CalcParam {
                doc: body_doc(u),
                name: name.unwrap_or_default(),
                type_name: type_of(u).unwrap_or_default(),
                subsets: all_subsets(&u.declaration).into_iter().next(),
                multiplicity: multiplicity_of(u),
                value: value_of(u),
                is_default: is_default(u),
                unit: None,
            });
        } else if let (Some(name), Some(expr)) = (name, value_of(u)) {
            out.locals.push(CalcLocal { name, expr });
        } else {
            let kind = format!("calc_usage:{:?}", u.kind);
            self.not_lifted(at, m, kind, "unsupported calc def member usage");
        }
    }

    /// The body of an `analysis def` or an `analysis`.
    pub(super) fn analysis(&mut self, at: Place, body: &Option<Vec<ast::Member>>) -> AnalysisUsage {
        let mut out = AnalysisUsage {
            name: at.owner.to_string(),
            ..Default::default()
        };
        for m in members(body) {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Subject(u) => out.subject = Some(self.subject(at, u)),
                ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::AssertConstraint => {
                    out.assert_constraints.extend(self.constraint(at, m, u));
                }
                ast::MemberKind::Usage(u) if is_attribute(u) || u.prefix.direction.is_some() => {
                    self.check_body(at, "parameter", u, is_doc);
                    out.params.push(analysis_param(u));
                }
                _ => self.unsupported_member(at, m, "analysis"),
            }
        }
        out
    }
}

fn analysis_param(u: &ast::Usage) -> AnalysisParam {
    let value = u.value.as_ref().map(|v| value_and_unit(&v.expr));
    let (value, unit) = value.map_or((None, None), |(value, unit)| (Some(value), unit));
    AnalysisParam {
        doc: body_doc(u),
        direction: u.prefix.direction.map(lift_direction),
        name: name_of(&u.declaration.id).unwrap_or_default(),
        type_name: type_of(u),
        subsets: all_subsets(&u.declaration),
        redefines: all_redefines(&u.declaration),
        multiplicity: multiplicity_of(u),
        value,
        is_default: is_default(u),
        unit,
    }
}

/// The word that says what an end of a connection is. `None`: something the model has no place for.
fn end_keyword(u: &ast::Usage) -> Option<&'static str> {
    match u.kind {
        ast::UsageKind::Part => Some("part"),
        ast::UsageKind::Requirement => Some("requirement"),
        ast::UsageKind::Port => Some("port"),
        ast::UsageKind::Item => Some("item"),
        ast::UsageKind::Occurrence => Some("occurrence"),
        // `end a : A;`
        ast::UsageKind::Default if u.prefix.is_end => Some(""),
        _ => None,
    }
}

fn connection_end(u: &ast::Usage, keyword: &str) -> ConnectionEndDecl {
    ConnectionEndDecl {
        is_end: u.prefix.is_end,
        is_ref: u.prefix.is_ref,
        kind_keyword: keyword.to_string(),
        name: name_of(&u.declaration.id).unwrap_or_else(|| "end".to_string()),
        type_name: type_of(u).unwrap_or_default(),
        multiplicity: multiplicity_of(u),
        subsets: all_subsets(&u.declaration),
    }
}
