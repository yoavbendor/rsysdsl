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
            "allocation", "flow", "satisfy requirement", "not satisfy requirement", "#derivation connection", "ref part", "constraint", "concern", "use case",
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
    ("package P { requirement def H { @ } }", &["attribute", "subject", "requirement", "assume constraint", "require constraint", "actor", "stakeholder", "frame concern"]),
    ("package P { requirement H { @ } }", &["attribute", "subject", "requirement"]),
    ("package P { analysis def H { @ } }", &["in attribute", "subject", "attribute", "return", "in"]),
    ("package P { verification def H { @ } }", &["subject", "attribute", "action", "return"]),
    ("package P { #derivation connection H { @ } }", &["end #original", "end #derive", "end", "attribute"]),
    ("package P { verification def Q { objective H { @ } } }", &["verify requirement"]),
    ("package P { part def V { part a; part b; } part def Q { part a; part b; connection H connect a to b { @ } } }", &["attribute", "end", ""]),
    ("package P { part def Q { attribute H { @ } } }", &["attribute"]),
    ("package P { part def Q { metadata D { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { item H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { item def Q { attribute H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { ref part H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { ref H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { exhibit state H { @ } } }", &["", "attribute", "in", "action", "perform action", "state"]),
    ("package P { part def Q { action H { @ } } }", &["", "attribute", "in", "action", "perform action", "state"]),
    ("package P { part def Q { state H { @ } } }", &["", "attribute", "in", "action", "perform action", "state"]),
    ("package P { part def Q { interface H connect H to H { @ } } }", &["", "end", "attribute", "part", "ref"]),
    ("package P { part def Q { flow H from H to H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { allocate H to H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { assert constraint { @ 1 > 2 } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { variant part H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { satisfy requirement : H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { view H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { part def Q { calc H { @ 1 } } }", &["", "attribute", "in", "return"]),
    ("package P { action def Q { action H { @ } } }", &["", "attribute", "in", "action", "perform action", "state"]),
    ("package P { action def Q { perform action H { @ } } }", &["", "attribute", "in", "action", "perform action", "state"]),
    ("package P { action def Q { if true { @ } } }", &["", "attribute", "in", "action", "perform action", "state"]),
    ("package P { action def Q { while true { @ } } }", &["", "attribute", "in", "action", "perform action", "state"]),
    ("package P { action def Q { in H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { state def Q { entry action H { @ } } }", &["", "attribute", "in", "action", "perform action", "state"]),
    ("package P { state def Q { state H; transition first H do action H { @ } then H; } }", &["", "attribute", "in", "action", "perform action", "state"]),
    ("package P { attribute def Q { attribute H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { enum def Q { enum H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { constraint def H { @ 1 > 2 } }", &["", "attribute", "in"]),
    ("package P { calc def Q { return H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { requirement def Q { subject H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { requirement def Q { require constraint { @ 1 > 2 } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { requirement def Q { attribute H { @ } } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { requirement def Q { requirement H { @ } } }", &["", "attribute", "subject", "requirement", "require constraint", "actor"]),
    ("package P { verification def Q { objective { @ } } }", &["verify requirement", "attribute", "requirement"]),
    ("package P { view def H { @ } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { allocation def H { @ } }", &["end", "end part", "attribute", ""]),
    ("package P { occurrence def H { @ } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { concern def H { @ } }", &["", "attribute", "part", "ref", "in", "item", "stakeholder", "actor", "subject", "frame concern"]),
    ("package P { use case def H { @ } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { viewpoint def H { @ } }", &["", "attribute", "part", "ref", "in", "item"]),
    ("package P { package H { @ } }", &["", "attribute", "part", "ref", "in", "item"]),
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
        "not",
        "all",
        "in",
        "refinement",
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
        " { doc /* D */ }",
        " { attribute x = 6611; }",
        " { :>> x = 6; }",
        " { in x = 4411; }",
        " { perform x; }",
        " { action x : X; }",
    ];
    let words = ["variant", "snapshot", "end", "ref", "individual", "private"];
    let mut members = Vec::new();
    for (i, first) in heads.iter().enumerate() {
        members.extend(
            heads[i + 1..]
                .iter()
                .map(|second| format!("~ n{first}{second};")),
        );
        members.extend(bodies.iter().map(|body| format!("~ n{first}{body}")));
        members.extend(words.iter().map(|word| format!("{word} ~ n{first};")));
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

/// Statements that are more than a declaration: each capital letter, number and small word must come back
/// or be reported.
const STATEMENTS: &[(&str, &[&str])] = &[
    (
        "package P { verification def Q { @ } }",
        &[
            "objective : T;",
            "objective O : T { }",
            "objective { verify requirement : T; }",
            "objective { verify X : T; }",
        ],
    ),
    (
        "package P { requirement def Q { @ } }",
        &[
            "require constraint { X > 1 }",
            "require constraint C { X > 1 }",
            "require constraint : T { X > 1 }",
            "assume constraint : T { X > 1 }",
        ],
    ),
    (
        "package P { part def Q { @ } }",
        &[
            "assert constraint : T { X > 1 }",
            "satisfy requirement : T;",
            "satisfy X : T;",
        ],
    ),
    (
        "package P { action def Q { @ } }",
        &[
            "if true { doc /* D */ }",
            "if true { comment /* D */ }",
            "if true { action z; } else { doc /* D */ }",
            "if true { action z; } else if z { doc /* D */ }",
            "while true { doc /* D */ }",
            "loop { doc /* D */ } until 1 > 2;",
            "for i in y { doc /* D */ }",
            "for i : T in y { action z; }",
            "for i : T[7731] in y { action z; }",
            "assign x := 1 { doc /* D */ }",
            "assign x := 1 { attribute A; }",
            "fork F { doc /* D */ }",
            "fork F : T;",
            "merge M :> N;",
            "decide D;",
            "join J[7731];",
            "accept X { doc /* D */ }",
            "accept X { attribute A; }",
            "accept x : X[7731];",
            "accept x : X :> Y;",
            "accept x :> Y;",
            "accept x : X, Y;",
            "accept <N> x : X;",
            "accept x = Y;",
            "accept N after 5;",
            "accept X via Y;",
            "send X to Y { attribute A; }",
            "send X via Y to Z;",
            "send { in payload = X; }",
            "action S accept X;",
            "action S : T accept X;",
            "action S send X to Y;",
            "action S assign x := 1;",
            "action S while true { action z; }",
            "action S if true { action z; }",
            "action S terminate X;",
            "terminate X;",
            "succession S first A then B;",
            "succession S : T first A then B;",
            "first A then B { doc /* D */ }",
            "first [7731] A then B;",
            "first A then [7731] B;",
            "first A if X then B;",
            "succession flow F from A.X to B.Y;",
            "succession flow of X from A.X to B.Y;",
            "flow of X from A.X to B.Y;",
            "bind A = B;",
            "action A; then B { doc /* D */ }",
            "action A; then action B[7731] : T { in X = 1; }",
            "first A;",
            "if X then B;",
            "else B;",
            "attribute A : T = 1 { doc /* D */ }",
            "attribute A : T[7731] = 1;",
            "attribute A : T, U = 1;",
            "action A : T, U;",
            "action A = B;",
            "perform A.B;",
            "perform action A ::> B;",
        ],
    ),
    (
        "package P { state def Q { state a; state b; @ } }",
        &[
            "transition T first a then b { doc /* D */ }",
            "transition T first a then b { comment /* D */ }",
            "transition T first a then b { attribute A; }",
            "transition T : A first a then b;",
            "transition T[7731] first a then b;",
            "transition T :> A first a then b;",
            "transition T first a then [7731] b;",
            "transition T first a accept x : X then b;",
            "transition T first a accept x : X[7731] then b;",
            "transition T first a accept x : X :> Y then b;",
            "transition T first a accept X via Y then b;",
            "transition T first a accept N after 5 then b;",
            "transition T first a accept when X > 1 then b;",
            "transition T first a if X then b;",
            "transition T first a do action A : B, C then b;",
            "transition T first a do action A = B then b;",
            "transition T first a do A.B then b;",
            "transition T first a do send X to Y then b;",
            "transition T first a do send X to Y { doc /* D */ } then b;",
            "transition T first a do action A send X to Y then b;",
            "transition T first a do assign X := 1 then b;",
            "accept X then b;",
            "entry; then A;",
            "entry A { doc /* D */ }",
            "entry A.B;",
            "do send X to Y;",
            "do send X to Y { doc /* D */ }",
            "do action A send X to Y;",
            "exit action A : B { in x = 1; }",
            "do action A : B, C;",
            "do action A = B;",
            "do assign X := 1;",
            "state A parallel { state B; }",
            "state A : B { state C; }",
            "succession S first A then B;",
        ],
    ),
    (
        "package P { part def Q { @ } }",
        &[
            "assert not constraint { X > 1 }",
            "assert constraint C { X > 1 }",
            "assert not satisfy requirement R;",
            "not satisfy requirement : R;",
            "not satisfy R by B;",
            "assert satisfy R by B;",
            "bind A = B;",
            "bind [7731] A = B;",
            "bind A = [7731] B;",
            "binding N : T bind A = B;",
            "binding N bind A = B;",
            "message M of X from A to B;",
            "flow F of x : X from A.B to C.D;",
            "flow F of x : X[7731] from A.B to C.D;",
            "flow F : T from A.B to C.D;",
            "flow A.B to C.D;",
            "succession flow F from A.B to C.D;",
            "first A then B;",
            "connect A to B;",
            "connect [7731] A to B;",
            "connect X ::> A to Y ::> B;",
            "connection C : T connect A to B;",
            "connection C : T, U connect A to B;",
            "connection : T connect (A, B, C);",
            "interface I : T connect A.X to B.Y;",
            "interface A.X to B.Y;",
            "interface I : T connect [7731] A.X to B.Y;",
            "allocate A to B;",
            "allocation N : T allocate A to B;",
            "allocation N allocate (A, B, C);",
            "perform A.B;",
            "perform action A ::> B;",
            "perform A.B { in X = 1; }",
            "exhibit A.B;",
            "exhibit state A ::> B;",
            "exhibit state A : B parallel { state C; }",
            "expose A::*;",
            "dependency N from A to B;",
            "dependency A to B;",
            "#refinement dependency A to B;",
            "#refinement #Meta dependency A to B;",
            "#refinement dependency N from A to B;",
            "#refinement dependency A to B, C;",
            "#refinement dependency A, C to B;",
            "dependency A to B, C;",
        ],
    ),
    (
        "package P { @ }",
        &[
            "satisfy requirement R by B;",
            "not satisfy R by B;",
            "assert not satisfy R by B;",
            "allocate A to B;",
            "allocation N : T allocate A to B;",
            "connection C : T connect A to B;",
            "flow A.B to C.D;",
            "dependency N from A to B;",
            "dependency A to B;",
            "#refinement dependency A to B;",
            "#refinement #Meta dependency A to B;",
            "#refinement dependency N from A to B;",
            "dependency A to B { doc /* D */ }",
            "alias A for B;",
            "alias <A> C for B;",
            "import A::*;",
            "public import A::B;",
            "import A::**;",
            "import A::B::**;",
            "import all A::*;",
            "import A::*[X > 1];",
            "filter X;",
            "comment C about A /* D */",
            "comment C locale \"L\" /* D */",
            "doc N /* D */",
            "doc <N> /* D */",
            "language \"L\" /* D */",
            "rep R language \"L\" /* D */",
            "part def A :> B, C;",
            "part def A specializes B { }",
            "calc def C { in x : R; x + 1 }",
            "calc def C { return : R = X; }",
            "calc def C { return N : R[7731] = X; }",
            "constraint def C { in x : R; x > 1 }",
            "enum def E { A; B; }",
            "enum def E { A = 1; B = 2; }",
            "enum def E :> T { enum A; }",
            "enum def E { A { doc /* D */ } }",
            "library package L { part def A; }",
            "standard library package L { part def A; }",
            "package <S> N;",
            "individual def I :> A;",
            "occurrence def O;",
            "attribute def A :> B { attribute c : C; }",
        ],
    ),
];

#[test]
fn a_statement_comes_back_or_is_reported() {
    let (mut kept, mut wrong, mut not_sysml) = (0, Vec::new(), Vec::new());
    for (place, statement) in STATEMENTS
        .iter()
        .flat_map(|(place, list)| list.iter().map(move |s| (place, s)))
    {
        let text = place.replace('@', statement);
        match outcome(&text) {
            Outcome::Kept => kept += 1,
            Outcome::Reported => {}
            Outcome::NotSysml => not_sysml.push(text),
            fault => wrong.push(format!("{text}  // {fault:?}")),
        }
    }
    assert!(wrong.is_empty(), "{}:\n{}", wrong.len(), wrong.join("\n"));
    assert!(not_sysml.is_empty(), "not SysML:\n{}", not_sysml.join("\n"));
    assert!(kept > 60, "only {kept} statements are kept");
}
