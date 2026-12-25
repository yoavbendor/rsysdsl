//! Run the same typed model used by the live WebAssembly example.
#[path = "../../../examples/network_live/models/tcam_two_switch.rs"]
mod model;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    use sysml_net::capture::PcapNgWriter;
    use sysml_net::sim::LiveSim;

    let mut sim = LiveSim::new(model::tcam_two_switch())?;
    if let Some(path) = std::env::args_os().nth(1) {
        let capture = PcapNgWriter::new(std::io::BufWriter::new(std::fs::File::create(path)?))?;
        sim.capture_ports(&["demo.sw*.p*".into()], Box::new(capture));
    }
    let report = sim.finish()?;
    let captured = sim.finish_capture()?;
    for verdict in &report.requirements {
        println!("{} — {}", verdict.id, verdict.measured);
    }
    if captured > 0 {
        println!("Captured {captured} packets at the switch ports.");
    }
    if report
        .requirements
        .iter()
        .any(|verdict| !verdict.status.is_pass())
    {
        return Err("delivery requirement failed".into());
    }
    Ok(())
}
