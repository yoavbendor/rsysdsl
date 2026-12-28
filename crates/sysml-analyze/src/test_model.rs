//! Small model elements for the tests of this crate.

use sysml_ir::{AttributeUsage, BudgetRole, PackageMember, PartDef, PartUsage};

/// An attribute; an empty value or unit is none.
pub fn attr(name: &str, val: &str, unit: &str) -> AttributeUsage {
    AttributeUsage {
        name: Some(name.into()),
        value: (!val.is_empty()).then(|| val.into()),
        unit: (!unit.is_empty()).then(|| unit.into()),
        ..Default::default()
    }
}

pub fn role(name: &str, val: &str, unit: &str, role: BudgetRole) -> AttributeUsage {
    AttributeUsage {
        budget_role: Some(role),
        ..attr(name, val, unit)
    }
}

pub fn usage(name: &str, ty: &str) -> PartUsage {
    PartUsage {
        name: Some(name.into()),
        type_names: vec![ty.into()],
        ..Default::default()
    }
}

pub fn def(name: &str, attributes: Vec<AttributeUsage>) -> PackageMember {
    PackageMember::PartDef(PartDef {
        name: name.into(),
        attributes,
        ..Default::default()
    })
}
