//! From the model to a run: values that no run can end with are refused by name, and the ones at
//! the edge work.

use sysml_net::net::reference::EcuPart;
use sysml_net::net::*;
use sysml_net::observe::Observer;
use sysml_net::sim::{simulate, NetSim, RunSummary};
use sysml_net::spec::{NetSpec, TraceLevel};

/// `a` sends `b` 4000 bytes every 5 ms, over one cable.
fn pair() -> Network {
    let mut net = Network::new("lab");
    net.add_node("a", EcuPart::default());
    net.add_node("b", EcuPart::default());
    net.connect("l", ("a", "eth"), ("b", "eth"));
    let s = net.stream("data", "a", "b");
    s.bytes_per_frame = Some(Bytes(4000.0));
    s.release = Some(Release {
        period_s: Some(ms(5.0)),
        ..Release::default()
    });
    s.packetization = Some(Packetization::default());
    net.gptp.grandmaster = Some("a".into());
    net.sim.duration_s = ms(20.0);
    net.sim.warmup_s = Seconds(0.0);
    net.sim.trace_level = TraceLevel::Full;
    net
}

fn run(net: &Network) -> (RunSummary, Observer) {
    simulate(net.to_spec().unwrap()).unwrap()
}

fn refusal(spec: NetSpec) -> String {
    NetSim::new(spec).err().expect("refused")
}

fn refused(change: impl Fn(&mut Network)) -> String {
    let mut net = pair();
    change(&mut net);
    refusal(net.to_spec().unwrap())
}

/// Every frame of 4000 bytes gets there.
fn works(change: impl Fn(&mut Network)) {
    let mut net = pair();
    change(&mut net);
    let (s, _) = run(&net);
    let data = &s.streams[0];
    assert!(data.frames_delivered > 0);
    assert_eq!(data.frames_lost, 0);
}

fn packets(net: &mut Network) -> &mut Packetization {
    net.streams[0].packetization.as_mut().unwrap()
}

fn release(net: &mut Network) -> &mut Release {
    net.streams[0].release.as_mut().unwrap()
}

fn clock_a(net: &mut Network) -> &mut PtpClock {
    net.clock_mut("a").unwrap()
}

// ---- values that no run ends with ----

#[test]
fn an_mtu_without_room_for_data_is_refused() {
    for (ip, smallest) in [(IpVersion::Ipv4, 28.0), (IpVersion::Ipv6, 56.0)] {
        let set = |mtu: f64| {
            move |n: &mut Network| {
                packets(n).ip_version = ip;
                packets(n).mtu_b = Bytes(mtu);
            }
        };
        works(set(smallest));
        for mtu in [smallest - 1.0, 0.0, f64::NAN] {
            let e = refused(set(mtu));
            let wanted = format!("at least {smallest} bytes");
            assert!(e.contains("lab.data: mtu") && e.contains(&wanted), "{e}");
        }
    }
}

#[test]
fn a_stream_that_never_gets_on_is_refused() {
    let e = refused(|n| release(n).period_s = Some(Seconds(1e-10)));
    assert!(e.contains("lab.data: its period is below 1 ns"), "{e}");
    for period in [0.0, -1.0, f64::NAN] {
        let mut spec = pair().to_spec().unwrap();
        spec.streams[0].traffic.period_s = Seconds(period);
        let e = refusal(spec);
        assert!(e.contains("lab.data: its period is below 1 ns"), "{e}");
    }
    let e = refused(|n| release(n).phase_s = Seconds(f64::NAN));
    assert!(e.contains("lab.data: phase is not a number"), "{e}");
    let e = refused(|n| release(n).phase_s = Seconds(1e300));
    assert!(e.contains("lab.data: phase is beyond"), "{e}");
    let e = refused(|n| release(n).period_s = Some(Seconds(1e300)));
    assert!(e.contains("lab.data: period is beyond"), "{e}");
}

#[test]
fn a_clock_without_a_time_or_that_stands_still_is_refused() {
    let e = refused(|n| clock_a(n).start_offset_s = Some(Seconds(f64::NAN)));
    assert!(
        e.contains("lab.a.clock: startOffset is not a number"),
        "{e}"
    );
    let e = refused(|n| clock_a(n).start_offset_s = Some(Seconds(-1e300)));
    assert!(e.contains("lab.a.clock: startOffset is beyond"), "{e}");
    let e = refused(|n| clock_a(n).initial_offset_s = Seconds(f64::INFINITY));
    assert!(
        e.contains("lab.a.clock: initialOffset is not a number"),
        "{e}"
    );
    let e = refused(|n| clock_a(n).drift_ppm = Some(-1e6));
    assert!(e.contains("with this driftPpm it stands still"), "{e}");
    let e = refused(|n| clock_a(n).drift_ppm = Some(f64::NAN));
    assert!(e.contains("driftPpm is not a number"), "{e}");
    for bound in [1e6, -1e6] {
        let e = refused(|n| clock_a(n).nominal_drift_ppm = bound);
        assert!(
            e.contains("with this nominalDriftPpm it stands still"),
            "{e}"
        );
    }
    // The bound of the draw does not matter where the model says the drift itself.
    works(|n| {
        clock_a(n).drift_ppm = Some(5.0);
        clock_a(n).nominal_drift_ppm = 1e6;
    });
    // Ten times too slow: odd, and it runs.
    works(|n| {
        clock_a(n).drift_ppm = Some(-9e5);
        n.sim.duration_s = ms(200.0);
    });
}

/// Seconds since 1970: as many frames as with a clock that starts at 0, and as fast.
#[test]
fn a_clock_may_start_at_the_date_of_today() {
    let data = |start: f64| {
        let mut net = pair();
        clock_a(&mut net).start_offset_s = Some(Seconds(start));
        net.clock_mut("b").unwrap().start_offset_s = Some(Seconds(start));
        // Not where the fifth is just due.
        net.sim.duration_s = ms(18.0);
        run(&net).0.streams.remove(0)
    };
    let (zero, today) = (data(0.0), data(1.8e9));
    assert_eq!(zero.frames_released, 4);
    assert_eq!(today.frames_released, zero.frames_released);
    assert_eq!(today.frames_delivered, zero.frames_delivered);
    assert_eq!(today.latency_max_s, zero.latency_max_s);
}

#[test]
fn a_clock_so_far_from_0_that_it_is_coarse_is_pointed_out() {
    let warned = |start: f64| {
        let mut net = pair();
        clock_a(&mut net).start_offset_s = Some(Seconds(start));
        let w = run(&net).0.warnings;
        w.into_iter().find(|w| w.starts_with("lab.a.clock: so far"))
    };
    for start in [0.0, 37.0, -37.0, 9.0e6] {
        assert_eq!(warned(start), None);
    }
    assert!(warned(9.1e6).unwrap().contains("exact to 2 ns only"));
    assert!(warned(1.8e9).unwrap().contains("exact to 256 ns only"));
    assert!(warned(-1.8e9).is_some());
}

#[test]
fn times_beyond_what_a_run_can_count_to_are_refused() {
    let long = Seconds(5.1e9);
    let e = refused(|n| n.links[0].propagation_delay_s = long);
    assert!(e.contains("lab.l: propagationDelay is beyond"), "{e}");
    assert!(e.contains("158 years"), "{e}");
    let e = refused(|n| n.links[0].delay_asymmetry_s = Seconds(-5.1e9));
    assert!(e.contains("lab.l: delayAsymmetry is beyond"), "{e}");
    let e = refused(|n| n.port_mut("a", "eth").unwrap().phy_tx_latency_s = long);
    assert!(e.contains("lab.a.eth: phyTxLatency is beyond"), "{e}");
    let e = refused(|n| n.port_mut("b", "eth").unwrap().phy_rx_latency_s = long);
    assert!(e.contains("lab.b.eth: phyRxLatency is beyond"), "{e}");
    let stack = |change: fn(&mut HostStack)| {
        refused(move |n| {
            let b: &mut EcuPart = n.part_mut("b").unwrap();
            change(&mut b.ecu.station.stack);
        })
    };
    let e = stack(|s| s.tx_processing.mean = Seconds(5.1e9));
    assert!(
        e.contains("lab.b.stack.txProcessing: mean is beyond"),
        "{e}"
    );
    let e = stack(|s| s.rx_processing.spread = Seconds(5.1e9));
    assert!(
        e.contains("lab.b.stack.rxProcessing: spread is beyond"),
        "{e}"
    );
}

#[test]
fn a_link_without_speed_is_refused() {
    let speed = |bps: f64| {
        refused(move |n| n.port_mut("a", "eth").unwrap().link_speed_bps = BitsPerSecond(bps))
    };
    for bps in [0.0, -1.0] {
        let e = speed(bps);
        assert!(e.contains("lab.l: its speed must be above 0"), "{e}");
    }
}

#[test]
fn gptp_messages_come_at_most_as_often_as_the_standard_allows() {
    let e = refused(|n| n.gptp.profile.log_sync_interval = -25);
    assert!(
        e.contains("lab.gptp: logSyncInterval -25 is below -24"),
        "{e}"
    );
    let e = refused(|n| n.gptp.profile.log_pdelay_req_interval = -25);
    assert!(e.contains("lab.gptp: logPdelayReqInterval -25"), "{e}");
    let mut net = pair();
    net.gptp.profile.log_sync_interval = -24;
    net.gptp.profile.log_pdelay_req_interval = -24;
    assert!(NetSim::new(net.to_spec().unwrap()).is_ok());
}

#[test]
fn a_burst_that_is_not_a_number_turns_the_shaper_off() {
    let mut net = pair();
    let a: &mut EcuPart = net.part_mut("a").unwrap();
    a.ecu.station.nic.shaping_rate_bps = Some(mbps(10.0));
    a.ecu.station.nic.shaping_burst_b = Bytes(f64::NAN);
    let (s, _) = run(&net);
    assert!(s
        .warnings
        .iter()
        .any(|w| w.contains("the NIC is not shaped")));
    assert!(s.streams[0].frames_delivered > 0);
}

// ---- what a stream and a port may say ----

#[test]
fn vlan_ids_that_a_tag_cannot_hold_are_refused() {
    let mut spec = pair().to_spec().unwrap();
    spec.streams[0].traffic.vid = Some(4095);
    let e = refusal(spec.clone());
    assert!(e.contains("lab.data: invalid VLAN ID 4095"), "{e}");
    spec.streams[0].traffic.vid = Some(4094);
    assert!(NetSim::new(spec.clone()).is_ok());
    for (vid, ok) in [(0, false), (1, true), (4094, true), (4095, false)] {
        spec.nodes[0].ports[0].port.gptp_vlan = Some(vid);
        match NetSim::new(spec.clone()) {
            Ok(_) => assert!(ok, "{vid}"),
            Err(e) => assert!(!ok && e.contains("lab.a.eth: invalid gPTP VLAN"), "{e}"),
        }
    }
}

#[test]
fn a_multicast_address_needs_a_group_and_must_be_one() {
    let mut group = pair().to_spec().unwrap();
    group.streams[0].group = Some("g".into());
    let accepts = |change: &dyn Fn(&mut sysml_net::spec::StreamSpec)| {
        let mut spec = group.clone();
        change(&mut spec.streams[0]);
        NetSim::new(spec).map(|_| ())
    };
    let socket = |ip: [u8; 4], port: u16| accepts(&|s| s.udp_multicast_v4 = Some((ip, port)));
    for ip in [[224, 0, 0, 1], [239, 255, 255, 255]] {
        assert_eq!(socket(ip, 1), Ok(()));
    }
    let wrong = "lab.data: invalid IPv4 multicast UDP socket";
    let refuses = |r: Result<(), String>, why: &str| {
        let e = r.expect_err("refused");
        assert!(e.contains(why), "{e}");
    };
    refuses(socket([223, 1, 1, 1], 1), wrong);
    refuses(socket([240, 1, 1, 1], 1), wrong);
    refuses(socket([224, 1, 1, 1], 0), wrong);
    let changed = |change: &dyn Fn(&mut sysml_net::spec::StreamSpec)| {
        accepts(&|s| {
            s.udp_multicast_v4 = Some(([224, 1, 1, 1], 5000));
            change(s);
        })
    };
    refuses(changed(&|s| s.traffic.ip_version = IpVersion::Ipv6), wrong);
    refuses(changed(&|s| s.group = None), wrong);
    refuses(changed(&|s| s.group = Some(String::new())), wrong);
    refuses(changed(&|s| s.broadcast = true), wrong);

    let wrong = "lab.data: invalid multicast group MAC binding";
    let mac = |mac: [u8; 6]| accepts(&|s| s.group_mac = Some(mac));
    assert_eq!(mac([1, 0, 0x5e, 1, 1, 1]), Ok(()));
    assert_eq!(mac([0x91, 0xe0, 0xf0, 0, 0, 1]), Ok(()));
    refuses(mac([2, 0, 0, 0, 0, 1]), wrong);
    refuses(mac([0xff; 6]), wrong);
    refuses(
        accepts(&|s| (s.group, s.group_mac) = (None, Some([1, 0, 0x5e, 1, 1, 1]))),
        wrong,
    );
}

// ---- links and routes ----

#[test]
fn a_cable_may_take_longer_one_way_than_the_other() {
    let latency = |from: &str, to: &str, asymmetry: Seconds| {
        let mut net = pair();
        (net.streams[0].talker, net.streams[0].listener) = (from.into(), to.into());
        net.links[0].propagation_delay_s = us(10.0);
        net.links[0].delay_asymmetry_s = asymmetry;
        run(&net).0.streams[0].latency_min_s.unwrap()
    };
    let same = latency("a", "b", Seconds(0.0));
    // The asymmetry is the whole difference between the two ways.
    for (from, to, wanted) in [("a", "b", 2e-6), ("b", "a", -2e-6)] {
        let longer = latency(from, to, us(4.0)) - same;
        assert!((longer - wanted).abs() < 2e-9, "{from} to {to}: {longer}");
    }
}

/// Two cables between the nodes: `first` from `x1` to `y1`, and a longer one from `x2` to `y2`.
#[test]
fn a_stream_takes_the_cable_between_the_ports_it_names() {
    let mut net = Network::new("lab");
    for (node, ports) in [("x", ["x1", "x2"]), ("y", ["y1", "y2"])] {
        let mut part = EcuPart::default();
        let [main, further] = ports.map(|p| EthPort {
            name: p.into(),
            ..EthPort::default()
        });
        part.ecu.station.eth = main;
        part.ecu.station.other_ports = vec![further];
        net.add_node(node, part);
    }
    net.connect("first", ("x", "x1"), ("y", "y1"));
    net.connect("second", ("x", "x2"), ("y", "y2"));
    net.links[1].propagation_delay_s = us(100.0);
    let s = net.stream("data", "x", "y");
    s.bytes_per_frame = Some(Bytes(1000.0));
    s.release = Some(Release {
        period_s: Some(ms(5.0)),
        ..Release::default()
    });
    net.sim.duration_s = ms(20.0);
    net.sim.warmup_s = Seconds(0.0);
    let spec = net.to_spec().unwrap();
    let takes = |talker: Option<usize>, listener: Option<usize>| {
        let mut spec = spec.clone();
        (spec.streams[0].talker_port, spec.streams[0].listener_port) = (talker, listener);
        let (s, _) = simulate(spec).unwrap();
        let data = s.streams.first()?;
        Some(if data.latency_min_s? > 1e-4 {
            "second"
        } else {
            "first"
        })
    };
    assert_eq!(takes(None, None), Some("first"));
    assert_eq!(takes(Some(1), None), Some("second"));
    assert_eq!(takes(None, Some(1)), Some("second"));
    assert_eq!(takes(Some(0), Some(0)), Some("first"));
    assert_eq!(takes(Some(0), Some(1)), None, "no cable joins these");
}
