//! Browser entry point for the generic network showcase. JavaScript copies the
//! output from linear memory before the next call replaces it.
use std::cell::RefCell;
use sysml_net::builder::{self, BuilderParams, Topology};
use sysml_net::elaborate::{elaborate_units, ElaborateOptions};

thread_local! {
    static OUTPUT: RefCell<String> = const { RefCell::new(String::new()) };
}

fn run(switches: u32, topology: u32, sensors: u32, ecus: u32) -> Result<String, String> {
    let topology = match topology {
        0 => Topology::Line,
        1 => Topology::Star,
        2 => Topology::Ring,
        3 => Topology::Tree,
        _ => return Err("unknown topology".into()),
    };
    let source = builder::build(&BuilderParams {
        switches,
        topology,
        sensors,
        ecus,
        duration_s: 1.0,
        warmup_s: 0.5,
        ..BuilderParams::default()
    })?;
    let units = [
        ("library.sysml".into(), sysml_net::STD_NET_SYSML.into()),
        ("model.sysml".into(), source),
    ];
    let spec = elaborate_units(&units, &ElaborateOptions::default())?;
    let (summary, observer) = sysml_net::sim::simulate(spec.clone())?;
    let bundle = sysml_net::view::from_run(&spec, &summary, &observer, 200)
        .map_err(|error| error.to_string())?;
    Ok(sysml_net::view::html(&bundle))
}

#[no_mangle]
pub extern "C" fn simulate_network(switches: u32, topology: u32, sensors: u32, ecus: u32) -> u32 {
    let (status, output) = match run(switches, topology, sensors, ecus) {
        Ok(html) => (0, html),
        Err(error) => (1, error),
    };
    OUTPUT.with(|buffer| buffer.replace(output));
    status
}

#[no_mangle]
pub extern "C" fn output_ptr() -> *const u8 {
    OUTPUT.with(|buffer| buffer.borrow().as_ptr())
}

#[no_mangle]
pub extern "C" fn output_len() -> usize {
    OUTPUT.with(|buffer| buffer.borrow().len())
}
