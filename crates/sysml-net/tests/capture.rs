use std::io::{self, Write};
use sysml_net::capture::{CaptureRecord, CaptureSink, Direction, PcapNgWriter};
use sysml_net::packet::{PacketBytes, PacketProvenance};
use sysml_sim::des::SimTimeNs;

#[test]
fn capture_reuses_interfaces_and_preserves_truncation_and_time() {
    let mut writer = PcapNgWriter::new(Vec::new()).unwrap();
    let packet = PacketBytes::new(vec![0xab; 17], 60, PacketProvenance::Supplied).unwrap();
    for direction in [Direction::Ingress, Direction::Egress] {
        writer
            .record(&CaptureRecord {
                time: SimTimeNs((1 << 32) + 123),
                port: "sw.p1".into(),
                direction,
                packet: packet.clone(),
            })
            .unwrap();
    }
    let bytes = writer.finish().unwrap();
    let word = |at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    let mut at = 0;
    let mut kinds = Vec::new();
    while at < bytes.len() {
        let kind = word(at);
        let len = word(at + 4) as usize;
        assert!(len >= 12 && len.is_multiple_of(4));
        assert_eq!(word(at + len - 4) as usize, len);
        if kind == 6 {
            assert_eq!(word(at + 8), 0);
            assert_eq!(word(at + 12), 1);
            assert_eq!(word(at + 16), 123);
            assert_eq!(word(at + 20), 17);
            assert_eq!(word(at + 24), 60);
            assert_eq!(&bytes[at + 28..at + 45], &[0xab; 17]);
        }
        kinds.push(kind);
        at += len;
    }
    assert_eq!(kinds, [0x0a0d0d0a, 1, 6, 6]);
}

struct Broken;
impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("broken sink"))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
#[test]
fn output_errors_are_reported() {
    assert!(PcapNgWriter::new(Broken).is_err());
}

#[test]
fn capture_exports_each_timebase_and_preserves_other_clock_readings() {
    use sysml_net::capture::{CaptureTimebase, CaptureTimes};

    let record = CaptureRecord {
        time: SimTimeNs(5123),
        port: "cam.eth".into(),
        direction: Direction::Ingress,
        packet: PacketBytes::new(vec![0xab; 60], 60, PacketProvenance::Supplied).unwrap(),
    };
    let times = CaptureTimes {
        port_tai: Some((3, 1_767_225_637_000_005_000)),
        host_utc_ns: Some(1_800_000_000_000_006_000),
    };
    for (mode, expected) in [
        (CaptureTimebase::Elapsed, record.time.0),
        (CaptureTimebase::Port, times.port_tai.unwrap().1),
        (CaptureTimebase::Host, times.host_utc_ns.unwrap()),
    ] {
        let mut writer = PcapNgWriter::with_timebase(Vec::new(), mode).unwrap();
        writer.record_with_times(&record, times).unwrap();
        let bytes = writer.finish().unwrap();
        let word = |at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let idb = word(4) as usize;
        let epb = idb + word(idb + 4) as usize;
        assert_eq!(word(epb), 6);
        let timestamp = (u64::from(word(epb + 12)) << 32) | u64::from(word(epb + 16));
        assert_eq!(timestamp, expected);
        assert!(bytes
            .windows(b"port_domain=3".len())
            .any(|w| w == b"port_domain=3"));
        assert!(bytes.windows(19).any(|w| w == b"sim_elapsed_ns=5123"));
    }
}

/// The elapsed time stands beside any other clock, and alone the packet time says it.
#[test]
fn the_comment_of_a_packet_has_the_clocks_that_were_read() {
    use sysml_net::capture::CaptureTimes;
    let record = CaptureRecord {
        time: SimTimeNs(7),
        port: "cam.eth".into(),
        direction: Direction::Ingress,
        packet: PacketBytes::new(vec![0; 60], 60, PacketProvenance::Synthetic).unwrap(),
    };
    let (port, host) = (Some((3, 11)), Some(13));
    for (port_tai, host_utc_ns, expected) in [
        (None, None, ""),
        (
            port,
            None,
            "; sim_elapsed_ns=7; port_domain=3; port_tai_ns=11",
        ),
        (None, host, "; sim_elapsed_ns=7; host_utc_ns=13"),
    ] {
        let times = CaptureTimes {
            port_tai,
            host_utc_ns,
        };
        let mut writer = PcapNgWriter::new(Vec::new()).unwrap();
        writer.record_with_times(&record, times).unwrap();
        let file = writer.finish().unwrap();
        let text = String::from_utf8_lossy(&file);
        let (_, comment) = text.split_once("rsysdsl: synthetic bytes").unwrap();
        let comment = comment.split('\0').next().unwrap();
        assert_eq!(comment, expected);
    }
}
