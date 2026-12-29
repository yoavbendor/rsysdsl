//! Tests for `sysml-paint`: CSS safety parser, `.msysml` model scene painting, and IR painting.

use sysml_micro::MicroSession;
use sysml_paint::{
    generate_default_css, paint_ir_html, paint_model_html, parse_paint_css, scene_from_micro,
    CondOp, PaintCond,
};

const THERMAL_MSYSML: &str = r#"
pkg ThermalPaint {
  item CmdSignal {}
  port CmdPort {
    out sig : CmdSignal
  }
  part Heater {
    attr temp = 300.0 [K]
    attr power = 120.0 [W]
    attr ambient = 295.0 [K]
    port cmd_in : ~CmdPort
  }
  part Controller {
    attr setpoint = 340.0 [K]
    attr enabled = 1.0 [1]
    port cmd_out : CmdPort
  }
  part System {
    part heater : Heater
    part ctrl : Controller
    connect ctrl.cmd_out -> heater.cmd_in
  }
  calc heat_rate(temp: K, power: W, ambient: K) -> K/s (rate_of: Heater::temp) {
    (power * 0.05 [K/(W*s)]) - ((temp - ambient) * 0.1 [1/s])
  }
  req SafeTemp "T-01" on Heater {
    attr limit = 380.0 [K]
    attr actual [K] @evidence
    require actual <= limit
  }
  state HeaterMode on Heater {
    initial Off
    mode Off
    mode Heating
    mode Overtemp
    on Start from Off -> Heating
    on Fault from Heating -> Overtemp
    on Cool from Overtemp -> Off
  }
}
"#;

#[test]
fn css_parser_accepts_safe_rules_and_rejects_unsafe_values() {
    let valid = r#"
      part Heater {
        --accent: #f97316;
        --glow: url(#heatGrad);
      }
      part Heater[state="Overtemp"] {
        border-color: #ef4444;
      }
      part Heater[data.temp > 350.5] {
        --glow: rgba(239, 68, 68, 0.4);
      }
    "#;
    let rules = parse_paint_css(valid).expect("valid CSS parses");
    assert_eq!(rules.len(), 3);
    assert_eq!(
        rules[1].cond,
        Some(PaintCond::State {
            mode: "Overtemp".into()
        })
    );
    assert_eq!(
        rules[2].cond,
        Some(PaintCond::Data {
            attr: "temp".into(),
            op: CondOp::Gt,
            value: 350.5
        })
    );
    for bad in [
        "part X { background: url(https://evil.example/a.png); }",
        "part X { background: javascript:alert(1); }",
        "part X { width: expression(alert(1)); }",
    ] {
        assert!(parse_paint_css(bad).is_err(), "expected rejection: {bad}");
    }
}

#[test]
fn micro_and_ir_models_paint_self_contained_wasm_html() {
    let mut session = MicroSession::new();
    let report = session.apply_patch(THERMAL_MSYSML, false);
    assert!(report.ok, "{:#?}", report.diagnostics);
    let scene = scene_from_micro(&session, "Thermal").expect("scene");
    assert!(!scene.parts.is_empty());
    let css = generate_default_css(&scene);
    assert!(css.contains("part Heater"));
    let html = paint_model_html(&session, "Thermal", None).expect("html");
    assert!(html.contains("const PAYLOAD =") && html.contains("Thermal"));
    let html_ir = paint_ir_html(&session.model(), "Thermal IR", None).expect("ir html");
    assert!(html_ir.contains("const PAYLOAD =") && html_ir.contains("Thermal IR"));
}
