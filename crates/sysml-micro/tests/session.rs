//! What a modeling session keeps, refuses and reports.

use sysml_ir::Severity;
use sysml_micro::{MicroReport, MicroSession};

fn codes(report: &MicroReport, severity: Severity) -> Vec<&str> {
    let all = report.diagnostics.iter();
    all.filter(|d| d.severity == severity)
        .map(|d| d.code.as_str())
        .collect()
}

#[test]
fn a_refused_text_leaves_the_model_as_it_was() {
    let mut session = MicroSession::new();
    assert!(session.apply_patch("pkg P { part A {} }", false).ok);
    let before = session.emit_sysml();
    for wrong in [
        "pkg P { part A { attr x = 1.0 } }",
        "pkg P {",
        "pkg P { part B :> Nobody {} }",
    ] {
        let report = session.apply_patch(wrong, false);
        assert!(!report.ok && report.rolled_back, "{wrong}");
        assert_eq!(session.emit_sysml(), before, "{wrong}");
    }
    let report = session.apply_patch("upsert pkg P { part B {} }", false);
    assert!(report.ok && !report.rolled_back);
    assert!(session.emit_sysml().contains("part def B"));
}

#[test]
fn a_frozen_package_cannot_change() {
    let mut session = MicroSession::new();
    assert!(
        session
            .apply_patch("pkg P { part A {} } pkg Q { part B {} }", false)
            .ok
    );
    session.freeze_package("P");
    assert!(session.is_frozen("P") && !session.is_frozen("Q"));
    let before = session.emit_sysml();
    let report = session.apply_patch(
        "upsert pkg Q { part C {} }\nupsert pkg P { part C {} }",
        false,
    );
    assert!(!report.ok && report.rolled_back);
    assert_eq!(codes(&report, Severity::Error), ["frozen_package"]);
    assert_eq!(report.diagnostics[0].line, Some(2));
    assert!(report.diagnostics[0].col_start < report.diagnostics[0].col_end);
    assert_eq!(session.emit_sysml(), before);
    assert!(session.apply_patch("upsert pkg Q { part C {} }", false).ok);
}

#[test]
fn what_makes_no_number_is_found_before_a_run() {
    let report = |body: &str| {
        let text = format!("pkg P {{ part A {{ {body} }} part B {{ part a : A }} }}");
        MicroSession::new().apply_patch(&text, false)
    };
    let zero = report("attr x = 0.0 [1]\nattr y = 1.0 / x [1]");
    let found: Vec<_> = zero
        .diagnostics
        .iter()
        .map(|d| (d.code.as_str(), d.line))
        .collect();
    assert!(found.contains(&("not_a_number", Some(2))), "{found:?}");
    assert!(!zero.ok);
    assert!(report("attr x = 4.0 [1]\nattr y = 1.0 / x [1]").ok);
    let circle = report("attr x = y [1]\nattr y = x [1]");
    assert!(codes(&circle, Severity::Error).contains(&"value_cycle"));
    assert!(!codes(&circle, Severity::Error).contains(&"not_a_number"));
    // What is open is not judged.
    let open = report("attr x = TBD(\"?\") [1]\nattr y = 1.0 / x [1]");
    assert!(open.ok, "{:#?}", open.diagnostics);
    let text = report("attr s : String = \"a\"\nattr t : String = s");
    assert!(text.ok, "{:#?}", text.diagnostics);
}

#[test]
fn the_audit_runs_when_it_is_asked_for_and_nothing_else_is_wrong() {
    let orphan = "req R \"R-1\" on A { require m < 2.0 [kg] }";
    let text = |attr: &str| format!("pkg P {{ part A {{ {attr} }} {orphan} }}");
    let run = |text: &str, audit| MicroSession::new().apply_patch(text, audit);
    let good = text("attr m = 1.0 [kg]");
    let quick = run(&good, false);
    assert!(quick.ok && !quick.stdlib_audited);
    let full = run(&good, true);
    assert!(!full.ok && full.stdlib_audited);
    assert_eq!(codes(&full, Severity::Error), ["audit"]);
    let broken = run(&text("attr m = 1.0"), true);
    assert!(!broken.ok && !broken.stdlib_audited);
    assert!(!codes(&broken, Severity::Error).contains(&"audit"));
}

#[test]
fn the_products_are_counted_and_audited() {
    let line = |module: &str| {
        format!("pkg L {{ core Base {{ part m : Motor }} module Motor {{}} {module}
feature Fast(core: Base) {{ part :>> m : Quick }} module Quick(variant_of: Motor) {{ attr speed = 2.0 [m/s] }}
product One(core: Base) {{}} product Two(core: Base, features: [Fast]) {{}} }}")
    };
    let mut session = MicroSession::new();
    let report = session.apply_patch(&line(""), true);
    assert_eq!(report.product_count, 2, "{:#?}", report.diagnostics);
    assert!(report.ok, "{:#?}", report.diagnostics);
    assert_eq!(session.apply_patch(&line(""), false).product_count, 0);
}

#[test]
fn the_times_are_measured() {
    let parts: String = (0..300)
        .map(|i| format!("part A{i} {{ attr m = 1.0 [kg] }}\n"))
        .collect();
    let mut session = MicroSession::new();
    let t = session
        .apply_patch(&format!("pkg P {{ {parts} }}"), true)
        .timings;
    assert!(
        t.parse_us > 1 && t.check_us > 1 && t.stdlib_audit_us > 1,
        "{t:?}"
    );
    assert!(t.total_us >= t.parse_us + t.lower_us + t.check_us + t.lint_us + t.stdlib_audit_us);
    let broken = session
        .apply_patch(&format!("pkg P {{ {parts}"), false)
        .timings;
    assert!(
        broken.parse_us > 1 && broken.total_us == broken.parse_us,
        "{broken:?}"
    );
    session.freeze_package("P");
    let frozen = session
        .apply_patch(&format!("pkg P {{ {parts} }}"), false)
        .timings;
    assert!(
        frozen.parse_us > 1 && frozen.total_us >= frozen.parse_us,
        "{frozen:?}"
    );
    assert_eq!(frozen.check_us, 0);
}
