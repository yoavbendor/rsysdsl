//! `part`, `state`, `requirement`, ...: one function for each kind of usage.

use super::*;

/// The member read just before, if a `:> name;` after it belongs to it.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum LastMember {
    Part,
    Requirement,
    Item,
    Connection,
    Other,
}

/// What a `part def` and a `part` both have.
struct PartMembers<'a> {
    attributes: &'a mut Vec<AttributeUsage>,
    parts: &'a mut Vec<PartUsage>,
    ports: &'a mut Vec<PortUsage>,
    items: &'a mut Vec<DirectedItem>,
    performs: &'a mut Vec<PerformAction>,
    connections: &'a mut Vec<ConnectionUsage>,
    requirements: &'a mut Vec<RequirementUsage>,
    satisfies: &'a mut Vec<SatisfyStmt>,
    not_satisfied: &'a mut Vec<SatisfyStmt>,
    flows: &'a mut Vec<FlowUsage>,
    bindings: &'a mut Vec<BindingUsage>,
}

/// The lists of a `PartDef` or a `PartUsage`; only the name of the nested parts differs.
macro_rules! part_members {
    ($part:expr, $parts:ident) => {
        PartMembers {
            attributes: &mut $part.attributes,
            parts: &mut $part.$parts,
            ports: &mut $part.ports,
            items: &mut $part.items,
            performs: &mut $part.performs,
            connections: &mut $part.connections,
            requirements: &mut $part.requirements,
            satisfies: &mut $part.satisfies,
            not_satisfied: &mut $part.not_satisfied,
            flows: &mut $part.flows,
            bindings: &mut $part.bindings,
        }
    };
}

impl PartMembers<'_> {
    /// The list for `u`: `satisfy` or `not satisfy`.
    fn satisfied(&mut self, u: &ast::Usage) -> &mut Vec<SatisfyStmt> {
        match is_negated(u) {
            true => self.not_satisfied,
            false => self.satisfies,
        }
    }

    /// A bare `:> name;` after a member says one more thing about it. Is `u` that?
    fn add_subsets(&mut self, m: &ast::Member, u: &ast::Usage, last: LastMember) -> bool {
        let bare = ast::FeatureDeclaration {
            specializations: u.declaration.specializations.clone(),
            ..Default::default()
        };
        let is_subset = |s| matches!(s, &ast::FeatureSpecialization::Subsets(_));
        let subsets = all_subsets(&u.declaration);
        let says_more = u.declaration == bare
            && bare.specializations.iter().all(is_subset)
            && !subsets.is_empty()
            && u.prefix == ast::UsagePrefix::default()
            && (m.visibility.is_none() && u.value.is_none() && u.body.is_none());
        let of_last = match last {
            LastMember::Part => self.parts.last_mut().map(|p| &mut p.subsets),
            LastMember::Requirement => self.requirements.last_mut().map(|r| &mut r.subsets),
            LastMember::Item => self.items.last_mut().map(|i| &mut i.subsets),
            LastMember::Connection => self.connections.last_mut().map(|c| &mut c.subsets),
            LastMember::Other => None,
        };
        match of_last {
            Some(of_last) if says_more => {
                of_last.extend(subsets);
                true
            }
            _ => false,
        }
    }
}

impl LifterCtx {
    /// `at` is the package; `m` is the member of it that holds `u`.
    pub(super) fn lift_top_usage(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> Option<PackageMember> {
        let name = name_of(&u.declaration.id).unwrap_or_else(|| "anonymous".to_string());
        let at = at.inside(&name);
        Some(match u.kind {
            ast::UsageKind::Requirement => {
                PackageMember::RequirementUsage(self.requirement_usage(at, u))
            }
            ast::UsageKind::Part => {
                self.stats.part_usages += 1;
                PackageMember::PartUsage(self.part_usage(at, u))
            }
            ast::UsageKind::Analysis => {
                self.stats.analysis_usages += 1;
                PackageMember::AnalysisUsage(AnalysisUsage {
                    type_name: type_of(u),
                    ..self.analysis(at, &u.body)
                })
            }
            ast::UsageKind::Attribute => PackageMember::AttributeUsage(self.attribute(at, m, u)),
            ast::UsageKind::Calc => {
                self.stats.calc_defs += 1;
                let short_name = short_name_of(&u.declaration.id);
                PackageMember::CalcUsage(CalcDef {
                    type_name: type_of(u),
                    ..self.calc(at, short_name, &u.body)
                })
            }
            ast::UsageKind::View => {
                self.stats.views += 1;
                self.check_body(at, "view", u, is_doc);
                PackageMember::ViewUsage(ViewUsage {
                    name: name.clone(),
                    type_name: type_of(u),
                    doc: body_doc(u),
                })
            }
            ast::UsageKind::Satisfy if is_negated(u) => {
                PackageMember::NotSatisfy(self.satisfy(at, u))
            }
            ast::UsageKind::Satisfy => PackageMember::Satisfy(self.satisfy(at, u)),
            ast::UsageKind::Connection if derivation(u).is_some() => {
                PackageMember::Derivation(derivation(u)?)
            }
            ast::UsageKind::Flow => PackageMember::FlowUsage(self.flow(at, u)),
            ast::UsageKind::Allocation => PackageMember::Allocation(self.allocation(at, m, u)?),
            other => {
                let detail = format!("{other:?} {name}");
                self.not_lifted(at, m, format!("top_usage:{other:?}"), detail);
                return None;
            }
        })
    }

    /// Reads a member that a `part def` and a `part` both have; `false` if it is not one.
    fn part_member(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
        mut to: PartMembers,
        last: &mut LastMember,
    ) -> bool {
        let before = std::mem::replace(last, LastMember::Other);
        match u.kind {
            ast::UsageKind::Attribute | ast::UsageKind::Enum => {
                to.attributes.push(self.attribute(at, m, u));
            }
            ast::UsageKind::Default => {
                if to.add_subsets(m, u, before) {
                    *last = before;
                } else {
                    to.attributes.push(self.attribute(at, m, u));
                }
            }
            ast::UsageKind::Part | ast::UsageKind::Ref => {
                self.stats.part_usages += 1;
                to.parts.push(match u.kind {
                    ast::UsageKind::Part => self.part_usage(at, u),
                    _ => {
                        self.check_attributes(at, "ref", u, |_| false);
                        lift_ref_usage(u)
                    }
                });
                *last = LastMember::Part;
            }
            ast::UsageKind::Port => {
                self.stats.port_usages += 1;
                self.check_attributes(at, "port", u, is_tbd_metadata);
                to.ports.push(lift_port_usage(u));
            }
            ast::UsageKind::Item => {
                if let Some(item) = self.item(at, m, u) {
                    to.items.push(item);
                    *last = LastMember::Item;
                }
            }
            ast::UsageKind::Perform => to.performs.push(self.perform(at, m, u)),
            ast::UsageKind::Interface | ast::UsageKind::Connection => {
                to.connections.push(self.connection(at, m, u));
                *last = LastMember::Connection;
            }
            ast::UsageKind::Requirement => {
                to.requirements.push(self.requirement_usage(at, u));
                *last = LastMember::Requirement;
            }
            ast::UsageKind::Satisfy => to.satisfied(u).push(self.satisfy(at, u)),
            ast::UsageKind::Flow => to.flows.push(self.flow(at, u)),
            ast::UsageKind::Binding => to.bindings.extend(self.binding(at, m, u)),
            _ => return false,
        }
        true
    }

    pub(super) fn part_def_member(
        &mut self,
        at: Place,
        m: &ast::Member,
        out: &mut PartDef,
        last: &mut LastMember,
    ) {
        if let ast::MemberKind::Usage(u) = &m.kind {
            let is_variant = u.kind == ast::UsageKind::Part && u.prefix.is_variant;
            if is_variant || !self.part_member(at, m, u, part_members!(out, parts), last) {
                *last = LastMember::Other;
                self.part_def_usage(at, m, u, out);
            }
            return;
        }
        *last = LastMember::Other;
        match &m.kind {
            ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
            ast::MemberKind::Comment(c) => out.comments.push(self.comment(c)),
            ast::MemberKind::RequirementVerification(u) => out.verifies.push(self.verify(at, u)),
            ast::MemberKind::Dependency(dep) => {
                if let Some(refinement) = self.dependency(at, m, dep) {
                    self.stats.refinements += 1;
                    out.refinements.push(refinement);
                }
            }
            ast::MemberKind::Definition(def) => {
                let name = name_of(&def.id).unwrap_or_default();
                let inside = at.inside(&name);
                match def.kind {
                    ast::DefKind::Attribute => {
                        out.attribute_defs.push(self.attribute_def(inside, def));
                    }
                    ast::DefKind::Enum => out.enum_defs.push(self.enum_def(inside, def)),
                    _ => {
                        let inner = self.lift_definition(at, m, def);
                        self.inner.extend(inner);
                    }
                }
            }
            _ => self.unsupported_member(at, m, "part def"),
        }
    }

    /// The members that only a `part def` has.
    fn part_def_usage(&mut self, at: Place, m: &ast::Member, u: &ast::Usage, out: &mut PartDef) {
        match u.kind {
            // `variant part u1 : OneU;` inside a `variation part def`.
            ast::UsageKind::Part => {
                self.check_body(at, "variant part", u, is_doc);
                out.variants.push(VariantPart {
                    name: name_of(&u.declaration.id).unwrap_or_default(),
                    type_name: type_of(u).unwrap_or_default(),
                    doc: body_doc(u),
                });
            }
            // `allocation <name> allocate <from> to <to>;` (`#[sysml::allocate]`).
            ast::UsageKind::Allocation => out.allocations.extend(self.allocation(at, m, u)),
            ast::UsageKind::Exhibit => {
                let state = self.state_usage(at, u);
                out.exhibit_states.push(StateUsage {
                    is_exhibit: true,
                    ..state
                });
            }
            ast::UsageKind::Metadata => {
                if let Some(mark) = extract_tbd_mark(u) {
                    out.tbd.push(mark);
                } else if let Some(mark) = extract_pl_mark(u) {
                    out.pl = Some(mark);
                } else if let Some(entry) = extract_fmea_meta(u) {
                    out.fmea.push(entry);
                } else if let Some(split) = extract_asil_decomp_meta(u) {
                    out.asil_decompositions.push(split);
                } else {
                    if is_metadata_of(u, "FMEA") {
                        let why = "severity, occurrence and detection must each be from 1 to 10";
                        self.not_lifted(at, m, "fmea", why);
                    }
                    out.metadata.extend(self.metadata(at, m, u));
                }
            }
            other => self.not_lifted_usage(at, m, u, format!("part_member:{other:?}")),
        }
    }

    /// `at` is the owner of the part.
    fn part_usage(&mut self, at: Place, u: &ast::Usage) -> PartUsage {
        let label = name_of(&u.declaration.id);
        let at = at.inside(label.as_deref().unwrap_or(at.owner));
        let mut out = PartUsage {
            is_individual: u.prefix.is_individual,
            is_ref: u.prefix.is_ref,
            ..part_declaration(u)
        };
        let mut last = LastMember::Other;
        for m in u.body.iter().flatten() {
            if let ast::MemberKind::Usage(sub) = &m.kind {
                let is_common = sub.prefix.portion.is_none() && !is_tbd_metadata(sub);
                let to = part_members!(out, nested_parts);
                if !is_common || !self.part_member(at, m, sub, to, &mut last) {
                    last = LastMember::Other;
                    self.part_usage_member(at, m, sub, &mut out);
                }
                continue;
            }
            last = LastMember::Other;
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Comment(c) => out.comments.push(self.comment(c)),
                _ => self.unsupported_member(at, m, "part usage"),
            }
        }
        out
    }

    /// The members that only a `part` has.
    fn part_usage_member(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
        out: &mut PartUsage,
    ) {
        if let Some(kind) = u.prefix.portion {
            out.portions.push(self.portion(at, m, kind, u));
        } else if let Some(mark) = extract_tbd_mark(u) {
            out.tbd.push(mark);
        } else if u.kind == ast::UsageKind::Allocation {
            out.allocations.extend(self.allocation(at, m, u));
        } else if u.kind == ast::UsageKind::Metadata {
            out.metadata.extend(self.metadata(at, m, u));
        } else {
            self.not_lifted_usage(at, m, u, format!("part_usage_member:{:?}", u.kind));
        }
    }

    /// `timeslice` or `snapshot`; `at` is the part.
    fn portion(
        &mut self,
        at: Place,
        m: &ast::Member,
        kind: ast::PortionKind,
        u: &ast::Usage,
    ) -> PortionUsage {
        self.stats.portions += 1;
        let name = name_of(&u.declaration.id).unwrap_or_default();
        let label = format!("{}.{name}", at.owner);
        let at = at.inside(&label);
        let mut out = PortionUsage {
            kind: match kind {
                ast::PortionKind::Timeslice => PortionKind::Timeslice,
                ast::PortionKind::Snapshot => PortionKind::Snapshot,
            },
            is_then: m.leading_then,
            name,
            type_names: all_typed_by(&u.declaration),
            subsets: all_subsets(&u.declaration),
            redefines: all_redefines(&u.declaration),
            multiplicity: multiplicity_of(u),
            ..Default::default()
        };
        for m in u.body.iter().flatten() {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Usage(sub) => self.portion_member(at, m, sub, &mut out),
                _ => self.unsupported_member(at, m, "portion"),
            }
        }
        out
    }

    fn portion_member(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
        out: &mut PortionUsage,
    ) {
        if let Some(kind) = u.prefix.portion {
            out.portions.push(self.portion(at, m, kind, u));
            return;
        }
        match u.kind {
            _ if is_attribute(u) => out.attributes.push(self.attribute(at, m, u)),
            ast::UsageKind::Part => {
                self.stats.part_usages += 1;
                out.parts.push(self.part_usage(at, u));
            }
            ast::UsageKind::Perform => out.performs.push(self.perform(at, m, u)),
            ast::UsageKind::AssertConstraint => {
                out.assert_constraints.extend(self.constraint(at, m, u));
            }
            other => {
                let kind = format!("portion_member:{other:?}");
                self.not_lifted(at, m, kind, "unsupported portion member usage");
            }
        }
    }

    /// A member of a `state def` or a `state`; `at` is that state.
    pub(super) fn state_member(&mut self, at: Place, m: &ast::Member, out: &mut StateUsage) {
        let mut dropped = Dropped::new();
        match &m.kind {
            ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
            ast::MemberKind::Comment(c) => self.comment_as_doc(c, &mut out.doc),
            ast::MemberKind::StateSubaction { kind, action } => {
                let slot = match kind {
                    ast::StateSubactionKind::Entry => &mut out.entry_action,
                    ast::StateSubactionKind::Do => &mut out.do_action,
                    ast::StateSubactionKind::Exit => &mut out.exit_action,
                };
                if let Some(action) = action {
                    *slot = Some(lift_action_usage(action, &mut dropped));
                }
            }
            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::State => {
                out.states.push(self.state_usage(at, u));
            }
            ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Transition => {
                match lift_transition(u, &mut dropped) {
                    Some(transition) => {
                        self.stats.transitions += 1;
                        out.transitions.push(transition);
                    }
                    None => dropped.push(("transition without a source or target".into(), 0)),
                }
            }
            ast::MemberKind::Usage(u) if is_tbd_metadata(u) => out.tbd.extend(extract_tbd_mark(u)),
            // `entry; then <state>;` names the initial sub-state.
            ast::MemberKind::Usage(u) if successor(u).is_some() => {
                out.initial_state = successor(u);
            }
            _ => self.unsupported_member(at, m, "state"),
        }
        self.log_dropped(at, dropped, m.span.start);
    }

    /// `at` is the owner of the state.
    fn state_usage(&mut self, at: Place, u: &ast::Usage) -> StateUsage {
        let name = name_of(&u.declaration.id).unwrap_or_else(|| "state".to_string());
        let label = format!("{}.{name}", at.owner);
        let mut out = StateUsage {
            name,
            type_name: type_of(u),
            is_parallel: u.is_parallel,
            ..Default::default()
        };
        for m in u.body.iter().flatten() {
            self.state_member(at.inside(&label), m, &mut out);
        }
        out
    }

    pub(super) fn requirement_usage(&mut self, at: Place, u: &ast::Usage) -> RequirementUsage {
        self.stats.requirement_usages += 1;
        let name = name_of(&u.declaration.id).unwrap_or_else(|| "requirement".to_string());
        let at = at.inside(&name);
        let mut out = RequirementUsage {
            is_ref: u.prefix.is_ref,
            short_name: short_name_of(&u.declaration.id),
            name: name.clone(),
            type_name: type_of(u),
            multiplicity: multiplicity_of(u),
            subsets: all_subsets(&u.declaration),
            ..Default::default()
        };
        for m in u.body.iter().flatten() {
            match &m.kind {
                ast::MemberKind::Doc(d) => append_doc(&mut out.doc, &d.body),
                ast::MemberKind::Subject(u) => out.subject = Some(self.subject(at, u)),
                ast::MemberKind::RequirementVerification(u) => {
                    out.verifies.push(self.verify(at, u))
                }
                ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Requirement => {
                    out.nested_requirements.push(self.requirement_usage(at, u));
                }
                ast::MemberKind::Usage(u)
                    if u.kind == ast::UsageKind::Satisfy && !is_negated(u) =>
                {
                    out.satisfies.push(self.satisfy(at, u));
                }
                ast::MemberKind::Usage(u) if is_attribute(u) => {
                    out.attributes.push(self.attribute(at, m, u));
                }
                _ => self.unsupported_member(at, m, "requirement usage"),
            }
        }
        out
    }

    /// `m` is the member that holds `u`.
    fn perform(&mut self, at: Place, m: &ast::Member, u: &ast::Usage) -> PerformAction {
        self.stats.perform_actions += 1;
        let mut dropped = Dropped::new();
        let performed = lift_perform_action(u, &mut dropped);
        self.log_dropped(at, dropped, m.span.start);
        performed
    }
}
