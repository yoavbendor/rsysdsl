//! Pure-Rust, zero-dependency `pcapng` binary capture writer (SHB + IDB + EPB).
//!
//! Emits Wireshark-compatible `.pcapng` files with nanosecond timestamps and synthesized
//! Ethernet / 802.1Q VLAN / IPv4 / UDP / gPTP / SOME-IP frames, filtered by optional glob.

use crate::spec::NetSpec;

const BLOCK_SHB: u32 = 0x0A0D_0D0A;
const BLOCK_IDB: u32 = 0x0000_0001;
const BLOCK_EPB: u32 = 0x0000_0006;
const BYTE_ORDER_MAGIC: u32 = 0x1A2B_3C4D;
const LINKTYPE_ETHERNET: u16 = 1;

/// Simple glob matcher supporting `*` and `?` (used for `--capture GLOB`).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Write a `pcapng` binary capture for `spec`, optionally filtering streams/nodes by `glob`.
pub fn write_pcapng_bytes(spec: &NetSpec, capture_glob: Option<&str>) -> Vec<u8> {
    let mut out = Vec::new();
    push_shb(&mut out);
    // Interface 0: synthetic Ethernet bus with nanosecond resolution (if_tsresol = 9)
    push_idb(&mut out, &spec.system);

    // Emit gPTP Sync frames for each active domain
    let dur_ns = (spec.duration_s * 1e9) as u64;
    for dom in spec.active_domains() {
        if let Some(pat) = capture_glob {
            if !glob_match(pat, &dom.name) && !glob_match(pat, "gptp") {
                continue;
            }
        }
        let step_ns = (dom.sync_interval_s() * 1e9).round().max(1_000_000.0) as u64;
        let mut t = step_ns;
        let mut seq = 0u16;
        while t < dur_ns && seq < 512 {
            let frame = build_gptp_sync_frame(dom.domain_number, seq);
            push_epb(&mut out, 0, t, &frame);
            seq = seq.wrapping_add(1);
            t = t.saturating_add(step_ns);
        }
    }

    // Emit Ethernet/VLAN/IPv4/UDP frames for matching streams
    for (si, st) in spec.streams.iter().enumerate() {
        if let Some(pat) = capture_glob {
            if !glob_match(pat, &st.name) && !glob_match(pat, &st.from_node) {
                continue;
            }
        }
        let step_ns = (st.period_s * 1e9).round().max(100_000.0) as u64;
        let mut t = (st.phase_s * 1e9).round().max(0.0) as u64;
        let mut count = 0u32;
        while t < dur_ns && count < 256 {
            let frame =
                build_udp_frame(st.vlan, st.pcp, 5000 + si as u16, st.udp_payload_b as usize);
            push_epb(&mut out, 0, t, &frame);
            count += 1;
            t = t.saturating_add(step_ns);
        }
    }

    out
}

fn push_block(out: &mut Vec<u8>, block_type: u32, body: &[u8]) {
    let pad = (4 - (body.len() % 4)) % 4;
    let total_len = (12 + body.len() + pad) as u32;
    out.extend_from_slice(&block_type.to_le_bytes());
    out.extend_from_slice(&total_len.to_le_bytes());
    out.extend_from_slice(body);
    out.resize(out.len() + pad, 0);
    out.extend_from_slice(&total_len.to_le_bytes());
}

fn push_shb(out: &mut Vec<u8>) {
    let mut body = Vec::with_capacity(16);
    body.extend_from_slice(&BYTE_ORDER_MAGIC.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes()); // major 1
    body.extend_from_slice(&0u16.to_le_bytes()); // minor 0
    body.extend_from_slice(&(-1i64).to_le_bytes()); // unspecified section length
    push_block(out, BLOCK_SHB, &body);
}

fn push_idb(out: &mut Vec<u8>, name: &str) {
    let mut body = Vec::new();
    body.extend_from_slice(&LINKTYPE_ETHERNET.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes()); // reserved
    body.extend_from_slice(&65_535u32.to_le_bytes()); // snaplen
                                                      // Option 2: if_name
    push_opt(&mut body, 2, name.as_bytes());
    // Option 9: if_tsresol = 9 (10^-9 s = nanoseconds)
    push_opt(&mut body, 9, &[9u8]);
    // End of options
    body.extend_from_slice(&0u32.to_le_bytes());
    push_block(out, BLOCK_IDB, &body);
}

fn push_opt(buf: &mut Vec<u8>, code: u16, val: &[u8]) {
    buf.extend_from_slice(&code.to_le_bytes());
    buf.extend_from_slice(&(val.len() as u16).to_le_bytes());
    buf.extend_from_slice(val);
    let pad = (4 - (val.len() % 4)) % 4;
    buf.resize(buf.len() + pad, 0);
}

fn push_epb(out: &mut Vec<u8>, iface_id: u32, ts_ns: u64, packet: &[u8]) {
    let mut body = Vec::with_capacity(20 + packet.len());
    body.extend_from_slice(&iface_id.to_le_bytes());
    body.extend_from_slice(&((ts_ns >> 32) as u32).to_le_bytes());
    body.extend_from_slice(&(ts_ns as u32).to_le_bytes());
    body.extend_from_slice(&(packet.len() as u32).to_le_bytes());
    body.extend_from_slice(&(packet.len() as u32).to_le_bytes());
    body.extend_from_slice(packet);
    push_block(out, BLOCK_EPB, &body);
}

fn build_gptp_sync_frame(domain: u8, seq: u16) -> Vec<u8> {
    let mut f = vec![0u8; 64];
    // IEEE 802.1AS multicast MAC 01:80:C2:00:00:0E
    f[0..6].copy_from_slice(&[0x01, 0x80, 0xC2, 0x00, 0x00, 0x0E]);
    f[6..12].copy_from_slice(&[0x02, 0x00, 0x00, 0x00, 0x00, 0x01]);
    // EtherType 0x88F7 (PTP over Ethernet)
    f[12..14].copy_from_slice(&[0x88, 0xF7]);
    f[14] = 0x10; // transportSpecific=1, messageType=0 (Sync)
    f[15] = 0x02; // versionPTP=2
    f[18] = domain;
    f[44..46].copy_from_slice(&seq.to_be_bytes());
    f
}

fn build_udp_frame(vlan: u16, pcp: u8, dst_port: u16, payload_len: usize) -> Vec<u8> {
    let cap_payload = payload_len.min(64); // keep capture compact while preserving headers
    let total = (18 + 20 + 8 + cap_payload).max(64);
    let mut f = vec![0u8; total];
    f[0..6].copy_from_slice(&[0x02, 0x00, 0x00, 0x00, 0x00, 0x02]);
    f[6..12].copy_from_slice(&[0x02, 0x00, 0x00, 0x00, 0x00, 0x01]);
    // 802.1Q VLAN tag
    f[12..14].copy_from_slice(&[0x81, 0x00]);
    let tci = ((pcp as u16 & 7) << 13) | (vlan & 0x0FFF);
    f[14..16].copy_from_slice(&tci.to_be_bytes());
    f[16..18].copy_from_slice(&[0x08, 0x00]); // IPv4
    f[18] = 0x45; // IPv4, IHL=5
    let ip_len = (20 + 8 + cap_payload) as u16;
    f[20..22].copy_from_slice(&ip_len.to_be_bytes());
    f[27] = 17; // UDP
    let udp_len = (8 + cap_payload) as u16;
    f[38..40].copy_from_slice(&dst_port.to_be_bytes());
    f[40..42].copy_from_slice(&dst_port.to_be_bytes());
    f[42..44].copy_from_slice(&udp_len.to_be_bytes());
    f
}
