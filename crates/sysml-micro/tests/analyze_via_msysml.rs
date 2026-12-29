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

#[test]
fn safety_report_builds_and_renders_from_msysml() {
    let model = model_from(SAFETY_MODEL);
    let report = build_safety_report("BrakeSafety", &model);
    assert_eq!(report.model_name, "BrakeSafety");
    assert_eq!(report.safety_goals.len(), 2);
    assert_eq!(report.fmea_entries.len(), 2);
    assert_eq!(report.total_decompositions, 1);
    let md = render_safety_report_markdown(&report);
    assert!(md.contains("BrakeSafety"));
    assert!(md.contains("SG_STOP"));
    assert!(md.contains("stuck open"));
    assert!(md.contains("ASIL"));
}

#[test]
fn refactor_elevate_classify_and_slice_from_msysml() {
    let model = model_from(REFACTOR_MODEL);
    let elev = elevate_model(&model);
    assert!(elev.parts_analyzed >= 3);
    assert!(
        elev.proposal_count >= 1,
        "expected SensorA/B/C elevation proposal"
    );
    let md = render_elevate_markdown(&elev);
    assert!(md.contains("Extract"));

    let cls = classify_model(&model);
    assert!(cls.parts.contains_key("Supply"));
    assert!(cls.requirements.contains_key("R_PWR"));

    let (power_slice, _unclassified) = slice_model_report(&model, ModelAspect::Power);
    assert!(!power_slice.packages.is_empty());

    let (mech_slice, _) = slice_model_report(&model, ModelAspect::Mechanics);
    assert!(!mech_slice.packages.is_empty());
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
    let _base_id = space.point_id(&base);
    let _base_choices = space.choices(&base);
    let points = space.grid_points();
    assert_eq!(points.len(), 9);

    let mut feasible = 0usize;
    let mut infeasible = 0usize;
    for pt in &points {
        let ev = space.evaluate(pt);
        let active: Vec<usize> = (0..ev.outcomes.len()).collect();
        if ev.feasible(&active) {
            feasible += 1;
        } else {
            infeasible += 1;
        }
    }
    assert!(
        feasible > 0 && infeasible > 0,
        "expected mix of feasible/infeasible points"
    );

    let inst = space.instantiate(&points[0]);
    let ev_inst = space.evaluate_model(&inst);
    let active0: Vec<usize> = (0..ev_inst.outcomes.len()).collect();
    assert_eq!(
        ev_inst.feasible(&active0),
        space.evaluate(&points[0]).feasible(&active0)
    );
    assert_eq!(space.model().packages.len(), model.packages.len());
}
