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

/// `vec![a, b]`, or one item per line when an item is multi-line.
fn list<T>(xs: &[T], show: impl Fn(&T) -> String) -> String {
    let items: Vec<String> = xs.iter().map(show).collect();
    if items.iter().all(|i| !i.contains('\n')) {
        return format!("vec![{}]", items.join(", "));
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
    let d = Dist::default();
    let mut f = Fields::new();
    put(&mut f, "kind", &v.kind, &d.kind, variant("DistKind"));
    put(&mut f, "mean", &v.mean, &d.mean, float);
    put(&mut f, "spread", &v.spread, &d.spread, float);
    put(&mut f, "bound", &v.bound, &d.bound, float);
    lit("Dist", f)
}

fn clock_servo(v: &ClockServo) -> String {
    let d = ClockServo::default();
    let mut f = Fields::new();
    put(&mut f, "kp", &v.kp, &d.kp, float);
    put(&mut f, "ki", &v.ki, &d.ki, float);
    put(
        &mut f,
        "freq_clamp_ppm",
        &v.freq_clamp_ppm,
        &d.freq_clamp_ppm,
        float,
    );
    put(
        &mut f,
        "max_freq_step_ppm",
        &v.max_freq_step_ppm,
        &d.max_freq_step_ppm,
        float,
    );
    put(
        &mut f,
        "step_threshold_s",
        &v.step_threshold_s,
        &d.step_threshold_s,
        float,
    );
    put(
        &mut f,
        "lock_threshold_s",
        &v.lock_threshold_s,
        &d.lock_threshold_s,
        float,
    );
    put(&mut f, "lock_count", &v.lock_count, &d.lock_count, int);
    lit("ClockServo", f)
}

/// A clock. Its run state (`live`) is not written.
fn ptp_clock(v: &PtpClock) -> String {
    let d = PtpClock::default();
    let mut f = Fields::new();
    put(
        &mut f,
        "nominal_drift_ppm",
        &v.nominal_drift_ppm,
        &d.nominal_drift_ppm,
        float,
    );
    put(
        &mut f,
        "drift_wander_ppm_per_s",
        &v.drift_wander_ppm_per_s,
        &d.drift_wander_ppm_per_s,
        float,
    );
    put(
        &mut f,
        "initial_offset_s",
        &v.initial_offset_s,
        &d.initial_offset_s,
        float,
    );
    put(&mut f, "drift_ppm", &v.drift_ppm, &d.drift_ppm, |o| {
        some(o, float)
    });
    put(
        &mut f,
        "start_offset_s",
        &v.start_offset_s,
        &d.start_offset_s,
        |o| some(o, float),
    );
    put(
        &mut f,
        "timestamp_resolution_s",
        &v.timestamp_resolution_s,
        &d.timestamp_resolution_s,
        float,
    );
    put(
        &mut f,
        "timestamp_point",
        &v.timestamp_point,
        &d.timestamp_point,
        variant("TimestampPoint"),
    );
    put(
        &mut f,
        "timestamp_jitter",
        &v.timestamp_jitter,
        &d.timestamp_jitter,
        dist,
    );
    put(&mut f, "servo", &v.servo, &d.servo, clock_servo);
    lit("PtpClock", f)
}

fn gptp_profile(v: &GptpProfile) -> String {
    let d = GptpProfile::default();
    let mut f = Fields::new();
    put(
        &mut f,
        "domain_number",
        &v.domain_number,
        &d.domain_number,
        int,
    );
    put(
        &mut f,
        "log_sync_interval",
        &v.log_sync_interval,
        &d.log_sync_interval,
        int,
    );
    put(
        &mut f,
        "log_pdelay_req_interval",
        &v.log_pdelay_req_interval,
        &d.log_pdelay_req_interval,
        int,
    );
    put(
        &mut f,
        "log_announce_interval",
        &v.log_announce_interval,
        &d.log_announce_interval,
        int,
    );
    put(
        &mut f,
        "sync_receipt_timeout",
        &v.sync_receipt_timeout,
        &d.sync_receipt_timeout,
        int,
    );
    put(
        &mut f,
        "allowed_lost_responses",
        &v.allowed_lost_responses,
        &d.allowed_lost_responses,
        int,
    );
    put(
        &mut f,
        "neighbor_prop_delay_thresh_s",
        &v.neighbor_prop_delay_thresh_s,
        &d.neighbor_prop_delay_thresh_s,
        float,
    );
    put(
        &mut f,
        "bmca_enabled",
        &v.bmca_enabled,
        &d.bmca_enabled,
        boolean,
    );
    put(&mut f, "two_step", &v.two_step, &d.two_step, boolean);
    put(
        &mut f,
        "as_capable_static",
        &v.as_capable_static,
        &d.as_capable_static,
        boolean,
    );
    put(
        &mut f,
        "neighbor_rate_ratio_window",
        &v.neighbor_rate_ratio_window,
        &d.neighbor_rate_ratio_window,
        int,
    );
    put(&mut f, "ptp_pcp", &v.ptp_pcp, &d.ptp_pcp, int);
    lit("GptpProfile", f)
}

fn gptp_fields(v: &GptpDomain) -> Fields {
    let d = GptpDomain::default();
    let mut f = Fields::new();
    put(&mut f, "name", &v.name, &d.name, text);
    put(&mut f, "profile", &v.profile, &d.profile, gptp_profile);
    put(&mut f, "grandmaster", &v.grandmaster, &d.grandmaster, |g| {
        some(g, text)
    });
    put(
        &mut f,
        "sync_links",
        &v.sync_links,
        &d.sync_links,
        |links| {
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
    );
    put(&mut f, "ptp_epoch_s", &v.ptp_epoch_s, &d.ptp_epoch_s, int);
    put(
        &mut f,
        "current_utc_offset_s",
        &v.current_utc_offset_s,
        &d.current_utc_offset_s,
        int,
    );
    f
}

/// A port. Its run state (`live`) is not written.
fn eth_port(v: &EthPort) -> String {
    let d = EthPort::default();
    let mut f = Fields::new();
    put(&mut f, "name", &v.name, &d.name, text);
    put(
        &mut f,
        "link_speed_bps",
        &v.link_speed_bps,
        &d.link_speed_bps,
        float,
    );
    put(
        &mut f,
        "phy_tx_latency_s",
        &v.phy_tx_latency_s,
        &d.phy_tx_latency_s,
        float,
    );
    put(
        &mut f,
        "phy_rx_latency_s",
        &v.phy_rx_latency_s,
        &d.phy_rx_latency_s,
        float,
    );
    put(
        &mut f,
        "frame_size_limits",
        &v.frame_size_limits,
        &d.frame_size_limits,
        |limits| {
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
    );
    put(&mut f, "mac", &v.mac, &d.mac, |m| some(m, |m| arr(m, hex)));
    put(&mut f, "ip", &v.ip, &d.ip, |a| some(a, ip));
    put(&mut f, "prefix_len", &v.prefix_len, &d.prefix_len, |p| {
        some(p, int)
    });
    put(&mut f, "vlans", &v.vlans, &d.vlans, |x| list(x, int));
    put(&mut f, "native_vlan", &v.native_vlan, &d.native_vlan, int);
    put(&mut f, "gptp_vlan", &v.gptp_vlan, &d.gptp_vlan, |v| {
        some(v, int)
    });
    put(
        &mut f,
        "pcp_to_queue",
        &v.pcp_to_queue,
        &d.pcp_to_queue,
        |p| some(p, |a| arr(a, int)),
    );
    put(&mut f, "allow", &v.allow, &d.allow, |a| list(a, allow_lit));
    lit("EthPort", f)
}

/// The fields of a link that `connect` does not set (its name and ends are its arguments).
fn link_fields(v: &Link) -> Fields {
    let d = Link::default();
    let mut f = Fields::new();
    put(
        &mut f,
        "propagation_delay_s",
        &v.propagation_delay_s,
        &d.propagation_delay_s,
        float,
    );
    put(
        &mut f,
        "delay_asymmetry_s",
        &v.delay_asymmetry_s,
        &d.delay_asymmetry_s,
        float,
    );
    put(
        &mut f,
        "bit_error_rate",
        &v.bit_error_rate,
        &d.bit_error_rate,
        float,
    );
    put(&mut f, "allow", &v.allow, &d.allow, |a| list(a, allow_lit));
    f
}

fn egress(v: &Egress) -> String {
    let d = Egress::default();
    let mut f = Fields::new();
    put(
        &mut f,
        "shaper",
        &v.shaper,
        &d.shaper,
        variant("ShaperKind"),
    );
    put(
        &mut f,
        "pcp_to_queue",
        &v.pcp_to_queue,
        &d.pcp_to_queue,
        |p| some(p, |a| arr(a, int)),
    );
    put(
        &mut f,
        "preemption_enabled",
        &v.preemption_enabled,
        &d.preemption_enabled,
        boolean,
    );
    put(
        &mut f,
        "queue_capacity_b",
        &v.queue_capacity_b,
        &d.queue_capacity_b,
        |c| some(c, float),
    );
    lit("Egress", f)
}

fn nic(v: &Nic) -> String {
    let d = Nic::default();
    let mut f = Fields::new();
    put(&mut f, "tx_queues", &v.tx_queues, &d.tx_queues, int);
    put(
        &mut f,
        "interrupt_coalescing_s",
        &v.interrupt_coalescing_s,
        &d.interrupt_coalescing_s,
        float,
    );
    put(
        &mut f,
        "hw_timestamping",
        &v.hw_timestamping,
        &d.hw_timestamping,
        boolean,
    );
    put(
        &mut f,
        "shaping_rate_bps",
        &v.shaping_rate_bps,
        &d.shaping_rate_bps,
        |r| some(r, float),
    );
    put(
        &mut f,
        "shaping_burst_b",
        &v.shaping_burst_b,
        &d.shaping_burst_b,
        float,
    );
    lit("Nic", f)
}

fn host_stack(v: &HostStack) -> String {
    let d = HostStack::default();
    let mut f = Fields::new();
    put(
        &mut f,
        "tx_processing",
        &v.tx_processing,
        &d.tx_processing,
        dist,
    );
    put(
        &mut f,
        "rx_processing",
        &v.rx_processing,
        &d.rx_processing,
        dist,
    );
    put(
        &mut f,
        "reassembly_timeout_s",
        &v.reassembly_timeout_s,
        &d.reassembly_timeout_s,
        float,
    );
    put(
        &mut f,
        "reassembly_buffer_b",
        &v.reassembly_buffer_b,
        &d.reassembly_buffer_b,
        float,
    );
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
    let d = Bridge::default();
    let mut f = Fields::new();
    put(&mut f, "kind", &v.kind, &d.kind, variant("BridgeKind"));
    put(
        &mut f,
        "forwarding",
        &v.forwarding,
        &d.forwarding,
        variant("ForwardingMode"),
    );
    put(
        &mut f,
        "fabric_latency",
        &v.fabric_latency,
        &d.fabric_latency,
        dist,
    );
    put(
        &mut f,
        "shared_buffer_b",
        &v.shared_buffer_b,
        &d.shared_buffer_b,
        |b| some(b, float),
    );
    put(
        &mut f,
        "multicast_entries",
        &v.multicast_entries,
        &d.multicast_entries,
        |m| some(m, int),
    );
    put(
        &mut f,
        "unknown_multicast",
        &v.unknown_multicast,
        &d.unknown_multicast,
        variant("UnknownMulticast"),
    );
    put(
        &mut f,
        "loop_protection",
        &v.loop_protection,
        &d.loop_protection,
        variant("LoopProtection"),
    );
    put(&mut f, "allow", &v.allow, &d.allow, |a| list(a, allow_lit));
    put(&mut f, "clock", &v.clock, &d.clock, ptp_clock);
    put(
        &mut f,
        "grandmaster_capable",
        &v.grandmaster_capable,
        &d.grandmaster_capable,
        boolean,
    );
    put(&mut f, "ports", &v.ports, &d.ports, |p| list(p, eth_port));
    put(&mut f, "egress", &v.egress, &d.egress, egress);
    put(
        &mut f,
        "parser_depth_b",
        &v.parser_depth_b,
        &d.parser_depth_b,
        int,
    );
    put(&mut f, "tcam", &v.tcam, &d.tcam, |t| list(t, tcam_rule));
    put(&mut f, "tcam_only", &v.tcam_only, &d.tcam_only, boolean);
    put(&mut f, "l2", &v.l2, &d.l2, |l2| some(l2, l2_forwarding));
    lit("Bridge", f)
}

fn station(v: &EndStation) -> String {
    let d = EndStation::default();
    let mut f = Fields::new();
    put(&mut f, "clock", &v.clock, &d.clock, ptp_clock);
    put(
        &mut f,
        "grandmaster_capable",
        &v.grandmaster_capable,
        &d.grandmaster_capable,
        boolean,
    );
    put(&mut f, "nic", &v.nic, &d.nic, nic);
    put(&mut f, "stack", &v.stack, &d.stack, host_stack);
    put(&mut f, "eth", &v.eth, &d.eth, eth_port);
    put(&mut f, "egress", &v.egress, &d.egress, egress);
    lit("EndStation", f)
}

fn release(v: &Release) -> String {
    let d = Release::default();
    let mut f = Fields::new();
    put(&mut f, "period_s", &v.period_s, &d.period_s, |p| {
        some(p, float)
    });
    put(&mut f, "phase_s", &v.phase_s, &d.phase_s, float);
    put(
        &mut f,
        "active_fraction",
        &v.active_fraction,
        &d.active_fraction,
        float,
    );
    put(
        &mut f,
        "pattern",
        &v.pattern,
        &d.pattern,
        variant("TxPattern"),
    );
    put(
        &mut f,
        "lines_per_frame",
        &v.lines_per_frame,
        &d.lines_per_frame,
        int,
    );
    lit("Release", f)
}

fn packetization(v: &Packetization) -> String {
    let d = Packetization::default();
    let mut f = Fields::new();
    put(
        &mut f,
        "ip_version",
        &v.ip_version,
        &d.ip_version,
        variant("IpVersion"),
    );
    put(&mut f, "mtu_b", &v.mtu_b, &d.mtu_b, float);
    put(
        &mut f,
        "udp_payload_b",
        &v.udp_payload_b,
        &d.udp_payload_b,
        float,
    );
    put(
        &mut f,
        "vlan_tagged",
        &v.vlan_tagged,
        &d.vlan_tagged,
        boolean,
    );
    put(&mut f, "pcp", &v.pcp, &d.pcp, int);
    put(&mut f, "dscp", &v.dscp, &d.dscp, int);
    lit("Packetization", f)
}

fn sensor(v: &Sensor) -> String {
    let d = Sensor::default();
    let mut f = Fields::new();
    put(&mut f, "station", &v.station, &d.station, station);
    put(
        &mut f,
        "frame_rate_hz",
        &v.frame_rate_hz,
        &d.frame_rate_hz,
        |r| some(r, float),
    );
    put(
        &mut f,
        "avg_data_rate_bps",
        &v.avg_data_rate_bps,
        &d.avg_data_rate_bps,
        |r| some(r, float),
    );
    put(&mut f, "release", &v.release, &d.release, release);
    put(
        &mut f,
        "packetization",
        &v.packetization,
        &d.packetization,
        packetization,
    );
    lit("Sensor", f)
}

fn ecu(v: &Ecu) -> String {
    let d = Ecu::default();
    let mut f = Fields::new();
    put(&mut f, "station", &v.station, &d.station, station);
    put(&mut f, "cores", &v.cores, &d.cores, |c| some(c, int));
    lit("Ecu", f)
}

fn actuator(v: &Actuator) -> String {
    let d = Actuator::default();
    let mut f = Fields::new();
    put(&mut f, "station", &v.station, &d.station, station);
    put(
        &mut f,
        "command_timeout_s",
        &v.command_timeout_s,
        &d.command_timeout_s,
        |t| some(t, float),
    );
    put(
        &mut f,
        "response_time_s",
        &v.response_time_s,
        &d.response_time_s,
        |t| some(t, float),
    );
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
    let d = Stream::default();
    let mut f = Fields::new();
    put(
        &mut f,
        "criticality",
        &v.criticality,
        &d.criticality,
        variant("Criticality"),
    );
    put(&mut f, "deadline_s", &v.deadline_s, &d.deadline_s, |x| {
        some(x, float)
    });
    put(&mut f, "release", &v.release, &d.release, |r| {
        some(r, release)
    });
    put(
        &mut f,
        "packetization",
        &v.packetization,
        &d.packetization,
        |p| some(p, packetization),
    );
    put(
        &mut f,
        "bytes_per_frame",
        &v.bytes_per_frame,
        &d.bytes_per_frame,
        |b| some(b, float),
    );
    put(&mut f, "group", &v.group, &d.group, |g| some(g, text));
    put(&mut f, "group_mac", &v.group_mac, &d.group_mac, |mac| {
        some(mac, |v| arr(v, hex))
    });
    put(
        &mut f,
        "udp_multicast_v4",
        &v.udp_multicast_v4,
        &d.udp_multicast_v4,
        |s| some(s, |(address, port)| format!("({address:?}, {port})")),
    );
    put(&mut f, "broadcast", &v.broadcast, &d.broadcast, boolean);
    f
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
    let d = SimulationConfig::default();
    let mut f = Fields::new();
    put(&mut f, "duration_s", &v.duration_s, &d.duration_s, float);
    put(&mut f, "warmup_s", &v.warmup_s, &d.warmup_s, float);
    put(&mut f, "seed", &v.seed, &d.seed, int);
    put(
        &mut f,
        "trace_level",
        &v.trace_level,
        &d.trace_level,
        variant("TraceLevel"),
    );
    put(
        &mut f,
        "trace_sample_interval_s",
        &v.trace_sample_interval_s,
        &d.trace_sample_interval_s,
        float,
    );
    f
}

fn environment_fields(v: &Environment) -> Fields {
    let d = Environment::default();
    let mut f = Fields::new();
    put(&mut f, "ambient_c", &v.ambient_c, &d.ambient_c, float);
    f
}

fn loop_stmt(l: &ControlLoop) -> String {
    let d = ControlLoop::default();
    let mut f = Fields::new();
    put(&mut f, "name", &l.name, &d.name, text);
    put(&mut f, "controller", &l.controller, &d.controller, text);
    put(&mut f, "inputs", &l.inputs, &d.inputs, |x| list(x, text));
    put(&mut f, "outputs", &l.outputs, &d.outputs, |x| list(x, text));
    put(
        &mut f,
        "sample_period_s",
        &l.sample_period_s,
        &d.sample_period_s,
        |p| some(p, float),
    );
    put(
        &mut f,
        "execution_model",
        &l.execution_model,
        &d.execution_model,
        variant("ExecutionModel"),
    );
    put(
        &mut f,
        "delay_compensation",
        &l.delay_compensation,
        &d.delay_compensation,
        boolean,
    );
    put(
        &mut f,
        "max_input_age_s",
        &l.max_input_age_s,
        &d.max_input_age_s,
        |a| some(a, float),
    );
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
    b.push_str(&assign("net.gptp", &gptp_fields(&net.gptp)));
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
