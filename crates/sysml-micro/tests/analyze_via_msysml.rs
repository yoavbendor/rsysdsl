//! Fast `.msysml`-driven tests exercising `sysml-analyze` cold modules:
//! `safety_report.rs`, `refactor.rs`, and `design_space.rs`.

use sysml_analyze::design_space::{DesignSpace, RangeSpec, SpaceOptions, TotalLimits};
use sysml_analyze::refactor::{
    classify_model, elevate_model, render_elevate_markdown, slice_model_report, ModelAspect,
};
use sysml_analyze::safety_report::{build_safety_report, render_safety_report_markdown};
use sysml_micro::MicroSession;

fn model_from(src: &str) -> sysml_ir::Model {
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, false);
    assert!(report.ok, "parse failed: {:#?}", report.diagnostics);
    session.sysml_model()
}

const SAFETY_MODEL: &str = r#"
pkg BrakeSafety {
  req SG_STOP "SG-1" @safety_goal(asil: ASIL_D, safe_state: "mechanical brake engaged", ftti_ms: 50) {
    attr maxDelay = 0.05 [s]
    require maxDelay <= 0.1 [s]
  }
  req R_UNVERIFIED "SG-2" @safety_goal(asil: ASIL_B, safe_state: "alert driver") {
    attr limit = 1.0 [s]
    require limit > 0.0 [s]
  }
  part PrimaryPath @fmea(mode: "stuck open", effect: "loss of braking", s: 9, o: 3, d: 4, asil: "ASIL_D") {
    attr mass = 0.8 [kg] @role(mass)
  }
  part BackupPath @fmea(mode: "short circuit", effect: "degraded braking", s: 7, o: 2, d: 3, asil: "ASIL_B") {
    attr mass = 0.6 [kg] @role(mass)
  }
  part Pedal @fmea(mode: "jammed", effect: "late braking", s: 8, o: 1, d: 6, asil: "ASIL_C") {
    attr mass = 0.4 [kg] @role(mass)
  }
  part BrakeSystem @asil_decompose(goal: SG_STOP, left: primary(ASIL_B), right: backup(ASIL_B)) @independent(primary, backup) {
    part primary : PrimaryPath
    part backup : BackupPath
    satisfy SG_STOP
  }
}
"#;

const REFACTOR_MODEL: &str = r#"
pkg Fleet {
  port PwrPort {}
  port SigPort {}
  interface PwrLink { end a: PwrPort; end b: ~PwrPort }
  interface SigLink { end a: SigPort; end b: ~SigPort }

  part SensorA {
    attr mass = 0.1 [kg] @role(mass)
    attr power = 2.0 [W] @role(power)
    attr voltage = 5.0 [V]
    port pwr : ~PwrPort
    port sig : SigPort
  }
  part SensorB {
    attr mass = 0.12 [kg] @role(mass)
    attr power = 2.5 [W] @role(power)
    attr voltage = 5.0 [V]
    port pwr : ~PwrPort
    port sig : SigPort
  }
  part SensorC {
    attr mass = 0.11 [kg] @role(mass)
    attr power = 2.2 [W] @role(power)
    attr voltage = 5.0 [V]
    port pwr : ~PwrPort
    port sig : SigPort
  }
  part Supply {
    attr power = 20.0 [W] @role(power)
    port out : PwrPort
  }
  part Sink {
    attr power = 1.0 [W] @role(power)
    port sig_in : ~SigPort
  }
  part PlainUnclassified {
    attr count = 3.0 [1]
  }
  req R_PWR "R-1" {
    attr maxW = 15.0 [W]
    require maxW > 0.0 [W]
  }
  part Rig {
    part sup : Supply
    part sa : SensorA
    part sb : SensorB
    part sc : SensorC
    part sink : Sink
    connect sup.out -> sa.pwr via PwrLink
    connect sa.sig -> sink.sig_in via SigLink
    satisfy R_PWR
  }
}
"#;

const SPACE_MODEL: &str = r#"
pkg Drone {
  part Battery {
    attr mass = 1.0 [kg] @role(mass)
    attr power = 50.0 [W] @role(power)
    attr cost = 80.0 [USD] @custom_unit("currency") @role(cost)
  }
  part Frame {
    attr mass = 0.5 [kg] @role(mass)
    attr cost = 40.0 [USD] @custom_unit("currency") @role(cost)
  }
  part Quad {
    part bat : Battery
    part frame : Frame
  }
}
"#;

/// The rows of the tables, without their head and the line below it.
fn rows(markdown: &str) -> Vec<&str> {
    let lines = markdown.lines().collect::<Vec<_>>();
    let is_row = |i: &usize| lines[*i].starts_with('|') && !lines[*i].starts_with("| ---");
    let is_head = |i: &usize| lines.get(i + 1).is_some_and(|l| l.starts_with("| ---"));
    let of_table = (0..lines.len()).filter(|i| is_row(i) && !is_head(i));
    of_table.map(|i| lines[i]).collect()
}

#[test]
fn safety_report_names_goals_risks_and_what_fails_alone() {
    let report = build_safety_report("BrakeSafety", &model_from(SAFETY_MODEL));
    // The two channels fail only together; the pedal, which no other part backs, fails alone.
    let (alone, together) = (
        report.single_point_fault_count,
        report.dual_channel_cut_set_count,
    );
    assert_eq!((alone, together, report.max_rpn), (1, 1, 108));
    let found = render_safety_report_markdown(&report);
    let expected = [
        "| `SG-1` | `SG_STOP` | **ASIL_D** | `mechanical brake engaged` | 50 | BrakeSystem | PrimaryPath (ASIL_B) + BackupPath (ASIL_B) |",
        "| `SG-2` | `R_UNVERIFIED` | **ASIL_B** | `alert driver` | unknown (TBD) | — | — |",
        "| `PrimaryPath` | `stuck open` | `loss of braking` | 9 | 3 | 4 | **108** | ASIL_D |",
        "| `Pedal` | `jammed` | `late braking` | 8 | 1 | 6 | **48** | ASIL_C |",
        "| `BackupPath` | `short circuit` | `degraded braking` | 7 | 2 | 3 | **42** | ASIL_B |",
        "| 2 | `dual_channel_decomposed` | `SG-1` | `PrimaryPath:stuck open ∧ BackupPath:short circuit` | Independent ASIL decomposition (PrimaryPath [ASIL_B] + BackupPath [ASIL_B]) inside BrakeSystem |",
        "| 1 | `single_point_fault` | `late braking` | `Pedal:jammed` | Unmitigated single-point fault (RPN=48, S=8, O=1, D=6) |",
    ];
    assert_eq!(rows(&found), expected);
}

/// Two statements that exclude each other are an error only if both are required.
#[test]
fn the_strength_of_a_requirement_decides_what_a_contradiction_is() {
    let codes = |strength: &str| {
        let text = format!(
            "pkg P {{ req Lit \"R1\" {{ logic \"on(lamp)\" }}
              req Dark \"R2\" {strength} {{ logic \"on(lamp) => false\" }} }}"
        );
        let report = MicroSession::new().apply_patch(&text, false);
        let diagnostics = report.diagnostics.into_iter();
        diagnostics.map(|d| (d.code, d.problem)).collect::<Vec<_>>()
    };
    let found = ["", "@strength(required)", "@strength(goal)"].map(|s| codes(s).remove(0).0);
    assert_eq!(
        found,
        [
            "logic_contradiction",
            "logic_contradiction",
            "logic_tradeoff"
        ]
    );
    let expected =
        "unknown strength `requird`: use one of required, goal, option, assumption, info";
    assert_eq!(
        codes("@strength(requird)"),
        [("parse_error".into(), expected.into())]
    );
}

#[test]
fn a_safety_goal_can_be_unfinished() {
    let model = model_from(
        "pkg P { req A \"R1\" @safety_goal() {} req B \"R2\" @safety_goal(asil: ASIL_B,) {} }",
    );
    let goals = build_safety_report("P", &model).safety_goals;
    let goals: Vec<_> = goals.iter().map(|g| (&*g.req_name, &*g.asil)).collect();
    assert_eq!(goals, [("A", ""), ("B", "ASIL_B")]);
}

/// The names of a safety goal and of the two sides are as SysML has them, in any package.
#[test]
fn a_safety_goal_in_a_package_of_another() {
    let text = SAFETY_MODEL.replace("ASIL_D", "AsilD");
    let rows = |text: &str| {
        let model = model_from(text);
        let of = |name: &str| model.packages.iter().find(|p| p.name == name);
        let inner = of("Top").and_then(|top| {
            top.members.iter().find_map(|m| match m {
                sysml_ir::PackageMember::Package(inner) => Some(inner),
                _ => None,
            })
        });
        let package = inner.or(of("BrakeSafety")).unwrap();
        let goals = package.members.iter().filter_map(|m| match m {
            sysml_ir::PackageMember::RequirementDef(r) => Some(r.safety_goal.clone()?.asil),
            _ => None,
        });
        let sides = package.members.iter().filter_map(|m| match m {
            sysml_ir::PackageMember::PartDef(d) => Some(&d.asil_decompositions),
            _ => None,
        });
        let sides = sides.flatten();
        let sides = sides.map(|d| format!("{} {} {}", d.goal, d.left_part, d.right_part));
        (goals.collect::<Vec<_>>(), sides.collect::<Vec<_>>())
    };
    let expected = (
        vec!["ASIL_D".to_string(), "ASIL_B".to_string()],
        vec!["SG-1 PrimaryPath BackupPath".to_string()],
    );
    assert_eq!(rows(&text), expected);
    assert_eq!(rows(&format!("pkg Top {{ {text} }}")), expected);
    // Another requirement of the same name is no safety goal.
    let other = "pkg Zoo { req SG_STOP \"R-9\" {} }";
    assert_eq!(rows(&format!("{other} {text}")), expected);
    assert_eq!(rows(&format!("{text} {other}")), expected);
}

/// The names of the definitions in a model, or in a part of it.
fn names(model: &sysml_ir::Model) -> Vec<&str> {
    use sysml_ir::PackageMember::*;
    let members = model.packages.iter().flat_map(|p| &p.members);
    let mut names: Vec<_> = members
        .filter_map(|m| match m {
            PartDef(d) => Some(d.name.as_str()),
            PortDef(d) => Some(d.name.as_str()),
            InterfaceDef(d) => Some(d.name.as_str()),
            RequirementDef(d) => Some(d.name.as_str()),
            _ => None,
        })
        .collect();
    names.sort();
    names
}

#[test]
fn alike_parts_are_named_with_what_they_share_and_a_slice_holds_one_aspect() {
    let model = model_from(REFACTOR_MODEL);
    let elev = elevate_model(&model);
    assert_eq!(elev.parts_analyzed, 6);
    let [alike] = elev.proposals.as_slice() else {
        panic!("one group of alike parts: {elev:#?}");
    };
    assert_eq!(alike.member_parts, ["SensorA", "SensorB", "SensorC"]);
    assert_eq!(alike.shared_attributes, ["mass", "power", "voltage"]);
    assert_eq!(alike.shared_ports, ["pwr:PwrPort", "sig:SigPort"]);
    let md = render_elevate_markdown(&elev);
    let title = "## 1. Extract `SensorABase` from `SensorA`, `SensorB`, `SensorC`";
    assert!(md.contains(title), "{md}");

    let powered = ["SensorA", "SensorB", "SensorC", "Sink", "Supply"];
    let aspects = classify_model(&model).parts;
    let of_power = |(name, of): (&String, &std::collections::BTreeSet<_>)| {
        of.contains(&ModelAspect::Power).then(|| name.clone())
    };
    assert_eq!(
        aspects.iter().filter_map(of_power).collect::<Vec<_>>(),
        powered
    );

    // With the assembly that holds the powered parts, and without the part that has no power.
    let (power, no_aspect) = slice_model_report(&model, ModelAspect::Power);
    let ports = ["PwrPort", "SigPort"];
    let mut expected = [&ports[..], &["Rig"], &powered].concat();
    expected.sort();
    assert_eq!(names(&power), expected);
    assert!(no_aspect.contains(&"Fleet::PlainUnclassified".to_string()));
    let (mechanics, _) = slice_model_report(&model, ModelAspect::Mechanics);
    assert_eq!(names(&mechanics), ports);
}

#[test]
fn design_space_sweeps_and_evaluates_msysml_ranges() {
    let model = model_from(SPACE_MODEL);
    let opts = SpaceOptions {
        ranges: vec![
            RangeSpec {
                path: "Battery.mass".into(),
                lo: 0.5,
                hi: 1.5,
                unit: Some("kg".into()),
            },
            RangeSpec {
                path: "Frame.mass".into(),
                lo: 400.0,
                hi: 800.0,
                unit: Some("g".into()),
            },
        ],
        contexts: vec!["Quad".into()],
        grid: 3,
        limits: TotalLimits {
            max_mass_kg: Some(1.9),
            max_power_w: Some(100.0),
            max_cost_usd: Some(200.0),
        },
    };
    let space = DesignSpace::new(&model, &opts).expect("build DesignSpace");
    assert!(space.has_space());
    assert_eq!(space.point_count(), 9);
    let base = space.base_point();
    let points = space.grid_points();
    assert_eq!(points.len(), 9);

    // Battery 0.5, 1.0, 1.5 kg with a frame of 0.4, 0.6, 0.8 kg: at most 1.9 kg.
    let of = |pt: &_| {
        let ev = space.evaluate(pt);
        let active: Vec<usize> = (0..ev.outcomes.len()).collect();
        let grams = (ev.totals.mass_kg.unwrap() * 1000.0).round() as u32;
        (grams, ev.feasible(&active))
    };
    let mut found: Vec<_> = points.iter().map(of).collect();
    found.sort();
    let light = [900, 1100, 1300, 1400, 1600, 1800, 1900].map(|g| (g, true));
    let heavy = [2100, 2300].map(|g| (g, false));
    assert_eq!(found, [&light[..], &heavy[..]].concat());
    assert_eq!(of(&base), (1500, true));

    let inst = space.instantiate(&points[0]);
    let ev_inst = space.evaluate_model(&inst);
    let active0: Vec<usize> = (0..ev_inst.outcomes.len()).collect();
    assert_eq!(
        ev_inst.feasible(&active0),
        space.evaluate(&points[0]).feasible(&active0)
    );
    assert_eq!(space.model().packages.len(), model.packages.len());
}
