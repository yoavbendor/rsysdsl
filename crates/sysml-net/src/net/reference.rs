//! Baseline8 (the `NetSensorsRef` reference configuration) as a Rust model.
//!
//! Every value below is the one `crates/sysml-net/sysml/NetSensorsRef.sysml` gives; the
//! `to_spec` of [`baseline8`] is checked field by field against the elaborated SysML in
//! `tests/rust_model.rs`. The part types keep the SysML names, so a node's `type_name` is the
//! same as in the SysML text.

use super::*;

/// `SensorBase`: what every sensor class of Baseline8 shares. All phases are 0 on purpose (the
/// coherent-burst worst case). The SysML `dscp = 0` has no field in the vocabulary, and its
/// value is the vocabulary's own default.
fn sensor_base() -> Sensor {
    let mut s = Sensor::default();
    s.release.phase_s = Seconds(0.0);
    s.release.active_fraction = 0.9;
    s.release.pattern = TxPattern::PerLineBurst;
    s.packetization.ip_version = IpVersion::Ipv4;
    s.packetization.mtu_b = Bytes(1500.0);
    s.packetization.vlan_tagged = true;
    s.packetization.pcp = 4;
    s.station.clock.timestamp_point = TimestampPoint::Phy;
    s.station.clock.timestamp_resolution_s = ns(8.0);
    s.station.clock.nominal_drift_ppm = 30.0;
    s
}

/// A sensor class: its rate, its data rate and its link speed on top of [`sensor_base`].
fn sensor_class(
    frame_rate_hz: Hertz,
    avg_data_rate_bps: BitsPerSecond,
    link_speed_bps: BitsPerSecond,
) -> Sensor {
    let mut s = sensor_base();
    s.frame_rate_hz = Some(frame_rate_hz);
    s.avg_data_rate_bps = Some(avg_data_rate_bps);
    s.station.eth.link_speed_bps = link_speed_bps;
    s
}

/// `SensorA2M10 :> SensorBase`: 2 Mbit/s at 10 fps, unfragmented 1472 B datagrams over 100BASE-T1.
#[derive(Debug, Clone)]
pub struct SensorA2M10 {
    pub sensor: Sensor,
}

impl Default for SensorA2M10 {
    fn default() -> Self {
        let mut sensor = sensor_class(Hertz(10.0), mbps(2.0), mbps(100.0));
        sensor.release.period_s = Some(ms(100.0));
        sensor.release.lines_per_frame = 16;
        sensor.packetization.udp_payload_b = Bytes(1472.0);
        Self { sensor }
    }
}
crate::net_node!(SensorA2M10, sensor: Sensor);

/// `SensorB8M20 :> SensorBase`: 8 Mbit/s at 20 fps, IPv6, 8 KiB datagrams.
#[derive(Debug, Clone)]
pub struct SensorB8M20 {
    pub sensor: Sensor,
}

impl Default for SensorB8M20 {
    fn default() -> Self {
        let mut sensor = sensor_class(Hertz(20.0), mbps(8.0), mbps(100.0));
        sensor.release.period_s = Some(ms(50.0));
        sensor.release.lines_per_frame = 32;
        sensor.packetization.ip_version = IpVersion::Ipv6;
        sensor.packetization.udp_payload_b = kib(8.0);
        Self { sensor }
    }
}
crate::net_node!(SensorB8M20, sensor: Sensor);

/// `SensorC32M30 :> SensorBase`: 32 Mbit/s at 30 fps; control input, PCP 5.
#[derive(Debug, Clone)]
pub struct SensorC32M30 {
    pub sensor: Sensor,
}

impl Default for SensorC32M30 {
    fn default() -> Self {
        let mut sensor = sensor_class(Hertz(30.0), mbps(32.0), gbps(1.0));
        sensor.release.period_s = Some(ms(33.333));
        sensor.release.lines_per_frame = 64;
        sensor.packetization.udp_payload_b = Bytes(1472.0);
        sensor.packetization.pcp = 5;
        Self { sensor }
    }
}
crate::net_node!(SensorC32M30, sensor: Sensor);

/// `SensorD128M30 :> SensorBase`: 128 Mbit/s at 30 fps, 63 KiB IPv4 datagrams (43 fragments).
#[derive(Debug, Clone)]
pub struct SensorD128M30 {
    pub sensor: Sensor,
}

impl Default for SensorD128M30 {
    fn default() -> Self {
        let mut sensor = sensor_class(Hertz(30.0), mbps(128.0), gbps(1.0));
        sensor.release.period_s = Some(ms(33.333));
        sensor.release.lines_per_frame = 128;
        sensor.packetization.udp_payload_b = Bytes(64_000.0);
        Self { sensor }
    }
}
crate::net_node!(SensorD128M30, sensor: Sensor);

/// `Tsn8PortBridge :> Bridge`: 8-port 1 GbE time-aware bridge, strict priority, 8 queues, shared
/// buffer of 1 MB.
#[derive(Debug, Clone)]
pub struct Tsn8PortBridge {
    pub bridge: Bridge,
}

impl Default for Tsn8PortBridge {
    fn default() -> Self {
        Self {
            bridge: Bridge {
                shared_buffer_b: Some(Bytes(1.0e6)),
                ..Bridge::with_ports(8)
            },
        }
    }
}
crate::net_node!(Tsn8PortBridge, bridge: Bridge);

/// `Ecu :> ControlEcu`. The Rust name is `EcuPart` because `Ecu` is the vocabulary's ECU part;
/// its type name is still `Ecu`, as in the SysML text.
#[derive(Debug, Clone)]
pub struct EcuPart {
    pub ecu: Ecu,
}

impl Default for EcuPart {
    fn default() -> Self {
        let mut ecu = Ecu::default();
        ecu.station.eth.link_speed_bps = gbps(1.0);
        ecu.cores = Some(4);
        Self { ecu }
    }
}

impl NetNode for EcuPart {
    fn type_name(&self) -> &str {
        "Ecu"
    }
    fn has_laws(&self) -> bool {
        false
    }
    fn device(&self) -> DeviceRef<'_> {
        DeviceRef::Ecu(&self.ecu)
    }
    fn device_mut(&mut self) -> DeviceMut<'_> {
        DeviceMut::Ecu(&mut self.ecu)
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

/// `SteeringActuator :> Actuator`: 100 Mbit/s, 100 ms command timeout, 5 ms response time.
#[derive(Debug, Clone)]
pub struct SteeringActuator {
    pub actuator: Actuator,
}

impl Default for SteeringActuator {
    fn default() -> Self {
        let mut actuator = Actuator {
            command_timeout_s: Some(ms(100.0)),
            response_time_s: Some(ms(5.0)),
            ..Actuator::default()
        };
        actuator.station.eth.link_speed_bps = mbps(100.0);
        Self { actuator }
    }
}
crate::net_node!(SteeringActuator, actuator: Actuator);

/// One cable: `interface <name> : EthLink connect a.pa to b.pb` with its propagation delay.
fn cable(net: &mut Network, name: &str, a: (&str, &str), b: (&str, &str), delay: Seconds) {
    net.connect(name, a, b).propagation_delay_s = delay;
}

/// The Baseline8 configuration: 8 sensors, 2 time-aware bridges, 2 ECUs, 1 actuator, one gPTP
/// domain (P2P, static grandmaster `ecu1`), 12 cables, 9 streams and the `steering` control loop.
pub fn baseline8() -> Network {
    let mut net = Network::new("baseline8");
    // Like its SysML text: `networked_sensors` has the line `sysml_checks!` for this network.
    net.checked = true;
    net.add_node("a1", SensorA2M10::default());
    net.add_node("a2", SensorA2M10::default());
    net.add_node("b1", SensorB8M20::default());
    net.add_node("b2", SensorB8M20::default());
    net.add_node("c1", SensorC32M30::default());
    net.add_node("c2", SensorC32M30::default());
    net.add_node("d1", SensorD128M30::default());
    net.add_node("d2", SensorD128M30::default());
    net.add_node("sw1", Tsn8PortBridge::default());
    net.add_node("sw2", Tsn8PortBridge::default());
    let mut ecu1 = EcuPart::default();
    ecu1.ecu.station.grandmaster_capable = true;
    net.add_node("ecu1", ecu1);
    net.add_node("ecu2", EcuPart::default());
    net.add_node("act1", SteeringActuator::default());

    add_gptp(&mut net);
    add_cabling(&mut net);
    add_streams(&mut net);
    add_control_and_requirements(&mut net);

    net.sim = SimulationConfig {
        duration_s: Seconds(10.0),
        warmup_s: Seconds(2.0),
        seed: 1,
        trace_level: TraceLevel::Full,
        trace_sample_interval_s: us(100.0),
    };
    net
}

/// `part gptp : GptpDomain` with the profile of the SysML text (all of them the library
/// defaults), `grandmaster = ecu1.clock`.
fn add_gptp(net: &mut Network) {
    net.gptp.name = "gptp".into();
    net.gptp.grandmaster = Some("ecu1".into());
    net.gptp.profile = GptpProfile {
        domain_number: 0,
        log_sync_interval: -3,
        log_pdelay_req_interval: 0,
        log_announce_interval: 0,
        sync_receipt_timeout: 3,
        allowed_lost_responses: 3,
        neighbor_prop_delay_thresh_s: ns(800.0),
        bmca_enabled: false,
        two_step: true,
        ptp_pcp: 7,
        ..GptpProfile::default()
    };
}

/// Twelve cables with the propagation delays of the SysML text (5 ns per metre).
fn add_cabling(net: &mut Network) {
    cable(net, "la1", ("a1", "eth"), ("sw1", "p1"), ns(25.0));
    cable(net, "lb1", ("b1", "eth"), ("sw1", "p2"), ns(25.0));
    cable(net, "lc1", ("c1", "eth"), ("sw1", "p3"), ns(25.0));
    cable(net, "ld1", ("d1", "eth"), ("sw1", "p4"), ns(25.0));
    cable(net, "le1", ("ecu1", "eth"), ("sw1", "p5"), ns(10.0));
    cable(net, "la2", ("a2", "eth"), ("sw2", "p1"), ns(25.0));
    cable(net, "lb2", ("b2", "eth"), ("sw2", "p2"), ns(25.0));
    cable(net, "lc2", ("c2", "eth"), ("sw2", "p3"), ns(25.0));
    cable(net, "ld2", ("d2", "eth"), ("sw2", "p4"), ns(25.0));
    cable(net, "le2", ("ecu2", "eth"), ("sw2", "p5"), ns(10.0));
    cable(net, "lact", ("act1", "eth"), ("sw2", "p6"), ns(15.0));
    cable(net, "trunk", ("sw1", "p8"), ("sw2", "p8"), ns(50.0));
}

/// The nine streams, in the SysML declaration order (the requirement's stream indices follow it).
fn add_streams(net: &mut Network) {
    let sensing = [
        ("sa1", "a1"),
        ("sb1", "b1"),
        ("sd1", "d1"),
        ("sa2", "a2"),
        ("sb2", "b2"),
        ("sd2", "d2"),
    ];
    for (name, talker) in sensing {
        let s = net.stream(name, talker, "ecu1");
        s.criticality = Criticality::Sensing;
        s.deadline_s = Some(ms(20.0));
    }
    for (name, talker) in [("sc1", "c1"), ("sc2", "c2")] {
        let s = net.stream(name, talker, "ecu2");
        s.criticality = Criticality::Control;
        s.deadline_s = Some(ms(5.0));
    }
    let cmd = net.stream("cmd", "ecu2", "act1");
    cmd.criticality = Criticality::Control;
    cmd.deadline_s = Some(ms(1.0));
    cmd.bytes_per_frame = Some(Bytes(64.0));
    cmd.release = Some(Release {
        period_s: Some(ms(33.333)),
        phase_s: ms(5.0),
        pattern: TxPattern::SingleBurst,
        ..Release::default()
    });
    cmd.packetization = Some(Packetization {
        pcp: 6,
        ..Packetization::default()
    });

    // Stream -> path allocation (routing is explicit model content).
    net.allocate("sa1", &["la1", "le1"]);
    net.allocate("sa2", &["la2", "trunk", "le1"]);
    net.allocate("sc1", &["lc1", "trunk", "le2"]);
    net.allocate("sc2", &["lc2", "le2"]);
    net.allocate("cmd", &["le2", "lact"]);
}

/// `part steering : ControlLoop` and the two `satisfy` statements.
fn add_control_and_requirements(net: &mut Network) {
    net.loops.push(ControlLoop {
        name: "steering".into(),
        controller: "ecu2".into(),
        inputs: vec!["c1".into(), "c2".into()],
        outputs: vec!["act1".into()],
        sample_period_s: Some(ms(33.333)),
        execution_model: ExecutionModel::TimeTriggered,
        delay_compensation: true,
        max_input_age_s: Some(ms(50.0)),
    });
    net.satisfy(
        "SyncWithin1us",
        "gptp",
        RequirementKind::SyncAccuracy {
            max_offset_s: us(1.0),
            settle_time_s: Seconds(2.0),
        },
    );
    net.satisfy(
        "ControlStreamsOnTime",
        "steering",
        RequirementKind::StreamDeadline {
            max_loss_ratio: 1.0e-6,
        },
    );
}
