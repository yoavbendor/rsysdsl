//! What a change of a requirement reaches, for every way to write a link to it. A link that is
//! missed is a part that nobody looks at again.

use sysml_analyze::blast_radius::{compute_blast_radius, BlastRadiusReport};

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
