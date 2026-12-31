//! Packet instances with an eager header window and a lazy payload.
//!
//! A network classifier (TCAM) matches mostly on the first 64-128 bytes of a frame, so a
//! [`Packet`] stores those bytes eagerly: they are the storage of the header fields, and the
//! typed accessors read and write them. The rest of the frame (the UDP payload) is not built
//! until someone asks for [`Packet::bytes`]. The bytes are exactly those of
//! [`crate::wire`]: the header window is a prefix of the frame that `wire::udp_datagram` +
//! `wire::ip_fragment` + `wire::eth_header` + `wire::pad_to` produce.
//!
//! Building a data fragment never builds the UDP datagram or its payload. The UDP checksum is
//! computed from the header, the 24 metadata bytes and the fill pattern's word sum (which has
//! period 251 in the payload index, so a prefix table answers any range in O(1)).

use super::{Ip, PacketEdit};
use crate::rules::{is_queue, is_vlan_id, is_vlan_tag};
use std::net::IpAddr;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::wire::{self, Datagram, ETH_IPV4, ETH_IPV6};

/// Default window length in bytes: enough for L2 (with a tag), IPv6 with its fragment header,
/// and the UDP header, with room for the first bytes of a payload.
pub const DEFAULT_WINDOW: usize = 128;

/// Leading headroom reserved before a packet's header window so VLAN, Q-in-Q, and mirror
/// envelope pushes shift at most 12 header bytes in place with zero allocation.
pub const HEADROOM: usize = 16;

/// Counters reported by [`BufferPool::stats`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferPoolStats {
    pub allocated: u64,
    pub recycled: u64,
    pub retained: usize,
}

/// Thread-safe recycle pool for external full-size packet buffers.
#[derive(Debug)]
pub struct BufferPool {
    free: Mutex<Vec<Vec<u8>>>,
    max_retained: usize,
    allocated: AtomicU64,
    recycled: AtomicU64,
}

impl BufferPool {
    pub fn new(max_retained: usize) -> Arc<Self> {
        Arc::new(Self {
            free: Mutex::new(Vec::new()),
            max_retained,
            allocated: AtomicU64::new(0),
            recycled: AtomicU64::new(0),
        })
    }

    /// Borrow a cleared buffer with at least `capacity` bytes, allocating a new one if empty.
    pub fn acquire(self: &Arc<Self>, capacity: usize) -> Vec<u8> {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut buf) = free.pop() {
            buf.clear();
            if buf.capacity() < capacity {
                buf.reserve(capacity);
            }
            buf
        } else {
            self.allocated.fetch_add(1, Ordering::Relaxed);
            Vec::with_capacity(capacity)
        }
    }

    /// Wrap `bytes` as an immutable shared buffer that returns to `self` on final drop.
    pub fn wrap(self: &Arc<Self>, bytes: Vec<u8>) -> Arc<PayloadBuf> {
        Arc::new(PayloadBuf {
            bytes,
            pool: Some(Arc::clone(self)),
        })
    }

    pub fn stats(&self) -> BufferPoolStats {
        let retained = self.free.lock().unwrap_or_else(|e| e.into_inner()).len();
        BufferPoolStats {
            allocated: self.allocated.load(Ordering::Relaxed),
            recycled: self.recycled.load(Ordering::Relaxed),
            retained,
        }
    }
}

/// An immutable contiguous packet buffer, optionally recycled into a [`BufferPool`] on drop.
#[derive(Debug)]
pub struct PayloadBuf {
    bytes: Vec<u8>,
    pool: Option<Arc<BufferPool>>,
}

impl PartialEq for PayloadBuf {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

impl Drop for PayloadBuf {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.take() {
            let mut buf = std::mem::take(&mut self.bytes);
            buf.clear();
            let mut free = pool.free.lock().unwrap_or_else(|e| e.into_inner());
            if free.len() < pool.max_retained {
                free.push(buf);
                pool.recycled.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

impl PayloadBuf {
    /// Wrap an unpooled owned byte buffer.
    pub fn new(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self { bytes, pool: None })
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

/// Zero-copy sub-range view into an immutable [`PayloadBuf`].
#[derive(Debug, Clone)]
pub struct PayloadSlice {
    buf: Arc<PayloadBuf>,
    start: u32,
    end: u32,
}

impl PartialEq for PayloadSlice {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl PayloadSlice {
    pub fn new(buf: Arc<PayloadBuf>, range: Range<usize>) -> Result<Self, String> {
        if range.start > range.end || range.end > buf.len() {
            return Err(format!(
                "payload range {}..{} out of bounds for buffer length {}",
                range.start,
                range.end,
                buf.len()
            ));
        }
        let start = u32::try_from(range.start)
            .map_err(|_| format!("payload range start {} exceeds u32", range.start))?;
        let end = u32::try_from(range.end)
            .map_err(|_| format!("payload range end {} exceeds u32", range.end))?;
        Ok(Self { buf, start, end })
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.buf.as_slice()[self.start as usize..self.end as usize]
    }

    pub fn len(&self) -> usize {
        (self.end - self.start) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    pub fn buf(&self) -> &Arc<PayloadBuf> {
        &self.buf
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.buf, &other.buf)
    }

    pub fn range(&self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// Ethernet addressing of a data frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EthAddr {
    pub dst: [u8; 6],
    pub src: [u8; 6],
    /// `(pcp, vid)` of an 802.1Q tag, `None` when untagged.
    pub tag: Option<(u8, u16)>,
}

/// What the bytes past the window are made of.
#[derive(Debug, Clone, PartialEq)]
pub enum PayloadDesc {
    /// Fragment `frag` of a UDP datagram `d`, fragmented for `mtu`: enough to regenerate the
    /// bytes past `tail_start` lazily.
    Data {
        d: Datagram,
        mtu: u32,
        frag: usize,
        tail_start: usize,
    },
    /// Zero-copy view of the immutable tail bytes past the header overlay.
    Shared(PayloadSlice),
    /// The whole frame is kept in the window (gPTP messages, recorded frames).
    Whole,
}

/// A frame (without FCS, padded) with an eager header window.
#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    /// The first bytes of the frame. For [`PayloadDesc::Whole`] this is the whole frame.
    window: Window,
    /// Frame length without FCS, after padding.
    wire_len: usize,
    eth: EthAddr,
    payload: PayloadDesc,
    /// The datagram's UDP checksum (data packets), for the bytes past the window.
    udp_csum: u16,
}

/// Where a fragment sits in the UDP datagram, and its IP framing.
struct Layout {
    /// Ethernet and IP headers (and the IPv6 fragment header).
    head: HeadBuf,
    /// UDP bytes `body_start..body_start + body_len` follow the head.
    body_start: usize,
    body_len: usize,
    udp_csum: u16,
}

/// The UDP or TCP header, up to and with its checksum at least.
const fn l4_header_len(protocol: u8) -> usize {
    match protocol {
        17 => 8,
        6 => 20,
        _ => 0,
    }
}

fn min_header_len(bytes: &[u8]) -> usize {
    if bytes.len() < 14 {
        return bytes.len();
    }
    let eth = if bytes.len() >= 18 && bytes[12..14] == [0x81, 0x00] {
        18
    } else {
        14
    };
    let et = be16(bytes, eth - 2);
    let hdr = match et {
        ETH_IPV4 if bytes.len() >= eth + 20 => {
            let ihl = ((bytes[eth] & 0x0f) as usize * 4).max(20);
            let frag0 = be16(bytes, eth + 6) & 0x1fff == 0;
            let l4 = if frag0 {
                l4_header_len(bytes[eth + 9])
            } else {
                0
            };
            eth + ihl + l4
        }
        ETH_IPV6 if bytes.len() >= eth + 40 => match bytes[eth + 6] {
            44 if bytes.len() >= eth + 48 => {
                let first = be16(bytes, eth + 42) & 0xfff8 == 0;
                let l4 = if first {
                    l4_header_len(bytes[eth + 40])
                } else {
                    0
                };
                eth + 48 + l4
            }
            protocol => eth + 40 + l4_header_len(protocol),
        },
        _ => eth,
    };
    hdr.min(bytes.len())
}

fn parse_eth_addr(bytes: &[u8]) -> EthAddr {
    match (bytes.get(0..6), bytes.get(6..12)) {
        (Some(dst), Some(src)) => {
            let tagged = bytes.get(12..14) == Some(&[0x81, 0x00][..]) && bytes.len() >= 16;
            let tag = tagged.then(|| {
                let tci = be16(bytes, 14);
                ((tci >> 13) as u8, tci & 0x0fff)
            });
            EthAddr {
                dst: dst.try_into().unwrap(),
                src: src.try_into().unwrap(),
                tag,
            }
        }
        _ => EthAddr {
            dst: [0; 6],
            src: [0; 6],
            tag: None,
        },
    }
}

impl Packet {
    /// Fragment `frag` of datagram `d`, padded to `wire_len` bytes (the simulator's frame bytes
    /// minus the FCS), keeping the first `depth` bytes. Headers present in the fragment are
    /// always kept: Ethernet (and tag), IP, the IPv6 fragment header and, on fragment 0, UDP.
    pub fn data(
        eth: EthAddr,
        d: &Datagram,
        mtu: u32,
        frag: usize,
        wire_len: usize,
        depth: usize,
    ) -> Packet {
        Self::data_with_checksum(eth, d, mtu, frag, wire_len, depth, udp_checksum(d))
    }

    /// [`Packet::data`] with the datagram's UDP checksum given ([`udp_checksum`]), so the
    /// fragments of one datagram compute it once.
    pub fn data_with_checksum(
        eth: EthAddr,
        d: &Datagram,
        mtu: u32,
        frag: usize,
        wire_len: usize,
        depth: usize,
        udp_csum: u16,
    ) -> Packet {
        let layout = layout(&eth, d, mtu, frag, udp_csum);
        let hdr = layout.head.len() + if layout.body_start == 0 { 8 } else { 0 };
        let full = (layout.head.len() + layout.body_len).max(wire_len);
        let n = depth.max(hdr).min(full);
        let window = render(&layout, d, n);
        Packet {
            window,
            wire_len: full,
            eth,
            payload: PayloadDesc::Data {
                d: *d,
                mtu,
                frag,
                tail_start: n,
            },
            udp_csum,
        }
    }

    /// A packet whose whole frame is kept (its window is the frame).
    pub fn whole(bytes: Vec<u8>) -> Packet {
        let eth = parse_eth_addr(&bytes);
        let wire_len = bytes.len();
        Packet {
            wire_len,
            window: Window::from_vec(bytes),
            eth,
            payload: PayloadDesc::Whole,
            udp_csum: 0,
        }
    }

    /// Build a packet backed by a zero-copy range of an external shared [`PayloadBuf`].
    /// Only the leading header overlay (at least `depth` or the detected L2-L4 headers) is
    /// copied into the editable window; the original `Arc<PayloadBuf>` stays alive until drop.
    pub fn from_shared(
        buf: Arc<PayloadBuf>,
        range: Range<usize>,
        depth: usize,
    ) -> Result<Packet, String> {
        if range.start > range.end || range.end > buf.len() {
            return Err(format!(
                "packet range {}..{} out of bounds for buffer length {}",
                range.start,
                range.end,
                buf.len()
            ));
        }
        let slice = &buf.as_slice()[range.clone()];
        let total = slice.len();
        let head_len = depth.max(min_header_len(slice)).min(total);
        let eth = parse_eth_addr(slice);
        let window = Window::from_slice(&slice[..head_len]);
        let tail = PayloadSlice::new(buf, range.start + head_len..range.end)?;
        Ok(Packet {
            window,
            wire_len: total,
            eth,
            payload: PayloadDesc::Shared(tail),
            udp_csum: 0,
        })
    }

    /// Convenience wrapper around [`Packet::from_shared`] for an unpooled external buffer.
    pub fn from_external(bytes: Vec<u8>, depth: usize) -> Packet {
        let len = bytes.len();
        Self::from_shared(PayloadBuf::new(bytes), 0..len, depth).expect("full buffer range")
    }

    /// The eagerly stored leading bytes of the frame.
    pub fn window(&self) -> &[u8] {
        &self.window
    }

    /// Frame length without FCS, after padding.
    pub fn wire_len(&self) -> usize {
        self.wire_len
    }

    /// Zero-copy view of the immutable tail bytes for [`PayloadDesc::Shared`] packets.
    fn payload_slice(&self) -> Option<&PayloadSlice> {
        match &self.payload {
            PayloadDesc::Shared(s) => Some(s),
            _ => None,
        }
    }

    /// Underlying shared external buffer, if this packet is backed by one.
    pub fn payload_buf(&self) -> Option<&Arc<PayloadBuf>> {
        self.payload_slice().map(PayloadSlice::buf)
    }

    /// Contiguous `(header_overlay, tail)` slices when no lazy regeneration is required.
    pub fn segments(&self) -> Option<(&[u8], &[u8])> {
        match &self.payload {
            PayloadDesc::Whole => Some((&self.window, &[])),
            PayloadDesc::Shared(s) => Some((&self.window, s.as_slice())),
            PayloadDesc::Data { .. } => None,
        }
    }

    /// The full frame. Only the bytes past the window are generated or concatenated here; the
    /// window (with any edits made through the typed setters) is kept as it is.
    pub fn bytes(&self) -> Vec<u8> {
        match &self.payload {
            PayloadDesc::Whole => {
                let mut out = self.window.to_vec();
                out.resize(self.wire_len, 0);
                out
            }
            PayloadDesc::Shared(tail) => {
                let mut out = Vec::with_capacity(self.wire_len);
                out.extend_from_slice(&self.window);
                let rem = self.wire_len.saturating_sub(out.len());
                let take = rem.min(tail.len());
                out.extend_from_slice(&tail.as_slice()[..take]);
                out.resize(self.wire_len, 0);
                out
            }
            PayloadDesc::Data {
                d,
                mtu,
                frag,
                tail_start,
            } => {
                let l = layout(&self.eth, d, *mtu, *frag, self.udp_csum);
                let tail_needed = self.wire_len.saturating_sub(self.window.len());
                let orig_len = (l.head.len() + l.body_len)
                    .max(*tail_start)
                    .max(tail_start.saturating_add(tail_needed));
                let orig = render(&l, d, orig_len);
                let mut out = Vec::with_capacity(self.wire_len);
                let wlen = self.window.len().min(self.wire_len);
                out.extend_from_slice(&self.window[..wlen]);
                let rem = self.wire_len.saturating_sub(out.len());
                if rem > 0 {
                    let src = &orig[*tail_start..];
                    let take = rem.min(src.len());
                    out.extend_from_slice(&src[..take]);
                    out.resize(self.wire_len, 0);
                }
                out
            }
        }
    }

    /// Offset of the Ethernet payload's ethertype, i.e. the header length (14, or 18 tagged).
    fn eth_len(&self) -> usize {
        if self.window.get(12..14) == Some(&[0x81, 0x00][..]) {
            18
        } else {
            14
        }
    }

    pub fn dst_mac(&self) -> [u8; 6] {
        self.window
            .get(0..6)
            .map_or([0; 6], |b| b.try_into().unwrap())
    }

    pub fn src_mac(&self) -> [u8; 6] {
        self.window
            .get(6..12)
            .map_or([0; 6], |b| b.try_into().unwrap())
    }

    /// `(pcp, vid)` of the 802.1Q tag, `None` when untagged.
    pub fn vlan(&self) -> Option<(u8, u16)> {
        if self.eth_len() != 18 {
            return None;
        }
        let tci = be16(self.window.get(14..16)?, 0);
        Some(((tci >> 13) as u8, tci & 0x0fff))
    }

    /// VID of the 802.1Q tag, `None` when untagged.
    pub fn vlan_id(&self) -> Option<u16> {
        self.vlan().map(|(_, vid)| vid)
    }

    /// Set the tag's PCP (the VID is kept). `false` if the frame is untagged.
    pub fn set_pcp(&mut self, pcp: u8) -> bool {
        if self.eth_len() != 18 || self.window.len() < 16 {
            return false;
        }
        let pcp = pcp & 7;
        self.window[14] = (self.window[14] & 0x1f) | (pcp << 5);
        true
    }

    /// Replace an existing 802.1Q VID, preserving PCP and DEI.
    pub fn set_vlan_id(&mut self, vid: u16) -> bool {
        if !is_vlan_tag(vid) || self.eth_len() != 18 || self.window.len() < 18 {
            return false;
        }
        let tci = (be16(&self.window, 14) & 0xf000) | vid;
        self.window[14..16].copy_from_slice(&tci.to_be_bytes());
        true
    }

    /// Insert one 802.1Q tag before the EtherType of an untagged frame without copying the payload.
    pub fn insert_vlan(&mut self, vid: u16, pcp: u8) -> bool {
        if !is_vlan_tag(vid)
            || !is_queue(pcp)
            || self.window.len() < 14
            || matches!(self.ethertype(), 0x8100 | 0x88a8 | 0x9100)
            || self.vlan().is_some()
        {
            return false;
        }
        let [hi, lo] = ((u16::from(pcp) << 13) | vid).to_be_bytes();
        self.window.splice_at_12(0, &[0x81, 0x00, hi, lo]);
        self.wire_len += 4;
        true
    }

    /// Wrap ordinary Ethernet with an outer 802.1ad tag, preserving the original wire frame and
    /// sharing any underlying payload buffer without copying it.
    pub(crate) fn with_service_tag(&self, vid: u16) -> Option<Self> {
        if !is_vlan_id(vid)
            || self.window.len() < 14
            || matches!(self.ethertype(), 0 | 0x8100 | 0x88a8 | 0x9100)
        {
            return None;
        }
        let [hi, lo] = vid.to_be_bytes();
        let mut copy = self.clone();
        copy.window.splice_at_12(0, &[0x88, 0xa8, hi, lo]);
        copy.wire_len += 4;
        Some(copy)
    }

    /// Change one field, and the checksums over it. `false`: the frame does not have it. `pcp` is
    /// the priority of a tag that has to be put in.
    pub fn edit(&mut self, edit: &PacketEdit, pcp: u8) -> bool {
        let ip = self.eth_len();
        let v4 = match self.ethertype() {
            ETH_IPV4 => Some(true),
            ETH_IPV6 => Some(false),
            _ => None,
        };
        let address = |address: &Ip, at_v4: usize, at_v6: usize| match (address.0, v4) {
            (IpAddr::V4(a), Some(true)) => Some((ip + at_v4, a.octets().to_vec())),
            (IpAddr::V6(a), Some(false)) => Some((ip + at_v6, a.octets().to_vec())),
            _ => None,
        };
        let l4_port = |at: usize, port: u16| {
            let (_, l4) = self.l4()?;
            Some((l4 + at, port.to_be_bytes().to_vec()))
        };
        let field = match edit {
            PacketEdit::Vlan(vid) if self.vlan().is_some() => return self.set_vlan_id(*vid),
            PacketEdit::Vlan(vid) => return self.insert_vlan(*vid, pcp),
            PacketEdit::Pcp(pcp) => return self.set_pcp(*pcp),
            PacketEdit::Untag => return self.remove_vlan(),
            PacketEdit::Bytes {
                offset,
                value,
                mask,
            } => return self.write(*offset as usize, value, mask),
            PacketEdit::Dscp(dscp) => {
                let class = dscp << 2;
                return match v4 {
                    Some(true) => self.write(ip + 1, &[class], &[0xfc]),
                    Some(false) => self.write(ip, &[class >> 4, class << 4], &[0x0f, 0xc0]),
                    None => false,
                };
            }
            PacketEdit::DstMac(mac) => Some((0, mac.to_vec())),
            PacketEdit::SrcMac(mac) => Some((6, mac.to_vec())),
            PacketEdit::DstIp(a) => address(a, 16, 24),
            PacketEdit::SrcIp(a) => address(a, 12, 8),
            PacketEdit::DstPort(port) => l4_port(2, *port),
            PacketEdit::SrcPort(port) => l4_port(0, *port),
        };
        field.is_some_and(|(at, value)| self.write(at, &value, &vec![0xff; value.len()]))
    }

    /// The protocol and the place of the UDP or TCP header, if this frame has it: of a datagram in
    /// fragments only the first does.
    fn l4(&self) -> Option<(u8, usize)> {
        let w = &self.window[..];
        let ip = self.eth_len();
        let (protocol, at) = match self.ethertype() {
            ETH_IPV4 => {
                let first = be16(w.get(ip + 6..ip + 8)?, 0) & 0x1fff == 0;
                let header = usize::from(w[ip] & 0x0f) * 4;
                (first.then_some(*w.get(ip + 9)?)?, ip + header)
            }
            ETH_IPV6 if *w.get(ip + 6)? == 44 => {
                let first = be16(w.get(ip + 42..ip + 44)?, 0) & 0xfff8 == 0;
                (first.then_some(w[ip + 40])?, ip + 48)
            }
            ETH_IPV6 => (w[ip + 6], ip + 40),
            _ => return None,
        };
        (matches!(protocol, 6 | 17) && w.len() >= at + 8).then_some((protocol, at))
    }

    /// Set the bits of `mask` at `at` to those of `value`. `false` past the window.
    fn write(&mut self, at: usize, value: &[u8], mask: &[u8]) -> bool {
        let end = at + value.len();
        if value.len() != mask.len() || end > self.window.len() {
            return false;
        }
        let before = self.window.to_vec();
        for ((b, v), m) in self.window[at..end].iter_mut().zip(value).zip(mask) {
            *b = *b & !m | v & m;
        }
        self.correct_checksums(&before);
        true
    }

    /// The checksums of the frame that had `before` in its window.
    fn correct_checksums(&mut self, before: &[u8]) {
        let ip = self.eth_len();
        let v4 = self.ethertype() == ETH_IPV4;
        if v4 && self.window.len() >= ip + 20 {
            let end = ip + usize::from(self.window[ip] & 0x0f) * 4;
            if end >= ip + 20 && end <= self.window.len() && before[ip..end] != self.window[ip..end]
            {
                self.window[ip + 10..ip + 12].fill(0);
                let sum = wire::checksum(&self.window[ip..end], 0);
                self.window[ip + 10..ip + 12].copy_from_slice(&sum.to_be_bytes());
            }
        }
        let Some((protocol, l4)) = self.l4() else {
            return;
        };
        let at = l4 + if protocol == 17 { 6 } else { 16 };
        let field = self.window.get(at..at + 2);
        if field.is_none_or(|sum| protocol == 17 && sum == [0, 0]) {
            return;
        }
        // Without the padding.
        let length = if v4 { ip + 2 } else { ip + 4 };
        let end = ip + usize::from(be16(&self.window, length)) + if v4 { 0 } else { 40 };
        let end = end.min(before.len());
        // RFC 1624: what changed is enough, so the bytes past the window do not matter.
        let addresses = if v4 {
            ip + 12..ip + 20
        } else {
            ip + 8..ip + 40
        };
        let old = u64::from(!be16(&self.window, at));
        // The last byte of a datagram of odd length is a word with a zero, not with the padding.
        let word = |b: &[u8], i: usize| {
            let low = if i + 1 == end { 0 } else { b[i + 1] };
            u64::from(u16::from_be_bytes([b[i], low]))
        };
        let words = addresses.step_by(2).chain((l4..end).step_by(2));
        let sum = words
            .filter(|&i| i != at)
            .map(|i| (word(before, i), word(&self.window, i)))
            .filter(|(old, new)| old != new)
            .map(|(old, new)| (0xffff - old) + new)
            .sum::<u64>();
        if sum == 0 {
            return;
        }
        let new = match !fold(old + sum) {
            0 if protocol == 17 => 0xffff,
            new => new,
        };
        self.window[at..at + 2].copy_from_slice(&new.to_be_bytes());
    }

    /// Strip one 802.1Q tag without copying the payload. Preserves payload bytes and the 60 B minimum.
    pub fn remove_vlan(&mut self) -> bool {
        if self.vlan().is_none()
            || self.window.len() < 18
            || matches!(self.ethertype(), 0x8100 | 0x88a8 | 0x9100)
        {
            return false;
        }
        self.window.splice_at_12(4, &[]);
        let new_len = (self.wire_len.saturating_sub(4)).max(60);
        if self.tail_is_empty() && self.window.len() < new_len {
            self.window.pad_tail_zeros(new_len);
        }
        self.wire_len = new_len;
        true
    }

    /// Replace an optional 802.1Q tag with an 8-byte monitor envelope without copying the payload.
    pub(crate) fn wrap_mirror_envelope(&mut self, prefix: [u8; 6]) -> bool {
        if self.wire_len < 14
            || self.window.len() < 14
            || matches!(self.ethertype(), 0x8100 | 0x88a8 | 0x9100)
        {
            return false;
        }
        let (remove_len, tci) = match self.vlan() {
            Some((_, 0)) => return false,
            Some(_) => (4, [self.window[14], self.window[15]]),
            None => (0, [0, 0]),
        };
        let env = [
            prefix[0], prefix[1], prefix[2], prefix[3], prefix[4], prefix[5], tci[0], tci[1],
        ];
        self.window.splice_at_12(remove_len, &env);
        self.wire_len = self.wire_len + 8 - remove_len;
        true
    }

    /// Strip an 8-byte monitor envelope in place, restoring the original VLAN tag (if non-zero),
    /// and return the normalized control key (bytes with the 4-byte envelope control stripped).
    pub(crate) fn unwrap_mirror_envelope(&mut self, prefix: [u8; 6]) -> Option<Vec<u8>> {
        if self.window.len() < 22 || self.window.get(12..18) != Some(&prefix) {
            return None;
        }
        let tci = [self.window[18], self.window[19]];
        let mut key = Vec::with_capacity(self.window.len());
        key.extend_from_slice(&self.window[..12]);
        key.extend_from_slice(&self.window[16..]);
        if let PayloadDesc::Shared(tail) = &self.payload {
            let take = 4.min(tail.len());
            key.extend_from_slice(&tail.as_slice()[..take]);
        }
        let (removed, insert): (usize, &[u8]) = if u16::from_be_bytes(tci) & 0x0fff == 0 {
            (8, &[])
        } else {
            (4, &[0x81, 0x00, tci[0], tci[1]])
        };
        self.window.splice_at_12(8, insert);
        let new_len = (self.wire_len.saturating_sub(removed)).max(60);
        if self.tail_is_empty() && self.window.len() < new_len {
            self.window.pad_tail_zeros(new_len);
        }
        self.wire_len = new_len;
        Some(key)
    }

    fn tail_is_empty(&self) -> bool {
        match &self.payload {
            PayloadDesc::Whole => true,
            PayloadDesc::Shared(s) => s.is_empty(),
            PayloadDesc::Data {
                d,
                mtu,
                frag,
                tail_start,
            } => {
                let l = layout(&self.eth, d, *mtu, *frag, self.udp_csum);
                l.head.len() + l.body_len <= *tail_start
            }
        }
    }

    /// The ethertype (0 if the window is too short).
    pub fn ethertype(&self) -> u16 {
        let o = self.eth_len();
        self.window
            .get(o - 2..o)
            .map_or(0, |_| be16(&self.window, o - 2))
    }

    /// TCAM-style match: `(window[offset+i] & mask[i]) == (value[i] & mask[i])` for every byte.
    /// `false` if the pattern reaches past the window, or `value` and `mask` differ in length.
    pub fn matches(&self, offset: usize, value: &[u8], mask: &[u8]) -> bool {
        if value.len() != mask.len() {
            return false;
        }
        let Some(end) = offset.checked_add(value.len()) else {
            return false;
        };
        let Some(w) = self.window.get(offset..end) else {
            return false;
        };
        w.iter()
            .zip(value)
            .zip(mask)
            .all(|((b, v), m)| b & m == v & m)
    }
}

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

// ---------------------------------------------------------------------------------------------
// Building a data fragment
// ---------------------------------------------------------------------------------------------

/// Fragment `frag`'s span in the UDP datagram of `udp_len` bytes, as `wire::ip_fragment` cuts it.
fn span(ipv6: bool, udp_len: usize, mtu: u32, frag: usize) -> (usize, usize) {
    let ip_hdr = if ipv6 { 40 } else { 20 };
    let fh = if ipv6 { 8 } else { 0 };
    let mtu = mtu as usize;
    if ip_hdr + udp_len <= mtu {
        return (0, udp_len);
    }
    let per = (mtu - ip_hdr - fh) / 8 * 8;
    let start = (frag * per).min(udp_len);
    (start, (start + per).min(udp_len))
}

fn layout(eth: &EthAddr, d: &Datagram, mtu: u32, frag: usize, udp_csum: u16) -> Layout {
    let udp_len = 8 + d.payload as usize;
    let (start, end) = span(d.ipv6, udp_len, mtu, frag);
    let fragmented = end - start < udp_len;
    let more = end < udp_len;
    let body_len = end - start;
    let ethertype = if d.ipv6 { ETH_IPV6 } else { ETH_IPV4 };
    let mut head = HeadBuf::default();
    head.extend_from_slice(&eth.dst);
    head.extend_from_slice(&eth.src);
    if let Some((pcp, vid)) = eth.tag {
        head.extend_from_slice(&0x8100u16.to_be_bytes());
        head.extend_from_slice(&((((pcp as u16) & 7) << 13) | (vid & 0x0fff)).to_be_bytes());
    }
    head.extend_from_slice(&ethertype.to_be_bytes());
    if d.ipv6 {
        head.extend_from_slice(&wire::ipv6_first_word(d.dscp));
        let plen = body_len + if fragmented { 8 } else { 0 };
        head.extend_from_slice(&(plen as u16).to_be_bytes());
        head.push(if fragmented { 44 } else { 17 });
        head.push(64);
        head.extend_from_slice(&d.src_ip6);
        head.extend_from_slice(&d.dst_ip6);
        if fragmented {
            head.extend_from_slice(&[17, 0]);
            head.extend_from_slice(&(((start / 8) as u16) << 3 | u16::from(more)).to_be_bytes());
            head.extend_from_slice(&(d.count as u32).to_be_bytes());
        }
    } else {
        let at = head.len();
        head.extend_from_slice(&[0x45, (d.dscp & 0x3f) << 2]);
        head.extend_from_slice(&((20 + body_len) as u16).to_be_bytes());
        head.extend_from_slice(&(d.count as u16).to_be_bytes());
        head.extend_from_slice(&(u16::from(more) << 13 | (start / 8) as u16).to_be_bytes());
        head.extend_from_slice(&[64, 17, 0, 0]);
        head.extend_from_slice(&d.src_ip4);
        head.extend_from_slice(&d.dst_ip4);
        let c = wire::checksum(&head.b[at..at + 20], 0);
        head.b[at + 10..at + 12].copy_from_slice(&c.to_be_bytes());
    }
    Layout {
        head,
        body_start: start,
        body_len,
        udp_csum,
    }
}

/// The first `n` bytes of the frame described by `l`, zero-padded.
fn render(l: &Layout, d: &Datagram, n: usize) -> Window {
    let mut w = Window::zeroed(n);
    let buf: &mut [u8] = &mut w;
    let ht = l.head.len().min(n);
    buf[..ht].copy_from_slice(&l.head.b[..ht]);
    let bt = (n - ht).min(l.body_len);
    fill_udp(&mut buf[ht..ht + bt], d, l.body_start, l.udp_csum);
    w
}

/// `FILL[i] = i % 251`, long enough that any 251-byte run of the fill is one slice.
static FILL: [u8; 502] = {
    let mut t = [0u8; 502];
    let mut i = 0;
    while i < 502 {
        t[i] = (i % 251) as u8;
        i += 1;
    }
    t
};

/// Write UDP datagram bytes `start..start + dst.len()` (UDP offsets) into `dst`.
fn fill_udp(dst: &mut [u8], d: &Datagram, start: usize, csum: u16) {
    let header = udp_header(d, csum);
    let meta = meta(d);
    let mlen = (d.payload as usize).min(24);
    let mut k = 0;
    let mut j = start;
    while k < dst.len() && j < 8 {
        dst[k] = header[j];
        k += 1;
        j += 1;
    }
    while k < dst.len() && j - 8 < mlen {
        dst[k] = meta[j - 8];
        k += 1;
        j += 1;
    }
    if k < dst.len() {
        // The fill `(i % 251)` for payload index i = j - 8, copied from a table in slices.
        let mut v = (j - 8) % 251;
        for chunk in dst[k..].chunks_mut(251) {
            chunk.copy_from_slice(&FILL[v..v + chunk.len()]);
            v = (v + chunk.len()) % 251;
        }
    }
}

/// The metadata: the first 24 payload bytes (release s, release us, count, stream, frame,
/// dgram; big-endian u32s), as `wire::udp_datagram` writes them.
fn meta(d: &Datagram) -> [u8; 24] {
    let mut m = [0u8; 24];
    m[0..4].copy_from_slice(&((d.release_ns / 1_000_000_000) as u32).to_be_bytes());
    m[4..8].copy_from_slice(&(((d.release_ns % 1_000_000_000) / 1000) as u32).to_be_bytes());
    m[8..12].copy_from_slice(&(d.count as u32).to_be_bytes());
    m[12..16].copy_from_slice(&d.stream.to_be_bytes());
    m[16..20].copy_from_slice(&d.frame.to_be_bytes());
    m[20..24].copy_from_slice(&d.dgram.to_be_bytes());
    m
}

fn udp_header(d: &Datagram, csum: u16) -> [u8; 8] {
    let len = (8 + d.payload) as u16;
    let mut h = [0u8; 8];
    h[0..2].copy_from_slice(&(wire::UDP_SRC_BASE.wrapping_add(d.stream as u16)).to_be_bytes());
    h[2..4].copy_from_slice(&d.udp_dst().to_be_bytes());
    h[4..6].copy_from_slice(&len.to_be_bytes());
    h[6..8].copy_from_slice(&csum.to_be_bytes());
    h
}

// ---------------------------------------------------------------------------------------------
// The UDP checksum without the payload
// ---------------------------------------------------------------------------------------------

fn fold(mut s: u64) -> u16 {
    while s >> 16 != 0 {
        s = (s & 0xffff) + (s >> 16);
    }
    s as u16
}

fn sum_words(data: &[u8]) -> u64 {
    data.chunks(2)
        .map(|c| u64::from(c[0]) << 8 | u64::from(*c.get(1).unwrap_or(&0)))
        .sum()
}

/// Word `T(r)` of the fill for payload indices `i` with `i / 2 = m`, `m % 251 = r`: the fill
/// byte `i % 251` followed by `(i + 1) % 251`, with `i = 2m`.
fn fill_pair(r: usize) -> u64 {
    let (a, b) = ((2 * r) % 251, (2 * r + 1) % 251);
    ((a as u64) << 8) | b as u64
}

/// Prefix sums of [`fill_pair`] over one period: `table[k] = sum of fill_pair(r) for r < k`.
fn fill_table() -> &'static [u64; 252] {
    static TABLE: OnceLock<[u64; 252]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0u64; 252];
        for r in 0..251 {
            t[r + 1] = t[r] + fill_pair(r);
        }
        t
    })
}

/// Sum of the fill pairs for `m` in `0..m_end` (pairs of payload indices `2m, 2m + 1`).
fn fill_prefix(m_end: usize) -> u64 {
    let t = fill_table();
    (m_end / 251) as u64 * t[251] + t[m_end % 251]
}

/// Word sum of the fill bytes (payload indices `24..payload`, always starting on a word), as
/// the UDP checksum reads them: pairs at even indices, a lone last byte padded with zero.
fn fill_words(payload: usize) -> u64 {
    if payload <= 24 {
        return 0;
    }
    // Full pairs: m in 12..(payload / 2), i.e. both bytes below `payload`.
    let mut s = fill_prefix(payload / 2) - fill_prefix(12);
    if payload % 2 == 1 {
        s += (((payload - 1) % 251) as u64) << 8;
    }
    s
}

/// The UDP checksum of datagram `d` (0 replaced by 0xffff), computed without building the
/// payload: header, metadata and fill words, plus the pseudo-header. Equal to the checksum
/// field of `wire::udp_datagram(d)`.
pub fn udp_checksum(d: &Datagram) -> u16 {
    let len = 8 + d.payload as u64;
    let mut s = if d.ipv6 {
        sum_words(&d.src_ip6) + sum_words(&d.dst_ip6)
    } else {
        sum_words(&d.src_ip4) + sum_words(&d.dst_ip4)
    };
    s += 17 + len;
    // UDP header with a zero checksum field: its words are the ports and the length.
    s += u64::from(wire::UDP_SRC_BASE.wrapping_add(d.stream as u16));
    s += u64::from(d.udp_dst());
    s += len;
    let m = meta(d);
    s += sum_words(&m[..(d.payload as usize).min(24)]);
    s += fill_words(d.payload as usize);
    let c = !fold(s);
    if c == 0 {
        0xffff
    } else {
        c
    }
}

/// Ethernet + VLAN + IPv6 + fragment header is at most 70 bytes: built on the stack.
struct HeadBuf {
    b: [u8; 80],
    n: usize,
}

impl Default for HeadBuf {
    fn default() -> Self {
        Self { b: [0; 80], n: 0 }
    }
}

impl HeadBuf {
    fn extend_from_slice(&mut self, x: &[u8]) {
        self.b[self.n..self.n + x.len()].copy_from_slice(x);
        self.n += x.len();
    }
    fn push(&mut self, v: u8) {
        self.b[self.n] = v;
        self.n += 1;
    }
    fn len(&self) -> usize {
        self.n
    }
}

/// A packet's header window with [`HEADROOM`] leading bytes so header pushes/pops shift at most
/// 12 bytes in place without allocating or cloning an attached payload buffer.
#[derive(Debug, Clone)]
enum Window {
    Inline {
        b: [u8; HEADROOM + DEFAULT_WINDOW],
        start: u8,
        len: u8,
    },
    Heap {
        b: Vec<u8>,
        start: usize,
        len: usize,
    },
}

impl PartialEq for Window {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Window {
    fn zeroed(n: usize) -> Self {
        if n <= DEFAULT_WINDOW && n <= u8::MAX as usize {
            Window::Inline {
                b: [0; HEADROOM + DEFAULT_WINDOW],
                start: HEADROOM as u8,
                len: n as u8,
            }
        } else {
            Window::Heap {
                b: vec![0; HEADROOM + n],
                start: HEADROOM,
                len: n,
            }
        }
    }

    fn from_slice(src: &[u8]) -> Self {
        let n = src.len();
        if n <= DEFAULT_WINDOW && n <= u8::MAX as usize {
            let mut b = [0; HEADROOM + DEFAULT_WINDOW];
            b[HEADROOM..HEADROOM + n].copy_from_slice(src);
            Window::Inline {
                b,
                start: HEADROOM as u8,
                len: n as u8,
            }
        } else {
            let mut b = Vec::with_capacity(HEADROOM + n);
            b.resize(HEADROOM, 0);
            b.extend_from_slice(src);
            Window::Heap {
                b,
                start: HEADROOM,
                len: n,
            }
        }
    }

    fn from_vec(bytes: Vec<u8>) -> Self {
        if bytes.len() <= DEFAULT_WINDOW {
            Self::from_slice(&bytes)
        } else {
            let len = bytes.len();
            Window::Heap {
                b: bytes,
                start: 0,
                len,
            }
        }
    }

    /// Replace `remove_len` bytes at offset 12 with `insert`, using leading headroom to avoid
    /// allocation on grows and shifting the 12-byte MAC prefix right on shrinks.
    fn splice_at_12(&mut self, remove_len: usize, insert: &[u8]) {
        let cur_len = self.len();
        debug_assert!(cur_len >= 12 + remove_len);
        let grow = insert.len() as isize - remove_len as isize;
        match self {
            Window::Inline { b, start, len } => {
                let s = *start as usize;
                let l = *len as usize;
                if grow > 0 {
                    let delta = grow as usize;
                    if s >= delta && l + delta <= u8::MAX as usize {
                        let new_s = s - delta;
                        b.copy_within(s..s + 12, new_s);
                        b[new_s + 12..new_s + 12 + insert.len()].copy_from_slice(insert);
                        *start = new_s as u8;
                        *len = (l + delta) as u8;
                        return;
                    }
                    let new_len = l + delta;
                    let mut v = Vec::with_capacity(HEADROOM + new_len);
                    v.resize(HEADROOM, 0);
                    v.extend_from_slice(&b[s..s + 12]);
                    v.extend_from_slice(insert);
                    v.extend_from_slice(&b[s + 12 + remove_len..s + l]);
                    *self = Window::Heap {
                        b: v,
                        start: HEADROOM,
                        len: new_len,
                    };
                } else if grow == 0 {
                    b[s + 12..s + 12 + insert.len()].copy_from_slice(insert);
                } else {
                    let shrink = (-grow) as usize;
                    let new_s = s + shrink;
                    b.copy_within(s..s + 12, new_s);
                    if !insert.is_empty() {
                        b[new_s + 12..new_s + 12 + insert.len()].copy_from_slice(insert);
                    }
                    *start = new_s as u8;
                    *len = (l - shrink) as u8;
                }
            }
            Window::Heap { b, start, len } => {
                let s = *start;
                let l = *len;
                if grow > 0 {
                    let delta = grow as usize;
                    if s >= delta {
                        let new_s = s - delta;
                        b.copy_within(s..s + 12, new_s);
                        b[new_s + 12..new_s + 12 + insert.len()].copy_from_slice(insert);
                        *start = new_s;
                        *len = l + delta;
                        return;
                    }
                    let new_len = l + delta;
                    let mut v = Vec::with_capacity(HEADROOM + new_len);
                    v.resize(HEADROOM, 0);
                    v.extend_from_slice(&b[s..s + 12]);
                    v.extend_from_slice(insert);
                    v.extend_from_slice(&b[s + 12 + remove_len..s + l]);
                    *b = v;
                    *start = HEADROOM;
                    *len = new_len;
                } else if grow == 0 {
                    b[s + 12..s + 12 + insert.len()].copy_from_slice(insert);
                } else {
                    let shrink = (-grow) as usize;
                    let new_s = s + shrink;
                    b.copy_within(s..s + 12, new_s);
                    if !insert.is_empty() {
                        b[new_s + 12..new_s + 12 + insert.len()].copy_from_slice(insert);
                    }
                    *start = new_s;
                    *len = l - shrink;
                }
            }
        }
    }

    /// Zero-extend the window to at least `min_len` bytes.
    fn pad_tail_zeros(&mut self, min_len: usize) {
        if self.len() >= min_len {
            return;
        }
        match self {
            Window::Inline { b, start, len } => {
                let s = *start as usize;
                let l = *len as usize;
                if s + min_len <= b.len() && min_len <= u8::MAX as usize {
                    b[s + l..s + min_len].fill(0);
                    *len = min_len as u8;
                } else {
                    let mut v = Vec::with_capacity(HEADROOM + min_len);
                    v.resize(HEADROOM, 0);
                    v.extend_from_slice(&b[s..s + l]);
                    v.resize(HEADROOM + min_len, 0);
                    *self = Window::Heap {
                        b: v,
                        start: HEADROOM,
                        len: min_len,
                    };
                }
            }
            Window::Heap { b, start, len } => {
                let need = *start + min_len;
                if b.len() < need {
                    b.resize(need, 0);
                } else {
                    b[*start + *len..need].fill(0);
                }
                *len = min_len;
            }
        }
    }
}

impl std::ops::Deref for Window {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Window::Inline { b, start, len } => {
                let s = *start as usize;
                &b[s..s + *len as usize]
            }
            Window::Heap { b, start, len } => &b[*start..*start + *len],
        }
    }
}

impl std::ops::DerefMut for Window {
    fn deref_mut(&mut self) -> &mut [u8] {
        match self {
            Window::Inline { b, start, len } => {
                let s = *start as usize;
                &mut b[s..s + *len as usize]
            }
            Window::Heap { b, start, len } => &mut b[*start..*start + *len],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headroom_overflow_falls_back_to_heap_preserving_shared_payload() {
        let mut raw = vec![0u8; 1540];
        raw[0..6].copy_from_slice(&[0x01, 0x00, 0x5e, 1, 2, 3]);
        raw[6..12].copy_from_slice(&[0x02, 0, 0, 0, 0, 1]);
        raw[12..14].copy_from_slice(&[0x08, 0x00]);
        for (i, b) in raw[14..].iter_mut().enumerate() {
            *b = i as u8;
        }
        let pool = BufferPool::new(4);
        let mut buf = pool.acquire(raw.len());
        buf.extend_from_slice(&raw);
        let shared = pool.wrap(buf);
        let mut pkt =
            Packet::from_shared(Arc::clone(&shared), 0..raw.len(), DEFAULT_WINDOW).unwrap();
        assert!(matches!(pkt.window, Window::Inline { .. }));
        // Grow by 5 * 4 = 20 B (> HEADROOM = 16 B) to force Inline -> Heap fallback.
        for tag in 1u16..=5 {
            pkt.window.splice_at_12(0, &[0x81, 0x00, 0x00, tag as u8]);
            pkt.wire_len += 4;
            assert!(Arc::ptr_eq(pkt.payload_buf().unwrap(), &shared));
        }
        assert!(matches!(pkt.window, Window::Heap { .. }));
        assert_eq!(pkt.wire_len(), raw.len() + 20);
        let out = pkt.bytes();
        assert_eq!(&out[0..12], &raw[0..12]);
        assert_eq!(&out[32..], &raw[12..]);
        // Trigger a second Heap overflow (> HEADROOM again) and verify it re-allocates cleanly.
        for tag in 6u16..=10 {
            pkt.window.splice_at_12(0, &[0x81, 0x00, 0x00, tag as u8]);
            pkt.wire_len += 4;
            assert!(Arc::ptr_eq(pkt.payload_buf().unwrap(), &shared));
        }
        assert_eq!(pkt.wire_len(), raw.len() + 40);
        let out2 = pkt.bytes();
        assert_eq!(&out2[52..], &raw[12..]);
        drop((pkt, shared));
        assert_eq!(pool.stats().recycled, 1);
    }
}
