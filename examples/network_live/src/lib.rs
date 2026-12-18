//! A Rust network model and the simulator in one WebAssembly module. The page asks for the
//! viewer's skeleton, then for buckets while the run goes on, each read from the model's live
//! instances (`sysml_net::view::LiveView`), and finally for the verdicts.
//!
//! The calls return a status (0: ok, 1: error, 2: the run is complete) and leave their JSON
//! output, or an error message, at `output_ptr()` / `output_len()` until the next call.
use std::cell::RefCell;

use sysml_net::sim::LiveSim;
use sysml_net::view::LiveView;

#[allow(clippy::all, unused_imports)]
pub mod model {
    include!(concat!(env!("OUT_DIR"), "/model.rs"));
}

struct Run {
    live: LiveSim,
    view: LiveView,
}

thread_local! {
    static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
    static OUTPUT: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Build the model and start its run: `{"bundle": <viewer skeleton>, "warnings": [...]}`.
pub fn init(buckets: usize) -> Result<String, String> {
    let net = model::live_model();
    let warnings = net.to_spec()?.warnings;
    let live = LiveSim::new(net)?;
    let view = LiveView::new(&live, buckets.clamp(1, 100_000));
    let out = serde_json::json!({ "bundle": view.bundle(), "warnings": warnings });
    RUN.with(|r| r.replace(Some(Run { live, view })));
    Ok(out.to_string())
}

/// Run the next `n` buckets: their rows as a JSON array, and whether the run is complete.
pub fn step(n: usize) -> Result<(String, bool), String> {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut().ok_or("live_init was not called")?;
        let rows = run.view.advance(&mut run.live, n.max(1))?;
        let json = serde_json::to_string(&rows).map_err(|e| e.to_string())?;
        Ok((json, run.view.done()))
    })
}

/// Finish the run: the summary with the requirements' verdicts.
pub fn finish() -> Result<String, String> {
    RUN.with(|r| {
        let mut r = r.borrow_mut();
        let run = r.as_mut().ok_or("live_init was not called")?;
        let summary = run.live.finish()?;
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
pub extern "C" fn live_init(buckets: u32) -> u32 {
    put(init(buckets as usize), 0)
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
