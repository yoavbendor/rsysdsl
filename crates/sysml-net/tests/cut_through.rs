//! A cut-through switch forwards a frame once its header is in; a store-and-forward one waits
//! for the whole frame.

use sysml_net::net::*;
use sysml_net::sim::{simulate, StreamSummary};

#[derive(Debug, Clone, Default)]
struct Unit {
    station: EndStation,
}
sysml_net::net_node!(Unit, station: Station);

#[derive(Debug, Clone, Default)]
struct Switch {
    bridge: Bridge,
}
sysml_net::net_node!(Switch, bridge: Bridge);

/// 100 Mb/s: one byte takes 80 ns.
const BYTE_S: f64 = 80e-9;
/// Ethernet, VLAN, IPv4 and UDP headers and the frame check around 1000 bytes of data.
const FRAME_B: f64 = 1000.0 + 14.0 + 4.0 + 20.0 + 8.0 + 4.0;

/// `cam` sends one frame of 1000 bytes every 10 ms through one switch to each receiver.
fn network(forwarding: ForwardingMode, out_bps: f64, receivers: &[&str]) -> Network {
    let mut net = Network::new("lab");
    net.sim.duration_s = ms(500.0);
    net.sim.warmup_s = ms(100.0);
    let mut switch = Switch::default();
    let names = std::iter::once(&"cam").chain(receivers);
    switch.bridge.ports = names
        .clone()
        .map(|n| EthPort {
            name: format!("to_{n}"),
            ..EthPort::default()
        })
        .collect();
    switch.bridge.forwarding = forwarding;
    switch.bridge.fabric_latency = Dist::default();
    net.add_node("sw", switch);
    for name in names {
        let mut unit = Unit::default();
        unit.station.eth.link_speed_bps = match *name {
            "cam" => mbps(100.0),
            _ => BitsPerSecond(out_bps),
        };
        net.add_node(name, unit);
        net.connect(
            &format!("l_{name}"),
            (name, "eth"),
            ("sw", &format!("to_{name}")),
        );
    }
    for to in receivers {
        let s = net.stream(&format!("to_{to}"), "cam", to);
        s.bytes_per_frame = Some(Bytes(1000.0));
        s.group = (receivers.len() > 1).then(|| "all".to_string());
        s.release = Some(Release {
            period_s: Some(ms(10.0)),
            ..Release::default()
        });
    }
    net
}

fn streams(forwarding: ForwardingMode, out_bps: f64, receivers: &[&str]) -> Vec<StreamSummary> {
    let spec = network(forwarding, out_bps, receivers).to_spec().unwrap();
    let about: Vec<_> = spec
        .warnings
        .iter()
        .filter(|w| w.contains("forwarding"))
        .collect();
    assert!(about.is_empty(), "{about:?}");
    let streams = simulate(spec).unwrap().0.streams;
    assert_eq!(streams.len(), receivers.len());
    assert!(streams
        .iter()
        .all(|s| s.frames_delivered > 30 && s.frames_lost == 0));
    streams
}

/// How much sooner the quickest frame of each stream arrives through a cut-through switch.
fn gain(out_bps: f64, receivers: &[&str]) -> Vec<f64> {
    let whole = streams(ForwardingMode::StoreAndForward, out_bps, receivers);
    let cut = streams(ForwardingMode::CutThrough, out_bps, receivers);
    let latency = |s: &StreamSummary| s.latency_min_s.unwrap();
    whole
        .iter()
        .zip(&cut)
        .map(|(w, c)| latency(w) - latency(c))
        .collect()
}

fn assert_gain(got: Vec<f64>, want: f64) {
    for g in got {
        assert!(
            (g - want).abs() < 5e-9,
            "gained {g:e} s, expected {want:e} s"
        );
    }
}

#[test]
fn the_switch_does_not_wait_for_the_rest_of_the_frame() {
    assert_gain(gain(100e6, &["pc"]), (FRAME_B - 64.0) * BYTE_S);
    assert_gain(gain(100e6, &["pc", "log"]), (FRAME_B - 64.0) * BYTE_S);
}

#[test]
fn a_slower_port_cannot_run_out_of_bits() {
    assert_gain(gain(10e6, &["pc"]), (FRAME_B - 64.0) * BYTE_S);
}

#[test]
fn a_faster_port_waits_for_the_whole_frame() {
    assert_gain(gain(1e9, &["pc"]), 0.0);
    assert_gain(gain(1e9, &["pc", "log"]), 0.0);
}
