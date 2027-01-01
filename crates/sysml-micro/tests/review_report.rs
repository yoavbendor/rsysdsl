//! `rsysdsl review`: the whole report of one model that has something of everything, line by line.
//!
//! `REGENERATE=1 cargo test -p sysml-micro --test review_report` writes it again; then read what changed.

use sysml_analyze::advice::in_msysml;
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
    let packages = report
        .findings
        .iter()
        .map(|f| (f.code.as_str(), f.package.as_str()));
    let of_rules: Vec<_> = packages
        .filter(|(_, p)| *p == "Rules")
        .map(|(c, _)| c)
        .collect();
    let wanted = [
        "orphan-requirement",
        "paper_satisfy",
        "tautological_requirement",
        "unverified_requirement",
    ];
    assert_eq!(of_rules, wanted);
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
    let units = [("a.sysml".to_string(), text.to_string())];
    let lifted = sysml_lift::lift_sysml_units(&units).model;
    let report = review_units("a.sysml", &units, &lifted, &options());
    let found = report
        .findings
        .iter()
        .find(|f| f.element.contains("a.sysml:2:"));
    let found = found.unwrap_or_else(|| panic!("{:#?}", report.findings));
    assert_eq!(
        (found.category.as_str(), found.package.as_str()),
        ("validity", "")
    );
    assert!(
        found
            .fix
            .contains("Did you mean `Motor` instead of `Motr`?"),
        "{found:#?}"
    );
}
