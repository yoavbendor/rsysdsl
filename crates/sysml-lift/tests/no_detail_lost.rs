//! Every kind of element with every detail SysML allows on it: the detail comes back in the SysML that
//! we write, or the lifter says that it is not read. Nobody has to think of the combination first.

use sysml_lift::lift_sysml_units;

/// Where a member stands, and what it is written with up to its name.
const USAGES: &[(&str, &[&str])] = &[
    (
        "package P { @ }",
        &[
            "attribute", "part", "item", "port", "requirement", "calc", "analysis", "view", "connection",
            "allocation", "flow", "satisfy requirement", "ref part", "constraint", "concern", "use case",
        ],
    ),
    (
        "package P { part def H { @ } }",
        &[
            "attribute", "part", "item", "port", "in item", "requirement", "perform action", "exhibit state",
            "connection", "interface", "allocation", "flow", "binding", "action", "state", "ref", "enum",
            "constraint", "assert constraint", "satisfy requirement", "calc", "view", "snapshot", "timeslice",
            "occurrence", "individual part", "verify requirement",
        ],
    ),
    ("package P { part H { @ } }", &["attribute", "part", "item", "port", "requirement", "perform action", "connection", "flow", "snapshot"]),
    ("package P { item def H { @ } }", &["attribute", "part", "item", "ref"]),
    ("package P { port def H { @ } }", &["attribute", "in item", "out item", "inout item", "item", "in attribute", "port", "in", "out"]),
    ("package P { interface def H { @ } }", &["end", "end port", "attribute", "flow"]),
    ("package P { connection def H { @ } }", &["end", "end part", "attribute", "part", "ref part"]),
    ("package P { attribute def H { @ } }", &["attribute", "item"]),
    ("package P { flow def H { @ } }", &["attribute", "end item"]),
    ("package P { metadata def H { @ } }", &["attribute", "ref"]),
    ("package P { enum def H { @ } }", &["enum", "attribute"]),
    ("package P { action def H { @ } }", &["in", "out item", "inout part", "action", "attribute", "perform action", "state", "calc"]),
    ("package P { part def Q { perform action H { @ } } }", &["in", "action", "attribute"]),
    ("package P { state def H { @ } }", &["state", "entry action", "do action", "exit action", "in", "attribute"]),
    ("package P { state def Q { state H { @ } } }", &["state", "entry action", "do action", "exit action"]),
    ("package P { calc def H { @ 1.0 } }", &["in", "attribute", "out"]),
    ("package P { calc def H { @ } }", &["return"]),
    ("package P { requirement def H { @ } }", &["attribute", "subject", "requirement", "assume constraint", "require constraint", "actor", "stakeholder"]),
    ("package P { requirement H { @ } }", &["attribute", "subject", "requirement"]),
    ("package P { analysis def H { @ } }", &["in attribute", "subject", "attribute", "return", "in"]),
    ("package P { verification def H { @ } }", &["subject", "attribute", "action"]),
    ("package P { verification def Q { objective H { @ } } }", &["verify requirement"]),
    ("package P { part def V { part a; part b; } part def Q { part a; part b; connection H connect a to b { @ } } }", &["attribute", "end"]),
    ("package P { part def Q { attribute H { @ } } }", &["attribute"]),
    ("package P { part def Q { port H { @ } } }", &["attribute", "port", "in item"]),
];

/// After the name. `Lost` marks what must come back.
const DETAILS: &[&str] = &[
    "<Lost> n;",
    "Lost;",
    "n : Lost;",
    "n : A, Lost;",
    "n : A[7731];",
    "n[7731];",
    "n :> Lost;",
    "n :> a, Lost;",
    "n :>> Lost;",
    "n :>> a, Lost;",
    ":>> Lost;",
    ":> Lost;",
    ": Lost;",
    "n ::> Lost;",
    "n = 7731;",
    "n := 7731;",
    "n default 7731;",
    "n : A = 7731;",
    "n { doc /* Lost */ }",
    "n { comment /* Lost */ }",
    "n { comment Lost /* c */ }",
    "n { attribute Lost; }",
    "n { attribute m = 7731; }",
    "n { part Lost; }",
    "n { item Lost; }",
    "n { port Lost; }",
    "n { action Lost; }",
    "n { in Lost; }",
    "n { @Lost; }",
    "n { @A { Lost = 1; } }",
    "n { :>> Lost = 1; }",
    "n { :>> l = 7731; }",
    "n { private import Lost::*; }",
    "n { requirement Lost; }",
    "n { assert constraint { Lost > 1 } }",
    "n { ref Lost; }",
    "n { alias Lost for b; }",
];

#[derive(PartialEq)]
enum Outcome {
    NotSysml,
    Kept,
    Reported,
    Lost,
    /// It is there, and the lifter says that it is not.
    ReportedInVain,
}

fn outcome(text: &str) -> Outcome {
    let report = lift_sysml_units(&[("m.sysml".to_string(), text.to_string())]);
    if !report.parse_errors.is_empty() {
        return Outcome::NotSysml;
    }
    let written = sysml_emit::emit_model(&report.model);
    let value = [" default 7731", " := 7731", "7731"];
    let value = value.into_iter().find(|v| text.contains(v));
    let is_there = written.contains(value.unwrap_or("Lost"));
    let says_word = report.unsupported.iter().any(|u| u.kind == "word");
    match (is_there, report.unsupported.is_empty()) {
        (true, _) if says_word => Outcome::ReportedInVain,
        (true, _) => Outcome::Kept,
        (false, false) => Outcome::Reported,
        (false, true) => Outcome::Lost,
    }
}

#[test]
fn a_detail_comes_back_or_is_reported() {
    let (mut kept, mut wrong) = (0, Vec::new());
    for (place, kinds) in USAGES {
        for (kind, detail) in kinds
            .iter()
            .flat_map(|k| DETAILS.iter().map(move |d| (k, d)))
        {
            let text = place.replace('@', &format!("{kind} {detail}"));
            match outcome(&text) {
                Outcome::Kept => kept += 1,
                Outcome::Lost => wrong.push(format!("{text}  // lost")),
                Outcome::ReportedInVain => wrong.push(format!("{text}  // there, but reported")),
                Outcome::NotSysml | Outcome::Reported => {}
            }
        }
    }
    assert!(kept > 1000, "only {kept} combinations are kept");
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}
