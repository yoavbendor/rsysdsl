//! The design points that `trade-study` recommends, and the values that `what-if` names. A good
//! point that is left out, or a bad one that is called good, is a wrong decision.

use sysml_analyze::{
    render_trade_study_markdown, render_what_if_markdown, run_trade_study_with, run_what_if_with,
    BudgetLimits, TradeOptions, TradeStudyReport, Verdict, WhatIfReport,
};

const EVIDENCE: &str = "{ doc /* [evidence] measured */ }";

fn model(body: &str) -> sysml_ir::Model {
    let lifted = sysml_lift::lift_sysml_source("m.sysml", &format!("package P {{ {body} }}"));
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    lifted.model
}

fn study(body: &str, opts: &TradeOptions) -> TradeStudyReport {
    run_trade_study_with(&model(body), opts).unwrap()
}

fn what_if(body: &str, opts: &TradeOptions) -> WhatIfReport {
    run_what_if_with(&model(body), 10.0, opts).unwrap()
}

fn range(text: &str, grid: usize) -> TradeOptions {
    TradeOptions {
        ranges: vec![text.parse().unwrap()],
        grid,
        ..Default::default()
    }
}

fn role(name: &str, value: &str, role: &str) -> String {
    format!("attribute {name} : Real = {value} {{ @SysmlStdBudget::BudgetRole {{ role = \"{role}\"; }} }}")
}

/// A choice of batteries by mass (kg) and cost in a `Car`.
fn batteries(of: &[(&str, &str, &str)], car: &str) -> String {
    let mut out = String::new();
    for (name, mass, cost) in of {
        let mass = role("m", &format!("{mass} [kg]"), "mass");
        out += &format!("part def {name} {{ {mass} {} }} ", role("c", cost, "cost"));
    }
    let variants = of
        .iter()
        .map(|(name, ..)| format!("variant part v{name} : {name};"));
    let variants: String = variants.collect();
    out + &format!(
        "variation part def Battery {{ {variants} }} part def Car {{ part b : Battery; {car} }}"
    )
}

fn best(r: &TradeStudyReport) -> Vec<&str> {
    let best = r.points.iter().filter(|p| p.pareto_optimal);
    best.map(|p| p.id.as_str()).collect()
}

/// A point is best if no other is at least as good in all and better in one.
#[test]
fn the_best_points() {
    let all = [
        ("A", "1.0", "9.0"),
        ("B", "2.0", "5.0"),
        ("C", "3.0", "5.0"),
        ("D", "4.0", "4.0"),
        ("E", "2.0", "6.0"),
    ];
    let r = study(&batteries(&all, ""), &TradeOptions::default());
    assert_eq!(best(&r), ["vA", "vB", "vD"]);
    assert_eq!(r.objectives, ["min mass_kg", "min unit_cost_usd"]);
    assert_eq!(
        (r.pareto_count, r.feasible_count, r.total_combinations),
        (3, 5, 5)
    );
    // Two that are the same are both best.
    let r = study(
        &batteries(&[all[0], ("F", "1.0", "9.0"), all[2]], ""),
        &TradeOptions::default(),
    );
    assert_eq!(best(&r), ["vA", "vF", "vC"]);
    // A difference counts however small it is.
    let small = [("A", "0.0000002", "1.0"), ("B", "0.0000001", "1.0")];
    assert_eq!(
        best(&study(&batteries(&small, ""), &TradeOptions::default())),
        ["vB"]
    );
    let tiny = [("A", "0.0000000002", "1.0"), ("B", "0.0000000001", "1.0")];
    assert_eq!(
        best(&study(&batteries(&tiny, ""), &TradeOptions::default())),
        ["vB"]
    );
}

/// A mass that no total counts leaves the total unknown, and that is not compared.
#[test]
fn a_mass_that_is_not_known() {
    let body = format!(
        "part def A {{ {} {} }} part def B {{ attribute m : Real = 2.0 [kg]; {} }} \
         variation part def Battery {{ variant part vA : A; variant part vB : B; }} \
         part def Car {{ part b : Battery; }}",
        role("m", "1.0 [kg]", "mass"),
        role("c", "9.0", "cost"),
        role("c", "5.0", "cost"),
    );
    let r = study(&body, &TradeOptions::default());
    assert_eq!(r.objectives, ["min unit_cost_usd"]);
    assert_eq!(best(&r), ["vB"]);
}

/// A choice that says no mass counts as 0, and looks best: that is told.
#[test]
fn a_choice_that_says_no_mass() {
    let of = |bodies: [&str; 3]| {
        let [a, b, c] = bodies;
        let body = format!(
            "part def Cell {{ {} }} part def Lid {{ attribute size = 1.0; }} \
             part def A {{ {a} }} part def B {{ {b} }} part def C {{ {c} }} \
             variation part def Battery {{ variant part vA : A; variant part vB : B; variant part vC : C; }} \
             part def Car {{ part b : Battery; }}",
            role("m", "3.0 [kg]", "mass"),
        );
        let r = study(&body, &TradeOptions::default());
        let told = r.unsaid.iter().map(|u| {
            assert_eq!(u.variation, "Battery");
            format!("{} {}", u.variant, u.role)
        });
        (told.collect::<Vec<_>>(), render_trade_study_markdown(&r))
    };
    let (kg, none) = (role("m", "2.0 [kg]", "mass"), role("m", "0.0 [kg]", "mass"));
    let (dollars, watts) = (role("c", "5.0", "cost"), role("p", "5.0 [W]", "power"));
    let (told, text) = of([&kg, "part lid : Lid;", "part cell : Cell;"]);
    assert_eq!(told, ["vB mass"]);
    let line = "- **Warning:** `vB` of `Battery` says no mass, and another choice does: \
                it counts as 0. Give it its mass, or `0.0` if it has none.\n";
    assert!(text.contains(line), "{text}");
    // It can have none, and say so; and it can be open.
    let open = "attribute m : Real { @TbdMetadata::TBD { reason = \"later\"; } \
                @SysmlStdBudget::BudgetRole { role = \"mass\"; } }";
    for said in [&none[..], open, "attribute loose : Real = 1.0 [kg];"] {
        assert_eq!(of([&kg, said, &kg]).0, [""; 0], "{said}");
    }
    assert_eq!(of([&kg, &none, &none]).0, [""; 0]);
    let (told, text) = of(["", "", ""]);
    assert_eq!(told, [""; 0]);
    assert!(!text.contains("Warning"));
    assert_eq!(
        of([&dollars, &watts, ""]).0,
        ["vA power", "vC power", "vB cost", "vC cost"]
    );
}

/// The margin to a limit is to be large, whatever way the limit goes.
#[test]
fn the_margin_counts() {
    for (op, limit, good) in [("<=", 9.0, "Box.a=1"), (">=", 0.0, "Box.a=3")] {
        let body = format!(
            "requirement def R {{ attribute v {EVIDENCE} attribute limit = {limit:?}; require constraint {{ v {op} limit }} }} \
             part def Box {{ attribute a = 1.0; satisfy requirement : R {{ attribute :>> v = a; }} }}"
        );
        let r = study(&body, &range("Box.a=1..3", 3));
        assert_eq!(best(&r), [good]);
        assert_eq!(r.objectives, ["max margin R@Box"]);
    }
}

/// Points that break a limit are never best, and a value that is missing decides nothing.
#[test]
fn a_point_has_to_keep_the_limits() {
    let needs = format!(
        "requirement def R {{ attribute v {EVIDENCE} attribute limit = 2.0; require constraint {{ v <= limit }} }} \
         requirement def S {{ attribute v {EVIDENCE} attribute w {EVIDENCE} require constraint {{ v <= 1.0 and w <= 1.0 }} }} "
    );
    let of = |car: &str, max: Option<f64>| {
        let all = [("A", "1.0", "1.0"), ("B", "3.0", "0.5")];
        let opts = TradeOptions {
            limits: BudgetLimits {
                max_mass_kg: max,
                ..BudgetLimits::default()
            },
            ..Default::default()
        };
        study(&(needs.clone() + &batteries(&all, car)), &opts)
    };
    let r = of("satisfy requirement : R { attribute :>> v = b.m; }", None);
    assert_eq!((r.status, best(&r)), (Verdict::Pass, vec!["vA"]));
    assert_eq!(r.points[1].failed_checks, ["R@Car `v <= limit` short by 1"]);
    let r = of("", Some(0.5));
    assert_eq!((r.status, best(&r)), (Verdict::Fail, vec![]));
    assert!(r.objectives.is_empty());
    let r = of("satisfy requirement : S { attribute :>> v = b.c; }", None);
    assert_eq!((r.status, best(&r)), (Verdict::Unknown, vec![]));
    assert_eq!(r.points[0].unknown_checks.len(), 1);
    // All points break something, also those with something unknown.
    let r = of(
        "satisfy requirement : S { attribute :>> v = b.c; }",
        Some(0.5),
    );
    assert_eq!(r.status, Verdict::Fail);
    let r = study("part def Car;", &TradeOptions::default());
    assert_eq!(r.status, Verdict::NotApplicable);
}

#[test]
fn nine_points_without_a_number_of_them() {
    let body = format!("part def Box {{ {} }}", role("m", "1.0 [kg]", "mass"));
    assert_eq!(study(&body, &range("Box.m=1..9", 0)).total_combinations, 9);
    assert_eq!(study(&body, &range("Box.m=1..9", 3)).total_combinations, 3);
}

fn drivers(r: &WhatIfReport) -> Vec<(String, f64, f64, f64)> {
    let of = r.top_drivers.iter();
    of.map(|d| {
        (
            format!("{}.{}", d.element, d.attribute),
            d.low_total,
            d.high_total,
            d.swing,
        )
    })
    .collect()
}

/// Each value of a part that can be built, up and down by the percentage; the largest effect first.
#[test]
fn what_moves_the_mass() {
    let kg = |v: &str| role("m", &format!("{v} [kg]"), "mass");
    let body = format!(
        "package In {{ part def Cell {{ {} }} }} part def Pack {{ part c[3] : In::Cell; {} attribute idle = 7.0; attribute none = 0.0; }} \
         abstract part def Base {{ {} }} part def Own :> Base; part def Top {{ part p : Pack; part o : Own; }}",
        kg("10.0"),
        "part lid : Lid;",
        kg("5.0"),
    ) + &format!("part def Lid {{ {} }}", kg("2.0"));
    let r = what_if(&body, &TradeOptions::default());
    assert_eq!(
        drivers(&r),
        [
            ("Cell.m".to_string(), 34.0, 40.0, 6.0),
            ("Lid.m".to_string(), 36.8, 37.2, 0.4)
        ]
    );
    assert_eq!(
        (r.top_drivers[0].delta_pct, r.top_drivers[0].base_value),
        (10.0, 10.0)
    );
    // `idle` is tried too; what is 0 stays so.
    assert_eq!(r.parameters_evaluated, 3);
}

/// What counts is how much of the whole it moves.
#[test]
fn what_moves_a_very_small_mass() {
    let body = format!("part def Chip {{ {} }}", role("m", "0.000001 [kg]", "mass"));
    let r = what_if(&body, &TradeOptions::default());
    assert_eq!(drivers(&r), [("Chip.m".to_string(), 9e-7, 1.1e-6, 2e-7)]);
}

/// The ends of a range are what it is tried at.
#[test]
fn what_a_range_moves() {
    let body = format!(
        "part def Box {{ {} {} }}",
        role("m", "2.0 [kg]", "mass"),
        role("c", "3.0", "cost")
    );
    let r = what_if(&body, &range("Box.m=1..5", 2));
    assert_eq!(drivers(&r), [("Box.m".to_string(), 1.0, 5.0, 4.0)]);
    assert_eq!(
        (r.parameters_evaluated, r.top_drivers[0].delta_pct),
        (1, 0.0)
    );
}

#[test]
fn no_more_than_fifteen_are_shown() {
    let mut body = String::new();
    for i in 1..=20 {
        body += &format!(
            "part def Box{i} {{ {} }} ",
            role("m", &format!("{i}.0 [kg]"), "mass")
        );
    }
    let r = what_if(&body, &TradeOptions::default());
    assert_eq!((r.parameters_evaluated, r.top_drivers.len()), (20, 15));
    assert_eq!(r.top_drivers[0].element, "Box20");
}

#[test]
fn the_whole_reports() {
    let body = format!(
        "requirement def R {{ attribute v {EVIDENCE} attribute limit = 2.0; require constraint {{ v <= limit }} }} requirement def Alone; \
         requirement def S {{ attribute v {EVIDENCE} attribute w {EVIDENCE} require constraint {{ v <= 2.0 or w <= 1.0 }} }} {}",
        batteries(&[("A", "1.0", "5.0"), ("B", "1.5", "6.0"), ("C", "3.0", "1.0")],
        "satisfy requirement : R { attribute :>> v = b.m; } satisfy Alone; attribute loose : Real = 1.0 [kg]; \
         satisfy requirement : S { attribute :>> v = b.m; }"),
    );
    let shown = [
        render_trade_study_markdown(&study(&body, &TradeOptions::default())),
        render_trade_study_markdown(&study("part def Box;", &TradeOptions::default())),
        render_what_if_markdown(&what_if(&body, &TradeOptions::default())),
        render_what_if_markdown(&what_if("part def Box;", &TradeOptions::default())),
    ];
    for (shown, expected) in shown.iter().zip(REPORTS) {
        assert_eq!(shown, expected);
    }
}

const REPORTS: [&str; 4] = [
    "\
# Product-Line Trade Study & Pareto Frontier

- **Variations:** 1 | **Points:** 3 | **Feasible:** 2 | **Pareto-Optimal:** 1
- **Totals of:** Car
- **Objectives:** min unit_cost_usd, max margin R@Car
- **Constraint `R@Car`:** `v <= limit`
- **Constraint `S@Car`:** `(v <= 2) or (w <= 1)`
- **Unbound:** `S.w` (satisfied by `Car`)
- **No binding:** Alone (Alone) satisfied by Car
- **Untracked (no budget role):** `Car.loose` [kg]

- **`[PARETO]` vA**: mass —, power 0 W, cost 5; margins: R@Car +1
- **`[FEASIBLE]` vB**: mass —, power 0 W, cost 6; margins: R@Car +0.5
- **`[INFEASIBLE]` vC**: mass —, power 0 W, cost 1; margins: R@Car -1 — fails: R@Car `v <= limit` short by 1 — unknown: S@Car: `w`: evidence without a value
",
    "\
# Product-Line Trade Study & Pareto Frontier

- **Status:** NOT APPLICABLE (no variation usage and no `--range`)
- **Variations:** 0 | **Points:** 0 | **Feasible:** 0 | **Pareto-Optimal:** 0
- **Totals of:** Box

",
    "\
# What-If Tornado Sensitivity (±10.0% Perturbation)

- **Design point:** vA
- **Parameters Evaluated:** 7 | **Top Drivers Shown:** 2

- **`A.c`** (base 5): moves `cost` from 4.5 to 5.5 (**swing 1**)
- **`A.m`** (base 1): moves `margin R@Car` from 1.1 to 0.9 (**swing 0.2**)
",
    "\
# What-If Tornado Sensitivity (±10.0% Perturbation)

- **Parameters Evaluated:** 0 | **Top Drivers Shown:** 0

",
];
