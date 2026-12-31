//! Rust -> SysML -> Rust: `Network::to_sysml` writes whatever a model holds, and the text reads
//! back as the same network, with the same `NetSpec`. A value without a SysML form is an error,
//! never a silent loss.

use std::collections::BTreeMap;

use sysml_net::builder::{build, BuilderParams, IpMode, Phases, Topology};
use sysml_net::elaborate::{elaborate_units, network_from_units, ElaborateOptions};
use sysml_net::net::reference::baseline8;
use sysml_net::net::*;
use sysml_net::spec::*;

fn units(text: &str) -> Vec<(String, String)> {
    vec![
        ("SysmlStdNet.sysml".into(), sysml_net::STD_NET_SYSML.into()),
        ("written.sysml".into(), text.into()),
    ]
}

fn read(text: &str) -> NetSpec {
    elaborate_units(&units(text), &ElaborateOptions::default())
        .unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn model(text: &str) -> FromSysml {
    network_from_units(&units(text), &ElaborateOptions::default()).unwrap()
}

/// The node's vocabulary part with its ports and clocks in name order, as the simulator has them.
fn device(n: &NodeEntry) -> ImportedDevice {
    let mut d = ImportedDevice::from(n.part.device());
    let station = match &mut d {
        ImportedDevice::Bridge(b) => {
            b.ports.sort_by(|a, b| a.name.cmp(&b.name));
            return d;
        }
        ImportedDevice::Sensor(s) => &mut s.station,
        ImportedDevice::Ecu(s) => &mut s.station,
        ImportedDevice::Mcu(s) => &mut s.station,
        ImportedDevice::Actuator(s) => &mut s.station,
        ImportedDevice::Station(s) => s,
    };
    station.other_ports.sort_by(|a, b| a.name.cmp(&b.name));
    station.other_clocks.sort_by(|a, b| a.name.cmp(&b.name));
    d
}

/// Equal, or a panic that shows the first line that differs.
fn same<T: std::fmt::Debug + PartialEq>(what: &str, a: &T, b: &T) {
    if a != b {
        for (x, y) in format!("{a:#?}").lines().zip(format!("{b:#?}").lines()) {
            assert_eq!(x, y, "{what}");
        }
        assert_eq!(a, b, "{what}");
    }
}

/// The network's SysML text, which must read back as the same network and the same spec.
fn round_trip(net: &Network) -> String {
    let text = net.to_sysml().unwrap();
    let back = model(&text);
    assert_eq!(back.warnings, Vec::<String>::new());
    assert_eq!(back.defaulted, Vec::<String>::new());
    assert_eq!(back.unread, Vec::<String>::new());
    let back = back.network;
    for (a, b) in net.nodes.iter().zip(&back.nodes) {
        same(&a.name, &a.name, &b.name);
        same(&a.name, &device(a), &device(b));
    }
    same("links", &net.links, &back.links);
    same("gptp", &net.gptp, &back.gptp);
    same("other_domains", &net.other_domains, &back.other_domains);
    same("sim", &net.sim, &back.sim);
    same("loops", &net.loops, &back.loops);
    same("mipi_channels", &net.mipi_channels, &back.mipi_channels);
    same("pipelines", &net.pipelines, &back.pipelines);
    same("environment", &net.environment, &back.environment);
    same("drafts", &net.drafts, &back.drafts);
    same("spec", &net.to_spec().unwrap(), &read(&text));
    // Writing what was read changes nothing any more.
    let again = back.to_sysml().unwrap();
    same("spec", &back.to_spec().unwrap(), &read(&again));
    text
}

#[test]
fn the_reference_network_round_trips() {
    let text = round_trip(&baseline8());
    // What the nodes of a type share is said once.
    assert!(text.contains("part def SensorA2M10 :> NetworkedSensor {"));
    assert!(text.contains("part a2 : SensorA2M10;"));
}

#[test]
fn a_network_from_sysml_can_be_changed_and_written_back() {
    let mut net = model(sysml_net::NET_SENSORS_REF_SYSML).network;
    round_trip(&net);
    net.link_mut("trunk").unwrap().propagation_delay_s = ns(700.0);
    net.port_mut("sw1", "p8").unwrap().link_speed_bps = mbps(100.0);
    net.stream_mut("cmd").unwrap().bytes_per_frame = Some(Bytes(128.0));
    let text = round_trip(&net);
    let spec = read(&text);
    let trunk = spec.links.iter().find(|l| l.name == "trunk").unwrap();
    assert_eq!(
        (trunk.propagation_delay_s, trunk.speed_bps),
        (ns(700.0), mbps(100.0))
    );
}

#[test]
fn generated_networks_round_trip() {
    for (switches, topology) in [
        (1, Topology::Star),
        (4, Topology::Line),
        (6, Topology::Ring),
    ] {
        let p = BuilderParams {
            sensors: 24,
            switches,
            ecus: 2,
            topology,
            ip: IpMode::V6,
            phases: Phases::Random,
            ..BuilderParams::default()
        };
        round_trip(&model(&build(&p).unwrap()).network);
    }
}

// ---------------------------------------------------------------------------------------------
// Every value of the vocabulary
// ---------------------------------------------------------------------------------------------

fn dist(kind: DistKind, mean: f64) -> Dist {
    Dist {
        kind,
        mean: Seconds(mean),
        spread: Seconds(mean / 3.0),
        bound: Seconds(mean / 7.0),
    }
}

fn clock() -> PtpClock {
    PtpClock {
        nominal_drift_ppm: 12.0,
        drift_wander_ppm_per_s: 0.01,
        initial_offset_s: ms(2.0),
        drift_ppm: Some(-3.25),
        start_offset_s: Some(us(-10.0)),
        timestamp_resolution_s: ns(4.0),
        timestamp_point: TimestampPoint::Mac,
        timestamp_jitter: dist(DistKind::Normal, 1e-9),
        servo: ClockServo {
            kp: 0.6,
            ki: 0.3,
            freq_clamp_ppm: 400.0,
            max_freq_step_ppm: 40.0,
            step_threshold_s: ms(2.0),
            lock_threshold_s: us(2.0),
            lock_count: 4,
        },
        domains: vec!["gptp".into(), "utc time".into()],
        ..PtpClock::default()
    }
}

fn port(name: &str, n: u8) -> EthPort {
    EthPort {
        name: name.into(),
        link_speed_bps: mbps(100.0),
        phy_tx_latency_s: ns(110.0),
        phy_rx_latency_s: ns(130.0),
        gptp_vlan: Some(77),
        frame_size_limits: Some(FrameSizeLimits {
            rx_untagged: 1518,
            rx_tagged: 1522,
            tx: 2000,
        }),
        mac: Some([2, 0, 0, 0, 0, n]),
        ip: Some(match n % 2 {
            0 => std::net::Ipv4Addr::new(10, 0, 0, n).into(),
            _ => "fd00::1:2".parse().unwrap(),
        }),
        prefix_len: Some(24),
        vlans: vec![1, 10, 20],
        native_vlan: 10,
        pcp_to_queue: Some([0, 0, 1, 1, 2, 2, 3, 3]),
        allow: vec![Allow {
            check: "l2_loop".into(),
            reason: "a \"trunk\", for now".into(),
        }],
        ..EthPort::default()
    }
}

fn egress() -> Egress {
    Egress {
        shaper: ShaperKind::CreditBased,
        pcp_to_queue: Some([7, 6, 5, 4, 3, 2, 1, 0]),
        preemption_enabled: true,
        queue_capacity_b: Some(kib(64.0)),
        cell_size_b: Some(128),
        max_frames: Some(64),
    }
}

fn power() -> PowerSupply {
    PowerSupply {
        on_at_s: ms(250.0),
        boot_time_s: ms(40.0),
        off_at_s: Some(ms(700.0)),
        on_again_at_s: Some(ms(800.0)),
    }
}

fn station(n: u8) -> EndStation {
    EndStation {
        clock: clock(),
        grandmaster_capable: true,
        gptp_relay: true,
        power: power(),
        nic: Nic {
            tx_queues: 4,
            interrupt_coalescing_s: us(50.0),
            hw_timestamping: false,
            shaping_rate_bps: Some(mbps(500.0)),
            shaping_burst_b: Bytes(3000.0),
        },
        stack: HostStack {
            tx_processing: dist(DistKind::Uniform, 1e-5),
            rx_processing: dist(DistKind::Exponential, 2e-5),
            reassembly_timeout_s: ms(500.0),
            reassembly_buffer_b: Bytes(1e5),
            rx_sink_rate_bps: Some(mbps(300.0)),
            rx_sink_buffer_b: Some(Bytes(2e5)),
        },
        processor: Some(Processor {
            memory_b: Bytes(3e6),
            receive_work: dist(DistKind::Uniform, 3e-6),
            send_work: dist(DistKind::Normal, 4e-6),
            copy_rate_bps: Some(gbps(8.0)),
            workloads: vec![Workload {
                name: "pipe0".into(),
                memory_b: Bytes(2e5),
                priority: 3,
                input_rate_bps: Some(gbps(4.0)),
            }],
        }),
        eth: port("eth0", n),
        egress: egress(),
        other_ports: vec![port("eth1", n + 1), port("eth2", n + 2)],
        other_clocks: vec![PortClock {
            name: "clock1".into(),
            port: "eth1".into(),
            clock: clock(),
        }],
        time_domain: Some("gptp".into()),
    }
}

fn release(period_s: f64) -> Release {
    Release {
        period_s: Some(Seconds(period_s)),
        phase_s: ms(1.0),
        active_fraction: 0.7,
        pattern: TxPattern::Paced,
        lines_per_frame: 12,
    }
}

fn packetization() -> Packetization {
    Packetization {
        ip_version: IpVersion::Ipv6,
        mtu_b: Bytes(1400.0),
        udp_payload_b: Bytes(1300.0),
        vlan_tagged: false,
        vid: Some(20),
        pcp: 3,
        dscp: 9,
    }
}

fn edits() -> Vec<PacketEdit> {
    vec![
        PacketEdit::Vlan(20),
        PacketEdit::Pcp(6),
        PacketEdit::Untag,
        PacketEdit::DstMac([2, 0, 0, 0, 0, 0x77]),
        PacketEdit::SrcMac([2, 0, 0, 0, 0, 0x78]),
        PacketEdit::Dscp(46),
        PacketEdit::DstIp(Ip("10.0.0.7".parse().unwrap())),
        PacketEdit::SrcIp(Ip("fd00::7".parse().unwrap())),
        PacketEdit::DstPort(8000),
        PacketEdit::SrcPort(7000),
        PacketEdit::Bytes {
            offset: 30,
            value: vec![0x0a, 0x0b],
            mask: vec![0xff, 0x0f],
        },
    ]
}

fn tcam() -> Vec<TcamRule> {
    let out = |port: &str, queue, tag| TcamEgress {
        port: port.into(),
        queue,
        tag,
    };
    let actions = [
        TcamAction::Drop,
        TcamAction::SetPcp(5),
        TcamAction::SetQueue(6),
        TcamAction::Forward {
            port: "p2".into(),
            queue: Some(3),
            vlan: Some(20),
        },
        TcamAction::ForwardVector {
            mode: PortVectorMode::Intersect,
            allow_ingress: true,
            outputs: vec![
                out("p1", Some(1), VlanEdit::KeepWire),
                out("p2", None, VlanEdit::Drop),
                out("p3", None, VlanEdit::PushService { vid: Some(30) }),
                out("p1", None, VlanEdit::Tag),
                out("p2", None, VlanEdit::Replace(31)),
                out("p3", None, VlanEdit::Insert { vid: 32, pcp: 2 }),
                out("p1", None, VlanEdit::Remove),
                out("p2", None, VlanEdit::Preserve),
            ],
            queue: Some(2),
            mirror: Some(out("p3", Some(0), VlanEdit::PushService { vid: None })),
        },
        TcamAction::Count,
    ];
    let rule = |(i, action): (usize, TcamAction)| TcamRule {
        // Order is meaning: the first match wins.
        stage: TcamStage::Egress,
        egress_ports: vec!["p3".into()],
        edits: if i == 2 { edits() } else { Vec::new() },
        name: format!("{}-rule", ["z", "a", "m", "b", "y", "c"][i]),
        ingress_ports: vec!["p1".into(), "p2".into()],
        match_envelope: true,
        normalize_untagged: true,
        counter: Some(3 + i as u16),
        ingress_vlan: Some(10),
        offset: 12,
        value: vec![0x08, 0x00, i as u8],
        mask: vec![0xff, 0xff, 0x0f],
        action,
    };
    actions.into_iter().enumerate().map(rule).collect()
}

fn l2() -> L2Forwarding {
    let ports = |p: &[&str]| p.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    let by_port = |p: &str| BTreeMap::from([(p.to_string(), VlanTagMode::Untagged)]);
    L2Forwarding {
        vlans: BTreeMap::from([
            (
                10,
                VlanDomain {
                    fid: 1,
                    ports: ports(&["p1", "p2"]),
                },
            ),
            (
                20,
                VlanDomain {
                    fid: 2,
                    ports: ports(&["p3"]),
                },
            ),
        ]),
        egress_tags: BTreeMap::from([(10, by_port("p1")), (20, by_port("p3"))]),
        pvids: BTreeMap::from([("p1".into(), 10), ("p3".into(), 20)]),
        static_entries: vec![StaticMacEntry {
            fid: 1,
            mac: [2, 0, 0, 0, 0, 9],
            port: "p2".into(),
        }],
        static_groups: vec![StaticGroupEntry {
            fid: 1,
            mac: [1, 0, 0x5e, 1, 2, 3],
            ports: ports(&["p1", "p2"]),
        }],
        ingress_priority: BTreeMap::from([(
            "p1".into(),
            IngressPriority {
                queues: [Some(1), None, Some(2), None, None, None, None, Some(7)],
                include_dei: true,
            },
        )]),
        ingress_meters: BTreeMap::from([(
            "p1".into(),
            vec![
                IngressMeter {
                    traffic: MeterTraffic::KnownMulticast,
                    rate_numerator_bps: 1_000_000,
                    rate_denominator: 3,
                    burst_bytes: 9000,
                },
                IngressMeter {
                    traffic: MeterTraffic::Broadcast,
                    rate_numerator_bps: 5,
                    rate_denominator: 1,
                    burst_bytes: 1600,
                },
            ],
        )]),
        mirror_envelopes: BTreeMap::from([(
            "p3".into(),
            MirrorEnvelope {
                prefix: [1, 2, 3, 4, 5, 6],
            },
        )]),
        flood_unknown_unicast: ports(&["p1", "p2"]),
        flood_unknown_multicast: ports(&["p2"]),
        flood_broadcast: ports(&["p1", "p3"]),
        learning: Some(MacLearning {
            capacity: 512,
            age_ns: 300_000_000_001,
            prevent_moves: true,
        }),
    }
}

fn management() -> SwitchManagement {
    let d = |mean| dist(DistKind::Uniform, mean);
    SwitchManagement {
        port: "p0".into(),
        link_speed_bps: mbps(100.0),
        link_latency_s: us(2.0),
        port_tag_b: 9,
        queue_limit: 16,
        ptp_first: true,
        ptp_receive: d(1e-5),
        ptp_transmit: d(1.1e-5),
        timestamp_read: d(1.2e-5),
        servo_update: d(1.3e-5),
        table_write: d(1.4e-5),
        background_period_s: Some(ms(10.0)),
        background_work: d(1.5e-5),
        flash_sector_b: kib(2.0),
        flash_sector_write: d(2e-2),
        flash_blocks_cpu: false,
        settings_b: Bytes(5000.0),
        boot_time_s: ms(400.0),
        boot_resets_switch: true,
        cold_start: true,
        inactive_rules: vec!["a-rule".into(), "b-rule".into()],
        events: vec![ManagementEvent {
            name: "first".into(), // a SysML keyword
            kind: ManagementEventKind::FirmwareUpdate,
            at_s: Seconds(1.5),
            disable_rules: vec!["z-rule".into()],
            enable_rules: vec!["a-rule".into(), "b-rule".into()],
            table_writes: 7,
            save: false,
            image_b: Bytes(1e4),
        }],
        multicast: Some(MulticastControl {
            message_work: d(1.6e-5),
            memory_b: kib(8.0),
            membership_b: Bytes(48.0),
            query_interval_s: Seconds(20.0),
            max_response_s: Seconds(3.0),
            software_forwarding: true,
            forward_work: d(1.7e-5),
        }),
        ..SwitchManagement::default()
    }
}

/// A network that gives every value of the vocabulary something other than its default.
fn everything() -> Network {
    let mut net = Network::new("full lab");
    net.add_node(
        "sw",
        Bridge {
            kind: BridgeKind::Transparent,
            forwarding: ForwardingMode::CutThrough,
            fabric_latency: dist(DistKind::Normal, 1e-6),
            shared_buffer_b: Some(Bytes(5e5)),
            multicast_entries: Some(32),
            unknown_multicast: UnknownMulticast::Drop,
            loop_protection: LoopProtection::Rstp,
            allow: vec![Allow {
                check: "buffer_overflow_risk".into(),
                reason: "measured".into(),
            }],
            clock: clock(),
            grandmaster_capable: true,
            power: power(),
            ports: vec![port("p1", 1), port("p2", 2), port("p3", 3)],
            egress: egress(),
            parser_depth_b: 96,
            tcam: tcam(),
            tcam_only: true,
            l2: Some(l2()),
            management: Some(management()),
        },
    );
    net.add_node(
        "cam",
        Sensor {
            station: station(10),
            frame_rate_hz: Some(Hertz(30.0)),
            avg_data_rate_bps: Some(mbps(16.0)),
            release: release(1.0 / 30.0),
            packetization: packetization(),
        },
    );
    net.add_node(
        "ecu",
        Ecu {
            station: station(20),
            cores: Some(6),
        },
    );
    net.add_node(
        "mcu",
        Mcu {
            station: station(30),
            cores: Some(2),
        },
    );
    net.add_node(
        "act",
        Actuator {
            station: station(40),
            command_timeout_s: Some(ms(100.0)),
            response_time_s: Some(ms(20.0)),
        },
    );
    net.add_node("pc", station(50));
    let l = net.connect("la", ("cam", "eth0"), ("sw", "p1"));
    l.propagation_delay_s = ns(100.0);
    l.delay_asymmetry_s = ns(2.0);
    l.bit_error_rate = 1e-12;
    l.connected_at_s = ms(10.0);
    l.disconnected_at_s = Some(ms(500.0));
    l.reconnected_at_s = Some(ms(600.0));
    l.link_up_time_s = ms(3.0);
    l.allow = vec![Allow {
        check: "link_overload".into(),
        reason: "ends differ; intended".into(),
    }];
    net.connect("lb", ("ecu", "eth0"), ("sw", "p2"));
    net.connect("", ("act", "eth0"), ("sw", "p3"));
    let s = net.stream("video", "cam", "ecu");
    s.criticality = Criticality::Safety;
    s.deadline_s = Some(ms(10.0));
    s.release = Some(release(0.02));
    s.packetization = Some(Packetization::default());
    s.bytes_per_frame = Some(Bytes(5000.0));
    s.group = Some("cams".into());
    s.group_mac = Some([1, 0, 0x5e, 1, 2, 3]);
    s.udp_multicast_v4 = Some(([239, 1, 2, 3], 5004));
    s.broadcast = true;
    s.join_at_s = Some(Seconds(0.25));
    s.leave_at_s = Some(Seconds(0.75));
    net.allocate("video", &["la", "lb"]);
    let s = net.stream("plain", "cam", "ecu.eth0");
    s.min_bytes_per_frame = Some(Bytes(100.0));
    s.max_bytes_per_frame = Some(Bytes(900.0));
    let s = net.stream("cmd", "ecu.eth1", "act");
    s.release = Some(release(0.05));
    s.bytes_per_frame = Some(Bytes(64.0));
    net.gptp = GptpDomain {
        name: "gptp".into(),
        profile: GptpProfile {
            domain_number: 1,
            log_sync_interval: -4,
            log_pdelay_req_interval: 1,
            log_announce_interval: 2,
            sync_receipt_timeout: 4,
            allowed_lost_responses: 5,
            neighbor_prop_delay_thresh_s: ns(900.0),
            bmca_enabled: true,
            two_step: false,
            as_capable_static: false,
            neighbor_rate_ratio_window: 9,
            ptp_pcp: 6,
        },
        grandmaster: Some("ecu".into()),
        sync_links: vec![GptpSyncLink {
            link: "la".into(),
            master: "sw".into(),
            master_log_pdelay: Some(-1),
            slave_log_pdelay: Some(2),
        }],
        time_source: TimeSource::External,
        time_steps: vec![
            TimeStep {
                at_s: Seconds(1.0),
                by_s: Seconds(-2.5),
            },
            TimeStep {
                at_s: Seconds(2.0),
                by_s: ms(1.0),
            },
        ],
        ptp_epoch_s: 1_800_000_000,
        current_utc_offset_s: 38,
    };
    net.other_domains = vec![GptpDomain {
        name: "utc time".into(),
        profile: GptpProfile {
            domain_number: 2,
            ..GptpProfile::default()
        },
        grandmaster: Some("ecu.clock1".into()),
        ..GptpDomain::default()
    }];
    net.sim = SimulationConfig {
        duration_s: ms(250.0),
        warmup_s: ms(50.0),
        seed: u64::MAX,
        trace_level: TraceLevel::Full,
        trace_sample_interval_s: ms(3.0),
    };
    net.loops = vec![ControlLoop {
        name: "steer".into(),
        controller: "ecu".into(),
        inputs: vec!["cam".into()],
        outputs: vec!["act".into(), "pc".into()],
        sample_period_s: Some(ms(10.0)),
        execution_model: ExecutionModel::LogicalExecutionTime,
        delay_compensation: true,
        max_input_age_s: Some(ms(30.0)),
    }];
    net.satisfy(
        "InTime",
        "steer",
        RequirementKind::StreamDeadline {
            max_loss_ratio: 1e-4,
        },
    );
    let sync = RequirementKind::SyncAccuracy {
        max_offset_s: us(2.0),
        settle_time_s: Seconds(1.5),
    };
    net.satisfy("InSync", "gptp", sync.clone());
    net.satisfy("InSync", "utc time", sync);
    net.mipi_channels = vec![mipi()];
    net.pipelines = pipelines();
    net.services = vec![service()];
    net.environment.ambient_c = -10.0;
    net.drafts = vec![Draft {
        path: "cam.eth.linkSpeed".into(),
        value: "1 Gbit/s".into(),
        note: "ask".into(),
    }];
    net
}

fn mipi() -> MipiChannelSpec {
    MipiChannelSpec {
        name: "csi0".into(),
        camera: "front".into(),
        ecu: "ecu".into(),
        port: "csi".into(),
        virtual_channel: 1,
        lanes: 4,
        lane_rate_bps: gbps(1.5),
        frame_rate_hz: Hertz(30.0),
        phase_s: ms(2.0),
        active_fraction: 0.6,
        bytes_per_frame: Bytes(1e6),
        rx_fifo_bytes: Some(kib(4.0)),
        sync: FrameSync::DomainClock {
            domain: Some("utc time".into()),
        },
        drift_ppm: Some(8.0),
    }
}

fn pipelines() -> Vec<PipelineSpec> {
    let triggers = [
        PipelineTrigger::MipiChannel {
            channel: "csi0".into(),
        },
        PipelineTrigger::EthStream {
            stream: "video".into(),
        },
        PipelineTrigger::Periodic {
            fps: Hertz(20.0),
            phase_s: ms(1.0),
            sync: FrameSync::DomainClock {
                domain: Some("gptp".into()),
            },
            inputs: vec![
                PipelineInput::EthStream {
                    stream: "video".into(),
                },
                PipelineInput::MipiChannel {
                    channel: "csi0".into(),
                },
            ],
            require_fresh_input: true,
        },
        PipelineTrigger::Periodic {
            fps: Hertz(10.0),
            phase_s: Seconds(0.0),
            sync: FrameSync::ExternalSync { domain: None },
            inputs: Vec::new(),
            require_fresh_input: false,
        },
    ];
    let pipeline = |(i, trigger)| PipelineSpec {
        name: format!("pipe{i}"),
        ecu: "ecu".into(),
        trigger,
        processing_delay: dist(DistKind::Normal, 1e-3),
        decimation: 3,
        max_in_flight: Some(2),
        emits: vec!["cmd".into()],
    };
    triggers.into_iter().enumerate().map(pipeline).collect()
}

fn service() -> SomeIpService {
    SomeIpService {
        name: "objects".into(),
        server: "ecu".into(),
        events: vec!["cmd".into()],
        service_id: 0x1234,
        instance_id: 2,
        major_version: 3,
        eventgroup_id: 4,
        ready_time_s: ms(5.0),
        withdrawn_at_s: Some(Seconds(6.0)),
        timing: DiscoveryTiming {
            initial_delay_min_s: ms(7.0),
            initial_delay_max_s: ms(8.0),
            repetitions_base_delay_s: ms(9.0),
            repetitions_max: 10,
            cyclic_offer_delay_s: ms(11.0),
            request_response_delay_min_s: ms(12.0),
            request_response_delay_max_s: ms(13.0),
            time_to_live_s: Seconds(14.0),
        },
        udp_multicast_v4: Some(([239, 0, 0, 1], 30491)),
    }
}

/// No network has one of its own.
const RUN_BY_SIMULATOR: [&str; 5] = [
    "ServoLoop",
    "LinkStartup",
    "ServiceOffer",
    "ServiceSearch",
    "Subscription",
];

#[test]
fn every_value_of_the_vocabulary_round_trips() {
    let text = round_trip(&everything());
    // A field that this network does not set would go untested.
    let library = net_vocabulary::sysml_package();
    let mut missing = Vec::new();
    for m in &library.members {
        let (ty, attributes) = match m {
            // The simulator makes these, one for each clock, link, service or client.
            sysml_ir::PackageMember::PartDef(d) if RUN_BY_SIMULATOR.contains(&d.name.as_str()) => {
                continue
            }
            sysml_ir::PackageMember::PartDef(d) => (&d.name, &d.attributes),
            sysml_ir::PackageMember::PortDef(d) => (&d.name, &d.attributes),
            sysml_ir::PackageMember::InterfaceDef(d) => (&d.name, &d.attributes),
            sysml_ir::PackageMember::AttributeDef(d) => (&d.name, &d.attributes),
            sysml_ir::PackageMember::FlowDef(d) => (&d.name, &d.attributes),
            _ => continue,
        };
        for a in attributes {
            let name = a.name.as_deref().unwrap_or_default();
            if !text.contains(&format!(":>> {name} ")) && !text.contains(&format!(":> {name} ")) {
                missing.push(format!("{ty}.{name}"));
            }
        }
    }
    assert_eq!(missing, Vec::<String>::new());
}

#[test]
fn a_value_without_a_sysml_form_is_an_error_that_names_it() {
    let mut net = baseline8();
    net.link_mut("trunk").unwrap().delay_asymmetry_s = Seconds(f64::NAN);
    net.port_mut("sw1", "p3").unwrap().phy_tx_latency_s = Seconds(f64::INFINITY);
    net.gptp.profile.domain_number = 3;
    net.other_domains.push(GptpDomain {
        name: "sw2".into(),
        ..GptpDomain::default()
    });
    let e = net.to_sysml().unwrap_err();
    for what in [
        "trunk.delayAsymmetry",
        "sw1.ports.phyTxLatency",
        "gptp: the main gPTP domain",
        "sw2: two parts",
    ] {
        assert!(e.contains(what), "{what}: {e}");
    }
    let mut net = baseline8();
    net.link_mut("trunk").unwrap().allow = vec![Allow {
        check: "no_such_check".into(),
        reason: "why".into(),
    }];
    let e = net.to_sysml().unwrap_err();
    assert!(e.contains("trunk.allow: `no_such_check`"), "{e}");
}
