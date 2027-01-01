//! `rsysdsl review`: the whole report of one model that has something of everything, line by line.
//!
//! `REGENERATE=1 cargo test -p sysml-micro --test review_report` writes it again; then read what changed.

use sysml_analyze::advice::{audit_rule_fix, in_msysml};
use sysml_analyze::{
    render_review_markdown, review_model, review_units, ReviewOptions, ReviewReport, ReviewVerdict,
};
use sysml_ir::{Model, TbdPhase};
use sysml_micro::MicroSession;

const PLANT: &str = include_str!("fixtures/review_report.msysml");
const REPORT: &str = include_str!("fixtures/review_report.md");

fn model(src: &str) -> Model {
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, false);
    assert!(report.ok, "{:#?}", report.diagnostics);
    session.sysml_model()
}

fn options() -> ReviewOptions {
    ReviewOptions::default()
}

fn review(src: &str, options: &ReviewOptions) -> ReviewReport {
    review_model("plant", &model(src), options)
}

#[test]
fn the_report_says_all_of_this() {
    let mut options = options();
    options.maturity = Some(TbdPhase::Concept);
    let mut report = review(PLANT, &options);
    for f in &mut report.findings {
        f.fix = in_msysml(&f.code, &f.fix);
        assert!(!f.fix.contains("#["), "Rust in the advice: {f:#?}");
    }
    let said = render_review_markdown(&report);
    if std::env::var_os("REGENERATE").is_some() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/review_report.md"
        );
        std::fs::write(path, &said).unwrap();
        return;
    }
    let lines = said.lines().zip(REPORT.lines());
    for (n, (said, wanted)) in lines.enumerate() {
        assert_eq!(said, wanted, "line {}", n + 1);
    }
    assert_eq!(said, REPORT);
    let packages = report.findings.iter().map(|f| f.package.as_str());
    let packages: Vec<_> = packages.collect();
    let (rules, plant) = ("Rules", "Plant");
    let wanted = [
        rules, plant, plant, plant, plant, plant, plant, plant, rules, rules, rules,
    ];
    assert_eq!(packages, wanted);
}

/// The report of a SysML text, with what it says of `code` as (element, package, fix).
fn of_sysml(text: &str, code: &str) -> Vec<(String, String, String)> {
    let units = [("a.sysml".to_string(), text.to_string())];
    let lifted = sysml_lift::lift_sysml_units(&units);
    assert_eq!(lifted.parse_errors, Vec::<String>::new());
    let report = review_units("a.sysml", &units, &lifted.model, &options());
    let found = report
        .findings
        .into_iter()
        .filter(|f| f.code.contains(code));
    found.map(|f| (f.element, f.package, f.fix)).collect()
}

/// Each way to use a port or an item, as the only use of it.
#[test]
fn what_is_used_once_is_used() {
    for uses in [
        "part def A { port p : It; }",
        "part def A { part b { port p : It; } }",
        "part def A { part b { part c { port p : It; } } }",
        "package Inner { part def A { port p : It; } }",
        "interface def I { end a : It; end b : ~It; }",
        "port def Special :> It;",
    ] {
        let unused = of_sysml(
            &format!("package P {{ port def It; {uses} }}"),
            "unused_definition",
        );
        assert!(unused.iter().all(|f| f.0 != "P::It"), "{uses}: {unused:#?}");
    }
    for uses in [
        "item def Special :> It;",
        "port def Q { out item i : It; }",
        "part def A { item i : It; }",
        "part def A { part b { item i : It; } }",
        "part a { item i : It; }",
        "action def Go { in i : It; }",
        "part def A { port p : ~Q; port q : Q; flow of It from p.x to q.x; } port def Q;",
        "state def S { entry; then a; state a; transition t first a accept It then b; state b; }",
        "action def Go { send new It() to x; }",
        "action def Go { if true { accept i : It; } }",
        "action def Go { attribute i : It; }",
        "state def S { entry; then a; state a { do action w { send new It() to x; } } }",
        "part a { snapshot s { part b { item i : It; } } }",
        "part def A { exhibit state s { entry; then a; state a; transition t first a accept It then b; state b; } }",
    ] {
        let unused = of_sysml(&format!("package P {{ item def It; {uses} }}"), "unused_definition");
        assert!(unused.iter().all(|f| f.0 != "P::It"), "{uses}: {unused:#?}");
    }
    let unused = of_sysml(
        "package P { package Q { item def It; } }",
        "unused_definition",
    );
    assert_eq!((unused[0].0.as_str(), unused[0].1.as_str()), ("Q::It", "Q"));
    // What others are made from, or for.
    let base = "package P { abstract item def A; abstract port def B; library package L { item def C; port def D; } }";
    assert_eq!(of_sysml(base, "unused_definition"), []);
}

/// A misspelled name is told with the right one, whatever it names.
#[test]
fn a_misspelled_name_is_told_with_the_right_one() {
    let known = "package Inner { part def Gearbox { attribute torque; port socket; } }
        port def Connector; interface def Harness; item def Coolant;
        requirement def Endurance; action def Calibrate; state def Lifecycle;";
    for (right, wrong) in [
        ("Inner", "Iner"),
        ("Gearbox", "Gearbxo"),
        ("torque", "torqe"),
        ("socket", "sockt"),
        ("Connector", "Conector"),
        ("Harness", "Harnes"),
        ("Coolant", "Coolnt"),
        ("Endurance", "Endurence"),
        ("Calibrate", "Callibrate"),
        ("Lifecycle", "Lifecyle"),
    ] {
        let found = of_sysml(
            &format!("package P {{ {known} part x : {wrong}; }}"),
            "openmbee",
        );
        let wanted = format!("Did you mean `{right}` instead of `{wrong}`?");
        assert!(
            found.iter().any(|f| f.2.contains(&wanted)),
            "{wanted}: {found:#?}"
        );
    }
}

#[test]
fn a_test_counts_for_the_requirement_that_it_names() {
    let reqs = "package A { requirement def <'A-1'> Cold; } package B { requirement def <'B-1'> Cold; }
        package D { part def Box { satisfy requirement a : A::Cold; satisfy requirement b : B::Cold; } }";
    let open = |test: &str| {
        let found = of_sysml(&format!("{reqs} {test}"), "unverified_requirement");
        found.into_iter().map(|f| f.0).collect::<Vec<_>>()
    };
    assert_eq!(open(""), ["A::Cold", "B::Cold"]);
    let case = |of: &str| {
        format!(
            "package T {{ verification def V {{ objective {{ verify requirement r : {of}; }} }} }}"
        )
    };
    assert_eq!(open(&case("A::Cold")), ["B::Cold"]);
    assert_eq!(open(&case("B::Cold")), ["A::Cold"]);
    let by_part = "package T { part def Bench { verify requirement r : A::Cold; } }";
    assert_eq!(open(by_part), ["B::Cold"]);
    let by_req = "package T { requirement r { verify requirement s : B::Cold; } }";
    assert_eq!(open(by_req), ["A::Cold"]);
    let inside =
        "package P { requirement def <'P-1'> Hot; part def Box { satisfy requirement a : Hot; }
        verification def V { objective { verify requirement r : Hot; } } }";
    assert_eq!(of_sysml(inside, "unverified_requirement"), []);
}

/// Of two requirements with one name, each finding is about its own.
#[test]
fn a_finding_is_in_the_package_of_its_requirement() {
    let of = |name: &str| format!("package {name} {{ requirement def <'{name}-1'> Cold; }}");
    let found = of_sysml(&format!("{} {}", of("A"), of("B")), "orphan-requirement");
    let packages: Vec<_> = found.iter().map(|f| f.1.as_str()).collect();
    assert_eq!(packages, ["A", "B"], "{found:#?}");
    let warm = of("B").replace("Cold", "Warm");
    let found = of_sysml(&format!("{} {warm}", of("A")), "orphan-requirement");
    let places: Vec<_> = found.iter().map(|f| (&*f.0, &*f.1)).collect();
    assert_eq!(places, [("A-1 (Cold)", "A"), ("B-1 (Warm)", "B")]);
}

#[test]
fn only_what_has_a_budget_or_a_hazard_is_in_the_report() {
    let of = |attrs: &str| {
        let src = format!("pkg P {{ part A {{ {attrs} }} }}");
        render_review_markdown(&review(&src, &options()))
    };
    for (attrs, said) in [
        (
            "attr m = 2.0 [kg] @role(mass)",
            "- **Budgets:** mass=2.00 kg\n",
        ),
        (
            "attr p = 2.0 [W] @role(power)",
            "- **Budgets:** power=2.00 W\n",
        ),
        (
            "attr c = 2.0 [1] @role(cost)",
            "- **Budgets:** cost=$2.00\n",
        ),
    ] {
        let report = of(attrs);
        assert!(report.contains(said), "{said}: {report}");
    }
    let plain = of("attr m = 2.0 [kg]");
    assert!(!plain.contains("Budgets") && !plain.contains("Safety"));
    let goal = r#"}
        req Stop "R-1" on A @safety_goal(asil: B, safe_state: "Off") { require m <= 9.0 [kg] }
        part B {"#;
    let report = of(&format!("attr m = 2.0 [kg] {goal}"));
    let said = "- **Safety (ISO 26262):** 1 safety goal(s), 0 FMEA item(s)\n";
    assert!(report.contains(said), "{report}");
    let fault = r#"} part B @fmea(mode: "stuck", effect: "late", s: 1, o: 1, d: 1) {"#;
    let report = of(fault);
    let said = "- **Safety (ISO 26262):** 0 safety goal(s), 1 FMEA item(s)\n";
    assert!(report.contains(said), "{report}");
}

#[test]
fn every_rule_of_the_audit_has_its_own_advice() {
    for (rule, category) in [
        ("orphan-requirement", "traceability"),
        ("requirement-not-satisfied", "traceability"),
        ("tbd-overdue", "tbd"),
        ("hollow-requirement", "traceability"),
        ("hollow-requirement-strict", "traceability"),
        ("uncoupled-requirement", "traceability"),
        ("prose-only-requirement", "traceability"),
        ("no-requirements", "traceability"),
        ("tautological-requirement", "traceability"),
        ("missing-safe-state", "safety"),
        ("unverified-release-requirement", "traceability"),
        ("duplicate-requirement-id", "traceability"),
        ("requirement-evaluation-error", "validity"),
        ("requirement-not-judged", "validity"),
        ("requirement-fails", "traceability"),
    ] {
        let found = audit_rule_fix(rule).map(|(category, _)| category);
        assert_eq!(found, Some(category), "{rule}");
    }
    assert_eq!(audit_rule_fix("openmbee:error:x"), None);
}

const CLEAN: &str = "/// A design.
    pkg P {
      /// It hums.
      part Motor { attr power = 5.0 [W] satisfy Weak id: \"R-1\" }
      req Weak \"R-1\" on Motor @rationale(\"fuse\") { require power <= 9.0 [W] }
      verify Measured on Motor { verifies Weak; pass if power <= 9.0 [W] } }";

#[test]
fn the_verdict_follows_the_worst_finding() {
    let strict = ReviewOptions {
        strict: true,
        ..options()
    };
    let open = CLEAN.replace("power = 5.0 [W]", "power = TBD(\"why\", by: concept) [W]");
    let orphan = CLEAN.replace("satisfy Weak id: \"R-1\"", "");
    for (src, verdict, label, is_ok, is_ok_if_strict) in [
        (CLEAN, ReviewVerdict::Pass, "PASS", true, true),
        (&open, ReviewVerdict::NeedsFixes, "NEEDS_FIXES", true, false),
        (&orphan, ReviewVerdict::Fail, "FAIL", false, false),
    ] {
        let mut mild = options();
        mild.maturity = Some(TbdPhase::Concept);
        let report = review(src, &mild);
        assert_eq!(report.summary.verdict, verdict, "{:#?}", report.findings);
        assert_eq!(report.summary.verdict.label(), label);
        assert_eq!(report.ok, is_ok, "{label}");
        let strict = ReviewOptions {
            maturity: mild.maturity,
            ..strict.clone()
        };
        assert_eq!(review(src, &strict).ok, is_ok_if_strict, "{label}");
    }
}

#[test]
fn a_clean_model_says_so_and_what_is_ignored_is_counted() {
    let report = review(CLEAN, &options());
    let said = render_review_markdown(&report);
    assert!(said.contains("No findings — model is clean."), "{said}");
    for absent in ["Budgets", "Safety", "suppressed", "overdue", "F1"] {
        assert!(!said.contains(absent), "{absent}: {said}");
    }
    let mut quiet = options();
    quiet.ignore_codes.insert("unused_definition".into());
    let all = review(PLANT, &options()).summary;
    let report = review(PLANT, &quiet);
    assert_eq!((all.suppressed, report.summary.suppressed), (0, 3));
    assert_eq!(report.summary.infos + 3, all.infos);
    assert!(render_review_markdown(&report).contains(" info(s), 3 suppressed |"));
}

#[test]
fn a_finding_in_a_file_names_its_line() {
    let text = "package P {\n  part def A { part b : Motr; }\n  part def Motor;\n}\n";
    let found = of_sysml(text, "openmbee");
    let found = found.iter().find(|f| f.0.contains("a.sysml:2:")).unwrap();
    assert_eq!(found.1, "");
    assert!(
        found.2.contains("Did you mean `Motor` instead of `Motr`?"),
        "{found:#?}"
    );
}
