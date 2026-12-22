//! Wire bytes of the simulator's frames, built when a frame is captured.
//!
//! The simulator moves symbolic frames (size, priority, route and the protocol values it
//! computes with). This module turns one into the Ethernet bytes it stands for, starting at the
//! destination MAC and excluding the FCS, so a capture can be read by ordinary packet tools:
//!
//! - **Addresses** are derived from model indices: node `n`, port `p` has the locally
//!   administered MAC `02:00:nn:nn:00:pp` (`pp` = p + 1); hosts send data from port 0's MAC.
//!   IPv4 is `10.0.x.y` and IPv6 `fd00::n+1`, from the node index.
//! - **Data** frames are UDP datagrams, fragmented exactly as [`crate::sim::fragment_sizes`]
//!   sizes them (IPv4 offsets, IPv6 fragment header), with valid IPv4 header and UDP checksums.
//!   The UDP payload starts like an iperf3 UDP packet (the sender's UTC send time in seconds and
//!   microseconds, packet count),
//!   followed by the stream, frame and datagram numbers; the rest is a fixed fill pattern.
//! - **gPTP** frames are untagged IEEE 802.1AS-2020 messages (P2P), on the PTP timescale
//!   (`GptpSpec::ptp_epoch_s` + local time): header with majorSdoId 1, domain,
//!   flags, correction field, source port identity, sequence id and log interval; Sync,
//!   Follow_Up with its information TLV (cumulative rate ratio), Pdelay_Req, Pdelay_Resp and
//!   Pdelay_Resp_Follow_Up with their timestamps and requesting port identity.
//!
//! The frame length always equals the simulated size minus the 4-byte FCS (padded to 60).

/// IEEE 802.1AS peer-to-peer multicast address (never forwarded by a bridge).
pub const GPTP_MAC: [u8; 6] = [0x01, 0x80, 0xc2, 0x00, 0x00, 0x0e];
pub const ETH_IPV4: u16 = 0x0800;
pub const ETH_IPV6: u16 = 0x86dd;
pub const ETH_PTP: u16 = 0x88f7;
const ETH_VLAN: u16 = 0x8100;
/// VLAN id of tagged data frames (the model has no VLAN ids yet; PCP is what it uses).
pub const DATA_VID: u16 = 1;
/// UDP ports: the talker sends from 49152 + stream to 5001 + stream.
pub const UDP_SRC_BASE: u16 = 49152;
pub const UDP_DST_BASE: u16 = 5001;

/// MAC of port `port` of node `node`.
pub fn port_mac(node: usize, port: usize) -> [u8; 6] {
    let (n, p) = (node as u16, (port + 1) as u16);
    [0x02, 0x00, (n >> 8) as u8, n as u8, (p >> 8) as u8, p as u8]
}

/// gPTP clockIdentity of a node: its port-0 MAC as EUI-64 (`ff:fe` in the middle).
pub fn clock_identity(node: usize) -> [u8; 8] {
    let m = port_mac(node, 0);
    [m[0], m[1], m[2], 0xff, 0xfe, m[3], m[4], m[5]]
}

pub fn ipv4_of(node: usize) -> [u8; 4] {
    let n = node as u32 + 1;
    [10, 0, (n >> 8) as u8, n as u8]
}

pub fn ipv6_of(node: usize) -> [u8; 16] {
    let mut a = [0u8; 16];
    a[0] = 0xfd;
    let n = node as u32 + 1;
    a[12..16].copy_from_slice(&n.to_be_bytes());
    a
}

/// IPv4 address of multicast group `g`: `239.1.x.y` (administratively scoped), y = g + 1.
pub fn group_ipv4(g: usize) -> [u8; 4] {
    let n = g as u32 + 1;
    [239, 1, (n >> 8) as u8, n as u8]
}

/// IPv6 address of multicast group `g`: `ff3e::8000:(g+1)` (global scope, transient).
pub fn group_ipv6(g: usize) -> [u8; 16] {
    let mut a = [0u8; 16];
    a[0] = 0xff;
    a[1] = 0x3e;
    a[12] = 0x80;
    a[14..16].copy_from_slice(&((g as u16).wrapping_add(1)).to_be_bytes());
    a
}

/// MAC of multicast group `g`: `01:00:5e` + the low 23 bits of its IPv4 address, or `33:33` +
/// the low 32 bits of its IPv6 address (RFC 1112, RFC 2464). Bridges forward on this address.
pub fn group_mac(g: usize, ipv6: bool) -> [u8; 6] {
    if ipv6 {
        let a = group_ipv6(g);
        [0x33, 0x33, a[12], a[13], a[14], a[15]]
    } else {
        let a = group_ipv4(g);
        [0x01, 0x00, 0x5e, a[1] & 0x7f, a[2], a[3]]
    }
}

/// Ethernet header (and an 802.1Q tag when `tag` is `Some((pcp, vid))`).
pub fn eth_header(dst: [u8; 6], src: [u8; 6], tag: Option<(u8, u16)>, ethertype: u16) -> Vec<u8> {
    let mut b = Vec::with_capacity(18);
    b.extend(dst);
    b.extend(src);
    if let Some((pcp, vid)) = tag {
        b.extend(ETH_VLAN.to_be_bytes());
        b.extend((((pcp as u16 & 7) << 13) | (vid & 0x0fff)).to_be_bytes());
    }
    b.extend(ethertype.to_be_bytes());
    b
}

/// Internet checksum (RFC 1071) over `data`, starting from a partial `sum`.
pub fn checksum(data: &[u8], mut sum: u32) -> u16 {
    for c in data.chunks(2) {
        sum += u32::from(c[0]) << 8 | u32::from(*c.get(1).unwrap_or(&0));
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn sum_words(data: &[u8]) -> u32 {
    data.chunks(2)
        .map(|c| u32::from(c[0]) << 8 | u32::from(*c.get(1).unwrap_or(&0)))
        .sum()
}

/// What a data datagram carries, for its UDP payload and addresses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Datagram {
    pub stream: u32,
    pub frame: u32,
    pub dgram: u32,
    /// Datagram number over the whole stream (the iperf3 packet count), from 1.
    pub count: u64,
    /// The sender's UTC clock when it released the datagram (ns since 1970).
    pub release_ns: u64,
    pub payload: u32,
    pub udp_destination_port: Option<u16>,
    pub ipv6: bool,
    pub src_ip4: [u8; 4],
    pub src_ip6: [u8; 16],
    /// Destination addresses (unicast: the listener's; multicast: the group's).
    pub dst_mac: [u8; 6],
    pub dst_ip4: [u8; 4],
    pub dst_ip6: [u8; 16],
    /// DSCP (0..63): the upper six bits of the IPv4 TOS / IPv6 traffic class byte.
    pub dscp: u8,
}

/// The IPv6 header's first four bytes: version 6, traffic class `dscp << 2`, flow label 0.
pub fn ipv6_first_word(dscp: u8) -> [u8; 4] {
    let tc = (dscp & 0x3f) << 2;
    [0x60 | (tc >> 4), (tc & 0x0f) << 4, 0, 0]
}

impl Datagram {
    pub(crate) fn udp_dst(&self) -> u16 {
        self.udp_destination_port
            .unwrap_or_else(|| UDP_DST_BASE.wrapping_add(self.stream as u16))
    }
}

/// The UDP datagram (header + payload) with its checksum.
pub fn udp_datagram(d: &Datagram) -> Vec<u8> {
    let len = 8 + d.payload as usize;
    let mut u = Vec::with_capacity(len);
    u.extend((UDP_SRC_BASE.wrapping_add(d.stream as u16)).to_be_bytes());
    u.extend(d.udp_dst().to_be_bytes());
    u.extend((len as u16).to_be_bytes());
    u.extend([0, 0]);
    let mut p = Vec::with_capacity(d.payload as usize);
    p.extend(((d.release_ns / 1_000_000_000) as u32).to_be_bytes());
    p.extend((((d.release_ns % 1_000_000_000) / 1000) as u32).to_be_bytes());
    p.extend((d.count as u32).to_be_bytes());
    p.extend(d.stream.to_be_bytes());
    p.extend(d.frame.to_be_bytes());
    p.extend(d.dgram.to_be_bytes());
    p.truncate(d.payload as usize);
    let fill = p.len();
    p.extend((fill..d.payload as usize).map(|i| (i % 251) as u8));
    u.extend(p);
    // UDP checksum over the pseudo-header (mandatory for IPv6; used for IPv4 too).
    let pseudo = if d.ipv6 {
        let mut s = sum_words(&d.src_ip6) + sum_words(&d.dst_ip6);
        s += len as u32 + 17;
        s
    } else {
        sum_words(&d.src_ip4) + sum_words(&d.dst_ip4) + 17 + len as u32
    };
    let mut c = checksum(&u, pseudo);
    if c == 0 {
        c = 0xffff;
    }
    u[6..8].copy_from_slice(&c.to_be_bytes());
    u
}

/// The IP packet of fragment `frag` of a datagram, fragmented as [`crate::sim::fragment_sizes`].
pub fn ip_fragment(d: &Datagram, udp: &[u8], mtu: u32, frag: usize) -> Vec<u8> {
    let ident = d.count as u32;
    if d.ipv6 {
        let (src, dst) = (d.src_ip6, d.dst_ip6);
        let whole = 40 + udp.len() as u32 <= mtu;
        let mut b = Vec::with_capacity(mtu as usize);
        let (next, body): (u8, Vec<u8>) = if whole {
            (17, udp.to_vec())
        } else {
            let per = ((mtu - 48) / 8 * 8) as usize;
            let start = frag * per;
            let end = (start + per).min(udp.len());
            let more = end < udp.len();
            let mut fh = vec![17, 0];
            fh.extend((((start / 8) as u16) << 3 | u16::from(more)).to_be_bytes());
            fh.extend(ident.to_be_bytes());
            fh.extend(&udp[start..end]);
            (44, fh)
        };
        b.extend(ipv6_first_word(d.dscp));
        b.extend((body.len() as u16).to_be_bytes());
        b.push(next);
        b.push(64);
        b.extend(src);
        b.extend(dst);
        b.extend(body);
        b
    } else {
        let whole = 20 + udp.len() as u32 <= mtu;
        let per = ((mtu - 20) / 8 * 8) as usize;
        let (start, end) = if whole {
            (0, udp.len())
        } else {
            (frag * per, ((frag + 1) * per).min(udp.len()))
        };
        let more = end < udp.len();
        let total = 20 + end - start;
        let mut h = vec![0x45, (d.dscp & 0x3f) << 2];
        h.extend((total as u16).to_be_bytes());
        h.extend((ident as u16).to_be_bytes());
        h.extend((u16::from(more) << 13 | (start / 8) as u16).to_be_bytes());
        h.extend([64, 17, 0, 0]);
        h.extend(d.src_ip4);
        h.extend(d.dst_ip4);
        let c = checksum(&h, 0);
        h[10..12].copy_from_slice(&c.to_be_bytes());
        h.extend(&udp[start..end]);
        h
    }
}

/// Pad an Ethernet frame (without FCS) to `len` bytes; the simulator's size is authoritative.
pub fn pad_to(mut b: Vec<u8>, len: usize) -> Vec<u8> {
    if b.len() < len {
        b.resize(len, 0);
    }
    b
}

/// One gPTP message, with the values the simulator computes with. Timestamps are the node's
/// local time in ns since simulation start (fractions kept); [`PtpHeader::epoch_s`] places
/// them on the PTP timescale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PtpMsg {
    Sync,
    /// Precise origin timestamp (GM time, ns), correction (ns) and cumulative rate ratio.
    FollowUp {
        origin_ns: f64,
        correction_ns: f64,
        rate_ratio: f64,
        time_base: TimeBase,
    },
    PdelayReq,
    /// Request receipt timestamp t2 (responder time, ns) and the requester's port identity.
    PdelayResp {
        t2_ns: f64,
        requester: ([u8; 8], u16),
    },
    /// Response origin timestamp t3 (responder time, ns) and the requester's port identity.
    PdelayRespFu {
        t3_ns: f64,
        requester: ([u8; 8], u16),
    },
}

/// What a Follow_Up says about jumps of the grandmaster's time (802.1AS 11.4.4.3).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TimeBase {
    /// gmTimeBaseIndicator: counts the jumps.
    pub indicator: u16,
    /// lastGmPhaseChange (ns).
    pub last_phase_change_ns: f64,
}

/// Header values common to a node's gPTP messages.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PtpHeader {
    pub domain: u8,
    /// sourcePortIdentity: clockIdentity and portNumber (from 1).
    pub source: ([u8; 8], u16),
    pub sequence_id: u16,
    /// logSyncInterval for Sync and Follow_Up, logPdelayReqInterval for Pdelay_Req.
    pub log_interval: i8,
    /// PTP (TAI) seconds at simulation time 0.
    pub epoch_s: u64,
}

/// PTP Timestamp (48-bit seconds, 32-bit ns) of local time `ns` on the PTP timescale, and the
/// sub-nanosecond rest, which 802.1AS carries in the correctionField.
fn ptp_timestamp(epoch_s: u64, ns: f64) -> ([u8; 10], f64) {
    let whole = ns.floor();
    let t = (epoch_s as i128 * 1_000_000_000 + whole as i128).max(0) as u128;
    let (s, n) = ((t / 1_000_000_000) as u64, (t % 1_000_000_000) as u32);
    let mut b = [0u8; 10];
    b[..6].copy_from_slice(&s.to_be_bytes()[2..]);
    b[6..].copy_from_slice(&n.to_be_bytes());
    (b, ns - whole)
}

/// The 802.1AS-2020 message (PTP header and body), without Ethernet framing.
///
/// Header: majorSdoId 1 (gPTP), versionPTP 2.1, minorSdoId 0, flags twoStepFlag (Sync,
/// Pdelay_Resp) and ptpTimescale, correctionField in 2^-16 ns, controlField as IEEE 1588,
/// logMessageInterval 0x7F on Pdelay_Resp and Pdelay_Resp_Follow_Up. Timestamps are whole
/// nanoseconds; their fraction is added to the correctionField (802.1AS 11.4.4.2, 11.4.6.2).
pub fn ptp_message(msg: &PtpMsg, h: &PtpHeader) -> Vec<u8> {
    let (mtype, control, len, two_step) = match msg {
        PtpMsg::Sync => (0x0, 0u8, 44u16, true),
        PtpMsg::FollowUp { .. } => (0x8, 2, 76, false),
        PtpMsg::PdelayReq => (0x2, 5, 54, false),
        PtpMsg::PdelayResp { .. } => (0x3, 5, 54, true),
        PtpMsg::PdelayRespFu { .. } => (0xa, 5, 54, false),
    };
    let (ts, frac) = match msg {
        PtpMsg::FollowUp { origin_ns: t, .. }
        | PtpMsg::PdelayResp { t2_ns: t, .. }
        | PtpMsg::PdelayRespFu { t3_ns: t, .. } => ptp_timestamp(h.epoch_s, *t),
        _ => ([0; 10], 0.0),
    };
    let correction_ns = match msg {
        PtpMsg::FollowUp { correction_ns, .. } => correction_ns + frac,
        _ => frac,
    };
    let interval = match msg {
        PtpMsg::PdelayResp { .. } | PtpMsg::PdelayRespFu { .. } => 0x7f,
        _ => h.log_interval as u8,
    };
    let mut b = Vec::with_capacity(len as usize);
    b.push(0x10 | mtype); // majorSdoId 1 (gPTP) | messageType
    b.push(0x12); // minorVersionPTP 1 | versionPTP 2
    b.extend(len.to_be_bytes());
    b.extend([h.domain, 0]); // domainNumber, minorSdoId
    let flags: u16 = 0x0008 | if two_step { 0x0200 } else { 0 }; // ptpTimescale, twoStepFlag
    b.extend(flags.to_be_bytes());
    b.extend(((correction_ns * 65536.0).round() as i64).to_be_bytes());
    b.extend([0; 4]); // messageTypeSpecific
    b.extend(h.source.0);
    b.extend(h.source.1.to_be_bytes());
    b.extend(h.sequence_id.to_be_bytes());
    b.push(control);
    b.push(interval);
    match msg {
        PtpMsg::Sync => b.extend([0; 10]), // two-step: originTimestamp reserved
        PtpMsg::FollowUp {
            rate_ratio,
            time_base,
            ..
        } => {
            b.extend(ts);
            // Follow_Up information TLV (802.1AS 11.4.4.3).
            b.extend(0x0003u16.to_be_bytes()); // ORGANIZATION_EXTENSION
            b.extend(28u16.to_be_bytes());
            b.extend([0x00, 0x80, 0xc2, 0x00, 0x00, 0x01]);
            let csro = ((rate_ratio - 1.0) * 2f64.powi(41)).round() as i32;
            b.extend(csro.to_be_bytes());
            b.extend(time_base.indicator.to_be_bytes());
            // lastGmPhaseChange: ScaledNs, a 96-bit signed count of 2^-16 ns.
            let phase = (time_base.last_phase_change_ns * 65536.0).round() as i128;
            b.extend(&phase.to_be_bytes()[4..]);
            b.extend([0; 4]); // scaledLastGmFreqChange
        }
        PtpMsg::PdelayReq => b.extend([0; 20]),
        PtpMsg::PdelayResp { requester, .. } | PtpMsg::PdelayRespFu { requester, .. } => {
            b.extend(ts);
            b.extend(requester.0);
            b.extend(requester.1.to_be_bytes());
        }
    }
    debug_assert_eq!(b.len(), len as usize);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dgram(payload: u32, ipv6: bool) -> Datagram {
        Datagram {
            stream: 3,
            frame: 7,
            dgram: 2,
            count: 42,
            release_ns: 1_500_000_123,
            payload,
            udp_destination_port: None,
            ipv6,
            src_ip4: ipv4_of(4),
            src_ip6: ipv6_of(4),
            dst_mac: port_mac(9, 0),
            dst_ip4: ipv4_of(9),
            dst_ip6: ipv6_of(9),
            dscp: 0,
        }
    }

    #[test]
    fn checksums_verify_to_zero() {
        let d = dgram(100, false);
        let udp = udp_datagram(&d);
        let ip = ip_fragment(&d, &udp, 1500, 0);
        assert_eq!(checksum(&ip[..20], 0), 0, "IPv4 header checksum");
        let pseudo = sum_words(&ipv4_of(4)) + sum_words(&ipv4_of(9)) + 17 + udp.len() as u32;
        assert_eq!(checksum(&udp, pseudo), 0, "UDP checksum");
        assert_eq!(&udp[8..20], &[0, 0, 0, 1, 0, 7, 0xa1, 0x20, 0, 0, 0, 42]);
    }

    #[test]
    fn fragments_match_the_simulated_sizes_and_reassemble() {
        use crate::sim::fragment_sizes;
        use crate::spec::IpVersion;
        for (ipv6, ver) in [(false, IpVersion::Ipv4), (true, IpVersion::Ipv6)] {
            for payload in [10u32, 1472, 1473, 5000, 64000] {
                let d = dgram(payload, ipv6);
                let udp = udp_datagram(&d);
                let sizes = fragment_sizes(payload, ver, 1500, true);
                let mut joined: Vec<u8> = Vec::new();
                for (f, &size) in sizes.iter().enumerate() {
                    let ip = ip_fragment(&d, &udp, 1500, f);
                    let frame = pad_to(
                        [
                            eth_header(d.dst_mac, port_mac(4, 0), Some((5, DATA_VID)), ETH_IPV4),
                            ip.clone(),
                        ]
                        .concat(),
                        size as usize - 4,
                    );
                    assert_eq!(
                        frame.len(),
                        size as usize - 4,
                        "v6={ipv6} {payload} B frag {f}"
                    );
                    let hl = if ipv6 {
                        if sizes.len() > 1 {
                            48
                        } else {
                            40
                        }
                    } else {
                        20
                    };
                    let body_len = if ipv6 {
                        u16::from_be_bytes([ip[4], ip[5]]) as usize + 40
                    } else {
                        u16::from_be_bytes([ip[2], ip[3]]) as usize
                    };
                    joined.extend(&ip[hl..body_len]);
                }
                assert_eq!(joined, udp, "v6={ipv6} {payload} B");
            }
        }
    }

    #[test]
    fn ptp_messages_have_802_1as_lengths_and_fields() {
        let h = PtpHeader {
            domain: 3,
            source: (clock_identity(2), 1),
            sequence_id: 9,
            log_interval: -3,
            epoch_s: 1_767_225_637,
        };
        let sync = ptp_message(&PtpMsg::Sync, &h);
        assert_eq!((sync.len(), sync[0], sync[1], sync[4]), (44, 0x10, 0x12, 3));
        assert_eq!(&sync[6..8], &[0x02, 0x08]);
        assert_eq!(&sync[20..28], &clock_identity(2));
        assert_eq!(u16::from_be_bytes([sync[30], sync[31]]), 9);
        assert_eq!(sync[33] as i8, -3);
        let fu = ptp_message(
            &PtpMsg::FollowUp {
                origin_ns: 2_000_000_005.25,
                correction_ns: 1.5,
                rate_ratio: 1.0 + 1e-6,
                time_base: TimeBase {
                    indicator: 2,
                    last_phase_change_ns: -1.5,
                },
            },
            &h,
        );
        assert_eq!(
            (fu.len(), fu[0], &fu[6..8]),
            (76, 0x18, &[0x00u8, 0x08][..])
        );
        // 1.5 ns correction + the origin's 0.25 ns fraction, in 2^-16 ns
        assert_eq!(i64::from_be_bytes(fu[8..16].try_into().unwrap()), 114688);
        let secs = 1_767_225_637u64 + 2;
        assert_eq!(&fu[34..40], &secs.to_be_bytes()[2..]);
        assert_eq!(&fu[40..44], &5u32.to_be_bytes());
        assert_eq!(&fu[44..48], &[0, 3, 0, 28]);
        let csro = i32::from_be_bytes(fu[54..58].try_into().unwrap());
        assert_eq!(csro, (1e-6 * 2f64.powi(41)).round() as i32);
        // gmTimeBaseIndicator, then lastGmPhaseChange: -1.5 ns as a signed count of 2^-16 ns.
        assert_eq!(&fu[58..60], &2u16.to_be_bytes());
        let mut phase = [0xffu8; 12];
        phase[4..].copy_from_slice(&(-98304i64).to_be_bytes());
        assert_eq!(&fu[60..72], &phase);
        // A clock that starts behind the epoch reads a little less, never 0.
        let r = ptp_message(
            &PtpMsg::PdelayResp {
                t2_ns: -1.5,
                requester: (clock_identity(1), 2),
            },
            &h,
        );
        assert_eq!(&r[34..40], &(1_767_225_636u64).to_be_bytes()[2..]);
        assert_eq!(&r[40..44], &999_999_998u32.to_be_bytes());
        assert_eq!(i64::from_be_bytes(r[8..16].try_into().unwrap()), 32768); // +0.5 ns
        assert_eq!((r[33], &r[6..8]), (0x7f, &[0x02u8, 0x08][..]));
        for m in [
            PtpMsg::PdelayReq,
            PtpMsg::PdelayRespFu {
                t3_ns: 6.0,
                requester: (clock_identity(1), 2),
            },
        ] {
            assert_eq!(ptp_message(&m, &h).len(), 54);
        }
    }
}
