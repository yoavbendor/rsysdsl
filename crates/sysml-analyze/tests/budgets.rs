//! What a model weighs, draws, costs, and how long a signal takes through it, against the limits
//! that a team has for that. A sum that misses a part passes where it must not.

use sysml_analyze::budget::{
    analyze_budgets, render_budget_markdown, BudgetLimits, BudgetReport, RollupMode, UntrackedAttr,
};
use sysml_ir::Verdict;

/// An attribute that counts for `role`.
fn counts(name: &str, value: &str, role: &str) -> String {
    format!("attribute {name} : Real = {value} {{ @SysmlStdBudget::BudgetRole {{ role = \"{role}\"; }} }}")
}

/// The same for the sum of a part and all in it.
fn sum_of_all(name: &str, value: &str, role: &str) -> String {
    format!("attribute {name} : Real = {value} {{ @SysmlStdBudget::BudgetRole {{ role = \"{role}\"; aggregate = true; }} }}")
}

/// An attribute that counts for `role`, with a value that nobody knows yet.
fn open(name: &str, unit: &str, role: &str) -> String {
    format!(
        "attribute {name} : Real {{ @SysmlStdUnits::Unit {{ symbol = \"{unit}\"; }} \
         @SysmlStdBudget::BudgetRole {{ role = \"{role}\"; }} {OPEN} }}"
    )
}

const OPEN: &str = "@TbdMetadata::TBD { category = \"value\"; reason = \"to be measured\"; }";

fn limits() -> BudgetLimits {
    BudgetLimits {
        max_latency_ms: Some(25.0),
        min_fps: None,
        max_power_w: Some(10.0),
        max_mass_kg: Some(10.0),
        max_cost_usd: Some(10.0),
    }
}

fn whole(sysml: &str) -> BudgetReport {
    let lifted = sysml_lift::lift_sysml_source("m.sysml", sysml);
    let errors = (&lifted.parse_errors, &lifted.unsupported);
    assert!(errors.0.is_empty() && errors.1.is_empty(), "{errors:?}");
    analyze_budgets(&lifted.model, &limits())
}

fn budget(body: &str) -> BudgetReport {
    whole(&format!("package P {{ {body} }}"))
}

/// The stages with 10, 20 and 50 ms.
fn stages() -> String {
    let [cam, cpu, slow] =
        ["0.01", "0.02", "0.05"].map(|s| counts("t", &format!("{s} [s]"), "latency"));
    format!("part def Cam {{ {cam} }} part def Cpu {{ {cpu} }} part def Slow {{ {slow} }} part def Plain;")
}

/// The longest chain: how many ms, through which parts, and the slowest of all parts.
fn chain(body: &str) -> (f64, String, String) {
    let t = budget(&format!("{} {body}", stages())).timing;
    let slowest = t.fps_bottleneck_stage.unwrap_or_default();
    (
        t.critical_path_ms,
        t.critical_path_nodes.join(" > "),
        slowest,
    )
}

fn is(ms: f64, chain: &str, slowest: &str) -> (f64, String, String) {
    (ms, chain.to_string(), slowest.to_string())
}

const PAIR: &str = "part cam : Cam; part cpu : Cpu; connect cam.o to cpu.i;";

#[test]
fn a_chain_is_found_wherever_it_stands() {
    let pair = is(30.0, "cam > cpu", "cpu");
    for model in [
        format!("part def R {{ {PAIR} }}"),
        format!("abstract part def B {{ {PAIR} }} part def R :> B;"),
        "abstract part def B { part cam : Cam; part cpu : Cpu; } part def R :> B { connect cam.o to cpu.i; }".into(),
        "part def R { part cam : Cam; part cpu : Cpu; flow cam.o to cpu.i; }".into(),
        format!("package In {{ part def R {{ {PAIR} }} }}"),
    ] {
        assert_eq!(chain(&model), pair, "{model}");
    }
    let part = is(30.0, "r.cam > r.cpu", "r.cpu");
    assert_eq!(chain(&format!("part r {{ {PAIR} }}")), part);
    assert_eq!(chain(&format!("part def R; part r : R {{ {PAIR} }}")), part);
    let inner =
        "part def R { part eye { part cam : Cam; } part cpu : Cpu; connect eye.cam.o to cpu.i; }";
    assert_eq!(chain(inner), is(30.0, "eye.cam > cpu", "cpu"));
}

#[test]
fn a_chain_goes_through_the_parts_of_its_parts() {
    let eye = "part def Eye { part cam : Cam; part isp : Cam; connect cam.o to isp.i; }";
    let model = |r: &str| {
        chain(&format!(
            "{eye} part def R {{ part eye : Eye; part cpu : Cpu; {r} }}"
        ))
    };
    let all = is(40.0, "eye.cam > eye.isp > cpu", "cpu");
    assert_eq!(model("connect eye.isp.o to cpu.i;"), all);
    assert_eq!(model("connect eye.o to cpu.i;"), all);
    // Not connected: each way for itself.
    assert_eq!(model("").0, 20.0);
}

/// A connection that names a part in an assembly goes through that one, and not through what else
/// is in there.
#[test]
fn a_chain_goes_through_no_other_parts() {
    let model = |r: &str| {
        let safety = "part def Safety { part door : Slow; part mcu : Cam; LINK }";
        let (link, r) = r.split_once('|').unwrap_or(("", r));
        let safety = safety.replace("LINK", link);
        chain(&format!(
            "{safety} part def R {{ part safety : Safety; part relay : Cpu; {r} }}"
        ))
    };
    let deep = "connect safety.mcu.o to relay.i;";
    assert_eq!(model(deep).0, 50.0);
    let all = is(80.0, "safety.door > safety.mcu > relay", "safety.door");
    assert_eq!(model(&format!("connect door.o to mcu.i;|{deep}")), all);
    let into = "connect relay.o to safety.mcu.i;";
    assert_eq!(model(into).0, 50.0);
    // A port of the assembly itself leads to any of its parts.
    assert_eq!(
        model("connect relay.o to safety.i;"),
        is(70.0, "relay > safety.door", "safety.door")
    );
    let between = "connect relay.o to safety.i; connect safety.o to relay.i;";
    let round = is(80.0, "safety.door > relay > safety.mcu", "safety.door");
    assert_eq!(model(between), round);
}

/// Each of them answers each other one: the time of all is the most that it can be.
#[test]
fn many_parts_in_loops() {
    let names: Vec<String> = (0..12).map(|i| format!("p{i}")).collect();
    let parts: String = names.iter().map(|n| format!("part {n} : Cam; ")).collect();
    let pairs = names.iter().flat_map(|a| names.iter().map(move |b| (a, b)));
    let links: String = pairs
        .filter(|(a, b)| a != b)
        .map(|(a, b)| format!("connect {a}.o to {b}.i; "))
        .collect();
    let model = format!("part def R {{ {parts} part last : Cpu; part hub : Plain; {links} connect p3.o to last.i; connect p3.o to hub.i; }}");
    let (ms, way, _) = chain(&model);
    assert_eq!((ms, way.split(" > ").count()), (140.0, 13), "{way}");
    // Parts without a time are not named there, nor at the end of any chain.
    let model = format!("part def R {{ {parts} part hub : Plain; part lamp : Plain; {links} connect p3.o to hub.i; connect hub.o to p4.i; connect p3.o to lamp.i; }}");
    let (ms, way, _) = chain(&model);
    assert_eq!((ms, way.split(" > ").count()), (120.0, 12), "{way}");
    let model = "part def R { part cam : Cam; part lamp : Plain; connect cam.o to lamp.i; }";
    assert_eq!(chain(model), is(10.0, "cam", "cam"));
    // Two loops, one after the other.
    let model = "part a : Cam; part b : Cam; part c : Cam; part d : Cpu; part e : Cam;";
    let links = "connect a.o to b.i; connect b.o to c.i; connect c.o to a.i; connect b.o to d.i; connect d.o to e.i; connect e.o to d.i;";
    assert_eq!(
        chain(&format!("part def R {{ {model} {links} }}")),
        is(60.0, "c > a > b > d > e", "d")
    );
}

#[test]
fn names_with_a_point() {
    let model = "part def Eye { part 'cam 1.0' : Cam; } part def R { part 'eye.1' : Eye; part cpu : Cpu; connect 'eye.1'.'cam 1.0'.o to cpu.i; }";
    assert_eq!(chain(model), is(30.0, "'eye.1'.'cam 1.0' > cpu", "cpu"));
}

#[test]
fn a_part_without_a_time_hands_over() {
    let model = "part def R { part cam : Cam; part hub : Plain; part cpu : Cpu; connect cam.o to hub.i; connect hub.o to cpu.i; }";
    assert_eq!(chain(model), is(30.0, "cam > hub > cpu", "cpu"));
}

#[test]
fn the_values_are_those_where_the_part_is_used() {
    let used =
        "part cam : Cam { attribute :>> t = 0.1 [s]; } part cpu : Cpu; connect cam.o to cpu.i;";
    let slow = is(120.0, "cam > cpu", "cam");
    assert_eq!(chain(&format!("part def R {{ {used} }}")), slow);
    let model = format!("part def R {{ {PAIR} }} part def Top {{ part r : R {{ part :>> cam {{ attribute :>> t = 0.1 [s]; }} }} }}");
    assert_eq!(chain(&model), is(120.0, "r.cam > r.cpu", "r.cam"));
    assert_eq!(
        chain("part def R; part r : Cam { attribute :>> t = 0.1 [s]; }"),
        is(100.0, "r", "r")
    );
}

#[test]
fn two_assemblies_with_parts_of_the_same_name() {
    let slow = PAIR.replace("Cam", "Slow");
    for model in [
        format!("part def A {{ {PAIR} }} part def B {{ {slow} }}"),
        format!("part def A {{ {slow} }} part def B {{ {PAIR} }}"),
    ] {
        assert_eq!(chain(&model), is(70.0, "cam > cpu", "cam"), "{model}");
    }
}

#[test]
fn the_longest_of_several_ways() {
    let parts = "part a : Cam; part b : Cpu; part c : Slow; part d : Cam;";
    let links = "connect a.o to b.i; connect b.o to d.i; connect a.o to c.i; connect c.o to d.i;";
    assert_eq!(
        chain(&format!("part def R {{ {parts} {links} }}")),
        is(70.0, "a > c > d", "c")
    );
    // A loop is gone through once.
    let back = "connect cpu.o to cam.i;";
    assert_eq!(chain(&format!("part def R {{ {PAIR} {back} }}")).0, 30.0);
    // A part that is there four times takes its time once.
    let four = PAIR.replace("cam : Cam", "cam : Cam[4]");
    assert_eq!(chain(&format!("part def R {{ {four} }}")).0, 30.0);
    // What leads to no part of the assembly, or back to the same one.
    for odd in [
        "connect cam.o to gone.i;",
        "connect gone.o to cam.i;",
        "connect cam.o to cam.i;",
    ] {
        assert_eq!(
            chain(&format!("part def R {{ part cam : Cam; {odd} }}")),
            is(10.0, "cam", "cam"),
            "{odd}"
        );
    }
}

#[test]
fn an_assembly_with_a_time_of_its_own() {
    let model = |ms: &str| {
        let own = counts("whole", &format!("{ms} [s]"), "latency");
        let eye = format!("part def Eye {{ {own} part cam : Cam; }}");
        chain(&format!(
            "{eye} part def R {{ part eye : Eye; part cpu : Cpu; connect eye.o to cpu.i; }}"
        ))
    };
    assert_eq!(model("0.03"), is(50.0, "eye > cpu", "eye"));
    // What is in it takes longer than it says.
    assert_eq!(model("0.005"), is(30.0, "eye.cam > cpu", "cpu"));
    // The same at the top.
    let top = |ms: &str| {
        chain(&format!(
            "part def R {{ {} {PAIR} }}",
            counts("whole", &format!("{ms} [s]"), "latency")
        ))
    };
    assert_eq!(top("0.04"), is(40.0, "R", "R"));
    assert_eq!(top("0.005"), is(30.0, "cam > cpu", "cpu"));
}

#[test]
fn a_part_that_is_one_of_several_kinds() {
    let kinds = "variation part def Eye { variant part fast : Cam; variant part good : Slow; }";
    let model =
        format!("{kinds} part def R {{ part eye : Eye; part cpu : Cpu; connect eye.o to cpu.i; }}");
    assert_eq!(chain(&model), is(70.0, "eye.good > cpu", "eye.good"));
}

#[test]
fn parts_that_contain_themselves_end() {
    let t = counts("t", "0.01 [s]", "latency");
    let model =
        format!("part def Node {{ {t} part next : Node[0..1]; }} part def R {{ part n : Node; }}");
    assert_eq!(chain(&model), is(10.0, "n", "n"));
    // Nothing is at the top.
    let r = budget(&format!(
        "part def A {{ part b : B; {t} }} part def B {{ part a : A; }}"
    ));
    assert_eq!(
        (r.timing.critical_path_ms, r.timing.critical_path_nodes),
        (10.0, vec!["b.a".to_string()])
    );
}

/// Without parts with a time in a part at the top, each definition is a stage.
#[test]
fn definitions_alone() {
    assert_eq!(chain(""), is(50.0, "Slow", "Slow"));
    assert_eq!(
        chain("part def R { part p : Plain; }"),
        is(50.0, "Slow", "Slow")
    );
}

fn status(body: &str) -> Verdict {
    budget(body).timing.status
}

#[test]
fn a_time_that_is_open_proves_nothing() {
    let open_t = open("t", "s", "latency");
    let eye = format!("part def Eye {{ {open_t} }}");
    let fast = format!(
        "{} part cam : Cam;",
        stages().replace("part def Slow", "abstract part def Slow")
    );
    assert_eq!(status(&fast), Verdict::Pass);
    let used = |eye: &str, body: &str| {
        let r = budget(&format!(
            "{fast} {eye} part def R {{ part eye : Eye {body} }}"
        ));
        let of = |list: &[UntrackedAttr]| {
            list.iter()
                .map(|a| format!("{}.{}", a.element, a.attribute))
                .collect::<Vec<_>>()
        };
        (
            r.timing.status,
            of(&r.timing.unresolved),
            of(&r.timing.untracked),
        )
    };
    let none = Vec::<String>::new();
    let eye_t = vec!["Eye.t".to_string()];
    assert_eq!(
        used(&eye, ";"),
        (Verdict::Unknown, eye_t.clone(), none.clone())
    );
    // Two uses are one open value.
    assert_eq!(
        used(&eye, "; part two : Eye;"),
        (Verdict::Unknown, eye_t.clone(), none.clone())
    );
    // A value where it is used closes it.
    assert_eq!(
        used(&eye, "{ attribute :>> t = 0.01 [s]; }"),
        (Verdict::Pass, none.clone(), none.clone())
    );
    // So does one in the definition that is used.
    let special = format!("{} part def Fast :> Eye {{ attribute :>> t = 0.01 [s]; }} part def Eyes {{ part e : Fast; }}", eye.replace("part def", "abstract part def"));
    assert_eq!(status(&format!("{fast} {special}")), Verdict::Pass);
    assert_eq!(
        status(&format!("{fast} {}", special.replace("abstract ", ""))),
        Verdict::Pass
    );
    // A time that nobody says what it is for.
    let plain = "part def Eye { attribute t : Real = 0.01 [s]; }";
    assert_eq!(used(plain, ";"), (Verdict::Unknown, none.clone(), eye_t));
    let plain = format!("part def Eye {{ attribute t : Real {{ @SysmlStdUnits::Unit {{ symbol = \"s\"; }} {OPEN} }} attribute m : Real = 1.0 [V]; }}");
    assert_eq!(used(&plain, ";"), (Verdict::Pass, none.clone(), none));
}

/// The sums of mass, power, heat and cost.
fn sums(body: &str) -> [f64; 4] {
    let r = budget(body);
    [&r.mass, &r.power, &r.waste_heat, &r.cost].map(|d| d.total)
}

#[test]
fn what_one_part_counts_for() {
    let power = counts("p", "4.0 [W]", "power");
    let heat = |n: &str| counts(n, "1.5 [W]", "waste_heat");
    let efficiency = |v: &str| counts("e", v, "efficiency");
    for (attributes, sum) in [
        (power.clone(), [0.0, 4.0, 0.0, 0.0]),
        (
            format!("{power} {}", efficiency("0.75")),
            [0.0, 4.0, 1.0, 0.0],
        ),
        // An efficiency that is none, and one of nothing.
        (
            format!("{power} {}", efficiency("1.0")),
            [0.0, 4.0, 0.0, 0.0],
        ),
        (
            format!("{power} {}", efficiency("1.5")),
            [0.0, 4.0, 0.0, 0.0],
        ),
        (efficiency("0.75"), [0.0; 4]),
        // The heat itself is more than what follows from the efficiency.
        (
            format!("{power} {} {}", efficiency("0.75"), heat("h")),
            [0.0, 4.0, 1.5, 0.0],
        ),
        (format!("{} {}", heat("h"), heat("i")), [0.0, 0.0, 3.0, 0.0]),
        (
            format!(
                "{} {}",
                counts("m", "500 [g]", "mass"),
                counts("n", "2.0 [kg]", "mass")
            ),
            [2.5, 0.0, 0.0, 0.0],
        ),
        (counts("c", "7.0", "cost"), [0.0, 0.0, 0.0, 7.0]),
        (counts("m", "2.0 [kg]", "none"), [0.0; 4]),
    ] {
        assert_eq!(
            sums(&format!("part def A {{ {attributes} }}")),
            sum,
            "{attributes}"
        );
    }
    let r = budget(&format!(
        "part def A {{ {} {} }}",
        counts("m", "1.0 [kg]", "mass"),
        counts("n", "2.0 [kg]", "mass")
    ));
    assert_eq!((r.mass.contributors, r.mass.hot_spots.len()), (2, 1));
    let r = budget(&format!("part def A {{ {} }}", efficiency("0.75")));
    assert_eq!(r.waste_heat.contributors, 0);
    // A time that is to count for nothing is no stage.
    let r = budget(&format!(
        "part def A {{ {} }}",
        counts("t", "2.0 [s]", "none")
    ));
    assert_eq!(
        (r.timing.critical_path_ms, r.timing.unresolved.len()),
        (0.0, 0)
    );
}

#[test]
fn a_price_has_a_currency() {
    let r = budget(&format!(
        "part def A {{ {} }}",
        counts("c", "7.0 [USD]", "cost")
    ));
    assert_eq!((r.cost.total, r.cost.status), (7.0, Verdict::Pass));
}

/// 10 ms and then 20 ms: the second sets the pace, with 50 in a second.
#[test]
fn against_the_limits_of_time() {
    let model = format!("package P {{ {} part def R {{ {PAIR} }} }}", stages());
    let model = sysml_lift::lift_sysml_source("m.sysml", &model).model;
    for (max_ms, min_fps, status) in [
        (Some(30.0), None, Verdict::Pass),
        (Some(29.9), None, Verdict::Fail),
        (None, Some(50.0), Verdict::Pass),
        (None, Some(50.1), Verdict::Fail),
        (Some(40.0), Some(60.0), Verdict::Fail),
        (None, None, Verdict::NotApplicable),
    ] {
        let limits = BudgetLimits {
            max_latency_ms: max_ms,
            min_fps,
            ..Default::default()
        };
        let t = analyze_budgets(&model, &limits).timing;
        assert_eq!(
            (t.status, t.pipeline_fps),
            (status, Some(50.0)),
            "{max_ms:?} {min_fps:?}"
        );
        assert_eq!(
            t.latency_margin_ms,
            max_ms.map(|max| ((max - 30.0) * 100.0_f64).round() / 100.0)
        );
    }
}

/// A single unit, such as the one with a serial number, is not a second product.
#[test]
fn a_single_unit_is_at_the_top_only_alone() {
    let unit = |rest: &str| {
        let r = cells(&format!(
            "individual part def SN1 {{ part c : Cell; }} {rest}"
        ));
        (r.roots.join(" "), r.mass.total)
    };
    assert_eq!(unit(""), ("SN1".to_string(), 2.0));
    assert_eq!(
        unit("part def B { part c : Cell[2]; }"),
        ("B".to_string(), 4.0)
    );
}

/// What a test has measured is no part of the design.
#[test]
fn a_measured_value_is_not_summed() {
    let measured = "attribute :>> m = 9.0 [kg] { doc /* [evidence] on the scale */ }";
    let r = cells(&format!("part c : Cell {{ {measured} }}"));
    assert_eq!((r.mass.total, r.mass.contributors), (0.0, 0));
}

#[test]
fn every_definition_is_in_the_index() {
    let model = "package P { part def A; package In { part def B; } }";
    let model = sysml_lift::lift_sysml_source("m.sysml", model).model;
    let index = sysml_analyze::roles::RoleIndex::new(&model);
    assert_eq!(
        index.defs().map(|d| d.name.as_str()).collect::<Vec<_>>(),
        ["A", "B"]
    );
}

#[test]
fn against_the_limit() {
    let mass = |kg: &str| {
        budget(&format!(
            "part def A {{ {} }}",
            counts("m", &format!("{kg} [kg]"), "mass")
        ))
        .mass
    };
    for (kg, status, margin) in [
        ("9.0", Verdict::Pass, 1.0),
        ("10.0", Verdict::Pass, 0.0),
        ("10.1", Verdict::Fail, -0.1),
    ] {
        let mass = mass(kg);
        assert_eq!((mass.status, mass.margin), (status, Some(margin)), "{kg}");
    }
}

const CELL: &str = "part def Cell { MASS }";

/// A cell of 2 kg with `rest` beside it.
fn cells(rest: &str) -> BudgetReport {
    let cell = CELL.replace("MASS", &counts("m", "2.0 [kg]", "mass"));
    budget(&format!("{cell} {rest}"))
}

fn listed(list: &[UntrackedAttr]) -> Vec<String> {
    let of =
        |a: &UntrackedAttr| format!("{}: {} {:?} [{}]", a.element, a.attribute, a.value, a.unit);
    list.iter().map(of).collect()
}

#[test]
fn how_many_there_are() {
    for (rest, kg) in [
        ("part def B { part c : Cell[3]; }", 6.0),
        ("part def B { part c : Cell[3..3]; }", 6.0),
        ("part c : Cell[3];", 6.0),
        ("package In { part c : Cell; }", 2.0),
        ("package In { part def B { part c : Cell; } }", 2.0),
        ("part def B { part c : Cell; ref part d : Cell; }", 2.0),
        ("part c : Cell; ref part d : Cell;", 2.0),
        // A base of another definition is counted in that one.
        ("part def Big :> Cell;", 2.0),
        ("package In { part def Big :> Cell; }", 2.0),
    ] {
        let mass = cells(rest).mass;
        assert_eq!(
            (mass.total, mass.status),
            (kg, Verdict::Pass),
            "{rest}: {mass:#?}"
        );
    }
    let none = cells("part def B { part c : Cell[0]; }").mass;
    assert_eq!(
        (none.total, none.contributors, none.status),
        (0.0, 0, Verdict::Unknown)
    );
    for (rest, kg, what) in [
        (
            "part def B { part c : Cell[2..4]; }",
            4.0,
            "B.c: multiplicity [2..4] None [kg]",
        ),
        (
            "part c : Cell[2..4];",
            4.0,
            "c: multiplicity [2..4] None [kg]",
        ),
        (
            "part c : Cell[1..*];",
            2.0,
            "c: multiplicity [1..*] None [kg]",
        ),
    ] {
        let r = cells(rest);
        assert_eq!(
            (r.mass.total, r.mass.status),
            (kg, Verdict::Unknown),
            "{rest}"
        );
        assert_eq!(listed(&r.mass.unresolved), [what], "{rest}");
        assert!(r.power.unresolved.is_empty(), "{rest}");
    }
}

#[test]
fn a_part_that_contains_itself() {
    let node = |count: &str| {
        let mass = counts("m", "2.0 [kg]", "mass");
        budget(&format!(
            "part def Node {{ {mass} part next : Node{count}; }} part n : Node;"
        ))
    };
    let optional = node("[0..1]");
    let open = "n.next: multiplicity [0..1] (recursive) None [kg]";
    assert_eq!(listed(&optional.mass.unresolved), [open]);
    assert!(
        optional.power.unresolved.is_empty() && optional.mass.reasons.len() == 1,
        "{optional:#?}"
    );
    let endless = node("");
    assert!(
        endless.mass.reasons[0].starts_with("composition cycle at `n.next`"),
        "{endless:#?}"
    );
    assert_eq!(endless.mass.status, Verdict::Unknown);
}

#[test]
fn the_sum_of_a_part_and_what_is_in_it() {
    let model = |own: String, used: &str| {
        let r = cells(&format!(
            "part def B {{ {own} part c : Cell; }} part b : B {used}"
        ));
        (r.mass.total, r.mass.status, r.mass.reasons)
    };
    let (kg, status, reasons) = model(counts("both", "3.0 [kg]", "mass"), ";");
    assert_eq!((kg, status), (5.0, Verdict::Unknown));
    assert!(
        reasons[0].starts_with("overlapping aggregate: `b` (`B`) has its own mass value"),
        "{reasons:?}"
    );
    assert_eq!(
        model(sum_of_all("both", "3.0 [kg]", "mass"), ";"),
        (3.0, Verdict::Pass, vec![])
    );
    let here = sum_of_all(":>> both", "3.0 [kg]", "mass").replace(" : Real", "");
    assert_eq!(
        model(counts("both", "3.0 [kg]", "mass"), &format!("{{ {here} }}")).0,
        3.0
    );
}

#[test]
fn what_cannot_be_summed_is_listed_once() {
    let open_m = open("m", "kg", "mass");
    let r = budget(&format!("part def A {{ {open_m} {} }} part def B {{ {open_m} }} part def C {{ part a : A; part b : B; part c : A; }}", open_m.replace(" m ", " n ")));
    assert_eq!(
        listed(&r.mass.unresolved),
        ["A: m None [kg]", "A: n None [kg]", "B: m None [kg]"]
    );
    assert_eq!(r.mass.status, Verdict::Unknown);
    // Open only where it is used.
    let r = cells(&format!("part c : Cell {{ attribute :>> m {{ {OPEN} }} }}"));
    assert_eq!(
        (r.mass.total, listed(&r.mass.unresolved)),
        (0.0, vec!["Cell: m None [kg]".to_string()])
    );
}

#[test]
fn a_value_that_nobody_says_what_it_is_for() {
    let of = |attribute: &str| {
        let r = budget(&format!("part def A {{ {attribute} }}"));
        [&r.mass, &r.power, &r.waste_heat].map(|d| listed(&d.untracked))
    };
    let none = || Vec::<String>::new();
    assert_eq!(
        of("attribute m : Real = 2.0 [kg];"),
        [vec!["A: m Some(2.0) [kg]".to_string()], none(), none()]
    );
    let p = || vec!["A: p Some(2.0) [W]".to_string()];
    assert_eq!(of("attribute p : Real = 2.0 [W];"), [none(), p(), p()]);
    assert_eq!(
        of("attribute u : Real = 2.0 [V];"),
        [none(), none(), none()]
    );
    let open =
        format!("attribute m : Real {{ @SysmlStdUnits::Unit {{ symbol = \"kg\"; }} {OPEN} }}");
    assert_eq!(of(&open), [none(), none(), none()]);
}

/// A definition that no part at the top uses is not summed, and not left out.
#[test]
fn a_definition_that_is_never_used() {
    let cost = counts("c", "3.0", "cost");
    let open = open("o", "W", "power");
    let no_value = counts("n", "1.0 [kg]", "mass").replace(" = 1.0 [kg]", "");
    let loops = format!("part def X {{ part y : Y; {cost} {open} {no_value} {} attribute w : Real = 1.0 [W]; }} part def Y {{ part x : X; }}", counts("m", "500 [g]", "mass"));
    let r = cells(&format!("part def B {{ part c : Cell; }} {loops}"));
    assert_eq!(r.rollup, RollupMode::UsageTree);
    assert_eq!(listed(&r.mass.uninstantiated), ["X: m Some(0.5) [kg]"]);
    assert_eq!(listed(&r.cost.uninstantiated), ["X: c Some(3.0) []"]);
    assert_eq!(listed(&r.power.uninstantiated), ["X: o None [W]"]);
    assert_eq!(listed(&r.power.untracked), ["X: w Some(1.0) [W]"]);
    assert_eq!((r.mass.total, r.mass.status), (2.0, Verdict::Unknown));
    // Nothing is at the top: each definition once.
    let r = budget(&loops);
    assert_eq!((r.rollup, r.mass.total), (RollupMode::PerDefinition, 0.5));
}

/// The parts of the library are no parts of the model.
#[test]
fn what_comes_with_the_tool() {
    let mass = counts("m", "2.0 [kg]", "mass");
    let library = format!(
        "package SysmlStdX {{ part def Motor {{ {mass} }} part def Cell :> Own; part x : Motor; }}"
    );
    let r = whole(&format!(
        "{library} package P {{ part def Own {{ {mass} }} }}"
    ));
    assert_eq!((r.mass.total, r.roots), (2.0, vec!["Own".to_string()]));
}

#[test]
fn the_report_as_text() {
    let open = open("o", "kg", "mass");
    let text = render_budget_markdown(&cells(&format!(
        "part def B {{ part c : Cell; {open} attribute w : Real = 1.0 [W]; }}"
    )));
    for line in [
        "- **mass:** 2.00 kg / limit 10.00 kg (margin +8.00)",
        "  - unresolved (role, no usable value): `B.o` [kg]\n",
        "  - untracked (no budget role): `B.w` = 1 [W]\n",
        "  - unknown: 1 role value(s) cannot be summed (unresolved)\n",
    ] {
        assert!(text.contains(line), "{line}: {text}");
    }
    // The heat has no limit, and mass has nothing to tell.
    assert_eq!(text.matches("- unknown: ").count(), 4, "{text}");
    // A limit that is broken is broken, whatever else is open.
    let heavy = counts("h", "20.0 [kg]", "mass");
    let text = render_budget_markdown(&budget(&format!("part def A {{ {heavy} {open} }}")));
    assert!(
        text.contains("[FAIL] (1 contributors)") && !text.contains("cannot be summed"),
        "{text}"
    );
    let text = render_budget_markdown(&cells(""));
    assert!(
        text.contains("[PASS] (1 contributors) — hot spots: `Cell` (100.0%)\n- **power:**"),
        "{text}"
    );
}

/// Parts need no type: what they weigh and what is in them counts all the same.
#[test]
fn a_part_without_a_type_counts_with_all_in_it() {
    let kg = |v: &str| counts("m", &format!("{v} [kg]"), "mass");
    let defs = format!("part def Cell {{ {} }}", kg("2.0"));
    for (body, total, top) in [
        (
            format!(
                "part def Car {{ part rear {{ {} }} part c : Cell; }}",
                kg("7.0")
            ),
            9.0,
            "Car.rear",
        ),
        (
            "part def Car { part rear { part box { part c : Cell; } } }".into(),
            2.0,
            "Car.rear.box.c",
        ),
        ("part car { part c[3] : Cell; }".into(), 6.0, "car.c"),
    ] {
        let r = budget(&format!("{defs} {body}"));
        let mass = &r.mass;
        assert_eq!(
            (mass.total, mass.status),
            (total, Verdict::Pass),
            "{body}: {mass:#?}"
        );
        assert_eq!(mass.hot_spots[0].element, top);
    }
    let open = open("m", "kg", "mass");
    let r = budget(&format!(
        "part def Car {{ part rear {{ {open} }} part c : Cell; }} {defs}"
    ));
    assert_eq!(r.mass.status, Verdict::Unknown);
    assert_eq!(r.mass.unresolved[0].element, "Car.rear");
}
