//! A Rust network model and the simulator in one WebAssembly module. The page asks for the
//! viewer's skeleton, then for buckets while the run goes on, each read from the model's live
//! instances (`sysml_net::view::LiveView`), and finally for the verdicts.
//!
//! The calls return a status (0: ok, 1: error, 2: the run is complete) and leave their JSON
//! output, or an error message, at `output_ptr()` / `output_len()` until the next call.
use std::cell::{Cell, RefCell};

use sysml_net::sim::LiveSim;
use sysml_net::view::LiveView;

#[allow(clippy::all, unused_imports)]
pub mod model {
    include!(concat!(env!("OUT_DIR"), "/model.rs"));
}

pub mod models;
mod scenario;

struct Run {
    live: LiveSim,
    view: LiveView,
    rolling: bool,
}

thread_local! {
    static SCENARIO: RefCell<Vec<scenario::Edit>> = const { RefCell::new(Vec::new()) };
    static BOARD: Cell<u32> = const { Cell::new(0) };
    static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
    static OUTPUT: RefCell<String> = const { RefCell::new(String::new()) };
}

fn selected_model() -> Result<sysml_net::net::Network, String> {
    let mut net = BOARD
        .with(|board| model::select_model(board.get()))
        .expect("validated board selector");
    SCENARIO.with(|edits| scenario::apply(&mut net, &edits.borrow()))?;
    Ok(net)
}

#[no_mangle]
pub extern "C" fn live_add_scenario_edit(port: u32, peer: u32, rate_bps: f64, delay_ns: f64) {
    SCENARIO.with(|edits| {
        edits.borrow_mut().push(scenario::Edit {
            port,
            peer,
            rate_bps,
            delay_ns,
        })
    });
}

#[no_mangle]
pub extern "C" fn live_export_model() -> u32 {
    let output = (|| {
        let spec = selected_model()?.to_spec()?;
        let imported = sysml_net::net::Network::from_spec(&spec)?;
        sysml_net::net::codegen::rust_source(&imported, "scenario_model", "Board lab scenario")
    })();
    put(output, 0)
}

/// Build the model and start its run: `{"bundle": <viewer skeleton>, "warnings": [...]}`.
pub fn init(buckets: usize) -> Result<String, String> {
    initialize(buckets, false)
}

fn initialize(buckets: usize, rolling: bool) -> Result<String, String> {
    let mut net = selected_model()?;
    if rolling {
        net.sim.duration_s = 60.0;
        net.sim.warmup_s = 0.0;
        net.sim.trace_level = sysml_net::net::TraceLevel::Summary;
    }
    let warnings = net.to_spec()?.warnings;
    let live = LiveSim::new(net)?;
    let buckets = buckets.clamp(1, 100_000);
    let view = if rolling {
        LiveView::rolling(&live, buckets)
    } else {
        LiveView::new(&live, buckets)
    };
    let out = serde_json::json!({
        "bundle": view.bundle(),
        "warnings": warnings,
        "load_sources": live.multicast_sources(),
    });
    RUN.with(|r| {
        r.replace(Some(Run {
            live,
            view,
            rolling,
        }))
    });
    Ok(out.to_string())
}

/// Run the next `n` buckets: their rows as a JSON array, and whether the run is complete.
pub fn step(n: usize) -> Result<(String, bool), String> {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut().ok_or("live_init was not called")?;
        let n = n.clamp(1, 200);
        if run.rolling {
            let needed = run.live.now_s() + n as f64 * run.view.bundle().dt_s;
            if needed + 1.0 >= run.live.sim().duration_s() {
                run.live.edit(|net| {
                    net.sim.duration_s = needed + 60.0;
                    Ok(())
                })?;
            }
        }
        let rows = run.view.advance(&mut run.live, n)?;
        if run.rolling {
            run.live.trim_preview_samples();
        }
        let json = serde_json::to_string(&rows).map_err(|e| e.to_string())?;
        Ok((json, run.view.done()))
    })
}

/// Finish the run: the summary with the requirements' verdicts.
pub fn finish() -> Result<String, String> {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut().ok_or("live_init was not called")?;
        let summary = if run.rolling {
            run.live.stop()?
        } else {
            run.live.finish()?
        };
        serde_json::to_string(&summary).map_err(|e| e.to_string())
    })
}

fn put(result: Result<String, String>, ok: u32) -> u32 {
    let (status, text) = match result {
        Ok(t) => (ok, t),
        Err(e) => (1, e),
    };
    OUTPUT.with(|o| o.replace(text));
    status
}

#[no_mangle]
pub extern "C" fn live_select_model(board: u32) -> u32 {
    if board >= model::MODEL_COUNT {
        return put(Err(format!("unknown compiled board model {board}")), 0);
    }
    BOARD.with(|selected| selected.set(board));
    0
}

#[no_mangle]
pub extern "C" fn live_init(buckets: u32) -> u32 {
    put(init(buckets as usize), 0)
}

#[no_mangle]
pub extern "C" fn live_init_rolling(buckets: u32) -> u32 {
    put(initialize(buckets as usize, true), 0)
}

#[no_mangle]
pub extern "C" fn live_step(n: u32) -> u32 {
    match step(n as usize) {
        Ok((json, done)) => put(Ok(json), if done { 2 } else { 0 }),
        Err(e) => put(Err(e), 0),
    }
}

#[no_mangle]
pub extern "C" fn live_finish() -> u32 {
    put(finish(), 0)
}

#[no_mangle]
pub extern "C" fn output_ptr() -> *const u8 {
    OUTPUT.with(|o| o.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn output_len() -> usize {
    OUTPUT.with(|o| o.borrow().len())
}

mod port_capture;

thread_local! {
    static CAPTURE_LOAD: RefCell<Vec<(f64, Option<usize>, f64)>> = const { RefCell::new(Vec::new()) };
    static CAPTURE_BYTES: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[no_mangle]
pub extern "C" fn live_set_multicast_load(target: u32, multiplier: f64) -> u32 {
    let outcome = RUN.with(|cell| {
        let mut run = cell.borrow_mut();
        let live = &mut run.as_mut().ok_or("live_init was not called")?.live;
        live.set_multicast_source_load(
            (target != u32::MAX).then_some(target as usize),
            multiplier,
        )?;
        Ok(
            serde_json::json!({ "at": live.now_s(), "target": target, "multiplier": multiplier })
                .to_string(),
        )
    });
    put(outcome, 0)
}

#[no_mangle]
pub extern "C" fn live_capture_load(at: f64, target: u32, multiplier: f64) {
    let node = (target != u32::MAX).then_some(target as usize);
    CAPTURE_LOAD.with(|changes| changes.borrow_mut().push((at, node, multiplier)));
}

#[no_mangle]
pub extern "C" fn live_capture(first: u32, second: u32, start: f64, end: f64) -> u32 {
    CAPTURE_BYTES.with(|bytes| bytes.take());
    let schedule = CAPTURE_LOAD.with(RefCell::take);
    match port_capture::run(first, second, start, end, &schedule) {
        Ok(pcapng) => {
            CAPTURE_BYTES.with(|bytes| bytes.replace(pcapng));
            0
        }
        Err(error) => put(Err(error), 0),
    }
}

#[no_mangle]
pub extern "C" fn capture_ptr() -> *const u8 {
    CAPTURE_BYTES.with(|bytes| bytes.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn capture_len() -> usize {
    CAPTURE_BYTES.with(|bytes| bytes.borrow().len())
}

#[no_mangle]
pub extern "C" fn capture_release() {
    CAPTURE_BYTES.with(|bytes| bytes.take());
}
