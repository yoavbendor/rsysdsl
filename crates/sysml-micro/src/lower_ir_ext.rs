//! Lowering helpers for extended `sysml-ir` constructs in `.msysml`.

use sysml_ir::{
    AnalysisDef, AttributeDef, BindingUsage, ConnectionDef, ConnectionEndDecl, EnumDef, FlowDef,
    FlowUsage, MetadataDef, Package, PackageMember, PartUsage, PortionKind, PortionUsage,
    VerificationDef, VerifyStmt, ViewDef, ViewUsage,
};

use crate::ast::{
    AnalysisDecl, AttrDefDecl, ConnDefDecl, EnumDecl, FlowDefDecl, FlowUsageDecl, MetadataDefDecl,
    PartUsageDecl, PkgItem, PortionDecl, VerifyDecl, ViewDefDecl, ViewUsageDecl,
};
use crate::diag::MicroDiagnostic;
use crate::lower::{apply_one_pkg_item, lower_attr, new_package, upsert_member, ProgramMeta};
use crate::subject::{condition, subject};

pub(crate) fn apply_ext_pkg_item(
    pkg: &mut Package,
    pkg_name: &str,
    item: &PkgItem,
    meta: &mut ProgramMeta,
    diags: &mut Vec<MicroDiagnostic>,
) -> bool {
    match item {
        PkgItem::SubPkg(sub) => {
            let mut sp = new_package(sub, false);
            let path = format!("{pkg_name}::{}", sub.name);
            for item in &sub.items {
                apply_one_pkg_item(&mut sp, &path, item, meta, diags);
            }
            upsert_member(pkg, PackageMember::Package(sp));
        }
        PkgItem::Enum(d) => upsert_member(pkg, PackageMember::EnumDef(lower_enum(d))),
        PkgItem::AttrDef(d) => {
            upsert_member(
                pkg,
                PackageMember::AttributeDef(lower_attr_def(d, pkg_name, meta)),
            );
        }
        PkgItem::ConnectionDef(d) => {
            upsert_member(
                pkg,
                PackageMember::ConnectionDef(lower_conn_def(d, pkg_name, meta)),
            );
        }
        PkgItem::FlowDef(d) => {
            upsert_member(
                pkg,
                PackageMember::FlowDef(lower_flow_def(d, pkg_name, meta)),
            );
        }
        PkgItem::FlowUsage(d) => pkg
            .members
            .push(PackageMember::FlowUsage(lower_flow_usage(d))),
        PkgItem::PkgPartUsage(u) => {
            pkg.members
                .push(PackageMember::PartUsage(lower_one_part_usage(u)));
        }
        other => return apply_ext_spec_item(pkg, pkg_name, other, meta),
    }
    true
}

fn apply_ext_spec_item(
    pkg: &mut Package,
    pkg_name: &str,
    item: &PkgItem,
    meta: &mut ProgramMeta,
) -> bool {
    match item {
        PkgItem::Verify(d) => upsert_member(pkg, PackageMember::VerificationDef(lower_verify(d))),
        PkgItem::Analysis(d) => upsert_member(pkg, PackageMember::AnalysisDef(lower_analysis(d))),
        PkgItem::ViewDef(d) => upsert_member(pkg, PackageMember::ViewDef(lower_view_def(d))),
        PkgItem::ViewUsage(d) => upsert_member(pkg, PackageMember::ViewUsage(lower_view_usage(d))),
        PkgItem::MetadataDef(d) => {
            upsert_member(
                pkg,
                PackageMember::MetadataDef(lower_metadata_def(d, pkg_name, meta)),
            );
        }
        PkgItem::Alloc(from, to) => {
            pkg.members
                .push(PackageMember::Allocation(sysml_ir::AllocationUsage {
                    name: None,
                    from: from.clone(),
                    to: to.clone(),
                    doc: None,
                }))
        }
        _ => return false,
    }
    true
}

pub(crate) fn lower_one_part_usage(p: &PartUsageDecl) -> PartUsage {
    PartUsage {
        name: Some(p.name.clone()),
        type_names: vec![p.type_name.clone()],
        redefines: if p.redefines {
            vec![p.name.clone()]
        } else {
            vec![]
        },
        multiplicity: p.multiplicity.clone(),
        doc: p.doc.clone(),
        ..Default::default()
    }
}

pub(crate) fn lower_flow_usage(d: &FlowUsageDecl) -> FlowUsage {
    FlowUsage {
        name: d.name.clone(),
        type_name: d.type_name.clone(),
        item_type: d.item_type.clone(),
        from: d.from.clone(),
        to: d.to.clone(),
        ..Default::default()
    }
}

pub(crate) fn lower_binding(lhs: &str, rhs: &str) -> BindingUsage {
    BindingUsage {
        name: None,
        lhs: lhs.into(),
        rhs: rhs.into(),
    }
}

pub(crate) fn lower_portion(d: &PortionDecl) -> PortionUsage {
    PortionUsage {
        kind: if d.is_snapshot {
            PortionKind::Snapshot
        } else {
            PortionKind::Timeslice
        },
        is_then: false,
        name: d.name.clone(),
        type_names: vec![d.type_name.clone()],
        subsets: Vec::new(),
        redefines: Vec::new(),
        multiplicity: None,
        doc: d.doc.clone(),
        assert_constraints: Vec::new(),
        attributes: Vec::new(),
        parts: Vec::new(),
        performs: Vec::new(),
        portions: Vec::new(),
    }
}

fn lower_enum(d: &EnumDecl) -> EnumDef {
    EnumDef {
        name: d.name.clone(),
        doc: d.doc.clone(),
        variants: d.variants.clone(),
    }
}

fn lower_attr_def(d: &AttrDefDecl, pkg: &str, meta: &mut ProgramMeta) -> AttributeDef {
    AttributeDef {
        name: d.name.clone(),
        is_abstract: d.is_abstract,
        doc: d.doc.clone(),
        specializes: d.specializes.clone(),
        attributes: d
            .attrs
            .iter()
            .map(|a| lower_attr(a, pkg, &d.name, meta))
            .collect(),
    }
}

fn lower_conn_def(d: &ConnDefDecl, pkg: &str, meta: &mut ProgramMeta) -> ConnectionDef {
    ConnectionDef {
        name: d.name.clone(),
        is_abstract: d.is_abstract,
        doc: d.doc.clone(),
        specializes: d.specializes.clone(),
        ends: d
            .ends
            .iter()
            .map(|(n, ty)| ConnectionEndDecl {
                is_end: true,
                is_ref: false,
                kind_keyword: "part".into(),
                name: n.clone(),
                type_name: ty.clone(),
                multiplicity: None,
                subsets: Vec::new(),
            })
            .collect(),
        attributes: d
            .attrs
            .iter()
            .map(|a| lower_attr(a, pkg, &d.name, meta))
            .collect(),
    }
}

fn lower_flow_def(d: &FlowDefDecl, pkg: &str, meta: &mut ProgramMeta) -> FlowDef {
    FlowDef {
        name: d.name.clone(),
        is_abstract: d.is_abstract,
        specializes: d.specializes.clone(),
        doc: d.doc.clone(),
        attributes: d
            .attrs
            .iter()
            .map(|a| lower_attr(a, pkg, &d.name, meta))
            .collect(),
    }
}

fn lower_verify(d: &VerifyDecl) -> VerificationDef {
    VerificationDef {
        name: d.passes.name.clone(),
        doc: d.passes.doc.clone(),
        subject: d.passes.subject.as_deref().map(subject),
        pass_if: d.passes.requires.first().map(|e| {
            let e = crate::parse_util::normalize_bool_ops(e);
            condition(&e, d.passes.subject.as_ref())
        }),
        verifies: d
            .verifies
            .iter()
            .map(|(req, by)| VerifyStmt {
                requirement: req.clone(),
                by: by.clone(),
            })
            .collect(),
    }
}

fn lower_analysis(d: &AnalysisDecl) -> AnalysisDef {
    AnalysisDef {
        name: d.name.clone(),
        doc: d.doc.clone(),
        specializes: d.specializes.clone(),
        subject: d.subject.as_deref().map(subject),
        params: Vec::new(),
        assert_constraints: d
            .asserts
            .iter()
            .map(|e| crate::parse_util::normalize_bool_ops(e).into())
            .collect(),
    }
}

fn lower_view_def(d: &ViewDefDecl) -> ViewDef {
    ViewDef {
        name: d.name.clone(),
        is_abstract: d.is_abstract,
        doc: d.doc.clone(),
        specializes: d.specializes.clone(),
    }
}

fn lower_view_usage(d: &ViewUsageDecl) -> ViewUsage {
    ViewUsage {
        name: d.name.clone(),
        type_name: d.type_name.clone(),
        doc: d.doc.clone(),
    }
}

fn lower_metadata_def(d: &MetadataDefDecl, pkg: &str, meta: &mut ProgramMeta) -> MetadataDef {
    MetadataDef {
        name: d.name.clone(),
        is_abstract: d.is_abstract,
        doc: d.doc.clone(),
        attributes: d
            .attrs
            .iter()
            .map(|a| lower_attr(a, pkg, &d.name, meta))
            .collect(),
        short_name: None,
        specializes: d.specializes.clone(),
        base_type: None,
    }
}
