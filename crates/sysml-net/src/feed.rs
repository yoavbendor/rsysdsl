//! Streaming PCAPNG ingestion, RSYS custom blocks, backpressure credits, and outbound gPTP
//! framing for both native executables and `wasm32` Web Workers.
//!
//! This module uses pure `std` + `serde` with no OS-only APIs (`fs`, `net`, `Instant`, `thread`).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::capture::{CaptureRecord, CaptureSink, Direction, PcapNgWriter};
use crate::net::packet::{BufferPool, Packet, DEFAULT_WINDOW};
use crate::packet::{PacketBytes, PacketProvenance};
use crate::sim::{ExternalPtpFrame, LiveSim};
use crate::wire::ETH_PTP;
use sysml_sim::des::SimTimeNs;

/// PCAPNG Custom Block type (do not copy if unknown).
pub const PCAPNG_CUSTOM_BLOCK: u32 = 0x0000_0BAD;
/// IANA-style private enterprise identifier used by rsysdsl (`"RSYS"`).
pub const RSYS_PEN: u32 = 0x5253_5953;
/// Version byte of rsysdsl custom block payloads.
pub const RSYS_CUSTOM_VERSION: u8 = 1;

const BLOCK_SHB: u32 = 0x0A0D_0D0A;
const BLOCK_IDB: u32 = 0x0000_0001;
const BLOCK_SPB: u32 = 0x0000_0003;
const BLOCK_EPB: u32 = 0x0000_0006;

const MAGIC_LE: u32 = 0x1A2B_3C4D;
const MAGIC_BE: u32 = 0x4D3C_2B1A;
const LINKTYPE_ETHERNET: u16 = 1;

const CUSTOM_TAG_WATERMARK: u8 = 1;
const CUSTOM_TAG_SYNC_CREDIT: u8 = 2;
const CUSTOM_TAG_CAPTURE_WATERMARK: u8 = 3;

const DEFAULT_MAX_BUFFER_BYTES: usize = 8 * 1024 * 1024;
const DEFAULT_MAX_QUEUED_FRAMES: usize = 4096;
const DEFAULT_POOL_RETAINED: usize = 512;
const COMPACT_THRESHOLD: usize = 64 * 1024;
/// Stream bytes of the smallest frame's EPB (14 B Ethernet header): turns free frame slots into
/// bytes, so that a credit in bytes cannot overrun the frame limit.
const MIN_EPB_BYTES: usize = 48;

/// Backpressure credit and coarse clock sync snapshot emitted by the simulator to the host.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SyncCredit {
    pub consumed_bytes: u64,
    pub free_bytes: u32,
    pub queued_frames: u32,
    pub sim_now_ns: u64,
    pub gm_tai_ns: i64,
    pub gm_rate_ratio: f64,
    pub replay_speed: f64,
}

/// rsysdsl payloads carried inside PCAPNG custom block `0x00000BAD`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum RsysCustomBlock {
    /// Everything up to this *simulation* time has been sent.
    Watermark {
        up_to_ns: u64,
    },
    SyncCredit(SyncCredit),
    /// Everything up to this *capture* time (ns, the packets' own clock) has been sent. A
    /// producer that does not know the feed's anchor and scale sends this one.
    CaptureWatermark {
        up_to_ns: u64,
    },
}

/// Encode an [`RsysCustomBlock`] as a complete 4-byte-aligned little-endian PCAPNG block.
pub fn encode_rsys_custom_block(msg: &RsysCustomBlock) -> Vec<u8> {
    let mut body = Vec::with_capacity(64);
    body.extend_from_slice(&RSYS_PEN.to_le_bytes());
    body.push(RSYS_CUSTOM_VERSION);
    match *msg {
        RsysCustomBlock::Watermark { up_to_ns } => {
            body.push(CUSTOM_TAG_WATERMARK);
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&up_to_ns.to_le_bytes());
        }
        RsysCustomBlock::CaptureWatermark { up_to_ns } => {
            body.push(CUSTOM_TAG_CAPTURE_WATERMARK);
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&up_to_ns.to_le_bytes());
        }
        RsysCustomBlock::SyncCredit(c) => {
            body.push(CUSTOM_TAG_SYNC_CREDIT);
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(&c.consumed_bytes.to_le_bytes());
            body.extend_from_slice(&c.free_bytes.to_le_bytes());
            body.extend_from_slice(&c.queued_frames.to_le_bytes());
            body.extend_from_slice(&c.sim_now_ns.to_le_bytes());
            body.extend_from_slice(&c.gm_tai_ns.to_le_bytes());
            body.extend_from_slice(&c.gm_rate_ratio.to_le_bytes());
            body.extend_from_slice(&c.replay_speed.to_le_bytes());
        }
    }
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
    let total_len = (body.len() + 12) as u32;
    let mut block = Vec::with_capacity(total_len as usize);
    block.extend_from_slice(&PCAPNG_CUSTOM_BLOCK.to_le_bytes());
    block.extend_from_slice(&total_len.to_le_bytes());
    block.extend_from_slice(&body);
    block.extend_from_slice(&total_len.to_le_bytes());
    block
}

/// Parse an rsysdsl payload from a PCAPNG custom block body (excluding block type/lengths).
/// Returns `Ok(None)` for custom blocks belonging to another Private Enterprise Number.
pub fn parse_rsys_custom_block(body: &[u8]) -> Result<Option<RsysCustomBlock>, String> {
    if body.len() < 4 {
        return Err(format!(
            "custom block body too short ({} bytes)",
            body.len()
        ));
    }
    let pen = u32::from_le_bytes(body[0..4].try_into().unwrap());
    if pen != RSYS_PEN {
        return Ok(None);
    }
    if body.len() < 8 {
        return Err(format!(
            "RSYS custom block body too short ({} bytes)",
            body.len()
        ));
    }
    let ver = body[4];
    if ver != RSYS_CUSTOM_VERSION {
        return Err(format!("unsupported RSYS custom block version {ver}"));
    }
    let tag = body[5];
    match tag {
        CUSTOM_TAG_WATERMARK | CUSTOM_TAG_CAPTURE_WATERMARK => {
            if body.len() < 16 {
                return Err("truncated RSYS Watermark custom block".into());
            }
            let up_to_ns = u64::from_le_bytes(body[8..16].try_into().unwrap());
            Ok(Some(if tag == CUSTOM_TAG_WATERMARK {
                RsysCustomBlock::Watermark { up_to_ns }
            } else {
                RsysCustomBlock::CaptureWatermark { up_to_ns }
            }))
        }
        CUSTOM_TAG_SYNC_CREDIT => {
            if body.len() < 56 {
                return Err("truncated RSYS SyncCredit custom block".into());
            }
            let consumed_bytes = u64::from_le_bytes(body[8..16].try_into().unwrap());
            let free_bytes = u32::from_le_bytes(body[16..20].try_into().unwrap());
            let queued_frames = u32::from_le_bytes(body[20..24].try_into().unwrap());
            let sim_now_ns = u64::from_le_bytes(body[24..32].try_into().unwrap());
            let gm_tai_ns = i64::from_le_bytes(body[32..40].try_into().unwrap());
            let gm_rate_ratio = f64::from_le_bytes(body[40..48].try_into().unwrap());
            let replay_speed = f64::from_le_bytes(body[48..56].try_into().unwrap());
            Ok(Some(RsysCustomBlock::SyncCredit(SyncCredit {
                consumed_bytes,
                free_bytes,
                queued_frames,
                sim_now_ns,
                gm_tai_ns,
                gm_rate_ratio,
                replay_speed,
            })))
        }
        _ => Err(format!("unknown RSYS custom block tag {tag}")),
    }
}

/// Whether external traffic replaces synthetic streams on the mapped port or overlays them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedMode {
    #[default]
    Replace,
    Overlay,
}

/// How IEEE 802.1AS (`0x88f7`) frames arriving on a mapped port are handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalPtpMode {
    #[default]
    Channel,
    PassAsData,
    Ignore,
}

/// Optional L2 / 802.1Q header rewrite applied before injecting external frames.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderRewrite {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub src_mac: Option<[u8; 6]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dst_mac: Option<[u8; 6]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vlan_id: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pcp: Option<u8>,
}

/// Mapping between one PCAPNG interface (`if_name`) and a modeled `(node, port)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortFeedConfig {
    pub if_name: String,
    pub node: String,
    pub port: String,
    #[serde(default)]
    pub mode: FeedMode,
    #[serde(default)]
    pub ptp: ExternalPtpMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrite: Option<HeaderRewrite>,
    #[serde(default)]
    pub default_pcp: u8,
}

fn default_feed_scale() -> f64 {
    1.0
}
fn default_max_buffer_bytes() -> usize {
    DEFAULT_MAX_BUFFER_BYTES
}
fn default_max_queued_frames() -> usize {
    DEFAULT_MAX_QUEUED_FRAMES
}
fn default_window_depth() -> usize {
    DEFAULT_WINDOW
}
fn default_pool_retained() -> usize {
    DEFAULT_POOL_RETAINED
}

/// Configuration for [`PcapNgFeeder`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedConfig {
    #[serde(default)]
    pub ports: Vec<PortFeedConfig>,
    /// Simulation time of the first packet. A control session does not let it be before now.
    #[serde(default)]
    pub t_anchor_ns: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts0_ns: Option<i128>,
    #[serde(default = "default_feed_scale")]
    pub feed_scale: f64,
    #[serde(default = "default_max_buffer_bytes")]
    pub max_buffer_bytes: usize,
    #[serde(default = "default_max_queued_frames")]
    pub max_queued_frames: usize,
    #[serde(default = "default_window_depth")]
    pub window_depth: usize,
    #[serde(default = "default_pool_retained")]
    pub pool_retained: usize,
}

impl Default for FeedConfig {
    fn default() -> Self {
        Self {
            ports: Vec::new(),
            t_anchor_ns: 0,
            ts0_ns: None,
            feed_scale: default_feed_scale(),
            max_buffer_bytes: default_max_buffer_bytes(),
            max_queued_frames: default_max_queued_frames(),
            window_depth: default_window_depth(),
            pool_retained: default_pool_retained(),
        }
    }
}

/// Live ingestion, injection, backpressure, and buffer-pool counters for [`PcapNgFeeder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FeedStats {
    pub bytes_pushed: u64,
    pub bytes_consumed: u64,
    pub packets_parsed: u64,
    pub packets_injected: u64,
    pub ptp_injected: u64,
    pub ptp_emitted: u64,
    pub packets_dropped_unmapped: u64,
    pub packets_dropped_backpressure: u64,
    pub out_of_order_clamped: u64,
    pub watermark_ns: u64,
    pub eof: bool,
    pub queued_frames: usize,
    pub free_bytes: u32,
    pub pool_allocated: u64,
    pub pool_recycled: u64,
    pub pool_retained: usize,
}

#[derive(Debug, Clone)]
struct InterfaceDesc {
    linktype: u16,
    snaplen: u32,
    tsresol: u8,
    tsoffset_s: i64,
}

enum QueuedPayload {
    Data { pkt: Arc<Packet>, pcp: u8 },
    Ptp(Vec<u8>),
}

struct QueuedFrame {
    sim_t_ns: u64,
    seq: u64,
    wire_bytes: usize,
    node: String,
    port: String,
    payload: QueuedPayload,
}

impl PartialEq for QueuedFrame {
    fn eq(&self, other: &Self) -> bool {
        self.sim_t_ns == other.sim_t_ns && self.seq == other.seq
    }
}
impl Eq for QueuedFrame {}
impl PartialOrd for QueuedFrame {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for QueuedFrame {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.sim_t_ns, self.seq).cmp(&(other.sim_t_ns, other.seq))
    }
}

#[derive(Clone, Default)]
struct SharedTxBuf(Arc<Mutex<Vec<u8>>>);

impl Write for SharedTxBuf {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Streaming PCAPNG parser, timestamp scaler, backpressure queue, and outbound gPTP serializer.
pub struct PcapNgFeeder {
    config: FeedConfig,
    pool: Arc<BufferPool>,
    buf: Vec<u8>,
    cursor: usize,
    little_endian: bool,
    saw_shb: bool,
    interfaces: Vec<InterfaceDesc>,
    if_map: HashMap<u32, Option<usize>>,
    ts0_ns: Option<i128>,
    watermark_ns: u64,
    eof: bool,
    next_seq: u64,
    queue: BinaryHeap<Reverse<QueuedFrame>>,
    queued_bytes: usize,
    bytes_pushed: u64,
    bytes_consumed: u64,
    last_credit_consumed: u64,
    last_credit_free: usize,
    packets_parsed: u64,
    packets_injected: u64,
    ptp_injected: u64,
    ptp_emitted: u64,
    packets_dropped_unmapped: u64,
    packets_dropped_backpressure: u64,
    out_of_order_clamped: u64,
    outbound_ptp: Arc<Mutex<VecDeque<ExternalPtpFrame>>>,
    tx_writer: Option<PcapNgWriter<SharedTxBuf>>,
    tx_buf: SharedTxBuf,
}

fn read_u16(bytes: &[u8], le: bool) -> u16 {
    let arr: [u8; 2] = bytes[0..2].try_into().unwrap();
    if le {
        u16::from_le_bytes(arr)
    } else {
        u16::from_be_bytes(arr)
    }
}

fn read_u32(bytes: &[u8], le: bool) -> u32 {
    let arr: [u8; 4] = bytes[0..4].try_into().unwrap();
    if le {
        u32::from_le_bytes(arr)
    } else {
        u32::from_be_bytes(arr)
    }
}

fn read_i64(bytes: &[u8], le: bool) -> i64 {
    let arr: [u8; 8] = bytes[0..8].try_into().unwrap();
    if le {
        i64::from_le_bytes(arr)
    } else {
        i64::from_be_bytes(arr)
    }
}

/// A PCAPNG packet timestamp in ns, from its interface's `if_tsresol` and `if_tsoffset`.
pub fn convert_timestamp_ns(raw: u64, tsresol: u8, tsoffset_s: i64) -> Result<i128, String> {
    let scaled: u128 = if tsresol & 0x80 == 0 {
        let exp = tsresol as u32;
        if exp <= 9 {
            (raw as u128)
                .checked_mul(10u128.pow(9 - exp))
                .ok_or_else(|| "PCAPNG decimal timestamp overflow".to_string())?
        } else if exp <= 38 {
            raw as u128 / 10u128.pow(exp - 9)
        } else {
            return Err(format!("unsupported decimal if_tsresol exponent {exp}"));
        }
    } else {
        let shift = (tsresol & 0x7f) as u32;
        if shift == 0 {
            (raw as u128)
                .checked_mul(1_000_000_000)
                .ok_or_else(|| "PCAPNG binary timestamp overflow".to_string())?
        } else if shift < 64 {
            let q = (raw >> shift) as u128;
            let mask = (1u64 << shift) - 1;
            let r = (raw & mask) as u128;
            q.checked_mul(1_000_000_000)
                .and_then(|hi| hi.checked_add((r * 1_000_000_000) >> shift))
                .ok_or_else(|| "PCAPNG binary timestamp overflow".to_string())?
        } else if shift == 64 {
            ((raw as u128) * 1_000_000_000) >> 64
        } else if shift < 128 {
            ((raw as u128) * 1_000_000_000) >> shift
        } else {
            0
        }
    };
    let base = i128::try_from(scaled).map_err(|_| "PCAPNG timestamp exceeds i128".to_string())?;
    let off = (tsoffset_s as i128)
        .checked_mul(1_000_000_000)
        .ok_or_else(|| "PCAPNG if_tsoffset overflow".to_string())?;
    base.checked_add(off)
        .ok_or_else(|| "PCAPNG timestamp offset sum overflow".to_string())
}

fn apply_rewrite(frame: &mut Vec<u8>, rw: &HeaderRewrite) {
    if frame.len() < 14 {
        return;
    }
    if let Some(dst) = rw.dst_mac {
        frame[0..6].copy_from_slice(&dst);
    }
    if let Some(src) = rw.src_mac {
        frame[6..12].copy_from_slice(&src);
    }
    if rw.vlan_id.is_some() || rw.pcp.is_some() {
        let et = u16::from_be_bytes([frame[12], frame[13]]);
        if et == 0x8100 && frame.len() >= 18 {
            let old_tci = u16::from_be_bytes([frame[14], frame[15]]);
            let pcp = rw.pcp.unwrap_or((old_tci >> 13) as u8) & 0x07;
            let vid = rw.vlan_id.unwrap_or(old_tci & 0x0fff) & 0x0fff;
            let tci = ((pcp as u16) << 13) | (old_tci & 0x1000) | vid;
            frame[14..16].copy_from_slice(&tci.to_be_bytes());
        } else {
            let pcp = rw.pcp.unwrap_or(0) & 0x07;
            let vid = rw.vlan_id.unwrap_or(0) & 0x0fff;
            let tci = ((pcp as u16) << 13) | vid;
            let tag = [0x81, 0x00, (tci >> 8) as u8, tci as u8];
            frame.splice(12..12, tag);
        }
    }
}

fn frame_ethertype_and_pcp(frame: &[u8], default_pcp: u8) -> (u16, u8) {
    if frame.len() < 14 {
        return (0, default_pcp.min(7));
    }
    let et = u16::from_be_bytes([frame[12], frame[13]]);
    if et == 0x8100 && frame.len() >= 18 {
        let tci = u16::from_be_bytes([frame[14], frame[15]]);
        let pcp = (tci >> 13) as u8;
        let inner = u16::from_be_bytes([frame[16], frame[17]]);
        (inner, pcp)
    } else {
        (et, default_pcp.min(7))
    }
}

impl PcapNgFeeder {
    pub fn new(config: FeedConfig) -> Result<Self, String> {
        if !config.feed_scale.is_finite() || config.feed_scale <= 0.0 {
            return Err(format!(
                "feed_scale must be finite and > 0, got {}",
                config.feed_scale
            ));
        }
        let pool = BufferPool::new(config.pool_retained);
        let ts0_ns = config.ts0_ns;
        let watermark_ns = config.t_anchor_ns;
        Ok(Self {
            config,
            pool,
            buf: Vec::new(),
            cursor: 0,
            little_endian: true,
            saw_shb: false,
            interfaces: Vec::new(),
            if_map: HashMap::new(),
            ts0_ns,
            watermark_ns,
            eof: false,
            next_seq: 0,
            queue: BinaryHeap::new(),
            queued_bytes: 0,
            bytes_pushed: 0,
            bytes_consumed: 0,
            last_credit_consumed: 0,
            last_credit_free: 0,
            packets_parsed: 0,
            packets_injected: 0,
            ptp_injected: 0,
            ptp_emitted: 0,
            packets_dropped_unmapped: 0,
            packets_dropped_backpressure: 0,
            out_of_order_clamped: 0,
            outbound_ptp: Arc::new(Mutex::new(VecDeque::new())),
            tx_writer: None,
            tx_buf: SharedTxBuf::default(),
        })
    }

    pub fn config(&self) -> &FeedConfig {
        &self.config
    }

    /// Remaining byte headroom before the feeder's backpressure byte limit is reached.
    pub fn free_bytes(&self) -> usize {
        self.config
            .max_buffer_bytes
            .saturating_sub(self.queued_bytes)
    }

    /// Remaining frame slot headroom before the feeder's backpressure frame limit is reached.
    pub fn free_frames(&self) -> usize {
        self.config
            .max_queued_frames
            .saturating_sub(self.queue.len())
    }

    /// The headroom a [`SyncCredit`] advertises: bytes a producer may send without overrunning
    /// either limit, whatever the frame size.
    fn credit_bytes(&self) -> usize {
        self.free_bytes()
            .min(self.free_frames().saturating_mul(MIN_EPB_BYTES))
            .min(u32::MAX as usize)
    }

    /// Whether the headroom has recovered enough since the last credit to be worth telling. A
    /// producer that was stopped sends nothing, so nothing else would start it again.
    fn headroom_recovered(&self) -> bool {
        let free = self.credit_bytes();
        let full = self
            .config
            .max_buffer_bytes
            .min(self.config.max_queued_frames.saturating_mul(MIN_EPB_BYTES));
        free > self.last_credit_free
            && (self.queue.is_empty() || free - self.last_credit_free >= full / 8)
    }

    /// Returns `true` when the feeder has enough headroom to ingest another `chunk_bytes` chunk
    /// without dropping packets (or when the queue is completely empty to prevent deadlock).
    pub fn can_accept(&self, chunk_bytes: usize, min_frames: usize) -> bool {
        self.queue.is_empty()
            || (self.free_bytes() >= chunk_bytes && self.free_frames() >= min_frames)
    }

    /// Push an arbitrary byte chunk into the streaming parser. Returns newly parsed packet count.
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Result<usize, String> {
        if chunk.is_empty() {
            return Ok(0);
        }
        self.buf.extend_from_slice(chunk);
        self.bytes_pushed += chunk.len() as u64;
        let before = self.packets_parsed;
        while self.parse_one_block()? {}
        if self.cursor >= COMPACT_THRESHOLD || (self.cursor == self.buf.len() && self.cursor > 0) {
            self.buf.drain(..self.cursor);
            self.cursor = 0;
        }
        Ok((self.packets_parsed - before) as usize)
    }

    /// Read up to `max_bytes` from `reader` and feed them into [`Self::push_bytes`].
    /// Marks EOF automatically when `reader.read` returns `0`.
    pub fn read_from<R: Read>(
        &mut self,
        reader: &mut R,
        max_bytes: usize,
    ) -> Result<usize, String> {
        if max_bytes == 0 {
            return Ok(0);
        }
        let mut tmp = vec![0u8; max_bytes.min(64 * 1024)];
        let n = reader.read(&mut tmp).map_err(|e| e.to_string())?;
        if n == 0 {
            self.mark_eof();
            return Ok(0);
        }
        self.push_bytes(&tmp[..n])
    }

    /// Signal end-of-stream so the simulation horizon unlocks to `u64::MAX`.
    pub fn mark_eof(&mut self) {
        self.eof = true;
    }

    /// Simulation timestamp horizon guaranteed complete (`u64::MAX` after EOF).
    pub fn sim_horizon_ns(&self) -> u64 {
        if self.eof {
            u64::MAX
        } else {
            self.watermark_ns
        }
    }

    /// Configure `external_replace_tx` and `external_ptp_channel` on all mapped ports of `live`.
    pub fn apply_port_modes(&self, live: &mut LiveSim) -> Result<(), String> {
        for p in &self.config.ports {
            let replace_tx = p.mode == FeedMode::Replace;
            let ptp_channel = p.ptp == ExternalPtpMode::Channel;
            live.set_port_external_mode(&p.node, &p.port, replace_tx, ptp_channel)?;
        }
        Ok(())
    }

    /// Install an outbound gPTP handler on `live` that feeds [`Self::poll_tx_bytes`].
    pub fn attach_ptp_egress(&self, live: &mut LiveSim) {
        let q = Arc::clone(&self.outbound_ptp);
        live.set_external_ptp_tx_handler(Box::new(move |frame| {
            q.lock().unwrap_or_else(|e| e.into_inner()).push_back(frame);
        }));
    }

    /// Inject all queued frames with `sim_t_ns <= up_to_ns` into `live`.
    pub fn drain_into(&mut self, live: &mut LiveSim, up_to_ns: u64) -> Result<usize, String> {
        let mut injected = 0usize;
        while let Some(Reverse(top)) = self.queue.peek() {
            if top.sim_t_ns > up_to_ns {
                break;
            }
            let Reverse(item) = self.queue.pop().unwrap();
            self.queued_bytes = self.queued_bytes.saturating_sub(item.wire_bytes);
            match item.payload {
                QueuedPayload::Data { pkt, pcp } => {
                    live.inject_external(item.sim_t_ns, &item.node, &item.port, pkt, pcp)?;
                    self.packets_injected += 1;
                }
                QueuedPayload::Ptp(bytes) => {
                    live.inject_external_ptp(item.sim_t_ns, &item.node, &item.port, bytes)?;
                    self.ptp_injected += 1;
                }
            }
            injected += 1;
        }
        Ok(injected)
    }

    /// Reset the outbound PCAPNG stream so the next [`Self::poll_tx_bytes`] emits a fresh SHB + IDBs.
    pub fn reset_tx_stream(&mut self) {
        self.tx_writer = None;
        self.tx_buf
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Serialize any queued outbound gPTP frames and (when due or forced) a [`SyncCredit`] block.
    pub fn poll_tx_bytes(
        &mut self,
        live: &LiveSim,
        replay_speed: f64,
        force_credit: bool,
    ) -> Vec<u8> {
        let frames: Vec<ExternalPtpFrame> = self
            .outbound_ptp
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        let need_credit = force_credit
            || !frames.is_empty()
            || self.bytes_consumed > self.last_credit_consumed
            || self.headroom_recovered();
        if frames.is_empty() && !need_credit {
            return Vec::new();
        }
        if self.tx_writer.is_none() {
            self.tx_buf = SharedTxBuf::default();
            self.tx_writer = PcapNgWriter::new(self.tx_buf.clone()).ok();
        }
        if let Some(writer) = self.tx_writer.as_mut() {
            for f in frames {
                let len = f.bytes.len() as u32;
                let Ok(packet) = PacketBytes::new(f.bytes, len, PacketProvenance::Synthetic) else {
                    continue;
                };
                let rec = CaptureRecord {
                    time: SimTimeNs(f.time_ns),
                    port: format!("{}.{}", f.node, f.port),
                    direction: Direction::Egress,
                    packet,
                };
                if writer.record(&rec).is_ok() {
                    self.ptp_emitted += 1;
                }
            }
            let _ = writer.flush();
        }
        let mut out: Vec<u8> = self
            .tx_buf
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect();
        if need_credit {
            let (gm_tai_ns, gm_rate_ratio) = live.domain_gm_sync_info(0).unwrap_or((0, 1.0));
            let free = self.credit_bytes();
            let free_bytes = free as u32;
            let credit = SyncCredit {
                consumed_bytes: self.bytes_consumed,
                free_bytes,
                queued_frames: self.queue.len().min(u32::MAX as usize) as u32,
                sim_now_ns: live.sim().now_ns(),
                gm_tai_ns,
                gm_rate_ratio,
                replay_speed,
            };
            self.last_credit_consumed = self.bytes_consumed;
            self.last_credit_free = free;
            out.extend_from_slice(&encode_rsys_custom_block(&RsysCustomBlock::SyncCredit(
                credit,
            )));
        }
        out
    }

    pub fn stats(&self) -> FeedStats {
        let p = self.pool.stats();
        let free_bytes = self
            .config
            .max_buffer_bytes
            .saturating_sub(self.queued_bytes)
            .min(u32::MAX as usize) as u32;
        FeedStats {
            bytes_pushed: self.bytes_pushed,
            bytes_consumed: self.bytes_consumed,
            packets_parsed: self.packets_parsed,
            packets_injected: self.packets_injected,
            ptp_injected: self.ptp_injected,
            ptp_emitted: self.ptp_emitted,
            packets_dropped_unmapped: self.packets_dropped_unmapped,
            packets_dropped_backpressure: self.packets_dropped_backpressure,
            out_of_order_clamped: self.out_of_order_clamped,
            watermark_ns: self.watermark_ns,
            eof: self.eof,
            queued_frames: self.queue.len(),
            free_bytes,
            pool_allocated: p.allocated,
            pool_recycled: p.recycled,
            pool_retained: p.retained,
        }
    }

    fn parse_one_block(&mut self) -> Result<bool, String> {
        let avail = self.buf.len() - self.cursor;
        if avail < 12 {
            return Ok(false);
        }
        let head = &self.buf[self.cursor..];
        let raw_type_le = u32::from_le_bytes(head[0..4].try_into().unwrap());
        let is_shb = raw_type_le == BLOCK_SHB;
        let le = if is_shb {
            let bom_le = u32::from_le_bytes(head[8..12].try_into().unwrap());
            if bom_le == MAGIC_LE {
                true
            } else if bom_le == MAGIC_BE {
                false
            } else {
                return Err(format!(
                    "invalid PCAPNG SHB byte-order magic 0x{bom_le:08x}"
                ));
            }
        } else {
            if !self.saw_shb {
                return Err("PCAPNG stream must begin with a Section Header Block".into());
            }
            self.little_endian
        };
        let block_type = read_u32(&head[0..4], le);
        let total_len = read_u32(&head[4..8], le) as usize;
        if total_len < 12 || !total_len.is_multiple_of(4) {
            return Err(format!(
                "invalid PCAPNG block length {total_len} for block type 0x{block_type:08x}"
            ));
        }
        if avail < total_len {
            return Ok(false);
        }
        let trail_len = read_u32(&head[total_len - 4..total_len], le) as usize;
        if trail_len != total_len {
            return Err(format!(
                "PCAPNG block trailing length mismatch ({trail_len} != {total_len})"
            ));
        }
        let body = head[8..total_len - 4].to_vec();
        self.cursor += total_len;
        self.bytes_consumed += total_len as u64;

        match block_type {
            BLOCK_SHB => self.handle_shb(&body, le)?,
            BLOCK_IDB => self.handle_idb(&body, le)?,
            BLOCK_EPB => self.handle_epb(&body, le)?,
            BLOCK_SPB => self.handle_spb(&body, le)?,
            PCAPNG_CUSTOM_BLOCK => {
                let sim_ns = match parse_rsys_custom_block(&body)? {
                    Some(RsysCustomBlock::Watermark { up_to_ns }) => Some(up_to_ns),
                    // Before the first mapped packet the capture clock has no anchor yet.
                    Some(RsysCustomBlock::CaptureWatermark { up_to_ns }) => self
                        .ts0_ns
                        .and_then(|ts0| self.capture_to_sim_ns(up_to_ns as i128, ts0)),
                    _ => None,
                };
                if let Some(ns) = sim_ns {
                    self.watermark_ns = self.watermark_ns.max(ns);
                }
            }
            _ => {}
        }
        Ok(true)
    }

    fn handle_shb(&mut self, body: &[u8], le: bool) -> Result<(), String> {
        if body.len() < 16 {
            return Err(format!("truncated PCAPNG SHB ({} bytes)", body.len()));
        }
        self.little_endian = le;
        self.saw_shb = true;
        self.interfaces.clear();
        self.if_map.clear();
        Ok(())
    }

    fn handle_idb(&mut self, body: &[u8], le: bool) -> Result<(), String> {
        if body.len() < 8 {
            return Err(format!("truncated PCAPNG IDB ({} bytes)", body.len()));
        }
        let linktype = read_u16(&body[0..2], le);
        let snaplen = read_u32(&body[4..8], le);
        let mut name = None;
        let mut tsresol = 6u8;
        let mut tsoffset_s = 0i64;
        let mut off = 8usize;
        while off + 4 <= body.len() {
            let code = read_u16(&body[off..off + 2], le);
            let len = read_u16(&body[off + 2..off + 4], le) as usize;
            off += 4;
            let padded = (len + 3) & !3;
            if off + padded > body.len() {
                return Err("truncated PCAPNG IDB option".into());
            }
            let val = &body[off..off + len];
            match code {
                0 => break,
                2 => {
                    name = Some(String::from_utf8_lossy(val).into_owned());
                }
                9 if len >= 1 => {
                    tsresol = val[0];
                }
                14 if len >= 8 => {
                    tsoffset_s = read_i64(val, le);
                }
                _ => {}
            }
            off += padded;
        }
        let if_id = self.interfaces.len() as u32;
        let mapped = if linktype == LINKTYPE_ETHERNET {
            self.resolve_port_config(name.as_deref())
        } else {
            None
        };
        self.if_map.insert(if_id, mapped);
        self.interfaces.push(InterfaceDesc {
            linktype,
            snaplen,
            tsresol,
            tsoffset_s,
        });
        Ok(())
    }

    fn resolve_port_config(&self, if_name: Option<&str>) -> Option<usize> {
        if let Some(name) = if_name {
            if let Some(ix) = self.config.ports.iter().position(|p| p.if_name == name) {
                return Some(ix);
            }
            if let Some(ix) = self
                .config
                .ports
                .iter()
                .position(|p| format!("{}.{}", p.node, p.port) == name)
            {
                return Some(ix);
            }
        }
        self.config.ports.iter().position(|p| p.if_name == "*")
    }

    fn handle_epb(&mut self, body: &[u8], le: bool) -> Result<(), String> {
        if body.len() < 20 {
            return Err(format!("truncated PCAPNG EPB ({} bytes)", body.len()));
        }
        let if_id = read_u32(&body[0..4], le);
        let ts_hi = read_u32(&body[4..8], le) as u64;
        let ts_lo = read_u32(&body[8..12], le) as u64;
        let cap_len = read_u32(&body[12..16], le) as usize;
        if 20 + cap_len > body.len() {
            return Err(format!(
                "PCAPNG EPB captured length {cap_len} exceeds body length {}",
                body.len() - 20
            ));
        }
        let raw_ts = (ts_hi << 32) | ts_lo;
        let iface = self
            .interfaces
            .get(if_id as usize)
            .ok_or_else(|| format!("PCAPNG EPB references unknown interface {if_id}"))?;
        let pkt_ts_ns = convert_timestamp_ns(raw_ts, iface.tsresol, iface.tsoffset_s)?;
        let data = &body[20..20 + cap_len];
        self.enqueue_packet(if_id, iface.linktype, Some(pkt_ts_ns), data)
    }

    fn handle_spb(&mut self, body: &[u8], le: bool) -> Result<(), String> {
        if body.len() < 4 {
            return Err(format!("truncated PCAPNG SPB ({} bytes)", body.len()));
        }
        let orig_len = read_u32(&body[0..4], le) as usize;
        let iface = self
            .interfaces
            .first()
            .ok_or_else(|| "PCAPNG SPB before any Interface Description Block".to_string())?;
        let limit = if iface.snaplen == 0 {
            orig_len
        } else {
            orig_len.min(iface.snaplen as usize)
        };
        let cap_len = limit.min(body.len() - 4);
        let data = &body[4..4 + cap_len];
        let linktype = iface.linktype;
        self.enqueue_packet(0, linktype, None, data)
    }

    /// Capture time to simulation time; `None` before the anchor `ts0`.
    fn capture_to_sim_ns(&self, ts_ns: i128, ts0: i128) -> Option<u64> {
        (ts_ns >= ts0).then(|| {
            let delta = (ts_ns - ts0) as f64 / self.config.feed_scale;
            self.config.t_anchor_ns.saturating_add(delta.round() as u64)
        })
    }

    fn enqueue_packet(
        &mut self,
        if_id: u32,
        linktype: u16,
        pkt_ts_ns: Option<i128>,
        raw_bytes: &[u8],
    ) -> Result<(), String> {
        let Some(Some(cfg_ix)) = self.if_map.get(&if_id).copied() else {
            if linktype == LINKTYPE_ETHERNET {
                self.packets_dropped_unmapped += 1;
            }
            return Ok(());
        };
        let sim_t_ns = match pkt_ts_ns {
            Some(ts_ns) => {
                let ts0 = *self.ts0_ns.get_or_insert(ts_ns);
                match self.capture_to_sim_ns(ts_ns, ts0) {
                    Some(ns) => ns,
                    None => {
                        self.out_of_order_clamped += 1;
                        self.config.t_anchor_ns
                    }
                }
            }
            None => self.watermark_ns,
        };
        self.packets_parsed += 1;
        self.watermark_ns = self.watermark_ns.max(sim_t_ns);

        if self.queue.len() >= self.config.max_queued_frames
            || self.queued_bytes.saturating_add(raw_bytes.len()) > self.config.max_buffer_bytes
        {
            self.packets_dropped_backpressure += 1;
            return Ok(());
        }

        let pcfg = &self.config.ports[cfg_ix];
        let mut frame = self.pool.acquire(raw_bytes.len() + 4);
        frame.extend_from_slice(raw_bytes);
        if let Some(rw) = &pcfg.rewrite {
            apply_rewrite(&mut frame, rw);
        }
        let (ethertype, pcp) = frame_ethertype_and_pcp(&frame, pcfg.default_pcp);
        let wire_bytes = frame.len();
        let payload = if ethertype == ETH_PTP {
            match pcfg.ptp {
                ExternalPtpMode::Ignore => return Ok(()),
                ExternalPtpMode::Channel => QueuedPayload::Ptp(frame),
                ExternalPtpMode::PassAsData => {
                    let len = frame.len();
                    let buf = self.pool.wrap(frame);
                    let pkt = Arc::new(Packet::from_shared(buf, 0..len, self.config.window_depth)?);
                    QueuedPayload::Data { pkt, pcp }
                }
            }
        } else {
            let len = frame.len();
            let buf = self.pool.wrap(frame);
            let pkt = Arc::new(Packet::from_shared(buf, 0..len, self.config.window_depth)?);
            QueuedPayload::Data { pkt, pcp }
        };
        let seq = self.next_seq;
        self.next_seq += 1;
        self.queued_bytes += wire_bytes;
        self.queue.push(Reverse(QueuedFrame {
            sim_t_ns,
            seq,
            wire_bytes,
            node: pcfg.node.clone(),
            port: pcfg.port.clone(),
            payload,
        }));
        Ok(())
    }
}

/// Wall-clock-to-simulation-time replay pacer (pure arithmetic; `wasm32`-safe).
///
/// `speed == 0.0` runs as fast as possible (clamped only by the feed horizon and duration).
/// `speed > 0.0` advances simulation time at `speed` simulated seconds per wall-clock second.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeedPacer {
    speed: f64,
    wall_anchor_ns: u64,
    sim_anchor_ns: u64,
}

impl SpeedPacer {
    pub fn new(speed: f64, wall_now_ns: u64, sim_now_ns: u64) -> Result<Self, String> {
        if !speed.is_finite() || speed < 0.0 {
            return Err(format!("replay speed must be finite and >= 0, got {speed}"));
        }
        Ok(Self {
            speed,
            wall_anchor_ns: wall_now_ns,
            sim_anchor_ns: sim_now_ns,
        })
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    /// Change replay speed without jumping simulation time by re-anchoring at `(wall_now_ns, sim_now_ns)`.
    pub fn set_speed(
        &mut self,
        speed: f64,
        wall_now_ns: u64,
        sim_now_ns: u64,
    ) -> Result<(), String> {
        if !speed.is_finite() || speed < 0.0 {
            return Err(format!("replay speed must be finite and >= 0, got {speed}"));
        }
        self.speed = speed;
        self.wall_anchor_ns = wall_now_ns;
        self.sim_anchor_ns = sim_now_ns;
        Ok(())
    }

    /// Re-anchor wall and simulation clocks (for example, on resume after a pause).
    pub fn rebase(&mut self, wall_now_ns: u64, sim_now_ns: u64) {
        self.wall_anchor_ns = wall_now_ns;
        self.sim_anchor_ns = sim_now_ns;
    }

    /// Maximum simulation time reachable at `wall_now_ns`, clamped by `horizon_ns` and `duration_ns`.
    pub fn target_sim_ns(&self, wall_now_ns: u64, horizon_ns: u64, duration_ns: u64) -> u64 {
        let cap = horizon_ns.min(duration_ns);
        if self.speed == 0.0 {
            return cap;
        }
        let elapsed = wall_now_ns.saturating_sub(self.wall_anchor_ns);
        let sim_delta = (elapsed as f64 * self.speed).round();
        let sim_delta_u64 = if sim_delta >= u64::MAX as f64 {
            u64::MAX
        } else {
            sim_delta.max(0.0) as u64
        };
        self.sim_anchor_ns.saturating_add(sim_delta_u64).min(cap)
    }

    /// Wall-clock nanoseconds to wait before simulation time `next_sim_ns` becomes due.
    pub fn sleep_ns_until(&self, wall_now_ns: u64, next_sim_ns: u64) -> u64 {
        if self.speed == 0.0 || next_sim_ns <= self.sim_anchor_ns {
            return 0;
        }
        let sim_delta = next_sim_ns - self.sim_anchor_ns;
        let wall_delta = (sim_delta as f64 / self.speed).ceil();
        let wall_delta_u64 = if wall_delta >= u64::MAX as f64 {
            u64::MAX
        } else {
            wall_delta.max(0.0) as u64
        };
        self.wall_anchor_ns
            .saturating_add(wall_delta_u64)
            .saturating_sub(wall_now_ns)
    }
}

/// Options for native [`crate::sim::LiveSim::run_with_feed`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FeedRunOptions {
    /// Maximum simulation time slice per loop iteration (default: 1 ms).
    pub step_ns: u64,
    /// Replay speed multiplier (`0.0` = as fast as possible, `1.0` = real time).
    pub speed: f64,
    /// Poll interval (ms) while waiting for new feed bytes or wall-clock pacing.
    pub poll_sleep_ms: u64,
    /// Read buffer size (bytes) for the background PCAPNG reader thread.
    pub read_chunk_bytes: usize,
}

impl Default for FeedRunOptions {
    fn default() -> Self {
        Self {
            step_ns: 1_000_000,
            speed: 0.0,
            poll_sleep_ms: 2,
            read_chunk_bytes: 64 * 1024,
        }
    }
}
