//! The trace table: which part meets a requirement, what it does for that, and what was tested.

use sysml_analyze::{build_trace_matrix, render_trace_matrix_csv, render_trace_matrix_markdown};
use sysml_ir::{Model, Verdict, VerificationReport, VerificationVerdict};

fn read(sysml: &str) -> Model {
    let lifted = sysml_lift::lift_sysml_source("m.sysml", sysml);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    lifted.model
}

fn verdict(id: &str, name: &str, status: Verdict, scenario: &str) -> VerificationVerdict {
    VerificationVerdict {
        req_id: id.into(),
        req_name: name.into(),
        status,
        scenario: scenario.into(),
        satisfied_by: String::new(),
        evidence: serde_json::json!({ "power": 3.0 }),
        message: String::new(),
    }
}

const TEA: &str = "package Tea {
    requirement def <'T-2'> Hot {
        attribute temp : Real = 90.0 [K]; attribute limit : Real = 80.0 [K];
        require constraint { temp >= limit }
        require constraint { temp < 99.0 [K] | false }
    }
    requirement def <'T-1'> Quick {
        attribute time : Real { doc /* [evidence] */ }
        attribute most : Real = 60.0 [s];
        require constraint { time <= most }
    }
    requirement def <'T-3'> Safe;
    requirement def Plain { attribute a : Real = 1.0 [W]; require constraint { a <= a } }
    requirement def <'T-5'> Group;
    requirement def <'T-6'> Quiet { attribute n : Real = 1.0 [W] { doc /* [evidence] */ } require constraint { n <= 2.0 [W] } }
    action def Boil; action def Pour; action def Beep;
    calc def heat { in t : Real; return : Real; t }
    state def Life { entry; then off; state off; }
    part def Device { perform action beep : Beep; }
    part def Kettle :> Device {
        perform action boil : Boil; perform action stir;
        satisfy Hot; satisfy Quick by spout;
        @TbdMetadata::TBD { category = \"value\"; reason = \"which, \\\"old\\\" one\"; }
    }
    part def Spout { perform action pour : Pour; }
    part kettle : Kettle { part spout : Spout; }
    package Inner { part def Cup; calc def area { in r : Real; return : Real; r } requirement def <'T-4'> Small; satisfy Small by kettle.spout; }
    requirement group : Group { requirement safe : Safe; satisfy safe by kettle; }
}";

fn tested() -> VerificationReport {
    VerificationReport::from_verdicts(
        "tea",
        vec![
            verdict("T-2", "Hot", Verdict::Pass, "morning | tea"),
            verdict("-", "Quick", Verdict::Fail, ""),
            verdict("T-3", "Safe", Verdict::Unknown, "x"),
            verdict("T-4", "Small", Verdict::Error, "y"),
        ],
    )
}

#[test]
fn the_table_of_a_design_before_its_tests() {
    let table = build_trace_matrix("tea", &read(TEA), None);
    assert_eq!(
        render_trace_matrix_markdown(&table),
        r#"# ASPICE Bidirectional Traceability Matrix — `tea`

- **Requirements:** 7 total | 4 satisfied (57.1%) | 4 constrained | 0 verified PASS / 0 FAIL / 7 unverified (0.0% constrained coverage)
- **Architecture:** 4 part defs | 3 action defs | 4 perform allocations | 2 modeled calcs | 1 state defs

- **Evidence:** 3 constrained requirement(s) rely only on model values (not verification evidence) | 1 hollow (measured value equals the limit)

- **TBDs:** 1 open (see the TBDs column and `rsysdsl tbd`)

| Req ID | Requirement | Package | Satisfied By | Allocated Functions | Constraints | Verification | TBDs |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `Plain` | `Plain` | `Tea` | — | — | `a <= a` | **unverified** — no `evidence` attribute — HOLLOW: a <= a (both = 1) | — |
| `T-1` | `Quick` | `Tea` | spout | Pour | `time <= most` | **unverified** — no evidence supplied yet | — |
| `T-2` | `Hot` | `Tea` | Kettle | Beep, Boil, stir | `temp >= limit`; `temp < 99.0 [K] \| false` | **unverified** — no `evidence` attribute | Tea::Kettle [value, resolve by detailed]: which, "old" one |
| `T-3` | `Safe` | `Tea` | kettle | Beep, Boil, stir | — | **unverified** | Tea::Kettle [value, resolve by detailed]: which, "old" one |
| `T-4` | `Small` | `Inner` | kettle.spout | Pour | — | **unverified** | Tea::Kettle [value, resolve by detailed]: which, "old" one |
| `T-5` | `Group` | `Tea` | — | — | — | **unverified** | — |
| `T-6` | `Quiet` | `Tea` | — | — | `n <= 2.0 [W]` | **unverified** — evidence is a model default (placeholder) | — |
"#
    );
    assert_eq!(table.modeled_calcs, ["Tea::heat", "Inner::area"]);
}

#[test]
fn the_table_after_the_tests() {
    let table = build_trace_matrix("tea", &read(TEA), Some(&tested()));
    assert_eq!(
        render_trace_matrix_csv(&table),
        r#"req_id,req_name,package,satisfied_by,allocated_functions,constraints,refines,verification_status,verification_scenario,evidence_source,tbds
Plain,Plain,Tea,,,a <= a,,unverified,,unmarked,
T-1,Quick,Tea,spout,Pour,time <= most,,fail,,verification,
T-2,Hot,Tea,Kettle,Beep; Boil; stir,temp >= limit; temp < 99.0 [K] | false,,pass,morning | tea,verification,"Tea::Kettle [value, resolve by detailed]: which, ""old"" one"
T-3,Safe,Tea,kettle,Beep; Boil; stir,,,unknown,x,verification,"Tea::Kettle [value, resolve by detailed]: which, ""old"" one"
T-4,Small,Inner,kettle.spout,Pour,,,error,y,verification,"Tea::Kettle [value, resolve by detailed]: which, ""old"" one"
T-5,Group,Tea,,,,,unverified,,n/a,
T-6,Quiet,Tea,,,n <= 2.0 [W],,unverified,,model default (placeholder),
"#
    );
    let text = render_trace_matrix_markdown(&table);
    for words in [
        "| 1 verified PASS / 2 FAIL / 4 unverified (25.0% constrained coverage)",
        "- **Evidence:** 2 constrained requirement(s) rely only on model values",
        "| **PASS** (scenario: morning \\| tea) |",
        "| **FAIL** |",
        "| **unknown** (scenario: x) |",
        "| **error** (scenario: y) |",
    ] {
        assert!(text.contains(words), "{words}\n{text}");
    }
    let evidence = serde_json::json!({ "power": 3.0 });
    assert_eq!(table.rows[2].evidence, Some(evidence));
}

#[test]
fn a_model_without_requirements_or_open_points() {
    let text =
        |model: &str| render_trace_matrix_markdown(&build_trace_matrix("m", &read(model), None));
    let none = text("package P { part def A; }");
    assert!(
        none.contains("0 satisfied (100.0%)") && none.contains("(100.0% constrained coverage)"),
        "{none}"
    );
    assert!(
        !none.contains("**Evidence:**") && !none.contains("**TBDs:**"),
        "{none}"
    );
    let copied =
        "attribute a : Real = 1.0 [W] { doc /* [evidence] */ } require constraint { a <= 2.0 [W] }";
    let placeholder = text(&format!("package P {{ requirement def A {{ {copied} }} }}"));
    assert!(
        placeholder.contains("**Evidence:** 1 constrained requirement(s)"),
        "{placeholder}"
    );
}

/// A requirement without a limit that passes its test does not count for those with a limit.
#[test]
fn the_part_of_the_limits_that_is_tested() {
    let model = read(
        "package P { requirement def <'R-1'> A; requirement def <'R-2'> B;
           requirement def <'R-3'> C { attribute x : Real = 1.0 [W]; require constraint { x <= 2.0 [W] } } }",
    );
    let passed = |ids: &[&str]| {
        let all = ids.iter().map(|id| verdict(id, id, Verdict::Pass, ""));
        let report = VerificationReport::from_verdicts("m", all.collect());
        let summary = build_trace_matrix("m", &model, Some(&report)).summary;
        (summary.verified_pass, summary.verification_coverage_pct)
    };
    assert_eq!(passed(&["R-1", "R-2"]), (2, 0.0));
    assert_eq!(passed(&["R-1", "R-2", "R-3"]), (3, 100.0));
}

/// Who satisfies `R-1` and what it does for that, where a model says it in `text`.
fn satisfied(text: &str) -> (String, String, usize) {
    let model = read(&format!(
        "package P {{
            requirement def <'R-1'> Tight;
            action def Boil; action def Shut; action def Hold;
            part def Vessel {{ perform action hold : Hold; part foot : Foot; }}
            part def Kettle :> Vessel {{ perform action boil : Boil; part lid : Cover; }}
            part def Cover {{ perform action shut : Shut; part seal : Ring; }}
            part def Ring {{ @TbdMetadata::TBD {{ category = \"value\"; reason = \"r\"; }} }}
            part def Foot;
            {text}
        }}"
    ));
    let table = build_trace_matrix("m", &model, None);
    let row = &table.rows[0];
    let (by, functions) = (
        row.satisfied_by.join(", "),
        row.allocated_functions.join(", "),
    );
    (by, functions, row.tbds.len())
}

#[test]
fn a_part_does_what_its_type_does() {
    for (text, by, functions, open) in [
        ("part def House { part pot : Kettle; satisfy Tight by pot; }", "pot", "Boil, Hold", 0),
        ("part def House { part pot : Kettle; satisfy Tight by pot.lid; }", "pot.lid", "Shut", 0),
        // A seal does nothing itself: the cover does.
        ("part def House { part pot : Kettle; satisfy Tight by pot.lid.seal; }", "pot.lid.seal", "Shut", 1),
        // Inherited, here and inside.
        ("part def House { part pot : Kettle; } part def Villa :> House { satisfy Tight by pot; }", "pot", "Boil, Hold", 0),
        ("part def House { part pot : Kettle; satisfy Tight by pot.foot; }", "pot.foot", "Boil, Hold", 0),
        // From the package.
        ("part pot : Kettle; satisfy Tight by pot.lid;", "pot.lid", "Shut", 0),
        ("part pot { part top : Cover; perform action stir; } satisfy Tight by pot;", "pot", "stir", 0),
        ("part pot { part top : Cover; } satisfy Tight by pot.top;", "pot.top", "Shut", 0),
        ("requirement tight : Tight; part pot : Kettle; satisfy tight by pot;", "pot", "Boil, Hold", 0),
        ("requirement both { requirement tight : Tight; satisfy tight by pot; } part pot : Kettle;", "pot", "Boil, Hold", 0),
        // Two parts of one name.
        ("part def House { part pot : Kettle; satisfy Tight by pot; } part def Barn { part pot : Cover; }", "pot", "Boil, Hold", 0),
        ("part def Tap { satisfy Tight; }", "Tap", "", 0),
        ("", "", "", 0),
    ] {
        let expected = (by.to_string(), functions.to_string(), open);
        assert_eq!(satisfied(text), expected, "{text}");
    }
}

#[test]
fn a_part_that_says_itself_what_it_satisfies() {
    for (text, by, functions) in [
        ("part pot : Kettle { satisfy Tight; }", "pot", "Boil, Hold"),
        ("part def House { part pot : Kettle { satisfy Tight; } }", "pot", "Boil, Hold"),
        ("part def House { part pot : Kettle { satisfy Tight by lid; } }", "pot.lid", "Shut"),
        ("part house { part pot : Kettle { satisfy Tight; } }", "house.pot", "Boil, Hold"),
        ("part def House { part pot : Vessel; } part def Villa :> House { part :>> pot : Kettle { satisfy Tight; } }", "pot", "Boil, Hold"),
    ] {
        let expected = (by.to_string(), functions.to_string(), 0);
        assert_eq!(satisfied(text), expected, "{text}");
    }
}

#[test]
fn a_hollow_limit_is_told_also_after_its_test() {
    let model = read("package P { requirement def <'R-1'> A { attribute a : Real = 1.0 [W]; require constraint { a <= a } } }");
    let report =
        VerificationReport::from_verdicts("m", vec![verdict("R-1", "A", Verdict::Pass, "")]);
    let text = render_trace_matrix_markdown(&build_trace_matrix("m", &model, Some(&report)));
    assert!(text.contains("**Evidence:** 0 constrained requirement(s) rely only on model values (not verification evidence) | 1 hollow"), "{text}");
}

/// A field with one of the signs that divide the fields of a CSV file stands in quotes.
#[test]
fn the_fields_of_the_csv_file() {
    let model = read("package P { requirement def <'R-1'> A; }");
    for (scenario, field) in [
        ("a b", "a b"),
        ("a,b", "\"a,b\""),
        ("a\"b", "\"a\"\"b\""),
        ("a\nb", "\"a\nb\""),
        ("a\rb", "\"a\rb\""),
    ] {
        let report = VerificationReport::from_verdicts(
            "m",
            vec![verdict("R-1", "A", Verdict::Pass, scenario)],
        );
        let text = render_trace_matrix_csv(&build_trace_matrix("m", &model, Some(&report)));
        assert!(
            text.ends_with(&format!(",pass,{field},verification,\n")),
            "{text}"
        );
    }
}
