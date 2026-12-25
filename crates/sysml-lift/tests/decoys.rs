//! A package that nothing uses changes no result, even if it has a definition of every name in the
//! model. In each example model, a lookup that takes the wrong one of two shows up here.

use sysml_analyze::budget::BudgetLimits;
use sysml_ir::*;

const EXAMPLES: [&str; 9] = [
    "apollo11-model",
    "automotive-aeb",
    "bicycle",
    "dishwasher",
    "embedded-flight-controller",
    "microwave",
    "power-tools-family",
    "power-tools-line",
    "ptp-switch",
];

fn example(name: &str) -> Model {
    let path = format!(
        "{}/../../golden/{name}/model.sysml",
        env!("CARGO_MANIFEST_DIR")
    );
    let source = std::fs::read_to_string(&path).expect(&path);
    let report = sysml_lift::lift_sysml_source(name, &source);
    assert_eq!(report.parse_errors, Vec::<String>::new(), "{name}");
    report.model
}

/// An empty definition of the same kind and name.
fn decoy(m: &PackageMember) -> Option<PackageMember> {
    macro_rules! empty {
        ($kind:ident, $d:expr) => {
            PackageMember::$kind($kind {
                name: $d.name.clone(),
                ..Default::default()
            })
        };
    }
    Some(match m {
        PackageMember::PartDef(d) => PackageMember::PartDef(PartDef {
            name: d.name.clone(),
            is_abstract: true,
            ..Default::default()
        }),
        PackageMember::PortDef(d) => empty!(PortDef, d),
        PackageMember::InterfaceDef(d) => empty!(InterfaceDef, d),
        PackageMember::ItemDef(d) => empty!(ItemDef, d),
        PackageMember::AttributeDef(d) => empty!(AttributeDef, d),
        PackageMember::EnumDef(d) => empty!(EnumDef, d),
        PackageMember::ActionDef(d) => empty!(ActionDef, d),
        PackageMember::StateDef(d) => empty!(StateDef, d),
        PackageMember::RequirementDef(d) => empty!(RequirementDef, d),
        PackageMember::CalcDef(d) => empty!(CalcDef, d),
        _ => return None,
    })
}

fn decoys(model: &Model) -> Package {
    let members = model.packages.iter().flat_map(|p| &p.members);
    let mut decoys: Vec<_> = members.filter_map(decoy).collect();
    let name = |m: &PackageMember| format!("{m:?}");
    decoys.sort_by_key(name);
    decoys.dedup();
    Package {
        name: "Decoys".into(),
        members: decoys,
        ..Default::default()
    }
}

/// The results, with the names as they are without decoys.
fn results(model: &Model) -> Vec<String> {
    let budget = sysml_analyze::budget::analyze_budgets(model, &BudgetLimits::default());
    let trace = sysml_analyze::trace::build_trace_matrix("m", model, None);
    let evaluations = sysml_analyze::audit::evaluate_requirements(model);
    let short = |path: &String| path.rsplit("::").next().unwrap().to_string();
    let mut out = vec![format!("{budget:#?}")];
    let rows = trace.rows.iter().filter(|r| r.package != "Decoys");
    out.extend(rows.map(|r| {
        let mut by: Vec<_> = r.satisfied_by.iter().map(short).collect();
        by.sort();
        format!("{} {by:?}", r.req_id)
    }));
    out.extend(evaluations.iter().map(|e| {
        let id = e.requirement.split(' ').next().unwrap();
        format!("{id} {:?} {:?}", e.verdict, e.constraints)
    }));
    out[1..].sort();
    for p in model.packages.iter().filter(|p| p.name != "Decoys") {
        let path = format!("{}::", p.name);
        out.iter_mut().for_each(|o| *o = o.replace(&path, ""));
    }
    out
}

#[test]
fn definitions_that_nothing_uses_change_no_result() {
    for name in EXAMPLES {
        let model = example(name);
        let expected = results(&model);
        for at in [0, model.packages.len()] {
            let mut with_decoys = model.clone();
            with_decoys.packages.insert(at, decoys(&model));
            let ambiguous = sysml_ir::scope::unique_names(&with_decoys).ambiguous;
            assert_eq!(ambiguous, Vec::<String>::new(), "{name}");
            let found = results(&with_decoys);
            for (a, b) in expected.iter().zip(&found) {
                assert_eq!(a, b, "{name}, decoys at {at}");
            }
            assert_eq!(expected.len(), found.len(), "{name}");
        }
    }
}
