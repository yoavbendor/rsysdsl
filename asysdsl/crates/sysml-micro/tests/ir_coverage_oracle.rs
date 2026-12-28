//! Full `sysml-ir` coverage and round-trip oracle tests for `asysdsl` / `sysml-micro`.

use sysml_ir::{PackageMember, PortionKind, TriggerKind};
use sysml_micro::{validate_wasm_bytes, MicroSession};

const FULL_IR_SHADOW_MSYSML: &str = r#"
use std

library pkg ShadowTypes {
  enum OperatingMode { Idle, Active, Fault }
  attrdef MassSpec {
    attr limit = 10.0 [kg]
  }
  flowdef ThermalStream {}
  metadata ProvenanceMeta {
    attr source : String = "spec"
  }
  viewdef ArchitectureView {}
}

pkg ShadowSystem {
  import ShadowTypes::*

  item DataFrame {}
  port DataPort {
    out frame : DataFrame
  }
  connection LinkConn {
    end src : Node
    end dst : Node
  }
  part Node {
    attr temp = 300.0 [K]
    attr speed = 10.0 [m/s]
    attr active = 0.0 [1]
    port data_out : DataPort[1..2]
    port data_in : ~DataPort[0..*]
  }
  individual part FlightUnit :> Node {
    attr serial = 1.0 [1]
  }
  part Subsystem {
    part primary : Node
    part backup : Node
    timeslice mission_slice : Node
    snapshot launch_snap : Node
    flow data_flow : ThermalStream of DataFrame from primary.data_out to backup.data_in
    bind primary.active = backup.active
    connect primary.data_out -> backup.data_in
  }
  usage part bench_unit : Node

  pkg NestedSub {
    part Helper {
      attr gain = 2.0 [1]
    }
  }

  req Envelope "IR-01" on Node
    @rationale("Source: IR coverage oracle")
  {
    attr max_temp = 350.0 [K]
    attr actual_temp [K] @evidence
    attr min_speed = 5.0 [m/s]
    attr actual_speed [m/s] @evidence
    require (actual_temp <= max_temp) && (actual_speed >= min_speed)
  }

  verify EnvelopeCheck on Node {
    verifies Envelope
  }

  analysis ThermalMargin on Node {
    assert true
  }

  calc scaled_temp(temp: K, gain: 1) -> K {
    let doubled = temp * 2.0
    doubled - temp + 0.0 [K]
  }

  action Activate(n: &mut Node) {
    n.active = 1.0
  }

  state NodeMode on Node {
    initial Ready
    mode Ready
    mode Running entry: Activate
    when subject.temp > 320.0 from Ready -> Running
  }

  view system_arch : ArchitectureView
  allocate bench_unit -> FlightUnit
}
"#;

#[test]
fn shadows_all_extended_sysml_ir_constructs_and_roundtrips() {
    let mut session = MicroSession::new();
    let report = session.apply_patch(FULL_IR_SHADOW_MSYSML, false);
    assert!(
        report.ok,
        "full sysml-ir shadow failed static check: {:#?}",
        report.diagnostics
    );

    let model = session.model();
    let lib = model
        .packages
        .iter()
        .find(|p| p.name == "ShadowTypes")
        .expect("ShadowTypes package");
    assert!(lib.is_library, "library pkg must set is_library");
    assert!(lib
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::EnumDef(_))));
    assert!(lib
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::AttributeDef(_))));
    assert!(lib
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::FlowDef(_))));
    assert!(lib
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::MetadataDef(_))));
    assert!(lib
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::ViewDef(_))));

    let sys = model
        .packages
        .iter()
        .find(|p| p.name == "ShadowSystem")
        .expect("ShadowSystem package");
    assert!(sys
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::ConnectionDef(_))));
    assert!(sys
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::PartUsage(_))));
    assert!(sys
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::Package(p) if p.name == "NestedSub")));
    assert!(sys
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::VerificationDef(_))));
    assert!(sys
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::AnalysisDef(_))));
    assert!(sys
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::ViewUsage(_))));
    assert!(sys
        .members
        .iter()
        .any(|m| matches!(m, PackageMember::Allocation(_))));

    let flight = sys
        .members
        .iter()
        .find_map(|m| match m {
            PackageMember::PartDef(p) if p.name == "FlightUnit" => Some(p),
            _ => None,
        })
        .expect("FlightUnit");
    assert!(flight.is_individual);

    let sub = sys
        .members
        .iter()
        .find_map(|m| match m {
            PackageMember::PartDef(p) if p.name == "Subsystem" => Some(p),
            _ => None,
        })
        .expect("Subsystem");
    assert_eq!(sub.flows.len(), 1);
    assert_eq!(sub.bindings.len(), 1);
    assert!(sub
        .parts
        .iter()
        .flat_map(|p| &p.portions)
        .any(|p| p.kind == PortionKind::Timeslice));
    assert!(sub
        .parts
        .iter()
        .flat_map(|p| &p.portions)
        .any(|p| p.kind == PortionKind::Snapshot));

    let node = sys
        .members
        .iter()
        .find_map(|m| match m {
            PackageMember::PartDef(p) if p.name == "Node" => Some(p),
            _ => None,
        })
        .expect("Node");
    assert!(node.ports[0].multiplicity.is_some());
    assert!(node.ports[1].multiplicity.is_some());

    let req = sys
        .members
        .iter()
        .find_map(|m| match m {
            PackageMember::RequirementDef(r) if r.name == "Envelope" => Some(r),
            _ => None,
        })
        .expect("Envelope");
    let rc = req.require_constraints[0].as_str();
    assert!(
        rc.contains(" and ") && !rc.contains("&&"),
        "expected normalized `and` operator, got: {rc}"
    );

    let calc = sys
        .members
        .iter()
        .find_map(|m| match m {
            PackageMember::CalcDef(c) if c.name == "scaled_temp" => Some(c),
            _ => None,
        })
        .expect("scaled_temp");
    assert_eq!(calc.locals.len(), 1);
    assert!(calc.result_expr.as_str().contains("[K]"));

    let st = sys
        .members
        .iter()
        .find_map(|m| match m {
            PackageMember::StateDef(s) if s.name == "NodeMode" => Some(s),
            _ => None,
        })
        .expect("NodeMode");
    assert_eq!(
        st.transitions[0].timing.as_ref().map(|t| t.kind),
        Some(TriggerKind::When)
    );

    let wasm = session.emit_wasm();
    validate_wasm_bytes(&wasm.bytes).expect("wasm must validate");
    let sysml = session.emit_sysml();
    assert!(sysml.contains("library package ShadowTypes"));
    assert!(sysml.contains("individual part def FlightUnit"));
    assert!(sysml.contains("enum def OperatingMode"));
    assert!(sysml.contains("timeslice mission_slice : Node"));
    assert!(sysml.contains("snapshot launch_snap : Node"));
}

#[test]
fn power_tools_differential_product_matrix_matches_sysml_ir() {
    let src = r#"
use std
pkg Mod (layer: modules) {
  abstract module Motor { attr power = 100.0 [W] }
  module MotorHi (variant_of: Motor) { attr :>> power = 250.0 [W] }
}
pkg CorePkg (layer: core) {
  import Mod::*
  core Base {
    part motor : Motor
  }
}
pkg FeatPkg (layer: features) {
  import Mod::*
  import CorePkg::*
  feature Turbo (core: Base, adapt: { motor = MotorHi }) {}
}
pkg ProdPkg (layer: products) {
  import Mod::*
  import CorePkg::*
  import FeatPkg::*
  product Standard (core: Base) {}
  product Pro (core: Base, features: [Turbo]) {}
}
"#;
    let mut session = MicroSession::new();
    let rep = session.apply_patch(src, true);
    assert!(
        rep.ok,
        "product-line oracle failed strict OMG audit: {:#?}",
        rep.diagnostics
    );
    let model = session.model();
    let pl = sysml_ir::products::PlIndex::new(&model);
    assert_eq!(
        pl.with_role(sysml_ir::product_line::PlRole::Product).len(),
        2
    );
}
