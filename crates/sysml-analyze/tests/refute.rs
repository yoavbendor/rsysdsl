//! Whether some design keeps all requirements (`rsysdsl refute`). A wrong answer calls a set of
//! requirements impossible that is not, or the other way round.

use sysml_analyze::{
    refute_with, render_refute_markdown, RefuteLimits, RefuteOptions, RefuteReport,
};
use sysml_ir::{Model, Verdict};

fn model(sysml: &str) -> Model {
    let lifted = sysml_lift::lift_sysml_source("m.sysml", sysml);
    let errors = (&lifted.parse_errors, &lifted.unsupported);
    assert!(errors.0.is_empty() && errors.1.is_empty(), "{errors:?}");
    lifted.model
}

fn options(ranges: &[&str], grid: usize) -> RefuteOptions {
    RefuteOptions {
        ranges: ranges.iter().map(|r| r.parse().unwrap()).collect(),
        grid,
        ..RefuteOptions::default()
    }
}

fn refuted(body: &str, opts: &RefuteOptions) -> RefuteReport {
    refute_with(&model(&format!("package P {{ {body} }}")), opts).unwrap()
}

/// A requirement that `v` is under `limit`, with the unit of both.
fn under(name: &str, op: &str, limit: &str) -> String {
    format!(
        "requirement def {name} {{ attribute v {EVIDENCE} attribute limit = {limit}; \
         require constraint {{ v {op} limit }} }}"
    )
}

const EVIDENCE: &str = "{ doc /* [evidence] measured */ }";

fn satisfied(req: &str, by: &str, value: &str) -> String {
    format!("satisfy requirement : {req}{by} {{ attribute :>> v = {value}; }}")
}

#[test]
fn a_requirement_that_two_parts_satisfy_is_checked_for_each() {
    let body = |left: &str, right: &str| {
        format!(
            "{} part def Cell {{ attribute t = 10.0; }} part def Pack {{ part left : Cell; part right : Cell; {} {} }}",
            under("Cool", "<=", "50.0"),
            satisfied("Cool", " by left", left),
            satisfied("Cool", " by right", right),
        )
    };
    let opts = options(&["Cell.t=10..20"], 2);
    let ok = refuted(&body("left.t", "right.t * 2.0"), &opts);
    assert_eq!(ok.status, Verdict::Pass, "{ok:#?}");
    for (left, right, core) in [
        ("left.t", "right.t * 9.0", "Cool@Pack.right"),
        ("left.t * 9.0", "right.t", "Cool@Pack.left"),
    ] {
        let r = refuted(&body(left, right), &opts);
        assert_eq!(r.status, Verdict::Fail, "{r:#?}");
        let ids: Vec<_> = r.minimal_unsat_core.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, [core]);
    }
}

#[test]
fn small_limits_keep_their_digits() {
    let body = format!(
        "{} part def Clock {{ attribute jitter = 0.0000004; {} }}",
        under("Steady", "<=", "0.0000001"),
        satisfied("Steady", "", "jitter"),
    );
    let r = refuted(&body, &options(&["Clock.jitter=0.0000003..0.0000009"], 3));
    let rx = &r.relaxations[0];
    assert_eq!(rx.current_limit, Some(1e-7));
    assert_eq!(rx.required_limit, Some(3e-7));
    assert_eq!(rx.delta, 2e-7);
    assert_eq!(rx.witness_variant, "Clock.jitter=0.0000003");
    let r = refuted(&body, &options(&["Clock.jitter=0..0.0000002"], 2));
    assert_eq!(r.boundaries[0].value, 1e-7);
}

#[test]
fn a_space_of_very_many_points_is_refused() {
    let ranges: Vec<String> = (0..64).map(|i| format!("Box.a{i}=0..1")).collect();
    let attrs: String = (0..64).map(|i| format!("attribute a{i} = 0.5; ")).collect();
    let m = model(&format!("package P {{ part def Box {{ {attrs} }} }}"));
    let ranges: Vec<&str> = ranges.iter().map(String::as_str).collect();
    let e = refute_with(&m, &options(&ranges, 2)).unwrap_err();
    assert!(e.contains("points (> 20000)"), "{e}");
}

/// `x < 5` is not kept by `x = 5`: the limit has to go beyond what the design needs.
#[test]
fn a_strict_limit_says_that_it_has_to_go_beyond() {
    for (op, limit, want) in [
        ("<", "1.0", "from `1` to **more than `2`**"),
        ("<=", "1.0", "from `1` to **`2`**"),
        (">", "9.0", "from `9` to **less than `3`**"),
        (">=", "9.0", "from `9` to **`3`**"),
    ] {
        let body = format!(
            "{} part def Box {{ attribute a = 2.5; {} }}",
            under("R", op, limit),
            satisfied("R", "", "a"),
        );
        let text = render_refute_markdown(&refuted(&body, &options(&["Box.a=2..3"], 2)));
        assert!(text.contains(want), "{text}");
    }
}

/// A package can say who satisfies a requirement as well as the part itself.
#[test]
fn a_satisfy_beside_the_part_is_in_the_problem() {
    let body = format!(
        "{} part def Box {{ attribute a = 2.5; }} part def Top {{ part box : Box; }} {}",
        under("R", "<=", "1.0"),
        satisfied("R", " by Box", "a"),
    );
    let r = refuted(&body, &options(&["Box.a=2..3"], 2));
    assert_eq!(r.status, Verdict::Fail, "{r:#?}");
}

fn mass_limit(kg: f64) -> RefuteOptions {
    RefuteOptions {
        limits: RefuteLimits {
            max_mass_kg: Some(kg),
            ..RefuteLimits::default()
        },
        ..RefuteOptions::default()
    }
}

fn role(name: &str, value: &str, role: &str) -> String {
    format!("attribute {name} : Real = {value} {{ @SysmlStdBudget::BudgetRole {{ role = \"{role}\"; }} }}")
}

/// A choice between a light and a heavy battery, which weigh 1 and 3 kg and draw 5 and 2 W.
fn batteries() -> String {
    let def = |name: &str, kg: &str, w: &str| {
        let roles = [
            role("m", kg, "mass"),
            role("p", w, "power"),
            role("c", kg, "cost"),
        ];
        format!("part def {name} {{ {} }} ", roles.join(" "))
    };
    format!(
        "{}{}variation part def Battery {{ variant part light : Light; variant part heavy : Heavy; }}",
        def("Light", "1.0 [kg]", "5.0 [W]"),
        def("Heavy", "3.0 [kg]", "2.0 [W]")
    )
}

/// The witnesses of `body` with the batteries under `limits`.
fn witnesses(body: &str, limits: RefuteLimits) -> Vec<String> {
    let opts = RefuteOptions {
        limits,
        ..RefuteOptions::default()
    };
    refuted(&format!("{} {body}", batteries()), &opts).witness_variants
}

#[test]
fn a_limit_on_the_total_holds_wherever_the_choice_is_used() {
    let car = "part def Car { part b : Battery; part spare : Battery; }";
    let [mass, power, cost] = [
        (Some(2.0), None, None),
        (None, Some(4.0), None),
        (None, None, Some(5.9)),
    ]
    .map(|(max_mass_kg, max_power_w, max_cost_usd)| RefuteLimits {
        max_mass_kg,
        max_power_w,
        max_cost_usd,
    });
    // Both places take the same battery: 2 kg or 6 kg, 10 W or 4 W. The limit itself is kept.
    assert_eq!(witnesses(car, mass.clone()), ["light"]);
    assert_eq!(witnesses(car, power), ["heavy"]);
    assert_eq!(witnesses(car, cost), ["light"]);
    // The same in a package of its own, in a part of a part, and in a part beside the definitions.
    let inner = "package Cars { part def Car { part b : Battery; part spare : Battery; } }";
    assert_eq!(witnesses(inner, mass.clone()), ["light"]);
    let nested = "part def Car { part rear { part b : Battery; part spare : Battery; } }";
    assert_eq!(witnesses(nested, mass.clone()), ["light"]);
    let beside = "part def Empty; part car : Empty { part b : Battery; part spare : Battery; }";
    let r = refuted(&format!("{} {beside}", batteries()), &mass_limit(2.0));
    assert_eq!(r.variations[0].usages, ["P.car.b", "P.car.spare"]);
}

#[test]
fn the_limit_on_a_total_is_named_with_its_unit() {
    let opts = RefuteOptions {
        limits: RefuteLimits {
            max_mass_kg: Some(0.5),
            max_power_w: Some(1.0),
            max_cost_usd: Some(0.5),
        },
        ..RefuteOptions::default()
    };
    let r = refuted(
        &format!("{} part def Car {{ part b : Battery; }}", batteries()),
        &opts,
    );
    let named: Vec<_> = r
        .active_constraints
        .iter()
        .map(|c| (c.id.as_str(), c.constraint.as_str(), c.unit.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("CLI-MAX-MASS", "total mass of Car <= 0.5 [kg]", "kg"),
            ("CLI-MAX-POWER", "total power of Car <= 1 [W]", "W"),
            ("CLI-MAX-COST", "total cost of Car <= 0.5", ""),
        ]
    );
}

#[test]
fn bounds_of_a_range_are_converted() {
    let body = format!(
        "part def Box {{ {} }} part def Top {{ part box : Box; }}",
        role("m", "2.0 [kg]", "mass")
    );
    for (range, lo, hi) in [
        ("Box.m=1500[g]..2.5[kg]", 1.5, 2.5),
        ("Box.m=1.5..2500[g]", 0.0015, 2.5),
        ("Top.box.m=2[kg]..2[kg]", 2.0, 2.0),
        ("Box.m=1..3", 1.0, 3.0),
    ] {
        let r = refuted(&body, &options(&[range], 2));
        assert_eq!((r.ranges[0].lo, r.ranges[0].hi), (lo, hi), "{range}");
        assert_eq!(r.ranges[0].owner, "Box");
        assert_eq!(r.ranges[0].unit.as_deref(), Some("kg"));
    }
    let bad = |range: &str| range.parse::<sysml_analyze::RangeSpec>().unwrap_err();
    assert!(bad("Box.m=3[kg]..2500[g]").contains("lower bound is above"));
    assert!(bad("Box.m=3[kg]..25[s]").contains("no factor converts"));
    assert!(bad("Box.m=3[kg..25").contains("unclosed"));
    let m = model(&format!("package P {{ {body} }}"));
    let e = refute_with(&m, &options(&["Box.m=1[s]..2[s]"], 2)).unwrap_err();
    assert!(
        e.contains("no factor converts") && e.contains("`Box.m`"),
        "{e}"
    );
}

/// Two ranges: 3 x 3 points, each boundary between the two that differ.
#[test]
fn boundaries_along_each_of_two_ranges() {
    let body = format!(
        "{} part def Box {{ attribute a = 1.0; attribute b = 1.0; {} }}",
        under("R", "<=", "3.5"),
        satisfied("R", "", "a + b"),
    );
    let r = refuted(&body, &options(&["Box.a=0..4", "Box.b=0..2"], 3));
    assert_eq!(r.total_variants_searched, 9);
    assert_eq!(
        r.witness_variants,
        [
            "0, Box.b=0",
            "0, Box.b=1",
            "0, Box.b=2",
            "2, Box.b=0",
            "2, Box.b=1"
        ]
        .map(|w| format!("Box.a={w}"))
    );
    let found = r.boundaries.iter().map(|b| {
        (
            b.at.as_str(),
            (b.value * 1e3).round(),
            b.feasible_side.as_str(),
        )
    });
    assert_eq!(
        found.collect::<Vec<_>>(),
        [
            ("Box.a=*, Box.b=2", 1500.0, "below"),
            ("Box.a=*, Box.b=0", 3500.0, "below"),
            ("Box.a=*, Box.b=1", 2500.0, "below"),
            ("Box.a=2, Box.b=*", 1500.0, "below"),
        ]
    );
}

/// Why each constraint without an answer has none, and the values that nobody gives.
fn open_values(r: &RefuteReport) -> Vec<String> {
    let name = |u: &sysml_analyze::design_space::UnboundAttr| {
        format!("{}.{} at {}", u.requirement, u.attribute, u.satisfied_by)
    };
    r.unbound.iter().map(name).collect()
}

#[test]
fn a_value_that_nobody_gives_leaves_it_open() {
    for formula in [
        "w <= limit",
        "-w <= limit",
        "abs(w) <= limit",
        "(if v > 0.0 ? w else v) <= limit",
        "v <= limit and w <= limit",
        "not (w > limit)",
        "w + 1.0 <= limit or w > 1000.0",
    ] {
        let body = format!(
            "requirement def R {{ attribute v {EVIDENCE} attribute w {EVIDENCE} attribute limit = 9.0; \
             require constraint {{ {formula} }} }} \
             part def Box {{ attribute a = 1.0; {} }}",
            satisfied("R", "", "a")
        );
        let r = refuted(&body, &options(&["Box.a=1..2"], 2));
        assert_eq!(r.status, Verdict::Unknown, "{formula}: {r:#?}");
        // Said once, though it is so at every point.
        assert_eq!(open_values(&r), ["R.w at Box"], "{formula}");
        assert_eq!(r.undecided.len(), 2);
        assert!(
            r.undecided[0].starts_with("Box.a=1 (R@Box"),
            "{:?}",
            r.undecided
        );
        assert!(!r.undecided[0].contains(" | "), "{:?}", r.undecided);
        assert!(r.minimal_unsat_core.is_empty());
    }
}

/// Only the points that fail nothing are open, and only what is unknown is a reason.
#[test]
fn points_that_fail_are_not_open() {
    let body = format!(
        "{} {} part def Box {{ attribute a = 1.0; {} satisfy requirement : S {{ attribute :>> v = a; }} }}",
        under("R", "<=", "1.5"),
        "requirement def S { attribute v { doc /* [evidence] x */ } attribute w { doc /* [evidence] x */ } \
         attribute u { doc /* [evidence] x */ } \
         require constraint { w <= v and u <= v } }",
        satisfied("R", "", "a"),
    );
    let r = refuted(&body, &options(&["Box.a=1..2"], 2));
    assert_eq!(r.status, Verdict::Unknown);
    assert_eq!(open_values(&r), ["S.u at Box", "S.w at Box"]);
    assert_eq!(r.undecided.len(), 1, "{:?}", r.undecided);
    assert!(
        r.undecided[0].starts_with("Box.a=1 (S@Box#1: "),
        "{:?}",
        r.undecided
    );
    assert!(r.undecided[0].contains(" | S@Box#2: "), "{:?}", r.undecided);
}

#[test]
fn a_total_can_be_what_a_requirement_is_about() {
    let kinds = [
        ("mass", "kg", 4.0),
        ("power", "W", 6.0),
        ("waste_heat", "W", 8.0),
        ("cost", "", 10.0),
    ];
    for (kind, unit, total) in kinds {
        let unit = if unit.is_empty() {
            String::new()
        } else {
            format!(" [{unit}]")
        };
        let body = |limit: f64, open: &str| {
            format!(
                "requirement def R {{ attribute v : Real {{ doc /* [evidence] x */ }} attribute limit : Real = {limit:?}{unit}; \
                 require constraint {{ v <= limit }} }} \
                 part def Cell {{ {} {} {} {} attribute a = 1.0; }} \
                 part def Box {{ part one : Cell; part two : Cell; {open} \
                 satisfy requirement : R {{ attribute :>> v {{ @SysmlStdBudget::BudgetTotal {{ role = \"{kind}\"; }} }} }} }}",
                role("m", "2.0 [kg]", "mass"),
                role("p", "3.0 [W]", "power"),
                role("h", "4.0 [W]", "waste_heat"),
                role("c", "5.0", "cost"),
            )
        };
        let opts = options(&["Cell.a=1..2"], 2);
        let kept = refuted(&body(total, ""), &opts);
        assert_eq!(kept.status, Verdict::Pass, "{kind}: {kept:#?}");
        let broken = refuted(&body(total - 1.0, ""), &opts);
        assert_eq!(broken.status, Verdict::Fail, "{kind}");
        assert_eq!(broken.relaxations[0].required_limit, Some(total));
        let open = format!(
            "part three {{ attribute x : Real {{ @SysmlStdBudget::BudgetRole {{ role = \"{kind}\"; }} \
             @TbdMetadata::TBD {{ category = \"value\"; reason = \"x\"; }} }} }}"
        );
        let r = refuted(&body(total, &open), &opts);
        assert_eq!(r.status, Verdict::Unknown, "{kind}: {r:#?}");
    }
}

/// The limit of a comparison: which side it is on, its unit, and which way it relaxes.
#[test]
fn the_limit_is_found_on_either_side() {
    for (formula, limit, unit, attribute, required) in [
        ("v <= limit", "1.0 [kg]", "kg", Some("limit"), Some(2.0)),
        ("limit >= v", "1.0 [kg]", "kg", Some("limit"), Some(2.0)),
        ("v >= limit", "9.0 [kg]", "kg", Some("limit"), Some(3.0)),
        ("limit <= v", "9.0 [kg]", "kg", Some("limit"), Some(3.0)),
        ("v <= limit", "1000.0 [g]", "g", Some("limit"), Some(2000.0)),
        ("v <= 1.0 [kg]", "0.0 [kg]", "kg", None, None),
        ("v * 1.0 <= 1000.0 [g]", "0.0 [kg]", "g", None, None),
        ("1000.0 [g] >= v * 1.0", "0.0 [kg]", "g", None, None),
    ] {
        let body = format!(
            "requirement def R {{ attribute v : Real {EVIDENCE} attribute limit : Real = {limit}; \
             require constraint {{ {formula} }} }} \
             part def Box {{ attribute m : Real = 2.5 [kg]; {} }}",
            satisfied("R", "", "m")
        );
        let r = refuted(&body, &options(&["Box.m=2..3"], 2));
        assert_eq!(r.status, Verdict::Fail, "{formula}: {r:#?}");
        let c = &r.minimal_unsat_core[0];
        assert_eq!(
            (c.unit.as_str(), c.limit_attribute.as_deref()),
            (unit, attribute),
            "{formula}"
        );
        assert_eq!(r.relaxations[0].required_limit, required, "{formula}");
        let delta = if unit == "g" {
            1000.0
        } else if limit.starts_with('9') {
            6.0
        } else {
            1.0
        };
        assert_eq!(r.relaxations[0].delta, delta, "{formula}");
    }
}

/// The point that needs the least, also when it is not the first and when several need the same.
#[test]
fn the_least_relaxation_wins() {
    let body = format!(
        "{} part def Box {{ attribute a = 1.0; {} }}",
        under("R", "<=", "0.0"),
        satisfied("R", "", "(a - 2.0) * (a - 2.0) + 1.0"),
    );
    let r = refuted(&body, &options(&["Box.a=0..4"], 5));
    let rx = &r.relaxations[0];
    assert_eq!((rx.witness_variant.as_str(), rx.delta), ("Box.a=2", 1.0));
    let r = refuted(&body, &options(&["Box.a=1..3"], 2));
    assert_eq!(r.relaxations[0].witness_variant, "Box.a=1");
}

/// Everything may stand in packages in packages, and a range may be on what a part inherits.
#[test]
fn a_model_in_packages_and_an_inherited_value() {
    let body = format!(
        "package Needs {{ {} }} package Base {{ part def Any {{ attribute m : Real = 1.0 [kg]; }} }} \
         package Design {{ part def Box :> Any {{ {} }} part def Top {{ part box : Box; }} }}",
        "requirement def R { attribute v : Real { doc /* [evidence] x */ } attribute limit : Real = 2.0 [kg]; \
         require constraint { v <= limit } }",
        satisfied("R", "", "m"),
    );
    let r = refuted(&body, &options(&["Box.m=1..3"], 3));
    assert_eq!(r.contexts, ["Top"]);
    assert_eq!(r.witness_variants, ["Box.m=1", "Box.m=2"]);
    assert_eq!(r.boundaries[0].value.round(), 2.0);
    // The range is that of the box alone, not of its base.
    let other = body.replace(
        "part def Top",
        "part def Other :> Any { satisfy requirement : R { attribute :>> v = m; } } part def Top",
    );
    let r = refuted(&other, &options(&["Box.m=3..4"], 2));
    let core: Vec<_> = r.minimal_unsat_core.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(core, ["R@Box"]);
}

#[test]
fn a_range_on_a_choice_is_refused() {
    let m = model(&format!(
        "package P {{ {} part def Car {{ part b : Battery; }} }}",
        batteries()
    ));
    let say = |range: &str| refute_with(&m, &options(&[range], 2)).unwrap_err();
    assert!(say("Car.b.m=1..2").contains("typed by the variation `Battery`"));
    assert!(say("Car.x.m=1..2").contains("has no part `x`"));
    assert!(say("Car.m=1..2").contains("has no attribute `m`"));
}

/// A reference to a part is not one more of it.
#[test]
fn a_reference_to_a_choice_is_no_choice() {
    let car = "part def Car { ref part b : Battery; part a : Light; }";
    let r = refuted(&format!("{} {car}", batteries()), &mass_limit(2.0));
    assert_eq!(r.status, Verdict::NotApplicable);
    // The totals are those of the parts that hold the choice, not of those that refer to it.
    let both = "part def Car { part b : Battery; } part def Shop { ref part b : Battery; }";
    let r = refuted(&format!("{} {both}", batteries()), &mass_limit(2.0));
    assert_eq!(r.contexts, ["Car"]);
}

#[test]
fn the_whole_report() {
    let body = format!(
        "{} {} {} requirement def Alone {{ attribute v = 1.0; require constraint {{ v > 0.0 }} }} \
         part def Car {{ part b : Battery; attribute a = 1.0; {} {} satisfy Alone; }}",
        batteries(),
        under("R", "<=", "0.5"),
        "requirement def Odd { attribute v { doc /* [evidence] x */ } require constraint { v <= 1.0 } }",
        satisfied("R", "", "a"),
        satisfied("Odd", "", "nothing.there"),
    );
    let mut opts = options(&["Car.a=1..2"], 2);
    opts.limits.max_mass_kg = Some(0.5);
    let text = render_refute_markdown(&refuted(&body, &opts));
    assert_eq!(text, FAILED);
    opts.limits.max_mass_kg = Some(1.5);
    let text = render_refute_markdown(&refuted(&body.replace("0.5", "1.5"), &opts));
    assert_eq!(text.split_once("satisfied by Car\n").unwrap().1, PASSED);
}

/// Parts that stand in the package itself weigh what they weigh.
#[test]
fn a_part_in_the_package_is_a_root() {
    let witness = |body: &str, kg: f64| {
        let r = refuted(&format!("{} {body}", batteries()), &mass_limit(kg));
        assert_eq!(r.contexts, ["car"], "{body}");
        r.witness_variants
    };
    assert_eq!(witness("part car { part b : Battery; }", 2.0), ["light"]);
    assert_eq!(
        witness("part def Car; part car : Car { part b : Battery; }", 2.0),
        ["light"]
    );
    assert_eq!(
        witness(
            "part def Car { part b : Battery; } part car : Car { part c : Battery; }",
            2.0
        ),
        ["light"]
    );
    assert_eq!(
        witness("part def Car { part b : Battery; } part car[3] : Car;", 2.0),
        [""; 0]
    );
    assert_eq!(
        witness("part def Car { part b : Battery; } part car[3] : Car;", 3.0),
        ["light"]
    );
}

/// What a part satisfies is judged wherever the part is used, also below one without a type.
#[test]
fn a_part_is_found_wherever_it_is_used() {
    for used in [
        "part box : Box;",
        "part shelf { part box : Box; }",
        "part def Shelf { part row { part box : Box; } }",
        "part def Shelf; part shelf : Shelf { part box : Box; }",
    ] {
        let body = format!(
            "{} part def Box {{ attribute a = 2.0; {} }} {used}",
            under("R", "<=", "1.0"),
            satisfied("R", "", "a"),
        );
        let r = refuted(&body, &options(&["Box.a=2..3"], 2));
        assert_eq!(r.status, Verdict::Fail, "{used}: {r:#?}");
    }
}

#[test]
fn a_strict_limit_that_is_just_reached() {
    for (op, want) in [
        (
            "<",
            "from `2` to **more than `2`** -> feasible via **`Box.b=2`**",
        ),
        (
            ">",
            "from `2` to **less than `2`** -> feasible via **`Box.b=2`**",
        ),
    ] {
        let body = format!(
            "{} part def Box {{ attribute a = 2.0; attribute b = 1.0; {} }}",
            under("R", op, "2.0"),
            satisfied("R", "", "a"),
        );
        let text = render_refute_markdown(&refuted(&body, &options(&["Box.b=2..3"], 2)));
        assert!(text.contains(want), "{text}");
    }
}

/// An assumption that does not hold makes the requirement ask for nothing.
#[test]
fn an_assumption_decides_if_a_requirement_applies() {
    for (assumed, want) in [
        ("v > 1.5", Verdict::Pass),
        ("v > 0.5", Verdict::Fail),
        ("w > 0.5", Verdict::Unknown),
        // Listed as not evaluated; nothing is left to search.
        ("v > nothing", Verdict::NotApplicable),
    ] {
        let body = format!(
            "requirement def R {{ attribute v {EVIDENCE} attribute w {EVIDENCE} attribute limit = 0.5; \
             assume constraint {{ {assumed} }} require constraint {{ v <= limit }} }} \
             part def Box {{ attribute a = 1.0; attribute b = 1.0; {} }}",
            satisfied("R", "", "a")
        );
        let r = refuted(&body, &options(&["Box.b=1..2"], 2));
        assert_eq!(r.status, want, "{assumed}: {r:#?}");
    }
}

#[test]
fn a_constraint_is_shown_as_it_is_meant() {
    let body = format!(
        "requirement def R {{ attribute v {EVIDENCE} attribute limit = 9.0; \
         require constraint {{ ((v + 1.0) * 2.0 <= limit * (limit + 1.0)) and ((v <= limit) or (v > 3.0)) }} }} \
         part def Box {{ attribute a = 1.0; {} }}",
        satisfied("R", " by self", "a")
    );
    let r = refuted(&body, &options(&["Box.a=1..2"], 2));
    let text: Vec<_> = r
        .active_constraints
        .iter()
        .map(|c| (c.id.as_str(), c.constraint.as_str()))
        .collect();
    assert_eq!(
        text,
        [
            ("R@Box#1", "((v + 1) * 2) <= (limit * (limit + 1))"),
            ("R@Box#2", "(v <= limit) or (v > 3)"),
        ]
    );
}

/// The only part of the model, satisfied from beside it.
#[test]
fn a_satisfy_beside_the_only_part() {
    let body = format!(
        "requirement def R {{ subject box : Box; require constraint {{ box.a <= 1.0 }} }} \
         part def Box {{ attribute a = 2.0; }} satisfy R by Box;"
    );
    let r = refuted(&body, &options(&["Box.a=2..3"], 2));
    assert_eq!(r.status, Verdict::Fail, "{r:#?}");
}

const FAILED: &str = "\
# Requirement Feasibility & Refutation Report

- **Status:** REFUTED (UNSAT — No Feasible Design) (4 design points searched)
- **Variation `Battery`** at Car.b: light (Light), heavy (Heavy)
- **Range `Car.a`:** 1 .. 2 (model value 1)
- **Resolution:** 2 grid points per range (endpoints included); boundaries bisected to 1e-6 of the range width; a feasible region narrower than one grid step can be missed
- **Constraint `R@Car`:** `v <= limit`
- **Constraint `CLI-MAX-MASS`:** `total mass of Car <= 0.5 [kg]`
- **Not evaluated `Odd@Car`:** `v <= 1` (binding `v = nothing.there` at `Car`: unresolved reference `nothing.there`)
- **No binding (not in the problem):** Alone (Alone) satisfied by Car

## Minimal Unsatisfiable Core (Conflicting Requirements)

- **`CLI-MAX-MASS`**: `total mass of Car <= 0.5 [kg]`

## Minimum Relaxations to Restore Feasibility

- Relax **`CLI-MAX-MASS`** (`--max-mass-kg`) from `0.5 kg` to **`1 kg`** -> not enough alone: **`light | Car.a=1`** still breaks `R@Car`
";
const PASSED: &str = "\
- **Feasible witnesses:** light | Car.a=1

## Feasibility Boundaries

- `Car.a` = **1.5** (feasible below; ±9.5e-7) at `light | Car.a=*`
";
