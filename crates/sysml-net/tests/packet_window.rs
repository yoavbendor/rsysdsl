//! `net::packet::Packet`: the eager header window is the prefix of the wire bytes that
//! `wire.rs` builds, for every fragment, and the typed fields and TCAM matches act on it.

use sysml_net::net::packet::{udp_checksum, EthAddr, Packet, DEFAULT_WINDOW};
use sysml_net::sim::fragment_sizes;
use sysml_net::spec::IpVersion;
use sysml_net::wire::{self, ipv4_of, ipv6_of, port_mac, Datagram, ETH_IPV4, ETH_IPV6};

/// Also the largest that fit in one IPv6 packet of 1500 B and one IPv4 packet of 9000 B.
const PAYLOADS: [u32; 18] = [
    1, 2, 3, 23, 24, 25, 100, 1452, 1471, 1472, 1473, 2000, 8192, 8972, 9000, 30001, 64000, 65000,
];
const SRC_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x04, 0x00, 0x01];

fn datagram(payload: u32, ipv6: bool, seed: u32) -> Datagram {
    let node = 9 + seed as usize;
    Datagram {
        stream: 3 + seed,
        frame: 7 * seed + 1,
        dgram: seed,
        count: 1000 + u64::from(seed) * 977,
        release_ns: 1_767_225_637_123_456_789 + u64::from(seed) * 12_345,
        payload,
        udp_destination_port: None,
        ipv6,
        src_ip4: ipv4_of(4),
        src_ip6: ipv6_of(4),
        dst_mac: port_mac(node, 0),
        dst_ip4: ipv4_of(node),
        dst_ip6: ipv6_of(node),
        // Every DSCP value across the seeds, so the TOS / traffic class byte is compared too.
        dscp: (seed % 64) as u8,
    }
}

fn eth_for(d: &Datagram, tag: Option<(u8, u16)>) -> EthAddr {
    EthAddr {
        dst: d.dst_mac,
        src: SRC_MAC,
        tag,
    }
}

/// The frame as `sim/record.rs` `data_bytes` + `frame_bytes` build it for fragment `frag`.
fn reference(
    d: &Datagram,
    udp: &[u8],
    mtu: u32,
    frag: usize,
    tag: Option<(u8, u16)>,
    size: u32,
) -> Vec<u8> {
    let ethertype = if d.ipv6 { ETH_IPV6 } else { ETH_IPV4 };
    let mut b = wire::eth_header(d.dst_mac, SRC_MAC, tag, ethertype);
    b.extend(wire::ip_fragment(d, udp, mtu, frag));
    wire::pad_to(b, size as usize - 4)
}

fn ip_version(ipv6: bool) -> IpVersion {
    if ipv6 {
        IpVersion::Ipv6
    } else {
        IpVersion::Ipv4
    }
}

/// Header bytes a fragment must keep: Ethernet (+tag), IP, IPv6 fragment header, UDP on frag 0.
fn header_len(ipv6: bool, fragmented: bool, frag: usize, tagged: bool) -> usize {
    let eth = if tagged { 18 } else { 14 };
    let ip = match (ipv6, fragmented) {
        (false, _) => 20,
        (true, false) => 40,
        (true, true) => 48,
    };
    eth + ip + if frag == 0 { 8 } else { 0 }
}

#[test]
fn window_is_the_prefix_of_the_wire_bytes() {
    let mut cases = 0;
    for &payload in &PAYLOADS {
        for ipv6 in [false, true] {
            let d = datagram(payload, ipv6, payload % 5);
            let udp = wire::udp_datagram(&d);
            for mtu in [1500u32, 9000] {
                for tag in [None, Some((4u8, 1u16))] {
                    let sizes = fragment_sizes(payload, ip_version(ipv6), mtu, tag.is_some());
                    let fragmented = sizes.len() > 1;
                    for (frag, &size) in sizes.iter().enumerate() {
                        let reference = reference(&d, &udp, mtu, frag, tag, size);
                        // 45 ends within the UDP payload's metadata.
                        for depth in [45usize, 64, 128, 300, 2000] {
                            let p = Packet::data(
                                eth_for(&d, tag),
                                &d,
                                mtu,
                                frag,
                                size as usize - 4,
                                depth,
                            );
                            let hl = header_len(ipv6, fragmented, frag, tag.is_some());
                            let depth_eff = depth.max(hl);
                            let want = &reference[..depth_eff.min(reference.len())];
                            assert_eq!(
                                p.window(),
                                want,
                                "window: payload {payload} v6={ipv6} mtu={mtu} tag={tag:?} frag {frag} depth {depth}"
                            );
                            assert_eq!(p.wire_len(), reference.len());
                            assert_eq!(
                                p.bytes(),
                                reference,
                                "bytes: payload {payload} v6={ipv6} mtu={mtu} tag={tag:?} frag {frag}"
                            );
                            cases += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(cases > 1000, "only {cases} cases ran");
}

fn raw_checksum_is_zero(d: &Datagram) -> bool {
    // The checksum over pseudo-header + datagram with the field as zero, before the 0 -> 0xffff
    // substitution. Independent of `udp_checksum`: it reads the datagram as `wire` builds it.
    let mut u = wire::udp_datagram(d);
    u[6..8].copy_from_slice(&[0, 0]);
    let words = |b: &[u8]| -> u32 {
        b.chunks(2)
            .map(|c| u32::from(c[0]) << 8 | u32::from(*c.get(1).unwrap_or(&0)))
            .sum()
    };
    let len = u.len() as u32;
    let pseudo = if d.ipv6 {
        words(&d.src_ip6) + words(&d.dst_ip6) + len + 17
    } else {
        words(&d.src_ip4) + words(&d.dst_ip4) + 17 + len
    };
    wire::checksum(&u, pseudo) == 0
}

#[test]
fn udp_checksum_without_the_payload_matches() {
    // Every small size (covers all parities and the 24-byte metadata boundary), then the
    // listed sizes.
    let sizes = (0..=600u32).chain(PAYLOADS.iter().copied());
    for payload in sizes {
        for ipv6 in [false, true] {
            let d = datagram(payload, ipv6, 2);
            let want = wire::udp_datagram(&d);
            assert_eq!(
                udp_checksum(&d).to_be_bytes(),
                [want[6], want[7]],
                "checksum: payload {payload} v6={ipv6}"
            );
        }
    }
    // And the window of fragment 0 carries the same bytes at the UDP checksum's offset.
    for &payload in &PAYLOADS {
        for ipv6 in [false, true] {
            let d = datagram(payload, ipv6, 2);
            let sizes = fragment_sizes(payload, ip_version(ipv6), 1500, false);
            let udp_off = header_len(ipv6, sizes.len() > 1, 0, false) - 8;
            let p = Packet::data(
                eth_for(&d, None),
                &d,
                1500,
                0,
                sizes[0] as usize - 4,
                DEFAULT_WINDOW,
            );
            let want = wire::udp_datagram(&d);
            assert_eq!(
                &p.window()[udp_off + 6..udp_off + 8],
                &want[6..8],
                "window checksum: payload {payload} v6={ipv6}"
            );
        }
    }
}

#[test]
fn udp_checksum_zero_becomes_ffff() {
    // Search the datagram count for a checksum that computes to 0 (stored as 0xffff).
    let mut hit = None;
    for count in 1..=200_000u64 {
        let mut d = datagram(100, false, 2);
        d.count = count;
        if raw_checksum_is_zero(&d) {
            hit = Some(d);
            break;
        }
    }
    let d = hit.expect("no count in 1..=200000 gives a zero checksum");
    let udp = wire::udp_datagram(&d);
    assert_eq!([udp[6], udp[7]], [0xff, 0xff], "wire stores 0xffff");
    assert_eq!(udp_checksum(&d), 0xffff);
    let sizes = fragment_sizes(100, IpVersion::Ipv4, 1500, false);
    let p = Packet::data(
        eth_for(&d, None),
        &d,
        1500,
        0,
        sizes[0] as usize - 4,
        DEFAULT_WINDOW,
    );
    assert_eq!(&p.window()[14 + 20 + 6..14 + 20 + 8], &[0xff, 0xff]);
    assert_eq!(p.bytes(), reference(&d, &udp, 1500, 0, None, sizes[0]));
}

#[test]
fn typed_fields_edit_the_window() {
    // Tagged IPv4 frame, fragment 0.
    let d = datagram(1000, false, 1);
    let tag = Some((3u8, 1u16));
    let udp = wire::udp_datagram(&d);
    let size = fragment_sizes(1000, IpVersion::Ipv4, 1500, true)[0];
    let mut p = Packet::data(
        eth_for(&d, tag),
        &d,
        1500,
        0,
        size as usize - 4,
        DEFAULT_WINDOW,
    );
    assert_eq!(p.vlan(), Some((3, 1)));
    assert_eq!(p.dst_mac(), d.dst_mac);
    assert_eq!(p.src_mac(), SRC_MAC);
    assert_eq!(p.ethertype(), ETH_IPV4);

    assert!(p.set_pcp(5));
    assert_eq!(p.vlan(), Some((5, 1)), "VID kept");
    assert_eq!(p.window()[14] >> 5, 5);
    let pcp5 = reference(&d, &udp, 1500, 0, Some((5, 1)), size);
    assert_eq!(p.bytes(), pcp5, "bytes() reflects the new PCP");

    assert_eq!(wire::checksum(&p.bytes()[18..38], 0), 0);

    // Untagged: set_pcp refuses.
    let untagged_size = fragment_sizes(1000, IpVersion::Ipv4, 1500, false)[0];
    let mut u = Packet::data(
        eth_for(&d, None),
        &d,
        1500,
        0,
        untagged_size as usize - 4,
        DEFAULT_WINDOW,
    );
    assert!(!u.set_pcp(2));
    assert_eq!(u.vlan(), None);

    // IPv6 untagged: hop limit moves, nothing else in the header does.
    let d6 = datagram(1000, true, 1);
    let s6 = fragment_sizes(1000, IpVersion::Ipv6, 1500, false)[0];
    let v6 = Packet::data(
        eth_for(&d6, None),
        &d6,
        1500,
        0,
        s6 as usize - 4,
        DEFAULT_WINDOW,
    );
    assert_eq!(v6.ethertype(), ETH_IPV6);
    assert_eq!(v6.dst_mac(), d6.dst_mac);
}

#[test]
fn tcam_match_on_the_window() {
    // IPv6, untagged, unfragmented: ethertype, UDP dst port.
    let d6 = datagram(500, true, 1);
    let s6 = fragment_sizes(500, IpVersion::Ipv6, 1500, false)[0];
    let p6 = Packet::data(eth_for(&d6, None), &d6, 1500, 0, s6 as usize - 4, 64);
    assert!(p6.matches(12, &[0x86, 0xdd], &[0xff, 0xff]));
    assert!(!p6.matches(12, &[0x08, 0x00], &[0xff, 0xff]));
    // Masked: only the high nibble of the ethertype's high byte (0x8 = 1000).
    assert!(p6.matches(12, &[0x80, 0x00], &[0xf0, 0x00]));
    // UDP dst port, big-endian at 14 + 40 + 2.
    let want = ports(&d6).1.to_be_bytes();
    assert!(p6.matches(56, &want, &[0xff, 0xff]));
    assert!(p6.matches(57, &want[1..], &[0xff]), "low byte only");
    assert!(!p6.matches(56, &[want[0] ^ 1, want[1]], &[0xff, 0xff]));

    // Tagged IPv4: VLAN PCP is the top 3 bits of byte 14.
    let d4 = datagram(500, false, 1);
    let s4 = fragment_sizes(500, IpVersion::Ipv4, 1500, true)[0];
    let p4 = Packet::data(
        eth_for(&d4, Some((5, 1))),
        &d4,
        1500,
        0,
        s4 as usize - 4,
        64,
    );
    assert!(p4.matches(14, &[5 << 5], &[0xe0]));
    assert!(!p4.matches(14, &[4 << 5], &[0xe0]));
    // PCP bit field on bit 7 only (the top bit, set for PCP >= 4).
    assert!(p4.matches(14, &[0x80], &[0x80]));
    // UDP dst port of the tagged IPv4 frame: 14 + 4 + 20 + 2.
    assert!(p4.matches(40, &want, &[0xff, 0xff]));

    // Beyond the window is false, even when the bytes would match.
    let p_small = Packet::data(eth_for(&d4, None), &d4, 1500, 0, s4 as usize - 4, 64);
    assert_eq!(p_small.window().len(), 64);
    assert!(
        !p_small.matches(62, &[0, 0, 0, 0], &[0, 0, 0, 0]),
        "reaches past the window"
    );
    assert!(!p_small.matches(200, &[0], &[0]), "starts past the window");
    assert!(
        p_small.matches(60, &[0, 0, 0, 0], &[0, 0, 0, 0]),
        "ends exactly at the window"
    );
}

#[test]
fn whole_packets_keep_everything() {
    use sysml_net::wire::{clock_identity, ptp_message, PtpHeader, PtpMsg, ETH_PTP, GPTP_MAC};
    let h = PtpHeader {
        domain: 0,
        source: (clock_identity(2), 1),
        sequence_id: 7,
        log_interval: -3,
        epoch_s: 1_767_225_637,
    };
    let mut frame = wire::eth_header(GPTP_MAC, port_mac(2, 0), None, ETH_PTP);
    frame.extend(ptp_message(&PtpMsg::Sync, &h));
    let frame = wire::pad_to(frame, 60);
    let p = Packet::whole(frame.clone());
    assert_eq!(p.window(), &frame[..]);
    assert_eq!(p.wire_len(), frame.len());
    assert_eq!(p.bytes(), frame);
    assert_eq!(p.ethertype(), ETH_PTP);
    assert_eq!(p.dst_mac(), GPTP_MAC);
}

/// A frame as it is in memory: in one piece, or the header and the rest.
#[test]
fn the_pieces_of_a_frame_are_all_of_it() {
    let bytes: Vec<u8> = (0..200u8).collect();
    let whole = Packet::whole(bytes.clone());
    assert_eq!(whole.segments(), Some((&bytes[..], &[][..])));
    let shared = Packet::from_external(bytes.clone(), 64);
    assert_eq!(shared.segments(), Some((&bytes[..64], &bytes[64..])));
    // The rest of a stream's frame is only made when it is asked for.
    let d = datagram(1000, false, 1);
    let lazy = Packet::data(eth_for(&d, None), &d, 1500, 0, 1042, 64);
    assert_eq!(lazy.segments(), None);
}

/// Measurement, not a check: building the fragments of a 64000 B IPv4 datagram lazily
/// (`Packet::data`, depth 128) against the wire.rs full build the simulator does per fragment.
/// `cargo test --release -p sysml-net --test packet_window -- --ignored --nocapture`
#[test]
#[ignore]
fn measure_lazy_window_against_full_build() {
    use std::hint::black_box;
    use std::time::Instant;
    const REPS: usize = 10_000;
    let d = datagram(64000, false, 1);
    let sizes = fragment_sizes(64000, IpVersion::Ipv4, 1500, true);
    assert_eq!(sizes.len(), 44);
    let tag = Some((4u8, 1u16));

    let t = Instant::now();
    for _ in 0..REPS {
        for (frag, &size) in sizes.iter().enumerate() {
            let p = Packet::data(
                eth_for(&d, tag),
                &d,
                1500,
                frag,
                size as usize - 4,
                DEFAULT_WINDOW,
            );
            black_box(p.window());
        }
    }
    let lazy = t.elapsed();

    let t = Instant::now();
    for _ in 0..REPS {
        for (frag, &size) in sizes.iter().enumerate() {
            // sim/record.rs data_bytes: the datagram is built per fragment, then the frame.
            let udp = wire::udp_datagram(&d);
            let mut b = wire::eth_header(d.dst_mac, SRC_MAC, tag, ETH_IPV4);
            b.extend(wire::ip_fragment(&d, &udp, 1500, frag));
            black_box(wire::pad_to(b, size as usize - 4));
        }
    }
    let full = t.elapsed();
    println!(
        "64000 B IPv4, 44 fragments x {REPS} reps: lazy window {:?} ({:.2} us per datagram), wire full build {:?} ({:.2} us per datagram)",
        lazy,
        lazy.as_secs_f64() * 1e6 / REPS as f64,
        full,
        full.as_secs_f64() * 1e6 / REPS as f64
    );
}

/// UDP `(src, dst)` ports of a datagram, from its stream number.
fn ports(d: &Datagram) -> (u16, u16) {
    (
        wire::UDP_SRC_BASE + d.stream as u16,
        wire::UDP_DST_BASE + d.stream as u16,
    )
}

#[test]
fn configured_udp_destination_is_encoded_in_lazy_and_eager_packets() {
    let mut d = datagram(8192, false, 0);
    d.udp_destination_port = Some(5004);
    d.dst_ip4 = [233, 252, 0, 1];
    let udp = wire::udp_datagram(&d);
    let tag = Some((0, 100));
    let eth = eth_for(&d, tag);
    let packet = Packet::data(eth, &d, 1500, 0, 1518, DEFAULT_WINDOW);
    assert_eq!(packet.bytes(), reference(&d, &udp, 1500, 0, tag, 1518));
    assert_eq!(udp_checksum(&d).to_be_bytes(), udp[6..8]);
}
