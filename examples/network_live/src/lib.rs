//! A Rust network model and the simulator in one WebAssembly module. The page asks for the
//! viewer's skeleton, then for buckets while the run goes on, each read from the model's live
//! instances (`sysml_net::view::LiveView`), and finally for the verdicts.
//!
//! The calls return a status (0: ok, 1: error, 2: the run is complete) and leave their JSON
//! output, or an error message, at `output_ptr()` / `output_len()` until the next call.
use std::cell::{Cell, RefCell};

use sysml_net::control::{
    ControlCommand, ControlRequest, ControlSession, CONTROL_PROTOCOL_VERSION,
};
use sysml_net::feed::{FeedConfig, PcapNgFeeder};
use sysml_net::sim::LiveSim;
use sysml_net::view::LiveView;

#[allow(clippy::all, unused_imports)]
pub mod model {
    include!(concat!(env!("OUT_DIR"), "/model.rs"));
}

pub mod models;
mod scenario;

struct Run {
    session: ControlSession,
    view: LiveView,
    buckets: usize,
    rolling: bool,
}

thread_local! {
    static SCENARIO: RefCell<Vec<scenario::Edit>> = const { RefCell::new(Vec::new()) };
    static BOARD: Cell<u32> = const { Cell::new(0) };
    static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
    static OUTPUT: RefCell<String> = const { RefCell::new(String::new()) };
    static INPUT_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static TX_BYTES: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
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
    let mut session = ControlSession::new(live).with_board_loader(
        Box::new(|idx| {
            model::select_model(idx).ok_or_else(|| format!("unknown board model {idx}"))
        }),
        BOARD.with(Cell::get),
        model::MODEL_COUNT,
    );
    let _ = session.set_speed(if rolling { 1.0 } else { 0.0 });
    RUN.with(|r| {
        r.replace(Some(Run {
            session,
            view,
            buckets,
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
            let needed = run.session.live().now_s() + n as f64 * run.view.bundle().dt_s;
            if needed + 1.0 >= run.session.live().sim().duration_s() {
                run.session.live_mut().edit(|net| {
                    net.sim.duration_s = needed + 60.0;
                    Ok(())
                })?;
            }
        }
        let rows = if run.session.feeder().is_some() {
            let mut collected = Vec::with_capacity(n);
            let dt = run.view.bundle().dt_s;
            let dur = run.view.bundle().duration_s;
            for _ in 0..n {
                if run.view.done() {
                    break;
                }
                let boundary = (run.view.filled() + 1) as f64 * dt;
                let end_s = if run.rolling {
                    boundary
                } else {
                    boundary.min(dur)
                };
                let end_ns = (end_s * 1e9).round() as u64;
                let horizon_ns = run
                    .session
                    .feeder()
                    .map_or(u64::MAX, PcapNgFeeder::sim_horizon_ns);
                if end_ns > horizon_ns {
                    break;
                }
                run.session.drain_feed_into(end_ns)?;
                let mut one = run.view.advance(run.session.live_mut(), 1)?;
                collected.append(&mut one);
            }
            collected
        } else {
            run.view.advance(run.session.live_mut(), n)?
        };
        if run.rolling {
            run.session.live_mut().trim_preview_samples();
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
            run.session.live_mut().stop()?
        } else {
            run.session.live_mut().finish()?
        };
        serde_json::to_string(&summary).map_err(|e| e.to_string())
    })
}

/// Configure a streaming PCAPNG feeder on the active live run from JSON [`FeedConfig`].
pub fn feed_configure(config_json: &str) -> Result<String, String> {
    let cfg: FeedConfig =
        serde_json::from_str(config_json).map_err(|e| format!("invalid FeedConfig JSON: {e}"))?;
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut().ok_or("live_init was not called")?;
        let resp = run.session.handle(ControlRequest {
            v: CONTROL_PROTOCOL_VERSION,
            id: "wasm_feed_cfg".into(),
            actor: Some("wasm".into()),
            cmd: ControlCommand::FeedConfigure { config: cfg },
        });
        if !resp.ok {
            return Err(resp
                .error
                .map(|e| e.message)
                .unwrap_or_else(|| "failed to configure feeder".into()));
        }
        serde_json::to_string(&resp.result).map_err(|e| e.to_string())
    })
}

/// Push a binary PCAPNG chunk into the active feeder and return JSON status/headroom.
pub fn feed_push(chunk: &[u8]) -> Result<String, String> {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut().ok_or("live_init was not called")?;
        let parsed = run.session.push_feed_bytes(chunk)?;
        let feeder = run
            .session
            .feeder()
            .ok_or("no PCAPNG feeder is configured")?;
        let stats = feeder.stats();
        Ok(serde_json::json!({
            "parsed": parsed,
            "horizon_ns": feeder.sim_horizon_ns(),
            "free_bytes": feeder.free_bytes(),
            "free_frames": feeder.free_frames(),
            "queued_frames": stats.queued_frames,
            "dropped_backpressure": stats.packets_dropped_backpressure,
        })
        .to_string())
    })
}

/// Mark EOF on the active PCAPNG feeder so the simulation horizon unlocks.
pub fn feed_mark_eof() -> Result<String, String> {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut().ok_or("live_init was not called")?;
        run.session.mark_feed_eof();
        Ok(r#"{"eof":true}"#.into())
    })
}

/// Poll outbound gPTP EPBs and `SyncCredit` custom blocks from the active feeder.
pub fn feed_poll_tx(speed: f64, force_credit: bool) -> Vec<u8> {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let Some(run) = r.as_mut() else {
            return Vec::new();
        };
        run.session.poll_feed_tx_with_speed(speed, force_credit)
    })
}

/// Execute a JSON [`ControlRequest`] against the active [`ControlSession`].
pub fn control_json(request_json: &str) -> Result<String, String> {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut().ok_or("live_init was not called")?;
        let prev_now = run.session.live().now_s();
        let resp = run.session.handle_json(request_json);
        // If a structural patch, Reset, or SelectBoard replaced LiveSim at t=0, rebuild LiveView.
        if prev_now > 0.0 && run.session.live().now_s() == 0.0 {
            run.view = if run.rolling {
                LiveView::rolling(run.session.live(), run.buckets)
            } else {
                LiveView::new(run.session.live(), run.buckets)
            };
        }
        Ok(resp)
    })
}

/// Enable a bounded [`sysml_net::capture::RingCaptureSink`] on the active live run.
pub fn capture_ring_enable(max_bytes: usize, max_records: usize) -> Result<String, String> {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut().ok_or("live_init was not called")?;
        let resp = run.session.handle(ControlRequest {
            v: CONTROL_PROTOCOL_VERSION,
            id: "wasm_ring_cap".into(),
            actor: Some("wasm".into()),
            cmd: ControlCommand::CaptureStart {
                ports: Vec::new(),
                max_bytes: Some(max_bytes),
                max_records: Some(max_records),
            },
        });
        if !resp.ok {
            return Err(resp
                .error
                .map(|e| e.message)
                .unwrap_or_else(|| "failed to enable ring capture".into()));
        }
        serde_json::to_string(&resp.result).map_err(|e| e.to_string())
    })
}

/// Snapshot the active ring capture buffer into PCAPNG bytes.
pub fn capture_ring_drain() -> Result<Vec<u8>, String> {
    RUN.with(|r| {
        let r = r.borrow();
        let run = r.as_ref().ok_or("live_init was not called")?;
        run.session.snapshot_capture_bytes(None, None, None)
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

/// Reserve `len` bytes in the reusable input staging buffer and return its pointer for JS writes.
#[no_mangle]
pub extern "C" fn live_input_ptr(len: usize) -> *mut u8 {
    INPUT_BUF.with(|buf| {
        let mut b = buf.borrow_mut();
        b.resize(len, 0);
        b.as_mut_ptr()
    })
}

#[no_mangle]
pub extern "C" fn live_feed_configure(len: usize) -> u32 {
    let res = INPUT_BUF.with(|buf| {
        let b = buf.borrow();
        let slice = b
            .get(..len)
            .ok_or_else(|| "input length out of bounds".to_string())?;
        let text = std::str::from_utf8(slice).map_err(|e| format!("invalid UTF-8: {e}"))?;
        feed_configure(text)
    });
    put(res, 0)
}

#[no_mangle]
pub extern "C" fn live_feed_push(len: usize) -> u32 {
    let res = INPUT_BUF.with(|buf| {
        let b = buf.borrow();
        let slice = b
            .get(..len)
            .ok_or_else(|| "input length out of bounds".to_string())?;
        feed_push(slice)
    });
    put(res, 0)
}

#[no_mangle]
pub extern "C" fn live_feed_mark_eof() -> u32 {
    put(feed_mark_eof(), 0)
}

#[no_mangle]
pub extern "C" fn live_feed_poll_tx(speed: f64, force_credit: u32) -> usize {
    let bytes = feed_poll_tx(speed, force_credit != 0);
    let len = bytes.len();
    TX_BYTES.with(|tx| tx.replace(bytes));
    len
}

#[no_mangle]
pub extern "C" fn tx_ptr() -> *const u8 {
    TX_BYTES.with(|tx| tx.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn tx_len() -> usize {
    TX_BYTES.with(|tx| tx.borrow().len())
}

#[no_mangle]
pub extern "C" fn tx_release() {
    TX_BYTES.with(|tx| tx.take());
}

#[no_mangle]
pub extern "C" fn live_control(len: usize) -> u32 {
    let res = INPUT_BUF.with(|buf| {
        let b = buf.borrow();
        let slice = b
            .get(..len)
            .ok_or_else(|| "input length out of bounds".to_string())?;
        let text = std::str::from_utf8(slice).map_err(|e| format!("invalid UTF-8: {e}"))?;
        control_json(text)
    });
    put(res, 0)
}

#[no_mangle]
pub extern "C" fn live_capture_ring_enable(max_bytes: usize, max_records: usize) -> u32 {
    put(capture_ring_enable(max_bytes, max_records), 0)
}

#[no_mangle]
pub extern "C" fn live_capture_ring_drain() -> u32 {
    CAPTURE_BYTES.with(|bytes| bytes.take());
    match capture_ring_drain() {
        Ok(pcapng) => {
            CAPTURE_BYTES.with(|bytes| bytes.replace(pcapng));
            0
        }
        Err(error) => put(Err(error), 0),
    }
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
        let live = run
            .as_mut()
            .ok_or("live_init was not called")?
            .session
            .live_mut();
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
