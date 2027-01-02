//! What a change of a requirement reaches, for every way to write a link to it. A link that is
//! missed is a part that nobody looks at again.

use sysml_analyze::blast_radius::{
    compute_blast_radius, render_blast_radius_markdown, BlastRadiusReport, BoundTarget,
    BudgetBinding, ConnectedNeighbor,
};

const PARTS: &str = "package Reqs {
    requirement def <'R-1'> Mass;
    requirement def Power;
    requirement def Both { requirement inner : Power; }
}
package Parts {
    part def Cell;
    part def Battery { part cell : Cell; }
    part def Rover { part battery : Battery; part spare : Battery; }
    part def Cpu;
    allocation def Host;
}
";

/// What the report says of `query` when `body` stands in a package beside [`PARTS`].
fn impact(query: &str, body: &str) -> BlastRadiusReport {
    let source = format!("{PARTS} package Design {{ {body} }}");
    let lifted = sysml_lift::lift_sysml_source("m.sysml", &source);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    compute_blast_radius("m", &lifted.model, query)
}

#[test]
fn a_requirement_is_found_by_each_of_its_names() {
    for query in [
        "Mass",
        "mass",
        " Mass ",
        "R-1",
        "r-1",
        "'R-1'",
        "Reqs::Mass",
        "reqs::mass",
    ] {
        let report = impact(query, "");
        assert_eq!(report.req_name.as_deref(), Some("Mass"), "{query}");
        assert_eq!(report.req_id.as_deref(), Some("R-1"), "{query}");
    }
    for query in ["Mas", "Parts::Mass", "R-2", "inner", ""] {
        assert!(!impact(query, "").found, "{query}");
    }
}

/// `by` is shown as it is written; the allocations tell which definition it was taken for.
#[test]
fn the_part_behind_a_satisfy_is_found() {
    for (body, by, def) in [
        ("part r : Rover; satisfy Reqs::Mass by r;", "r", "Rover"),
        (
            "part r : Rover; satisfy Reqs::Mass by r.battery;",
            "r.battery",
            "Battery",
        ),
        (
            "part r : Rover; satisfy Reqs::Mass by r.battery.cell;",
            "r.battery.cell",
            "Cell",
        ),
        ("satisfy Reqs::Mass by Battery;", "Battery", "Battery"),
        (
            "satisfy Reqs::Mass by Parts::Battery;",
            "Parts::Battery",
            "Battery",
        ),
        ("part def Own :> Cpu { satisfy Reqs::Mass; }", "Own", "Own"),
        (
            "part def Own :> Cpu { satisfy Reqs::Mass by self; }",
            "self",
            "Own",
        ),
        (
            "part def Own :> Cpu { part b : Battery; satisfy Reqs::Mass by b; }",
            "b",
            "Battery",
        ),
        (
            "part def Own :> Cpu { part b : Battery; satisfy Reqs::Mass by self.b.cell; }",
            "self.b.cell",
            "Cell",
        ),
        (
            "part def Own :> Cpu { part b : Battery; satisfy Reqs::Mass by b.lid; }",
            "b.lid",
            "Battery",
        ),
        (
            "part def Own :> Cpu { satisfy Reqs::Mass by lid; }",
            "lid",
            "Own",
        ),
        ("part r : Rover { satisfy Reqs::Mass; }", "r", "Rover"),
        (
            "part r : Rover { part b : Battery { satisfy Reqs::Mass; } }",
            "b",
            "Battery",
        ),
    ] {
        let ends = ["Rover", "Battery", "Cell", "Own"].map(|end| {
            let own = if body.contains("Own") {
                ""
            } else {
                "part def Own;"
            };
            format!("{own} allocation : Host allocate {end} to Cpu;")
        });
        let body = ends.iter().fold(body.to_string(), |body, end| body + end);
        let report = impact("Mass", &body);
        assert_eq!(report.satisfied_by, [by], "{body}");
        assert_eq!(report.allocated_peers, [format!("{def} -> Cpu")], "{body}");
    }
}

/// Requirements in packages, parts and other requirements: each can say what satisfies or tests it.
#[test]
fn a_statement_in_a_requirement_counts() {
    for (body, satisfied_by, verified_by) in [
        (
            "requirement r : Reqs::Mass { satisfy r by Battery; }",
            vec!["Battery"],
            vec![],
        ),
        (
            "requirement r : Reqs::Mass { verify r; }",
            vec![],
            vec!["r"],
        ),
        (
            "requirement r : Reqs::Power { requirement n : Reqs::Mass { verify n; } }",
            vec![],
            vec!["n"],
        ),
        (
            "part def Own { requirement r : Reqs::Mass { satisfy r; verify r; } }",
            vec!["Own"],
            vec!["r"],
        ),
        (
            "part own : Cpu { requirement r : Reqs::Mass { satisfy r; } }",
            vec!["own"],
            vec![],
        ),
        ("part def Own { verify Reqs::Mass; }", vec![], vec!["Own"]),
        (
            "verification def Weigh { objective { verify Reqs::Mass; } }",
            vec![],
            vec!["Weigh"],
        ),
    ] {
        let report = impact("Mass", body);
        assert_eq!(report.satisfied_by, satisfied_by, "{body}");
        assert_eq!(report.verified_by, verified_by, "{body}");
    }
}

/// `inner` in the definition `Both` is a requirement of the type `Power`.
#[test]
fn a_usage_in_a_definition_is_a_name_for_its_type() {
    let report = impact(
        "Power",
        "part def Own { satisfy Reqs::Both::inner; } part def Other { satisfy inner; }",
    );
    assert_eq!(report.satisfied_by, ["Other"]);
}

/// The part that satisfies the requirement, and the products of the line that a change of it reaches.
#[test]
fn the_products_that_use_a_changed_part_are_reached() {
    let line = r#"
        part def Metal;
        part def Thread { part metal : Metal; }
        part def Bolt { part thread : Thread; }
        part def Pump { @SysmlStdProductLine::PlElement { role = "module"; } part bolt : Bolt; }
        part def Valve { @SysmlStdProductLine::PlElement { role = "module"; } }
        part def SmallValve :> Valve { @SysmlStdProductLine::PlElement { role = "module_variant"; variantOf = "Valve"; } }
        abstract part def Core { @SysmlStdProductLine::PlElement { role = "core"; } part pump : Pump; }
        abstract part def Wet :> Core { @SysmlStdProductLine::PlElement { role = "feature"; } part valve : Valve; }
        abstract part def Damp { @SysmlStdProductLine::PlElement { role = "feature_variant"; variantOf = "Wet"; } }
        part def Plain :> Core { @SysmlStdProductLine::PlElement { role = "product"; } }
        part def Full :> Core, Wet { @SysmlStdProductLine::PlElement { role = "product"; } }
        part def Small :> Core, Wet { @SysmlStdProductLine::PlElement { role = "product"; } part :>> valve : SmallValve; }
        part def Moist :> Damp { @SysmlStdProductLine::PlElement { role = "product"; } }
        part def Unused;
    "#;
    for (part, products) in [
        ("Core", vec!["Full", "Moist", "Plain", "Small"]),
        ("Pump", vec!["Full", "Plain", "Small"]),
        ("Bolt", vec!["Full", "Plain", "Small"]),
        ("Metal", vec!["Full", "Plain", "Small"]),
        ("Wet", vec!["Full", "Moist", "Small"]),
        ("Valve", vec!["Full", "Small"]),
        ("SmallValve", vec!["Small"]),
        ("Full", vec!["Full"]),
        ("Unused", vec![]),
    ] {
        let report = impact("Mass", &format!("{line} satisfy Reqs::Mass by {part};"));
        assert_eq!(report.affected_products, products, "{part}");
    }
}

/// What adds to a total: values of that kind, and those still to be given, in every part below.
#[test]
fn a_total_leads_to_what_it_adds_up() {
    let mass = r#"@SysmlStdBudget::BudgetRole { role = "mass"; }"#;
    let power = r#"@SysmlStdBudget::BudgetRole { role = "power"; }"#;
    let body = format!(
        r#"
        part def Case {{ attribute shell : Real = 1.0 [kg] {{ {mass} }} attribute heat : Real = 1.0 [W] {{ {power} }} attribute age : Real = 1.0; }}
        part def Motor {{ attribute coil : Real {{ {mass} }} attribute weighed : Real = 1.0 [kg] {{ doc /* [evidence] */ {mass} }} }}
        abstract part def Frame {{ attribute later : Real {{ {mass} }} attribute known : Real = 1.0 [kg] {{ {mass} }} }}
        part def Steel :> Frame;
        part def Tool {{ attribute own : Real = 1.0 [kg] {{ {mass} }} }}
        part def Drill {{
            part box : Case; part motor : Motor; part base : Frame; part steel : Steel; ref part tool : Tool;
            satisfy requirement : Reqs::Mass {{ attribute :>> total {{ @SysmlStdBudget::BudgetTotal {{ role = "mass"; }} }} }}
        }}"#
    );
    let report = impact("Mass", &body);
    assert_eq!(
        report.budget_contributors,
        [
            "Case.shell [mass]",
            "Frame.known [mass]",
            "Motor.coil [mass]",
            "Steel.known [mass]"
        ]
    );
}

/// Each way to name a part at the end of an allocation.
#[test]
fn an_allocation_of_a_changed_part_is_found() {
    for (end, is_found) in [
        ("Battery", true),
        ("Parts::Battery", true),
        ("Battery.cell", true),
        ("r", false),
        ("r.battery", true),
        ("r.battery.cell", true),
        ("Cell", false),
        ("Cpu", false),
        ("c", false),
    ] {
        let body = format!("part r : Rover; part c : Cpu; allocation : Host allocate {end} to Cpu; satisfy Reqs::Mass by Battery;");
        let found = !impact("Mass", &body).allocated_peers.is_empty();
        assert_eq!(found, is_found, "{end}");
    }
}

/// A name with a `.` in it is one name in a path, not two.
#[test]
fn a_part_with_a_dot_in_its_name_is_found() {
    let text = "package P {
        port def Q; requirement def R;
        part def Rail { port outlet : Q; } part def Load { port inlet : ~Q; }
        part def Board {
            part '3.3 V' : Rail; part cpu : Load;
            connection feed connect '3.3 V'.outlet to cpu.inlet;
        }
        part board : Board;
        satisfy requirement : R by board.'3.3 V';
    }";
    let lifted = sysml_lift::lift_sysml_units(&[("m.sysml".into(), text.into())]);
    let checked = sysml_analyze::ir_validate::validate_model_ir(&lifted.model);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let impact = compute_blast_radius("m", &lifted.model, "R");
    let [neighbor] = &impact.connected_neighbors[..] else {
        panic!("{impact:#?}")
    };
    assert_eq!(neighbor.via_assembly, "Board");
}

/// Two requirements are about one thing if their `Logic:` lines share a statement or a name in one.
#[test]
fn requirements_that_speak_of_the_same() {
    let of = |one: &str, other: &str| {
        let body = format!(
            "requirement def <'L-1'> One {{ doc /* x\n Logic: {one} */ }}
             requirement def <'L-2'> Other {{ doc /* x\n Logic: {other} */ }}"
        );
        impact("One", &body).logically_coupled_requirements
    };
    assert_eq!(
        of("powers(mains, X)", "powers(battery, X)"),
        ["L-2 (Other)"]
    );
    assert_eq!(of("powers(mains, X)", "heats(mains, X)"), ["L-2 (Other)"]);
    assert_eq!(of("powers(mains, X)", "heats(battery, X)"), [""; 0]);
}

/// Only what the requirement itself refines, by its name, its id or without saying who.
#[test]
fn what_a_requirement_refines() {
    for (client, is_own) in [("Own", true), ("'O-1'", true), ("Reqs::Power", false)] {
        let body = format!(
            "requirement def <'O-1'> Own {{ #refinement dependency {client} to Reqs::Mass; }}"
        );
        assert_eq!(
            impact("Own", &body).refines_upstream.len(),
            is_own as usize,
            "{client}"
        );
    }
}

fn full_report() -> BlastRadiusReport {
    let of = |name: &str, n: usize| (1..=n).map(|i| format!("{name}{i}")).collect::<Vec<_>>();
    BlastRadiusReport {
        model: "m".into(),
        query: "q".into(),
        found: true,
        satisfied_by: of("part", 2),
        bound_attributes: vec![BoundTarget {
            part: "P".into(),
            req_attr: "v".into(),
            design_path: "b.m".into(),
        }],
        budget_bindings: vec![BudgetBinding {
            part: "P".into(),
            req_attr: "total".into(),
            role: "mass".into(),
        }],
        budget_contributors: of("share", 1),
        refines_upstream: of("up", 1),
        refined_by_downstream: of("down", 1),
        verified_by: of("test", 1),
        allocated_actions: of("action", 1),
        connected_neighbors: vec![ConnectedNeighbor {
            via_assembly: "A".into(),
            connection: "c".into(),
            from_part: "x".into(),
            to_part: "y".into(),
        }],
        allocated_peers: of("peer", 1),
        affected_states: of("state", 1),
        affected_safety: of("risk", 1),
        affected_products: of("product", 1),
        logic_statements: of("logic", 1),
        logically_coupled_requirements: of("req", 1),
        notes: of("note", 1),
        ..BlastRadiusReport::default()
    }
}

#[test]
fn the_whole_reports() {
    let empty = BlastRadiusReport {
        found: true,
        ..Default::default()
    };
    let twice = "package A { requirement def Twice; } package B { requirement def Twice; }";
    let two = "part def Own { satisfy Reqs::Mass; } part def Two { satisfy Reqs::Mass; }";
    let reports = [
        full_report(),
        empty,
        impact("Nope", ""),
        impact("Twice", twice),
        impact("Mass", two),
    ];
    for (report, expected) in reports.iter().zip(REPORTS) {
        assert_eq!(render_blast_radius_markdown(report), expected);
    }
}

const REPORTS: [&str; 5] = [
    "\
# Blast Radius — `q` (`m`)

- **Requirement:** `—` (`—`) in `—`
- **Design/Test Coupled:** **no (paper satisfy)**
- **Total Impacted Elements:** 0

## Satisfied By

- `part1`
- `part2`

## Bound Design Attributes

- `P`: `v` = `b.m`

## Budget Bindings

- `P`: `total` = `budget(mass)`

## Budget Contributors

- `share1`

## Refines (Upstream)

- `up1`

## Refined By (Downstream)

- `down1`

## Verified By

- `test1`

## Allocated Actions

- `action1`

## Connected Neighbors (1-Hop)

- `A` (`c`): `x` -> `y`

## Allocated Peers

- `peer1`

## Affected State Machines

- `state1`

## Affected Safety Artifacts

- `risk1`

## Affected Products

- `product1`

## Logic Statements

- `logic1`

## Logically Coupled Requirements

- `req1`

## Notes

- note1
",
    "\
# Blast Radius — `` (``)

- **Requirement:** `—` (`—`) in `—`
- **Design/Test Coupled:** **no (paper satisfy)**
- **Total Impacted Elements:** 0

",
    "\
# Blast Radius — `Nope` (`m`)

- **Status:** NOT FOUND
- **Note:** Requirement `Nope` was not found in non-library packages of `m`.
",
    "\
# Blast Radius — `Twice` (`m`)

- **Status:** NOT FOUND
- **Note:** ambiguous requirement query `Twice` matched 2 requirements (Design::A::Twice, Design::B::Twice); disambiguate with `<Package>::<Name>` or a unique requirement ID

## Ambiguous Matches

- `Design::A::Twice`
- `Design::B::Twice`
",
    "\
# Blast Radius — `Mass` (`m`)

- **Requirement:** `R-1` (`Mass`) in `Reqs`
- **Design/Test Coupled:** **no (paper satisfy)**
- **Total Impacted Elements:** 2

## Satisfied By

- `Own`
- `Two`

## Notes

- Zero design or verification coupling (\"paper satisfy\"): no `bind(...)` attribute/budget bindings and no `verify` link connect this requirement to design values or test cases.
",
];
