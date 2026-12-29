//! Fast `.msysml`-driven tests covering `sysml-view` (`viewer.rs` and `product_line_view.rs`).

use sysml_analyze::product_line::product_matrix;
use sysml_micro::MicroSession;
use sysml_view::{
    build_viewer_snapshot, product_dim_sets, product_line_html, render_standalone_html,
    ViewerOptions, ViewerTheme, ViewerView,
};

const RICH_MODEL: &str = r#"
pkg DemoSys {
  item Cmd { attr level = 0.0 [1] }
  item Heat { attr power = 0.0 [W] }
  port CmdPort {}
  port HeatPort {}
  interface CmdLink { end a: CmdPort; end b: ~CmdPort }
  interface HeatLink { end a: HeatPort; end b: ~HeatPort }

  part Controller {
    attr mass = 0.25 [kg] @role(mass)
    attr power = 5.0 [W] @role(power)
    attr target = 350.0 [K]
    port cmd_out : CmdPort
  }

  part Heater {
    attr mass = 0.8 [kg] @role(mass)
    attr power = 120.0 [W] @role(power)
    attr temp = 300.0 [K]
    port cmd_in : ~CmdPort
    port heat_out : HeatPort
  }

  part Tank {
    attr mass = 2.0 [kg] @role(mass)
    attr volume = 1.5 [L]
    attr pending = 0.0 [TBD("supplier datasheet pending")]
    port heat_in : ~HeatPort
  }

  action HeatUp(h: &mut Heater) {
    h.temp = h.temp + 1.0
  }

  state Mode on Heater {
    initial Off
    mode Off
    mode Heating entry: HeatUp
    mode Fault
    on Cmd from Off -> Heating when event.level > 0.5
    when temp > 380.0 [K] from Heating -> Fault
    after 30.0 [s] from Heating -> Off effect: HeatUp
  }

  req R_TEMP "R-1" {
    attr limit = 370.0 [K]
    require limit > 300.0 [K]
  }

  part Assembly {
    part ctrl : Controller
    part heater : Heater
    part tank : Tank
    connect ctrl.cmd_out -> heater.cmd_in via CmdLink
    connect heater.heat_out -> tank.heat_in via HeatLink
    satisfy R_TEMP
  }
}
"#;

fn parse_msysml(src: &str) -> sysml_ir::Model {
    let mut session = MicroSession::new();
    let report = session.apply_patch(src, false);
    assert!(report.ok, "parse failed: {:#?}", report.diagnostics);
    session.sysml_model()
}

#[test]
fn viewer_snapshots_cover_all_view_kinds_from_msysml() {
    let model = parse_msysml(RICH_MODEL);
    let views = [
        ViewerView::General,
        ViewerView::Interconnection,
        ViewerView::State,
        ViewerView::Activity,
        ViewerView::Sequence,
        ViewerView::UseCase,
        ViewerView::Tree,
        ViewerView::Package,
        ViewerView::Graph,
        ViewerView::Hierarchy,
    ];
    for view in views {
        let snap = build_viewer_snapshot(&model, view);
        assert_eq!(snap.current_view, view.runtime_id());
        assert!(
            !snap.elements.is_empty(),
            "view {view:?} produced no elements"
        );
        let json = serde_json::to_string(&snap).unwrap();
        assert!(!json.contains("NaN"), "view {view:?} contained NaN");
    }
    let ibd =
        serde_json::to_string(&build_viewer_snapshot(&model, ViewerView::Interconnection)).unwrap();
    assert!(ibd.contains("Controller"), "{ibd}");
    assert!(ibd.contains("Heater"), "{ibd}");
    assert!(ibd.contains("Tank"), "{ibd}");
}

#[test]
fn standalone_html_renders_both_themes_and_optional_trace() {
    let model = parse_msysml(RICH_MODEL);
    let dark = render_standalone_html(
        &model,
        &ViewerOptions {
            title: "Demo Dark".into(),
            initial_view: ViewerView::Interconnection,
            theme: ViewerTheme::Dark,
            trace_json: None,
        },
    );
    assert!(dark.contains("Demo Dark"));
    assert!(dark.contains("Controller"));
    assert!(!dark.contains("translate(NaN"));

    let light = render_standalone_html(
        &model,
        &ViewerOptions {
            title: "Demo Light".into(),
            initial_view: ViewerView::State,
            theme: ViewerTheme::Light,
            trace_json: Some(r#"{"scenario":"nom","time_s":[0.0,1.0],"signals":[]}"#.into()),
        },
    );
    assert!(light.contains("Demo Light"));
    assert!(light.contains("light"));
    assert!(light.contains("Heating"));
}

#[test]
fn product_line_view_and_dim_sets_render_from_msysml_fixture() {
    let src = include_str!("../../sysml-micro/tests/fixtures/power_tools_line.msysml");
    let model = parse_msysml(src);

    let matrix = product_matrix(&model);
    assert!(!matrix.products.is_empty(), "expected products in fixture");
    assert!(!matrix.features.is_empty(), "expected features in fixture");

    let all_html = product_line_html(&matrix, "Power Tools Family", None);
    assert!(all_html.contains("Power Tools Family"));
    for product in &matrix.products {
        assert!(all_html.contains(product), "missing product {product}");
    }
    for feat in &matrix.features {
        assert!(
            all_html.contains(&feat.feature),
            "missing feature {}",
            feat.feature
        );
    }

    let first = &matrix.products[0];
    let selected_html = product_line_html(&matrix, "Power Tools Family", Some(first));
    assert!(selected_html.contains(first));
    assert!(selected_html.contains("<svg"));
    assert!(!selected_html.contains("NaN"));

    let dims = product_dim_sets(&model);
    assert!(!dims.is_empty(), "expected product dim sets");
    let dim_html = render_standalone_html(
        &model,
        &ViewerOptions {
            title: "Power Tools Viewer".into(),
            initial_view: ViewerView::General,
            theme: ViewerTheme::Dark,
            trace_json: None,
        },
    );
    assert!(dim_html.contains("Power Tools Viewer"));
}
