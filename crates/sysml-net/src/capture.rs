//! Capture contracts, independent of a file format or simulator backend.
//!
//! Capture records are ordered in elapsed simulation time. A PCAPNG export can
//! also use the modeled port clock or native host UTC. Wire timestamps mark the start of
//! the Ethernet frame (destination MAC), after the preamble/SFD. Queue enqueue
//! and drop observations are separate events, not successful wire captures.

use crate::packet::PacketBytes;
use crate::pcapng;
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

/// Optional observations from the modeled port clock and native host.
#[derive(Clone, Copy, Debug, Default)]
pub struct CaptureTimes {
    /// Domain number and TAI nanoseconds read on the modeled clock serving this port.
    pub port_tai: Option<(u8, u64)>,
    /// POSIX UTC nanoseconds when the host handled the capture event; only read for a sink that
    /// asks for it ([`CaptureSink::wants_host_time`]).
    pub host_utc_ns: Option<u64>,
}

/// What the packet times of a PCAPNG file are.
#[derive(Clone, Copy, Default)]
pub enum CaptureTimebase {
    /// Simulation time since the start.
    #[default]
    Elapsed,
    /// TAI on the modeled clock of the packet's port.
    Port,
    /// UTC on the computer that runs the simulation.
    Host,
}

/// A consumer may stream captures to disk without accumulating a run in memory.
pub trait CaptureSink {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()>;
    /// Whether [`CaptureTimes::host_utc_ns`] is to be read. It differs in every run, so a file
    /// that has it is never the same twice.
    fn wants_host_time(&self) -> bool {
        false
    }
    /// [`Self::record`], with what other clocks showed at that moment.
    fn record_with_times(
        &mut self,
        record: &CaptureRecord,
        _times: CaptureTimes,
    ) -> std::io::Result<()> {
        self.record(record)
    }
    /// Push buffered records to their destination (called once at the end of a capture).
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Streaming Ethernet PCAPNG writer. Timestamps are nanoseconds since simulation
/// start (displayed relative to the Unix epoch by ordinary packet viewers).
/// A section comment records that these are simulated observations.
pub struct PcapNgWriter<W: std::io::Write> {
    output: W,
    interfaces: std::collections::BTreeMap<String, u32>,
    timebase: CaptureTimebase,
}

impl<W: std::io::Write> PcapNgWriter<W> {
    pub fn new(output: W) -> std::io::Result<Self> {
        Self::with_timebase(output, CaptureTimebase::Elapsed)
    }

    pub fn with_timebase(output: W, timebase: CaptureTimebase) -> std::io::Result<Self> {
        let mut writer = Self {
            output,
            interfaces: Default::default(),
            timebase,
        };
        let label = match timebase {
            CaptureTimebase::Elapsed => "elapsed simulation nanoseconds",
            CaptureTimebase::Port => "modeled port clocks (numeric TAI nanoseconds)",
            CaptureTimebase::Host => "native host UTC at packet observation",
        };
        let comment =
            format!("rsysdsl simulation; timestamps are {label}; Ethernet bytes exclude FCS");
        pcapng::write_section(&mut writer.output, Some(&comment))?;
        Ok(writer)
    }

    /// Flush buffered output before reporting successful capture completion.
    pub fn finish(mut self) -> std::io::Result<W> {
        self.output.flush()?;
        Ok(self.output)
    }
}

/// Where the bytes are from, and what the clocks beside the packet time showed.
fn packet_comment(record: &CaptureRecord, times: CaptureTimes) -> String {
    use std::fmt::Write as _;
    let mut comment = match record.packet.provenance() {
        crate::packet::PacketProvenance::Supplied => "rsysdsl: supplied bytes",
        crate::packet::PacketProvenance::Synthetic => "rsysdsl: synthetic bytes",
    }
    .to_string();
    if times.port_tai.is_some() || times.host_utc_ns.is_some() {
        let _ = write!(comment, "; sim_elapsed_ns={}", record.time.0);
    }
    if let Some((domain, ns)) = times.port_tai {
        let _ = write!(comment, "; port_domain={domain}; port_tai_ns={ns}");
    }
    if let Some(ns) = times.host_utc_ns {
        let _ = write!(comment, "; host_utc_ns={ns}");
    }
    comment
}

impl<W: std::io::Write> CaptureSink for PcapNgWriter<W> {
    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }

    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.record_with_times(record, CaptureTimes::default())
    }

    fn wants_host_time(&self) -> bool {
        matches!(self.timebase, CaptureTimebase::Host)
    }

    fn record_with_times(
        &mut self,
        record: &CaptureRecord,
        times: CaptureTimes,
    ) -> std::io::Result<()> {
        let stamp = match self.timebase {
            CaptureTimebase::Elapsed => Some(record.time.0),
            CaptureTimebase::Port => times.port_tai.map(|(_, ns)| ns),
            CaptureTimebase::Host => times.host_utc_ns,
        }
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("requested capture clock unavailable on {}", record.port),
            )
        })?;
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
            let no_fcs = (13, &[0][..]);
            let no_limit = (pcapng::LINKTYPE_ETHERNET, 0);
            pcapng::write_interface(&mut self.output, no_limit, &record.port, &[no_fcs])?;
            self.interfaces.insert(record.port.clone(), id);
            id
        };
        let flags: u32 = match record.direction {
            Direction::Ingress => 1,
            Direction::Egress => 2,
        };
        let comment = packet_comment(record, times);
        let packet = pcapng::CapturedPacket {
            interface,
            raw_time: stamp,
            original_len: record.packet.original_len(),
            bytes: record.packet.bytes(),
        };
        let options = [(2, &flags.to_le_bytes()[..]), (1, comment.as_bytes())];
        pcapng::write_packet(&mut self.output, &packet, &options)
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
    records: std::collections::VecDeque<(CaptureRecord, CaptureTimes)>,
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
        let records: Vec<(CaptureRecord, CaptureTimes)> = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.records
                .iter()
                .filter(|(r, _)| {
                    ports.is_none_or(|ps| ps.is_empty() || ps.iter().any(|p| p == &r.port))
                        && start_ns.is_none_or(|s| r.time.0 >= s)
                        && end_ns.is_none_or(|e| r.time.0 < e)
                })
                .cloned()
                .collect()
        };
        let mut sorted = records;
        sorted.sort_by_key(|(r, _)| r.time.0);
        let mut writer = PcapNgWriter::new(Vec::new()).map_err(|e| e.to_string())?;
        for (rec, times) in &sorted {
            writer
                .record_with_times(rec, *times)
                .map_err(|e| e.to_string())?;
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
        self.record_with_times(record, CaptureTimes::default())
    }

    fn record_with_times(
        &mut self,
        record: &CaptureRecord,
        times: CaptureTimes,
    ) -> std::io::Result<()> {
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
                g.retained_bytes = g.retained_bytes.saturating_sub(old.0.packet.bytes().len());
                g.evicted_records += 1;
            }
        }
        g.retained_bytes += rec_bytes;
        g.records.push_back((record.clone(), times));
        Ok(())
    }
}
