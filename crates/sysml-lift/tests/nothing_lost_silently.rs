//! What the lifter cannot put into the model, it lists: nothing gets lost without a word.

use sysml_lift::{generate_rust_dsl_with_drops, lift_sysml_source, CodegenOptions};

/// Each source has a `Lost` that the model has no place for.
const LOSSES: &[(&str, &str)] = &[
    ("verification def", "verification def V { part Lost; }"),
    ("verification objective", "verification def V { objective { part Lost; } }"),
    ("attribute def", "attribute def A { part Lost; }"),
    ("port", "port def D; part def P { port p : D { part Lost; } }"),
    ("connection", "part def P { part a; part b; connection c connect a to b { part Lost; } }"),
    ("reference", "part def D; part def P { ref r : D { part Lost; } }"),
    ("item", "item def D; part def P { item i : D { part Lost; } }"),
    ("attribute", "part def P { attribute a { part Lost; } }"),
    ("binding", "part def P { part a; part b; bind a = b { part Lost; } }"),
    ("allocation", "part def P { part a; part b; allocate a to b { part Lost; } }"),
    ("satisfy", "requirement def R; part def P { satisfy requirement : R { part Lost; } }"),
    ("verify", "requirement def R; verification def V { objective { verify requirement : R { part Lost; } } }"),
    ("view", "view v { part Lost; }"),
    ("constraint", "requirement def R { require constraint { doc /* Lost */ 1 < 2 } }"),
    ("constraint by name", "constraint def Lost; requirement def R { require constraint c : Lost; }"),
    ("end", "port def D; interface def I { end a : D { part Lost; } }"),
    ("connection end", "part def D; connection def C { end part a : D { part Lost; } }"),
    ("enum value", "enum def E { enum a { part Lost; } }"),
    ("parameter", "action def A { in x : Real { part Lost; } }"),
    ("calc parameter", "calc def C { in x : Real { part Lost; } return : Real; }"),
    ("third end", "part def P { part a; part b; part Lost; connection connect (a, b, Lost.x); }"),
    ("dependency", "part def A; part def B; part def P { dependency from A to B, Lost; }"),
    ("nested attribute", "part def P { attribute a { attribute b { part Lost; } } }"),
    ("attribute of a connection", "connection def C { attribute x = Lost; }"),
    ("metadata", "metadata def D; part def P { @D { part Lost; } }"),
    ("metadata with a name", "metadata def D; part def P { @Lost : D; }"),
    ("metadata about", "metadata def D; part def P { part a; part Lost; @D about Lost; }"),
    ("view def", "view def V { part Lost; }"),
    ("subject", "part def D; requirement def R { subject s : D { part Lost; } }"),
];

#[test]
fn what_is_not_lifted_is_listed() {
    let silent: Vec<&str> = LOSSES
        .iter()
        .filter(|(_, member)| {
            let report = lift_sysml_source("m.sysml", &format!("package M {{ {member} }}"));
            assert!(
                report.parse_errors.is_empty(),
                "{member}: {:?}",
                report.parse_errors
            );
            let written = sysml_emit::emit_model(&report.model);
            let is_kept = written.matches("Lost").count() == member.matches("Lost").count();
            !is_kept && report.unsupported.is_empty()
        })
        .map(|(place, _)| *place)
        .collect();
    assert!(silent.is_empty(), "lost without a word in: {silent:?}");
}

/// Rust has one type of a name in a module: the second definition is reported, not just left out.
#[test]
fn a_second_definition_of_a_rust_name_is_reported() {
    let source = "package M { part def 'Oil Pump'; part def OilPump { attribute a; } }";
    let report = lift_sysml_source("m.sysml", source);
    let (_, dropped) = generate_rust_dsl_with_drops(&report.model, &CodegenOptions::default());
    let names: Vec<_> = dropped
        .iter()
        .map(|d| (d.kind.as_str(), d.name.as_str()))
        .collect();
    assert_eq!(names, [("part_def", "OilPump")]);
}

/// What is lifted is written again in full, and the text can be read.
#[test]
fn what_is_lifted_is_written() {
    for member in [
        "attribute a : Real; analysis def A { in p : Real[0..*] :> a, b; }",
        "attribute a : Real; calc def C { in p : Real[0..*] :> a; return r : Real :> a = p; }",
        "calc def C { in p : Real; }",
    ] {
        let unit = |text: String| [("m.sysml".to_string(), text)];
        let source = unit(format!("package M {{ {member} }}"));
        let model = sysml_lift::lift_sysml_units(&source).model;
        let written = unit(sysml_emit::emit_model(&model));
        let diff = sysml_lift::compare_sysml_roundtrip(&source, &written);
        let fields: Vec<_> = diff.categories.iter().flat_map(|c| &c.missing).collect();
        assert!(diff.fidelity_ok, "{fields:#?}\n{}", written[0].1);
    }
}
