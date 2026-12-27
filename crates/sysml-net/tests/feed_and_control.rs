//! Comprehensive tests for streaming PCAPNG ingestion (`feed`), bidirectional gPTP port
//! channeling, sensor/MCU TX replacement, L2-less bridge forwarding, `RingCaptureSink`, and the
//! AI-agent JSON `ControlSession` (`control`).

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use serde_json::json;
use sysml_net::capture::{CaptureRecord, CaptureSink, Direction, RingCaptureSink};
use sysml_net::control::{
    ApplyMode, ControlCommand, ControlEvent, ControlRequest, ControlSession, PatchKind, PatchOp,
    SubscriptionTopic, CONTROL_PROTOCOL_VERSION,
};
use sysml_net::feed::{
    encode_rsys_custom_block, parse_rsys_custom_block, ExternalPtpMode, FeedConfig, FeedMode,
    HeaderRewrite, PcapNgFeeder, PortFeedConfig, RsysCustomBlock, SyncCredit, PCAPNG_CUSTOM_BLOCK,
    RSYS_PEN,
};
use sysml_net::net::reference::{baseline8, EcuPart};
use sysml_net::net::{
    gbps, mbps, ms, Bridge, Bytes, DeviceMut, DeviceRef, DynamicValue, EthPort, GptpProfile, Hertz,
    LawInputs, Mcu, NetNode, Network, Packetization, Release, Seconds, Sensor, TcamAction,
    TcamRule, TraceLevel,
};
use sysml_net::packet::{PacketBytes, PacketProvenance};
use sysml_net::sim::{ExternalDelivery, LiveSim};
use sysml_net::spec::{Dist, FrameSync, MipiChannelSpec, PipelineSpec, PipelineTrigger};
use sysml_net::wire::{self, ETH_IPV4, ETH_PTP, GPTP_MAC};
use sysml_sim::des::SimTimeNs;

// ---------------------------------------------------------------------------------------------
// PCAPNG test builders (LE and BE)
// ---------------------------------------------------------------------------------------------

fn write_u16(out: &mut Vec<u8>, v: u16, le: bool) {
    out.extend_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
}
fn write_u32(out: &mut Vec<u8>, v: u32, le: bool) {
    out.extend_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
}
fn write_u64(out: &mut Vec<u8>, v: u64, le: bool) {
    out.extend_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
}
fn wrap_block(kind: u32, body: &[u8], le: bool) -> Vec<u8> {
    let total = (body.len() + 12) as u32;
    let mut b = Vec::with_capacity(total as usize);
    write_u32(&mut b, kind, le);
    write_u32(&mut b, total, le);
    b.extend_from_slice(body);
    write_u32(&mut b, total, le);
    b
}
fn push_opt(body: &mut Vec<u8>, code: u16, val: &[u8], le: bool) {
    write_u16(body, code, le);
    write_u16(body, val.len() as u16, le);
    body.extend_from_slice(val);
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
}
fn shb(le: bool, section_len: u64) -> Vec<u8> {
    let mut body = Vec::new();
    write_u32(&mut body, 0x1A2B_3C4D, le);
    write_u16(&mut body, 1, le);
    write_u16(&mut body, 0, le);
    write_u64(&mut body, section_len, le);
    wrap_block(0x0A0D_0D0A, &body, le)
}
fn idb(
    le: bool,
    linktype: u16,
    snaplen: u32,
    name: Option<&str>,
    tsresol: Option<u8>,
    tsoffset_s: Option<i64>,
) -> Vec<u8> {
    let mut body = Vec::new();
    write_u16(&mut body, linktype, le);
    write_u16(&mut body, 0, le);
    write_u32(&mut body, snaplen, le);
    if let Some(n) = name {
        push_opt(&mut body, 2, n.as_bytes(), le);
    }
    if let Some(r) = tsresol {
        push_opt(&mut body, 9, &[r], le);
    }
    if let Some(off) = tsoffset_s {
        let bytes = if le {
            off.to_le_bytes()
        } else {
            off.to_be_bytes()
        };
        push_opt(&mut body, 14, &bytes, le);
    }
    push_opt(&mut body, 0, &[], le);
    wrap_block(1, &body, le)
}
fn epb(le: bool, if_id: u32, ts: u64, frame: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    write_u32(&mut body, if_id, le);
    write_u32(&mut body, (ts >> 32) as u32, le);
    write_u32(&mut body, ts as u32, le);
    write_u32(&mut body, frame.len() as u32, le);
    write_u32(&mut body, frame.len() as u32, le);
    body.extend_from_slice(frame);
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
    wrap_block(6, &body, le)
}
fn spb(le: bool, frame: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    write_u32(&mut body, frame.len() as u32, le);
    body.extend_from_slice(frame);
    while !body.len().is_multiple_of(4) {
        body.push(0);
    }
    wrap_block(3, &body, le)
}
fn eth_data(dst: [u8; 6], src: [u8; 6], vlan: Option<(u8, u16)>, payload_len: usize) -> Vec<u8> {
    let mut f = wire::eth_header(dst, src, vlan, ETH_IPV4);
    f.resize(f.len() + payload_len.max(46), 0x5a);
    f
}
fn eth_ptp(
    src: [u8; 6],
    tag: Option<(u8, u16)>,
    msg: &wire::PtpMsg,
    hdr: &wire::PtpHeader,
) -> Vec<u8> {
    let mut f = wire::eth_header(GPTP_MAC, src, tag, ETH_PTP);
    f.extend(wire::ptp_message(msg, hdr));
    f
}
fn decode_base64(input: &str) -> Vec<u8> {
    fn val(b: u8) -> u8 {
        match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("bad base64 byte {b}"),
        }
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for c in bytes.chunks(4) {
        let a = val(c[0]) as u32;
        let b = val(c[1]) as u32;
        let triple = (a << 18) | (b << 12);
        out.push((triple >> 16) as u8);
        if c[2] != b'=' {
            let d = val(c[2]) as u32;
            let triple = triple | (d << 6);
            out.push((triple >> 8) as u8);
            if c[3] != b'=' {
                let e = val(c[3]) as u32;
                out.push((triple | e) as u8);
            }
        }
    }
    out
}

/// Simple Sensor node wrapper.
#[derive(Debug, Clone)]
struct SimpleSensor(Sensor);
impl NetNode for SimpleSensor {
    fn type_name(&self) -> &str {
        "SimpleSensor"
    }
    fn has_laws(&self) -> bool {
        false
    }
    fn device(&self) -> DeviceRef<'_> {
        DeviceRef::Sensor(&self.0)
    }
    fn device_mut(&mut self) -> DeviceMut<'_> {
        DeviceMut::Sensor(&mut self.0)
    }
    fn clone_node(&self) -> Box<dyn NetNode> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// Simple MCU node wrapper.
#[derive(Debug, Clone)]
struct SimpleMcu(Mcu);
impl NetNode for SimpleMcu {
    fn type_name(&self) -> &str {
        "SimpleMcu"
    }
    fn has_laws(&self) -> bool {
        false
    }
    fn device(&self) -> DeviceRef<'_> {
        DeviceRef::Mcu(&self.0)
    }
    fn device_mut(&mut self) -> DeviceMut<'_> {
        DeviceMut::Mcu(&mut self.0)
    }
    fn clone_node(&self) -> Box<dyn NetNode> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

/// Custom ECU node with active laws (`has_laws() == true`) to test law preservation.
#[derive(Debug, Clone)]
struct LawEcu {
    ecu: EcuPart,
    steps: u64,
}
impl NetNode for LawEcu {
    fn type_name(&self) -> &str {
        "LawEcu"
    }
    fn has_laws(&self) -> bool {
        true
    }
    fn step_laws(&mut self, _inputs: &LawInputs) {
        self.steps += 1;
    }
    fn dynamic_values(&self) -> Vec<DynamicValue> {
        vec![DynamicValue {
            name: "lawSteps",
            unit: "1",
            value: self.steps as f64,
        }]
    }
    fn device(&self) -> DeviceRef<'_> {
        self.ecu.device()
    }
    fn device_mut(&mut self) -> DeviceMut<'_> {
        self.ecu.device_mut()
    }
    fn clone_node(&self) -> Box<dyn NetNode> {
        Box::new(self.clone())
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

fn mini_sensor_net(duration_s: f64) -> Network {
    let mut net = Network::new("feed_test");
    let mut s = Sensor::default();
    s.station.eth = EthPort::named("eth");
    s.frame_rate_hz = Some(Hertz(100.0));
    s.avg_data_rate_bps = Some(mbps(1.0));
    s.release = Release {
        period_s: Some(ms(10.0)),
        ..Release::default()
    };
    s.packetization = Packetization {
        udp_payload_b: Bytes(1000.0),
        ..Packetization::default()
    };
    net.add_node("cam1", SimpleSensor(s));

    let mut mcu = Mcu::default();
    mcu.station.eth = EthPort::named("eth");
    mcu.station.grandmaster_capable = true;
    net.add_node("mcu1", SimpleMcu(mcu));

    let mut ecu = EcuPart::default();
    ecu.ecu.station.eth = EthPort::named("eth");
    net.add_node("ecu1", ecu);

    net.add_node("sw1", Bridge::with_ports(3));
    net.connect("l_cam", ("cam1", "eth"), ("sw1", "p1"));
    net.connect("l_mcu", ("mcu1", "eth"), ("sw1", "p2"));
    net.connect("l_ecu", ("ecu1", "eth"), ("sw1", "p3"));

    net.stream("cam_stream", "cam1", "ecu1");
    let mcu_s = net.stream("mcu_stream", "mcu1", "ecu1");
    mcu_s.release = Some(Release {
        period_s: Some(ms(10.0)),
        ..Release::default()
    });
    mcu_s.bytes_per_frame = Some(Bytes(512.0));
    mcu_s.packetization = Some(Packetization {
        udp_payload_b: Bytes(512.0),
        ..Packetization::default()
    });

    net.gptp.name = "gptp".into();
    net.gptp.grandmaster = Some("mcu1".into());
    net.gptp.profile = GptpProfile {
        log_sync_interval: -3,
        log_pdelay_req_interval: -1,
        as_capable_static: false,
        ..GptpProfile::default()
    };
    net.sim.duration_s = Seconds(duration_s);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;
    net
}

// ---------------------------------------------------------------------------------------------
// 1. PcapNgFeeder & RSYS custom blocks
// ---------------------------------------------------------------------------------------------

#[test]
fn rsys_custom_blocks_round_trip_and_reject_bad_payloads() {
    let wm = RsysCustomBlock::Watermark {
        up_to_ns: 123_456_789,
    };
    let wm_block = encode_rsys_custom_block(&wm);
    assert_eq!(
        u32::from_le_bytes(wm_block[0..4].try_into().unwrap()),
        PCAPNG_CUSTOM_BLOCK
    );
    let len = u32::from_le_bytes(wm_block[4..8].try_into().unwrap()) as usize;
    assert_eq!(len, wm_block.len());
    assert_eq!(
        u32::from_le_bytes(wm_block[len - 4..len].try_into().unwrap()) as usize,
        len
    );
    assert_eq!(
        parse_rsys_custom_block(&wm_block[8..len - 4]).unwrap(),
        Some(wm)
    );

    let sc = RsysCustomBlock::SyncCredit(SyncCredit {
        consumed_bytes: 9999,
        free_bytes: 4096,
        queued_frames: 12,
        sim_now_ns: 42_000,
        gm_tai_ns: 1_767_225_637_000_000_123,
        gm_rate_ratio: 1.0 + 2.5e-6,
        replay_speed: 0.1,
    });
    let sc_block = encode_rsys_custom_block(&sc);
    let sc_len = sc_block.len();
    assert_eq!(
        parse_rsys_custom_block(&sc_block[8..sc_len - 4]).unwrap(),
        Some(sc)
    );

    // Foreign PEN returns Ok(None)
    let foreign = [0x01u8, 0x02, 0x03, 0x04, 0, 0, 0, 0];
    assert_eq!(parse_rsys_custom_block(&foreign).unwrap(), None);

    // Error paths
    assert!(parse_rsys_custom_block(&[1, 2]).is_err());
    let mut bad_ver = RSYS_PEN.to_le_bytes().to_vec();
    bad_ver.extend_from_slice(&[99, 1, 0, 0]);
    assert!(parse_rsys_custom_block(&bad_ver).is_err());
    let mut short_rsys = RSYS_PEN.to_le_bytes().to_vec();
    short_rsys.extend_from_slice(&[1, 1]);
    assert!(parse_rsys_custom_block(&short_rsys).is_err());
    let mut bad_tag = RSYS_PEN.to_le_bytes().to_vec();
    bad_tag.extend_from_slice(&[1, 77, 0, 0]);
    assert!(parse_rsys_custom_block(&bad_tag).is_err());
    let mut trunc_wm = RSYS_PEN.to_le_bytes().to_vec();
    trunc_wm.extend_from_slice(&[1, 1, 0, 0, 0, 0]);
    assert!(parse_rsys_custom_block(&trunc_wm).is_err());
    let mut trunc_sc = RSYS_PEN.to_le_bytes().to_vec();
    trunc_sc.extend_from_slice(&[1, 2, 0, 0]);
    trunc_sc.resize(20, 0);
    assert!(parse_rsys_custom_block(&trunc_sc).is_err());
}

#[test]
fn feeder_endian_tsresol_tsoffset_chunk_splits_and_errors() {
    let base_epoch_s = 1_767_225_637u64; // 2026 Unix epoch (> 1.7e18 ns)
    let frame = eth_data([0x02, 0, 0, 0, 0, 1], [0x02, 0, 0, 0, 0, 2], None, 64);

    // Build LE stream with 2026 ns precision, negative offset, unknown blocks, foreign custom
    // block, non-Ethernet IDB, unmapped Ethernet IDB, Watermark, SPB, and a BE reconnect section.
    let mut stream = Vec::new();
    stream.extend(shb(true, u64::MAX));
    stream.extend(idb(true, 1, 0, Some("cam1.eth"), Some(9), Some(0)));
    stream.extend(idb(true, 1, 0, Some("unmapped"), Some(6), None));
    stream.extend(idb(true, 101, 0, Some("raw_ip"), Some(9), None)); // non-Ethernet
    let t0 = base_epoch_s * 1_000_000_000 + 111;
    stream.extend(epb(true, 0, t0, &frame));
    stream.extend(epb(true, 0, t0 + 1, &frame)); // exact 1 ns delta at 2026 epoch!
    stream.extend(epb(true, 0, t0 - 50, &frame)); // out-of-order clamped
    stream.extend(epb(true, 1, 1_000, &frame)); // unmapped eth
    stream.extend(epb(true, 2, 1_000, &frame)); // non-eth ignored
    stream.extend(spb(true, &frame)); // SPB on iface 0
                                      // Foreign custom block + ISB (type 5) skipped cleanly
    let mut foreign_body = vec![0xaa, 0xbb, 0xcc, 0xdd, 1, 2, 3, 4];
    stream.extend(wrap_block(PCAPNG_CUSTOM_BLOCK, &foreign_body, true));
    foreign_body.resize(16, 0);
    stream.extend(wrap_block(5, &foreign_body, true));
    stream.extend(encode_rsys_custom_block(&RsysCustomBlock::Watermark {
        up_to_ns: 500_000,
    }));
    // Second section: Big-Endian with finite section length, resets IDB table, binary 2^-10 resol
    let mut be_sec = Vec::new();
    be_sec.extend(idb(
        false,
        1,
        65535,
        Some("sensor_be"),
        Some(0x80 | 10),
        Some(-2),
    ));
    let raw_bin = (base_epoch_s + 2) << 10; // minus 2 s offset => base_epoch_s s
    be_sec.extend(epb(false, 0, raw_bin + 1, &frame));
    stream.extend(shb(false, be_sec.len() as u64));
    stream.extend(be_sec);

    let cfg = FeedConfig {
        ports: vec![
            PortFeedConfig {
                if_name: "sensor_be".into(),
                node: "cam1".into(),
                port: "eth".into(),
                mode: FeedMode::Replace,
                ptp: ExternalPtpMode::Channel,
                rewrite: None,
                default_pcp: 3,
            },
            PortFeedConfig {
                if_name: "cam1.eth".into(),
                node: "cam1".into(),
                port: "eth".into(),
                mode: FeedMode::Replace,
                ptp: ExternalPtpMode::Channel,
                rewrite: None,
                default_pcp: 3,
            },
        ],
        t_anchor_ns: 1_000,
        feed_scale: 1.0,
        ..FeedConfig::default()
    };

    // Parse all at once vs 1-byte and 7-byte chunks: identical stats & horizon.
    let mut full = PcapNgFeeder::new(cfg.clone()).unwrap();
    full.push_bytes(&stream).unwrap();

    let mut one_byte = PcapNgFeeder::new(cfg.clone()).unwrap();
    for ch in stream.chunks(1) {
        one_byte.push_bytes(ch).unwrap();
    }

    let mut seven_byte = PcapNgFeeder::new(cfg.clone()).unwrap();
    let mut cur = Cursor::new(&stream);
    while !seven_byte.stats().eof {
        seven_byte.read_from(&mut cur, 7).unwrap();
    }

    assert_eq!(full.stats().packets_parsed, 5);
    assert_eq!(full.stats().packets_dropped_unmapped, 1);
    assert_eq!(full.stats().out_of_order_clamped, 1);
    assert!(full.sim_horizon_ns() >= 500_000);
    assert_eq!(one_byte.stats().packets_parsed, full.stats().packets_parsed);
    assert_eq!(one_byte.stats().out_of_order_clamped, 1);
    assert_eq!(
        seven_byte.stats().packets_parsed,
        full.stats().packets_parsed
    );
    assert_eq!(seven_byte.sim_horizon_ns(), u64::MAX);

    // Verify exact 1 ns delta survived into LiveSim injection timestamps!
    let net = mini_sensor_net(0.01);
    // Keep cam1 and ecu1 reachable via L2-less bridge using modeled MACs
    let dst_mac = wire::port_mac(1, 0); // ecu1
    let mut precise_stream = Vec::new();
    precise_stream.extend(shb(true, u64::MAX));
    precise_stream.extend(idb(true, 1, 0, Some("cam1.eth"), Some(9), None));
    let exact_frame = eth_data(dst_mac, [0x02, 0, 0, 0, 0, 99], None, 64);
    precise_stream.extend(epb(true, 0, t0, &exact_frame));
    precise_stream.extend(epb(true, 0, t0 + 1, &exact_frame));
    precise_stream.extend(epb(true, 0, t0 + 1_000, &exact_frame));
    let mut live = LiveSim::new(net.clone()).unwrap();
    let mut pf = PcapNgFeeder::new(FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "cam1.eth".into(),
            node: "cam1".into(),
            port: "eth".into(),
            mode: FeedMode::Replace,
            ptp: ExternalPtpMode::Channel,
            rewrite: None,
            default_pcp: 2,
        }],
        t_anchor_ns: 100,
        feed_scale: 0.5, // slows timestamps by 2x
        ..FeedConfig::default()
    })
    .unwrap();
    pf.push_bytes(&precise_stream).unwrap();
    let seen = Arc::new(Mutex::new(Vec::<ExternalDelivery>::new()));
    let seen_cb = Arc::clone(&seen);
    live.set_external_rx_handler(Box::new(move |d| seen_cb.lock().unwrap().push(d)));
    assert_eq!(pf.drain_into(&mut live, u64::MAX).unwrap(), 3);
    live.run_until(0.005).unwrap();
    let got = seen.lock().unwrap();
    assert_eq!(got.len(), 3);
    // 1_000 ns / 0.5 = 2_000 ns delta between first and third packet arrival
    let delta_first_third = got[2].time_ns - got[0].time_ns;
    assert!(
        (1_900..=2_100).contains(&delta_first_third),
        "expected ~2000 ns delta with feed_scale=0.5, got {delta_first_third}"
    );
    let _ = net.sim;

    // Malformed streams
    assert!(PcapNgFeeder::new(FeedConfig {
        feed_scale: 0.0,
        ..FeedConfig::default()
    })
    .is_err());
    let mut f = PcapNgFeeder::new(FeedConfig::default()).unwrap();
    assert!(f.push_bytes(&idb(true, 1, 0, None, None, None)).is_err()); // before SHB
    let mut bad_magic = shb(true, u64::MAX);
    bad_magic[8..12].copy_from_slice(&0xdead_beefu32.to_le_bytes());
    let mut f = PcapNgFeeder::new(FeedConfig::default()).unwrap();
    assert!(f.push_bytes(&bad_magic).is_err());
    let mut bad_trail = shb(true, u64::MAX);
    let blen = bad_trail.len();
    bad_trail[blen - 4..blen].copy_from_slice(&999u32.to_le_bytes());
    let mut f = PcapNgFeeder::new(FeedConfig::default()).unwrap();
    assert!(f.push_bytes(&bad_trail).is_err());
    let mut f = PcapNgFeeder::new(FeedConfig::default()).unwrap();
    let mut unaligned = shb(true, u64::MAX);
    unaligned[4..8].copy_from_slice(&13u32.to_le_bytes());
    assert!(f.push_bytes(&unaligned).is_err());
    // EPB referencing unknown interface
    let mut bad_if = shb(true, u64::MAX);
    bad_if.extend(epb(true, 9, 100, &frame));
    let mut f = PcapNgFeeder::new(FeedConfig::default()).unwrap();
    assert!(f.push_bytes(&bad_if).is_err());
}

#[test]
fn feeder_backpressure_header_rewrite_pool_and_resolutions() {
    let mut raw = Vec::new();
    raw.extend(shb(true, u64::MAX));
    raw.extend(idb(true, 1, 0, Some("*"), Some(3), None)); // decimal ms (10^-3)
    let untagged = eth_data([0, 0, 0, 0, 0, 0], [0, 0, 0, 0, 0, 0], None, 64);
    let tagged = eth_data([0, 0, 0, 0, 0, 0], [0, 0, 0, 0, 0, 0], Some((1, 5)), 64);
    raw.extend(epb(true, 0, 10, &untagged));
    raw.extend(epb(true, 0, 12, &tagged));
    raw.extend(epb(true, 0, 14, &untagged)); // dropped by max_queued_frames = 2

    let mut feeder = PcapNgFeeder::new(FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "*".into(),
            node: "cam1".into(),
            port: "eth".into(),
            mode: FeedMode::Replace,
            ptp: ExternalPtpMode::Channel,
            rewrite: Some(HeaderRewrite {
                src_mac: Some([0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0x01]),
                dst_mac: Some(wire::port_mac(1, 0)),
                vlan_id: Some(77),
                pcp: Some(5),
            }),
            default_pcp: 0,
        }],
        max_queued_frames: 2,
        pool_retained: 8,
        ..FeedConfig::default()
    })
    .unwrap();
    feeder.push_bytes(&raw).unwrap();
    assert_eq!(feeder.stats().packets_parsed, 3);
    assert_eq!(feeder.stats().packets_dropped_backpressure, 1);
    assert_eq!(feeder.sim_horizon_ns(), 4_000_000); // 14-10 = 4 ms

    let mut net = mini_sensor_net(0.01);
    net.port_mut("ecu1", "eth").unwrap().vlans = vec![1, 77];
    let mut live = LiveSim::new(net).unwrap();
    let seen = Arc::new(Mutex::new(Vec::<ExternalDelivery>::new()));
    let cb = Arc::clone(&seen);
    live.set_external_rx_handler(Box::new(move |d| cb.lock().unwrap().push(d)));
    assert_eq!(feeder.drain_into(&mut live, u64::MAX).unwrap(), 2);
    live.run_until(0.005).unwrap();
    let delivered = seen.lock().unwrap();
    assert_eq!(delivered.len(), 2);
    for d in delivered.iter() {
        let b = d.packet.bytes();
        assert_eq!(&b[0..6], &wire::port_mac(1, 0));
        assert_eq!(&b[6..12], &[0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0x01]);
        assert_eq!(&b[12..14], &[0x81, 0x00]);
        let tci = u16::from_be_bytes([b[14], b[15]]);
        assert_eq!((tci >> 13) as u8, 5);
        assert_eq!(tci & 0x0fff, 77);
    }
    drop(delivered);
    drop(live);
    drop(seen);
    // All pooled external buffers returned to the pool on drop.
    assert!(feeder.stats().pool_recycled >= 2);
}

fn credits(bytes: &[u8]) -> Vec<SyncCredit> {
    let (mut at, mut out) = (0, Vec::new());
    while at < bytes.len() {
        let word = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let len = word(at + 4) as usize;
        if word(at) == PCAPNG_CUSTOM_BLOCK {
            if let Some(RsysCustomBlock::SyncCredit(c)) =
                parse_rsys_custom_block(&bytes[at + 8..at + len - 4]).unwrap()
            {
                out.push(c);
            }
        }
        at += len;
    }
    out
}

/// A producer that keeps to the credit never loses a frame, and hears when there is room again
/// although it sends nothing in the meantime.
#[test]
fn credit_covers_the_frame_limit_and_returns_when_the_queue_drains() {
    let port = PortFeedConfig {
        if_name: "*".into(),
        node: "cam1".into(),
        port: "eth".into(),
        mode: FeedMode::Replace,
        ptp: ExternalPtpMode::Channel,
        rewrite: None,
        default_pcp: 0,
    };
    let mut feeder = PcapNgFeeder::new(FeedConfig {
        ports: vec![port],
        max_queued_frames: 64,
        ..FeedConfig::default()
    })
    .unwrap();
    let mut live = LiveSim::new(mini_sensor_net(1.0)).unwrap();
    let mut head = shb(true, u64::MAX);
    head.extend(idb(true, 1, 0, Some("x"), Some(9), None));
    feeder.push_bytes(&head).unwrap();
    let mut credit = credits(&feeder.poll_tx_bytes(&live, 1.0, false))
        .pop()
        .unwrap()
        .free_bytes as usize;
    // The smallest frames there are: the frame limit is reached long before the byte limit.
    let mut ts = 0;
    loop {
        let block = epb(
            true,
            0,
            ts,
            &[0x01, 0, 0x5e, 0, 0, 1, 2, 0, 0, 0, 0, 1, 8, 0],
        );
        if block.len() > credit {
            break;
        }
        credit -= block.len();
        feeder.push_bytes(&block).unwrap();
        ts += 1000;
    }
    assert_eq!(feeder.stats().packets_parsed, 64);
    assert_eq!(feeder.stats().packets_dropped_backpressure, 0);
    let last = credits(&feeder.poll_tx_bytes(&live, 1.0, false));
    assert_eq!(last.last().unwrap().free_bytes, 0);
    assert!(credits(&feeder.poll_tx_bytes(&live, 1.0, false)).is_empty());
    // Nothing more arrives, but the run takes the queue.
    feeder.drain_into(&mut live, u64::MAX).unwrap();
    let again = credits(&feeder.poll_tx_bytes(&live, 1.0, false));
    assert!(again.last().expect("a new credit").free_bytes > 0);
}

/// A capture-time watermark counts from the first packet, whatever the capture's clock says.
#[test]
fn capture_watermark_is_relative_to_the_first_packet() {
    let mark = |up_to_ns| encode_rsys_custom_block(&RsysCustomBlock::CaptureWatermark { up_to_ns });
    let t0 = 1_767_225_637_000_000_000;
    let mut feeder = PcapNgFeeder::new(FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "*".into(),
            node: "cam1".into(),
            port: "eth".into(),
            mode: FeedMode::Replace,
            ptp: ExternalPtpMode::Channel,
            rewrite: None,
            default_pcp: 0,
        }],
        t_anchor_ns: 5_000,
        feed_scale: 2.0,
        ..FeedConfig::default()
    })
    .unwrap();
    let mut head = shb(true, u64::MAX);
    head.extend(idb(true, 1, 0, Some("x"), Some(9), None));
    head.extend(mark(t0));
    feeder.push_bytes(&head).unwrap();
    assert_eq!(feeder.sim_horizon_ns(), 5_000, "only up to the anchor");
    feeder
        .push_bytes(&epb(
            true,
            0,
            t0,
            &eth_data([1, 0, 0x5e, 0, 0, 1], [2; 6], None, 64),
        ))
        .unwrap();
    feeder.push_bytes(&mark(t0 + 8_000)).unwrap();
    assert_eq!(feeder.sim_horizon_ns(), 9_000);
    feeder.push_bytes(&mark(t0 + 2_000)).unwrap();
    assert_eq!(feeder.sim_horizon_ns(), 9_000, "never goes back");
}

// ---------------------------------------------------------------------------------------------
// 2. Sensor/MCU output replacement, L2-less bridge fallback, bidirectional gPTP channeling
// ---------------------------------------------------------------------------------------------

#[test]
fn sensor_and_mcu_replace_suppress_synthetic_and_unmute_resumes() {
    let mut net = mini_sensor_net(0.05);
    // Add a periodic ECU/MCU pipeline emitting mcu_stream to verify release_stream_once muting.
    net.pipelines.push(PipelineSpec {
        name: "mcu_pipe".into(),
        ecu: "mcu1".into(),
        trigger: PipelineTrigger::Periodic {
            fps: Hertz(100.0),
            phase_s: Seconds(0.0),
            sync: FrameSync::FreeRunning,
            inputs: Vec::new(),
            require_fresh_input: false,
        },
        processing_delay: Dist::default(),
        decimation: 1,
        max_in_flight: None,
        emits: vec!["mcu_stream".into()],
    });
    net.mipi_channels.push(MipiChannelSpec {
        name: "dummy_mipi".into(),
        camera: "cam1".into(),
        ecu: "ecu1".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.5),
        frame_rate_hz: Hertz(30.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.5,
        bytes_per_frame: Bytes(1000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });

    let mut live = LiveSim::new(net).unwrap();
    live.set_port_external_mode("cam1", "eth", true, false)
        .unwrap();
    live.set_port_external_mode("mcu1", "eth", true, false)
        .unwrap();
    assert_eq!(
        live.port_external_mode("cam1", "eth").unwrap(),
        (true, false)
    );

    let seen = Arc::new(Mutex::new(0usize));
    let cb = Arc::clone(&seen);
    live.set_external_rx_handler(Box::new(move |_| *cb.lock().unwrap() += 1));

    // Inject external packet from cam1 to ecu1
    let mut raw = Vec::new();
    raw.extend(shb(true, u64::MAX));
    raw.extend(idb(true, 1, 0, Some("cam1.eth"), Some(9), None));
    let ecu1_ix = live.sim().spec.node_index("ecu1").unwrap();
    raw.extend(epb(
        true,
        0,
        1_000_000,
        &eth_data(
            wire::port_mac(ecu1_ix, 0),
            [0x02, 0, 0, 0, 0, 0xaa],
            None,
            64,
        ),
    ));
    let mut feeder = PcapNgFeeder::new(FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "cam1.eth".into(),
            node: "cam1".into(),
            port: "eth".into(),
            mode: FeedMode::Replace,
            ptp: ExternalPtpMode::Ignore,
            rewrite: None,
            default_pcp: 0,
        }],
        ..FeedConfig::default()
    })
    .unwrap();
    feeder.push_bytes(&raw).unwrap();
    feeder.drain_into(&mut live, u64::MAX).unwrap();

    live.run_until(0.025).unwrap();
    assert_eq!(*seen.lock().unwrap(), 1);
    for st in &live.sim().spec.streams {
        let ssum = live
            .sim()
            .obs
            .history(&format!("feed_test.{}.framesReleased", st.name))
            .map(|h| h.last().map(|x| x.1).unwrap_or(0.0))
            .unwrap_or(0.0);
        assert_eq!(
            ssum, 0.0,
            "stream {} should be muted in Replace mode",
            st.name
        );
    }

    // Unmute cam1 and mcu1: synthetic streams must resume cleanly.
    live.set_port_external_mode("cam1", "eth", false, false)
        .unwrap();
    live.set_port_external_mode("mcu1", "eth", false, false)
        .unwrap();
    let sum = live.finish().unwrap();
    assert!(sum.streams.iter().all(|s| s.frames_released > 0));
    assert_eq!(sum.external_delivered, 1);

    // Overlay mode keeps both synthetic and external frames.
    let mut overlay = LiveSim::new(mini_sensor_net(0.03)).unwrap();
    overlay
        .set_port_external_mode("cam1", "eth", false, false)
        .unwrap();
    let ecu1_ix = overlay.sim().spec.node_index("ecu1").unwrap();
    let pkt = Arc::new(sysml_net::net::packet::Packet::from_external(
        eth_data(
            wire::port_mac(ecu1_ix, 0),
            [0x02, 0, 0, 0, 0, 0xbb],
            None,
            64,
        ),
        128,
    ));
    overlay
        .inject_external(5_000_000, "cam1", "eth", pkt, 0)
        .unwrap();
    let osum = overlay.finish().unwrap();
    assert_eq!(osum.external_delivered, 1);
    assert!(osum.streams.iter().all(|s| s.frames_released > 0));
}

#[test]
fn l2less_bridge_forwarding_unicast_multicast_unknown_and_tcam_only() {
    let mut net = mini_sensor_net(0.01);
    let mut live = LiveSim::new(net.clone()).unwrap();
    let ecu1_ix = live.sim().spec.node_index("ecu1").unwrap();
    let ecu_mac = wire::port_mac(ecu1_ix, 0);
    let delivered = Arc::new(Mutex::new(Vec::<String>::new()));
    let dcb = Arc::clone(&delivered);
    live.set_external_rx_handler(Box::new(move |d| dcb.lock().unwrap().push(d.node)));

    // 1. Unicast to modeled ecu1 MAC -> delivered to ecu1 only.
    let u = Arc::new(sysml_net::net::packet::Packet::from_external(
        eth_data(ecu_mac, [0x02, 0, 0, 0, 0, 0x99], None, 128),
        128,
    ));
    live.inject_external(0, "cam1", "eth", u, 0).unwrap();
    // 2. Multicast -> fanned out to mcu1 and ecu1 (shared SRAM single copy).
    let m = Arc::new(sysml_net::net::packet::Packet::from_external(
        eth_data(
            [0x01, 0x00, 0x5e, 1, 2, 3],
            [0x02, 0, 0, 0, 0, 0x99],
            None,
            128,
        ),
        128,
    ));
    live.inject_external(1_000_000, "cam1", "eth", m, 0)
        .unwrap();
    // 3. Unknown unicast -> dropped (L2ForwardingDrop).
    let unk = Arc::new(sysml_net::net::packet::Packet::from_external(
        eth_data(
            [0x02, 0xff, 0xff, 0, 0, 1],
            [0x02, 0, 0, 0, 0, 0x99],
            None,
            128,
        ),
        128,
    ));
    live.inject_external(2_000_000, "cam1", "eth", unk, 0)
        .unwrap();

    let sum = live.finish().unwrap();
    assert_eq!(sum.external_delivered, 3); // 1 unicast + 2 mcast recipients
    let mut nodes = delivered.lock().unwrap().clone();
    nodes.sort();
    assert_eq!(nodes, vec!["ecu1", "ecu1", "mcu1"]);

    // tcam_only bridge must still drop unmatched external frames.
    let mut tcam_br = Bridge::with_ports(3);
    tcam_br.tcam_only = true;
    tcam_br.tcam.push(TcamRule {
        name: "drop_all".into(),
        ingress_ports: Vec::new(),
        match_envelope: false,
        normalize_untagged: false,
        counter: None,
        ingress_vlan: None,
        offset: 12,
        mask: vec![0xff, 0xff],
        value: vec![0x08, 0x00],
        action: TcamAction::Drop,
    });
    if let DeviceMut::Bridge(b) = net.node_mut("sw1").unwrap().device_mut() {
        *b = tcam_br;
    }
    let mut tlive = LiveSim::new(net).unwrap();
    let u = Arc::new(sysml_net::net::packet::Packet::from_external(
        eth_data(ecu_mac, [0x02, 0, 0, 0, 0, 0x99], None, 64),
        128,
    ));
    tlive.inject_external(0, "cam1", "eth", u, 0).unwrap();
    assert_eq!(tlive.finish().unwrap().external_delivered, 0);
}

#[test]
fn bidirectional_gptp_channel_slave_and_gm_modes() {
    // Part A: external slave sensor (cam1) with peer switch (sw1) sending Pdelay_Req -> channeled OUT.
    let net = mini_sensor_net(3.0);
    let mut live = LiveSim::new(net).unwrap();
    let epoch_s = live.sim().spec.gptp.ptp_epoch_s;
    let cfg = FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "cam1.eth".into(),
            node: "cam1".into(),
            port: "eth".into(),
            mode: FeedMode::Replace,
            ptp: ExternalPtpMode::Channel,
            rewrite: None,
            default_pcp: 7,
        }],
        ..FeedConfig::default()
    };
    let mut feeder = PcapNgFeeder::new(cfg).unwrap();
    feeder.apply_port_modes(&mut live).unwrap();
    feeder.attach_ptp_egress(&mut live);

    live.run_until(0.8).unwrap();
    let tx1 = feeder.poll_tx_bytes(&live, 1.0, false);
    assert!(
        !tx1.is_empty(),
        "expected channeled Pdelay_Req + SyncCredit"
    );
    assert!(feeder.stats().ptp_emitted > 0);

    // Parse outbound PCAPNG back with a second PcapNgFeeder to verify valid PCAPNG + SyncCredit.
    let mut parser = PcapNgFeeder::new(FeedConfig::default()).unwrap();
    parser.push_bytes(&tx1).unwrap();
    // Ensure reset_tx_stream re-emits SHB on next poll.
    feeder.reset_tx_stream();
    let tx_reset = feeder.poll_tx_bytes(&live, 0.5, true);
    assert_eq!(&tx_reset[0..4], &0x0A0D_0D0Au32.to_le_bytes());

    // Find Pdelay_Req inside tx1 bytes (skip blocks until EPB with 0x88f7).
    let mut off = 0usize;
    let mut saw_pdelay_req = None;
    let mut saw_credit = false;
    while off + 12 <= tx1.len() {
        let bt = u32::from_le_bytes(tx1[off..off + 4].try_into().unwrap());
        let blen = u32::from_le_bytes(tx1[off + 4..off + 8].try_into().unwrap()) as usize;
        let body = &tx1[off + 8..off + blen - 4];
        if bt == 6 {
            let cap = u32::from_le_bytes(body[12..16].try_into().unwrap()) as usize;
            let eth = &body[20..20 + cap];
            if let Some((_, ptp_payload)) = wire::parse_eth_ptp_payload(eth) {
                let (m, h) = wire::parse_ptp_message(ptp_payload, epoch_s).unwrap();
                if matches!(m, wire::PtpMsg::PdelayReq) {
                    saw_pdelay_req = Some(h);
                }
            }
        } else if bt == PCAPNG_CUSTOM_BLOCK {
            if let Some(RsysCustomBlock::SyncCredit(c)) = parse_rsys_custom_block(body).unwrap() {
                assert_eq!(c.replay_speed, 1.0);
                saw_credit = true;
            }
        }
        off += blen;
    }
    let req_hdr = saw_pdelay_req.expect("expected sw1 Pdelay_Req channeled out");
    assert!(saw_credit, "expected SyncCredit block");

    // Feed Pdelay_Resp + Pdelay_Resp_Follow_Up back from external sensor -> sw1 becomes asCapable and emits Sync!
    let now_ns = live.sim().now_ns();
    let resp_hdr = wire::PtpHeader {
        domain: 0,
        source: (wire::clock_identity(0), 1),
        sequence_id: req_hdr.sequence_id,
        log_interval: 0x7f,
        epoch_s,
    };
    let resp = eth_ptp(
        wire::port_mac(0, 0),
        None,
        &wire::PtpMsg::PdelayResp {
            t2_ns: now_ns as f64,
            requester: req_hdr.source,
        },
        &resp_hdr,
    );
    let resp_fu = eth_ptp(
        wire::port_mac(0, 0),
        None,
        &wire::PtpMsg::PdelayRespFu {
            t3_ns: now_ns as f64 + 100.0,
            requester: req_hdr.source,
        },
        &resp_hdr,
    );
    let mut in_pcap = Vec::new();
    in_pcap.extend(shb(true, u64::MAX));
    in_pcap.extend(idb(true, 1, 0, Some("cam1.eth"), Some(9), None));
    in_pcap.extend(epb(true, 0, now_ns + 1_000, &resp));
    in_pcap.extend(epb(true, 0, now_ns + 2_000, &resp_fu));
    feeder.push_bytes(&in_pcap).unwrap();
    feeder.drain_into(&mut live, u64::MAX).unwrap();
    live.run_until(1.2).unwrap();
    let tx2 = feeder.poll_tx_bytes(&live, 1.0, false);
    assert!(!tx2.is_empty());

    // Part B: external GM MCU (mcu1) channeling Sync + Follow_Up + Pdelay_Resp into simulated sw1/ecu1.
    let mut gm_net = mini_sensor_net(2.0);
    gm_net.gptp.profile.as_capable_static = true;
    let mut gm_live = LiveSim::new(gm_net).unwrap();
    let gm_epoch = gm_live.sim().spec.gptp.ptp_epoch_s;
    let mut gm_feeder = PcapNgFeeder::new(FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "mcu1.eth".into(),
            node: "mcu1".into(),
            port: "eth".into(),
            mode: FeedMode::Replace,
            ptp: ExternalPtpMode::Channel,
            rewrite: None,
            default_pcp: 7,
        }],
        ..FeedConfig::default()
    })
    .unwrap();
    gm_feeder.apply_port_modes(&mut gm_live).unwrap();
    gm_feeder.attach_ptp_egress(&mut gm_live);

    let mut gm_pcap = Vec::new();
    gm_pcap.extend(shb(true, u64::MAX));
    gm_pcap.extend(idb(true, 1, 0, Some("mcu1.eth"), Some(9), None));
    for seq in 1..=8u16 {
        let t = seq as u64 * 125_000_000;
        let h = wire::PtpHeader {
            domain: 0,
            source: (wire::clock_identity(2), 1),
            sequence_id: seq,
            log_interval: -3,
            epoch_s: gm_epoch,
        };
        gm_pcap.extend(epb(
            true,
            0,
            t,
            &eth_ptp(wire::port_mac(2, 0), None, &wire::PtpMsg::Sync, &h),
        ));
        gm_pcap.extend(epb(
            true,
            0,
            t + 10_000,
            &eth_ptp(
                wire::port_mac(2, 0),
                None,
                &wire::PtpMsg::FollowUp {
                    origin_ns: t as f64,
                    correction_ns: 0.0,
                    rate_ratio: 1.0,
                    time_base: wire::TimeBase::default(),
                },
                &h,
            ),
        ));
    }
    gm_feeder.push_bytes(&gm_pcap).unwrap();
    gm_feeder.drain_into(&mut gm_live, u64::MAX).unwrap();
    let gm_sum = gm_live.finish().unwrap();
    let ecu_clk = gm_sum.clocks.iter().find(|c| c.node == "ecu1").unwrap();
    assert!(
        ecu_clk.syncs_received > 0,
        "external GM Sync/Follow_Up should reach ecu1"
    );
    assert_eq!(gm_feeder.stats().ptp_injected, 16);

    // Verify ExternalPtpMode::Ignore drops 0x88f7 and PassAsData wraps as Payload::External.
    for (mode, expect_queued) in [
        (ExternalPtpMode::Ignore, 0),
        (ExternalPtpMode::PassAsData, 1),
    ] {
        let mut mf = PcapNgFeeder::new(FeedConfig {
            ports: vec![PortFeedConfig {
                if_name: "mcu1.eth".into(),
                node: "mcu1".into(),
                port: "eth".into(),
                mode: FeedMode::Overlay,
                ptp: mode,
                rewrite: None,
                default_pcp: 6,
            }],
            ..FeedConfig::default()
        })
        .unwrap();
        let mut p = Vec::new();
        p.extend(shb(true, u64::MAX));
        p.extend(idb(true, 1, 0, Some("mcu1.eth"), Some(9), None));
        let h = wire::PtpHeader {
            domain: 0,
            source: (wire::clock_identity(2), 1),
            sequence_id: 1,
            log_interval: -3,
            epoch_s: gm_epoch,
        };
        p.extend(epb(
            true,
            0,
            100,
            &eth_ptp(wire::port_mac(2, 0), None, &wire::PtpMsg::Sync, &h),
        ));
        mf.push_bytes(&p).unwrap();
        assert_eq!(mf.stats().queued_frames, expect_queued);
    }
}

// ---------------------------------------------------------------------------------------------
// 3. RingCaptureSink
// ---------------------------------------------------------------------------------------------

#[test]
fn ring_capture_evicts_filters_and_round_trips_pcapng() {
    let (mut sink, handle) = RingCaptureSink::new(180, 2);
    let rec = |t: u64, port: &str, len: usize| CaptureRecord {
        time: SimTimeNs(t),
        port: port.into(),
        direction: Direction::Egress,
        packet: PacketBytes::new(
            eth_data([1, 2, 3, 4, 5, 6], [6, 5, 4, 3, 2, 1], None, len),
            (14 + len.max(46)) as u32,
            PacketProvenance::Synthetic,
        )
        .unwrap(),
    };
    sink.record(&rec(100, "p1", 46)).unwrap(); // 60 B
    sink.record(&rec(200, "p2", 46)).unwrap(); // 60 B
    sink.record(&rec(300, "p1", 46)).unwrap(); // evicts t=100 (max_records=2)
    sink.record(&rec(400, "p1", 200)).unwrap(); // oversized (>180 B), dropped/evicted
    let st = handle.stats();
    assert_eq!(st.retained_records, 2);
    assert_eq!(st.retained_bytes, 120);
    assert_eq!(st.evicted_records, 2);
    assert_eq!(st.total_records, 4);

    let snap = handle
        .snapshot_pcapng(Some(&["p1".into()]), Some(250), Some(350))
        .unwrap();
    let mut reader = PcapNgFeeder::new(FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "*".into(),
            node: "cam1".into(),
            port: "eth".into(),
            mode: FeedMode::Overlay,
            ptp: ExternalPtpMode::Ignore,
            rewrite: None,
            default_pcp: 0,
        }],
        ..FeedConfig::default()
    })
    .unwrap();
    reader.push_bytes(&snap).unwrap();
    assert_eq!(reader.stats().packets_parsed, 1);

    handle.clear();
    assert_eq!(handle.stats().retained_records, 0);
    assert_eq!(handle.stats().retained_bytes, 0);
}

// ---------------------------------------------------------------------------------------------
// 4. ControlSession (all commands, live edits, structural restart, dry_run, laws, subscriptions)
// ---------------------------------------------------------------------------------------------

fn req(id: &str, cmd: ControlCommand) -> ControlRequest {
    ControlRequest {
        v: CONTROL_PROTOCOL_VERSION,
        id: id.into(),
        actor: Some("agent-test".into()),
        cmd,
    }
}

/// A service can be named in a patch, and its messages are no load that one can turn up.
#[test]
fn a_service_is_changed_by_name() {
    let mut net = mini_sensor_net(0.2);
    let events = net.streams[0].name.clone();
    let server = net.streams[0].talker.split('.').next().unwrap().to_string();
    net.service("svc", &server, &[&events]);
    let mut sess = ControlSession::new(LiveSim::new(net).unwrap());
    let patch = ControlCommand::Patch {
        ops: vec![PatchOp {
            op: PatchKind::Set,
            path: "services.svc.eventgroup_id".into(),
            value: Some(json!(7)),
        }],
        apply_mode: ApplyMode::LiveOnly,
        dry_run: true,
        expected_revision: None,
    };
    let reply = sess.handle(req("svc", patch));
    assert_eq!(reply.result.expect("a result")["structural"], true);
    let load = ControlCommand::SetMulticastLoad {
        talker: Some(server),
        multiplier: 2.0,
    };
    assert!(!sess.handle(req("load", load)).ok);
}

/// The first packet of a feeder that an agent sets up in a run under way is due at once.
#[test]
fn feeder_of_a_running_simulation_starts_now() {
    let live = LiveSim::new(mini_sensor_net(10.0)).unwrap();
    let mut session = ControlSession::new(live);
    let step = |dt_s| ControlCommand::Step {
        dt_s: Some(dt_s),
        until_s: None,
    };
    assert!(session.handle(req("a", step(3.0))).ok);
    let config = FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "*".into(),
            node: "cam1".into(),
            port: "eth".into(),
            mode: FeedMode::Replace,
            ptp: ExternalPtpMode::Channel,
            rewrite: None,
            default_pcp: 0,
        }],
        ..FeedConfig::default()
    };
    let configured = session.handle(req("f", ControlCommand::FeedConfigure { config }));
    assert!(configured.ok, "{configured:?}");

    let t0 = 1_767_225_637_000_000_000;
    let mut stream = shb(true, u64::MAX);
    stream.extend(idb(true, 1, 0, Some("x"), Some(9), None));
    let frame = eth_data([1, 0, 0x5e, 0, 0, 1], [2; 6], None, 64);
    for n in 0..100 {
        stream.extend(epb(true, 0, t0 + n * 1_000_000, &frame));
    }
    session.push_feed_bytes(&stream).unwrap();
    assert!(session.handle(req("b", step(0.05))).ok);
    let injected = session.feeder().unwrap().stats().packets_injected;
    assert!((49..=51).contains(&injected), "{injected}");
    assert!((session.live().now_s() - 3.05).abs() < 1e-6);
}

#[test]
fn control_session_inspect_live_patches_dry_run_and_laws() {
    let mut net = baseline8();
    // Replace ecu2 with LawEcu to verify law preservation across live edits vs structural restart.
    let ecu2 = EcuPart::default();
    let mut law_net = Network::new("law_demo");
    law_net.add_node(
        "ecu",
        LawEcu {
            ecu: ecu2,
            steps: 0,
        },
    );
    law_net.add_node("sw", Bridge::with_ports(2));
    law_net.connect("link1", ("ecu", "eth"), ("sw", "p1"));
    law_net.sim.duration_s = Seconds(1.0);
    law_net.sim.warmup_s = Seconds(0.0);
    let mut lsession = ControlSession::new(LiveSim::new(law_net).unwrap());

    // Subscribe to events
    let r = lsession.handle(req(
        "sub",
        ControlCommand::Subscribe {
            topics: vec![
                SubscriptionTopic::Changes,
                SubscriptionTopic::SimRestarted,
                SubscriptionTopic::FeedStats,
                SubscriptionTopic::Verdicts,
            ],
        },
    ));
    assert!(r.ok);

    // Live patch via dotted path preserves laws
    let r = lsession.handle(req(
        "lp1",
        ControlCommand::Patch {
            ops: vec![
                PatchOp {
                    op: PatchKind::Set,
                    path: "links.link1.bit_error_rate".into(),
                    value: Some(json!(1e-6)),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "links.link1.speed_bps".into(),
                    value: Some(json!(500e6)),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "nodes.ecu.clock.drift_ppm".into(),
                    value: Some(json!(12.5)),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "nodes.ecu.egress_shaper".into(),
                    value: Some(json!({ "rate_bps": 200e6, "burst_b": 4096.0 })),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "nodes.sw.bridge.shared_buffer_b".into(),
                    value: Some(json!(65536.0)),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "nodes.sw.ports.p1.pcp_to_queue".into(),
                    value: Some(json!([0, 0, 1, 1, 2, 2, 3, 7])),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "sim.duration_s".into(),
                    value: Some(json!(2.0)),
                },
            ],
            apply_mode: ApplyMode::LiveOnly,
            dry_run: false,
            expected_revision: Some(0),
        },
    ));
    assert!(r.ok, "live patch failed: {:?}", r.error);
    assert_eq!(r.result.unwrap()["restarted"], false);
    assert!(lsession.live().model().nodes[0].part.has_laws());

    // Step and verify law executed, then verify invalid live dry_run (duration < now_s) fails.
    let step_r = lsession.handle(req(
        "st",
        ControlCommand::Step {
            dt_s: Some(0.05),
            until_s: None,
        },
    ));
    assert!(step_r.ok);
    let bad_dry = lsession.handle(req(
        "bd",
        ControlCommand::Patch {
            ops: vec![PatchOp {
                op: PatchKind::Set,
                path: "sim.duration_s".into(),
                value: Some(json!(0.01)),
            }],
            apply_mode: ApplyMode::LiveOnly,
            dry_run: true,
            expected_revision: None,
        },
    ));
    assert!(!bad_dry.ok);
    assert_eq!(bad_dry.error.unwrap().code, "edit_failed");

    // Non-uniform queue_capacity_b rejected on dry_run and live edit.
    let non_uni = lsession.handle(req(
        "nu",
        ControlCommand::Patch {
            ops: vec![PatchOp {
                op: PatchKind::Set,
                path: "nodes.sw.ports.p1.queue_capacity_b".into(),
                value: Some(json!([1000.0, 2000.0, null, null, null, null, null, null])),
            }],
            apply_mode: ApplyMode::LiveOnly,
            dry_run: true,
            expected_revision: None,
        },
    ));
    assert!(!non_uni.ok);

    // Revision mismatch rejected
    let rev_err = lsession.handle(req(
        "rm",
        ControlCommand::Patch {
            ops: vec![],
            apply_mode: ApplyMode::LiveOnly,
            dry_run: true,
            expected_revision: Some(999),
        },
    ));
    assert!(!rev_err.ok);
    assert_eq!(rev_err.error.unwrap().code, "revision_mismatch");

    // Structural dry_run reports laws_preserved = false for LawEcu
    let s_dry = lsession.handle(req(
        "sd",
        ControlCommand::Patch {
            ops: vec![PatchOp {
                op: PatchKind::Set,
                path: "/sim/seed".into(),
                value: Some(json!(42)),
            }],
            apply_mode: ApplyMode::RestartIfNeeded,
            dry_run: true,
            expected_revision: None,
        },
    ));
    assert!(s_dry.ok);
    let sval = s_dry.result.unwrap();
    assert_eq!(sval["structural"], true);
    assert_eq!(sval["laws_preserved"], false);

    // Structural under LiveOnly rejected cleanly
    let s_rej = lsession.handle(req(
        "sr",
        ControlCommand::Patch {
            ops: vec![PatchOp {
                op: PatchKind::Set,
                path: "/sim/seed".into(),
                value: Some(json!(42)),
            }],
            apply_mode: ApplyMode::LiveOnly,
            dry_run: false,
            expected_revision: None,
        },
    ));
    assert!(!s_rej.ok);
    assert_eq!(s_rej.error.unwrap().code, "structural_change_required");

    // Baseline8 session: hello, get_schema, get_spec, get_state, check_network, export_rust,
    // restart preserving feed + ring capture, capture snapshot base64, stop/finish, boards.
    net.sim.duration_s = ms(200.0);
    net.sim.warmup_s = Seconds(0.0);
    let mut bsession = ControlSession::new(LiveSim::new(net.clone()).unwrap()).with_board_loader(
        Box::new(move |b| match b {
            0 => Ok(net.clone()),
            1 => Ok(mini_sensor_net(0.2)),
            _ => Err("bad".into()),
        }),
        0,
        2,
    );
    bsession.handle(req(
        "bsub",
        ControlCommand::Subscribe {
            topics: vec![
                SubscriptionTopic::Changes,
                SubscriptionTopic::SimRestarted,
                SubscriptionTopic::FeedStats,
                SubscriptionTopic::Verdicts,
            ],
        },
    ));
    assert!(bsession.handle(req("h", ControlCommand::Hello)).ok);
    let schema = bsession
        .handle(req("gs", ControlCommand::GetSchema))
        .result
        .unwrap();
    assert!(schema["topology"]["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "sw1"));
    assert!(bsession.handle(req("sp", ControlCommand::GetSpec)).ok);
    assert!(bsession.handle(req("st", ControlCommand::GetState)).ok);
    assert!(bsession.handle(req("ck", ControlCommand::CheckNetwork)).ok);
    let exp = bsession
        .handle(req(
            "ex",
            ControlCommand::ExportRust {
                fn_name: Some("b8_copy".into()),
                source: Some("test".into()),
            },
        ))
        .result
        .unwrap();
    assert!(exp["source"].as_str().unwrap().contains("fn b8_copy"));
    let exp = bsession
        .handle(req("exs", ControlCommand::ExportSysml))
        .result
        .unwrap();
    assert!(exp["source"].as_str().unwrap().contains("part baseline8 {"));

    // Configure feed and ring capture, then verify watermark clamps Step.
    assert!(
        bsession
            .handle(req(
                "fc",
                ControlCommand::FeedConfigure {
                    config: FeedConfig {
                        ports: vec![PortFeedConfig {
                            if_name: "a1.eth".into(),
                            node: "a1".into(),
                            port: "eth".into(),
                            mode: FeedMode::Replace,
                            ptp: ExternalPtpMode::Channel,
                            rewrite: None,
                            default_pcp: 0,
                        }],
                        ..FeedConfig::default()
                    },
                },
            ))
            .ok
    );
    assert!(bsession.handle(req("fs", ControlCommand::FeedStatus)).ok);
    assert!(
        bsession
            .handle(req(
                "cs",
                ControlCommand::CaptureStart {
                    ports: vec!["*.sw1.p1".into()],
                    max_bytes: Some(1024 * 1024),
                    max_records: Some(1000),
                },
            ))
            .ok
    );

    // Step clamped by feed watermark (0 ns before any packets/watermark)
    let clamped = bsession
        .handle(req(
            "cl",
            ControlCommand::Step {
                dt_s: Some(0.05),
                until_s: None,
            },
        ))
        .result
        .unwrap();
    assert_eq!(clamped["clamped_by_feed"], true);
    assert_eq!(clamped["now_s"], 0.0);

    // Push SHB + Watermark and advance, then capture snapshot decodes to valid PCAPNG
    let mut wm_stream = shb(true, u64::MAX);
    wm_stream.extend(encode_rsys_custom_block(&RsysCustomBlock::Watermark {
        up_to_ns: 20_000_000,
    }));
    bsession.push_feed_bytes(&wm_stream).unwrap();
    let advanced = bsession
        .handle(req(
            "ad",
            ControlCommand::Step {
                dt_s: None,
                until_s: Some(0.01),
            },
        ))
        .result
        .unwrap();
    assert_eq!(advanced["clamped_by_feed"], false);
    assert!(bsession.poll_feed_tx(true).len() >= 56);
    bsession.mark_feed_eof();

    // Structural patch under RestartIfNeeded preserves feed port mode & ring capture!
    let restart = bsession.handle(req(
        "rs",
        ControlCommand::Patch {
            ops: vec![PatchOp {
                op: PatchKind::Set,
                path: "/sim/seed".into(),
                value: Some(json!(7)),
            }],
            apply_mode: ApplyMode::RestartIfNeeded,
            dry_run: false,
            expected_revision: None,
        },
    ));
    assert!(restart.ok, "restart failed: {:?}", restart.error);
    assert_eq!(restart.result.unwrap()["restarted"], true);
    assert_eq!(
        bsession.live().port_external_mode("a1", "eth").unwrap(),
        (true, true)
    );
    bsession.handle(req(
        "st2",
        ControlCommand::Step {
            dt_s: Some(0.02),
            until_s: None,
        },
    ));
    let snap = bsession
        .handle(req(
            "sn",
            ControlCommand::CaptureSnapshot {
                ports: None,
                start_ns: None,
                end_ns: None,
            },
        ))
        .result
        .unwrap();
    let raw_snap = decode_base64(snap["pcapng_base64"].as_str().unwrap());
    assert_eq!(&raw_snap[0..4], &0x0A0D_0D0Au32.to_le_bytes());
    assert!(bsession.handle(req("cst", ControlCommand::CaptureStop)).ok);

    // Pause/resume/speed/finish/stop/select_board/reset/unsubscribe/bad JSON/bad version
    assert!(bsession.handle(req("p", ControlCommand::Pause)).ok);
    assert!(bsession.paused());
    assert!(bsession.handle(req("r", ControlCommand::Resume)).ok);
    assert!(!bsession.paused());
    assert!(
        bsession
            .handle(req("spd", ControlCommand::SetSpeed { speed: 0.25 }))
            .ok
    );
    assert!(
        !bsession
            .handle(req("bspd", ControlCommand::SetSpeed { speed: -1.0 }))
            .ok
    );
    assert!(bsession.handle(req("fin", ControlCommand::Finish)).ok);
    assert!(bsession.finished());
    // Invalid Step (both dt_s and until_s) rejected
    assert!(
        !bsession
            .handle(req(
                "bs",
                ControlCommand::Step {
                    dt_s: Some(0.01),
                    until_s: Some(0.05),
                },
            ))
            .ok
    );
    // SelectBoard with invalid index rejected
    assert!(
        !bsession
            .handle(req("sb_bad", ControlCommand::SelectBoard { board: 9 }))
            .ok
    );
    // SelectBoard(1) cleanly rejected because active feed maps a1.eth which board 1 lacks
    assert!(
        !bsession
            .handle(req("sb", ControlCommand::SelectBoard { board: 1 }))
            .ok
    );
    assert!(bsession.handle(req("rst", ControlCommand::Reset)).ok);
    assert!(!bsession.finished());
    // SetMulticastLoad error path on non-multicast talker
    assert!(
        !bsession
            .handle(req(
                "ml_bad",
                ControlCommand::SetMulticastLoad {
                    talker: Some("a1".into()),
                    multiplier: 2.0,
                },
            ))
            .ok
    );
    // Live max_frames update + non-uniform rejection
    assert!(
        bsession
            .handle(req(
                "mf_ok",
                ControlCommand::Patch {
                    ops: vec![
                        PatchOp {
                            op: PatchKind::Set,
                            path: "nodes.a1.ports.eth.max_frames".into(),
                            value: Some(json!(64)),
                        },
                        PatchOp {
                            op: PatchKind::Set,
                            path: "nodes.a1.ports.eth.queue_capacity_b".into(),
                            value: Some(json!([
                                8192.0, 8192.0, 8192.0, 8192.0, 8192.0, 8192.0, 8192.0, 8192.0
                            ])),
                        },
                    ],
                    apply_mode: ApplyMode::LiveOnly,
                    dry_run: false,
                    expected_revision: None,
                },
            ))
            .ok
    );
    assert!(bsession.handle(req("stp", ControlCommand::Stop)).ok);
    assert!(
        bsession
            .handle(req(
                "un",
                ControlCommand::Unsubscribe {
                    topics: vec![SubscriptionTopic::Changes],
                },
            ))
            .ok
    );
    let events = bsession.drain_events();
    assert!(events
        .iter()
        .any(|e| matches!(e, ControlEvent::SimRestarted { .. })));
    assert!(events
        .iter()
        .any(|e| matches!(e, ControlEvent::Verdicts { .. })));

    let bad_json: serde_json::Value =
        serde_json::from_str(&bsession.handle_json("{not json")).unwrap();
    assert_eq!(bad_json["ok"], false);
    assert_eq!(bad_json["error"]["code"], "invalid_request");

    let bad_ver: serde_json::Value =
        serde_json::from_str(&bsession.handle_json(r#"{"v":99,"id":"x","op":"hello"}"#)).unwrap();
    assert_eq!(bad_ver["ok"], false);
    assert_eq!(bad_ver["error"]["code"], "unsupported_version");

    let ok_json: serde_json::Value =
        serde_json::from_str(&bsession.handle_json(r#"{"v":1,"id":"ok","op":"hello"}"#)).unwrap();
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["id"], "ok");
}

#[test]
fn control_session_edge_paths_and_mutations() {
    let mut net = mini_sensor_net(0.2);
    // Add a port clock on ecu1, an extra gPTP domain, a MIPI channel, a pipeline, a requirement,
    // and a shared node-level egress.pcp_to_queue on sw1 to exercise all path/edit branches.
    if let DeviceMut::Bridge(b) = net.node_mut("sw1").unwrap().device_mut() {
        b.egress.pcp_to_queue = Some([0, 1, 2, 3, 4, 5, 6, 7]);
    }
    if let Some(st) = net.node_mut("ecu1").unwrap().device_mut().station_mut() {
        st.other_clocks.push(sysml_net::net::PortClock {
            name: "pclk".into(),
            port: "eth".into(),
            clock: sysml_net::net::PtpClock::default(),
        });
    }
    net.other_domains.push(sysml_net::net::GptpDomain {
        name: "dom2".into(),
        grandmaster: Some("mcu1".into()),
        profile: GptpProfile {
            domain_number: 1,
            ..GptpProfile::default()
        },
        ..sysml_net::net::GptpDomain::default()
    });
    net.mipi_channels.push(MipiChannelSpec {
        name: "m0".into(),
        camera: "cam1".into(),
        ecu: "ecu1".into(),
        port: "csi0".into(),
        virtual_channel: 0,
        lanes: 4,
        lane_rate_bps: gbps(1.5),
        frame_rate_hz: Hertz(30.0),
        phase_s: Seconds(0.0),
        active_fraction: 0.5,
        bytes_per_frame: Bytes(1000.0),
        rx_fifo_bytes: None,
        sync: FrameSync::FreeRunning,
        drift_ppm: None,
    });
    net.pipelines.push(PipelineSpec {
        name: "p0".into(),
        ecu: "ecu1".into(),
        trigger: PipelineTrigger::MipiChannel {
            channel: "m0".into(),
        },
        processing_delay: Dist::default(),
        decimation: 1,
        max_in_flight: None,
        emits: vec![],
    });
    net.requirements.push(sysml_net::net::Requirement {
        id: "R1".into(),
        by: "cam_stream".into(),
        kind: sysml_net::net::RequirementKind::StreamDeadline {
            max_loss_ratio: 0.01,
        },
        evidence: None,
    });

    let net_alt = mini_sensor_net(0.2);
    let mut sess = ControlSession::new(LiveSim::new(net.clone()).unwrap()).with_board_loader(
        Box::new(move |b| match b {
            0 => Ok(net.clone()),
            1 => Ok(net_alt.clone()),
            _ => Err("bad board".into()),
        }),
        0,
        2,
    );

    // Accessors & inactive feeder/capture paths
    let _ = sess.live_mut();
    assert!(sess.feeder().is_none());
    assert!(sess.feeder_mut().is_none());
    assert_eq!(sess.revision(), 0);
    assert_eq!(sess.speed(), 1.0);
    assert!(sess.subscriptions().is_empty());
    assert!(sess.push_feed_bytes(&[1, 2, 3]).is_err());
    assert!(sess.snapshot_capture_bytes(None, None, None).is_err());
    sess.mark_feed_eof();
    assert!(sess.poll_feed_tx(true).is_empty());
    assert!(!sess
        .handle(req("fs", ControlCommand::FeedStatus))
        .result
        .unwrap()["active"]
        .as_bool()
        .unwrap());

    // CaptureStart with empty port glob defaults to "*"
    assert!(
        sess.handle(req(
            "cs0",
            ControlCommand::CaptureStart {
                ports: vec![],
                max_bytes: None,
                max_records: None,
            },
        ))
        .ok
    );

    // Live updates: other_clocks drift, fabric_latency, egress_shaper Some->None,
    // shared egress pcp_to_queue materialization, link_speed_bps on port
    let r = sess.handle(req(
        "lv1",
        ControlCommand::Patch {
            ops: vec![
                PatchOp {
                    op: PatchKind::Replace,
                    path: "nodes.ecu1.other_clocks.pclk.drift_ppm".into(),
                    value: Some(json!(5.0)),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "nodes.sw1.bridge.fabric_latency".into(),
                    value: Some(
                        json!({ "kind": "fixed", "mean": 2e-6, "spread": 0.0, "bound": 0.0 }),
                    ),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "nodes.sw1.ports.p1.pcp_to_queue".into(),
                    value: Some(json!([0, 0, 1, 1, 2, 2, 3, 7])),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "nodes.cam1.egress_shaper".into(),
                    value: Some(json!({ "rate_bps": 100e6, "burst_b": 2048.0 })),
                },
                PatchOp {
                    op: PatchKind::Set,
                    path: "nodes.cam1.ports.eth.link_speed_bps".into(),
                    value: Some(json!(500e6)),
                },
            ],
            apply_mode: ApplyMode::LiveOnly,
            dry_run: false,
            expected_revision: None,
        },
    ));
    assert!(r.ok, "lv1 failed: {:?}", r.error);
    // Clear egress_shaper back to None
    assert!(
        sess.handle(req(
            "lv2",
            ControlCommand::Patch {
                ops: vec![PatchOp {
                    op: PatchKind::Set,
                    path: "nodes.cam1.egress_shaper".into(),
                    value: Some(json!(null)),
                }],
                apply_mode: ApplyMode::LiveOnly,
                dry_run: false,
                expected_revision: None,
            },
        ))
        .ok
    );

    // Non-uniform max_frames rejected on live dry_run
    assert!(
        !sess
            .handle(req(
                "mf_bad",
                ControlCommand::Patch {
                    ops: vec![PatchOp {
                        op: PatchKind::Set,
                        path: "nodes.sw1.ports.p1.max_frames".into(),
                        value: Some(json!(16)),
                    }],
                    apply_mode: ApplyMode::LiveOnly,
                    dry_run: true,
                    expected_revision: None,
                },
            ))
            .ok
    );

    // Dotted path resolution across streams, other_domains, mipi_channels, pipelines, requirements
    for path in [
        "streams.cam_stream.deadline_s",
        "other_domains.dom2.ptp_pcp",
        "mipi_channels.m0.frame_rate_hz",
        "pipelines.p0.decimation",
        "requirements.R1.max_loss_ratio",
    ] {
        let val = match path {
            "streams.cam_stream.deadline_s" => json!(0.05),
            "other_domains.dom2.ptp_pcp" => json!(6),
            "mipi_channels.m0.frame_rate_hz" => json!(60.0),
            "pipelines.p0.decimation" => json!(2),
            _ => json!(0.05),
        };
        let rr = sess.handle(req(
            path,
            ControlCommand::Patch {
                ops: vec![PatchOp {
                    op: PatchKind::Set,
                    path: path.into(),
                    value: Some(val),
                }],
                apply_mode: ApplyMode::LiveOnly,
                dry_run: true,
                expected_revision: None,
            },
        ));
        assert!(
            rr.ok && rr.result.unwrap()["structural"] == true,
            "{path}: {:?}",
            rr.error
        );
    }

    // Invalid paths & JSON ops
    for bad in [
        "",
        "nodes.nope.clock.drift_ppm",
        "nodes.ecu1.ports.nope.link_speed_bps",
        "nodes.ecu1.other_clocks.nope.drift_ppm",
        "links.nope.bit_error_rate",
        "streams.nope.deadline_s",
        "other_domains.nope.name",
        "mipi_channels.nope.lanes",
        "pipelines.nope.decimation",
        "services.nope.eventgroup_id",
        "requirements.NOPE.max_loss_ratio",
        "/missing/nested/key",
        "/nodes/999/name",
        "/nodes/not_an_index/name",
        "/system/sub",
    ] {
        assert!(
            !sess
                .handle(req(
                    "badp",
                    ControlCommand::Patch {
                        ops: vec![PatchOp {
                            op: PatchKind::Set,
                            path: bad.into(),
                            value: Some(json!(1)),
                        }],
                        apply_mode: ApplyMode::LiveOnly,
                        dry_run: true,
                        expected_revision: None,
                    },
                ))
                .ok,
            "expected error for path {bad}"
        );
    }
    // Missing value, missing replace key, Add/Remove array ops & bounds errors
    assert!(
        !sess
            .handle(req(
                "noval",
                ControlCommand::Patch {
                    ops: vec![PatchOp {
                        op: PatchKind::Set,
                        path: "/sim/seed".into(),
                        value: None,
                    }],
                    apply_mode: ApplyMode::LiveOnly,
                    dry_run: true,
                    expected_revision: None,
                },
            ))
            .ok
    );
    assert!(
        !sess
            .handle(req(
                "norep",
                ControlCommand::Patch {
                    ops: vec![PatchOp {
                        op: PatchKind::Replace,
                        path: "/sim/no_such_key".into(),
                        value: Some(json!(1)),
                    }],
                    apply_mode: ApplyMode::LiveOnly,
                    dry_run: true,
                    expected_revision: None,
                },
            ))
            .ok
    );
    assert!(
        sess.handle(req(
            "arr_rm",
            ControlCommand::Patch {
                ops: vec![
                    PatchOp {
                        op: PatchKind::Add,
                        path: "/warnings/-".into(),
                        value: Some(json!("w1")),
                    },
                    PatchOp {
                        op: PatchKind::Remove,
                        path: "/warnings/0".into(),
                        value: None,
                    },
                ],
                apply_mode: ApplyMode::LiveOnly,
                dry_run: true,
                expected_revision: None,
            },
        ))
        .ok
    );
    assert!(
        !sess
            .handle(req(
                "rm_oob",
                ControlCommand::Patch {
                    ops: vec![PatchOp {
                        op: PatchKind::Remove,
                        path: "/warnings/99".into(),
                        value: None,
                    }],
                    apply_mode: ApplyMode::LiveOnly,
                    dry_run: true,
                    expected_revision: None,
                },
            ))
            .ok
    );
    assert!(
        !sess
            .handle(req(
                "rm_miss",
                ControlCommand::Patch {
                    ops: vec![PatchOp {
                        op: PatchKind::Remove,
                        path: "/sim/no_such_key".into(),
                        value: None,
                    }],
                    apply_mode: ApplyMode::LiveOnly,
                    dry_run: true,
                    expected_revision: None,
                },
            ))
            .ok
    );

    // Step edge cases: default (None, None), negative dt_s, until_s < now_s
    assert!(
        sess.handle(req(
            "st_def",
            ControlCommand::Step {
                dt_s: None,
                until_s: None,
            },
        ))
        .ok
    );
    assert!(
        !sess
            .handle(req(
                "st_neg",
                ControlCommand::Step {
                    dt_s: Some(-0.1),
                    until_s: None,
                },
            ))
            .ok
    );
    assert!(
        !sess
            .handle(req(
                "st_back",
                ControlCommand::Step {
                    dt_s: None,
                    until_s: Some(0.0),
                },
            ))
            .ok
    );

    // SetSpec with explicit ApplyMode::Restart and dry_run + revision mismatch
    let spec: sysml_net::spec::NetSpec = serde_json::from_value(
        sess.handle(req("gs", ControlCommand::GetSpec))
            .result
            .unwrap(),
    )
    .unwrap();
    assert!(
        !sess
            .handle(req(
                "ss_rev",
                ControlCommand::SetSpec {
                    spec: Box::new(spec.clone()),
                    apply_mode: ApplyMode::LiveOnly,
                    dry_run: true,
                    expected_revision: Some(999),
                },
            ))
            .ok
    );
    assert!(
        sess.handle(req(
            "ss_dry",
            ControlCommand::SetSpec {
                spec: Box::new(spec.clone()),
                apply_mode: ApplyMode::LiveOnly,
                dry_run: true,
                expected_revision: None,
            },
        ))
        .ok
    );
    let ss_rst = sess.handle(req(
        "ss_rst",
        ControlCommand::SetSpec {
            spec: Box::new(spec),
            apply_mode: ApplyMode::Restart,
            dry_run: false,
            expected_revision: None,
        },
    ));
    assert!(ss_rst.ok && ss_rst.result.unwrap()["restarted"] == true);

    // SetMulticastLoad by None, numeric index, and unknown node name
    assert!(
        sess.handle(req(
            "ml_all",
            ControlCommand::SetMulticastLoad {
                talker: None,
                multiplier: 1.0,
            },
        ))
        .ok
    );
    assert!(
        !sess
            .handle(req(
                "ml_ix",
                ControlCommand::SetMulticastLoad {
                    talker: Some("0".into()),
                    multiplier: 2.0,
                },
            ))
            .ok
    );
    assert!(
        !sess
            .handle(req(
                "ml_unk",
                ControlCommand::SetMulticastLoad {
                    talker: Some("no_such_node".into()),
                    multiplier: 2.0,
                },
            ))
            .ok
    );

    // Valid SelectBoard(1)
    assert!(
        sess.handle(req("sb_ok", ControlCommand::SelectBoard { board: 1 }))
            .ok
    );
    // Session without board loader rejects SelectBoard cleanly
    let mut no_loader = ControlSession::new(LiveSim::new(mini_sensor_net(0.1)).unwrap());
    assert!(
        !no_loader
            .handle(req("nbl", ControlCommand::SelectBoard { board: 0 }))
            .ok
    );
    no_loader.set_paused(true);
    assert!(no_loader.paused());
    no_loader.set_speed(0.5).unwrap();
    assert!((no_loader.speed() - 0.5).abs() < 1e-12);
    assert!(no_loader.set_speed(-1.0).is_err());
    assert!(no_loader.set_speed(f64::NAN).is_err());
    let extracted = no_loader.into_live();
    assert_eq!(extracted.now_s(), 0.0);
}

#[test]
fn speed_pacer_and_native_run_with_feed() {
    use std::io::Read;
    use std::sync::mpsc;
    use sysml_net::feed::{FeedRunOptions, SpeedPacer};

    // 1. SpeedPacer arithmetic: validation, 0x (as fast as possible), 0.5x, set_speed, rebase, sleep_ns_until
    assert!(SpeedPacer::new(-0.1, 0, 0).is_err());
    assert!(SpeedPacer::new(f64::NAN, 0, 0).is_err());
    assert!(SpeedPacer::new(f64::INFINITY, 0, 0).is_err());

    let p0 = SpeedPacer::new(0.0, 100, 50).unwrap();
    assert_eq!(p0.speed(), 0.0);
    assert_eq!(p0.target_sim_ns(100, 10_000, 5_000), 5_000);
    assert_eq!(p0.target_sim_ns(100, 3_000, 5_000), 3_000);
    assert_eq!(p0.sleep_ns_until(100, 4_000), 0);

    let mut p = SpeedPacer::new(0.5, 1_000, 2_000).unwrap();
    assert_eq!(p.speed(), 0.5);
    // +1000 wall ns at 0.5x -> +500 sim ns => 2500
    assert_eq!(p.target_sim_ns(2_000, 10_000, 10_000), 2_500);
    // Waiting until sim 3_000 requires +1000 sim ns = +2000 wall ns -> wall 3_000; at wall 2_000 sleep 1_000
    assert_eq!(p.sleep_ns_until(2_000, 3_000), 1_000);
    assert_eq!(p.sleep_ns_until(2_000, 1_500), 0);
    assert!(p.set_speed(-2.0, 2_000, 2_500).is_err());
    p.set_speed(2.0, 2_000, 2_500).unwrap();
    assert_eq!(p.speed(), 2.0);
    assert_eq!(p.target_sim_ns(2_500, 10_000, 10_000), 3_500);
    p.rebase(5_000, 3_500);
    assert_eq!(p.target_sim_ns(5_000, 10_000, 10_000), 3_500);
    assert_eq!(p.sleep_ns_until(5_000, 4_500), 500);

    // 2. LiveSim::step_with_feed directly
    let cfg = FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "cam1".into(),
            node: "cam1".into(),
            port: "eth".into(),
            mode: FeedMode::Replace,
            ptp: ExternalPtpMode::Channel,
            default_pcp: 0,
            rewrite: None,
        }],
        ..FeedConfig::default()
    };
    let mut live_step = LiveSim::new(mini_sensor_net(0.05)).unwrap();
    let mut feeder = PcapNgFeeder::new(cfg.clone()).unwrap();
    feeder.apply_port_modes(&mut live_step).unwrap();
    let frame_a = eth_data(
        [0x01, 0x00, 0x5e, 0x00, 0x01, 0x01],
        [0x02, 0x00, 0x00, 0x00, 0x00, 0x01],
        None,
        64,
    );
    let mut single_pcap = Vec::new();
    single_pcap.extend(shb(true, u64::MAX));
    single_pcap.extend(idb(true, 1, 65535, Some("cam1"), Some(9), None));
    single_pcap.extend(epb(true, 0, 5_000_000, &frame_a));
    feeder.push_bytes(&single_pcap).unwrap();
    feeder.mark_eof();
    let injected = live_step.step_with_feed(&mut feeder, 10_000_000).unwrap();
    assert_eq!(injected, 1);
    assert!((live_step.now_s() - 0.01).abs() < 1e-9);

    // 3. LiveSim::run_with_feed with a multi-chunk blocking Read + Send channel reader,
    //    outbound PCAPNG writer (Pdelay_Req + SyncCredit), and replay speed = 5.0
    struct ChanReader {
        rx: mpsc::Receiver<Vec<u8>>,
        cur: Vec<u8>,
        pos: usize,
    }
    impl Read for ChanReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            while self.pos >= self.cur.len() {
                match self.rx.recv() {
                    Ok(v) if v.is_empty() => continue,
                    Ok(v) => {
                        self.cur = v;
                        self.pos = 0;
                    }
                    Err(_) => return Ok(0),
                }
            }
            let n = (self.cur.len() - self.pos).min(buf.len());
            buf[..n].copy_from_slice(&self.cur[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let mut header_bytes = Vec::new();
    header_bytes.extend(shb(true, u64::MAX));
    header_bytes.extend(idb(true, 1, 65535, Some("cam1"), Some(9), None));
    let mut chunk1 = Vec::new();
    chunk1.extend(epb(true, 0, 2_000_000, &frame_a));
    chunk1.extend(encode_rsys_custom_block(&RsysCustomBlock::Watermark {
        up_to_ns: 10_000_000,
    }));
    let mut chunk2 = Vec::new();
    chunk2.extend(epb(true, 0, 15_000_000, &frame_a));
    chunk2.extend(encode_rsys_custom_block(&RsysCustomBlock::Watermark {
        up_to_ns: 30_000_000,
    }));

    let producer = std::thread::spawn(move || {
        tx.send(header_bytes).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        tx.send(chunk1).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        tx.send(chunk2).unwrap();
    });

    let mut live_run = LiveSim::new(mini_sensor_net(0.03)).unwrap();
    let mut out_pcap = Vec::new();
    let opts = FeedRunOptions {
        step_ns: 2_000_000,
        speed: 5.0,
        poll_sleep_ms: 1,
        read_chunk_bytes: 1024,
    };
    let (summary, stats) = live_run
        .run_with_feed(
            ChanReader {
                rx,
                cur: Vec::new(),
                pos: 0,
            },
            Some(&mut out_pcap),
            cfg,
            opts,
        )
        .unwrap();
    producer.join().unwrap();

    assert_eq!(stats.packets_parsed, 2);
    assert_eq!(stats.packets_injected, 2);
    assert!((summary.duration_s - 0.03).abs() < 1e-9);
    assert!((live_run.now_s() - 0.03).abs() < 1e-9);
    // Outbound PCAPNG should contain SHB + IDB + SyncCredit custom block(s)
    assert!(out_pcap.len() > 32);
    assert_eq!(&out_pcap[0..4], &0x0A0D_0D0Au32.to_le_bytes());
    let has_credit = out_pcap
        .windows(4)
        .any(|w| w == PCAPNG_CUSTOM_BLOCK.to_le_bytes());
    assert!(has_credit, "expected outbound SyncCredit custom block");
}

#[test]
fn native_run_with_feed_backpressures_without_dropping() {
    use sysml_net::feed::{FeedRunOptions, PcapNgFeeder};

    // Tiny feeder caps (16 KiB / 32 frames) with 200 frames pushed from a fast in-memory reader
    // under paced speed = 10.0: headroom gating must stall rx instead of dropping frames.
    let cfg = FeedConfig {
        ports: vec![PortFeedConfig {
            if_name: "cam1".into(),
            node: "cam1".into(),
            port: "eth".into(),
            mode: FeedMode::Replace,
            ptp: ExternalPtpMode::Channel,
            default_pcp: 0,
            rewrite: None,
        }],
        max_buffer_bytes: 16 * 1024,
        max_queued_frames: 32,
        ..FeedConfig::default()
    };
    let feeder_probe = PcapNgFeeder::new(cfg.clone()).unwrap();
    assert_eq!(feeder_probe.free_bytes(), 16 * 1024);
    assert_eq!(feeder_probe.free_frames(), 32);
    assert!(feeder_probe.can_accept(1024, 16));

    let frame = eth_data(
        [0x01, 0x00, 0x5e, 0x00, 0x01, 0x01],
        [0x02, 0x00, 0x00, 0x00, 0x00, 0x01],
        None,
        128,
    );
    let mut pcap = Vec::new();
    pcap.extend(shb(true, u64::MAX));
    pcap.extend(idb(true, 1, 65535, Some("cam1"), Some(9), None));
    for i in 0..200u64 {
        pcap.extend(epb(true, 0, (i + 1) * 100_000, &frame));
    }

    let mut live = LiveSim::new(mini_sensor_net(0.025)).unwrap();
    let opts = FeedRunOptions {
        step_ns: 1_000_000,
        speed: 20.0,
        poll_sleep_ms: 1,
        read_chunk_bytes: 1024,
    };
    let (_summary, stats) = live
        .run_with_feed(Cursor::new(pcap), None, cfg, opts)
        .unwrap();
    assert_eq!(stats.packets_dropped_backpressure, 0);
    assert_eq!(stats.packets_parsed, 200);
    assert_eq!(stats.packets_injected, 200);
}

/// A whole network as JSON text, the way a page or an agent sends it.
#[test]
fn set_spec_reads_a_network_from_json_text() {
    let mut sess = ControlSession::new(LiveSim::new(mini_sensor_net(0.05)).unwrap());
    let send = |sess: &mut ControlSession, spec: &serde_json::Value| -> serde_json::Value {
        let request = serde_json::json!({
            "v": 1, "id": "s", "op": "set_spec", "spec": spec, "apply_mode": "restart",
        });
        serde_json::from_str(&sess.handle_json(&request.to_string())).unwrap()
    };
    let get = r#"{"v":1,"id":"g","op":"get_spec"}"#;
    let before: serde_json::Value = serde_json::from_str(&sess.handle_json(get)).unwrap();
    let mut spec = before["result"].clone();
    spec["sim"]["duration_s"] = 0.125.into();
    let answer = send(&mut sess, &spec);
    assert_eq!(answer["ok"], true, "{answer}");
    let after: serde_json::Value = serde_json::from_str(&sess.handle_json(get)).unwrap();
    assert!(after["result"] == spec, "the network changed on its way");

    spec["sim"]["duration_s"] = "long".into();
    let answer = send(&mut sess, &spec);
    assert_eq!(answer["error"]["code"], "invalid_request", "{answer}");
    let message = answer["error"]["message"].as_str().unwrap();
    assert!(message.contains("\"long\""), "{message}");
}
