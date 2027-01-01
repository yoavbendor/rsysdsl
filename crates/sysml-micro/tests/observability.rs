//! Whether somebody can see what a requirement is about, also when nobody knows yet what `A` is.

use sysml_micro::{review_requirements, MicroSession, RequirementReview};

fn review(text: &str) -> RequirementReview {
    review_requirements(&format!("pkg P {{\n/// Source: letter.\n{text}\n}}"))
}

/// The findings of `text`, whose first line is the third of the model.
#[track_caller]
fn finds(text: &str, expected: &[(&str, usize)]) -> RequirementReview {
    let review = review(text);
    let found = review.findings.iter().map(|f| &f.diagnostic);
    let found: Vec<_> = found
        .map(|d| (d.code.as_str(), d.line.unwrap_or(0)))
        .collect();
    assert_eq!(found, expected, "{:#?}", review.findings);
    review
}

fn is_seen(review: &RequirementReview, value: &str) -> Option<bool> {
    let mut values = review.items.iter().flat_map(|i| &i.values);
    values.find(|v| v.name == value).unwrap().is_seen
}

const B: &str = r#"req B "B-1" on A { require C <= D; }"#;

fn with(item: &str) -> String {
    format!("{B}\n{item}")
}

/// Nothing is known of `A`, `C` and `D`: two questions, and no warning.
#[test]
fn an_item_that_nobody_knows() {
    let review = finds(B, &[("req_no_unit", 3), ("req_seen_or_hidden", 0)]);
    let question = &review.findings[1].diagnostic;
    assert!(question.problem.contains("`A.C`, `A.D`"), "{question:?}");
    assert_eq!(is_seen(&review, "C"), None);
}

#[test]
fn a_unit_for_one_of_two_is_a_unit_for_both() {
    let known = r#"/// Source: letter.
req E "B-2" on A { exposes C, D; require D <= 9.0 [V]; }"#;
    let review = finds(&with(known), &[]);
    assert_eq!(is_seen(&review, "C"), Some(true));
    assert!(review.model.contains("out attr C ="), "{}", review.model);
    let sysml = review.sysml.unwrap();
    assert!(sysml.contains("out attribute D : Real"), "{sysml}");
    assert!(
        sysml.contains("To be seen from outside: `C`, `D`."),
        "{sysml}"
    );
}

const HIDDEN: &str = r#"abstract part A @tbd("only an item") {
  private attr C = TBD("open") [V]; out attr D = TBD("open") [V]; private attr rain : Boolean = TBD("open"); }"#;

/// The review writes the requirement that is missing.
#[test]
fn a_hidden_value_has_to_be_shown() {
    let review = finds(&with(HIDDEN), &[("req_value_hidden", 3)]);
    let finding = &review.findings[0].diagnostic;
    let missing = r#"`req AShows "ID" on A { exposes C; }`"#;
    assert!(finding.fix.contains(missing), "{finding:?}");
    assert_eq!(is_seen(&review, "C"), Some(false));
    // The one who asks for it is told that `A` hides it.
    let asked = format!(
        "{}\n/// Source: letter.\nreq AShows \"B-2\" on A {{ exposes C; }}",
        with(HIDDEN)
    );
    finds(&asked, &[("req_not_exposed", 7)]);
}

/// "Only when it rains" can be tested only by somebody who sees the rain.
#[test]
fn a_hidden_condition() {
    let text = format!("req B \"B-1\" on A {{ assume rain; require D <= 9.0 [V]; }}\n{HIDDEN}");
    let review = finds(&text, &[("req_value_hidden", 3)]);
    assert!(review.findings[0].diagnostic.problem.contains("`A.rain`"));
}

#[test]
fn a_test_has_to_capture_both() {
    let part = r#"abstract part A @tbd("item") { out attr C = TBD("open") [V]; out attr D = TBD("open") [V]; private attr E = TBD("open") [V]; }"#;
    let test = |pass: &str| {
        format!(
            "{}\nverify Compare on A {{ verifies B; pass if {pass}; }}",
            with(part)
        )
    };
    finds(&test("C <= D"), &[]);
    finds(&test("C <= 4.0 [V]"), &[("test_misses_value", 5)]);
    finds(&test("C <= D and E <= 1.0 [V]"), &[("test_cannot_see", 5)]);
    // A limit that the design gives is known, and nobody has to measure it.
    let given = test("C <= 4.0 [V]").replace("D = TBD(\"open\")", "D = 4.0");
    finds(&given, &[]);
}

/// A port shows what it has, what flows through it, and what is bound to it.
#[test]
fn a_port_shows_a_value() {
    for (port, body) in [
        ("port Diag { out attr C = 1.0 [V] }", ""),
        (
            "item Report { attr C = 1.0 [V] }\nport Diag { out report : Report }",
            "",
        ),
        (
            "port Diag { out attr shown = 1.0 [V] }",
            "bind diag.shown = C;",
        ),
    ] {
        let text = format!(
            "{B}\npart A {{ private attr C = 3.0 [V]; out attr D = 9.0 [V]; port diag : Diag; {body} }}\n{port}"
        );
        assert_eq!(is_seen(&review(&text), "C"), Some(true), "{port} {body}");
    }
    let without = format!("{B}\npart A {{ private attr C = 3.0 [V]; out attr D = 9.0 [V]; }}");
    assert_eq!(is_seen(&review(&without), "C"), Some(false));
}

/// Also in a model that is not only requirements, and for what a part has from another.
#[test]
fn a_design_that_does_not_show_it() {
    let found = |part: &str, exposes: &str| -> Vec<String> {
        let text = format!("pkg P {{ {part} req R \"R-1\" on A {{ exposes {exposes}; }} }}");
        let report = MicroSession::new().apply_patch(&text, false);
        let found = report.diagnostics.iter().map(|d| d.code.clone());
        found.filter(|c| c.contains("expose")).collect()
    };
    let none: [&str; 0] = [];
    assert_eq!(found("part A { out attr C = 1.0 [V]; }", "C"), none);
    assert_eq!(
        found("part A { out attr C = 1.0 [V]; }", "A.C, a.C, subject.C"),
        none
    );
    assert_eq!(
        found("part Z { out attr C = 1.0 [V]; } part A :> Z {}", "C"),
        none
    );
    assert_eq!(
        found("part A { attr C = 1.0 [V]; }", "C"),
        ["req_not_exposed"]
    );
    assert_eq!(
        found("part A { private attr C = 1.0 [V]; }", "C"),
        ["req_not_exposed"]
    );
    assert_eq!(found("abstract part A { attr C = 1.0 [V]; }", "C"), none);
    assert_eq!(
        found("part A { out attr C = 1.0 [V]; }", "Q"),
        ["bad_exposes"]
    );
    let inner = "part Cell { out attr C = 1.0 [V]; } part A { part cell : Cell; }";
    assert_eq!(found(inner, "cell.C"), none);
}

/// `exposes` alone is something that a test can look at.
#[test]
fn asking_to_see_it_is_testable() {
    let review = finds(r#"req Shows "B-1" on A { exposes C }"#, &[]);
    assert!(review.requirements[0].is_testable);
    let none = r#"req Shows "B-1" { exposes C }"#;
    assert!(MicroSession::new()
        .apply_patch(&format!("pkg P {{ {none} }}"), false)
        .diagnostics
        .iter()
        .any(|d| d.code == "bad_exposes"));
}

/// `[V]` next to a definition `V` would be this and no volt: SysML takes the nearest name.
#[test]
fn a_definition_with_the_name_of_a_unit() {
    let found = |text: &str| -> Vec<(String, Option<usize>)> {
        let report = MicroSession::new().apply_patch(&format!("pkg P {{\n{text}\n}}"), false);
        let found = report.diagnostics.iter().map(|d| (d.code.clone(), d.line));
        found.filter(|(code, _)| code == "hides_a_unit").collect()
    };
    let hides = |line| vec![("hides_a_unit".to_string(), Some(line))];
    let part = "part A { out attr D = 9.0 [V]; }";
    assert_eq!(
        found(&format!(
            "{part}\nverify V on A {{ pass if D <= 9.5 [V]; }}"
        )),
        hides(3)
    );
    assert_eq!(
        found("part s {}\npart A { attr speed = 9.0 [m/s]; }"),
        hides(2)
    );
    assert_eq!(found(&format!("part V {{}}\npkg Q {{ {part} }}")), hides(2));
    // Another package, a unit that is only a text, and no unit at all.
    assert_eq!(found(&format!("{part}\npkg Q {{ part V {{}} }}")), []);
    assert_eq!(found(&format!("part V {{}}\n}} pkg Q {{ {part}")), []);
    let open = r#"abstract part A @tbd("open") { attr D = TBD("open") [V]; }"#;
    assert_eq!(found(&format!("{open}\npart V {{}}")), []);
    assert_eq!(
        found(&format!("{part}\npart Volt {{ attr V = 1.0 [V]; }}")),
        []
    );
}

/// SysML does not let a requirement name a private value, and the advice says what to do.
#[test]
fn the_library_refuses_a_private_value() {
    let text = "pkg P { part A { private attr C = 3.0 [V]; satisfy B id: \"B-1\"; }
      req B \"B-1\" on A { require C <= 4.0 [V]; } }";
    let report = MicroSession::new().apply_patch(text, true);
    let found = report
        .diagnostics
        .iter()
        .find(|d| d.problem.contains("private"));
    let found = found.unwrap_or_else(|| panic!("{:#?}", report.diagnostics));
    assert!(
        found.fix.contains("nobody outside can see `C`"),
        "{found:?}"
    );
}

/// The view of the page shows which test verifies a requirement.
#[test]
fn a_requirement_names_its_tests() {
    let text = "req E \"B-1\" on A { exposes D; require D <= 9.0 [V]; }
      verify Measure on A { verifies E; pass if D <= 9.0 [V]; }";
    let review = finds(text, &[]);
    assert_eq!(review.requirements[0].verified_by, ["Measure"]);
}

/// A test can also look at what no requirement names.
#[test]
fn a_test_sees_more_than_the_requirements() {
    let text = "req E \"B-1\" on A { require D <= 9.0 [V]; }
      part A { out attr D = 3.0 [V]; out attr F = 3.0 [V]; }
      verify Measure on A { verifies E; pass if D <= 9.0 [V] and F <= 9.0 [V]; }";
    finds(text, &[]);
    let hidden = text.replace("out attr D", "private attr D");
    finds(&hidden, &[("req_value_hidden", 3)]);
}

fn open_question(text: &str) -> Option<String> {
    let mut found = review(text).findings.into_iter().map(|f| f.diagnostic);
    let question = found.find(|d| d.code == "req_seen_or_hidden");
    question.map(|d| d.problem)
}

/// What a requirement asks for already is no open question, and the question names six at most.
#[test]
fn the_open_question() {
    let asked = "part A { attr C = 1.0 [V]; }\nreq R \"R-1\" on A { exposes C; }";
    assert_eq!(open_question(asked), None);
    let values = |count: usize| {
        let all = (0..count).map(|i| format!("v{i} <= 1.0 [V]"));
        let all = all.collect::<Vec<_>>().join(" and ");
        open_question(&format!("req R \"R-1\" on A {{ require {all}; }}")).unwrap()
    };
    assert!(values(6).ends_with("`A.v4`, `A.v5`"), "{}", values(6));
    assert!(values(7).ends_with("`A.v5`, 1 more"), "{}", values(7));
}

/// Only a port leads outside: not another part, and not what the port has besides.
#[test]
fn what_is_at_no_port() {
    let hidden = |body: &str, value: &str| {
        let text = format!(
            "req R \"R-1\" on A {{ require {value} <= 9.0 [V]; }}
             part Cell {{ private attr C = 1.0 [V]; attr shown = 1.0 [V]; }}
             port Diag {{ out attr shown = 1.0 [V] }}
             part A {{ private attr C = 3.0 [V]; attr D = 3.0 [V]; part cell : Cell; port diag : Diag; {body} }}"
        );
        is_seen(&review(&text), "C") == Some(false)
    };
    assert!(hidden("", "C"));
    assert!(hidden("", "cell.C"));
    assert!(hidden("bind cell.shown = C;", "C"));
    assert!(hidden("bind C = cell.shown;", "C"));
    assert!(hidden("bind diag.shown = D;", "C"));
    assert!(hidden("bind D = diag.shown;", "C"));
    assert!(!hidden("bind diag.shown = C;", "C"));
    assert!(!hidden("bind C = diag.shown;", "C"));
}

#[test]
fn how_a_design_does_not_show_it() {
    let told = |text: &str| {
        let report = MicroSession::new().apply_patch(text, false);
        let found = report.diagnostics.into_iter();
        let found = found.filter(|d| d.code.contains("expose"));
        found.map(|d| d.problem).collect::<Vec<_>>()
    };
    let of = |attr: &str| {
        told(&format!(
            "pkg P {{ part A {{ {attr} }} req R \"R-1\" on A {{ exposes C; }} }}"
        ))
    };
    assert!(of("private attr C = 1.0 [V];")[0].ends_with("`A` keeps it `private`"));
    assert!(of("attr C = 1.0 [V];")[0].ends_with("`A` does not show it"));
    // A port of the part is none of the part inside.
    let inner = "pkg P { part Cell { private attr C = 1.0 [V]; } port Diag { out attr E = 1.0 [V] }
      part A { part cell : Cell; port diag : Diag; } req R \"R-1\" on A { exposes cell.C; } }";
    assert!(told(inner)[0].ends_with("`A` keeps it `private`"));
    // Each package has a requirement `R` of its own.
    let two = "pkg P { part A { out attr C = 1.0 [V]; } req R \"R-1\" on A { exposes C; } }
      pkg Q { part B { out attr D = 1.0 [V]; } req S \"R-3\" on B { exposes D; } req R \"R-2\" on B { exposes D; } }";
    assert_eq!(told(two), Vec::<String>::new());
}
