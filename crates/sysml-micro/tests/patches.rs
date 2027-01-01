//! A change of a model (`upsert pkg`, `in pkg`, `set`, `remove`) gives what the whole text with
//! that change would give: the same SysML, and the same findings.

use sysml_micro::{MicroReport, MicroSession};

/// Names that the members below need.
const BASE: &str = "item Ev {} port Pt { out ev : Ev } viewdef Vd {} part Host { attr m = 1.0 [kg] attr on = true }
req Need \"N-1\" on Host { require m < 2.0 [kg] }
action Act(h: &mut Host) { h.m = 1.5 }";

fn applied(texts: &[&str]) -> (String, Vec<String>, MicroReport) {
    let mut session = MicroSession::new();
    let mut last = MicroReport::default();
    for text in texts {
        last = session.apply_patch(text, false);
    }
    let found = last.diagnostics.iter();
    let found = found.map(|d| format!("{} {} {}", d.code, d.element, d.problem));
    (session.emit_sysml(), found.collect(), last)
}

/// That `first` and then `change` give the same as `whole` at once.
fn same(first: &str, change: &str, whole: &str) {
    let (new, new_found, _) = applied(&[first, change]);
    let (old, old_found, report) = applied(&[whole]);
    assert!(report.ok, "{whole}: {:#?}", report.diagnostics);
    assert_eq!(new, old, "{change}");
    assert_eq!(new_found, old_found, "{change}");
}

fn error_of(first: &str, change: &str) -> String {
    let (before, ..) = applied(&[first]);
    let (after, _, report) = applied(&[first, change]);
    assert_eq!(before, after, "a refused change changes nothing: {change}");
    assert!(!report.ok, "{change} is accepted");
    format!(
        "{}: {}",
        report.diagnostics[0].code, report.diagnostics[0].problem
    )
}

/// What a package can have, each in two forms.
const MEMBERS: &[(&str, &str)] = &[
    ("pkg X { part Y {} }", "pkg X { part Z {} }"),
    ("port X { in ev : Ev }", "port X { out ev : Ev }"),
    (
        "item X { attr a = 1.0 [kg] }",
        "item X { attr b = 2.0 [m] }",
    ),
    ("enum X { A, B }", "enum X { A, C }"),
    ("attrdef X {}", "attrdef X { attr b = 2.0 [m] }"),
    (
        "interface X { end a : Pt end b : ~Pt }",
        "interface X { end c : Pt end d : ~Pt }",
    ),
    (
        "connection X { end a : Host }",
        "connection X { end b : Host }",
    ),
    ("flowdef X {}", "flowdef X { attr b = 2.0 [m] }"),
    ("flow x of Ev from Host to Host", "flow x of Ev"),
    (
        "part X { attr a = 1.0 [kg] }",
        "part X { attr b = 2.0 [m] }",
    ),
    ("usage part x : Host", "usage part x : Host[2]"),
    (
        "variation X : Host { a : Host }",
        "variation X : Host { b : Host }",
    ),
    (
        "req X \"X-1\" on Host { require m < 2.0 [kg] }",
        "req X \"X-2\" on Host { require m < 3.0 [kg] }",
    ),
    ("concern X {}", "/// Why.\nconcern X {}"),
    (
        "verify X on Host { verifies Need }",
        "verify X on Host { verifies Need; pass if m < 1.9 [kg] }",
    ),
    (
        "analysis X on Host {}",
        "analysis X on Host { assert 1.0 < 2.0 }",
    ),
    ("calc X(a: kg) -> kg { a }", "calc X(a: kg) -> kg { a + a }"),
    (
        "action X(h: &mut Host) { h.m = 1.0 }",
        "action X(h: &mut Host) { h.m = 2.0 }",
    ),
    (
        "state X on Host { initial A mode A }",
        "state X on Host { initial B mode B }",
    ),
    ("viewdef X {}", "/// What it shows.\nviewdef X {}"),
    ("view x : Vd", "/// On the wall.\nview x : Vd"),
    ("metadata X {}", "metadata X { attr s : String = \"t\" }"),
];

#[test]
fn a_member_takes_the_place_of_the_one_with_its_name() {
    for (old, new) in MEMBERS {
        let with = |member: &str| format!("pkg P {{ {BASE}\n{member}\npart Last {{}} }}");
        for how in ["upsert pkg", "in pkg"] {
            same(&with(old), &format!("{how} P {{ {new} }}"), &with(new));
        }
        let name = if new.contains(" x ") || new.contains(" x\n") {
            "x"
        } else {
            "X"
        };
        same(
            &with(old),
            &format!("in pkg P {{ remove {name} }}"),
            &with(""),
        );
    }
}

#[test]
fn what_has_no_name_is_there_once() {
    let whole = "pkg P { part A {} usage part a : A usage part b : A allocate a -> b }";
    same(whole, "upsert pkg P { allocate a -> b }", whole);
    let both =
        "pkg P { part A {} usage part a : A usage part b : A allocate a -> b allocate b -> a }";
    same(whole, "upsert pkg P { allocate b -> a }", both);
}

#[test]
fn a_package_is_declared_again_or_added_to() {
    let old = "/// Old.\npkg P { part A {} part B {} }\npkg Q { part C {} }";
    let q = "pkg Q { part C {} }";
    same(
        old,
        "/// New.\npkg P { part D {} }",
        &format!("/// New.\npkg P {{ part D {{}} }}\n{q}"),
    );
    same(
        old,
        "upsert pkg P { part D {} }",
        &format!("/// Old.\npkg P {{ part A {{}} part B {{}} part D {{}} }}\n{q}"),
    );
    same(
        old,
        "/// New.\nupsert pkg P { }",
        &format!("/// New.\npkg P {{ part A {{}} part B {{}} }}\n{q}"),
    );
    same(
        old,
        "upsert pkg R { part D {} }",
        &format!("{old}\npkg R {{ part D {{}} }}"),
    );
    assert!(error_of(old, "in pkg R { part D {} }").starts_with("unknown_package"));
}

#[test]
fn a_value_is_set() {
    let with = |attr: &str| format!("pkg P {{ part A {{ {attr} }} }}");
    for (old, set, new) in [
        ("attr x = 1.0 [kg]", "2.0 [g]", "attr x = 2.0 [g]"),
        ("attr x = 1.0 [kg]", "2.0", "attr x = 2.0 [kg]"),
        ("attr x = 1.0 [kg]", "2.0 [1]", "attr x = 2.0 [1]"),
        (
            "attr x = 1.0 [kg]",
            "TBD(\"why\")",
            "attr x = TBD(\"why\") [kg]",
        ),
        ("attr x = TBD(\"why\") [kg]", "1.0", "attr x = 1.0 [kg]"),
        (
            "attr x = TBD(\"why\") [kg]",
            "TBD(\"who\")",
            "attr x = TBD(\"who\") [kg]",
        ),
        (
            "attr x = 1.0 [TBD(\"which?\")]",
            "1.0 [kg]",
            "attr x = 1.0 [kg]",
        ),
        (
            "attr x = 1.0 [TBD(\"which?\")]",
            "2.0",
            "attr x = 2.0 [TBD(\"which?\")]",
        ),
        (
            "attr x = 1.0 [kg]",
            "1.0 [TBD(\"which?\")]",
            "attr x = 1.0 [TBD(\"which?\")]",
        ),
        (
            "attr x = TBD(\"why\") [TBD(\"which?\")]",
            "TBD(\"why\") [kg]",
            "attr x = TBD(\"why\") [kg]",
        ),
    ] {
        same(
            &with(old),
            &format!("in pkg P {{ set A.x = {set} }}"),
            &with(new),
        );
    }
    for (kind, body) in [("req", ""), ("port", ""), ("item", "")] {
        let with = |v: &str| format!("pkg P {{ {kind} A {{ attr x = {v} [kg] {body} }} }}");
        same(&with("1.0"), "in pkg P { set A.x = 2.0 }", &with("2.0"));
    }
    let first = with("attr x = 1.0 [kg]");
    let said = error_of(&first, "in pkg P { set B.x = 1.0 }");
    assert_eq!(
        said,
        "unknown_target: cannot `set`: definition `B` not found in package `P`"
    );
    let said = error_of(&first, "in pkg P { set A.y = 1.0 }");
    assert_eq!(said, "unknown_attribute: `A` has no attribute `y` to set");
}

#[test]
fn a_member_is_removed() {
    let parts = |a: &str, b: &str, c: &str, d: &str| {
        format!("pkg P {{ item E {{}} port Pt {{ out e : E }} part C {{ port p : Pt port q : ~Pt }} part A {{ {a} {b} {c} {d} attr z = 1.0 [m] part r : C }} }}")
    };
    let all = [
        "attr x = 1.0 [kg]",
        "part c : C",
        "port pp : Pt",
        "connect w : r.p -> r.q",
    ];
    for (at, name) in ["x", "c", "pp", "w"].into_iter().enumerate() {
        let mut left = all;
        left[at] = "";
        let [a, b, c, d] = left;
        let whole = parts(all[0], all[1], all[2], all[3]);
        same(
            &whole,
            &format!("in pkg P {{ remove A.{name} }}"),
            &parts(a, b, c, d),
        );
    }
    for kind in ["req", "port", "item"] {
        let with = |x: &str| format!("pkg P {{ {kind} A {{ {x} attr y = 1.0 [kg] }} }}");
        same(
            &with("attr x = 1.0 [kg]"),
            "in pkg P { remove A.x }",
            &with(""),
        );
    }
    let first = "pkg P { part A { attr x = 1.0 [kg] } }";
    for (change, path) in [
        ("remove A.y", "A.y"),
        ("remove B.x", "B.x"),
        ("remove B", "B"),
    ] {
        let said = error_of(first, &format!("in pkg P {{ {change} }}"));
        assert_eq!(
            said,
            format!("unknown_target: cannot `remove`: `{path}` not found")
        );
    }
}

/// What the text says beside the model itself: units of calculations, product cores, ids, ...
#[test]
fn what_was_said_about_a_member_goes_with_it() {
    let bad = [
        ("attr x = 1.0", "missing_unit"),
        ("attr x = TBD(\"\") [kg]", "bad_tbd_no_reason"),
        (
            "attr x = 1.0 [blink] @custom_unit(\"\")",
            "bad_tbd_no_reason",
        ),
    ];
    for (attr, code) in bad {
        let text = format!("pkg P {{ part A {{ {attr} }} part B {{}} }}");
        assert!(
            error_of("pkg P { part B {} }", &text).starts_with(code),
            "{attr}"
        );
    }
    let calc = "calc f(a: kg) -> kg { a } part A { attr m = f(1.0 [kg]) [kg] }";
    let first = format!("pkg P {{ {calc} }}");
    let change = "upsert pkg P { calc f(a: m) -> kg { 1.0 [kg] } }";
    assert!(error_of(&first, change).starts_with("bad_call_unit"));
    let said = error_of(&first, "in pkg P { remove f }");
    assert!(said.contains('f'), "{said}");
    // The same through a package that is inside.
    let inner = format!("pkg P {{ pkg In {{ {calc} }} part Out {{}} }}");
    same(&inner, "upsert pkg P { part Out {} }", &inner);
    same(&inner, "in pkg P { remove In }", "pkg P { part Out {} }");
}

#[test]
fn the_safety_words_come_with_the_first_that_needs_them() {
    let library = "library package ISO26262Metadata";
    let goal = "req G \"G-1\" on A @safety_goal(asil: B, safe_state: \"off\", ftti_ms: 5) { require m < 2.0 [kg] }";
    let base = "part C {} part D {} ";
    for (body, has) in [
        (format!("{base} part A {{ attr m = 1.0 [kg] }}"), false),
        (format!("{base} part A {{ attr m = 1.0 [kg] }} req N \"N-1\" on A {{ require m < 2.0 [kg] }}"), false),
        (format!("{base} part A {{ attr m = 1.0 [kg] }} {goal}"), true),
        (format!("{base} part A @fmea(mode: \"a\", effect: \"b\", s: 1, o: 1, d: 1) {{}}"), true),
        (format!("{base} pkg In {{ part A {{ attr m = 1.0 [kg] }} {goal} }}"), true),
    ] {
        let (sysml, _, report) = applied(&[&format!("pkg P {{ {body} }}")]);
        assert!(report.ok, "{body}: {:#?}", report.diagnostics);
        assert_eq!(sysml.contains(library), has, "{body}");
        let imports = sysml.matches("private import ISO26262Metadata::*;").count();
        assert_eq!(imports, usize::from(has), "{body}\n{sysml}");
    }
    let (sysml, ..) = applied(&[
        &format!("pkg P {{ {base} part A {{ attr m = 1.0 [kg] }} {goal} }}"),
        "upsert pkg P { part Late {} }",
    ]);
    assert_eq!(sysml.matches("import ISO26262Metadata::*;").count(), 1);
    let inside = format!(
        "pkg P {{ {base} pkg In {{ part A {{ attr m = 1.0 [kg] satisfy G by part }} {goal} }} }}"
    );
    let inside = inside
        .replace(" satisfy G by part", " satisfy G")
        .replace("@safety", "@rationale(\"sheet\") @safety");
    let report = MicroSession::new().apply_patch(&inside, true);
    assert!(report.ok, "{:#?}", report.diagnostics);
}

/// A requirement that looks at a value is heard as long as it is there.
#[test]
fn what_is_removed_is_forgotten_and_the_rest_is_not() {
    let lamp = "pkg L { part Lamp { attr m = 1.0 [kg] } }";
    let req = "req Lit \"L-1\" on L::Lamp { exposes m; }";
    let outer = format!("{lamp} pkg P {{ {req} part A {{}} }}");
    let inner = format!("{lamp} pkg P {{ pkg In {{ {req} }} part A {{}} }}");
    let is_heard = |first: &str, change: &str| {
        let (.., changed) = applied(&[first, change]);
        assert!(changed.ok, "{change}: {:#?}", changed.diagnostics);
        !applied(&[first, change, "in pkg L { remove Lamp.m }"]).2.ok
    };
    for gone in [
        "in pkg P { remove Lit }",
        "upsert pkg P { req Lit {} }",
        "pkg P { part B {} }",
    ] {
        assert!(!is_heard(&outer, gone), "{gone}");
    }
    for gone in [
        "in pkg P { remove In }",
        "upsert pkg P { pkg In {} }",
        "pkg P { part B {} }",
    ] {
        assert!(!is_heard(&inner, gone), "{gone}");
    }
    for other in [
        "upsert pkg P { part B {} }",
        "in pkg P { remove A }",
        "pkg Q { part Lit {} part In {} }",
        "pkg P2 { part Lit {} part In {} }",
    ] {
        assert!(is_heard(&outer, other), "{other}");
        assert!(is_heard(&inner, other), "{other}");
    }
    let with_value = outer.replace("exposes", "attr x = 1.0 [kg] exposes");
    assert!(is_heard(&with_value, "in pkg P { remove Lit.x }"));
}

/// What a requirement says in logic is known by its number, and goes with its name.
#[test]
fn the_logic_of_a_removed_requirement_goes_with_it() {
    let lit = "pkg P { req Lit \"L-1\" { logic \"on(lamp)\" } }";
    let dark = "upsert pkg P { req Dark \"D-1\" { logic \"on(lamp) => false\" } }";
    assert!(!applied(&[lit, dark]).2.ok);
    for gone in ["in pkg P { remove Lit }", "upsert pkg P { req Lit {} }"] {
        let (.., report) = applied(&[lit, gone, dark]);
        assert!(report.ok, "{gone}: {:#?}", report.diagnostics);
    }
}

#[test]
fn a_statement_in_logic_is_replaced_and_removed_by_its_name() {
    let first = "pkg P { logic_fact F1 \"on(lamp)\" logic_fact F2 \"on(fan)\" }";
    let is_ok = |texts: &[&str]| applied(texts).2.ok;
    let against = |what: &str| format!("upsert pkg P {{ logic_rule R1 \"on({what}) => false\" }}");
    assert!(!is_ok(&[first, &against("lamp")]));
    for change in [
        "in pkg P { remove F1 }",
        "upsert pkg P { logic_fact F1 \"off(lamp)\" }",
    ] {
        assert!(is_ok(&[first, change, &against("lamp")]), "{change}");
        assert!(!is_ok(&[first, change, &against("fan")]), "{change}");
    }
    let missing = error_of(first, "in pkg P { remove F3 }");
    assert_eq!(missing, "unknown_target: cannot `remove`: `F3` not found");
    let other = error_of(&format!("{first} pkg Q {{}}"), "in pkg Q { remove F1 }");
    assert_eq!(other, "unknown_target: cannot `remove`: `F1` not found");
}

#[test]
fn a_reason_is_imported_where_one_stands() {
    let imports = |reqs: &str| {
        let (sysml, ..) = applied(&[&format!("pkg P {{ {reqs} }}")]);
        sysml.matches("import ModelingMetadata::*;").count()
    };
    assert_eq!(imports("req A \"A-1\" {}"), 0);
    assert_eq!(imports("req A \"A-1\" @rationale(\"why\") {}"), 1);
    assert_eq!(imports("req A \"A-1\" {} req B \"B-1\" refines A {}"), 1);
}

#[test]
fn only_a_number_needs_a_unit() {
    let codes = |attr: &str| {
        let text = format!("pkg P {{ req R \"R-1\" {{ {attr} }} }}");
        let found = applied(&[&text]).2.diagnostics;
        found.into_iter().map(|d| d.code).collect::<Vec<_>>()
    };
    for attr in [
        "x = 1.0",
        "x = -1.0",
        "x : Integer = 3",
        "x : Real = 3.0",
        "x = TBD(\"why\")",
    ] {
        assert!(
            codes(&format!("attr {attr}")).contains(&"missing_unit".into()),
            "{attr}"
        );
    }
    for attr in [
        "priority = 1",
        "x = 1.0 [1]",
        "x = true",
        "x : String = \"3\"",
        "x : Boolean = TBD(\"why\")",
    ] {
        assert!(
            !codes(&format!("attr {attr}")).contains(&"missing_unit".into()),
            "{attr}"
        );
    }
}

#[test]
fn what_is_said_of_a_package_is_changed_too() {
    let first = "/// Old.\npkg P { part A {} }";
    same(
        first,
        "/// New.\nin pkg P { part B {} }",
        "/// New.\npkg P { part A {} part B {} }",
    );
    same(
        first,
        "/// New.\nupsert pkg P {}",
        "/// New.\npkg P { part A {} }",
    );
    same(
        first,
        "in pkg P { part B {} }",
        "/// Old.\npkg P { part A {} part B {} }",
    );
    let library = "/// Old.\nlibrary pkg P { part A {} part B {} }";
    same(first, "library upsert pkg P { part B {} }", library);
    same(
        "/// Old.\nlibrary pkg P { part A {} }",
        "upsert pkg P { part B {} }",
        library,
    );
}
