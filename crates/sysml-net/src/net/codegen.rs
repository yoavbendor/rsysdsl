//! [`Network`] -> Rust source: the code that builds an imported model (`rsysdsl net-import`).
//!
//! [`rust_source`] writes a module whose function builds the same [`Network`] that
//! [`Network::from_spec`] made, so lowering the generated model gives back the spec it came
//! from. The text is the model: edit it, and it is the source of truth.
//!
//! - A struct is written with only the fields that differ from its `Default` (the library's
//!   visible default), then `..Type::default()`. Run state (`live`, `evidence`) is never written.
//! - Floats are written in Rust's shortest round-trip form, so they read back exactly.
//! - Only imported models are generated: a hand-written part has no SysML it came from, so
//!   [`rust_source`] refuses it.
//!
//! Each expression is written as if it started at column 0; the caller indents the lines after
//! its first by [`nest`] when it places the expression in a field or a statement.

use std::fmt::Debug;
use std::fmt::Display;
use std::net::IpAddr;

use super::import::{ImportedDevice, ImportedPart};
use super::*;

/// The `(field, expression)` pairs of one struct literal or one assignment list.
type Fields = Vec<(&'static str, String)>;

/// Adds `name` when `v` differs from its default `d`.
fn put<T: PartialEq>(
    out: &mut Fields,
    name: &'static str,
    v: &T,
    d: &T,
    show: impl Fn(&T) -> String,
) {
    if v != d {
        out.push((name, show(v)));
    }
}

/// The fields of `$v` that differ from their type's default, in the order written here. Every
/// field of the type must be named, so a new one cannot be left out of the generated code by
/// mistake: it does not compile until it is given a writer or listed as not written.
macro_rules! fields {
    ($v:expr, $ty:ident { $($f:ident: $show:expr,)* } not written { $($skip:ident),* }) => {{
        let $ty { $($f: _,)* $($skip: _,)* } = $v;
        let d = $ty::default();
        let mut out = Fields::new();
        $(put(&mut out, stringify!($f), &$v.$f, &d.$f, $show);)*
        out
    }};
}

/// Indents the lines after the first by four spaces: an expression placed one level deeper.
fn nest(text: &str) -> String {
    text.replace('\n', "\n    ")
}

/// `ty { a: x, ..ty::default() }`, one field per line; `ty::default()` when no field differs.
fn lit(ty: &str, fields: Fields) -> String {
    if fields.is_empty() {
        return format!("{ty}::default()");
    }
    braced(ty, &fields, true)
}

/// `ty { a: x, b: y }` for a type without a `Default`: every field is written.
fn lit_all(ty: &str, fields: Fields) -> String {
    braced(ty, &fields, false)
}

fn braced(ty: &str, fields: &Fields, with_default: bool) -> String {
    let mut s = format!("{ty} {{\n");
    for (name, e) in fields {
        s.push_str(&format!("    {name}: {},\n", nest(e)));
    }
    if with_default {
        s.push_str(&format!("    ..{ty}::default()\n"));
    }
    s.push('}');
    s
}

/// The assignments `target.field = value;`, one per field, at statement level.
fn assign(target: &str, fields: &Fields) -> String {
    fields
        .iter()
        .map(|(name, e)| format!("    {target}.{name} = {};\n", nest(e)))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------------------------

/// A float in Rust's shortest form that reads back exactly (`2.5e-8`, `1000000000.0`).
fn float(x: &f64) -> String {
    if x.is_nan() {
        "f64::NAN".into()
    } else if *x == f64::INFINITY {
        "f64::INFINITY".into()
    } else if *x == f64::NEG_INFINITY {
        "f64::NEG_INFINITY".into()
    } else {
        format!("{x:?}")
    }
}

fn int<T: Display>(x: &T) -> String {
    x.to_string()
}

fn boolean(b: &bool) -> String {
    b.to_string()
}

/// An owned string literal.
fn text(s: &String) -> String {
    format!("{s:?}.into()")
}

fn hex(b: &u8) -> String {
    format!("{b:#04x}")
}

/// `Some(x)` or `None`.
fn some<T>(v: &Option<T>, show: impl Fn(&T) -> String) -> String {
    match v {
        Some(x) => format!("Some({})", show(x)),
        None => "None".into(),
    }
}

/// The items separated by `, `, one line.
fn seq<T>(xs: &[T], show: impl Fn(&T) -> String) -> String {
    xs.iter().map(show).collect::<Vec<_>>().join(", ")
}

/// `[a, b]` (an array).
fn arr<T>(xs: &[T], show: impl Fn(&T) -> String) -> String {
    format!("[{}]", seq(xs, show))
}

/// `vec![a, b]`, or one item per line when several are multi-line (as rustfmt writes them).
fn list<T>(xs: &[T], show: impl Fn(&T) -> String) -> String {
    let items: Vec<String> = xs.iter().map(show).collect();
    if items.iter().all(|i| !i.contains('\n')) {
        return format!("vec![{}]", items.join(", "));
    }
    if let [one] = items.as_slice() {
        return format!("vec![{one}]");
    }
    let mut s = String::from("vec![\n");
    for i in &items {
        s.push_str(&format!("    {},\n", nest(i)));
    }
    s.push(']');
    s
}

/// An enum value, by its variant name (every model enum derives `Debug` from its variant names).
fn variant<T: Debug>(ty: &'static str) -> impl Fn(&T) -> String {
    move |v: &T| format!("{ty}::{v:?}")
}

fn ip(a: &IpAddr) -> String {
    match a {
        IpAddr::V4(v) => {
            let o = v.octets();
            format!(
                "std::net::IpAddr::V4(std::net::Ipv4Addr::new({}, {}, {}, {}))",
                o[0], o[1], o[2], o[3]
            )
        }
        IpAddr::V6(v) => format!(
            "std::net::IpAddr::V6(std::net::Ipv6Addr::new({}))",
            seq(&v.segments(), |s| format!("{s:#x}"))
        ),
    }
}

fn allow_lit(a: &Allow) -> String {
    lit_all(
        "Allow",
        vec![("check", text(&a.check)), ("reason", text(&a.reason))],
    )
}

// ---------------------------------------------------------------------------------------------
// Vocabulary types
// ---------------------------------------------------------------------------------------------

fn dist(v: &Dist) -> String {
    let f = fields!(v, Dist {
        kind: variant("DistKind"),
        mean: float,
        spread: float,
        bound: float,
    } not written {});
    lit("Dist", f)
}

fn clock_servo(v: &ClockServo) -> String {
    let f = fields!(v, ClockServo {
        kp: float,
        ki: float,
        freq_clamp_ppm: float,
        max_freq_step_ppm: float,
        step_threshold_s: float,
        lock_threshold_s: float,
        lock_count: int,
    } not written {});
    lit("ClockServo", f)
}

/// A clock. Its run state (`live`) is not written.
fn ptp_clock(v: &PtpClock) -> String {
    let f = fields!(v, PtpClock {
        nominal_drift_ppm: float,
        drift_wander_ppm_per_s: float,
        initial_offset_s: float,
        drift_ppm: |o| some(o, float),
        start_offset_s: |o| some(o, float),
        timestamp_resolution_s: float,
        timestamp_point: variant("TimestampPoint"),
        timestamp_jitter: dist,
        servo: clock_servo,
        domains: |d| list(d, text),
    } not written { live });
    lit("PtpClock", f)
}

fn port_clock(v: &PortClock) -> String {
    let f = fields!(v, PortClock {
        name: text,
        port: text,
        clock: ptp_clock,
    } not written {});
    lit("PortClock", f)
}

fn gptp_profile(v: &GptpProfile) -> String {
    let f = fields!(v, GptpProfile {
        domain_number: int,
        log_sync_interval: int,
        log_pdelay_req_interval: int,
        log_announce_interval: int,
        sync_receipt_timeout: int,
        allowed_lost_responses: int,
        neighbor_prop_delay_thresh_s: float,
        bmca_enabled: boolean,
        two_step: boolean,
        as_capable_static: boolean,
        neighbor_rate_ratio_window: int,
        ptp_pcp: int,
    } not written {});
    lit("GptpProfile", f)
}

fn gptp_fields(v: &GptpDomain) -> Fields {
    fields!(v, GptpDomain {
        name: text,
        profile: gptp_profile,
        grandmaster: |g| some(g, text),
        sync_links: |links| {
            list(links, |link| {
                lit_all(
                    "GptpSyncLink",
                    vec![
                        ("link", text(&link.link)),
                        ("master", text(&link.master)),
                        ("master_log_pdelay", some(&link.master_log_pdelay, int)),
                        ("slave_log_pdelay", some(&link.slave_log_pdelay, int)),
                    ],
                )
            })
        },
        time_source: variant("TimeSource"),
        time_steps: |s| {
            list(s, |s| {
                format!(
                    "TimeStep {{ at_s: {}, by_s: {} }}",
                    float(&s.at_s),
                    float(&s.by_s)
                )
            })
        },
        ptp_epoch_s: int,
        current_utc_offset_s: int,
    } not written {})
}

/// A port. Its run state (`live`) is not written.
fn eth_port(v: &EthPort) -> String {
    let f = fields!(v, EthPort {
        name: text,
        link_speed_bps: float,
        phy_tx_latency_s: float,
        phy_rx_latency_s: float,
        frame_size_limits: |limits| {
            some(limits, |l| {
                lit_all(
                    "FrameSizeLimits",
                    vec![
                        ("rx_untagged", int(&l.rx_untagged)),
                        ("rx_tagged", int(&l.rx_tagged)),
                        ("tx", int(&l.tx)),
                    ],
                )
            })
        },
        mac: |m| some(m, |m| arr(m, hex)),
        ip: |a| some(a, ip),
        prefix_len: |p| some(p, int),
        vlans: |x| list(x, int),
        native_vlan: int,
        gptp_vlan: |v| some(v, int),
        pcp_to_queue: |p| some(p, |a| arr(a, int)),
        allow: |a| list(a, allow_lit),
    } not written { live });
    lit("EthPort", f)
}

/// The fields of a link that `connect` does not set (its name and ends are its arguments).
fn link_fields(v: &Link) -> Fields {
    fields!(v, Link {
        propagation_delay_s: float,
        delay_asymmetry_s: float,
        bit_error_rate: float,
        allow: |a| list(a, allow_lit),
    } not written { name, a, b })
}

fn egress(v: &Egress) -> String {
    let f = fields!(v, Egress {
        shaper: variant("ShaperKind"),
        pcp_to_queue: |p| some(p, |a| arr(a, int)),
        preemption_enabled: boolean,
        queue_capacity_b: |c| some(c, float),
        cell_size_b: |c| some(c, int),
        max_frames: |m| some(m, int),
    } not written {});
    lit("Egress", f)
}

fn nic(v: &Nic) -> String {
    let f = fields!(v, Nic {
        tx_queues: int,
        interrupt_coalescing_s: float,
        hw_timestamping: boolean,
        shaping_rate_bps: |r| some(r, float),
        shaping_burst_b: float,
    } not written {});
    lit("Nic", f)
}

fn host_stack(v: &HostStack) -> String {
    let f = fields!(v, HostStack {
        tx_processing: dist,
        rx_processing: dist,
        reassembly_timeout_s: float,
        reassembly_buffer_b: float,
        rx_sink_rate_bps: |r| some(r, float),
        rx_sink_buffer_b: |b| some(b, float),
    } not written {});
    lit("HostStack", f)
}

fn tcam_egress(output: &TcamEgress) -> String {
    let tag = match output.tag {
        VlanEdit::PushService { vid } => {
            lit_all("VlanEdit::PushService", vec![("vid", some(&vid, int))])
        }
        VlanEdit::Insert { vid, pcp } => lit_all(
            "VlanEdit::Insert",
            vec![("vid", int(&vid)), ("pcp", int(&pcp))],
        ),
        other => variant("VlanEdit")(&other),
    };
    lit_all(
        "TcamEgress",
        vec![
            ("port", text(&output.port)),
            ("queue", some(&output.queue, int)),
            ("tag", tag),
        ],
    )
}

fn tcam_action(action: &TcamAction) -> String {
    match action {
        TcamAction::Forward { port, queue, vlan } => lit_all(
            "TcamAction::Forward",
            vec![
                ("port", text(port)),
                ("queue", some(queue, int)),
                ("vlan", some(vlan, int)),
            ],
        ),
        TcamAction::ForwardVector {
            mode,
            allow_ingress,
            outputs,
            queue,
            mirror,
        } => lit_all(
            "TcamAction::ForwardVector",
            vec![
                ("mode", variant("PortVectorMode")(mode)),
                ("allow_ingress", boolean(allow_ingress)),
                ("outputs", list(outputs, tcam_egress)),
                ("queue", some(queue, int)),
                ("mirror", some(mirror, tcam_egress)),
            ],
        ),
        _ => variant("TcamAction")(action),
    }
}

fn l2_forwarding(value: &L2Forwarding) -> String {
    let vlans = value
        .vlans
        .iter()
        .map(|(vid, domain)| {
            let domain = lit_all(
                "VlanDomain",
                vec![
                    ("fid", int(&domain.fid)),
                    ("ports", list(&domain.ports, text)),
                ],
            );
            format!("({vid}, {domain})")
        })
        .collect::<Vec<_>>();
    let pvids = value
        .pvids
        .iter()
        .map(|(port, vid)| format!("({}, {vid})", text(port)))
        .collect::<Vec<_>>();
    let map = |entries: &[String]| {
        format!(
            "std::collections::BTreeMap::from({})",
            arr(entries, Clone::clone)
        )
    };
    let envelopes = value
        .mirror_envelopes
        .iter()
        .map(|(port, envelope)| {
            let format = lit_all(
                "MirrorEnvelope",
                vec![("prefix", arr(&envelope.prefix, hex))],
            );
            format!("({}, {format})", text(port))
        })
        .collect::<Vec<_>>();
    lit_all(
        "L2Forwarding",
        vec![
            ("vlans", map(&vlans)),
            (
                "egress_tags",
                map(&value
                    .egress_tags
                    .iter()
                    .map(|(vid, ports)| {
                        let entries = ports
                            .iter()
                            .map(|(port, mode)| {
                                format!("({}, {})", text(port), variant("VlanTagMode")(mode))
                            })
                            .collect::<Vec<_>>();
                        format!("({vid}, {})", map(&entries))
                    })
                    .collect::<Vec<_>>()),
            ),
            ("mirror_envelopes", map(&envelopes)),
            ("pvids", map(&pvids)),
            (
                "ingress_priority",
                map(&value
                    .ingress_priority
                    .iter()
                    .map(|(port, priority)| {
                        let fields = lit_all(
                            "IngressPriority",
                            vec![
                                ("queues", arr(&priority.queues, |queue| some(queue, int))),
                                ("include_dei", boolean(&priority.include_dei)),
                            ],
                        );
                        format!("({}, {fields})", text(port))
                    })
                    .collect::<Vec<_>>()),
            ),
            (
                "ingress_meters",
                map(&value
                    .ingress_meters
                    .iter()
                    .map(|(port, meters)| {
                        let meters = list(meters, |meter| {
                            lit_all(
                                "IngressMeter",
                                vec![
                                    ("traffic", variant("MeterTraffic")(&meter.traffic)),
                                    ("rate_numerator_bps", int(&meter.rate_numerator_bps)),
                                    ("rate_denominator", int(&meter.rate_denominator)),
                                    ("burst_bytes", int(&meter.burst_bytes)),
                                ],
                            )
                        });
                        format!("({}, {meters})", text(port))
                    })
                    .collect::<Vec<_>>()),
            ),
            (
                "static_entries",
                list(&value.static_entries, |entry| {
                    lit_all(
                        "StaticMacEntry",
                        vec![
                            ("fid", int(&entry.fid)),
                            ("mac", arr(&entry.mac, hex)),
                            ("port", text(&entry.port)),
                        ],
                    )
                }),
            ),
            (
                "static_groups",
                list(&value.static_groups, |entry| {
                    lit_all(
                        "StaticGroupEntry",
                        vec![
                            ("fid", int(&entry.fid)),
                            ("mac", arr(&entry.mac, hex)),
                            ("ports", list(&entry.ports, text)),
                        ],
                    )
                }),
            ),
            (
                "flood_unknown_unicast",
                list(&value.flood_unknown_unicast, text),
            ),
            (
                "flood_unknown_multicast",
                list(&value.flood_unknown_multicast, text),
            ),
            ("flood_broadcast", list(&value.flood_broadcast, text)),
            (
                "learning",
                some(&value.learning, |learning| {
                    lit_all(
                        "MacLearning",
                        vec![
                            ("capacity", int(&learning.capacity)),
                            ("age_ns", int(&learning.age_ns)),
                            ("prevent_moves", boolean(&learning.prevent_moves)),
                        ],
                    )
                }),
            ),
        ],
    )
}

fn tcam_rule(v: &TcamRule) -> String {
    lit_all(
        "TcamRule",
        vec![
            ("name", text(&v.name)),
            ("ingress_ports", list(&v.ingress_ports, text)),
            ("match_envelope", boolean(&v.match_envelope)),
            ("normalize_untagged", boolean(&v.normalize_untagged)),
            ("counter", some(&v.counter, int)),
            ("ingress_vlan", some(&v.ingress_vlan, int)),
            ("offset", int(&v.offset)),
            ("value", list(&v.value, hex)),
            ("mask", list(&v.mask, hex)),
            ("action", tcam_action(&v.action)),
        ],
    )
}

fn bridge(v: &Bridge) -> String {
    let f = fields!(v, Bridge {
        kind: variant("BridgeKind"),
        forwarding: variant("ForwardingMode"),
        fabric_latency: dist,
        shared_buffer_b: |b| some(b, float),
        multicast_entries: |m| some(m, int),
        unknown_multicast: variant("UnknownMulticast"),
        loop_protection: variant("LoopProtection"),
        allow: |a| list(a, allow_lit),
        clock: ptp_clock,
        grandmaster_capable: boolean,
        ports: |p| list(p, eth_port),
        egress: egress,
        parser_depth_b: int,
        tcam: |t| list(t, tcam_rule),
        tcam_only: boolean,
        l2: |l2| some(l2, l2_forwarding),
        management: |m| some(m, management),
    } not written {});
    lit("Bridge", f)
}

fn management(v: &SwitchManagement) -> String {
    let f = fields!(v, SwitchManagement {
        port: text,
        link_speed_bps: float,
        link_latency_s: float,
        port_tag_b: int,
        queue_limit: int,
        ptp_first: boolean,
        ptp_receive: dist,
        ptp_transmit: dist,
        timestamp_read: dist,
        servo_update: dist,
        table_write: dist,
        background_period_s: |p| some(p, float),
        background_work: dist,
        flash_sector_b: float,
        flash_sector_write: dist,
        flash_blocks_cpu: boolean,
        settings_b: float,
        boot_time_s: float,
        boot_resets_switch: boolean,
        cold_start: boolean,
        inactive_rules: |r| list(r, text),
        events: |e| list(e, management_event),
    } not written { live });
    lit("SwitchManagement", f)
}

fn management_event(v: &ManagementEvent) -> String {
    let f = fields!(v, ManagementEvent {
        name: text,
        kind: variant("ManagementEventKind"),
        at_s: float,
        disable_rules: |r| list(r, text),
        enable_rules: |r| list(r, text),
        table_writes: int,
        save: boolean,
        image_b: float,
    } not written {});
    lit("ManagementEvent", f)
}

fn station(v: &EndStation) -> String {
    let f = fields!(v, EndStation {
        clock: ptp_clock,
        grandmaster_capable: boolean,
        gptp_relay: boolean,
        nic: nic,
        stack: host_stack,
        eth: eth_port,
        egress: egress,
        other_ports: |p| list(p, eth_port),
        other_clocks: |c| list(c, port_clock),
        time_domain: |d| some(d, text),
    } not written {});
    lit("EndStation", f)
}

fn release(v: &Release) -> String {
    let f = fields!(v, Release {
        period_s: |p| some(p, float),
        phase_s: float,
        active_fraction: float,
        pattern: variant("TxPattern"),
        lines_per_frame: int,
    } not written {});
    lit("Release", f)
}

fn packetization(v: &Packetization) -> String {
    let f = fields!(v, Packetization {
        ip_version: variant("IpVersion"),
        mtu_b: float,
        udp_payload_b: float,
        vlan_tagged: boolean,
        vid: |v| some(v, int),
        pcp: int,
        dscp: int,
    } not written {});
    lit("Packetization", f)
}

fn sensor(v: &Sensor) -> String {
    let f = fields!(v, Sensor {
        station: station,
        frame_rate_hz: |r| some(r, float),
        avg_data_rate_bps: |r| some(r, float),
        release: release,
        packetization: packetization,
    } not written {});
    lit("Sensor", f)
}

fn ecu(v: &Ecu) -> String {
    let f = fields!(v, Ecu {
        station: station,
        cores: |c| some(c, int),
    } not written {});
    lit("Ecu", f)
}

fn mcu(v: &Mcu) -> String {
    let f = fields!(v, Mcu {
        station: station,
        cores: |c| some(c, int),
    } not written {});
    lit("Mcu", f)
}

fn actuator(v: &Actuator) -> String {
    let f = fields!(v, Actuator {
        station: station,
        command_timeout_s: |t| some(t, float),
        response_time_s: |t| some(t, float),
    } not written {});
    lit("Actuator", f)
}

// ---------------------------------------------------------------------------------------------
// Nodes, links, streams
// ---------------------------------------------------------------------------------------------

/// The device of an imported node, as the `ImportedDevice` variant holding its part.
fn device(d: &ImportedDevice) -> String {
    match d {
        ImportedDevice::Bridge(b) => format!("ImportedDevice::Bridge({})", bridge(b)),
        ImportedDevice::Sensor(s) => format!("ImportedDevice::Sensor({})", sensor(s)),
        ImportedDevice::Ecu(e) => format!("ImportedDevice::Ecu({})", ecu(e)),
        ImportedDevice::Mcu(m) => format!("ImportedDevice::Mcu({})", mcu(m)),
        ImportedDevice::Actuator(a) => format!("ImportedDevice::Actuator({})", actuator(a)),
        ImportedDevice::Station(s) => format!("ImportedDevice::Station({})", station(s)),
    }
}

/// `net.add_node("name", ImportedPart { .. });` for an imported node; any other node is refused.
fn node_stmt(e: &NodeEntry) -> Result<String, String> {
    let part = e
        .part
        .as_any()
        .downcast_ref::<ImportedPart>()
        .ok_or_else(|| {
            format!(
                "only imported models are generated: node `{}` is a hand-written part ({}), not one read from SysML",
                e.name,
                e.part.type_name()
            )
        })?;
    let value = lit_all(
        "ImportedPart",
        vec![
            ("type_name", text(&part.type_name)),
            ("device", device(&part.device)),
        ],
    );
    Ok(format!(
        "    let part = {};\n    net.add_node({:?}, part);\n",
        nest(&value),
        e.name
    ))
}

/// `let l = net.connect(..);` and the link's own values, or just the call.
fn builder_stmt(var: &str, call: &str, fields: &Fields) -> String {
    if fields.is_empty() {
        return format!("    {call};\n");
    }
    format!("    let {var} = {call};\n{}", assign(var, fields))
}

fn link_stmt(l: &Link) -> String {
    let call = format!(
        "net.connect({:?}, ({:?}, {:?}), ({:?}, {:?}))",
        l.name, l.a.0, l.a.1, l.b.0, l.b.1
    );
    builder_stmt("l", &call, &link_fields(l))
}

fn stream_fields(v: &Stream) -> Fields {
    fields!(v, Stream {
        criticality: variant("Criticality"),
        deadline_s: |x| some(x, float),
        release: |r| some(r, release),
        packetization: |p| some(p, packetization),
        bytes_per_frame: |b| some(b, float),
        group: |g| some(g, text),
        group_mac: |mac| some(mac, |v| arr(v, hex)),
        udp_multicast_v4: |s| some(s, |(address, port)| format!("({address:?}, {port})")),
        broadcast: boolean,
    } not written { name, talker, listener, allocated, live })
}

/// `let s = net.stream(..);`, the stream's own values, and its allocation (`allocate`).
fn stream_stmt(s: &Stream) -> String {
    let call = format!("net.stream({:?}, {:?}, {:?})", s.name, s.talker, s.listener);
    let mut out = builder_stmt("s", &call, &stream_fields(s));
    if !s.allocated.is_empty() {
        let links: Vec<String> = s.allocated.iter().map(|l| format!("{l:?}")).collect();
        out.push_str(&format!(
            "    net.allocate({:?}, &[{}]);\n",
            s.name,
            links.join(", ")
        ));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Network-level values
// ---------------------------------------------------------------------------------------------

fn sim_fields(v: &SimulationConfig) -> Fields {
    fields!(v, SimulationConfig {
        duration_s: float,
        warmup_s: float,
        seed: int,
        trace_level: variant("TraceLevel"),
        trace_sample_interval_s: float,
    } not written {})
}

fn environment_fields(v: &Environment) -> Fields {
    fields!(v, Environment {
        ambient_c: float,
    } not written {})
}

fn loop_stmt(l: &ControlLoop) -> String {
    let f = fields!(l, ControlLoop {
        name: text,
        controller: text,
        inputs: |x| list(x, text),
        outputs: |x| list(x, text),
        sample_period_s: |p| some(p, float),
        execution_model: variant("ExecutionModel"),
        delay_compensation: boolean,
        max_input_age_s: |a| some(a, float),
    } not written {});
    format!("    net.loops.push({});\n", nest(&lit("ControlLoop", f)))
}

fn requirement_kind(k: &RequirementKind) -> String {
    match k {
        RequirementKind::SyncAccuracy {
            max_offset_s,
            settle_time_s,
        } => lit_all(
            "RequirementKind::SyncAccuracy",
            vec![
                ("max_offset_s", float(max_offset_s)),
                ("settle_time_s", float(settle_time_s)),
            ],
        ),
        RequirementKind::StreamDeadline { max_loss_ratio } => lit_all(
            "RequirementKind::StreamDeadline",
            vec![("max_loss_ratio", float(max_loss_ratio))],
        ),
    }
}

/// `satisfy`. The verdict (`evidence`) is run state and is not written.
fn requirement_stmt(r: &Requirement) -> String {
    format!(
        "    let kind = {};\n    net.satisfy({:?}, {:?}, kind);\n",
        nest(&requirement_kind(&r.kind)),
        r.id,
        r.by
    )
}

fn draft_stmt(d: &Draft) -> String {
    let value = lit_all(
        "Draft",
        vec![
            ("path", text(&d.path)),
            ("value", text(&d.value)),
            ("note", text(&d.note)),
        ],
    );
    format!("    net.drafts.push({});\n", nest(&value))
}

fn frame_sync(s: &FrameSync) -> String {
    match s {
        FrameSync::FreeRunning => "FrameSync::FreeRunning".into(),
        FrameSync::DomainClock { domain } => lit_all(
            "FrameSync::DomainClock",
            vec![("domain", some(domain, text))],
        ),
        FrameSync::ExternalSync { domain } => lit_all(
            "FrameSync::ExternalSync",
            vec![("domain", some(domain, text))],
        ),
    }
}

fn pipeline_input(input: &PipelineInput) -> String {
    match input {
        PipelineInput::MipiChannel { channel } => lit_all(
            "PipelineInput::MipiChannel",
            vec![("channel", text(channel))],
        ),
        PipelineInput::EthStream { stream } => {
            lit_all("PipelineInput::EthStream", vec![("stream", text(stream))])
        }
    }
}

fn mipi_channel_stmt(ch: &MipiChannelSpec) -> String {
    let value = lit_all(
        "MipiChannelSpec",
        vec![
            ("name", text(&ch.name)),
            ("camera", text(&ch.camera)),
            ("ecu", text(&ch.ecu)),
            ("port", text(&ch.port)),
            ("virtual_channel", int(&ch.virtual_channel)),
            ("lanes", int(&ch.lanes)),
            ("lane_rate_bps", float(&ch.lane_rate_bps)),
            ("frame_rate_hz", float(&ch.frame_rate_hz)),
            ("phase_s", float(&ch.phase_s)),
            ("active_fraction", float(&ch.active_fraction)),
            ("bytes_per_frame", float(&ch.bytes_per_frame)),
            ("rx_fifo_bytes", some(&ch.rx_fifo_bytes, float)),
            ("sync", frame_sync(&ch.sync)),
            ("drift_ppm", some(&ch.drift_ppm, float)),
        ],
    );
    format!("    net.mipi_channel({});\n", nest(&value))
}

fn pipeline_trigger(t: &PipelineTrigger) -> String {
    match t {
        PipelineTrigger::MipiChannel { channel } => lit_all(
            "PipelineTrigger::MipiChannel",
            vec![("channel", text(channel))],
        ),
        PipelineTrigger::EthStream { stream } => {
            lit_all("PipelineTrigger::EthStream", vec![("stream", text(stream))])
        }
        PipelineTrigger::Periodic {
            fps,
            phase_s,
            sync,
            inputs,
            require_fresh_input,
        } => lit_all(
            "PipelineTrigger::Periodic",
            vec![
                ("fps", float(fps)),
                ("phase_s", float(phase_s)),
                ("sync", frame_sync(sync)),
                ("inputs", list(inputs, pipeline_input)),
                ("require_fresh_input", boolean(require_fresh_input)),
            ],
        ),
    }
}

fn pipeline_stmt(p: &PipelineSpec) -> String {
    let value = lit_all(
        "PipelineSpec",
        vec![
            ("name", text(&p.name)),
            ("ecu", text(&p.ecu)),
            ("trigger", pipeline_trigger(&p.trigger)),
            ("processing_delay", dist(&p.processing_delay)),
            ("decimation", int(&p.decimation)),
            ("max_in_flight", some(&p.max_in_flight, int)),
            ("emits", list(&p.emits, text)),
        ],
    );
    format!("    net.pipeline({});\n", nest(&value))
}

// ---------------------------------------------------------------------------------------------
// The module
// ---------------------------------------------------------------------------------------------

/// Whether `s` is a plain Rust identifier.
fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with(|c: char| c.is_ascii_digit())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The body of the generated function: nodes, links, streams, the gPTP domain and the rest.
fn body(net: &Network) -> Result<String, String> {
    let mut b = String::new();
    for e in &net.nodes {
        b.push_str(&node_stmt(e)?);
    }
    for l in &net.links {
        b.push_str(&link_stmt(l));
    }
    for s in &net.streams {
        b.push_str(&stream_stmt(s));
    }
    for ch in &net.mipi_channels {
        b.push_str(&mipi_channel_stmt(ch));
    }
    for p in &net.pipelines {
        b.push_str(&pipeline_stmt(p));
    }
    b.push_str(&assign("net.gptp", &gptp_fields(&net.gptp)));
    for d in &net.other_domains {
        b.push_str(&format!(
            "    net.other_domains.push({});\n",
            nest(&lit("GptpDomain", gptp_fields(d)))
        ));
    }
    b.push_str(&assign("net.sim", &sim_fields(&net.sim)));
    b.push_str(&assign(
        "net.environment",
        &environment_fields(&net.environment),
    ));
    for l in &net.loops {
        b.push_str(&loop_stmt(l));
    }
    for r in &net.requirements {
        b.push_str(&requirement_stmt(r));
    }
    for d in &net.drafts {
        b.push_str(&draft_stmt(d));
    }
    Ok(b)
}

/// The Rust module text of an imported network: `pub fn <fn_name>() -> Network` builds it.
///
/// `source` is what the model was read from (for the header; a file name, not an absolute path).
/// Fails when the network holds a node that is not an [`ImportedPart`], or when `fn_name` is not
/// an identifier.
pub fn rust_source(net: &Network, fn_name: &str, source: &str) -> Result<String, String> {
    if !is_ident(fn_name) {
        return Err(format!("`{fn_name}` is not a Rust function name"));
    }
    let body = body(net)?;
    let mutable = if body.is_empty() { "" } else { "mut " };
    Ok(format!(
        "//! Generated by `rsysdsl net-import` from {source}; edit freely: this file is now the model.\n\
         \n\
         use sysml_net::net::import::{{ImportedDevice, ImportedPart}};\n\
         use sysml_net::net::*;\n\
         \n\
         // A literal names only the fields that differ from the default and ends in `..default()`,\n\
         // which stays harmless where every field happens to differ.\n\
         #[allow(clippy::needless_update)]\n\
         pub fn {fn_name}() -> Network {{\n\
         \x20   let {mutable}net = Network::new({:?});\n\
         {body}\
         \x20   net\n\
         }}\n",
        net.name
    ))
}

/// The default name of the generated function for a system part: its last name segment in
/// snake_case (`baseline8` -> `baseline8`, `NetSensorsRef` -> `net_sensors_ref`).
pub fn fn_name_for(system: &str) -> String {
    let last = system.rsplit("::").next().unwrap_or(system);
    let mut out = String::new();
    let mut prev_lower = false;
    for c in last.chars() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && prev_lower {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        } else if !out.ends_with('_') {
            out.push('_');
            prev_lower = false;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    match trimmed.chars().next() {
        None => "net".into(),
        Some(c) if c.is_ascii_digit() => format!("net_{trimmed}"),
        Some(_) => trimmed,
    }
}
