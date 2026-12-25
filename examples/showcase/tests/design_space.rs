//! C3.3: the design space of `refute` / `trade-study` / `what-if`: discrete variations bound at
//! usage sites, continuous ranges, and bound requirement constraints evaluated by the C2
//! evaluator over the usage tree (budget totals from the C1.6 rollup).

use sysml_analyze::design_space::{DesignSpace, RangeSpec, SpaceOptions, TotalLimits};
use sysml_ir::Verdict;

fn space_opts() -> SpaceOptions {
    SpaceOptions::default()
}

#[test]
fn power_tools_space_has_two_variations_bound_at_usage_sites() {
    let model = power_tools_family::build_model();
    let space = DesignSpace::new(&model, &space_opts()).unwrap();
    let vars: Vec<(&str, usize, Vec<&str>)> = space
        .variations
        .iter()
        .map(|v| {
            (
                v.variation.as_str(),
                v.variants.len(),
                v.usages.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        vars,
        vec![
            ("BatteryPackVariant", 2, vec!["ToolConfiguration.battery"]),
            ("PowerToolVariant", 3, vec!["ToolConfiguration.tool"]),
        ]
    );
    assert_eq!(space.contexts, vec!["ToolConfiguration".to_string()]);
    assert_eq!(space.point_count(), 6);
    let ids: Vec<&str> = space.constraints.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        ["TOOL-003@CordlessToolBase", "TOOL-001@ToolConfiguration"]
    );
    // TOOL-002 has no binding: not part of the space, listed.
    assert_eq!(
        space.unbound_requirements.len(),
        1,
        "{:?}",
        space.unbound_requirements
    );
    assert!(space.unbound_requirements[0].starts_with("TOOL-002"));
}

#[test]
fn power_tools_points_evaluate_runtime_and_totals_from_the_model() {
    let model = power_tools_family::build_model();
    let space = DesignSpace::new(&model, &space_opts()).unwrap();
    let mut rows = Vec::new();
    for p in space.grid_points() {
        let e = space.evaluate(&p);
        let rt = space
            .constraints
            .iter()
            .position(|c| c.id == "TOOL-001@ToolConfiguration")
            .unwrap();
        rows.push((
            space.point_id(&p),
            e.totals.mass_kg,
            e.outcomes[rt].verdict,
            e.outcomes[rt].margin.map(|m| (m * 100.0).round() / 100.0),
            e.outcomes.iter().all(|o| o.verdict == Verdict::Pass),
        ));
    }
    for r in &rows {
        eprintln!("{r:?}");
    }
    // Runtime = pack energy / tool rated power; TOOL-001 needs >= 300 s.
    let find = |id: &str| rows.iter().find(|r| r.0 == id).unwrap().clone();
    let drill5 = find("pro5Ah + drill");
    assert_eq!(drill5.1, Some(2.63));
    assert_eq!(drill5.2, Verdict::Pass);
    assert_eq!(drill5.3, Some(289.09));
    let saw5 = find("pro5Ah + saw");
    assert_eq!(saw5.2, Verdict::Fail);
    let feasible: Vec<&str> = rows.iter().filter(|r| r.4).map(|r| r.0.as_str()).collect();
    assert_eq!(feasible, ["pro5Ah + drill", "pro5Ah + impact"]);
}

#[test]
fn ranges_are_dimension_checked_and_cli_limits_bind_context_totals() {
    let model = power_tools_family::build_model();
    let bad_unit: RangeSpec = "Battery18V5Ah.energyCapacity=1[kg]..2[kg]".parse().unwrap();
    let err = DesignSpace::new(
        &model,
        &SpaceOptions {
            ranges: vec![bad_unit],
            ..space_opts()
        },
    )
    .err()
    .unwrap();
    assert!(
        err.contains("no factor converts the bound in `kg`"),
        "{err}"
    );
    // 100 kJ to 0.4 MJ, in the joules of the attribute.
    let scaled: RangeSpec = "Battery18V5Ah.energyCapacity=100[kJ]..0.4[MJ]"
        .parse()
        .unwrap();
    let options = SpaceOptions {
        ranges: vec![scaled],
        ..space_opts()
    };
    let axis = &DesignSpace::new(&model, &options).unwrap().ranges[0];
    assert_eq!((axis.lo, axis.hi), (100_000.0, 400_000.0));
    assert!("A.b=1[kg]..2[s]".parse::<RangeSpec>().is_err());
    let no_value: RangeSpec = "ToolConfiguration.runtime=1..2".parse().unwrap();
    assert!(DesignSpace::new(
        &model,
        &SpaceOptions {
            ranges: vec![no_value],
            ..space_opts()
        }
    )
    .is_err());

    let r: RangeSpec = "Battery18V5Ah.energyCapacity=150000[J]..350000[J]"
        .parse()
        .unwrap();
    let opts = SpaceOptions {
        ranges: vec![r],
        grid: 5,
        limits: TotalLimits {
            max_mass_kg: Some(2.5),
            ..Default::default()
        },
        ..space_opts()
    };
    let space = DesignSpace::new(&model, &opts).unwrap();
    assert_eq!(space.point_count(), 30);
    let cli = space
        .constraints
        .iter()
        .position(|c| c.id == "CLI-MAX-MASS")
        .unwrap();
    let rt = space
        .constraints
        .iter()
        .position(|c| c.id == "TOOL-001@ToolConfiguration")
        .unwrap();
    let pts = space.grid_points();
    // Impact on the 5 Ah pack at 150 kJ: 150000 / 650 = 230.8 s < 300 s; at 350 kJ: 538 s.
    let at = |id: &str| {
        let p = pts.iter().find(|p| space.point_id(p) == id).unwrap();
        space.evaluate(p)
    };
    let lo = at("pro5Ah + impact | Battery18V5Ah.energyCapacity=150000");
    assert_eq!(lo.outcomes[rt].verdict, Verdict::Fail);
    assert_eq!(lo.outcomes[cli].verdict, Verdict::Pass); // 2.43 kg
    let hi = at("pro5Ah + impact | Battery18V5Ah.energyCapacity=350000");
    assert_eq!(hi.outcomes[rt].verdict, Verdict::Pass);
    let drill = at("pro5Ah + drill | Battery18V5Ah.energyCapacity=350000");
    assert_eq!(drill.outcomes[cli].verdict, Verdict::Fail); // 2.63 kg > 2.5
    assert!((drill.outcomes[cli].margin.unwrap() + 0.13).abs() < 1e-9);
}

/// `refute --files` and `lint` read a model back from `.sysml`: the variations, and the unit of
/// a derived value (`runtime = (battery.energyCapacity / tool.ratedPower) [s]`), must survive
/// emit -> lift, or refute reports NOT APPLICABLE or a dimension error instead of the verdict.
#[test]
fn variations_survive_emit_and_lift_so_refute_on_files_matches_the_model() {
    let model = power_tools_family::build_model();
    let text = sysml_emit::emit_model(&model);
    assert!(text.contains("variation part def") && text.contains("variant part"));
    let lifted = sysml_lift::lift_sysml_units(&[("pt.sysml".to_string(), text)]);
    assert!(lifted.parse_errors.is_empty(), "{:?}", lifted.parse_errors);
    let axes = |m: &sysml_ir::Model| -> Vec<(String, Vec<(String, String)>)> {
        DesignSpace::new(m, &space_opts())
            .unwrap()
            .variations
            .iter()
            .map(|v| (v.variation.clone(), v.variants.clone()))
            .collect()
    };
    assert_eq!(axes(&lifted.model), axes(&model));
    let opts = sysml_analyze::RefuteOptions::default();
    let a = sysml_analyze::refute_with(&model, &opts).unwrap();
    let b = sysml_analyze::refute_with(&lifted.model, &opts).unwrap();
    assert!(b.unevaluated.is_empty(), "{:?}", b.unevaluated);
    assert_eq!(b.total_variants_searched, a.total_variants_searched);
    assert_eq!(b.status, a.status);
    assert_eq!(b.witness_variants, a.witness_variants);
    assert_eq!(b.witness_variants, ["pro5Ah + drill", "pro5Ah + impact"]);
}

/// An attribute with a unit and no value yet (`attribute energyCapacity : Real` in J) has no
/// `[unit]` suffix; its unit travels as `@SysmlStdUnits::Unit` metadata and must lift back.
#[test]
fn units_of_attributes_without_values_survive_emit_and_lift() {
    fn units(m: &sysml_ir::Model) -> Vec<(String, Option<sysml_ir::Formula>, Option<String>)> {
        let mut out = Vec::new();
        for pk in &m.packages {
            for x in &pk.members {
                if let sysml_ir::PackageMember::PartDef(d) = x {
                    for a in &d.attributes {
                        let n = a
                            .name
                            .clone()
                            .or(a.redefines.first().cloned())
                            .unwrap_or_default();
                        out.push((format!("{}.{n}", d.name), a.value.clone(), a.unit.clone()));
                    }
                }
            }
        }
        out
    }
    let model = power_tools_family::build_model();
    let text = sysml_emit::emit_model(&model);
    assert!(
        text.contains("@SysmlStdUnits::Unit { symbol = \"J\"; }"),
        "no unit metadata"
    );
    assert!(
        text.contains("library package SysmlStdUnits"),
        "metadata package not attached"
    );
    let lifted = sysml_lift::lift_sysml_units(&[("pt.sysml".to_string(), text.clone())]);
    let before = units(&model);
    let unit_only = before
        .iter()
        .filter(|(_, v, u)| v.is_none() && u.is_some())
        .count();
    assert!(
        unit_only > 0,
        "the fixture must have attributes with a unit and no value"
    );
    assert_eq!(units(&lifted.model), before);
    let report = sysml_analyze::validate_sysml_source_with_stdlib("pt.sysml", &text, None);
    assert!(report.valid, "{report:#?}");
}
