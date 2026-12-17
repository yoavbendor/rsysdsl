//! Minimal capture-format demonstration, not a timed switch simulation.
//! cargo run -p sysml-net --example capture_packets -- /tmp/rsysdsl.pcapng
use sysml_net::capture::{CaptureRecord, CaptureSink, Direction, PcapNgWriter};
use sysml_net::packet::{PacketBytes, PacketProvenance};
use sysml_sim::des::SimTimeNs;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .ok_or("provide output PCAPNG path")?;
    let mut writer = PcapNgWriter::new(std::io::BufWriter::new(std::fs::File::create(path)?))?;
    let mut bytes = vec![0u8; 60];
    bytes[..6].fill(0xff);
    bytes[6..12].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    bytes[12..14].copy_from_slice(&[0x88, 0xb5]); // local experimental EtherType
    let packet = PacketBytes::new(bytes, 60, PacketProvenance::Synthetic)?;
    for (port, time, direction) in [
        ("demo.sw1.p1", 1_000_000_001, Direction::Ingress),
        ("demo.sw1.p2", 1_000_002_003, Direction::Egress),
    ] {
        writer.record(&CaptureRecord {
            time: SimTimeNs(time),
            port: port.into(),
            direction,
            packet: packet.clone(),
        })?;
    }
    writer.finish()?;
    Ok(())
}
