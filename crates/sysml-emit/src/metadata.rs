//! What stands in the text as metadata: roles, safety entries, open points.

use sysml_ir::names::escape_qualified;
use sysml_ir::*;

use crate::text::{string, Text};

/// `@Risk { level = 2.0; }`
pub(crate) fn metadata(metadata: &[MetadataUsage], t: &mut Text) {
    for m in metadata {
        t.element(format!("@{}", escape_qualified(&m.type_name)), |t| {
            for (name, value) in &m.values {
                t.line(format!("{} = {value};", names::escape_sysml_name(name)));
            }
        });
    }
}

/// `@SysmlStdProductLine::PlElement { role = "feature"; requires = "FeatB"; }`
pub(crate) fn product_line_mark(mark: &Option<PlMark>, t: &mut Text) {
    let Some(m) = mark else { return };
    let mut body = format!("role = {};", string(m.role.as_str()));
    if let Some(module) = &m.variant_of {
        body += &format!(" variantOf = {};", string(module));
    }
    for (key, features) in [("requires", &m.requires), ("excludes", &m.excludes)] {
        if !features.is_empty() {
            body += &format!(" {key} = {};", string(&features.join(" ")));
        }
    }
    t.line(format!(
        "@{PRODUCT_LINE_PACKAGE}::{PL_ELEMENT_DEF} {{ {body} }}"
    ));
}

/// `@TbdMetadata::TBD { category = "..."; reason = "..."; owner = "..."; resolveBy = "..."; }`
pub(crate) fn tbd(marks: &[TbdMark], t: &mut Text) {
    for m in marks {
        t.block(
            format!("@{TBD_METADATA_PACKAGE}::{TBD_METADATA_DEF}"),
            |t| {
                t.line(format!("category = {};", string(m.kind.as_str())));
                t.line(format!("reason = {};", string(&m.reason)));
                if let Some(owner) = &m.owner {
                    t.line(format!("owner = {};", string(owner)));
                }
                t.line(format!("resolveBy = {};", string(m.resolve_by.as_str())));
            },
        );
    }
}

pub(crate) fn fmea(f: &FmeaEntry, t: &mut Text) {
    t.block("@FMEA", |t| {
        t.line(format!("failureMode = {};", string(&f.failure_mode)));
        t.line(format!("effect = {};", string(&f.effect)));
        t.line(format!("severity = {};", f.severity));
        t.line(format!("'occurrence' = {};", f.occurrence));
        t.line(format!("detection = {};", f.detection));
        t.line(format!("rpn = {};", f.rpn()));
        if let Some(asil) = &f.asil {
            t.line(format!("asil = {};", string(asil)));
        }
    });
}

pub(crate) fn asil_decomposition(d: &AsilDecompositionMeta, t: &mut Text) {
    t.block("@AsilDecomposition", |t| {
        for (key, value) in [
            ("goal", &d.goal),
            ("leftPart", &d.left_part),
            ("leftAsil", &d.left_asil),
            ("rightPart", &d.right_part),
            ("rightAsil", &d.right_asil),
        ] {
            t.line(format!("{key} = {};", string(value)));
        }
    });
}

pub(crate) fn rationale(text: &Option<String>, t: &mut Text) {
    if let Some(text) = text {
        t.block("@Rationale", |t| {
            t.line(format!("text = {};", string(text)))
        });
    }
}

pub(crate) fn safety_goal(goal: &Option<SafetyGoalMeta>, t: &mut Text) {
    let Some(goal) = goal else { return };
    t.block("@SafetyGoal", |t| {
        t.line(format!("asil = {};", string(&goal.asil)));
        t.line(format!("safeState = {};", string(&goal.safe_state)));
        if let Some(ftti) = goal.ftti_ms {
            t.line(format!("fttiMs = {ftti};"));
        }
    });
}
