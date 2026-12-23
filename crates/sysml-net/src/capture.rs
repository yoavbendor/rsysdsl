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

/// Retention and eviction counters for a [`RingCaptureSink`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RingCaptureStats {
    pub retained_records: usize,
    pub retained_bytes: usize,
    pub evicted_records: u64,
    pub total_records: u64,
}

struct RingCaptureInner {
    records: std::collections::VecDeque<CaptureRecord>,
    max_bytes: usize,
    max_records: usize,
    retained_bytes: usize,
    evicted_records: u64,
    total_records: u64,
}

/// Shared handle to read or snapshot records held by a [`RingCaptureSink`].
#[derive(Clone)]
pub struct RingCaptureHandle {
    inner: std::sync::Arc<std::sync::Mutex<RingCaptureInner>>,
}

impl RingCaptureHandle {
    pub fn stats(&self) -> RingCaptureStats {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        RingCaptureStats {
            retained_records: g.records.len(),
            retained_bytes: g.retained_bytes,
            evicted_records: g.evicted_records,
            total_records: g.total_records,
        }
    }

    pub fn clear(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.records.clear();
        g.retained_bytes = 0;
    }

    /// Encode retained records matching optional `ports` and `[start_ns, end_ns)` bounds as PCAPNG.
    pub fn snapshot_pcapng(
        &self,
        ports: Option<&[String]>,
        start_ns: Option<u64>,
        end_ns: Option<u64>,
    ) -> Result<Vec<u8>, String> {
        let records: Vec<CaptureRecord> = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.records
                .iter()
                .filter(|r| {
                    ports.is_none_or(|ps| ps.is_empty() || ps.iter().any(|p| p == &r.port))
                        && start_ns.is_none_or(|s| r.time.0 >= s)
                        && end_ns.is_none_or(|e| r.time.0 < e)
                })
                .cloned()
                .collect()
        };
        let mut sorted = records;
        sorted.sort_by_key(|r| r.time.0);
        let mut writer = PcapNgWriter::new(Vec::new()).map_err(|e| e.to_string())?;
        for rec in &sorted {
            writer.record(rec).map_err(|e| e.to_string())?;
        }
        writer.finish().map_err(|e| e.to_string())
    }
}

/// Bounded in-memory [`CaptureSink`] that evicts oldest records when byte or count caps fill.
pub struct RingCaptureSink {
    handle: RingCaptureHandle,
}

impl RingCaptureSink {
    pub fn new(max_bytes: usize, max_records: usize) -> (Self, RingCaptureHandle) {
        let handle = RingCaptureHandle {
            inner: std::sync::Arc::new(std::sync::Mutex::new(RingCaptureInner {
                records: std::collections::VecDeque::new(),
                max_bytes,
                max_records,
                retained_bytes: 0,
                evicted_records: 0,
                total_records: 0,
            })),
        };
        (
            Self {
                handle: handle.clone(),
            },
            handle,
        )
    }

    pub fn handle(&self) -> RingCaptureHandle {
        self.handle.clone()
    }
}

impl CaptureSink for RingCaptureSink {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        let mut g = self.handle.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.total_records += 1;
        let rec_bytes = record.packet.bytes().len();
        if g.max_records == 0 || rec_bytes > g.max_bytes {
            g.evicted_records += 1;
            return Ok(());
        }
        while !g.records.is_empty()
            && (g.records.len() >= g.max_records || g.retained_bytes + rec_bytes > g.max_bytes)
        {
            if let Some(old) = g.records.pop_front() {
                g.retained_bytes = g.retained_bytes.saturating_sub(old.packet.bytes().len());
                g.evicted_records += 1;
            }
        }
        g.retained_bytes += rec_bytes;
        g.records.push_back(record.clone());
        Ok(())
    }
}
