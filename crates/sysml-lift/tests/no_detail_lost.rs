//! Every kind of element with every detail SysML allows on it: the detail comes back in the SysML that
//! we write, or the lifter says that it is not read. Nobody has to think of the combination first.

use std::collections::HashMap;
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
            "occurrence", "individual part", "verify requirement", "", "private attribute",
        ],
    ),
    ("package P { part H { @ } }", &["attribute", "part", "item", "port", "requirement", "perform action", "connection", "flow", "snapshot"]),
    ("package P { part Q { snapshot H { @ } } }", &["attribute", "part", "item", "snapshot", "perform action", "assert constraint", ""]),
    ("package P { item def H { @ } }", &["attribute", "part", "item", "ref"]),
    ("package P { port def H { @ } }", &["attribute", "in item", "out item", "inout item", "item", "in attribute", "port", "in", "out"]),
    ("package P { interface def H { @ } }", &["end", "end port", "end part", "attribute", "flow", "", "part", "port"]),
    ("package P { connection def H { @ } }", &["end", "end part", "attribute", "part", "ref part", ""]),
    ("package P { attribute def H { @ } }", &["attribute", "item"]),
    ("package P { flow def H { @ } }", &["attribute", "end item"]),
    ("package P { metadata def H { @ } }", &["attribute", "ref"]),
    ("package P { enum def H { @ } }", &["enum", "attribute"]),
    ("package P { action def H { @ } }", &["in", "out item", "inout part", "action", "attribute", "perform action", "state", "calc"]),
    ("package P { part def Q { perform action H { @ } } }", &["in", "action", "attribute"]),
    ("package P { state def H { @ } }", &["state", "entry action", "do action", "exit action", "in", "attribute", "in item", "", "action"]),
    ("package P { state def Q { state H { @ } } }", &["state", "entry action", "do action", "exit action"]),
    ("package P { calc def H { @ 1.0 } }", &["in", "attribute", "out"]),
    ("package P { calc def H { @ } }", &["return"]),
    ("package P { calc def Q; calc H : Q { @ 1.0 } }", &["in", "attribute", "out"]),
    ("package P { analysis def Q; analysis H : Q { @ } }", &["in attribute", "subject", "attribute", "return", "in", ""]),
    ("package P { requirement def H { @ } }", &["attribute", "subject", "requirement", "assume constraint", "require constraint", "actor", "stakeholder"]),
    ("package P { requirement H { @ } }", &["attribute", "subject", "requirement"]),
    ("package P { analysis def H { @ } }", &["in attribute", "subject", "attribute", "return", "in"]),
    ("package P { verification def H { @ } }", &["subject", "attribute", "action"]),
    ("package P { verification def Q { objective H { @ } } }", &["verify requirement"]),
    ("package P { part def V { part a; part b; } part def Q { part a; part b; connection H connect a to b { @ } } }", &["attribute", "end", ""]),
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
    "n { alias Lost for b; }",
];

/// What can stand before the kind (`~`) or after the name, and the word that must come back.
const WORDS: &[(&str, &str)] = &[
    ("private ~ n;", "private"),
    ("snapshot ~ n;", "snapshot"),
    ("timeslice ~ n;", "timeslice"),
    ("protected ~ n;", "protected"),
    ("abstract ~ n;", "abstract"),
    ("derived ~ n;", "derived"),
    ("constant ~ n;", "constant"),
    ("individual ~ n;", "individual"),
    ("ref ~ n;", "ref"),
    ("in ~ n;", "in"),
    ("#word ~ n;", "word"),
    ("end [0..1] ~ n;", "0"),
    ("end ~ n;", "end"),
    ("variation ~ n;", "variation"),
    ("variant ~ n;", "variant"),
    ("~ n : A[2] ordered;", "ordered"),
    ("~ n : A[2] nonunique;", "nonunique"),
    ("~ n[2] ordered;", "ordered"),
    ("~ n { ref part m; }", "ref"),
    ("~ n { ref m; }", "ref"),
    ("~ n crosses word.b;", "word"),
    ("~ n => word.b;", "word"),
];

/// The same for a definition. `~` is its kind.
const DEFINITION_WORDS: &[(&str, &str)] = &[
    ("private ~ def N;", "private"),
    ("protected ~ def N;", "protected"),
    ("abstract ~ def N;", "abstract"),
    ("variation ~ def N;", "variation"),
    ("individual ~ def N;", "individual"),
    ("#word ~ def N;", "word"),
    ("~ def <word> N;", "word"),
];

const DEFINITIONS: &[(&str, &[&str])] = &[(
    "package P { @ }",
    &[
        "part",
        "attribute",
        "item",
        "port",
        "interface",
        "connection",
        "flow",
        "metadata",
        "enum",
        "action",
        "state",
        "calc",
        "constraint",
        "requirement",
        "analysis",
        "verification",
        "view",
    ],
)];

#[derive(PartialEq, Debug)]
enum Outcome {
    NotSysml,
    Kept,
    Reported,
    Lost,
    /// It is there, and the lifter says that it is not.
    ReportedInVain,
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

/// How often each name, number and small word that says something is in `text`.
fn details(text: &str) -> HashMap<&str, usize> {
    let says = [
        "ordered",
        "nonunique",
        "variant",
        "snapshot",
        "timeslice",
        "end",
        "ref",
        "individual",
        "private",
    ];
    let is_name =
        |w: &str| w.len() == 1 || w.contains(|c: char| c.is_uppercase() || c.is_numeric());
    let mut out = HashMap::new();
    for word in words(text).filter(|w| is_name(w) || says.contains(w)) {
        *out.entry(word).or_default() += 1;
    }
    out
}

fn all_back(text: &str, written: &str) -> bool {
    let back = details(written);
    let is_back = |(word, n): (&str, usize)| back.get(word).is_some_and(|m| *m >= n);
    details(text).into_iter().all(is_back)
}

/// Whether every detail in `text` comes back.
fn outcome(text: &str) -> Outcome {
    let sign = [" default 7731", " := 7731"];
    let sign = sign.into_iter().find(|v| text.contains(v));
    outcome_of(text, |written| {
        all_back(text, written) && written.contains(sign.unwrap_or_default())
    })
}

fn outcome_of(text: &str, is_there: impl Fn(&str) -> bool) -> Outcome {
    let report = lift_sysml_units(&[("m.sysml".to_string(), text.to_string())]);
    if !report.parse_errors.is_empty() {
        return Outcome::NotSysml;
    }
    let is_there = is_there(&sysml_emit::emit_model(&report.model));
    let says_word = report.unsupported.iter().any(|u| u.kind == "word");
    match (is_there, report.unsupported.is_empty()) {
        (true, _) if says_word => Outcome::ReportedInVain,
        (true, _) => Outcome::Kept,
        (false, false) => Outcome::Reported,
        (false, true) => Outcome::Lost,
    }
}

/// Writes every kind of usage as each of `members` (`~` is the kind). At least `expected` must be kept.
fn check_details(members: &[String], expected: usize) {
    let (mut kept, mut wrong) = (0, Vec::new());
    for (place, kinds) in USAGES {
        for (kind, member) in kinds
            .iter()
            .flat_map(|k| members.iter().map(move |m| (k, m)))
        {
            let text = place.replace('@', &member.replace('~', kind));
            match outcome(&text) {
                Outcome::Kept => kept += 1,
                Outcome::NotSysml | Outcome::Reported => {}
                fault => wrong.push(format!("{text}  // {fault:?}")),
            }
        }
    }
    assert!(kept > expected, "only {kept} combinations are kept");
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn a_detail_comes_back_or_is_reported() {
    let members = DETAILS.iter().map(|d| format!("~ {d}"));
    check_details(&members.collect::<Vec<_>>(), 1000);
}

/// One detail can hide another: `require constraint n { .. }` was fine without a body.
#[test]
fn two_details_come_back_or_are_reported() {
    let heads = [
        "",
        " : Type",
        "[7731]",
        " ordered",
        " nonunique",
        " :> S",
        " :>> R",
        " ::> T",
        " = 5511",
    ];
    let bodies = [
        ";",
        " { doc /* D */ }",
        " { attribute x = 6611; }",
        " { :>> x = 6; }",
        " { in x = 4411; }",
        " { perform x; }",
        " { action x : X; }",
    ];
    let mut members = Vec::new();
    for (i, first) in heads.iter().enumerate() {
        for body in bodies {
            let both = heads[i..].iter().filter(|second| *second != first);
            members.extend(both.map(|second| format!("~ n{first}{second}{body}")));
        }
        for word in ["variant", "snapshot", "end", "ref", "individual", "private"] {
            members.push(format!("{word} ~ n{first};"));
        }
    }
    check_details(&members, 1000);
}

/// How often the word comes back, and where it goes wrong.
fn check_words(places: &[(&str, &[&str])], members: &[(&str, &str)]) -> (usize, Vec<String>) {
    let (mut kept, mut wrong) = (0, Vec::new());
    for (place, kinds) in places {
        let members = |kind| members.iter().map(move |m| (kind, m));
        for (kind, (member, word)) in kinds.iter().flat_map(members) {
            let count = |text: &str| words(text).filter(|w| w == word).count();
            let text = place.replace('@', &member.replace('~', kind));
            match outcome_of(&text, |written| {
                count(written) >= count(&text) && all_back(&text, written)
            }) {
                Outcome::Kept => kept += 1,
                Outcome::NotSysml | Outcome::Reported => {}
                fault => wrong.push(format!("{text}  // `{word}` {fault:?}")),
            }
        }
    }
    (kept, wrong)
}

#[test]
fn a_word_comes_back_or_is_reported() {
    let (kept, mut wrong) = check_words(USAGES, WORDS);
    let (kept_of_definitions, more) = check_words(DEFINITIONS, DEFINITION_WORDS);
    wrong.extend(more);
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    assert!(
        kept > 100 && kept_of_definitions > 10,
        "{kept}, {kept_of_definitions}"
    );
}

/// `:> x;` after a part says one more thing about the part. With anything else in it, it is a feature of
/// its own, and that must not get lost either.
#[test]
fn a_bare_subset_belongs_to_the_member_before() {
    let mut wrong = Vec::new();
    for before in [
        "part y",
        "item y",
        "requirement y",
        "connection y connect a to b",
    ] {
        for (statement, word) in [
            (":> x;", "x"),
            (":> x, Word;", "Word"),
            (":> x [7731];", "7731"),
            (":> x = 7731;", "7731"),
            (":> x :>> Word;", "Word"),
            (":> x : Word;", "Word"),
            (":> x ordered;", "ordered"),
            (":> x { doc /* Word */ }", "Word"),
            ("private :> x;", "private"),
            ("abstract :> x;", "abstract"),
            ("in :> x;", "in"),
            (":>> Word;", "Word"),
            (": Word;", "Word"),
            ("<Word> :> x;", "Word"),
        ] {
            let text = format!(
                "package P {{ part def Q {{ part a; part b; {before}; {statement} part last; }} }}"
            );
            let has = |written: &str| words(written).any(|w| w == word);
            match outcome_of(&text, has) {
                Outcome::Kept | Outcome::Reported => {}
                fault => wrong.push(format!("{text}  // `{word}` {fault:?}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
}
