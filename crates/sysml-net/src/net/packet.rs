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

use std::sync::OnceLock;

use crate::wire::{self, Datagram, ETH_IPV4, ETH_IPV6};

/// Default window length in bytes: enough for L2 (with a tag), IPv6 with its fragment header,
/// and the UDP header, with room for the first bytes of a payload.
pub const DEFAULT_WINDOW: usize = 128;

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
    /// bytes lazily.
    Data { d: Datagram, mtu: u32, frag: usize },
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
            payload: PayloadDesc::Data { d: *d, mtu, frag },
            udp_csum,
        }
    }

    /// A packet whose whole frame is kept (its window is the frame).
    pub fn whole(bytes: Vec<u8>) -> Packet {
        let eth = match (bytes.get(0..6), bytes.get(6..12)) {
            (Some(dst), Some(src)) => {
                let tagged = bytes.get(12..14) == Some(&[0x81, 0x00][..]);
                let tag = tagged.then(|| {
                    let tci = be16(&bytes, 14);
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
        };
        Packet {
            wire_len: bytes.len(),
            window: Window::Heap(bytes),
            eth,
            payload: PayloadDesc::Whole,
            udp_csum: 0,
        }
    }

    /// The eagerly stored leading bytes of the frame.
    pub fn window(&self) -> &[u8] {
        &self.window
    }

    /// Frame length without FCS, after padding.
    pub fn wire_len(&self) -> usize {
        self.wire_len
    }

    /// The full frame. Only the bytes past the window are generated here; the window (with any
    /// edits made through the typed setters) is kept as it is.
    pub fn bytes(&self) -> Vec<u8> {
        match &self.payload {
            PayloadDesc::Whole => self.window.to_vec(),
            PayloadDesc::Data { d, mtu, frag } => {
                let l = layout(&self.eth, d, *mtu, *frag, self.udp_csum);
                let mut out = render(&l, d, self.wire_len).into_vec();
                out[..self.window.len()].copy_from_slice(&self.window);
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
        if self.eth_len() == 18 {
            let tci = be16(&self.window, 14);
            Some(((tci >> 13) as u8, tci & 0x0fff))
        } else {
            None
        }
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
        if let Some((_, vid)) = self.eth.tag {
            self.eth.tag = Some((pcp, vid));
        }
        true
    }

    /// Replace an existing 802.1Q VID, preserving PCP and DEI.
    pub fn set_vlan_id(&mut self, vid: u16) -> bool {
        if vid > 4094 || self.eth_len() != 18 || self.window.len() < 18 {
            return false;
        }
        let tci = (be16(&self.window, 14) & 0xf000) | vid;
        self.window[14..16].copy_from_slice(&tci.to_be_bytes());
        if let Some((pcp, _)) = self.eth.tag {
            self.eth.tag = Some((pcp, vid));
        }
        true
    }

    /// Insert one 802.1Q tag before the EtherType of an untagged frame.
    pub fn insert_vlan(&mut self, vid: u16, pcp: u8) -> bool {
        if vid > 4094
            || pcp > 7
            || self.window.len() < 14
            || matches!(self.ethertype(), 0x8100 | 0x88a8 | 0x9100)
            || self.vlan().is_some()
        {
            return false;
        }
        let mut bytes = self.bytes();
        let [hi, lo] = ((u16::from(pcp) << 13) | vid).to_be_bytes();
        bytes.splice(12..12, [0x81, 0, hi, lo]);
        *self = Self::whole(bytes);
        true
    }

    /// Wrap ordinary Ethernet with an outer 802.1ad tag, preserving the original wire frame.
    pub(crate) fn with_service_tag(&self, vid: u16) -> Option<Self> {
        if !(1..=4094).contains(&vid)
            || self.window.len() < 14
            || matches!(self.ethertype(), 0 | 0x8100 | 0x88a8 | 0x9100)
        {
            return None;
        }
        let mut bytes = self.bytes();
        let [hi, lo] = vid.to_be_bytes();
        bytes.splice(12..12, [0x88, 0xa8, hi, lo]);
        Some(Self::whole(bytes))
    }

    /// Strip one 802.1Q tag. Preserve payload bytes and the Ethernet minimum.
    pub fn remove_vlan(&mut self) -> bool {
        if self.vlan().is_none()
            || self.window.len() < 18
            || matches!(self.ethertype(), 0x8100 | 0x88a8 | 0x9100)
        {
            return false;
        }
        let mut bytes = self.bytes();
        bytes.drain(12..16);
        bytes.resize(bytes.len().max(60), 0);
        *self = Self::whole(bytes);
        true
    }

    /// The ethertype (0 if the window is too short).
    pub fn ethertype(&self) -> u16 {
        let o = self.eth_len();
        self.window
            .get(o - 2..o)
            .map_or(0, |_| be16(&self.window, o - 2))
    }

    /// IPv4 TTL or IPv6 hop limit.
    pub fn ip_ttl(&self) -> Option<u8> {
        let (o, i) = (self.eth_len(), self.ethertype());
        match i {
            ETH_IPV4 => self.window.get(o + 8).copied(),
            ETH_IPV6 => self.window.get(o + 7).copied(),
            _ => None,
        }
    }

    /// Decrement the TTL (IPv4) or hop limit (IPv6) and return the new value. IPv4 also gets a
    /// recomputed header checksum. `None` for a non-IP frame, or a TTL already at 0.
    pub fn decrement_ttl(&mut self) -> Option<u8> {
        let o = self.eth_len();
        match self.ethertype() {
            ETH_IPV4 => {
                let hdr = self.window.get_mut(o..o + 20)?;
                if hdr[8] == 0 {
                    return None;
                }
                hdr[8] -= 1;
                hdr[10..12].copy_from_slice(&[0, 0]);
                let c = wire::checksum(hdr, 0);
                hdr[10..12].copy_from_slice(&c.to_be_bytes());
                Some(hdr[8])
            }
            ETH_IPV6 => {
                let hop = self.window.get_mut(o + 7)?;
                if *hop == 0 {
                    return None;
                }
                *hop -= 1;
                Some(*hop)
            }
            _ => None,
        }
    }

    /// UDP `(src, dst)` ports: only on fragment 0 or an unfragmented datagram.
    pub fn udp_ports(&self) -> Option<(u16, u16)> {
        let o = self.eth_len();
        let w = &self.window;
        let udp = match self.ethertype() {
            ETH_IPV4 => {
                if be16(w, o + 6) & 0x1fff != 0 || *w.get(o + 9)? != 17 {
                    return None;
                }
                o + 20
            }
            ETH_IPV6 => match *w.get(o + 6)? {
                17 => o + 40,
                44 => {
                    if be16(w, o + 42) & 0xfff8 != 0 || *w.get(o + 40)? != 17 {
                        return None;
                    }
                    o + 48
                }
                _ => return None,
            },
            _ => return None,
        };
        w.get(udp..udp + 4)?;
        Some((be16(w, udp), be16(w, udp + 2)))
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

/// A packet's header window: inline up to [`DEFAULT_WINDOW`] bytes (one allocation per packet,
/// the packet's own), on the heap beyond that or for a whole frame.
#[derive(Debug, Clone, PartialEq)]
enum Window {
    Inline { b: [u8; DEFAULT_WINDOW], n: u8 },
    Heap(Vec<u8>),
}

impl Window {
    fn zeroed(n: usize) -> Self {
        if n <= DEFAULT_WINDOW && n <= u8::MAX as usize {
            Window::Inline {
                b: [0; DEFAULT_WINDOW],
                n: n as u8,
            }
        } else {
            Window::Heap(vec![0; n])
        }
    }
}

impl Window {
    fn into_vec(self) -> Vec<u8> {
        match self {
            Window::Heap(v) => v,
            w => w.to_vec(),
        }
    }
}

impl std::ops::Deref for Window {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Window::Inline { b, n } => &b[..*n as usize],
            Window::Heap(v) => v,
        }
    }
}

impl std::ops::DerefMut for Window {
    fn deref_mut(&mut self) -> &mut [u8] {
        match self {
            Window::Inline { b, n } => &mut b[..*n as usize],
            Window::Heap(v) => v,
        }
    }
}
