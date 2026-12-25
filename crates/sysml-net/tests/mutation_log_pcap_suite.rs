//! Comprehensive Mutation, Log & Pcap Verification Test Suite.
//!
//! Systematically mutates settings across a realistic Logger PC + Multi-ECU + MCU + MIPI +
//! Dual-gPTP-Domain + L2-Switch network and inspects Observer logs, RunSummary invariants,
//! and actual PCAPNG wire bytes on every mutation.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use sysml_net::capture::{CaptureRecord, CaptureSink, Direction, PcapNgWriter};
use sysml_net::net::*;
use sysml_net::observe::{EventKind, Observer};
use sysml_net::sim::{
    simulate_with_capture, CaptureRequest, ClockSummary, RunSummary, StreamSummary,
};
use sysml_net::spec::{NetSpec, TraceLevel};
use sysml_net::wire;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<CaptureRecord>>>);

impl CaptureSink for Capture {
    fn record(&mut self, record: &CaptureRecord) -> std::io::Result<()> {
        self.0.lock().unwrap().push(record.clone());
        Ok(())
    }
}

fn fixed_dist(s: f64) -> Dist {
    Dist {
        kind: DistKind::Fixed,
        mean: Seconds(s),
        spread: Seconds(0.0),
        bound: Seconds(0.0),
    }
}

fn port_with_vlans(name: &str, mac: [u8; 6], vlans: Vec<u16>) -> EthPort {
    EthPort {
        name: name.into(),
        mac: Some(mac),
        vlans,
        link_speed_bps: gbps(1.0),
        ..EthPort::default()
    }
}

fn vlan_domain(fid: u16, ports: &[&str]) -> VlanDomain {
    VlanDomain {
        fid,
        ports: ports.iter().map(|&p| p.into()).collect(),
    }
}

fn sync_link(link: &str, master: &str) -> GptpSyncLink {
    GptpSyncLink {
        link: link.into(),
        master: master.into(),
        master_log_pdelay: None,
        slave_log_pdelay: None,
    }
}

fn stream_summary<'a>(s: &'a RunSummary, name: &str) -> &'a StreamSummary {
    s.streams
        .iter()
        .find(|x| x.name == name)
        .unwrap_or_else(|| panic!("missing stream `{name}`"))
}

fn clock_summary<'a>(s: &'a RunSummary, node: &str, domain: Option<&str>) -> &'a ClockSummary {
    s.clocks
        .iter()
        .find(|c| c.node == node && c.domain.as_deref() == domain)
        .unwrap_or_else(|| panic!("missing clock for `{node}` in domain `{domain:?}`"))
}

fn last_obs_by_suffix(obs: &Observer, suffix: &str) -> f64 {
    let id = obs
        .paths()
        .iter()
        .position(|p| p.ends_with(suffix))
        .unwrap_or_else(|| panic!("missing observer state ending with `{suffix}`"));
    obs.get(id as u32)
}

fn run_with_capture(
    spec: NetSpec,
    globs: &[&str],
) -> (RunSummary, Observer, Vec<CaptureRecord>, NetSpec) {
    let cap = Capture::default();
    let req = CaptureRequest {
        ports: globs.iter().map(|s| s.to_string()).collect(),
        sink: Box::new(cap.clone()),
    };
    let (summary, obs, res) = simulate_with_capture(spec.clone(), None, Some(req)).unwrap();
    let res = res.unwrap();
    let records = cap.0.lock().unwrap().clone();
    assert_eq!(res.records as usize, records.len());
    (summary, obs, records, spec)
}

/// Build the expected `(port_capture_path -> allowed tagged VIDs)` map from a `NetSpec`.
fn expected_port_vlans_from_spec(spec: &NetSpec) -> BTreeMap<String, Vec<u16>> {
    let mut map = BTreeMap::new();
    for node in &spec.nodes {
        for port in &node.ports {
            let path = format!("{}.{}.{}", spec.system, node.name, port.name);
            let mut vids = port.vlans.clone();
            if vids.is_empty() {
                vids.push(port.native_vlan);
            }
            if let Some(gv) = port.gptp_vlan {
                if !vids.contains(&gv) {
                    vids.push(gv);
                }
            }
            // If a bridge has L2Forwarding configured, any VLAN admitted on that port is allowed.
            if let Some(l2) = node.bridge.as_ref().and_then(|b| b.l2.as_ref()) {
                for (&vid, dom) in &l2.vlans {
                    if dom.ports.contains(&port.name) && !vids.contains(&vid) {
                        vids.push(vid);
                    }
                }
            }
            map.insert(path, vids);
        }
    }
    map
}

// =================================================================================================
// 1. Reusable Deep Validators
// =================================================================================================

fn assert_summary_and_observer_invariants(
    ctx: &str,
    summary: &RunSummary,
    obs: &Observer,
    spec: &NetSpec,
) {
    // 1a. Zero NaN / Inf across all Observer state values, extremes, change history, and events.
    for (idx, path) in obs.paths().iter().enumerate() {
        let id = idx as u32;
        let val = obs.get(id);
        assert!(
            val.is_finite(),
            "[{ctx}] non-finite observer state `{path}`: {val}"
        );
        if let Some((lo, hi)) = obs.extremes(id) {
            assert!(
                lo.is_finite() && hi.is_finite() && lo <= hi,
                "[{ctx}] invalid extremes on `{path}`: ({lo}, {hi})"
            );
        }
        if let Some(hist) = obs.history(path) {
            let mut prev_t = 0u64;
            for &(t, v) in hist {
                assert!(
                    t >= prev_t,
                    "[{ctx}] backwards observer history timestamp on `{path}`: {t} < {prev_t}"
                );
                assert!(
                    v.is_finite(),
                    "[{ctx}] non-finite history value on `{path}` at t={t}: {v}"
                );
                prev_t = t;
            }
        }
    }
    for (i, ev) in obs.events.iter().enumerate() {
        assert!(
            ev.ts.is_finite(),
            "[{ctx}] non-finite timestamp in observer event #{i}: {ev:?}"
        );
    }

    // 1b. Stream conservation and latency invariants.
    for st in &summary.streams {
        assert_eq!(
            st.frames_delivered + st.frames_lost + st.in_flight_at_end,
            st.frames_released,
            "[{ctx}] stream `{}` frame conservation violated: delivered={} + lost={} + in_flight={} != released={}",
            st.name,
            st.frames_delivered,
            st.frames_lost,
            st.in_flight_at_end,
            st.frames_released
        );
        for (label, v) in [
            ("frame_span_max_s", st.frame_span_max_s),
            ("latency_min_s", st.latency_min_s),
            ("latency_mean_s", st.latency_mean_s),
            ("latency_p99_s", st.latency_p99_s),
            ("latency_max_s", st.latency_max_s),
            ("e2e_mean_s", st.e2e_mean_s),
            ("e2e_max_s", st.e2e_max_s),
        ] {
            if let Some(x) = v {
                assert!(
                    x.is_finite() && x >= 0.0,
                    "[{ctx}] invalid {label} on stream `{}`: {x}",
                    st.name
                );
            }
        }
        if let (Some(e2e_mean), Some(e2e_max)) = (st.e2e_mean_s, st.e2e_max_s) {
            assert!(
                e2e_mean <= e2e_max + 1e-12,
                "[{ctx}] stream `{}` e2e_mean_s ({e2e_mean}) > e2e_max_s ({e2e_max})",
                st.name
            );
        }
        if let (Some(l_min), Some(l_mean), Some(l_p99), Some(l_max)) = (
            st.latency_min_s,
            st.latency_mean_s,
            st.latency_p99_s,
            st.latency_max_s,
        ) {
            assert!(
                l_min <= l_mean + 1e-12 && l_mean <= l_max + 1e-12,
                "[{ctx}] stream `{}` latency ordering violated: min={l_min}, mean={l_mean}, max={l_max}",
                st.name
            );
            assert!(
                l_min <= l_p99 + 1e-12 && l_p99 <= l_max + 1e-12,
                "[{ctx}] stream `{}` p99 ordering violated: min={l_min}, p99={l_p99}, max={l_max}",
                st.name
            );
        }
    }

    // 1c. Clock and cross-domain invariants.
    for c in &summary.clocks {
        assert!(
            c.drift_ppm.is_finite(),
            "[{ctx}] non-finite drift_ppm on clock `{}`: {}",
            c.node,
            c.drift_ppm
        );
        assert!(
            c.max_abs_offset_after_settle_s.is_finite() && c.max_abs_offset_after_settle_s >= 0.0,
            "[{ctx}] invalid max_abs_offset_after_settle_s on `{}`: {}",
            c.node,
            c.max_abs_offset_after_settle_s
        );
        if let Some(ls) = c.last_sync_s {
            assert!(
                ls.is_finite() && ls >= 0.0,
                "[{ctx}] invalid last_sync_s: {ls}"
            );
        }
        if let Some(mld) = c.mean_link_delay_s {
            assert!(
                mld.is_finite() && mld >= 0.0,
                "[{ctx}] invalid mean_link_delay_s on `{}`: {mld}",
                c.node
            );
        }
        if let Some(nrr) = c.neighbor_rate_ratio {
            assert!(
                nrr.is_finite() && nrr > 0.0,
                "[{ctx}] invalid neighbor_rate_ratio on `{}`: {nrr}",
                c.node
            );
        }
    }
    for x in &summary.cross_domain {
        assert!(
            x.max_abs_error_after_settle_s.is_finite() && x.max_abs_error_after_settle_s >= 0.0,
            "[{ctx}] invalid cross_domain max_abs_error_after_settle_s: {x:?}"
        );
        assert!(
            x.last_error_s.is_finite(),
            "[{ctx}] non-finite cross_domain last_error_s: {x:?}"
        );
    }

    // 1d. Port invariants.
    for p in &summary.ports {
        assert!(
            p.speed_bps.is_finite() && p.speed_bps > 0.0,
            "[{ctx}] invalid port speed_bps on `{}`",
            p.path
        );
        assert!(
            p.utilization.is_finite() && p.utilization >= 0.0,
            "[{ctx}] invalid utilization on `{}`: {}",
            p.path,
            p.utilization
        );
        for q in &p.queues {
            assert!(
                q.max_occupancy_b.is_finite() && q.max_occupancy_b >= 0.0,
                "[{ctx}] invalid queue max_occupancy_b on `{}`: {}",
                q.path,
                q.max_occupancy_b
            );
        }
        if let Some(pd) = &p.pdelay {
            assert!(
                pd.mean_link_delay_s.is_finite()
                    && pd.mean_link_delay_s >= 0.0
                    && pd.neighbor_rate_ratio.is_finite()
                    && pd.neighbor_rate_ratio > 0.0,
                "[{ctx}] invalid port pdelay on `{}`: {pd:?}",
                p.path
            );
        }
    }

    // 1e. MIPI conservation & transfer times.
    for m in &summary.mipi_channels {
        assert!(
            m.mean_transfer_s.is_finite() && m.mean_transfer_s >= 0.0,
            "[{ctx}] invalid mean_transfer_s on MIPI `{}`: {}",
            m.name,
            m.mean_transfer_s
        );
        assert!(
            m.frames_received + m.fifo_drops <= m.frames_sent,
            "[{ctx}] MIPI `{}` conservation violated: received={} + fifo_drops={} > sent={}",
            m.name,
            m.frames_received,
            m.fifo_drops,
            m.frames_sent
        );
    }

    // 1f. Pipeline conservation & processing times.
    for p in &summary.pipelines {
        assert!(
            p.mean_processing_s.is_finite() && p.mean_processing_s >= 0.0,
            "[{ctx}] invalid mean_processing_s on pipeline `{}`: {}",
            p.name,
            p.mean_processing_s
        );
        let decimation = spec
            .pipelines
            .iter()
            .find(|sp| sp.name == p.name)
            .map(|sp| sp.decimation as u64)
            .unwrap_or(1)
            .max(1);
        assert!(
            p.emitted <= p.triggered,
            "[{ctx}] pipeline `{}` conservation violated: emitted={} > triggered={}",
            p.name,
            p.emitted,
            p.triggered
        );
        assert!(
            p.emitted <= p.triggered / decimation + 1,
            "[{ctx}] pipeline `{}` decimation conservation violated: emitted={} > triggered={}/decimation={decimation} + 1",
            p.name,
            p.emitted,
            p.triggered
        );
    }

    // 1g. Observer storageDrops parity.
    let obs_storage_drops: u64 = obs
        .paths()
        .iter()
        .enumerate()
        .filter(|(_, p)| p.ends_with(".stack.storageDrops"))
        .map(|(i, _)| obs.get(i as u32) as u64)
        .sum();
    assert_eq!(
        obs_storage_drops, summary.storage_drops,
        "[{ctx}] observer storageDrops ({obs_storage_drops}) != summary.storage_drops ({})",
        summary.storage_drops
    );
}

fn assert_pcapng_and_wire_invariants(
    ctx: &str,
    records: &[CaptureRecord],
    expected_port_vlans: &BTreeMap<String, Vec<u16>>,
    expected_gptp_domains: &[u8],
) {
    // 2a. Write records via PcapNgWriter and parse/verify PCAPNG block framing.
    let mut writer = PcapNgWriter::new(Vec::new()).expect("PcapNgWriter::new");
    for rec in records {
        writer.record(rec).expect("PcapNgWriter::record");
    }
    let pcap_bytes = writer.finish().expect("PcapNgWriter::finish");

    let word = |at: usize| u32::from_le_bytes(pcap_bytes[at..at + 4].try_into().unwrap());
    let mut at = 0usize;
    let mut shb_count = 0usize;
    let mut idb_count = 0usize;
    let mut epb_count = 0usize;
    let mut epb_idx = 0usize;
    let mut if_names: Vec<String> = Vec::new();

    while at < pcap_bytes.len() {
        assert!(
            at + 12 <= pcap_bytes.len(),
            "[{ctx}] truncated PCAPNG block header at offset {at}"
        );
        let kind = word(at);
        let len = word(at + 4) as usize;
        assert!(
            len >= 12 && len.is_multiple_of(4) && at + len <= pcap_bytes.len(),
            "[{ctx}] invalid PCAPNG block len={len} at offset {at} (total={})",
            pcap_bytes.len()
        );
        assert_eq!(
            word(at + len - 4) as usize,
            len,
            "[{ctx}] mismatched PCAPNG trailing block length at offset {at}"
        );
        match kind {
            0x0a0d0d0a => {
                assert_eq!(at, 0, "[{ctx}] SHB must be the first block");
                assert_eq!(
                    word(at + 8),
                    0x1a2b3c4d,
                    "[{ctx}] invalid SHB byte-order magic"
                );
                shb_count += 1;
            }
            0x00000001 => {
                idb_count += 1;
                let link_type = u16::from_le_bytes(pcap_bytes[at + 8..at + 10].try_into().unwrap());
                assert_eq!(link_type, 1, "[{ctx}] IDB must be LINKTYPE_ETHERNET");
                // Parse options starting at at + 16 to extract if_name (opt code 2).
                let mut opt_at = at + 16;
                let mut port_name = None;
                while opt_at + 4 <= at + len - 4 {
                    let code =
                        u16::from_le_bytes(pcap_bytes[opt_at..opt_at + 2].try_into().unwrap());
                    let olen =
                        u16::from_le_bytes(pcap_bytes[opt_at + 2..opt_at + 4].try_into().unwrap())
                            as usize;
                    opt_at += 4;
                    if code == 0 {
                        break;
                    }
                    assert!(opt_at + olen <= at + len - 4);
                    if code == 2 {
                        port_name = Some(
                            String::from_utf8(pcap_bytes[opt_at..opt_at + olen].to_vec())
                                .expect("valid utf8 port name"),
                        );
                    }
                    let padded = (olen + 3) & !3;
                    opt_at += padded;
                }
                if_names.push(port_name.expect("IDB missing if_name option"));
            }
            0x00000006 => {
                let rec = &records[epb_idx];
                let if_id = word(at + 8) as usize;
                assert_eq!(
                    if_names[if_id], rec.port,
                    "[{ctx}] EPB #{epb_idx} interface mismatch"
                );
                let ts_hi = word(at + 12) as u64;
                let ts_lo = word(at + 16) as u64;
                let ts = (ts_hi << 32) | ts_lo;
                assert_eq!(ts, rec.time.0, "[{ctx}] EPB #{epb_idx} timestamp mismatch");
                let cap_len = word(at + 20) as usize;
                let orig_len = word(at + 24) as usize;
                assert_eq!(cap_len, rec.packet.captured_len());
                assert_eq!(orig_len, rec.packet.original_len() as usize);
                assert_eq!(
                    &pcap_bytes[at + 28..at + 28 + cap_len],
                    rec.packet.bytes(),
                    "[{ctx}] EPB #{epb_idx} wire bytes mismatch"
                );
                epb_idx += 1;
                epb_count += 1;
            }
            other => panic!("[{ctx}] unexpected PCAPNG block type {other:#010x}"),
        }
        at += len;
    }
    assert_eq!(shb_count, 1, "[{ctx}] expected exactly 1 SHB");
    if !records.is_empty() {
        assert!(idb_count >= 1, "[{ctx}] expected >= 1 IDB");
    }
    assert_eq!(
        epb_count,
        records.len(),
        "[{ctx}] EPB packet count mismatch"
    );

    // 2b. Per-frame wire protocol validation.
    let mut last_ts: HashMap<(String, bool), u64> = HashMap::new();
    let mut last_ptp_seq: HashMap<(String, bool, u8, u8), u16> = HashMap::new();
    // IPv4 fragment reassembly: (port, egress, src+dst IP, ip_id) -> Vec<(offset, mf, udp_slice)>
    type FragKey = (String, bool, [u8; 8], u16);
    let mut v4_frags: HashMap<FragKey, Vec<(usize, bool, Vec<u8>)>> = HashMap::new();

    for (idx, r) in records.iter().enumerate() {
        let is_egress = r.direction == Direction::Egress;
        let ts_key = (r.port.clone(), is_egress);
        if let Some(&prev) = last_ts.get(&ts_key) {
            assert!(
                r.time.0 >= prev,
                "[{ctx}] backwards timestamp on ({}, {:?}) at rec #{idx}: {} < {prev}",
                r.port,
                r.direction,
                r.time.0
            );
        }
        last_ts.insert(ts_key, r.time.0);

        let b = r.packet.bytes();
        assert!(
            b.len() >= 14 && b.len() >= 60,
            "[{ctx}] invalid Ethernet length {} on {} at rec #{idx}",
            b.len(),
            r.port
        );

        let tpid = u16::from_be_bytes([b[12], b[13]]);
        let (ethertype, l3_off) = if tpid == 0x8100 {
            assert!(
                b.len() >= 18,
                "[{ctx}] truncated 802.1Q frame on {} at rec #{idx}",
                r.port
            );
            let tci = u16::from_be_bytes([b[14], b[15]]);
            let vid = tci & 0x0fff;
            let allowed = expected_port_vlans.get(&r.port).unwrap_or_else(|| {
                panic!("[{ctx}] port `{}` missing from expected_port_vlans", r.port)
            });
            assert!(
                allowed.contains(&vid),
                "[{ctx}] VLAN leak on {} ({:?}) at rec #{idx}: vid={vid}, allowed={allowed:?}",
                r.port,
                r.direction
            );
            (u16::from_be_bytes([b[16], b[17]]), 18)
        } else {
            (tpid, 14)
        };

        match ethertype {
            wire::ETH_IPV4 => {
                let ip = &b[l3_off..];
                assert!(ip.len() >= 20, "[{ctx}] truncated IPv4 header");
                assert_eq!(ip[0] >> 4, 4, "[{ctx}] IPv4 version != 4");
                let ihl = ((ip[0] & 0x0f) as usize) * 4;
                assert!(
                    ihl >= 20 && ihl <= ip.len(),
                    "[{ctx}] invalid IPv4 IHL {ihl}"
                );
                assert_eq!(
                    wire::checksum(&ip[..ihl], 0),
                    0,
                    "[{ctx}] invalid IPv4 header checksum on {} at rec #{idx}",
                    r.port
                );
                let total_len = u16::from_be_bytes([ip[2], ip[3]]) as usize;
                assert!(
                    total_len >= ihl && total_len <= ip.len(),
                    "[{ctx}] IPv4 total_len {total_len} out of bounds (payload len={})",
                    ip.len()
                );
                let ff = u16::from_be_bytes([ip[6], ip[7]]);
                let frag_off = (ff & 0x1fff) as usize * 8;
                let more_frags = (ff & 0x2000) != 0;
                if frag_off == 0 && ip[9] == 17 {
                    let udp = &ip[ihl..total_len];
                    assert!(udp.len() >= 8, "[{ctx}] truncated UDP header in IPv4");
                    let udp_len = u16::from_be_bytes([udp[4], udp[5]]) as usize;
                    if !more_frags {
                        assert_eq!(
                            udp_len,
                            total_len - ihl,
                            "[{ctx}] unfragmented IPv4 UDP length mismatch"
                        );
                    } else {
                        assert!(
                            udp_len >= total_len - ihl,
                            "[{ctx}] fragmented IPv4 UDP length ({udp_len}) < first frag payload ({})",
                            total_len - ihl
                        );
                    }
                }
                if ip[9] == 17 {
                    let addrs: [u8; 8] = ip[12..20].try_into().unwrap();
                    let ip_id = u16::from_be_bytes([ip[4], ip[5]]);
                    v4_frags
                        .entry((r.port.clone(), is_egress, addrs, ip_id))
                        .or_default()
                        .push((frag_off, more_frags, ip[ihl..total_len].to_vec()));
                }
                // Multicast IP 224.0.0.0/4 -> 01:00:5e:...
                if (ip[16] & 0xf0) == 0xe0 {
                    assert_eq!(
                        &b[0..3],
                        &[0x01, 0x00, 0x5e],
                        "[{ctx}] invalid IPv4 multicast MAC prefix on {} for IP {:?}",
                        r.port,
                        &ip[16..20]
                    );
                    assert_eq!(
                        b[3..6],
                        [ip[17] & 0x7f, ip[18], ip[19]],
                        "[{ctx}] IPv4 multicast MAC mismatch on {} for IP {:?}",
                        r.port,
                        &ip[16..20]
                    );
                }
            }
            wire::ETH_IPV6 => {
                let ip = &b[l3_off..];
                assert!(ip.len() >= 40, "[{ctx}] truncated IPv6 header");
                assert_eq!(ip[0] >> 4, 6, "[{ctx}] IPv6 version != 6");
                let plen = u16::from_be_bytes([ip[4], ip[5]]) as usize;
                assert!(
                    40 + plen <= ip.len(),
                    "[{ctx}] IPv6 payload_len {plen} exceeds frame payload {}",
                    ip.len()
                );
                let next_hdr = ip[6];
                if next_hdr == 17 {
                    assert!(plen >= 8, "[{ctx}] truncated IPv6 UDP");
                    let udp_len = u16::from_be_bytes([ip[44], ip[45]]) as usize;
                    assert_eq!(udp_len, plen, "[{ctx}] IPv6 UDP length mismatch");
                } else if next_hdr == 44 {
                    assert!(plen >= 8, "[{ctx}] truncated IPv6 fragment header");
                    let frag_next = ip[40];
                    let frag_field = u16::from_be_bytes([ip[42], ip[43]]);
                    let frag_off = (frag_field >> 3) as usize * 8;
                    let more_frags = (frag_field & 1) != 0;
                    if frag_off == 0 && frag_next == 17 {
                        assert!(plen >= 16, "[{ctx}] truncated IPv6 fragmented UDP");
                        let udp_len = u16::from_be_bytes([ip[48], ip[49]]) as usize;
                        if !more_frags {
                            assert_eq!(udp_len, plen - 8);
                        } else {
                            assert!(udp_len >= plen - 8);
                        }
                    }
                }
                if ip[24] == 0xff {
                    assert_eq!(
                        &b[0..2],
                        &[0x33, 0x33],
                        "[{ctx}] invalid IPv6 multicast MAC prefix"
                    );
                    assert_eq!(&b[2..6], &ip[36..40], "[{ctx}] IPv6 multicast MAC mismatch");
                }
            }
            wire::ETH_PTP => {
                assert_eq!(&b[0..6], &wire::GPTP_MAC, "[{ctx}] invalid gPTP dst MAC");
                let ptp = &b[l3_off..];
                assert!(ptp.len() >= 34, "[{ctx}] truncated gPTP message");
                let major_sdo = ptp[0] >> 4;
                let msg_type = ptp[0] & 0x0f;
                assert_eq!(major_sdo, 1, "[{ctx}] gPTP majorSdoId != 1");
                assert_eq!(ptp[1], 0x12, "[{ctx}] gPTP version != 2.1");
                assert!(
                    matches!(msg_type, 0x0 | 0x2 | 0x3 | 0x8 | 0xa),
                    "[{ctx}] invalid gPTP messageType {msg_type:#x}"
                );
                let expected_len = match msg_type {
                    0x0 => 44usize,
                    0x8 => 76,
                    _ => 54,
                };
                let msg_len = u16::from_be_bytes([ptp[2], ptp[3]]) as usize;
                assert_eq!(
                    msg_len, expected_len,
                    "[{ctx}] gPTP length mismatch for type {msg_type:#x}"
                );
                assert!(ptp.len() >= msg_len, "[{ctx}] truncated gPTP payload");
                let domain_num = ptp[4];
                assert!(
                    expected_gptp_domains.contains(&domain_num),
                    "[{ctx}] unexpected gPTP domainNumber {domain_num} on {} (configured: {expected_gptp_domains:?})",
                    r.port
                );
                let seq_id = u16::from_be_bytes([ptp[30], ptp[31]]);
                let seq_key = (r.port.clone(), is_egress, domain_num, msg_type);
                if let Some(&prev_seq) = last_ptp_seq.get(&seq_key) {
                    let delta = seq_id.wrapping_sub(prev_seq);
                    assert!(
                        delta > 0 && delta < 32768,
                        "[{ctx}] non-monotonic gPTP sequenceId on ({}, {:?}, dom={domain_num}, type={msg_type:#x}): prev={prev_seq}, cur={seq_id}",
                        r.port,
                        r.direction
                    );
                }
                last_ptp_seq.insert(seq_key, seq_id);
            }
            other => panic!(
                "[{ctx}] unexpected EtherType {other:#06x} on {} at rec #{idx}",
                r.port
            ),
        }
    }

    // Verify UDP checksum on any complete IPv4 datagram (handles drops gracefully by checking
    // contiguous offsets from 0 to a terminating !MF fragment).
    for ((port, is_egress, addrs, ip_id), mut frags) in v4_frags {
        frags.sort_by_key(|f| f.0);
        if frags[0].0 != 0 || frags.last().unwrap().1 {
            continue;
        }
        let mut cursor = 0usize;
        let mut contiguous = true;
        let mut udp = Vec::new();
        for (off, _, data) in &frags {
            if *off != cursor {
                contiguous = false;
                break;
            }
            cursor += data.len();
            udp.extend_from_slice(data);
        }
        if !contiguous || udp.len() < 8 {
            continue;
        }
        let udp_len = u16::from_be_bytes([udp[4], udp[5]]) as usize;
        if udp_len != udp.len() {
            continue;
        }
        let mut pseudo = 17u32 + udp.len() as u32;
        for c in addrs.chunks(2) {
            pseudo += u32::from(c[0]) << 8 | u32::from(c[1]);
        }
        assert_eq!(
            wire::checksum(&udp, pseudo),
            0,
            "[{ctx}] invalid reassembled IPv4 UDP checksum on ({port}, egress={is_egress}, id={ip_id})"
        );
    }
}

// =================================================================================================
// Base Network Builder: Logger PC + Multi-ECU + MCU + MIPI + Dual-gPTP-Domain + L2-Switch
// =================================================================================================

const ECU_CAM_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x70, 0x00, 0x01];
const ECU_FUS_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x70, 0x00, 0x02];
const ECU_AUX_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x70, 0x00, 0x03];
const MCU_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x71, 0x00, 0x01];
const LOG0_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x72, 0x00, 0x01];
const LOG1_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x72, 0x00, 0x02];
const GM_B_MAC: [u8; 6] = [0x02, 0x00, 0x00, 0x73, 0x00, 0x01];

/// Realistic multi-ECU + MCU + dual-port Logger PC + L2-Switch + Dual-gPTP-Domain network.
///
/// Topology:
/// - Domain A (`dom_a`, domain 0): `ecu_cam` (GM) -> `sw_a` -> `ecu_fus`, `ecu_aux`, `mcu`, `logger.eth0`
/// - Domain B (`dom_b`, domain 1): `gm_b` (GM) -> `sw_b` -> `logger.eth1` (`clock1`)
fn build_realistic_base_network(name: &str, with_l2: bool) -> Network {
    let mut net = Network::new(name);

    let mut ecu_cam = Ecu {
        cores: Some(4),
        ..Ecu::default()
    };
    ecu_cam.station.grandmaster_capable = true;
    ecu_cam.station.eth = port_with_vlans("eth", ECU_CAM_MAC, vec![100, 200]);
    ecu_cam.station.clock.drift_ppm = Some(0.0);
    ecu_cam.station.clock.start_offset_s = Some(Seconds(0.0));
    ecu_cam.station.clock.domains = vec!["dom_a".into()];
    net.add_node("ecu_cam", ecu_cam);

    let mut ecu_fus = Ecu {
        cores: Some(4),
        ..Ecu::default()
    };
    ecu_fus.station.eth = port_with_vlans("eth", ECU_FUS_MAC, vec![100, 200, 300]);
    ecu_fus.station.clock.drift_ppm = Some(-15.0);
    ecu_fus.station.clock.start_offset_s = Some(us(40.0));
    ecu_fus.station.clock.domains = vec!["dom_a".into()];
    net.add_node("ecu_fus", ecu_fus);

    let mut ecu_aux = Ecu {
        cores: Some(2),
        ..Ecu::default()
    };
    ecu_aux.station.eth = port_with_vlans("eth", ECU_AUX_MAC, vec![100, 300]);
    ecu_aux.station.clock.drift_ppm = Some(22.0);
    ecu_aux.station.clock.start_offset_s = Some(us(-30.0));
    ecu_aux.station.clock.domains = vec!["dom_a".into()];
    net.add_node("ecu_aux", ecu_aux);

    let mut mcu = Mcu {
        cores: Some(4),
        ..Mcu::default()
    };
    mcu.station.eth = port_with_vlans("eth", MCU_MAC, vec![200]);
    mcu.station.clock.drift_ppm = Some(12.0);
    mcu.station.clock.start_offset_s = Some(us(25.0));
    mcu.station.clock.domains = vec!["dom_a".into()];
    net.add_node("mcu", mcu);

    let mut logger = EndStation {
        eth: port_with_vlans("eth0", LOG0_MAC, vec![100, 300]),
        other_ports: vec![port_with_vlans("eth1", LOG1_MAC, vec![400])],
        time_domain: Some("dom_a".into()),
        ..EndStation::default()
    };
    logger.clock.drift_ppm = Some(10.0);
    logger.clock.start_offset_s = Some(us(-20.0));
    logger.clock.domains = vec!["dom_a".into()];
    logger.other_clocks = vec![PortClock {
        name: "clock1".into(),
        port: "eth1".into(),
        clock: PtpClock {
            drift_ppm: Some(-30.0),
            start_offset_s: Some(us(35.0)),
            domains: vec!["dom_b".into()],
            ..PtpClock::default()
        },
    }];
    net.add_node("logger", logger);

    let mut gm_b = Ecu::default();
    gm_b.station.grandmaster_capable = true;
    gm_b.station.eth = port_with_vlans("eth", GM_B_MAC, vec![400]);
    gm_b.station.clock.drift_ppm = Some(0.0);
    gm_b.station.clock.start_offset_s = Some(Seconds(0.0));
    gm_b.station.clock.domains = vec!["dom_b".into()];
    net.add_node("gm_b", gm_b);

    let mut sw_a = Bridge::with_ports(5);
    sw_a.kind = BridgeKind::TimeAware;
    sw_a.fabric_latency = fixed_dist(1e-6);
    sw_a.clock.drift_ppm = Some(0.0);
    sw_a.clock.start_offset_s = Some(Seconds(0.0));
    sw_a.clock.domains = vec!["dom_a".into()];
    sw_a.ports[0].vlans = vec![100, 200]; // p1 -> ecu_cam
    sw_a.ports[1].vlans = vec![100, 200, 300]; // p2 -> ecu_fus
    sw_a.ports[2].vlans = vec![100, 300]; // p3 -> ecu_aux
    sw_a.ports[3].vlans = vec![200]; // p4 -> mcu
    sw_a.ports[4].vlans = vec![100, 300]; // p5 -> logger.eth0
    if with_l2 {
        sw_a.l2 = Some(L2Forwarding {
            vlans: BTreeMap::from([
                (100, vlan_domain(100, &["p1", "p2", "p3", "p5"])),
                (200, vlan_domain(200, &["p1", "p2", "p4"])),
                (300, vlan_domain(300, &["p2", "p3", "p5"])),
            ]),
            static_entries: vec![
                StaticMacEntry {
                    fid: 100,
                    mac: ECU_FUS_MAC,
                    port: "p2".into(),
                },
                StaticMacEntry {
                    fid: 100,
                    mac: LOG0_MAC,
                    port: "p5".into(),
                },
                StaticMacEntry {
                    fid: 200,
                    mac: MCU_MAC,
                    port: "p4".into(),
                },
                StaticMacEntry {
                    fid: 300,
                    mac: LOG0_MAC,
                    port: "p5".into(),
                },
            ],
            ..L2Forwarding::default()
        });
    }
    net.add_node("sw_a", sw_a);

    let mut sw_b = Bridge::with_ports(2);
    sw_b.kind = BridgeKind::TimeAware;
    sw_b.fabric_latency = fixed_dist(1e-6);
    sw_b.clock.drift_ppm = Some(0.0);
    sw_b.clock.start_offset_s = Some(Seconds(0.0));
    sw_b.clock.domains = vec!["dom_b".into()];
    sw_b.ports[0].vlans = vec![400];
    sw_b.ports[1].vlans = vec![400];
    net.add_node("sw_b", sw_b);

    net.connect("l_cam", ("ecu_cam", "eth"), ("sw_a", "p1"));
    net.connect("l_fus", ("ecu_fus", "eth"), ("sw_a", "p2"));
    net.connect("l_aux", ("ecu_aux", "eth"), ("sw_a", "p3"));
    net.connect("l_mcu", ("mcu", "eth"), ("sw_a", "p4"));
    net.connect("l_log0", ("logger", "eth0"), ("sw_a", "p5"));
    net.connect("l_gmb", ("gm_b", "eth"), ("sw_b", "p1"));
    net.connect("l_log1", ("logger", "eth1"), ("sw_b", "p2"));

    net.gptp = GptpDomain {
        name: "dom_a".into(),
        grandmaster: Some("ecu_cam".into()),
        profile: GptpProfile {
            domain_number: 0,
            log_sync_interval: -4,
            ..GptpProfile::automotive()
        },
        sync_links: vec![
            sync_link("l_cam", "ecu_cam"),
            sync_link("l_fus", "sw_a"),
            sync_link("l_aux", "sw_a"),
            sync_link("l_mcu", "sw_a"),
            sync_link("l_log0", "sw_a"),
        ],
        ..GptpDomain::default()
    };
    net.other_domains.push(GptpDomain {
        name: "dom_b".into(),
        grandmaster: Some("gm_b".into()),
        profile: GptpProfile {
            domain_number: 1,
            log_sync_interval: -4,
            ..GptpProfile::automotive().in_domain(1)
        },
        sync_links: vec![sync_link("l_gmb", "gm_b"), sync_link("l_log1", "sw_b")],
        ..GptpDomain::default()
    });

    net.sim.duration_s = Seconds(1.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;
    net
}

// =================================================================================================
// 2. Systematic Mutation Matrix
// =================================================================================================

#[test]
fn mutation_fps_and_sync_matrix() {
    #[derive(Clone, Copy)]
    enum DelayKind {
        Fixed,
        Uniform,
        Normal,
    }
    #[derive(Clone, Copy)]
    struct FpsMutation {
        label: &'static str,
        sync_mode: u8, // 0 = ExternalSync, 1 = DomainClock, 2 = FreeRunning
        staggered: bool,
        decimation: u32,
        require_fresh: bool,
        delay: DelayKind,
        warmup_s: f64,
        duration_s: f64,
    }

    const ALL_FPS: [f64; 6] = [9.0, 10.0, 18.0, 20.0, 30.0, 36.0];
    const STAGGERED: [f64; 6] = [0.0, 0.003, 0.007, 0.011, 0.015, 0.019];

    let mutations = [
        FpsMutation {
            label: "ext_aligned_dec1_freshF_fixed",
            sync_mode: 0,
            staggered: false,
            decimation: 1,
            require_fresh: false,
            delay: DelayKind::Fixed,
            warmup_s: 0.0,
            duration_s: 0.8,
        },
        FpsMutation {
            label: "dom_aligned_dec1_freshF_fixed",
            sync_mode: 1,
            staggered: false,
            decimation: 1,
            require_fresh: false,
            delay: DelayKind::Fixed,
            warmup_s: 0.5,
            duration_s: 1.5,
        },
        FpsMutation {
            label: "free_aligned_dec1_freshF_fixed",
            sync_mode: 2,
            staggered: false,
            decimation: 1,
            require_fresh: false,
            delay: DelayKind::Fixed,
            warmup_s: 0.0,
            duration_s: 0.8,
        },
        FpsMutation {
            label: "ext_staggered_dec2_freshT_uniform",
            sync_mode: 0,
            staggered: true,
            decimation: 2,
            require_fresh: true,
            delay: DelayKind::Uniform,
            warmup_s: 0.0,
            duration_s: 0.9,
        },
        FpsMutation {
            label: "dom_staggered_dec3_freshT_normal",
            sync_mode: 1,
            staggered: true,
            decimation: 3,
            require_fresh: true,
            delay: DelayKind::Normal,
            warmup_s: 0.5,
            duration_s: 1.6,
        },
        FpsMutation {
            label: "free_staggered_dec2_freshF_normal",
            sync_mode: 2,
            staggered: true,
            decimation: 2,
            require_fresh: false,
            delay: DelayKind::Normal,
            warmup_s: 0.25,
            duration_s: 1.1,
        },
        FpsMutation {
            label: "dom_aligned_dec3_freshT_uniform",
            sync_mode: 1,
            staggered: false,
            decimation: 3,
            require_fresh: true,
            delay: DelayKind::Uniform,
            warmup_s: 0.0,
            duration_s: 0.9,
        },
        FpsMutation {
            label: "ext_aligned_dec1_freshT_fixed_warmup",
            sync_mode: 0,
            staggered: false,
            decimation: 1,
            require_fresh: true,
            delay: DelayKind::Fixed,
            warmup_s: 0.5,
            duration_s: 1.5,
        },
        FpsMutation {
            label: "dom_aligned_dec1_freshF_fixed_warmup_straddle",
            sync_mode: 1,
            staggered: false,
            decimation: 1,
            require_fresh: false,
            delay: DelayKind::Fixed,
            warmup_s: 0.5005,
            duration_s: 0.510,
        },
    ];

    for (mi, m) in mutations.iter().enumerate() {
        let mut net = build_realistic_base_network("fpsMat", true);
        net.sim.warmup_s = Seconds(m.warmup_s);
        net.sim.duration_s = Seconds(m.duration_s);
        net.sim.seed = 100 + mi as u64;

        let proc_delay = match m.delay {
            DelayKind::Fixed => fixed_dist(1e-3),
            DelayKind::Uniform => Dist {
                kind: DistKind::Uniform,
                mean: ms(1.2),
                spread: us(400.0),
                bound: ms(2.0),
            },
            DelayKind::Normal => Dist {
                kind: DistKind::Normal,
                mean: ms(1.2),
                spread: us(300.0),
                bound: ms(2.5),
            },
        };

        // Add Domain B auxiliary stream so both domains also carry traffic on the wire.
        let s_b = net.stream("b_diag", "gm_b", "logger.eth1");
        s_b.bytes_per_frame = Some(Bytes(256.0));
        s_b.release = Some(Release {
            period_s: Some(ms(50.0)),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s_b.packetization = Some(Packetization {
            vlan_tagged: true,
            vid: Some(400),
            pcp: 3,
            ..Packetization::default()
        });

        // Put all 6 FPS (9, 10, 18, 20, 30, 36) across the 3 ECUs (2 per ECU).
        let ecus = ["ecu_cam", "ecu_fus", "ecu_aux"];
        for (i, &fps) in ALL_FPS.iter().enumerate() {
            let ecu = ecus[i % 3];
            let phase_s = if m.staggered { STAGGERED[i] } else { 0.0 };
            let sync = match m.sync_mode {
                0 => FrameSync::ExternalSync {
                    domain: Some("dom_a".into()),
                },
                1 => FrameSync::DomainClock {
                    domain: Some("dom_a".into()),
                },
                _ => FrameSync::FreeRunning,
            };

            let cam_name = format!("mipi_{i}");
            // 10-15% active fraction so MIPI completes well before next period.
            net.mipi_channel(MipiChannelSpec {
                name: cam_name.clone(),
                camera: format!("sensor_{i}"),
                ecu: ecu.into(),
                port: format!("csi{}", i / 3),
                virtual_channel: (i % 4) as u8,
                lanes: 4,
                lane_rate_bps: gbps(1.5),
                frame_rate_hz: Hertz(fps),
                phase_s: Seconds(phase_s),
                active_fraction: 0.15,
                bytes_per_frame: Bytes(200_000.0),
                rx_fifo_bytes: None,
                sync: sync.clone(),
                drift_ppm: if m.sync_mode == 2 {
                    Some((i as f64 - 2.5) * 20.0)
                } else {
                    None
                },
            });

            let stream_name = format!("fps_log_{i}");
            let s = net.stream(&stream_name, ecu, "logger.eth0");
            s.criticality = Criticality::Sensing;
            s.bytes_per_frame = Some(kib(4.0));
            s.release = Some(Release {
                period_s: Some(Seconds(1.0 / fps)),
                phase_s: Seconds(phase_s),
                pattern: TxPattern::SingleBurst,
                ..Release::default()
            });
            s.packetization = Some(Packetization {
                vlan_tagged: true,
                vid: Some(100),
                pcp: 2,
                ..Packetization::default()
            });

            // Alternate reactive MIPI-triggered pipelines (i even) and Periodic pipelines with
            // MIPI input + freshness gating (i odd) so both paths run across all mutations!
            if i % 2 == 0 {
                net.pipeline(PipelineSpec {
                    name: format!("pipe_{i}"),
                    ecu: ecu.into(),
                    trigger: PipelineTrigger::MipiChannel { channel: cam_name },
                    processing_delay: proc_delay,
                    decimation: m.decimation,
                    max_in_flight: None,
                    emits: vec![stream_name],
                });
            } else {
                net.pipeline(PipelineSpec {
                    name: format!("pipe_{i}"),
                    ecu: ecu.into(),
                    trigger: PipelineTrigger::Periodic {
                        fps: Hertz(fps * 2.0),
                        phase_s: Seconds(phase_s),
                        sync,
                        inputs: vec![PipelineInput::MipiChannel { channel: cam_name }],
                        require_fresh_input: m.require_fresh,
                    },
                    processing_delay: proc_delay,
                    decimation: m.decimation,
                    max_in_flight: None,
                    emits: vec![stream_name],
                });
            }
        }

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);

        assert_summary_and_observer_invariants(m.label, &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants(m.label, &recs, &expected_vlans, &[0, 1]);

        assert!(
            !obs.events.is_empty(),
            "[{}] expected TraceLevel::Full events",
            m.label
        );
        for i in 0..6 {
            let p = summary
                .pipelines
                .iter()
                .find(|x| x.name == format!("pipe_{i}"))
                .unwrap();
            if m.duration_s - m.warmup_s >= 0.12 {
                assert!(
                    p.triggered > 0 && p.emitted > 0,
                    "[{}] pipe_{i} idle: {p:?}",
                    m.label
                );
                if i % 2 == 1 {
                    assert!(
                        p.stale_ticks > 0,
                        "[{}] periodic 2x-rate pipe_{i} should observe stale_ticks: {p:?}",
                        m.label
                    );
                    let obs_stale =
                        last_obs_by_suffix(&obs, &format!(".pipelines[pipe_{i}].staleTicks"));
                    assert_eq!(obs_stale as u64, p.stale_ticks);
                }
            }
        }
    }
}

#[test]
fn mutation_network_vlan_mtu_ip_matrix() {
    // 1. IPv4 vs IPv6 x TxPattern (SingleBurst, Paced, PerLineBurst) x MTU (576, 1500, 9000) x Speed (100M, 1G, 2.5G)
    #[derive(Clone, Copy)]
    struct NetMut {
        label: &'static str,
        ip: IpVersion,
        pattern: TxPattern,
        mtu_b: f64,
        bytes_per_frame: f64,
        udp_payload_b: f64,
        speed_bps: f64,
    }
    let net_muts = [
        NetMut {
            label: "v4_burst_mtu576_1G",
            ip: IpVersion::Ipv4,
            pattern: TxPattern::SingleBurst,
            mtu_b: 576.0,
            bytes_per_frame: 2200.0,
            udp_payload_b: 2200.0,
            speed_bps: 1e9,
        },
        NetMut {
            label: "v6_burst_mtu576_1G",
            ip: IpVersion::Ipv6,
            pattern: TxPattern::SingleBurst,
            mtu_b: 576.0,
            bytes_per_frame: 2200.0,
            udp_payload_b: 2200.0,
            speed_bps: 1e9,
        },
        NetMut {
            label: "v4_paced_mtu1500_100M",
            ip: IpVersion::Ipv4,
            pattern: TxPattern::Paced,
            mtu_b: 1500.0,
            bytes_per_frame: 4000.0,
            udp_payload_b: 1000.0,
            speed_bps: 100e6,
        },
        NetMut {
            label: "v6_perline_mtu1500_2G5",
            ip: IpVersion::Ipv6,
            pattern: TxPattern::PerLineBurst,
            mtu_b: 1500.0,
            bytes_per_frame: 4000.0,
            udp_payload_b: 1000.0,
            speed_bps: 2.5e9,
        },
        NetMut {
            label: "v4_burst_mtu9000_2G5",
            ip: IpVersion::Ipv4,
            pattern: TxPattern::SingleBurst,
            mtu_b: 9000.0,
            bytes_per_frame: 8000.0,
            udp_payload_b: 8000.0,
            speed_bps: 2.5e9,
        },
    ];

    for nm in net_muts {
        let mut net = build_realistic_base_network(nm.label, true);
        net.sim.duration_s = ms(250.0);
        for nname in ["ecu_cam", "ecu_fus", "ecu_aux", "mcu", "logger", "sw_a"] {
            let (ports, _) = net.node_mut(nname).unwrap().device_mut().ports_and_clock();
            for p in ports {
                p.link_speed_bps = BitsPerSecond(nm.speed_bps);
            }
        }
        // Unicast control stream on VLAN 200 to MCU + multicast logging stream on VLAN 100 to Logger + Aux.
        let s_ctrl = net.stream("ctrl_mcu", "ecu_cam", "mcu");
        s_ctrl.criticality = Criticality::Control;
        s_ctrl.bytes_per_frame = Some(Bytes(nm.bytes_per_frame));
        s_ctrl.release = Some(Release {
            period_s: Some(ms(20.0)),
            phase_s: ms(2.0),
            active_fraction: 0.5,
            pattern: nm.pattern,
            lines_per_frame: 4,
        });
        s_ctrl.packetization = Some(Packetization {
            ip_version: nm.ip,
            mtu_b: Bytes(nm.mtu_b),
            udp_payload_b: Bytes(nm.udp_payload_b),
            vlan_tagged: true,
            vid: Some(200),
            pcp: 6,
            dscp: 46,
        });

        // Multicast group across logger.eth0 & ecu_aux on VLAN 100.
        // Add static group entry on sw_a for the derived group MAC (`wire::group_mac(0, ...)`).
        let is_v6 = matches!(nm.ip, IpVersion::Ipv6);
        let grp_mac = wire::group_mac(0, is_v6);
        if let Some(DeviceMut::Bridge(b)) = net.node_mut("sw_a").map(|n| n.device_mut()) {
            b.l2.as_mut().unwrap().static_groups.push(StaticGroupEntry {
                fid: 100,
                mac: grp_mac,
                ports: vec!["p3".into(), "p5".into()],
            });
        }
        for (sname, dst) in [("mcast_log", "logger.eth0"), ("mcast_aux", "ecu_aux")] {
            let s = net.stream(sname, "ecu_cam", dst);
            s.group = Some("sensor_mcast".into());
            s.criticality = Criticality::Sensing;
            s.bytes_per_frame = Some(Bytes(nm.bytes_per_frame));
            s.release = Some(Release {
                period_s: Some(ms(20.0)),
                phase_s: ms(5.0),
                active_fraction: 0.5,
                pattern: nm.pattern,
                lines_per_frame: 4,
            });
            s.packetization = Some(Packetization {
                ip_version: nm.ip,
                mtu_b: Bytes(nm.mtu_b),
                udp_payload_b: Bytes(nm.udp_payload_b),
                vlan_tagged: true,
                vid: Some(100),
                pcp: 3,
                dscp: 24,
            });
        }

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);
        assert_summary_and_observer_invariants(nm.label, &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants(nm.label, &recs, &expected_vlans, &[0, 1]);

        for sname in ["ctrl_mcu", "mcast_log", "mcast_aux"] {
            let st = stream_summary(&summary, sname);
            assert!(
                st.frames_delivered >= 10 && st.frames_lost == 0,
                "[{}] {sname}: {st:?}",
                nm.label
            );
        }
    }

    // 2. Tight switch queue capacity -> controlled QueueFull drops, conservation, and valid pcapng.
    {
        let mut net = build_realistic_base_network("tight_sw_queue", true);
        net.sim.duration_s = ms(200.0);
        if let Some(DeviceMut::Bridge(b)) = net.node_mut("sw_a").map(|n| n.device_mut()) {
            b.egress.queue_capacity_b = Some(Bytes(2_000.0)); // only ~1 frame fits in queue
            b.ports[4].link_speed_bps = mbps(100.0); // 1G -> 100M fan-in bottleneck on p5
        }
        net.port_mut("logger", "eth0").unwrap().link_speed_bps = mbps(100.0);
        let s = net.stream("heavy_burst", "ecu_cam", "logger.eth0");
        s.bytes_per_frame = Some(Bytes(16_000.0)); // ~11 fragments in a single burst -> exceeds 2 KB queue
        s.release = Some(Release {
            period_s: Some(ms(20.0)),
            phase_s: ms(2.0),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            vlan_tagged: true,
            vid: Some(100),
            pcp: 2,
            ..Packetization::default()
        });

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);
        assert_summary_and_observer_invariants("tight_sw_queue", &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants("tight_sw_queue", &recs, &expected_vlans, &[0, 1]);

        let st = stream_summary(&summary, "heavy_burst");
        assert!(st.frames_lost > 0, "expected queue drops: {st:?}");
        assert!(
            obs.events
                .iter()
                .any(|e| e.kind == EventKind::Drop && e.note == "queue full"),
            "expected Note::QueueFull in observer events"
        );
    }

    // 3. VLAN port mismatch:
    //    3a: switch ingress drops unauthorized VLAN 999 (zero leaked frames on any switch egress!)
    //    3b: switch forwards VLAN 999 to logger.eth0 whose port only admits [100, 300] -> unwantedFrames > 0, zero leak on p2/p3/p4!
    for ingress_drop in [true, false] {
        let label = if ingress_drop {
            "vlan_ingress_drop"
        } else {
            "vlan_end_station_mismatch"
        };
        let mut net = build_realistic_base_network(label, true);
        net.sim.duration_s = ms(100.0);
        // Give ecu_cam VLAN 999 on its port.
        net.port_mut("ecu_cam", "eth").unwrap().vlans.push(999);
        if !ingress_drop {
            // Allow VLAN 999 across sw_a p1->p5 ONLY (NOT logger.eth0 and NOT p2/p3/p4).
            if let Some(DeviceMut::Bridge(b)) = net.node_mut("sw_a").map(|n| n.device_mut()) {
                b.ports[0].vlans.push(999);
                b.ports[4].vlans.push(999);
                let l2 = b.l2.as_mut().unwrap();
                l2.vlans.insert(999, vlan_domain(999, &["p1", "p5"]));
                l2.static_entries.push(StaticMacEntry {
                    fid: 999,
                    mac: LOG0_MAC,
                    port: "p5".into(),
                });
            }
        }
        let s_bad = net.stream("bad_vlan", "ecu_cam", "logger.eth0");
        s_bad.bytes_per_frame = Some(Bytes(256.0));
        s_bad.release = Some(Release {
            period_s: Some(ms(20.0)),
            phase_s: ms(2.0),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s_bad.packetization = Some(Packetization {
            vlan_tagged: true,
            vid: Some(999),
            pcp: 1,
            ..Packetization::default()
        });

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);
        assert_summary_and_observer_invariants(label, &summary, &obs, &spec);

        // Full PCAPNG + wire check on all records (accounting for the intentional sender-to-ingress
        // mismatched wire on l_cam for ingress_drop or l_log0 for end_station_mismatch).
        let mut wire_vlans = expected_vlans.clone();
        if ingress_drop {
            wire_vlans
                .get_mut(&format!("{label}.sw_a.p1"))
                .unwrap()
                .push(999);
        } else {
            wire_vlans
                .get_mut(&format!("{label}.logger.eth0"))
                .unwrap()
                .push(999);
        }
        assert_pcapng_and_wire_invariants(label, &recs, &wire_vlans, &[0, 1]);

        // Strict zero-leak check: excluding the one intentionally-mismatched Ingress port,
        // every other capture record (including all switch egress) obeys strict port VLANs.
        let strict_recs: Vec<CaptureRecord> = recs
            .iter()
            .filter(|r| {
                let is_mismatch_ingress = r.direction == Direction::Ingress
                    && ((ingress_drop && r.port.ends_with("sw_a.p1"))
                        || (!ingress_drop && r.port.ends_with("logger.eth0")));
                !is_mismatch_ingress
            })
            .cloned()
            .collect();
        assert_pcapng_and_wire_invariants(label, &strict_recs, &expected_vlans, &[0, 1]);

        let st = stream_summary(&summary, "bad_vlan");
        assert_eq!(st.frames_delivered, 0, "[{label}] {st:?}");
        assert!(st.frames_lost > 0, "[{label}] {st:?}");

        // Confirm zero VLAN 999 frames leaked onto p2, p3, p4 (or p5 when ingress_drop).
        for r in &recs {
            if r.packet.bytes().get(12..14) == Some(&[0x81, 0x00]) {
                let vid = u16::from_be_bytes([r.packet.bytes()[14], r.packet.bytes()[15]]) & 0x0fff;
                if vid == 999 {
                    if ingress_drop {
                        assert!(
                            r.port.ends_with("ecu_cam.eth") || r.port.ends_with("sw_a.p1"),
                            "[{label}] VLAN 999 leaked past sw_a ingress to {}",
                            r.port
                        );
                    } else {
                        assert!(
                            r.port.ends_with("ecu_cam.eth")
                                || r.port.ends_with("sw_a.p1")
                                || r.port.ends_with("sw_a.p5")
                                || r.port.ends_with("logger.eth0"),
                            "[{label}] VLAN 999 leaked onto wrong switch port {}",
                            r.port
                        );
                    }
                }
            }
        }
        if !ingress_drop {
            let unwanted = last_obs_by_suffix(&obs, ".logger.stack.unwantedFrames");
            assert!(
                unwanted > 0.0,
                "[{label}] expected logger unwantedFrames > 0, got {unwanted}"
            );
        }
    }

    // 4. UnknownMulticast::Drop vs Flood (bridge with multicast_entries = Some(0), l2 = None).
    for action in [UnknownMulticast::Drop, UnknownMulticast::Flood] {
        let label = match action {
            UnknownMulticast::Drop => "unknown_mcast_drop",
            UnknownMulticast::Flood => "unknown_mcast_flood",
        };
        let mut net = build_realistic_base_network(label, false);
        net.sim.duration_s = ms(200.0);
        if let Some(DeviceMut::Bridge(b)) = net.node_mut("sw_a").map(|n| n.device_mut()) {
            b.multicast_entries = Some(0);
            b.unknown_multicast = action;
        }
        for (sname, dst) in [("m_log", "logger.eth0"), ("m_aux", "ecu_aux")] {
            let s = net.stream(sname, "ecu_cam", dst);
            s.group = Some("telemetry".into());
            s.bytes_per_frame = Some(Bytes(256.0));
            s.release = Some(Release {
                period_s: Some(ms(20.0)),
                phase_s: ms(2.0),
                pattern: TxPattern::SingleBurst,
                ..Release::default()
            });
            s.packetization = Some(Packetization {
                vlan_tagged: true,
                vid: Some(100),
                pcp: 2,
                ..Packetization::default()
            });
        }

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);
        assert_summary_and_observer_invariants(label, &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants(label, &recs, &expected_vlans, &[0, 1]);

        let misses = last_obs_by_suffix(&obs, ".sw_a.multicastTable.misses");
        assert!(misses > 0.0, "[{label}] expected multicastTable.misses > 0");
        let s_log = stream_summary(&summary, "m_log");
        match action {
            UnknownMulticast::Drop => {
                assert_eq!(s_log.frames_delivered, 0);
                assert!(s_log.frames_lost > 0);
                assert!(obs
                    .events
                    .iter()
                    .any(|e| e.kind == EventKind::Drop && e.note == "multicast table miss"));
            }
            UnknownMulticast::Flood => {
                assert!(s_log.frames_delivered > 0);
                assert_eq!(s_log.frames_lost, 0);
                // VLAN-100 non-member ecu_fus receives flooded multicast, while VLAN-200-only mcu must not.
                assert!(last_obs_by_suffix(&obs, ".ecu_fus.stack.unwantedFrames") > 0.0);
                assert_eq!(last_obs_by_suffix(&obs, ".mcu.stack.unwantedFrames"), 0.0);
            }
        }
    }
}

#[test]
fn mutation_gptp_clock_drift_step_and_relay_chain() {
    // 1. High crystal drift (+-100 ppm) & large initial offsets (+-500 us) on both domains.
    {
        let mut net = build_realistic_base_network("high_drift_offset", true);
        net.sim.duration_s = Seconds(3.0);
        net.sim.warmup_s = Seconds(1.0);
        for (node, drift, off) in [
            ("ecu_cam", 95.0, 0.0),
            ("sw_a", -100.0, 500e-6),
            ("ecu_fus", 100.0, -500e-6),
            ("ecu_aux", -90.0, 450e-6),
            ("mcu", 85.0, -400e-6),
            ("logger", -100.0, 500e-6),
            ("gm_b", -80.0, 0.0),
            ("sw_b", 100.0, -500e-6),
        ] {
            let clk = net.clock_mut(node).unwrap();
            clk.drift_ppm = Some(drift);
            clk.start_offset_s = Some(Seconds(off));
        }
        if let Some(DeviceMut::Station(st)) = net.node_mut("logger").map(|n| n.device_mut()) {
            st.other_clocks[0].clock.drift_ppm = Some(100.0);
            st.other_clocks[0].clock.start_offset_s = Some(us(-500.0));
        }
        net.satisfy(
            "SyncA",
            "dom_a",
            RequirementKind::SyncAccuracy {
                max_offset_s: us(2.0),
                settle_time_s: Seconds(1.0),
            },
        );
        net.satisfy(
            "SyncB",
            "dom_b",
            RequirementKind::SyncAccuracy {
                max_offset_s: us(2.0),
                settle_time_s: Seconds(1.0),
            },
        );

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);
        assert_summary_and_observer_invariants("high_drift_offset", &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants("high_drift_offset", &recs, &expected_vlans, &[0, 1]);
        assert!(
            summary.status.is_pass(),
            "high drift sync failed: {:?}",
            summary.requirements
        );
    }

    // 2. TimeSource::External with mid-run TimeStep on Domain B (negative and positive steps).
    //    Verify Domain A is unaffected and logger cross_domain error recovers!
    for step_s in [-3.5e-3, 5.0e-3] {
        let label = format!("ext_timestep_{step_s:+.1e}");
        let mut net_quiet = build_realistic_base_network(&label, true);
        net_quiet.sim.duration_s = Seconds(4.0);
        net_quiet.sim.warmup_s = Seconds(1.0);
        net_quiet.gptp.time_source = TimeSource::External;
        net_quiet.other_domains[0].time_source = TimeSource::External;

        let mut net_step = net_quiet.clone();
        net_step.other_domains[0].time_steps = vec![TimeStep {
            at_s: Seconds(2.0),
            by_s: Seconds(step_s),
        }];

        let (sum_q, obs_q, _, spec_q) =
            run_with_capture(net_quiet.to_spec().unwrap(), &["*.logger.*"]);
        let spec_s = net_step.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec_s);
        let (sum_s, obs_s, recs_s, spec_s) = run_with_capture(spec_s, &[]);

        assert_summary_and_observer_invariants(&label, &sum_q, &obs_q, &spec_q);
        assert_summary_and_observer_invariants(&label, &sum_s, &obs_s, &spec_s);
        assert_pcapng_and_wire_invariants(&label, &recs_s, &expected_vlans, &[0, 1]);

        // Domain A clocks must remain identical despite Domain B stepping.
        for node in ["sw_a", "ecu_fus", "ecu_aux", "mcu", "logger"] {
            assert_eq!(
                format!("{:?}", clock_summary(&sum_s, node, Some("dom_a"))),
                format!("{:?}", clock_summary(&sum_q, node, Some("dom_a"))),
                "[{label}] Domain A clock on `{node}` changed when Domain B stepped"
            );
        }

        // Domain B logger clock re-locks after the step and cross_domain recovers.
        let log_b = clock_summary(&sum_s, "logger", Some("dom_b"));
        assert_eq!(log_b.servo_state, "locked", "[{label}] {log_b:?}");
        assert!(
            log_b.max_abs_offset_after_settle_s > step_s.abs() * 0.9,
            "[{label}] expected transient offset spike on Domain B: {log_b:?}"
        );
        let [cross] = sum_s.cross_domain.as_slice() else {
            panic!("[{label}] expected 1 cross_domain entry");
        };
        assert!(
            cross.last_error_s.abs() < 1e-6,
            "[{label}] logger cross_domain did not recover: {cross:?}"
        );
        let end_off = last_obs_by_suffix(&obs_s, ".logger.clock1.domains[dom_b].trueOffsetFromGm");
        assert!(
            end_off.abs() < 1e-6,
            "[{label}] logger.clock1 did not re-converge after step: {end_off}"
        );
        assert_eq!(
            last_obs_by_suffix(&obs_s, ".gm_b.clock.domains[dom_b].timeBaseIndicator"),
            1.0
        );
    }

    // 3. 2-hop ECU relay chain: GM -> sw -> ecu1(relay) -> ecu2(relay) -> mcu + Domain B on logger.eth1.
    //    Test both GptpProfile::automotive() (static asCapable) and standard() (dynamic Pdelay asCapable).
    for as_static in [true, false] {
        let label = if as_static {
            "relay_chain_2hop_static"
        } else {
            "relay_chain_2hop_dynamic_pdelay"
        };
        let mut net = Network::new(label);

        let mut gm = Ecu::default();
        gm.station.grandmaster_capable = true;
        gm.station.clock.drift_ppm = Some(10.0);
        gm.station.clock.domains = vec!["dom_a".into()];
        net.add_node("gm", gm);

        let mut sw = Bridge::with_ports(3);
        sw.clock.drift_ppm = Some(-15.0);
        sw.clock.domains = vec!["dom_a".into()];
        net.add_node("sw", sw);

        let mut ecu1 = Ecu::default();
        ecu1.station.gptp_relay = true;
        ecu1.station.eth = EthPort::named("eth0");
        ecu1.station.other_ports = vec![EthPort::named("eth1")];
        ecu1.station.clock.drift_ppm = Some(-35.0);
        ecu1.station.clock.start_offset_s = Some(us(80.0));
        ecu1.station.clock.domains = vec!["dom_a".into()];
        net.add_node("ecu1", ecu1);

        let mut ecu2 = Ecu::default();
        ecu2.station.gptp_relay = true;
        ecu2.station.eth = EthPort::named("eth0");
        ecu2.station.other_ports = vec![EthPort::named("eth1")];
        ecu2.station.clock.drift_ppm = Some(40.0);
        ecu2.station.clock.start_offset_s = Some(us(-90.0));
        ecu2.station.clock.domains = vec!["dom_a".into()];
        net.add_node("ecu2", ecu2);

        let mut mcu = Mcu {
            cores: Some(4),
            ..Mcu::default()
        };
        mcu.station.clock.drift_ppm = Some(-20.0);
        mcu.station.clock.start_offset_s = Some(us(120.0));
        mcu.station.clock.domains = vec!["dom_a".into()];
        net.add_node("mcu", mcu);

        let mut gm_b = Ecu::default();
        gm_b.station.grandmaster_capable = true;
        gm_b.station.clock.drift_ppm = Some(-25.0);
        gm_b.station.clock.domains = vec!["dom_b".into()];
        net.add_node("gm_b", gm_b);

        let mut logger = EndStation {
            eth: EthPort::named("eth0"),
            other_ports: vec![EthPort::named("eth1")],
            time_domain: Some("dom_a".into()),
            ..EndStation::default()
        };
        logger.clock.drift_ppm = Some(12.0);
        logger.clock.domains = vec!["dom_a".into()];
        logger.other_clocks = vec![PortClock {
            name: "clock1".into(),
            port: "eth1".into(),
            clock: PtpClock {
                drift_ppm: Some(-45.0),
                domains: vec!["dom_b".into()],
                ..PtpClock::default()
            },
        }];
        net.add_node("logger", logger);

        net.connect("l_gm_sw", ("gm", "eth"), ("sw", "p1"))
            .propagation_delay_s = ns(40.0);
        net.connect("l_sw_ecu1", ("sw", "p2"), ("ecu1", "eth0"))
            .propagation_delay_s = ns(50.0);
        net.connect("l_ecu1_ecu2", ("ecu1", "eth1"), ("ecu2", "eth0"))
            .propagation_delay_s = ns(30.0);
        net.connect("l_ecu2_mcu", ("ecu2", "eth1"), ("mcu", "eth"))
            .propagation_delay_s = ns(25.0);
        net.connect("l_sw_log0", ("sw", "p3"), ("logger", "eth0"))
            .propagation_delay_s = ns(35.0);
        net.connect("l_gmb_log1", ("gm_b", "eth"), ("logger", "eth1"))
            .propagation_delay_s = ns(30.0);

        let mut prof_a = GptpProfile::automotive();
        prof_a.domain_number = 0;
        prof_a.log_sync_interval = -4;
        prof_a.log_pdelay_req_interval = -1;
        prof_a.as_capable_static = as_static;

        let mut prof_b = GptpProfile::automotive().in_domain(24);
        prof_b.log_sync_interval = -4;
        prof_b.log_pdelay_req_interval = -1;
        prof_b.as_capable_static = as_static;

        net.gptp = GptpDomain {
            name: "dom_a".into(),
            grandmaster: Some("gm".into()),
            profile: prof_a,
            sync_links: vec![
                sync_link("l_gm_sw", "gm"),
                sync_link("l_sw_ecu1", "sw"),
                sync_link("l_ecu1_ecu2", "ecu1"),
                sync_link("l_ecu2_mcu", "ecu2"),
                sync_link("l_sw_log0", "sw"),
            ],
            ..GptpDomain::default()
        };
        net.other_domains.push(GptpDomain {
            name: "dom_b".into(),
            grandmaster: Some("gm_b".into()),
            profile: prof_b,
            sync_links: vec![sync_link("l_gmb_log1", "gm_b")],
            ..GptpDomain::default()
        });

        net.sim.duration_s = Seconds(4.0);
        net.sim.warmup_s = Seconds(1.5);
        net.sim.trace_level = TraceLevel::Full;
        net.satisfy(
            "SyncA",
            "dom_a",
            RequirementKind::SyncAccuracy {
                max_offset_s: us(1.0),
                settle_time_s: Seconds(1.5),
            },
        );
        net.satisfy(
            "SyncB",
            "dom_b",
            RequirementKind::SyncAccuracy {
                max_offset_s: us(1.0),
                settle_time_s: Seconds(1.5),
            },
        );

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);

        assert_summary_and_observer_invariants(label, &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants(label, &recs, &expected_vlans, &[0, 24]);
        assert!(
            summary.status.is_pass(),
            "[{label}] reqs failed: {:?}",
            summary.requirements
        );

        for (node, dom) in [
            ("sw", "dom_a"),
            ("ecu1", "dom_a"),
            ("ecu2", "dom_a"),
            ("mcu", "dom_a"),
            ("logger", "dom_a"),
            ("logger", "dom_b"),
        ] {
            let c = clock_summary(&summary, node, Some(dom));
            assert_eq!(c.servo_state, "locked", "[{label}] {node} {dom}: {c:?}");
            assert!(
                c.max_abs_offset_after_settle_s < 1e-6,
                "[{label}] {node} {dom}: {c:?}"
            );
        }

        // Verify gPTP Sync/Follow_Up frames for BOTH domain 0 and domain 24 exist in PCAPNG.
        let has_dom_sync = |dom: u8| {
            recs.iter().any(|r| {
                let b = r.packet.bytes();
                b.get(12..14) == Some(&[0x88, 0xf7]) && (b[14] & 0x0f) == 0x0 && b[18] == dom
            })
        };
        assert!(has_dom_sync(0), "[{label}] missing domain 0 Sync frames");
        assert!(has_dom_sync(24), "[{label}] missing domain 24 Sync frames");
    }
}

#[test]
fn mutation_backpressure_fifo_overrun_and_logger_sink() {
    // 1. Tight MIPI rx_fifo_bytes -> fifo_drops > 0 + observer fifoDrops parity.
    {
        let mut net = build_realistic_base_network("mipi_fifo_bp", true);
        net.sim.duration_s = ms(350.0);
        net.mipi_channel(MipiChannelSpec {
            name: "cam_vc0".into(),
            camera: "front".into(),
            ecu: "ecu_cam".into(),
            port: "csi0".into(),
            virtual_channel: 0,
            lanes: 4,
            lane_rate_bps: gbps(1.0),
            frame_rate_hz: Hertz(30.0),
            phase_s: Seconds(0.0),
            active_fraction: 0.6,
            bytes_per_frame: Bytes(80_000.0),
            rx_fifo_bytes: Some(Bytes(120_000.0)),
            sync: FrameSync::FreeRunning,
            drift_ppm: None,
        });
        net.mipi_channel(MipiChannelSpec {
            name: "cam_vc1".into(),
            camera: "wide".into(),
            ecu: "ecu_cam".into(),
            port: "csi0".into(),
            virtual_channel: 1,
            lanes: 4,
            lane_rate_bps: gbps(1.0),
            frame_rate_hz: Hertz(30.0),
            phase_s: ms(5.0), // overlaps cam_vc0 in shared 120 KB FIFO -> 160 KB > 120 KB
            active_fraction: 0.6,
            bytes_per_frame: Bytes(80_000.0),
            rx_fifo_bytes: Some(Bytes(120_000.0)),
            sync: FrameSync::FreeRunning,
            drift_ppm: None,
        });
        let s = net.stream("cam_log", "ecu_cam", "logger.eth0");
        s.bytes_per_frame = Some(kib(1.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0 / 30.0)),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            vid: Some(100),
            ..Packetization::default()
        });
        net.pipeline(PipelineSpec {
            name: "p_cam0".into(),
            ecu: "ecu_cam".into(),
            trigger: PipelineTrigger::MipiChannel {
                channel: "cam_vc0".into(),
            },
            processing_delay: fixed_dist(1e-3),
            decimation: 1,
            max_in_flight: None,
            emits: vec!["cam_log".into()],
        });

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);
        assert_summary_and_observer_invariants("mipi_fifo_bp", &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants("mipi_fifo_bp", &recs, &expected_vlans, &[0, 1]);

        let vc1 = summary
            .mipi_channels
            .iter()
            .find(|c| c.name == "cam_vc1")
            .unwrap();
        assert!(vc1.fifo_drops > 0, "expected fifo_drops > 0: {vc1:?}");
        assert_eq!(
            last_obs_by_suffix(&obs, ".mipi[cam_vc1].fifoDrops") as u64,
            vc1.fifo_drops
        );
    }

    // 2. Tight ECU max_in_flight = Some(1) with slow compute -> overrun_drops > 0.
    for delay in [
        fixed_dist(0.028),
        Dist {
            kind: DistKind::Normal,
            mean: ms(28.0),
            spread: ms(4.0),
            bound: ms(40.0),
        },
    ] {
        let label = match delay.kind {
            DistKind::Fixed => "overrun_fixed",
            _ => "overrun_normal",
        };
        let mut net = build_realistic_base_network(label, true);
        net.sim.duration_s = ms(400.0);
        net.mipi_channel(MipiChannelSpec {
            name: "fast_cam".into(),
            camera: "front".into(),
            ecu: "ecu_cam".into(),
            port: "csi0".into(),
            virtual_channel: 0,
            lanes: 4,
            lane_rate_bps: gbps(1.5),
            frame_rate_hz: Hertz(60.0), // 16.67 ms period < 28 ms compute
            phase_s: Seconds(0.0),
            active_fraction: 0.2,
            bytes_per_frame: Bytes(100_000.0),
            rx_fifo_bytes: None,
            sync: FrameSync::FreeRunning,
            drift_ppm: None,
        });
        let s = net.stream("det_out", "ecu_cam", "mcu");
        s.bytes_per_frame = Some(Bytes(512.0));
        s.release = Some(Release {
            period_s: Some(Seconds(1.0 / 60.0)),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            vid: Some(200),
            pcp: 5,
            ..Packetization::default()
        });
        net.pipeline(PipelineSpec {
            name: "pipe_capped".into(),
            ecu: "ecu_cam".into(),
            trigger: PipelineTrigger::MipiChannel {
                channel: "fast_cam".into(),
            },
            processing_delay: delay,
            decimation: 1,
            max_in_flight: Some(1),
            emits: vec!["det_out".into()],
        });

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);
        assert_summary_and_observer_invariants(label, &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants(label, &recs, &expected_vlans, &[0, 1]);

        let p = &summary.pipelines[0];
        assert!(
            p.overrun_drops > 0,
            "[{label}] expected overrun_drops > 0: {p:?}"
        );
        assert_eq!(
            last_obs_by_suffix(&obs, ".pipelines[pipe_capped].overrunDrops") as u64,
            p.overrun_drops
        );
    }

    // 3. Tight Logger PC rx_sink_rate_bps / rx_sink_buffer_b -> storage_drops > 0 + StorageBufferFull note.
    //    Test both unfragmented (MTU=1500) and fragmented (MTU=576) streams hitting the logger sink!
    for mtu in [1500.0, 576.0] {
        let label = format!("logger_sink_mtu_{mtu:.0}");
        let mut net = build_realistic_base_network(&label, true);
        net.sim.duration_s = ms(200.0);
        if let Some(DeviceMut::Station(st)) = net.node_mut("logger").map(|n| n.device_mut()) {
            st.stack.rx_sink_rate_bps = Some(mbps(10.0)); // 10 Mbps disk write budget
            st.stack.rx_sink_buffer_b = Some(Bytes(12_000.0)); // 12 KB buffer
        }
        let s = net.stream("heavy_log", "ecu_cam", "logger.eth0");
        s.bytes_per_frame = Some(Bytes(24_000.0));
        s.release = Some(Release {
            period_s: Some(ms(4.0)), // 250 Hz * 24 KB = 48 Mbps >> 10 Mbps sink
            phase_s: ms(1.0),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s.packetization = Some(Packetization {
            mtu_b: Bytes(mtu),
            udp_payload_b: Bytes(1400.0),
            vlan_tagged: true,
            vid: Some(100),
            pcp: 2,
            ..Packetization::default()
        });

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);
        assert_summary_and_observer_invariants(&label, &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants(&label, &recs, &expected_vlans, &[0, 1]);

        assert!(
            summary.storage_drops > 0,
            "[{label}] expected storage_drops > 0: {summary:?}"
        );
        assert!(
            obs.events
                .iter()
                .any(|e| e.kind == EventKind::Drop && e.note == "storage buffer full"),
            "[{label}] expected StorageBufferFull (`storage buffer full`) in observer events"
        );
        let st = stream_summary(&summary, "heavy_log");
        assert!(
            st.frames_lost > 0,
            "[{label}] expected frames_lost > 0: {st:?}"
        );
    }

    // 4. Combined triple-backpressure stress: MIPI FIFO + ECU overrun + Logger storage sink + Switch queue.
    {
        let mut net = build_realistic_base_network("triple_backpressure", true);
        net.sim.duration_s = ms(350.0);
        net.sim.warmup_s = ms(50.0);
        if let Some(DeviceMut::Bridge(b)) = net.node_mut("sw_a").map(|n| n.device_mut()) {
            b.egress.queue_capacity_b = Some(Bytes(4_000.0));
        }
        if let Some(DeviceMut::Station(st)) = net.node_mut("logger").map(|n| n.device_mut()) {
            st.stack.rx_sink_rate_bps = Some(mbps(8.0));
            st.stack.rx_sink_buffer_b = Some(Bytes(8_000.0));
        }
        net.mipi_channel(MipiChannelSpec {
            name: "cam_main".into(),
            camera: "front".into(),
            ecu: "ecu_cam".into(),
            port: "csi0".into(),
            virtual_channel: 0,
            lanes: 4,
            lane_rate_bps: gbps(1.0),
            frame_rate_hz: Hertz(50.0),
            phase_s: Seconds(0.0),
            active_fraction: 0.5,
            bytes_per_frame: Bytes(60_000.0),
            rx_fifo_bytes: Some(Bytes(90_000.0)),
            sync: FrameSync::DomainClock {
                domain: Some("dom_a".into()),
            },
            drift_ppm: None,
        });
        net.mipi_channel(MipiChannelSpec {
            name: "cam_side".into(),
            camera: "side".into(),
            ecu: "ecu_cam".into(),
            port: "csi0".into(),
            virtual_channel: 1,
            lanes: 4,
            lane_rate_bps: gbps(1.0),
            frame_rate_hz: Hertz(50.0),
            phase_s: ms(2.0),
            active_fraction: 0.5,
            bytes_per_frame: Bytes(60_000.0),
            rx_fifo_bytes: Some(Bytes(90_000.0)),
            sync: FrameSync::FreeRunning,
            drift_ppm: Some(40.0),
        });
        let s_log = net.stream("triple_log", "ecu_cam", "logger.eth0");
        s_log.bytes_per_frame = Some(Bytes(10_000.0));
        s_log.release = Some(Release {
            period_s: Some(ms(20.0)),
            pattern: TxPattern::SingleBurst,
            ..Release::default()
        });
        s_log.packetization = Some(Packetization {
            mtu_b: Bytes(576.0),
            udp_payload_b: Bytes(1400.0),
            vid: Some(100),
            ..Packetization::default()
        });
        net.pipeline(PipelineSpec {
            name: "triple_pipe".into(),
            ecu: "ecu_cam".into(),
            trigger: PipelineTrigger::MipiChannel {
                channel: "cam_main".into(),
            },
            processing_delay: fixed_dist(0.025), // > 20 ms period -> overrun_drops > 0
            decimation: 1,
            max_in_flight: Some(1),
            emits: vec!["triple_log".into()],
        });

        let spec = net.to_spec().unwrap();
        let expected_vlans = expected_port_vlans_from_spec(&spec);
        let (summary, obs, recs, spec) = run_with_capture(spec, &[]);
        assert_summary_and_observer_invariants("triple_backpressure", &summary, &obs, &spec);
        assert_pcapng_and_wire_invariants("triple_backpressure", &recs, &expected_vlans, &[0, 1]);

        assert!(summary.mipi_channels[1].fifo_drops > 0);
        assert!(summary.pipelines[0].overrun_drops > 0);
        assert!(summary.storage_drops > 0);
    }
}
