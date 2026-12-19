//! Capture contracts, independent of a file format or simulator backend.
//!
//! Timestamps use elapsed simulation time, not wall time or a node's local
//! oscillator. A future port hook must record ingress/egress at the start of
//! the Ethernet frame (destination MAC), after the preamble/SFD. Queue enqueue
//! and drop observations are separate events, not successful wire captures.

use crate::packet::PacketBytes;
use sysml_sim::des::SimTimeNs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Ingress,
    Egress,
}

/// One observation at a selected port. The packet includes no preamble or FCS.
#[derive(Debug, Clone)]
pub struct CaptureRecord {
    pub time: SimTimeNs,
    /// Stable model port path; interface IDs in a file are derived from this.
    pub port: String,
    pub direction: Direction,
    pub packet: PacketBytes,
}

/// A consumer may stream captures to disk without accumulating a run in memory.
pub trait CaptureSink {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()>;
    /// Push buffered records to their destination (called once at the end of a capture).
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Streaming Ethernet PCAPNG writer. Timestamps are nanoseconds since simulation
/// start (displayed relative to the Unix epoch by ordinary packet viewers).
/// A section comment records that these are simulated observations.
///
/// Format: <https://www.ietf.org/archive/id/draft-ietf-opsawg-pcapng-06.html>
pub struct PcapNgWriter<W: std::io::Write> {
    output: W,
    interfaces: std::collections::BTreeMap<String, u32>,
}

fn option(body: &mut Vec<u8>, code: u16, value: &[u8]) -> std::io::Result<()> {
    let len = u16::try_from(value.len()).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "PCAPNG option exceeds 65535 bytes",
        )
    })?;
    body.extend(code.to_le_bytes());
    body.extend(len.to_le_bytes());
    body.extend(value);
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
    Ok(())
}

impl<W: std::io::Write> PcapNgWriter<W> {
    pub fn new(output: W) -> std::io::Result<Self> {
        let mut writer = Self {
            output,
            interfaces: Default::default(),
        };
        let mut body = Vec::new();
        body.extend(0x1a2b3c4du32.to_le_bytes());
        body.extend(1u16.to_le_bytes());
        body.extend(0u16.to_le_bytes());
        body.extend(u64::MAX.to_le_bytes());
        option(&mut body, 1, b"rsysdsl simulation; timestamps are elapsed simulation nanoseconds; Ethernet bytes exclude FCS")?;
        option(&mut body, 0, &[])?;
        writer.block(0x0a0d0d0a, &body)?;
        Ok(writer)
    }

    fn block(&mut self, kind: u32, body: &[u8]) -> std::io::Result<()> {
        let len = u32::try_from(body.len())
            .ok()
            .and_then(|n| n.checked_add(12))
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "PCAPNG block too large")
            })?;
        self.output.write_all(&kind.to_le_bytes())?;
        self.output.write_all(&len.to_le_bytes())?;
        self.output.write_all(body)?;
        self.output.write_all(&len.to_le_bytes())
    }

    /// Flush buffered output before reporting successful capture completion.
    pub fn finish(mut self) -> std::io::Result<W> {
        self.output.flush()?;
        Ok(self.output)
    }
}

impl<W: std::io::Write> CaptureSink for PcapNgWriter<W> {
    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }

    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        // Validate interface option length before writing any packet/interface.
        if record.port.len() > u16::MAX as usize {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "port name too long",
            ));
        }
        let interface = if let Some(id) = self.interfaces.get(&record.port) {
            *id
        } else {
            let id = u32::try_from(self.interfaces.len()).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "too many capture interfaces",
                )
            })?;
            let mut body = Vec::new();
            body.extend(1u16.to_le_bytes()); // LINKTYPE_ETHERNET
            body.extend(0u16.to_le_bytes());
            body.extend(0u32.to_le_bytes()); // no snaplen limit
            option(&mut body, 2, record.port.as_bytes())?;
            option(&mut body, 9, &[9])?; // decimal nanoseconds
            option(&mut body, 13, &[0])?; // no FCS
            option(&mut body, 0, &[])?;
            self.block(1, &body)?;
            self.interfaces.insert(record.port.clone(), id);
            id
        };
        let mut body = Vec::new();
        body.extend(interface.to_le_bytes());
        body.extend(((record.time.0 >> 32) as u32).to_le_bytes());
        body.extend((record.time.0 as u32).to_le_bytes());
        body.extend((record.packet.captured_len() as u32).to_le_bytes());
        body.extend(record.packet.original_len().to_le_bytes());
        body.extend(record.packet.bytes());
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
        let flags: u32 = match record.direction {
            Direction::Ingress => 1,
            Direction::Egress => 2,
        };
        option(&mut body, 2, &flags.to_le_bytes())?;
        let provenance = match record.packet.provenance() {
            crate::packet::PacketProvenance::Supplied => b"rsysdsl: supplied bytes".as_slice(),
            crate::packet::PacketProvenance::Synthetic => b"rsysdsl: synthetic bytes".as_slice(),
        };
        option(&mut body, 1, provenance)?;
        option(&mut body, 0, &[])?;
        self.block(6, &body)
    }
}
