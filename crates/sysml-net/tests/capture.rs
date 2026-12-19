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
