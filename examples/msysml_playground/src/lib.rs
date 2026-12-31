//! Browser-side WebAssembly compiler for the 3-panel `.msysml` + live `sysml-net` playground.
//!
//! Exports a minimal C ABI (`alloc`, `dealloc`, `compile`, `net_step`, `net_reset`,
//! `net_set_ota_burst`, `net_set_bottleneck`, `output_ptr`, `output_len`) so the static GitHub
//! Pages site runs `sysml-micro`, `sysml-sim::bfs`, `sysml-emit`, `sysml-view`, `sysml-paint`,
//! and `sysml-net` entirely in the browser with zero server and zero CDN dependencies.

use std::cell::{Cell, RefCell};

use serde::Serialize;
use sysml_ir::Severity;
use sysml_micro::{MicroDiagnostic, MicroSession};
use sysml_paint::paint_model_html;
use sysml_sim::bfs::check_ir_state_machines;
use sysml_view::{ViewerOptions, ViewerShell, ViewerTheme, ViewerView};

mod calculations;
mod margins;
mod net_bridge;
mod symbols;
mod trade;

use calculations::{calculate, Calculations};
use net_bridge::NetSession;

/// JSON payload returned by [`compile_playground`] and the WASM `compile` export.
#[derive(Debug, Clone, Serialize)]
pub struct PlaygroundOutput {
    pub ok: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub diagnostics: Vec<MicroDiagnostic>,
    pub symbols: Vec<symbols::SymbolSpan>,
    pub margins: Vec<margins::RequirementMargin>,
    pub trade_study: Option<trade::TradeStudySummary>,
    pub sysml_text: Option<String>,
    /// The diagram; the page has the scripts for it.
    pub view: Option<ViewerShell>,
    pub paint_html: Option<String>,
    pub has_network: bool,
    pub net_init: Option<serde_json::Value>,
}

/// The SysML, the run and the findings of the page's `net { ... }`.
fn read_network(text: &str) -> Result<(String, NetSession, Vec<MicroDiagnostic>), String> {
    let (net, findings) = sysml_net::net::text::check(text)?;
    let diagnostic = |f: &sysml_net::check::Finding| {
        sysml_micro::net_finding(&f.check, f.severity, &f.message, text)
    };
    let findings = findings.iter().map(diagnostic).collect();
    Ok((net.to_sysml()?, NetSession::new(net)?, findings))
}

fn compile_with_net(src: &str) -> (PlaygroundOutput, Option<NetSession>) {
    let (msysml_src, net_block) = sysml_micro::split_net(src);
    let mut session = MicroSession::new();
    let report = session.apply_patch(&msysml_src, false);
    let mut diagnostics = report.diagnostics;
    let mut error_count = report.error_count;
    let mut warning_count = report.warning_count;

    if report.ok {
        let model = session.model();
        let bfs_diags = unreachable_mode_diags(&msysml_src, &model);
        error_count += bfs_diags.len();
        diagnostics.extend(bfs_diags);
    }

    let network = net_block.map(|text| read_network(&text));
    let (net_sysml, net_session) = match network {
        None => (None, None),
        Some(Ok((text, session, findings))) => {
            let is_error = |d: &&MicroDiagnostic| d.severity == Severity::Error;
            let errors = findings.iter().filter(is_error).count();
            error_count += errors;
            warning_count += findings.len() - errors;
            diagnostics.extend(findings);
            (Some(text), (errors == 0).then_some(session))
        }
        Some(Err(e)) => {
            error_count += 1;
            diagnostics.push(sysml_micro::net_error(&e));
            (None, None)
        }
    };
    let net_init = net_session.as_ref().map(NetSession::initial_json);

    let ok = error_count == 0;
    let has_network = net_init.is_some();
    let symbols = symbols::extract_symbols(src);
    let mut calculated = Calculations::default();
    let (sysml_text, view, paint_html) = if ok {
        let sysml_model = session.sysml_model();
        calculated = calculate(&sysml_model, &symbols);
        let mut text = session.emit_sysml();
        if let Some(ns) = net_sysml {
            text.push_str("\n\n");
            text.push_str(&ns);
        }
        let opts = ViewerOptions {
            title: "SysML v2 View".into(),
            initial_view: ViewerView::Interconnection,
            theme: ViewerTheme::Light,
            trace_json: None,
        };
        let view = ViewerShell::new(&sysml_model, &opts);
        let paint = paint_model_html(&session, "Live Paint", None).ok();
        (Some(text), Some(view), paint)
    } else {
        (None, None, None)
    };

    warning_count += calculated.warnings.len();
    diagnostics.extend(calculated.warnings);
    let out = PlaygroundOutput {
        ok,
        error_count,
        warning_count,
        diagnostics,
        symbols,
        margins: calculated.margins,
        trade_study: calculated.trade_study,
        sysml_text,
        view,
        paint_html,
        has_network,
        net_init,
    };
    (out, net_session)
}

/// Check `.msysml` (and optional `net { ... }`) source, run BFS reachability, and emit SysML v2
/// text, diagram HTML, live paint HTML, and initial `sysml-net` bundle when error-free.
pub fn compile_playground(src: &str) -> PlaygroundOutput {
    compile_with_net(src).0
}

fn unreachable_mode_diags(src: &str, model: &sysml_ir::Model) -> Vec<MicroDiagnostic> {
    let mut out = Vec::new();
    for machine in check_ir_state_machines(model) {
        let name = &machine.state_machine;
        let start = machine.initial_state.as_deref().unwrap_or("<initial>");
        for state in &machine.unreachable_states {
            let (line, cs, ce) = find_mode_span(src, name, state)
                .map(|(l, s, e)| (Some(l), Some(s), Some(e)))
                .unwrap_or((None, None, None));
            out.push(MicroDiagnostic {
                code: "FSM-UNREACHABLE".into(),
                severity: sysml_ir::Severity::Error,
                element: format!("{}::{name}.{state}", machine.package),
                problem: format!("state `{state}` is unreachable from `{start}`"),
                fix: format!(
                    "add a transition reaching `{state}` from `{start}` in `state {name}`, or remove `mode {state}`"
                ),
                line,
                col_start: cs,
                col_end: ce,
            });
        }
    }
    out
}

fn find_mode_span(src: &str, machine: &str, state: &str) -> Option<(usize, usize, usize)> {
    let header = format!("state {machine}");
    let mode_tok = format!("mode {state}");
    let mut in_machine = false;
    let mut fallback = None;
    for (i, raw) in src.lines().enumerate() {
        let code = raw.split("//").next().unwrap_or("");
        let trimmed = code.trim();
        let ln = i + 1;
        if !in_machine {
            if starts_with_word(trimmed, &header) {
                in_machine = true;
                let col = raw
                    .find(&header)
                    .map(|b| raw[..b].chars().count() + 1)
                    .unwrap_or(1);
                fallback = Some((ln, col, col + header.chars().count()));
                if let Some(span) = token_span(raw, ln, &mode_tok) {
                    return Some(span);
                }
            }
            continue;
        }
        if let Some(span) = token_span(raw, ln, &mode_tok) {
            return Some(span);
        }
        if trimmed == "}" {
            in_machine = false;
        }
    }
    fallback
}

fn token_span(raw: &str, line: usize, needle: &str) -> Option<(usize, usize, usize)> {
    let code = raw.split("//").next().unwrap_or("");
    let pos = code.find(needle)?;
    let after = &code[pos + needle.len()..];
    if after
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    let cs = code[..pos].chars().count() + 1;
    let ce = cs + needle.chars().count();
    Some((line, cs, ce))
}

fn starts_with_word(line: &str, prefix: &str) -> bool {
    let Some(rest) = line.strip_prefix(prefix) else {
        return false;
    };
    rest.is_empty()
        || !rest
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

thread_local! {
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static OUT_LEN: Cell<usize> = const { Cell::new(0) };
    static CAPTURE_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static CAP_LEN: Cell<usize> = const { Cell::new(0) };
    static NET_SESSION: RefCell<Option<NetSession>> = const { RefCell::new(None) };
}

fn store_json(bytes: Vec<u8>, status: i32) -> i32 {
    OUT_LEN.with(|l| l.set(bytes.len()));
    OUTPUT.with(|cell| *cell.borrow_mut() = bytes);
    status
}

fn store_capture(bytes: Vec<u8>) -> usize {
    let len = bytes.len();
    CAP_LEN.with(|l| l.set(len));
    CAPTURE_BUF.with(|cell| *cell.borrow_mut() = bytes);
    len
}

fn store_net_result(res: Result<serde_json::Value, String>) -> i32 {
    match res {
        Ok(val) => store_json(serde_json::to_vec(&val).unwrap_or_default(), 0),
        Err(msg) => store_json(
            serde_json::to_vec(&serde_json::json!({ "error": msg })).unwrap_or_default(),
            1,
        ),
    }
}

fn with_net_session<F>(f: F) -> i32
where
    F: FnOnce(&mut net_bridge::NetSession) -> Result<serde_json::Value, String>,
{
    let res = NET_SESSION.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(ns) = guard.as_mut() else {
            return Err("no active network simulation".into());
        };
        f(ns)
    });
    store_net_result(res)
}

unsafe fn slice_from_raw<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    }
}

#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    let mut buf = Vec::with_capacity(len);
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// # Safety
/// `ptr` must have been returned by [`alloc`] with the same `len`.
#[no_mangle]
pub unsafe extern "C" fn dealloc(ptr: *mut u8, len: usize) {
    if !ptr.is_null() {
        drop(Vec::from_raw_parts(ptr, 0, len));
    }
}

/// Compile UTF-8 `.msysml` source at `(ptr, len)` and leave JSON output at `output_ptr`/`output_len`.
/// Returns `0` when the model has no errors, `1` when diagnostics contain errors.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn compile(ptr: *const u8, len: usize) -> i32 {
    let src = std::str::from_utf8(slice_from_raw(ptr, len)).unwrap_or("");
    let (out, net_session) = compile_with_net(src);
    let runs = net_session.filter(|_| out.ok);
    NET_SESSION.with(|cell| *cell.borrow_mut() = runs);
    let json = serde_json::to_vec(&out).unwrap_or_else(|e| {
        format!(r#"{{"ok":false,"error_count":1,"warning_count":0,"diagnostics":[{{"code":"internal","severity":"error","element":"","problem":"{e}","fix":""}}],"has_network":false}}"#).into_bytes()
    });
    store_json(json, if out.ok { 0 } else { 1 })
}

#[no_mangle]
pub extern "C" fn net_step(buckets: u32) -> i32 {
    with_net_session(|ns| ns.step(buckets as usize))
}

#[no_mangle]
pub extern "C" fn net_reset() -> i32 {
    with_net_session(|ns| ns.reset())
}

#[no_mangle]
pub extern "C" fn net_set_ota_burst(active: u32) -> i32 {
    with_net_session(|ns| ns.set_ota_burst(active != 0))
}

#[no_mangle]
pub extern "C" fn net_set_bottleneck(active: u32) -> i32 {
    with_net_session(|ns| ns.set_bottleneck(active != 0))
}

/// Configure streaming PCAPNG ingestion from UTF-8 JSON `FeedConfig` at `(ptr, len)`.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn net_feed_configure(ptr: *const u8, len: usize) -> i32 {
    let bytes = slice_from_raw(ptr, len);
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => return store_net_result(Err(format!("invalid UTF-8 feed config: {e}"))),
    };
    with_net_session(|ns| ns.feed_configure(text))
}

/// Push raw PCAPNG bytes at `(ptr, len)` into the configured `PcapNgFeeder`.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn net_feed_push(ptr: *const u8, len: usize) -> i32 {
    let bytes = slice_from_raw(ptr, len);
    with_net_session(|ns| ns.feed_push(bytes))
}

/// Mark the upstream PCAPNG feed as EOF so remaining queued frames drain to completion.
#[no_mangle]
pub extern "C" fn net_feed_eof() -> i32 {
    with_net_session(|ns| ns.feed_eof())
}

/// Start streaming PCAPNG port capture for UTF-8 JSON array of port globs at `(ptr, len)`.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn net_capture_start(ptr: *const u8, len: usize) -> i32 {
    let bytes = slice_from_raw(ptr, len);
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => return store_net_result(Err(format!("invalid UTF-8 capture globs: {e}"))),
    };
    with_net_session(|ns| ns.capture_start(text))
}

/// Drain newly captured PCAPNG bytes into `capture_ptr()` / `capture_len()` and return byte count.
#[no_mangle]
pub extern "C" fn net_capture_drain() -> usize {
    let bytes = NET_SESSION.with(|cell| {
        let mut guard = cell.borrow_mut();
        guard
            .as_mut()
            .map(net_bridge::NetSession::capture_drain)
            .unwrap_or_default()
    });
    store_capture(bytes)
}

/// Flush and finish streaming PCAPNG capture; leaves final bytes at `capture_ptr()` / `capture_len()`.
#[no_mangle]
pub extern "C" fn net_capture_finish() -> usize {
    let bytes = NET_SESSION.with(|cell| {
        let mut guard = cell.borrow_mut();
        guard
            .as_mut()
            .and_then(|ns| ns.capture_finish().ok())
            .unwrap_or_default()
    });
    store_capture(bytes)
}

#[no_mangle]
pub extern "C" fn capture_ptr() -> *const u8 {
    CAPTURE_BUF.with(|cell| cell.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn capture_len() -> usize {
    CAP_LEN.with(Cell::get)
}

#[no_mangle]
pub extern "C" fn output_ptr() -> *const u8 {
    OUTPUT.with(|cell| cell.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn output_len() -> usize {
    OUT_LEN.with(Cell::get)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_cooler_guide_compiles_all_three_views() {
        let guide = include_str!("../../../docs/MSYSML.md");
        let (_, after) = guide.split_once("```msysml\n").unwrap();
        let (model, _) = after.split_once("```").unwrap();
        let out = compile_playground(model);
        assert!(out.ok, "{:#?}", out.diagnostics);
        assert_eq!(out.error_count, 0);
        assert!(!out.has_network);
        let sysml = out.sysml_text.expect("sysml_text");
        assert!(sysml.contains("package Cooler"), "{sysml}");
        let view = out.view.expect("view");
        assert!(view.snapshot.elements.iter().any(|e| e.name == "Cooler"));
        assert!(view.html.len() < 50_000, "the page has the scripts");
        assert!(out
            .paint_html
            .expect("paint_html")
            .contains("instantiateWasmVm"));
    }

    #[test]
    fn unit_and_unreachable_errors_return_exact_spans_and_fixes() {
        let bad_unit = "pkg P {\n  part A {\n    attr m = 5.0\n  }\n}";
        let out = compile_playground(bad_unit);
        assert!(!out.ok);
        let d = out
            .diagnostics
            .iter()
            .find(|d| d.code == "missing_unit")
            .expect("missing_unit");
        assert_eq!(d.line, Some(3));
        assert!(d.col_start.is_some() && d.col_end.is_some());
        assert!(!d.fix.trim().is_empty());

        let orphan = "pkg P {\n  item Go {}\n  part Lamp { exhibit Mode }\n  state Mode on Lamp {\n    initial Off\n    mode Off\n    mode On\n    mode Orphan\n    on Go from Off -> On\n  }\n}";
        let out2 = compile_playground(orphan);
        assert!(!out2.ok);
        let d2 = out2
            .diagnostics
            .iter()
            .find(|d| d.code == "FSM-UNREACHABLE")
            .expect("FSM-UNREACHABLE");
        assert_eq!(d2.line, Some(8));
    }

    #[test]
    fn sdv_model_compiles_and_simulates_network_buckets() {
        let src = include_str!("../../sdv/sdv.msysml");
        let (out, Some(mut ns)) = compile_with_net(src) else {
            panic!("SDV should return a NetSession");
        };
        assert!(out.ok, "{:#?}", out.diagnostics);
        assert_eq!(out.warning_count, 0, "{:#?}", out.diagnostics);
        assert!(out.has_network);
        let sysml = out.sysml_text.expect("sysml_text");
        assert!(sysml.contains("package SoftwareDefinedVehicle"), "{sysml}");
        assert!(sysml.contains("package SdvNetworkModel"), "{sysml}");

        let step = ns.step(10).expect("step 10 buckets");
        let rows = step["rows"].as_array().expect("rows array");
        assert_eq!(rows.len(), 10);
        assert!(rows
            .iter()
            .any(|r| !r["wire_activity"].as_array().unwrap().is_empty()));
        assert!(rows
            .iter()
            .any(|r| !r["timing_activity"].as_array().unwrap().is_empty()));
        assert!(rows
            .iter()
            .any(|r| r["management"].as_array().is_some_and(|m| !m.is_empty())));
        let total_drops: f64 = rows
            .iter()
            .flat_map(|r| r["drops"].as_array().unwrap())
            .filter_map(|v| v.as_f64())
            .sum();
        assert_eq!(total_drops, 0.0, "nominal SDV traffic should not drop");
    }

    #[test]
    fn sdv_ota_burst_and_bottleneck_work_cleanly() {
        let src = include_str!("../../sdv/sdv.msysml");
        let (out, Some(mut ns)) = compile_with_net(src) else {
            panic!("SDV should return a NetSession");
        };
        assert!(out.ok, "{:#?}", out.diagnostics);
        ns.set_ota_burst(true).expect("ota burst");
        ns.set_bottleneck(true).expect("bottleneck");
        let step = ns.step(8).expect("step congested");
        let rows = step["rows"].as_array().expect("rows");
        let max_util = rows
            .iter()
            .flat_map(|r| r["util"].as_array().unwrap())
            .filter_map(|v| v.as_f64())
            .fold(0.0f64, f64::max);
        assert!(
            max_util > 0.5,
            "expected high link utilization, got {max_util}"
        );
        let reset = ns.reset().expect("reset");
        assert!(reset["bundle"]["nodes"].as_array().unwrap().len() >= 15);
    }

    #[test]
    fn sdv_symbols_map_pkg_and_net_declarations() {
        let src = include_str!("../../sdv/sdv.msysml");
        let out = compile_playground(src);
        assert!(out.ok, "{:#?}", out.diagnostics);
        let find = |kind: &str, name: &str| {
            out.symbols
                .iter()
                .find(|s| s.kind == kind && s.name == name)
                .unwrap_or_else(|| panic!("missing symbol {kind} {name}"))
        };
        let sc = find("part", "SafetyController");
        assert!(sc.end_line > sc.line);
        let sw = find("bridge", "swFront");
        assert!(sw.line > sc.line && sw.end_line >= sw.line);
        let cam = find("sensor", "frontCamL");
        assert!(cam.key.starts_with("SdvNetwork::"));
        let stream = find("stream", "motionCmd");
        assert!(stream.col_end > stream.col_start);
        assert!(out.symbols.iter().any(|s| s.kind == "link"));
        assert!(out.symbols.iter().any(|s| s.kind == "state"));
        assert!(out.symbols.iter().any(|s| s.kind == "req"));
    }

    #[test]
    fn sdv_margins_report_thin_and_violated_requirements() {
        let src = include_str!("../../sdv/sdv.msysml");
        let out = compile_playground(src);
        assert!(out.ok, "{:#?}", out.diagnostics);
        assert_eq!(out.margins.len(), 6, "{:#?}", out.margins);

        let pwr = out
            .margins
            .iter()
            .find(|m| m.id == "PWR-01")
            .expect("PWR-01 margin");
        assert_eq!(pwr.req_name, "PWR_Budget");
        assert_eq!(pwr.status, "thin");
        assert!((pwr.value.unwrap() - 362.0).abs() < 1e-6, "{pwr:?}");
        assert!((pwr.limit.unwrap() - 400.0).abs() < 1e-6, "{pwr:?}");
        assert!((pwr.margin.unwrap() - 38.0).abs() < 1e-6, "{pwr:?}");

        let saf = out
            .margins
            .iter()
            .find(|m| m.id == "SAF-04")
            .expect("SAF-04 margin");
        assert_eq!(saf.status, "thin");
        assert!((saf.value.unwrap() - 8.5).abs() < 1e-6, "{saf:?}");
        assert!((saf.limit.unwrap() - 8.0).abs() < 1e-6, "{saf:?}");

        let r1 = out
            .margins
            .iter()
            .find(|m| m.id == "R-1")
            .expect("R-1 margin");
        assert_eq!(r1.status, "pass");

        // Raising CentralCompute power from 180 W to 230 W pushes total to 412 W > 400 W.
        let over_budget = src.replace("attr power = 180.0 [W]", "attr power = 230.0 [W]");
        let out2 = compile_playground(&over_budget);
        assert!(out2.ok, "{:#?}", out2.diagnostics);
        let pwr2 = out2
            .margins
            .iter()
            .find(|m| m.id == "PWR-01")
            .expect("PWR-01 over budget");
        assert_eq!(pwr2.status, "fail");
        assert!((pwr2.value.unwrap() - 412.0).abs() < 1e-6, "{pwr2:?}");
        assert!((pwr2.margin.unwrap() - (-12.0)).abs() < 1e-6, "{pwr2:?}");
    }

    #[test]
    fn ebike_progression_lessons_compile_with_margins_and_trade_study() {
        let stages = [
            (
                "01_parts",
                include_str!("../../ebike/01_parts.msysml"),
                0usize,
            ),
            (
                "02_ports",
                include_str!("../../ebike/02_ports.msysml"),
                0usize,
            ),
            (
                "03_requirements",
                include_str!("../../ebike/03_requirements.msysml"),
                3usize,
            ),
            (
                "04_functions",
                include_str!("../../ebike/04_functions.msysml"),
                3usize,
            ),
            (
                "05_states_physics",
                include_str!("../../ebike/05_states_physics.msysml"),
                4usize,
            ),
            (
                "06_trade_study",
                include_str!("../../ebike/06_trade_study.msysml"),
                5usize,
            ),
            (
                "07_change_impact",
                include_str!("../../ebike/07_change_impact.msysml"),
                6usize,
            ),
        ];

        for (name, src, expected_margins) in stages {
            let out = compile_playground(src);
            assert!(out.ok, "{name} failed: {:#?}", out.diagnostics);
            assert_eq!(out.warning_count, 0, "{name}: {:#?}", out.diagnostics);
            assert!(!out.has_network, "{name} should not have a network");
            assert!(out.view.is_some(), "{name} missing view");
            assert!(out.paint_html.is_some(), "{name} missing paint_html");
            assert_eq!(
                out.margins.len(),
                expected_margins,
                "{name} margins: {:#?}",
                out.margins
            );

            if name == "02_ports" {
                assert!(
                    out.symbols
                        .iter()
                        .any(|s| s.kind == "part" && s.name == "Wheel"),
                    "abstract part Wheel should be indexed"
                );
            }
            if name == "04_functions" {
                assert!(
                    out.symbols.iter().any(|s| s.kind == "allocate"),
                    "allocate statements should be indexed"
                );
            }
            if name == "06_trade_study" {
                assert!(
                    out.symbols
                        .iter()
                        .any(|s| s.kind == "variation" && s.name == "BatteryOption"),
                    "variation BatteryOption should be indexed"
                );
                let ts = out.trade_study.expect("Stage 6 trade_study");
                assert_eq!(ts.points.len(), 3, "{ts:#?}");
                assert_eq!(ts.feasible_count, 2, "{ts:#?}");
                assert_eq!(ts.pareto_count, 2, "{ts:#?}");
            } else {
                assert!(out.trade_study.is_none(), "{name} unexpected trade_study");
            }
            if name == "07_change_impact" {
                let eb1 = out
                    .margins
                    .iter()
                    .find(|m| m.id == "EB-R1")
                    .expect("EB-R1 margin");
                assert_eq!(eb1.status, "thin");
                assert!((eb1.value.unwrap() - 6.95).abs() < 1e-6, "{eb1:?}");
                assert!((eb1.limit.unwrap() - 7.0).abs() < 1e-6, "{eb1:?}");
            }
        }
    }

    fn through_the_cli(text: &str) -> sysml_net::spec::NetSpec {
        use sysml_net::elaborate::{elaborate_units, ElaborateOptions};
        let (_, net) = sysml_micro::split_net(text);
        let sysml = sysml_net::net::text::parse(&net.unwrap())
            .unwrap()
            .to_sysml()
            .unwrap();
        let units = [
            ("SysmlStdNet.sysml".into(), sysml_net::STD_NET_SYSML.into()),
            ("net.sysml".into(), sysml),
        ];
        elaborate_units(&units, &ElaborateOptions::default()).unwrap()
    }

    /// The page runs what `rsysdsl net-sim` runs. Only the end and the trace are its own.
    #[test]
    fn the_page_and_the_command_line_run_the_same_network() {
        let src = include_str!("../../sdv/sdv.msysml");
        let mut expected = through_the_cli(src);
        let (_, net) = sysml_micro::split_net(src);
        let net = sysml_net::net::text::parse(&net.unwrap()).unwrap();
        let page = net_bridge::shown(&net).to_spec().unwrap();
        assert_ne!(expected.sim, page.sim);
        expected.sim.duration_s = page.sim.duration_s;
        expected.sim.trace_level = page.sim.trace_level;
        assert_eq!(expected, page);
    }

    const DROPS: &str = "pkg P {}
net T {
  gptp grandmaster host
  sensor cam [eth: 1 Gbps vlan 100]
  ecu host [eth: 1 Gbps vlan 100]
  switch sw [a b: 1 Gbps vlan 100] { rule noCam [a] -> drop }
  link l1 cam.eth <-> sw.a
  link l2 sw.b <-> host.eth
  stream video cam.eth -> host.eth vlan 100 { bytes 40000; period 33 ms; deadline 10 ms }
  req R_VID: stream_deadline video max_loss 0.0
}";

    fn status(src: &str, buckets: usize) -> String {
        let (out, ns) = compile_with_net(src);
        assert!(out.ok, "{:#?}", out.diagnostics);
        let mut ns = ns.unwrap();
        let mut last = serde_json::Value::Null;
        for _ in 0..buckets / 20 {
            last = ns.step(20).unwrap();
        }
        last["verdicts"][0]["status"].as_str().unwrap().to_string()
    }

    #[test]
    fn a_rule_that_drops_the_frames_fails_the_requirement_on_the_page() {
        assert_eq!(status(DROPS, 60), "fail");
        assert_eq!(
            status(&DROPS.replace("-> drop", "-> requeue 3"), 60),
            "pass"
        );
    }

    #[test]
    fn errors_and_warnings_of_the_network_are_shown_with_their_line() {
        let typo = compile_playground(&DROPS.replace("rule noCam", "kind transparnt; rule noCam"));
        assert_eq!((typo.ok, typo.diagnostics.len()), (false, 1));
        assert_eq!(typo.diagnostics[0].line, Some(6));
        assert!(typo.diagnostics[0].problem.contains("transparnt"));
        // A stream that no link carries is a warning or an error, never a crash.
        let island =
            "  ecu island [eth: 1 Gbps]\n  stream lost island.eth -> host.eth\n  req R_VID";
        let out = compile_playground(&DROPS.replacen("  req R_VID", island, 1));
        assert!(
            out.warning_count + out.error_count > 0,
            "{:#?}",
            out.diagnostics
        );
    }

    /// What the page says about its calculations: the message and its line.
    fn not_calculated(src: &str) -> Vec<(String, Option<usize>)> {
        let out = compile_playground(src);
        assert!(out.ok, "{:#?}", out.diagnostics);
        assert_eq!(out.warning_count, out.diagnostics.len());
        let of_these = |d: &MicroDiagnostic| ["margins", "trade_study"].contains(&d.code.as_str());
        let found = out.diagnostics.into_iter().filter(of_these);
        found.map(|d| (d.problem, d.line)).collect()
    }

    #[test]
    fn variants_that_are_too_many_to_compare_are_a_warning_and_not_an_empty_place() {
        let of = |variations: usize| {
            let each =
                |make: &dyn Fn(usize) -> String| (0..variations).map(make).collect::<String>();
            format!(
                "pkg P {{\n  part B {{ attr mass = 1.0 [kg] @role(mass) }}\n  part B1 :> B {{}}\n  part B2 :> B {{}}\n{}  part All {{\n{}  }}\n}}",
                each(&|i| format!("  variation V{i} : B {{ a: B1, b: B2 }}\n")),
                each(&|i| format!("    part p{i} : V{i}\n")),
            )
        };
        assert_eq!(not_calculated(&of(3)), []);
        let found = not_calculated(&of(15));
        let lines: Vec<_> = found.iter().map(|(_, line)| *line).collect();
        assert_eq!(lines, [None, Some(5)], "{found:#?}");
        assert!(found.iter().all(|(m, _)| m.contains("32768 points")));
    }

    #[test]
    fn a_requirement_that_cannot_be_decided_says_why_at_its_line() {
        let src = "pkg P {\n  part A { attr mass = TBD(\"not weighed\") [kg] }\n  req R \"R-1\" { attr m = 0.0 [kg]; attr most = 2.0 [kg]; require m <= most }\n  part All {\n    part a : A\n    satisfy R id: \"R-1\" by a (bind m = a.mass)\n  }\n}";
        let found = not_calculated(src);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(
            found[0].0.contains("R-1 on `All` cannot be decided"),
            "{found:#?}"
        );
        assert_eq!(found[0].1, Some(3));
        assert_eq!(
            not_calculated(&src.replace("TBD(\"not weighed\")", "1.0")),
            []
        );
    }

    fn build_sensor_pcapng(if_name: &str, vlan: u16, marker: &[u8; 4], ts_ns: &[u64]) -> Vec<u8> {
        let mut out = Vec::new();
        sysml_net::pcapng::write_section(&mut out, Some("sensor replay")).unwrap();
        sysml_net::pcapng::write_interface(
            &mut out,
            (sysml_net::pcapng::LINKTYPE_ETHERNET, 0),
            if_name,
            &[],
        )
        .unwrap();
        let mut frame = vec![0u8; 64];
        frame[0..6].copy_from_slice(&[0xff; 6]);
        frame[6..12].copy_from_slice(&[0x02, 0xca, 0xfe, 0x00, 0x00, 0x01]);
        frame[12..14].copy_from_slice(&0x8100u16.to_be_bytes());
        frame[14..16].copy_from_slice(&((5u16 << 13) | (vlan & 0x0fff)).to_be_bytes());
        frame[16..18].copy_from_slice(&0x0800u16.to_be_bytes());
        frame[18..22].copy_from_slice(marker);
        for &t in ts_ns {
            let pkt = sysml_net::pcapng::CapturedPacket {
                interface: 0,
                raw_time: t,
                original_len: frame.len() as u32,
                bytes: &frame,
            };
            sysml_net::pcapng::write_packet(&mut out, &pkt, &[]).unwrap();
        }
        out
    }

    #[test]
    fn sdv_pcapng_feed_replays_to_sensor_links_and_captures_switch_ports() {
        let src = include_str!("../../sdv/sdv.msysml");
        let (out, Some(mut ns)) = compile_with_net(src) else {
            panic!("SDV should return a NetSession");
        };
        assert!(out.ok, "{:#?}", out.diagnostics);

        let cap = ns
            .capture_start(r#"["*.swCore.*"]"#)
            .expect("capture_start");
        let ports = cap["ports"].as_array().expect("matched ports");
        assert!(!ports.is_empty(), "expected swCore capture ports: {cap}");

        let cfg = serde_json::json!({
            "ports": [
                { "if_name": "frontCamL", "node": "frontCamL", "port": "eth", "mode": "replace" }
            ],
            "feed_scale": 1.0
        })
        .to_string();
        ns.feed_configure(&cfg).expect("feed_configure");

        let marker = *b"CAM1";
        let pcap_in = build_sensor_pcapng("frontCamL", 100, &marker, &[5_000_000, 15_000_000]);
        for chunk in pcap_in.chunks(29) {
            ns.feed_push(chunk).expect("feed_push");
        }
        ns.feed_eof().expect("feed_eof");

        let mut captured = Vec::new();
        let mut injected_total = 0u64;
        for _ in 0..4 {
            let step = ns.step(2).expect("step");
            injected_total += step["feed_injected"].as_u64().unwrap_or(0);
            captured.extend_from_slice(&ns.capture_drain());
        }
        captured.extend_from_slice(&ns.capture_finish().expect("capture_finish"));

        assert_eq!(injected_total, 2, "expected 2 replayed sensor frames");
        assert!(
            captured.len() >= 12 && captured[..4] == [0x0a, 0x0d, 0x0d, 0x0a],
            "captured stream must start with PCAPNG SHB"
        );
        let mut big_endian = None;
        let mut pos = 0usize;
        let mut saw_marker = 0usize;
        while let Some((block, len)) =
            sysml_net::pcapng::next_block(&captured[pos..], &mut big_endian).expect("valid pcapng")
        {
            pos += len;
            if block.kind == sysml_net::pcapng::PACKET {
                let p = sysml_net::pcapng::CapturedPacket::read(&block).expect("valid epb");
                if p.bytes.windows(4).any(|w| w == marker) {
                    saw_marker += 1;
                }
            }
        }
        assert!(
            saw_marker >= 2,
            "expected replayed CAM1 frames to traverse swCore ports, saw {saw_marker}"
        );
    }

    #[test]
    fn reconfiguring_feed_restores_previous_sensor_port_synthetic_tx() {
        let src = r#"pkg P {}
net T {
  gptp grandmaster host
  sensor camA [eth: 1 Gbps vlan 100]
  sensor camB [eth: 1 Gbps vlan 100]
  switch sw [a b c: 1 Gbps vlan 100]
  ecu host [eth: 1 Gbps vlan 100]
  link l1 camA.eth <-> sw.a
  link l2 camB.eth <-> sw.b
  link l3 sw.c <-> host.eth
  stream sA camA.eth -> host.eth vlan 100 { bytes 1000; period 20 ms; deadline 10 ms }
  stream sB camB.eth -> host.eth vlan 100 { bytes 1000; period 20 ms; deadline 10 ms }
}
"#;
        let (out, Some(mut ns)) = compile_with_net(src) else {
            panic!("should compile");
        };
        assert!(out.ok, "{:#?}", out.diagnostics);

        // 1. Replace camA with an empty EOF feed: camA synthetic TX is muted.
        let cfg_a = serde_json::json!({
            "ports": [{ "if_name": "camA", "node": "camA", "port": "eth", "mode": "replace" }],
            "feed_scale": 1.0
        })
        .to_string();
        ns.feed_configure(&cfg_a).expect("feed_configure camA");
        ns.feed_eof().expect("feed_eof");
        let cap1 = ns.capture_start(r#"["*.camA.eth"]"#).expect("cap");
        assert!(
            !cap1["ports"].as_array().unwrap().is_empty(),
            "cap1 ports: {cap1}"
        );
        let mut cap_muted = ns.capture_drain();
        ns.step(2).expect("step while camA muted");
        cap_muted.extend_from_slice(&ns.capture_finish().expect("finish muted"));
        let count_packets = |bytes: &[u8]| -> usize {
            let (mut off, mut le, mut n) = (0usize, None, 0usize);
            while let Ok(Some((blk, len))) = sysml_net::pcapng::next_block(&bytes[off..], &mut le) {
                off += len;
                if blk.kind == sysml_net::pcapng::PACKET {
                    n += 1;
                }
            }
            n
        };
        let muted_pkts = count_packets(&cap_muted);

        // 2. Reconfigure feed onto camB: camA's Replace mode must be cleared so sA resumes.
        let cfg_b = serde_json::json!({
            "ports": [{ "if_name": "camB", "node": "camB", "port": "eth", "mode": "replace" }],
            "feed_scale": 1.0
        })
        .to_string();
        ns.feed_configure(&cfg_b).expect("feed_configure camB");
        ns.feed_eof().expect("feed_eof b");
        ns.capture_start(r#"["*.camA.eth"]"#).expect("cap2");
        let mut cap_restored = ns.capture_drain();
        ns.step(2).expect("step after camA restored");
        cap_restored.extend_from_slice(&ns.capture_finish().expect("finish restored"));
        let restored_pkts = count_packets(&cap_restored);
        assert!(
            restored_pkts > muted_pkts + 3,
            "expected camA synthetic stream to resume after re-feeding camB (muted={muted_pkts}, restored={restored_pkts})"
        );
    }
}
