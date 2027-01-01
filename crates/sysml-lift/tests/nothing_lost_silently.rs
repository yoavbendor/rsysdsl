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
    ("end of a chain", "part def P; connection def C { end [1] part Lost : P; end part b : P; }"),
    ("one end", "part def P { connection { end a ::> Lost; } }"),
    ("allocation doc", "part def P { part a; part b; allocate a to b { doc /* Lost */ } }"),
    ("allocation doc in a package", "part a; part b; allocate a to b { doc /* Lost */ }"),
    ("satisfy value", "requirement def R { attribute v; } part b; satisfy requirement : R by b { attribute :>> v = Lost; }"),
    ("satisfy value in short", "requirement def R { attribute v; } part b; satisfy requirement : R by b { :>> v = Lost; }"),
    ("verification subject", "part def Lost; verification def V { subject s : Lost; }"),
    ("requirement in a part", "requirement def R; part def P { requirement Lost : R { doc /* Lost */ } }"),
    ("exhibit doc", "state def S; part def P { exhibit state s : S { doc /* Lost */ } }"),
    ("name of an end", "part def P { part a; part b; connection connect Lost ::> a to b; }"),
    ("nested attribute", "part def P { attribute a { attribute b { part Lost; } } }"),
    ("attribute of a connection", "connection def C { attribute x = Lost; }"),
    ("metadata", "metadata def D; part def P { @D { part Lost; } }"),
    ("metadata with a name", "metadata def D; part def P { @Lost : D; }"),
    ("metadata about", "metadata def D; part def P { part a; part Lost; @D about Lost; }"),
    ("view def", "view def V { part Lost; }"),
    ("flow def", "flow def F { part Lost; }"),
    ("metadata def", "metadata def M { part Lost; }"),
    ("interface def", "interface def I { part Lost; }"),
    ("item def", "item def I { port Lost; }"),
    ("calc def", "calc def C { part Lost; }"),
    ("subject", "part def D; requirement def R { subject s : D { part Lost; } }"),
];

/// Each member has words that the model may have no place for.
const WORDS: &[(&str, &str)] = &[
    (
        "ordered",
        "part def D; part def P { part a[2] ordered : D; }",
    ),
    (
        "nonunique",
        "part def D; part def P { part a[2] nonunique : D; }",
    ),
    ("ordered", "part def P { attribute a[2] ordered : Real; }"),
    (
        "nonunique",
        "part def P { attribute a[2] nonunique : Real; }",
    ),
    (
        "ordered",
        "item def I; part def P { item a[2] ordered : I; }",
    ),
    (
        "ordered",
        "port def I; part def P { port a[2] ordered : I; }",
    ),
    ("derived", "part def P { derived attribute a : Real; }"),
    ("constant", "part def P { constant attribute a : Real; }"),
    ("abstract", "part def P { abstract attribute a : Real; }"),
    (
        "abstract",
        "part def D; part def P { abstract part a : D; }",
    ),
    (
        "abstract",
        "port def D; part def P { abstract port a : D; }",
    ),
    ("abstract", "abstract item def P;"),
    ("abstract", "abstract attribute def P;"),
    ("abstract", "abstract calc def P;"),
    ("abstract", "abstract analysis def P;"),
    ("abstract", "abstract verification def P;"),
    ("abstract", "abstract metadata def P;"),
    ("abstract", "abstract view def P;"),
    (
        "ordered",
        "part def F; state def S { ref part target : F ordered; }",
    ),
    ("abstract", "abstract state def P;"),
    ("abstract", "abstract connection def P;"),
    ("abstract", "abstract requirement def P;"),
    ("abstract", "requirement def R; abstract requirement r : R;"),
    ("individual", "individual item def P;"),
    ("individual", "individual part def P;"),
    ("ref", "part def P { ref attribute a : Real; }"),
    ("ref", "item def I; part def P { ref item a : I; }"),
    ("ref", "port def I; part def P { ref port a : I; }"),
    ("in", "part def D; part def P { in part a : D; }"),
    ("out", "port def D; part def P { out port a : D; }"),
    ("in", "part def P { in attribute a : Real; }"),
    ("private", "part def D; part def P { private part a : D; }"),
    ("protected", "part def P { protected attribute a : Real; }"),
    ("private", "private part def P;"),
    (
        "private",
        "part def P { attribute a { private attribute b : Real; } }",
    ),
    ("short", "part def <short> P;"),
    ("short", "part def P { part <short> a; }"),
    ("short", "part def P { port <short> a; }"),
    ("short", "part def P { attribute <short> a; }"),
    ("short", "item def <short> P;"),
    ("short", "port def <short> P;"),
    ("short", "attribute def <short> P;"),
    ("short", "action def <short> P;"),
    ("short", "state def <short> P;"),
    ("short", "calc def <short> P;"),
    ("short", "enum def <short> P;"),
    ("short", "enum def P { enum <short> a; }"),
    ("short", "interface def <short> P;"),
    ("short", "verification def <short> P;"),
    ("short", "requirement def R; requirement <short> r : R;"),
    (
        "crosses",
        "part def D; connection def C { end a : D crosses b.c; end b : D; }",
    ),
    ("all", "part def D; private import all D::*;"),
    ("default", "part def P { attribute a : Real default 2.0; }"),
    (
        "cardinality",
        "part def P { part a; part b; connection connect [3] a to b; }",
    ),
    ("about", "comment about D /* text */ part def D;"),
    ("name", "state def S { comment note /* text */ }"),
    ("terminate", "action def A { terminate; }"),
    ("parallel", "state def S parallel { state a; state b; }"),
    (
        "assume",
        "requirement def R { assume constraint { 1 < 2 } }",
    ),
    ("concern", "concern def C;"),
    ("frame", "concern c; requirement def R { frame c; }"),
    ("actor", "part def D; requirement def R { actor a : D; }"),
    (
        "stakeholder",
        "part def D; requirement def R { stakeholder a : D; }",
    ),
    ("expose", "part def D; view v { expose D; }"),
    ("render", "rendering r; view v { render r; }"),
    ("alias", "part def D; alias E for D;"),
    ("variation", "variation part def D { variant part a; }"),
    ("language", "part def D { language \"x\" /* text */ }"),
    ("locale", "part def D { doc locale \"en\" /* text */ }"),
    (
        "message",
        "part def P { part a; part b; message m from a to b; }",
    ),
];

/// A word such as `ordered` is written again, or it is on the list of what was not read.
#[test]
fn no_word_is_dropped_silently() {
    let is_silent = |(word, member): &&(&str, &str)| {
        let report = lift_sysml_source("m.sysml", &format!("package M {{ {member} }}"));
        let errors = &report.parse_errors;
        assert!(errors.is_empty(), "{member}: {errors:?}");
        let written = sysml_emit::emit_model(&report.model);
        let mut words = written.split(|c: char| !c.is_alphanumeric());
        !words.any(|w| w == *word) && report.unsupported.is_empty()
    };
    let silent: Vec<_> = WORDS.iter().filter(is_silent).collect();
    assert!(silent.is_empty(), "lost without a word: {silent:#?}");
}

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

/// A part where only attributes have a place is not read as an attribute.
#[test]
fn a_part_does_not_become_an_attribute() {
    for kind in ["flow", "attribute", "item", "port", "interface", "metadata"] {
        let text = format!("package M {{ {kind} def D {{ part p; }} }}");
        let report = lift_sysml_source("m.sysml", &text);
        assert_eq!(
            report.unsupported.len(),
            1,
            "{kind}: {:?}",
            report.unsupported
        );
        let written = sysml_emit::emit_model(&report.model);
        assert!(!written.contains(" p;"), "{written}");
    }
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
        "action def A { in p : Real[0..*] default 1.0 [s] { doc /* Text. */ } inout q :> p = 2; }",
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

/// `-1 [ms]` is a number and its unit, as `1 [ms]` is. A sum is neither.
#[test]
fn a_negative_number_keeps_its_unit() {
    for (value, expected) in [
        ("1 [ms]", ("1", Some("ms"))),
        ("-1 [ms]", ("-1", Some("ms"))),
        ("-40.5 [degC]", ("-40.5", Some("degC"))),
        ("(a + b) [ms]", ("a + b", Some("ms"))),
        ("-(a + b) [ms]", ("-(a + b) [ms]", None)),
        ("1 [ms] + 2 [s]", ("1 [ms] + 2 [s]", None)),
        ("5 [m^-1]", ("5", Some("m^-1"))),
        ("5 ['a b']", ("5", Some("a b"))),
        ("5 ['a::b']", ("5", Some("'a::b'"))),
        ("5 [\"m\"]", ("5 [\"m\"]", None)),
        ("5 [m * f(2)]", ("5 [m * f(2)]", None)),
    ] {
        let x = &part_def(&format!("attribute x = {value};")).attributes[0];
        let found = (x.value.as_deref().unwrap(), x.unit.as_deref());
        assert_eq!(found, expected, "{value}");
    }
}

/// The part definition with these members.
fn part_def(members: &str) -> sysml_ir::PartDef {
    let text = format!("package P {{ part def D {{ {members} }} }}");
    let mut report = sysml_lift::lift_sysml_units(&[("m.sysml".into(), text)]);
    match report.model.packages[0].members.remove(0) {
        sysml_ir::PackageMember::PartDef(d) => d,
        other => panic!("{other:?}"),
    }
}

/// An attribute with a name that our metadata has too is still an attribute.
#[test]
fn only_metadata_is_read_as_metadata() {
    let outer = |inner: &str| part_def(&format!("attribute a {{ {inner} }}")).attributes[0].clone();
    let role = "Role { role = \"mass\"; aggregate = true; }";
    let unit = "Unit { symbol = \"kg\"; }";

    let a = outer(&format!("@Budget{role} @{unit}"));
    assert_eq!(a.budget_role, Some(sysml_ir::BudgetRole::Mass));
    assert_eq!((a.budget_aggregate, a.unit.as_deref()), (true, Some("kg")));

    let a = outer(&format!("attribute r : Budget{role} attribute u : {unit}"));
    assert_eq!(a.budget_role, None);
    assert_eq!((a.budget_aggregate, a.unit.as_deref()), (false, None));
}

/// The name of a performed action, its type and what it means stand in the action, not in its details.
#[test]
fn a_performed_action_has_details_only_with_more_in_it() {
    for (action, has_details) in [
        ("perform action a;", false),
        ("perform action a : A;", false),
        ("perform act;", false),
        ("perform action :>> a;", false),
        ("perform action a { in x = 1; }", true),
    ] {
        let performed = &part_def(action).performs[0];
        assert_eq!(performed.detail.is_some(), has_details, "{action}");
    }
}

/// `end a ::> b;` is the end of a connection. Anything more than that isn't: it is listed.
#[test]
fn only_an_end_is_read_as_an_end() {
    for (member, targets) in [
        ("end one ::> a; end two ::> b;", vec!["a", "b"]),
        ("ref one ::> a; ref two ::> b;", vec![]),
        ("end part one ::> a; end part two ::> b;", vec![]),
        (
            "end one ::> a { doc /* Text. */ } end two ::> b { doc /* Text. */ }",
            vec![],
        ),
    ] {
        let connections = part_def(&format!("connection c {{ {member} }}")).connections;
        let c = &connections[0];
        let found: Vec<_> = c.from.iter().chain(&c.to).collect();
        assert_eq!(found, targets, "{member}");
    }
}

/// Definitions with everything that the model has a place for in them, as they are written again.
const COMPLETE: &[&str] = &[
    "part def D { attribute a = '3.3 V'.x + 'b::c'.y; part '3.3 V' : P; perform '3.3 V'.go; connection connect '3.3 V'.x to L::'b::c'.'y.z'; bind '3.3 V'.x = b.y; allocate '3.3 V' to b; }",
    "part def D :> 'Rail 3.3' { attribute :>> 'a.1' = 2; part a : 'Rail 3.3' :> 'x.y'; port :>> 'p.1'; port :>> 'p.2' : Q; out item :>> 'i.1'; }",
    "state def D { entry; then 'v 1.0'; state 'v 1.0'; state b; transition first 'v 1.0' then b; }",
    "action def D { first 'v 1.0'; then 'v 2.0'; first 'v 2.0' then done; action 'v 1.0'; action 'v 2.0'; }",
    "part def D { attribute a [3]; attribute b = 5 [1]; attribute c = 5 [L::x/s]; attribute d = 5 [bit^2/s]; attribute e = 5 [1/s]; }",
    "part def D { satisfy requirement : R { attribute :>> m = 5 [kg]; attribute :>> t = (D::a + D::b) ['my unit']; attribute :>> n; } }",
    "requirement def D { assume constraint { x < 3 } require constraint { x = 3; } }",
    "calc def D { @LawMetadata::RateOf { feature = \"P::x\"; } in x : Real; return : Real = x; }",
    "part def D { @FMEA { failureMode = \"stuck\"; effect = \"hot\"; severity = 2; 'occurrence' = 3; detection = 4; rpn = 24; asil = \"B\"; } }",
    "part def D { @AsilDecomposition { goal = \"G\"; leftPart = \"a\"; leftAsil = \"B\"; rightPart = \"b\"; rightAsil = \"C\"; } }",
    "part def D { ref a : P; ref part b : P; part c : P; }",
    "abstract port def D :> A { doc /* Text. */ TBD in item i : I; attribute x : Real; }",
    "abstract interface def D :> A { doc /* Text. */ TBD attribute x : Real; end a[2] : P; end b : ~P; }",
    "abstract connection def D :> A { doc /* Text. */ end part a : P[2]; end part b : Q; attribute x : Real; }",
    "abstract item def D :> A { doc /* Text. */ TBD attribute x : Real; }",
    "enum def D { doc /* Text. */ enum a; enum b; }",
    "abstract attribute def D :> A { doc /* Text. */ attribute x : Real; }",
    "abstract state def D :> A { doc /* Text. */ TBD ref part target : P; entry; then a; state a; }",
    "state def D { state target : P; }",
    "requirement def <'R-1'> D { doc /* Text. */ #refinement dependency D to E; }",
    "abstract flow def D :> A { doc /* Text. */ attribute x : Real; }",
    "abstract view def D :> A { doc /* Text. */ }",
    "abstract metadata def D :> A { doc /* Text. */ attribute x : Real; }",
    "verification def D { doc /* Text. */ subject s : P; objective { verify requirement : R; } }",
    "calc def <'C-1'> D { doc /* Text. */ in x : Real; return y : Real = x * 2; }",
    "abstract action def D :> A { in x : Real; out y : Real; doc /* Text. */ action a; }",
    "action def D { in x : Real[2] ordered := 3.0 [s] { doc /* Text. */ } private in <s> y :> x default 2; out :>> z = 1; }",
    "connection def D { end requirement a : P; end port b : P; end item c : P; end occurrence d : P; end e : P; }",
    "analysis def D { doc /* Text. */ subject s : P; in x : Real; y : Real; assert constraint { x > y } }",
    "verification def D { objective { verify requirement : R; } }",
    "part def D { attribute a = 5 ['my unit'/h]; attribute b = 2 ['a b'/'c d']; attribute c = 2 ['x::y']; attribute d = 2 [L::x]; attribute e = 2 [bit/s]; }",
    "part def D { part p : P { doc /* Text. */ comment /* Note. */ TBD item i : I; perform action a : A; bind x = y; allocate x to y; } }",
    "part def D { part p : P { connection c : C connect a to b; flow of I from a.x to b.y; requirement r : R; } }",
    "part def D { attribute a : Real { doc /* Text. */ } port p : P { doc /* Text. */ } item i : I { doc /* Text. */ } }",
    "part def D { flow f : F of I from a.x to b.y { doc /* Text. */ attribute x : Real; } allocate a to b { doc /* Text. */ } }",
    "part def D { connection c : C connect a to b { doc /* Text. */ attribute x : Real; } interface i : C connect a.x to b.x { doc /* Text. */ } }",
    "part def D { perform action a : A { doc /* Text. */ in x = 2; } exhibit state s : S { doc /* Text. */ } requirement r : R { doc /* Text. */ } }",
    "calc c : C { doc /* Text. */ in x = 2; }",
    "analysis a : A { doc /* Text. */ :>> x = 2; }",
    "requirement r : R { doc /* Text. */ attribute x : Real; requirement n : R { doc /* Text. */ } }",
    "action def D { action a : A { doc /* Text. */ in x = 2; } action b { doc /* Text. */ action c : A; } }",
    "state def D { entry; then a; do action w : A; exit action z : A; state a { doc /* Text. */ TBD entry; then b; do action w : A; exit action z : A; state b; } state c; transition t first a then c { doc /* Text. */ TBD } }",
    "view v : V { doc /* Text. */ }",
];

/// `member` as it is written after it was read; nothing in it may be reported.
fn read_and_written(member: &str) -> String {
    let text = format!("package P {{ {member} }}");
    let report = sysml_lift::lift_sysml_units(&[("m.sysml".into(), text)]);
    assert!(
        report.parse_errors.is_empty(),
        "{member}: {:?}",
        report.parse_errors
    );
    assert!(
        report.unsupported.is_empty(),
        "{member}: {:?}",
        report.unsupported
    );
    let written = sysml_emit::emit_model(&report.model);
    check_indentation(&written);
    written.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every line stands four spaces to the right for each `{` that is open.
fn check_indentation(text: &str) {
    let mut depth = 0;
    for line in text.lines().filter(|l| !l.is_empty()) {
        let content = line.trim_start();
        depth -= content.chars().take_while(|c| *c == '}').count();
        assert_eq!(line.len() - content.len(), depth * 4, "{line}\n{text}");
        depth += content.matches('{').count();
        depth -= content.trim_start_matches('}').matches('}').count();
    }
}

#[test]
fn a_complete_definition_comes_back() {
    let mark =
        "@TbdMetadata::TBD { category = \"value\"; reason = \"why\"; owner = \"me\"; resolveBy = \"detailed\"; }";
    let mut wrong = Vec::new();
    for definition in COMPLETE {
        let definition = definition.replace("TBD", mark);
        let written = read_and_written(&definition);
        if !written.contains(&definition) {
            let end = written.find("library package").unwrap_or(written.len());
            wrong.push(format!("{definition}\n{}", &written[..end]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A `verify` that stands outside the objective is written into it.
#[test]
fn a_verify_outside_the_objective_is_read() {
    let written = read_and_written("verification def D { verify requirement : R; }");
    assert!(
        written.contains("objective { verify requirement : R; }"),
        "{written}"
    );
}

/// Some tools write a comment where a description belongs.
#[test]
fn a_comment_in_a_definition_is_its_description() {
    for kind in ["enum", "attribute", "requirement"] {
        let written = read_and_written(&format!("{kind} def D {{ /* Text. */ }}"));
        assert!(written.contains("{ doc /* Text. */ }"), "{written}");
    }
}

/// A port is symmetric when each item goes both ways.
#[test]
fn a_symmetric_port_is_seen() {
    let is_symmetric = |items: &str| {
        let text = format!("package P {{ port def D {{ {items} }} }}");
        let report = sysml_lift::lift_sysml_units(&[("m.sysml".into(), text)]);
        match &report.model.packages[0].members[0] {
            sysml_ir::PackageMember::PortDef(p) => p.is_symmetric,
            other => panic!("{other:?}"),
        }
    };
    assert!(is_symmetric("inout item a : I; inout item b : I;"));
    assert!(!is_symmetric("inout item a : I; in item b : I;"));
    assert!(!is_symmetric("in item a : I;"));
    assert!(!is_symmetric(""));
}

/// What the model has a place for is not reported.
#[test]
fn what_is_read_is_not_reported() {
    for member in [
        "part def Q { satisfy requirement : R { attribute :>> m = a; } }",
        "part def Q { satisfy requirement : R { attribute :>> m { @SysmlStdBudgets::BudgetTotal { role = \"mass\"; } } } }",
        "part def Q { individual part x : R; ref part y : R; part z : R[2] ordered; }",
    ] {
        let text = format!("package P {{ {member} }}");
        let report = sysml_lift::lift_sysml_units(&[("m.sysml".into(), text)]);
        assert!(report.unsupported.is_empty(), "{member}: {:?}", report.unsupported);
    }
}

/// What is not read at all is reported once, not again for each of its words.
#[test]
fn an_element_that_is_not_read_is_reported_once() {
    for place in [
        "action def Q { action H { @ } }",
        "action def Q { if true { @ } }",
        "action def Q { while true { @ } }",
        "state def Q { state H { @ } }",
    ] {
        for member in ["x default = 1;", "x := 1;", "x ::> y;", ":>> x[2] := 1;"] {
            let text = format!("package P {{ {} }}", place.replace('@', member));
            let report = sysml_lift::lift_sysml_units(&[("m.sysml".into(), text.clone())]);
            let kinds: Vec<_> = report.unsupported.iter().map(|u| &u.kind).collect();
            assert_eq!(kinds, ["usage:Default"], "{text}");
        }
    }
}

/// A report says in which line the element is, also when it is known only for the transition around it.
#[test]
fn a_report_has_the_line() {
    let text = "package P {
        action def Q {
            action a;
            @Lost;
        }
        state def S {
            state a; state b;
            transition first a
                accept Sig via p then b;
        }
    }";
    let report = lift_sysml_source("m.sysml", text);
    assert_eq!(report.parse_errors, Vec::<String>::new());
    let lines: Vec<_> = report.unsupported.iter().map(|u| u.line).collect();
    assert_eq!(lines, [4, 8], "{:?}", report.unsupported);
}

/// The library packages that we write along come from the tool, not from the model.
#[test]
fn our_own_libraries_are_not_read() {
    let mark = "@TbdMetadata::TBD { category = \"value\"; reason = \"why\"; }";
    let first = lift_sysml_source(
        "m.sysml",
        &format!("package P {{ item def D {{ {mark} }} }}"),
    );
    let written = sysml_emit::emit_model(&first.model);
    assert!(written.contains("package TbdMetadata"), "{written}");
    let second = lift_sysml_source("m.sysml", &written);
    let names: Vec<_> = second
        .model
        .packages
        .iter()
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(names, ["P"]);
}

/// The text of an `@FMEA` would also come back as metadata of any kind. The analyses need its ratings.
#[test]
fn an_fmea_entry_is_read_as_one() {
    let part = part_def(
        r#"@FMEA { failureMode = "stuck"; effect = "hot"; severity = 9; occurrence = 3; detection = 4; asil = "C"; }"#,
    );
    let [entry] = &part.fmea[..] else {
        panic!("{part:#?}")
    };
    assert_eq!(
        (entry.failure_mode.as_str(), entry.effect.as_str()),
        ("stuck", "hot")
    );
    assert_eq!(
        (entry.severity, entry.occurrence, entry.detection),
        (9, 3, 4)
    );
    assert_eq!(entry.asil.as_deref(), Some("C"));
}

/// A rating that cannot be read must not become a harmless one.
#[test]
fn an_fmea_entry_without_good_ratings_is_reported_and_kept() {
    for ratings in [
        "severity = 90; 'occurrence' = 3; detection = 4;",
        "severity = 9; 'occurrence' = high; detection = 4;",
        "severity = 9; 'occurrence' = 3; detection = 0;",
        "severity = 9; 'occurrence' = 3;",
    ] {
        let text = format!(
            "package P {{ part def D {{ @FMEA {{ failureMode = \"stuck\"; {ratings} }} }} }}"
        );
        let report = lift_sysml_source("m.sysml", &text);
        let [one] = &report.unsupported[..] else {
            panic!("{ratings}: {:?}", report.unsupported)
        };
        assert_eq!(one.kind, "fmea", "{ratings}");
        let part = part_def(&format!("@FMEA {{ failureMode = \"stuck\"; {ratings} }}"));
        assert!(part.fmea.is_empty(), "{ratings}");
        assert_eq!(part.metadata.len(), 1, "{ratings}");
    }
}
