//! Small usages that the model keeps as one line. What stands in their bodies and has no place in
//! the model is listed here, so that it is not lost without a word.

use super::*;

/// The metadata that says something about an attribute: TBD, its unit, its role in a budget.
pub(super) fn is_attribute_metadata(u: &ast::Usage) -> bool {
    let known = [
        TBD_METADATA_DEF,
        sysml_ir::UNIT_DEF,
        sysml_ir::BUDGET_ROLE_DEF,
        sysml_ir::BUDGET_TOTAL_DEF,
    ];
    known.into_iter().any(|name| is_metadata_of(u, name))
}

fn is_metadata_of(u: &ast::Usage, name: &str) -> bool {
    u.kind == ast::UsageKind::Metadata && type_of(u).is_some_and(|t| last(&t) == name)
}

impl LifterCtx {
    /// Lists the members in the body of `u` that nothing `reads`.
    pub(super) fn check_body(
        &mut self,
        at: Place,
        what: &str,
        u: &ast::Usage,
        reads: impl Fn(&ast::Member) -> bool,
    ) {
        for m in u.body.iter().flatten().filter(|m| !reads(m)) {
            let kind = format!("{what}_member:{}", member_kind_label(&m.kind));
            self.not_lifted(at, m, kind, format!("unsupported {what} body member"));
        }
    }

    /// `@Risk { level = 2.0; }`: a kind of metadata, and values for its attributes.
    pub(super) fn metadata(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> Option<MetadataUsage> {
        let is_about =
            matches!(&u.detail, ast::UsageDetail::Metadata { about } if !about.is_empty());
        let (Some(type_name), None, false) = (type_of(u), &u.declaration.id.name, is_about) else {
            let detail = "metadata with a name, about something else, or of no type";
            self.not_lifted(at, m, "metadata", detail);
            return None;
        };
        let value = |m: &ast::Member| match &m.kind {
            ast::MemberKind::Usage(v) if is_attribute(v) && v.body.is_none() => {
                let name = name_of(&v.declaration.id);
                let name = name.or_else(|| all_redefines(&v.declaration).into_iter().next())?;
                Some((name, value_of(v)?.clone()))
            }
            _ => None,
        };
        self.check_body(at, "metadata", u, |m| value(m).is_some());
        let values = u.body.iter().flatten().filter_map(value).collect();
        Some(MetadataUsage { type_name, values })
    }

    /// As [`Self::check_body`] for a body of documentation, attributes and some metadata, and the
    /// same for the attributes in it.
    pub(super) fn check_attributes(
        &mut self,
        at: Place,
        what: &str,
        u: &ast::Usage,
        reads: fn(&ast::Usage) -> bool,
    ) {
        self.check_body(at, what, u, |m| match &m.kind {
            ast::MemberKind::Usage(u) => is_attribute(u) || reads(u),
            _ => is_doc(m),
        });
        for m in u.body.iter().flatten() {
            if let ast::MemberKind::Usage(u) = &m.kind {
                if is_attribute(u) {
                    self.check_attributes(at, "attribute", u, is_attribute_metadata);
                }
            }
        }
    }

    /// `m` is the member that holds `u`.
    pub(super) fn attribute(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> AttributeUsage {
        self.stats.attributes += 1;
        self.check_attributes(at, "attribute", u, is_attribute_metadata);
        AttributeUsage {
            is_private: m.visibility == Some(ast::Visibility::Private),
            ..lift_attribute_usage(u)
        }
    }

    pub(super) fn item(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> Option<DirectedItem> {
        self.check_body(at, "item", u, is_doc);
        let item = lift_directed_item(u);
        if item.is_none() {
            self.not_lifted(at, m, "usage:Item", "item without a name");
        }
        item
    }

    pub(super) fn connection(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> ConnectionUsage {
        self.stats.connections += 1;
        let is_read: fn(&ast::Usage) -> bool = match u.detail {
            ast::UsageDetail::Connector { .. } => is_tbd_metadata,
            _ => |u| is_tbd_metadata(u) || end_target(u).is_some(),
        };
        self.check_attributes(at, "connection", u, is_read);
        if connection_ends(u).len() == 1 {
            let detail = "connection with one end, which is not kept";
            self.not_lifted(at, m, member_kind_label(&m.kind), detail);
        }
        lift_connection_usage(u)
    }

    pub(super) fn flow(&mut self, at: Place, u: &ast::Usage) -> FlowUsage {
        self.check_attributes(at, "flow", u, |_| false);
        lift_flow_usage(u)
    }

    pub(super) fn allocation(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> Option<AllocationUsage> {
        self.check_body(at, "allocation", u, is_doc);
        let allocation = lift_allocation(u);
        if allocation.is_none() {
            let detail = "allocation without `allocate X to Y`";
            self.not_lifted(at, m, "usage:Allocation", detail);
        }
        allocation
    }

    pub(super) fn binding(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> Option<BindingUsage> {
        self.check_body(at, "binding", u, |_| false);
        let binding = lift_binding_usage(u);
        if binding.is_none() {
            self.not_lifted(at, m, "usage:Binding", "binding without `bind X = Y`");
        }
        binding
    }

    pub(super) fn dependency(
        &mut self,
        at: Place,
        m: &ast::Member,
        dep: &ast::Dependency,
    ) -> Option<RefinementDependency> {
        let is_refinement =
            |name: &ast::QualifiedName| last(&name.to_display_string()) == "refinement";
        if !dep.metadata.iter().any(is_refinement) {
            let detail = "a dependency that is not a `#refinement`";
            self.not_lifted(at, m, "dependency", detail);
            return None;
        }
        if dep.clients.len() != 1 || dep.suppliers.len() != 1 {
            let detail = "dependency of several elements: only the first pair is kept";
            self.not_lifted(at, m, "dependency", detail);
        }
        Some(RefinementDependency {
            client: dep.clients.first()?.to_display_string(),
            supplier: dep.suppliers.first()?.to_display_string(),
        })
    }

    pub(super) fn subject(&mut self, at: Place, u: &ast::Usage) -> SubjectDecl {
        self.check_body(at, "subject", u, |_| false);
        lift_subject(u)
    }

    pub(super) fn satisfy(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> Option<SatisfyStmt> {
        if matches!(u.detail, ast::UsageDetail::Satisfy { negated: true, .. }) {
            self.not_lifted(at, m, "not satisfy", "a requirement that is not satisfied");
            return None;
        }
        self.stats.satisfy_links += 1;
        self.check_body(
            at,
            "satisfy",
            u,
            |m| matches!(&m.kind, ast::MemberKind::Usage(u) if u.kind == ast::UsageKind::Attribute),
        );
        for m in u.body.iter().flatten() {
            let ast::MemberKind::Usage(attribute) = &m.kind else {
                continue;
            };
            // It is a sum or has a value: there is no place for both.
            self.check_body(at, "attribute", attribute, |m| match &m.kind {
                ast::MemberKind::Usage(u) => {
                    attribute.value.is_none() && is_metadata_of(u, sysml_ir::BUDGET_TOTAL_DEF)
                }
                _ => false,
            });
        }
        let mut satisfy = lift_satisfy(u);
        let part = at.owner.rsplit('.').next().unwrap_or(at.owner);
        for value in satisfy.bindings.iter_mut().filter_map(|b| b.value.as_mut()) {
            value.omit_owner(part);
        }
        Some(satisfy)
    }

    pub(super) fn verify(&mut self, at: Place, u: &ast::Usage) -> VerifyStmt {
        self.stats.verify_links += 1;
        self.check_body(at, "verify", u, |_| false);
        lift_verify(u)
    }

    /// `require constraint { a < b }`: the model keeps one expression.
    pub(super) fn constraint(
        &mut self,
        at: Place,
        m: &ast::Member,
        u: &ast::Usage,
    ) -> Option<Formula> {
        let is_read = |m: &&ast::Member| constraint_expr(m).is_some();
        let read = u.body.iter().flatten().find(is_read);
        let Some(read) = read else {
            self.unsupported_member(at, m, "constraint");
            return None;
        };
        self.check_body(at, "constraint", u, |m| std::ptr::eq(m, read));
        constraint_expr(read)
    }
}
