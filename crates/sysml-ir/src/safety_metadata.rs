//! The SysML library of the ISO 26262 metadata.

use crate::ir::*;

/// Normative SysML v2 `library package ISO26262Metadata` defining `@SafetyGoal`,
/// `@FMEA`, and `@AsilDecomposition` metadata definitions so models using ISO 26262
/// annotations validate with 0 errors and 0 warnings against Open-MBEE + OMG stdlib.
pub fn iso26262_metadata_package() -> Package {
    let attr = |name: &str, ty: &str| AttributeUsage {
        name: Some(name.to_string()),
        type_name: Some(ty.to_string()),
        ..Default::default()
    };
    Package {
        name: "ISO26262Metadata".to_string(),
        is_library: true,
        doc: Some("ISO 26262 functional safety metadata definitions (@SafetyGoal, @FMEA, @AsilDecomposition).".to_string()),
        comments: Vec::new(),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![
            PackageMember::MetadataDef(MetadataDef {
                name: "SafetyGoal".to_string(),
                doc: Some("ISO 26262-3 top-level safety goal metadata.".to_string()),
                attributes: vec![
                    attr("asil", "String"),
                    attr("safeState", "String"),
                    AttributeUsage {
                        multiplicity: Some(Multiplicity::new(Some("0"), "1")),
                        ..attr("fttiMs", "Integer")
                    },
                ], ..Default::default()
            }),
            PackageMember::MetadataDef(MetadataDef {
                name: "FMEA".to_string(),
                doc: Some("ISO 26262 / ARP4761 Failure Modes and Effects Analysis entry.".to_string()),
                attributes: vec![
                    attr("failureMode", "String"),
                    attr("effect", "String"),
                    attr("severity", "Integer"),
                    attr("occurrence", "Integer"),
                    attr("detection", "Integer"),
                    attr("rpn", "Integer"),
                    attr("asil", "String"),
                ], ..Default::default()
            }),
            PackageMember::MetadataDef(MetadataDef {
                name: "AsilDecomposition".to_string(),
                doc: Some("ISO 26262-9 Clause 5 verified ASIL decomposition witness.".to_string()),
                attributes: vec![
                    attr("goal", "String"),
                    attr("leftPart", "String"),
                    attr("leftAsil", "String"),
                    attr("rightPart", "String"),
                    attr("rightAsil", "String"),
                ], ..Default::default()
            }),
        ],
        ..Package::default()
    }
}
