//! Which requirements depend on each other, and by what. A pair that is missed is a conflict that
//! is found late.

use sysml_analyze::{
    compute_codependence, render_codependence_markdown, CodependenceReport,
    RequirementPairCoupling, TensionDriver,
};

const EVIDENCE: &str = "{ doc /* [evidence] measured */ }";

fn report(body: &str, queries: &[&str]) -> CodependenceReport {
    let source = format!("package P {{ {body} }}");
    let lifted = sysml_lift::lift_sysml_source("m.sysml", &source);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let queries: Vec<_> = queries.iter().map(|q| q.to_string()).collect();
    compute_codependence("m", &lifted.model, &queries, 10.0)
}

/// `name` (with an id before it) asks for `v op limit`.
fn limit(name: &str, op: &str, limit: f64) -> String {
    format!(
        "requirement def {name} {{ attribute v {EVIDENCE} attribute limit = {limit:?}; \
         require constraint {{ v {op} limit }} }}"
    )
}

fn by(name: &str, value: &str) -> String {
    format!("satisfy requirement : {name} {{ attribute :>> v = {value}; }}")
}

/// `A-B: relationship` of each pair.
fn pairs(r: &CodependenceReport) -> Vec<String> {
    let say = |p: &RequirementPairCoupling| format!("{}-{}: {}", p.req_a, p.req_b, p.relationship);
    r.pairs.iter().map(say).collect()
}

/// Two requirements pull one value in different directions. However many others the model has.
#[test]
fn a_tension_is_found_in_a_large_model() {
    let mut body = [limit("Low", "<=", 5.0), limit("High", ">=", 1.0)].concat();
    body += "part def Small { attribute w = 2.0; } part def One { part s : Small; ";
    body += &(by("Low", "s.w") + "} part def Two { part s : Small; " + &by("High", "s.w") + "}");
    for i in 0..20 {
        body += &limit(&format!("Big{i}"), "<=", 1e6);
        body += &format!(
            "part def Part{i} {{ attribute w = 1000.0; {} }}",
            by(&format!("Big{i}"), "w")
        );
    }
    let r = report(&body, &[]);
    assert_eq!(pairs(&r), ["Low-High: competing"]);
    let driver = &r.pairs[0].sensitivity_drivers[0];
    assert_eq!(driver.parameter, "Small.w");
    assert_eq!((driver.req_a_delta, driver.req_b_delta), (-0.4, 0.4));
    assert_eq!(
        (r.competing_pairs, r.coupled_pairs, r.conflicting_pairs),
        (1, 1, 0)
    );
}

/// What moves both in one direction couples them and is no tension.
#[test]
fn values_that_help_both() {
    let of = |a: &str, b: &str| {
        let body = format!(
            "{} {} part def Cell {{ attribute w = 2.0; attribute u = 1.0; }} \
             part def One {{ part s : Cell; {} }} part def Two {{ part s : Cell; {} }}",
            limit("Low", "<=", 5.0),
            limit("Also", "<=", 9.0),
            by("Low", a),
            by("Also", b),
        );
        report(&body, &["Low", "Also"])
    };
    let r = of("s.w", "s.w");
    assert_eq!(pairs(&r), ["Low-Also: coupled"]);
    assert_eq!(r.pairs[0].sensitivity_drivers[0].kind, "synergistic");
    let r = of("s.w", "s.w * s.w");
    assert_eq!(r.pairs[0].sensitivity_drivers.len(), 1);
    // The larger of several effects counts.
    let r = of("s.w", "s.u - s.w");
    assert_eq!(pairs(&r), ["Low-Also: competing"]);
    let r = of("s.w", "s.u");
    assert_eq!(pairs(&r), ["Low-Also: independent"]);
    assert_eq!(r.coupled_pairs, 0);
}

/// What is worse stands first.
#[test]
fn a_tension_stands_before_the_others() {
    let body = format!(
        "requirement def A; requirement def B; {} {} part def Box {{ attribute w = 2.0; {} {} }} \
         part def Other {{ satisfy A; satisfy B; }}",
        limit("Low", "<=", 5.0),
        limit("High", ">=", 1.0),
        by("Low", "w"),
        by("High", "w"),
    );
    let expected = ["Low-High: competing", "A-B: coupled"];
    assert_eq!(pairs(&report(&body, &[])), expected);
}

/// No battery is right for both.
#[test]
fn requirements_that_cannot_hold_together() {
    let body = format!(
        "{} {} {} part def Light {{ attribute w = 1.0; }} part def Heavy {{ attribute w = 5.0; }} \
         variation part def Battery {{ variant part light : Light; variant part heavy : Heavy; }} \
         part def Box {{ part b : Battery; attribute u = 1.0; {} {} {} }}",
        limit("<'R-1'> Low", "<=", 2.0),
        limit("<'R-2'> High", ">=", 4.0),
        limit("<'R-3'> Other", "<=", 4.0),
        by("Low", "b.w"),
        by("High", "b.w"),
        by("Other", "u"),
    );
    let r = report(&body, &[]);
    assert_eq!(
        pairs(&r),
        [
            "R-1 (Low)-R-2 (High): conflict",
            "R-1 (Low)-R-3 (Other): coupled",
            "R-2 (High)-R-3 (Other): coupled",
        ]
    );
    assert_eq!(
        (r.conflicting_pairs, r.competing_pairs, r.coupled_pairs),
        (1, 0, 3)
    );
    let in_core: Vec<_> = r.pairs.iter().map(|p| p.in_unsat_core).collect();
    assert_eq!(in_core, [true, false, false]);
}

/// Every way to name a requirement, and what is no name of one.
#[test]
fn a_requirement_is_found_by_its_names() {
    let same = "package A { requirement def <'A-1'> Power; requirement def <'X-1'> Cost; }
        package Out { package B { requirement def <'B-1'> Power; } }";
    for (query, found) in [
        ("A::Power", "A-1 (A::Power)"),
        ("P::A::Power", "A-1 (A::Power)"),
        ("a::power", "A-1 (A::Power)"),
        (" B::Power ", "B-1 (Out::B::Power)"),
        ("A-1", "A-1 (A::Power)"),
        ("'a-1'", "A-1 (A::Power)"),
        ("Cost", "X-1 (Cost)"),
        ("A::Cost", "X-1 (Cost)"),
    ] {
        let r = report(same, &[query]);
        assert!(r.missing_requirements.is_empty(), "{query}: {r:?}");
        let other = if found.starts_with("X") { "A-1" } else { "X-1" };
        let r = report(same, &[query, other]);
        assert!(
            r.pairs[0]
                .req_a
                .ends_with(found.split_once("::").map_or(found, |f| f.1)),
            "{query}: {r:?}"
        );
        assert!(r.pairs[0].req_b.starts_with(other), "{query}: {r:?}");
    }
    let r = report(same, &["Power", "Nothing", "Cost"]);
    assert_eq!(r.missing_requirements, ["Power (ambiguous)", "Nothing"]);
    assert!(r.pairs.is_empty());
}

/// None named: all that are coupled. One: it with all others. More: those among each other.
#[test]
fn what_is_asked_for_is_shown() {
    let body = "requirement def A; requirement def B; requirement def C; requirement def D;
        part def Box { satisfy A; satisfy B; } part def Other { satisfy B; satisfy C; }";
    assert_eq!(pairs(&report(body, &[])), ["A-B: coupled", "B-C: coupled"]);
    assert_eq!(pairs(&report(body, &["C"])), ["C-B: coupled"]);
    assert_eq!(pairs(&report(body, &["B", "B"])), [""; 0]);
    assert_eq!(
        pairs(&report(body, &["C", "A", "B", "A"])),
        ["A-B: coupled", "C-B: coupled", "C-A: independent"]
    );
    assert_eq!(report(body, &[]).pairs[0].shared_parts, ["Box"]);
}

#[test]
fn a_refinement_couples_either_way() {
    for body in [
        "requirement def A; requirement def B :> A;",
        "requirement def B; requirement def A :> B;",
        "requirement def <'X-1'> A; requirement def B :> 'X-1';",
        "requirement def A; requirement def B { #refinement dependency B to A; }",
        "requirement def A; requirement def B; requirement whole : A; requirement share : B;
         #derivation connection { end #original ::> whole; end #derive ::> share; }",
        "package In { requirement def A; } requirement def B :> In::A;",
    ] {
        let r = report(body, &["A", "B"]);
        assert!(r.pairs[0].direct_refinement, "{body}: {r:#?}");
        assert_eq!(r.pairs[0].relationship, "coupled");
    }
    // Of two by one name, the one that is meant.
    let two = "package In { requirement def A; } package On { requirement def A; }
        requirement def B :> In::A;";
    assert!(report(two, &["In::A", "B"]).pairs[0].direct_refinement);
    assert!(!report(two, &["On::A", "B"]).pairs[0].direct_refinement);
}

/// A requirement in use with values of its own stands for its definition, by whatever name.
#[test]
fn a_requirement_in_use_counts_for_its_definition() {
    for used in [
        "requirement mine : Low { attribute :>> limit = 4.0; } part def One { part s : Cell; WITH }",
        "part def One { part s : Cell; requirement mine : Low { attribute :>> limit = 4.0; } WITH }",
    ] {
        let body = format!(
            "{} {} part def Cell {{ attribute w = 2.0; }} {} part def Two {{ part s : Cell; {} }}",
            limit("Low", "<=", 5.0),
            limit("High", ">=", 1.0),
            used.replace("WITH", "satisfy mine { attribute :>> v = s.w; }"),
            by("High", "s.w"),
        );
        assert_eq!(pairs(&report(&body, &[])), ["Low-High: competing"], "{used}");
    }
}

/// `self.w` and `w` are one value.
#[test]
fn the_same_value_is_shared() {
    let body = format!(
        "{} {} part def Box {{ attribute w = 2.0; {} {} }}",
        limit("Low", "<=", 5.0),
        limit("High", "<=", 1.0),
        by("Low", "self.w"),
        by("High", "w"),
    );
    assert_eq!(report(&body, &[]).pairs[0].shared_bindings, ["Box.w"]);
}

#[test]
fn a_report_without_pairs() {
    let r = report("requirement def A; requirement def B;", &["C"]);
    assert_eq!(
        render_codependence_markdown(&r),
        "# Requirement Co-Dependence — `m`

- **Requirements:** 2 | **Coupled pairs:** 0 | **Competing:** 0 | **Conflicting:** 0 (±10.0% sensitivity)
- **Missing requirements:** C

No coupled requirement pairs found.
"
    );
}

/// Every signal is shown, and only those that there are.
#[test]
fn a_report_shows_each_signal() {
    let of = |names: [&str; 2]| names.map(String::from).to_vec();
    let driver = |parameter: &str, kind: &str, delta: f64| TensionDriver {
        parameter: parameter.into(),
        req_a_delta: delta,
        req_b_delta: 0.5,
        kind: kind.into(),
    };
    let all = RequirementPairCoupling {
        req_a: "A".into(),
        req_b: "B".into(),
        relationship: "conflict".into(),
        in_unsat_core: true,
        direct_refinement: true,
        shared_parts: of(["p", "q"]),
        shared_bindings: of(["p.v", "q.v"]),
        shared_budget_contributors: of(["m", "n"]),
        shared_states_or_safety: of(["s", "t"]),
        shared_logic_predicates: of(["f", "g"]),
        shared_logic_terms: of(["x", "y"]),
        sensitivity_drivers: vec![
            driver("p.w", "competing", -2e-7),
            driver("q.w", "synergistic", 3.0),
        ],
    };
    let none = RequirementPairCoupling {
        relationship: "independent".into(),
        in_unsat_core: false,
        direct_refinement: false,
        shared_parts: vec![],
        shared_bindings: vec![],
        shared_budget_contributors: vec![],
        shared_states_or_safety: vec![],
        shared_logic_predicates: vec![],
        shared_logic_terms: vec![],
        sensitivity_drivers: vec![],
        ..all.clone()
    };
    let r = CodependenceReport {
        pairs: vec![all, none],
        ..report("", &[])
    };
    let text = render_codependence_markdown(&r);
    let table = text.split_once("|---|---|---|---|\n").unwrap().1;
    assert_eq!(
        table,
        "| `A` | `B` | **conflict** | unsat_core ; refinement ; parts: p, q ; bindings: p.v, q.v ; \
         budget: m, n ; states/safety: s, t ; logic_pred: f, g ; logic_terms: x, y ; \
         sensitivity: p.w (competing, Δa=-0.0000002, Δb=+0.5); q.w (synergistic, Δa=+3, Δb=+0.5) |
| `A` | `B` | **independent** | — |
"
    );
}
