//! The network vocabulary: one definition for the Rust model and for the SysML library.
//!
//! Every setting is defined here and nowhere else. From these types come the definitions of
//! `SysmlStdNet` ([`crate::library`]), what a network looks like in SysML
//! ([`super::sysml`]), how SysML is read into a network, and the Rust source of an imported
//! network ([`super::codegen`]). A field without a SysML form does not compile unless it says
//! why it has none.
//!
//! A time, data rate, size or frequency has a type that says its unit
//! ([`sysml_dsl::measures`]): `= 5.0` or `= gbps(1.0)` for a delay does not compile.
//!
//! The first paragraph of a doc comment is also the `doc` of the SysML definition.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use sysml_dsl::ir::values::{nest, RustLiteral};
use sysml_dsl::measures::*;
use sysml_dsl::prelude::sysml;

use super::{ClockLive, Live, ManagementLive, PortLive, StreamLive};
use crate::spec::{Allow, IngressMeter, IngressPriority, L2Forwarding, MirrorEnvelope, VlanDomain};

pub use net_vocabulary::*;

const fn fixed(mean: Seconds) -> Dist {
    Dist {
        kind: DistKind::Fixed,
        mean,
        spread: Seconds(0.0),
        bound: Seconds(0.0),
    }
}

/// `RustLiteral` for a type of [`crate::spec`]: every field is written.
macro_rules! rust_literal {
    ($ty:ident { $($f:ident),* }) => {
        impl RustLiteral for $ty {
            fn rust(&self) -> String {
                let $ty { $($f),* } = self;
                let mut s = String::from(concat!(stringify!($ty), " {\n"));
                $(s.push_str(&format!("    {}: {},\n", stringify!($f), nest(&$f.rust())));)*
                s + "}"
            }
        }
    };
}
rust_literal!(Allow { check, reason });
rust_literal!(VlanDomain { fid, ports });
rust_literal!(IngressPriority {
    queues,
    include_dei
});
rust_literal!(MirrorEnvelope { prefix });
rust_literal!(IngressMeter {
    traffic,
    rate_numerator_bps,
    rate_denominator,
    burst_bytes
});
rust_literal!(L2Forwarding {
    vlans,
    egress_tags,
    pvids,
    static_entries,
    ingress_priority,
    ingress_meters,
    mirror_envelopes,
    static_groups,
    flood_unknown_unicast,
    flood_unknown_multicast,
    flood_broadcast,
    learning
});

/// An unnamed source: a pipeline must say which.
impl Default for PipelineInput {
    fn default() -> Self {
        Self::MipiChannel {
            channel: String::new(),
        }
    }
}

/// An unnamed source: a pipeline must say which.
impl Default for PipelineTrigger {
    fn default() -> Self {
        Self::MipiChannel {
            channel: String::new(),
        }
    }
}

/// An IPv4 or IPv6 address; `0.0.0.0` if nothing is said.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ip(pub std::net::IpAddr);

impl Default for Ip {
    fn default() -> Self {
        Self(std::net::Ipv4Addr::UNSPECIFIED.into())
    }
}

impl RustLiteral for Ip {
    fn rust(&self) -> String {
        format!("Ip({})", self.0.rust())
    }
}

impl TcamStage {
    fn is_ingress(&self) -> bool {
        *self == Self::Ingress
    }
}

impl TimeSource {
    fn is_oscillator(&self) -> bool {
        *self == Self::Oscillator
    }
}

// ---------------------------------------------------------------------------------------------
// Defaults of saved networks (serde)
// ---------------------------------------------------------------------------------------------

fn is_at_once(t: &Seconds) -> bool {
    *t == Seconds(0.0)
}

fn is_zero(v: &i32) -> bool {
    *v == 0
}
fn default_true() -> bool {
    true
}
fn default_nrr_window() -> u32 {
    8
}
fn default_ptp_epoch_s() -> u64 {
    crate::spec::DEFAULT_PTP_EPOCH_S
}
fn default_utc_offset_s() -> i32 {
    37
}
pub(super) fn default_vlan() -> u16 {
    1
}
fn default_vlans() -> Vec<u16> {
    vec![default_vlan()]
}
fn is_default_vlan(v: &u16) -> bool {
    *v == default_vlan()
}
fn default_parser_depth() -> u32 {
    128
}
fn default_active_fraction() -> f64 {
    0.8
}
fn default_decimation() -> u32 {
    1
}

// ---------------------------------------------------------------------------------------------
// Values whose SysML form differs from the Rust one (`with = ..`)
// ---------------------------------------------------------------------------------------------

type Warn<'a> = &'a mut dyn FnMut(&str);

/// A MAC address: `"02:00:5e:10:00:01"`.
mod mac {
    use super::Warn;
    pub type Sysml = Option<String>;
    pub fn to_sysml(mac: &Option<[u8; 6]>) -> Sysml {
        mac.as_ref().map(super::mac_text::to_sysml)
    }
    pub fn from_sysml(text: Sysml, warn: Warn) -> Option<[u8; 6]> {
        let text = text.filter(|t| !t.trim().is_empty())?;
        let mac = crate::check::parse_mac(text.trim());
        if mac.is_none() {
            warn(&format!("`{text}` is not a MAC address; derived instead"));
        }
        mac
    }
}

mod mac_text {
    use super::Warn;
    pub type Sysml = String;
    pub fn to_sysml(mac: &[u8; 6]) -> Sysml {
        let parts: Vec<String> = mac.iter().map(|b| format!("{b:02x}")).collect();
        parts.join(":")
    }
    pub fn from_sysml(text: Sysml, warn: Warn) -> [u8; 6] {
        super::mac::from_sysml(Some(text), warn).unwrap_or_default()
    }
}

/// An IPv4 or IPv6 address: `"10.0.0.7"`.
mod ip_text {
    use super::Ip;
    use super::Warn;
    pub type Sysml = String;
    pub fn to_sysml(ip: &Ip) -> Sysml {
        ip.0.to_string()
    }
    pub fn from_sysml(text: Sysml, warn: Warn) -> Ip {
        text.trim().parse().map(Ip).unwrap_or_else(|_| {
            warn(&format!("`{text}` is not an IP address"));
            Ip::default()
        })
    }
}

/// Bytes as hexadecimal text: `"08 00"`.
mod bytes {
    use super::Warn;
    pub type Sysml = String;
    pub fn to_sysml(bytes: &[u8]) -> Sysml {
        let parts: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
        parts.join(" ")
    }
    pub fn from_sysml(text: Sysml, warn: Warn) -> Vec<u8> {
        let digits: Vec<u8> = text
            .bytes()
            .filter(|c| !matches!(c, b' ' | b':' | b'_'))
            .collect();
        let pair = |p: &[u8]| {
            let hex = std::str::from_utf8(p).ok()?;
            u8::from_str_radix(hex, 16).ok().filter(|_| p.len() == 2)
        };
        match digits.chunks(2).map(pair).collect() {
            Some(bytes) => bytes,
            None => {
                warn(&format!("`{text}` is not bytes in hexadecimal"));
                Vec::new()
            }
        }
    }
}

/// `"239.1.1.1:5000"`: an IPv4 multicast group and its UDP port.
mod udp_group {
    use super::Warn;
    use std::net::SocketAddrV4;
    pub type Sysml = Option<String>;
    pub fn to_sysml(group: &Option<([u8; 4], u16)>) -> Sysml {
        group.map(|(ip, port)| SocketAddrV4::new(ip.into(), port).to_string())
    }
    pub fn from_sysml(text: Sysml, warn: Warn) -> Option<([u8; 4], u16)> {
        let text = text?;
        match text.trim().parse::<SocketAddrV4>() {
            Ok(a) => Some((a.ip().octets(), a.port())),
            Err(_) => {
                warn(&format!("`{text}` is not an IPv4 address and port"));
                None
            }
        }
    }
}

/// `("mac_clash: <reason>", ...)`. A check without a reason is not allowed to fail.
mod allowed {
    use super::Warn;
    use crate::spec::Allow;
    pub type Sysml = Vec<String>;
    pub fn to_sysml(allow: &[Allow]) -> Sysml {
        let text = |a: &Allow| format!("{}: {}", a.check, a.reason);
        allow.iter().map(text).collect()
    }
    pub fn from_sysml(items: Sysml, warn: Warn) -> Vec<Allow> {
        let mut parse = |item: &String| item.parse().map_err(|why: String| warn(&why)).ok();
        items.iter().filter_map(&mut parse).collect()
    }
}

/// A grandmaster named by its node (`ecu1`) is that node's main clock (`ecu1.clock`).
mod main_clock {
    use super::Warn;
    pub fn to_sysml(gm: &Option<String>) -> Option<String> {
        gm.as_ref().map(|g| match g.contains('.') {
            true => g.clone(),
            false => format!("{g}.clock"),
        })
    }
    pub fn from_sysml(path: Option<String>, _: Warn) -> Option<String> {
        path.map(|p| p.strip_suffix(".clock").map(str::to_string).unwrap_or(p))
    }
}

/// [`L2Forwarding`]'s maps as lists of entries.
mod l2_view {
    use super::*;
    pub type Sysml = Option<L2Tables>;

    pub fn to_sysml(l2: &Option<L2Forwarding>) -> Sysml {
        let L2Forwarding {
            vlans,
            egress_tags,
            pvids,
            static_entries,
            ingress_priority,
            ingress_meters,
            mirror_envelopes,
            static_groups,
            flood_unknown_unicast,
            flood_unknown_multicast,
            flood_broadcast,
            learning,
        } = l2.clone()?;
        let vlan = |(vid, VlanDomain { fid, ports })| VlanEntry { vid, fid, ports };
        let priority = |(
            port,
            IngressPriority {
                queues,
                include_dei,
            },
        )| PortPriority {
            port,
            queues: queues.map(|q: Option<u8>| q.map_or(-1, i16::from)),
            include_dei,
        };
        let meter = |port: &String, m: IngressMeter| PortMeter {
            port: port.clone(),
            traffic: m.traffic,
            rate_numerator_bps: m.rate_numerator_bps,
            rate_denominator: m.rate_denominator,
            burst_b: m.burst_bytes,
        };
        Some(L2Tables {
            vlans: vlans.into_iter().map(vlan).collect(),
            egress_tags: egress_tags
                .into_iter()
                .flat_map(|(vid, ports)| {
                    let tag = move |(port, mode)| EgressTag { vid, port, mode };
                    ports.into_iter().map(tag)
                })
                .collect(),
            pvids: pvids
                .into_iter()
                .map(|(port, vid)| PortVlan { port, vid })
                .collect(),
            static_entries,
            static_groups,
            ingress_priority: ingress_priority.into_iter().map(priority).collect(),
            ingress_meters: ingress_meters
                .into_iter()
                .flat_map(|(port, ms)| ms.into_iter().map(move |m| meter(&port, m)))
                .collect(),
            mirror_envelopes: mirror_envelopes
                .into_iter()
                .map(|(port, MirrorEnvelope { prefix })| PortEnvelope {
                    port,
                    prefix: prefix.to_vec(),
                })
                .collect(),
            flood_unknown_unicast,
            flood_unknown_multicast,
            flood_broadcast,
            learning,
        })
    }

    pub fn from_sysml(tables: Sysml, warn: Warn) -> Option<L2Forwarding> {
        let t = tables?;
        let mut l2 = L2Forwarding {
            static_entries: t.static_entries,
            static_groups: t.static_groups,
            flood_unknown_unicast: t.flood_unknown_unicast,
            flood_unknown_multicast: t.flood_unknown_multicast,
            flood_broadcast: t.flood_broadcast,
            learning: t.learning,
            ..L2Forwarding::default()
        };
        for VlanEntry { vid, fid, ports } in t.vlans {
            l2.vlans.insert(vid, VlanDomain { fid, ports });
        }
        for EgressTag { vid, port, mode } in t.egress_tags {
            l2.egress_tags.entry(vid).or_default().insert(port, mode);
        }
        for PortVlan { port, vid } in t.pvids {
            l2.pvids.insert(port, vid);
        }
        for p in t.ingress_priority {
            let queues = p.queues.map(|q| u8::try_from(q).ok());
            let include_dei = p.include_dei;
            l2.ingress_priority.insert(
                p.port,
                IngressPriority {
                    queues,
                    include_dei,
                },
            );
        }
        for m in t.ingress_meters {
            l2.ingress_meters
                .entry(m.port)
                .or_default()
                .push(IngressMeter {
                    traffic: m.traffic,
                    rate_numerator_bps: m.rate_numerator_bps,
                    rate_denominator: m.rate_denominator,
                    burst_bytes: m.burst_b,
                });
        }
        for PortEnvelope { port, prefix } in t.mirror_envelopes {
            match <[u8; 6]>::try_from(prefix) {
                Ok(prefix) => {
                    l2.mirror_envelopes.insert(port, MirrorEnvelope { prefix });
                }
                Err(_) => warn(&format!("the envelope of `{port}` needs 6 bytes; ignored")),
            }
        }
        Some(l2)
    }
}

/// A further clock of an end station: a subcomponent with its own oscillator and servo, tied to
/// one of the station's Ethernet ports (a NIC's hardware clock). It timestamps that port's gPTP
/// messages and is synchronized through it. Ports without one use the station's main clock.
///
/// In SysML it is a `PtpClock` that gives its `ethPort`.
#[sysml::data(name = "PtpClock")]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortClock {
    #[sysml::usage_name]
    pub name: String,
    /// The name of the port it is tied to.
    #[sysml::attr(name = "ethPort")]
    pub port: String,
    #[serde(flatten)]
    #[sysml::base]
    pub clock: PtpClock,
}

#[sysml::package(name = "SysmlStdNet", library)]
#[sysml::import("ScalarValues::*")]
#[sysml::import("ISQ::*")]
#[sysml::import("SI::*")]
#[sysml::import("Time::*")]
#[sysml::import("Metaobjects::SemanticMetadata")]
/// Networked sensing, time sync and feedback control on a shared Ethernet substrate.
pub mod net_vocabulary {
    use super::*;
    use sysml_dsl::core_contracts::Receives;

    /// Traffic intent; drives default PCP mapping, monitors and the interference report.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum Criticality {
        Sync,
        Safety,
        Control,
        Sensing,
        Management,
        #[default]
        BestEffort,
    }

    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum IpVersion {
        #[default]
        Ipv4,
        Ipv6,
    }

    /// How a sensor spreads one frame's datagrams over its active window.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum TxPattern {
        /// Evenly spaced datagrams across activeFraction * period.
        Paced,
        /// One back-to-back burst per scan line, lines evenly spaced.
        #[default]
        PerLineBurst,
        /// Whole frame back-to-back at frame start (worst case).
        SingleBurst,
    }

    /// Where event messages are timestamped; sets which delays gPTP can compensate.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum TimestampPoint {
        #[default]
        Phy,
        Mac,
        Software,
    }

    /// timeAware: 802.1AS relay with residence-time correction. transparent: plain switch
    /// (queueing becomes time error).
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum BridgeKind {
        #[default]
        TimeAware,
        Transparent,
    }

    /// Saved as "is it cut-through".
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(from = "bool", into = "bool")]
    pub enum ForwardingMode {
        #[default]
        StoreAndForward,
        CutThrough,
    }

    /// A bridge's protection against layer-2 loops (spanning tree or ring protection).
    ///
    /// The simulator does not run any of these protocols; the configuration check uses it.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum LoopProtection {
        #[default]
        None,
        Stp,
        Rstp,
        Mstp,
        Erps,
    }

    /// What a switch's management controller is told to do.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum ManagementEventKind {
        /// Write the switch tables, then save the settings to flash if `save`.
        #[default]
        SettingsUpdate,
        /// Write a new image to flash, then reboot.
        FirmwareUpdate,
        Reboot,
    }

    /// What a bridge does with a multicast frame its table has no entry for.
    ///
    /// Saved as "is it flooded".
    #[sysml::enum_def(values, name = "UnknownMulticastAction")]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(from = "bool", into = "bool")]
    pub enum UnknownMulticast {
        /// To every port but the ingress (IGMP/MLD snooping off).
        #[default]
        Flood,
        Drop,
    }

    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum ShaperKind {
        /// 802.1Q.
        #[default]
        StrictPriority,
        /// 802.1Qav CBS.
        CreditBased,
        /// 802.1Qbv TAS (gate control list).
        TimeAware,
        /// 802.1Qcr ATS.
        Asynchronous,
    }

    /// What keeps a grandmaster's time: its own oscillator, or an external reference such as
    /// GPS (true time).
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum TimeSource {
        /// Its own oscillator, with the clock's drift and start offset.
        #[default]
        Oscillator,
        /// An external reference such as GPS: true time.
        External,
    }

    /// When a controller reads inputs and writes outputs.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum ExecutionModel {
        #[default]
        EventTriggered,
        TimeTriggered,
        LogicalExecutionTime,
    }

    #[sysml::enum_def(values)]
    #[derive(
        Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord, Serialize, Deserialize,
    )]
    #[serde(rename_all = "camelCase")]
    pub enum TraceLevel {
        Off,
        Summary,
        #[default]
        Events,
        Full,
    }

    #[sysml::enum_def(values, name = "DistributionKind")]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum DistKind {
        #[default]
        Fixed,
        Uniform,
        Normal,
        Exponential,
    }

    /// Where in the switch a TCAM rule looks at a frame.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum TcamStage {
        /// As the frame came in, before the VLAN and address tables.
        #[default]
        Ingress,
        /// As it is about to leave, once for each port it leaves by, before that port's queue. It
        /// sees the messages of the switch itself too, gPTP among them.
        Egress,
    }

    /// How the TCAM port vector modifies the destination set from the VLAN bridge.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum PortVectorMode {
        #[default]
        Replace,
        Add,
        Intersect,
    }

    /// Wire tagging for a physical member of a VLAN.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub enum VlanTagMode {
        #[default]
        Tagged,
        Untagged,
    }

    #[sysml::enum_def(values)]
    #[derive(
        Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord, Serialize, Deserialize,
    )]
    #[serde(rename_all = "camelCase")]
    pub enum MeterTraffic {
        #[default]
        Broadcast,
        KnownMulticast,
    }

    /// A random duration; `fixed` uses only `mean`. Seeds come from SimulationConfig.
    #[sysml::data(name = "DurationDistribution")]
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    pub struct Dist {
        #[sysml::attr(default = DistKind::Fixed)]
        pub kind: DistKind,
        #[sysml::attr]
        pub mean: Seconds,
        /// Std-dev (normal) or half-width (uniform).
        #[sysml::attr]
        pub spread: Seconds,
        /// Hard upper bound used by worst-case analysis.
        #[sysml::attr]
        pub bound: Seconds,
    }

    /// The settings of a PI clock servo of a gPTP slave. `ServoLoop` is the servo at work.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct ClockServo {
        /// Fraction of the measured phase error removed per Sync.
        #[sysml::attr(dimensionless, default = 0.7)]
        pub kp: f64,
        /// Frequency gain on the offset/interval slope.
        #[sysml::attr(dimensionless, default = 0.4)]
        pub ki: f64,
        #[sysml::attr(dimensionless, default = 500.0)]
        pub freq_clamp_ppm: f64,
        #[sysml::attr(dimensionless, default = 50.0)]
        pub max_freq_step_ppm: f64,
        /// Offsets above this are stepped, not slewed.
        #[sysml::attr(name = "stepThreshold", default = ms(1.0))]
        pub step_threshold_s: Seconds,
        /// |offset| below this counts as locked.
        #[sysml::attr(name = "lockThreshold", default = us(1.0))]
        pub lock_threshold_s: Seconds,
        /// Consecutive in-threshold Syncs: locking -> locked.
        #[sysml::attr(dimensionless, default = 3)]
        pub lock_count: u32,
    }

    /// One Sync has been measured: the Follow_Up is there, and with it the grandmaster's time.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SyncMeasured {
        /// The clock's time minus the grandmaster's, at the ingress of the Sync.
        #[sysml::attr(name = "offset")]
        pub offset_s: Seconds,
        /// Time since the Sync before it; 0 for the first one.
        #[sysml::attr(name = "interval")]
        pub interval_s: Seconds,
        /// The grandmaster's rate over that of the clock's own oscillator.
        #[sysml::attr(dimensionless)]
        pub rate_ratio: f64,
    }

    /// No Sync came for longer than the profile's `syncReceiptTimeout`.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SyncLost {}

    /// A clock servo at work: its settings, and what it has worked out from the Syncs so far.
    ///
    /// The simulator runs this one, one for every clock and domain.
    #[sysml::part]
    #[sysml::exhibit(name = "servoState", state = ServoState)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct ServoLoop {
        #[sysml::part]
        pub settings: ClockServo,
        /// The frequency correction of the clock: the integral part of the controller.
        #[sysml::attr(dimensionless, default = 0.0)]
        pub integral_ppm: f64,
        /// The fraction of the measured offset that the last Sync took out of the clock: the
        /// proportional part.
        #[sysml::attr(dimensionless, default = 0.0)]
        pub offset_removed: f64,
        /// Syncs in a row with an offset within `lockThreshold`.
        #[sysml::attr(dimensionless, default = 0)]
        pub consecutive_in_lock: u32,
    }

    /// `value`, but at most `bound` away from zero.
    #[sysml::calc]
    pub fn limited(value: f64, bound: f64) -> f64 {
        value.max(-bound).min(bound)
    }

    /// Too far off to steer: set the clock to the grandmaster's time, and take the frequency from
    /// the rate ratio.
    #[sysml::action]
    pub fn set_clock(servo: &mut ServoLoop, rate_ratio: f64) {
        servo.offset_removed = 1.0;
        servo.integral_ppm = limited((rate_ratio - 1.0) * 1e6, servo.settings.freq_clamp_ppm);
        servo.consecutive_in_lock = 0;
    }

    /// The PI law. The offset is what the wrong frequency has made of the time since the last
    /// Sync, so its slope is the error of the frequency.
    #[sysml::action]
    pub fn steer_clock(servo: &mut ServoLoop, offset: Seconds, interval: Seconds) {
        if interval.value() > 0.0 {
            let slope_ppm = offset / interval * 1e6;
            let change = limited(
                -servo.settings.ki * slope_ppm,
                servo.settings.max_freq_step_ppm,
            );
            servo.integral_ppm =
                limited(servo.integral_ppm + change, servo.settings.freq_clamp_ppm);
        }
        servo.offset_removed = servo.settings.kp;
        if offset.abs() <= servo.settings.lock_threshold_s {
            servo.consecutive_in_lock += 1;
        } else {
            servo.consecutive_in_lock = 0;
        }
    }

    /// What the servo does at a Sync once its clock has been set.
    #[sysml::action]
    pub fn follow_sync(servo: &mut ServoLoop, offset: Seconds, interval: Seconds, rate_ratio: f64) {
        if offset.abs() > servo.settings.step_threshold_s {
            set_clock(servo, rate_ratio);
        } else {
            steer_clock(servo, offset, interval);
        }
    }

    /// The Syncs before this no longer count for the lock.
    #[sysml::action]
    pub fn forget_lock(servo: &mut ServoLoop) {
        servo.consecutive_in_lock = 0;
    }

    /// How well a clock follows its grandmaster. A grandmaster's own clock is `locked`.
    #[sysml::state(subject = ServoLoop)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ServoState {
        /// No Sync yet, or the gPTP stack has restarted.
        #[sysml::transition(on = SyncMeasured, effect = set_clock(subject, event.rate_ratio), to = Locking)]
        Unlocked,
        #[sysml::transition(on = SyncMeasured, guard = event.offset_s.abs() <= subject.settings.lock_threshold_s && subject.consecutive_in_lock + 1 >= subject.settings.lock_count, effect = follow_sync(subject, event.offset_s, event.interval_s, event.rate_ratio), to = Locked)]
        #[sysml::transition(on = SyncMeasured, guard = event.offset_s.abs() > subject.settings.lock_threshold_s || subject.consecutive_in_lock + 1 < subject.settings.lock_count, effect = follow_sync(subject, event.offset_s, event.interval_s, event.rate_ratio), to = Locking)]
        #[sysml::transition(on = SyncLost, effect = forget_lock(subject), to = Holdover)]
        #[sysml::transition(on = Restart, effect = forget_lock(subject), to = Unlocked)]
        Locking,
        #[sysml::transition(on = SyncMeasured, guard = event.offset_s.abs() <= subject.settings.lock_threshold_s, effect = follow_sync(subject, event.offset_s, event.interval_s, event.rate_ratio), to = Locked)]
        #[sysml::transition(on = SyncMeasured, guard = event.offset_s.abs() > subject.settings.lock_threshold_s, effect = follow_sync(subject, event.offset_s, event.interval_s, event.rate_ratio), to = Locking)]
        #[sysml::transition(on = SyncLost, effect = forget_lock(subject), to = Holdover)]
        #[sysml::transition(on = Restart, effect = forget_lock(subject), to = Unlocked)]
        Locked,
        /// The Syncs stay away: the clock runs on at the last frequency.
        #[sysml::transition(on = SyncMeasured, guard = event.offset_s.abs() <= subject.settings.lock_threshold_s && subject.consecutive_in_lock + 1 >= subject.settings.lock_count, effect = follow_sync(subject, event.offset_s, event.interval_s, event.rate_ratio), to = Locked)]
        #[sysml::transition(on = SyncMeasured, guard = event.offset_s.abs() <= subject.settings.lock_threshold_s && subject.consecutive_in_lock + 1 < subject.settings.lock_count, effect = follow_sync(subject, event.offset_s, event.interval_s, event.rate_ratio), to = Holdover)]
        #[sysml::transition(on = SyncMeasured, guard = event.offset_s.abs() > subject.settings.lock_threshold_s, effect = follow_sync(subject, event.offset_s, event.interval_s, event.rate_ratio), to = Locking)]
        #[sysml::transition(on = Restart, effect = forget_lock(subject), to = Unlocked)]
        Holdover,
    }

    /// Local oscillator plus gPTP servo. Each node redefines `localClock` to its PtpClock.
    ///
    /// A saved network keeps its older names for three of the values (`rename`).
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct PtpClock {
        /// |drift| bound; each clock draws its drift in +-bound from (seed, path).
        #[serde(rename = "drift_bound_ppm")]
        #[sysml::attr(dimensionless, default = 25.0)]
        pub nominal_drift_ppm: f64,
        /// Random-walk intensity of the drift.
        #[sysml::attr(dimensionless)]
        pub drift_wander_ppm_per_s: f64,
        /// |offset| bound at t = 0 (`initialOffset`).
        #[serde(rename = "initial_offset_bound_s")]
        #[sysml::attr(name = "initialOffset", default = ms(1.0))]
        pub initial_offset_s: Seconds,
        /// Exact drift; replaces the draw.
        #[serde(default)]
        #[sysml::attr(dimensionless)]
        pub drift_ppm: Option<f64>,
        /// Exact offset at t = 0; replaces the draw.
        #[serde(rename = "initial_offset_s", default)]
        #[sysml::attr(name = "startOffset")]
        pub start_offset_s: Option<Seconds>,
        #[sysml::attr(name = "timestampResolution", default = ns(8.0))]
        pub timestamp_resolution_s: Seconds,
        #[sysml::attr(default = TimestampPoint::Phy)]
        pub timestamp_point: TimestampPoint,
        #[sysml::attr]
        pub timestamp_jitter: Dist,
        #[sysml::part]
        pub servo: ClockServo,
        /// The gPTP domains this clock follows, by name. Empty: every domain that reaches its port.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[sysml::attr]
        pub domains: Vec<String>,
        /// What the run has made of this clock so far (written by [`crate::sim::LiveSim`]).
        #[serde(skip)]
        #[sysml::skip = "written by the run"]
        pub live: Live<ClockLive>,
    }

    /// How one gPTP domain runs: P2P (peer delay) mechanism, fixed grandmaster. Intervals are
    /// log2 seconds as in 802.1AS.
    ///
    /// Each domain has its own, so profiles can be mixed.
    ///
    /// The grandmaster and the port roles are fixed: the simulator sends no Announce messages and
    /// runs no best-clock selection (BMCA). That is the automotive profile, [`Self::automotive`].
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct GptpProfile {
        /// 0 to 127, different for every domain of a network.
        #[serde(default)]
        #[sysml::attr(dimensionless)]
        pub domain_number: u8,
        #[sysml::attr(dimensionless, default = -3)]
        pub log_sync_interval: i32,
        #[sysml::attr(dimensionless)]
        pub log_pdelay_req_interval: i32,
        /// Kept for the model; no Announce is simulated.
        #[serde(default, skip_serializing_if = "super::is_zero")]
        #[sysml::attr(dimensionless)]
        pub log_announce_interval: i32,
        /// Sync intervals without a Sync before a slave enters holdover.
        #[sysml::attr(dimensionless, default = 3)]
        pub sync_receipt_timeout: u32,
        #[sysml::attr(dimensionless, default = 3)]
        pub allowed_lost_responses: u32,
        #[sysml::attr(name = "neighborPropDelayThresh", default = ns(800.0))]
        pub neighbor_prop_delay_thresh_s: Seconds,
        /// Not simulated: a warning says so and the grandmaster stays fixed.
        #[sysml::attr]
        pub bmca_enabled: bool,
        #[sysml::attr(default = true)]
        pub two_step: bool,
        /// Ports are asCapable from start-up (automotive profile). When false, a port is asCapable
        /// only while Pdelay works: at most `allowed_lost_responses` lost in a row and a mean link
        /// delay within `neighbor_prop_delay_thresh_s` (802.1AS 11.2.13).
        #[serde(default = "super::default_true")]
        #[sysml::attr(default = true)]
        pub as_capable_static: bool,
        /// Pdelay exchanges the neighborRateRatio estimate spans.
        #[serde(rename = "nrr_window", default = "super::default_nrr_window")]
        #[sysml::attr(dimensionless, default = 8)]
        pub neighbor_rate_ratio_window: u32,
        /// Egress priority of gPTP frames inside a node; on the wire they are untagged (802.1AS)
        /// unless the port has a `gptp_vlan`.
        #[sysml::attr(dimensionless, max = 7, default = 7)]
        pub ptp_pcp: u8,
    }

    /// Select the master end of a physical link in a static gPTP domain.
    /// The opposite end is the slave. Both ends initiate Pdelay independently.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct GptpSyncLink {
        #[sysml::attr]
        pub link: String,
        #[sysml::attr]
        pub master: String,
        #[sysml::attr(dimensionless)]
        pub master_log_pdelay: Option<i32>,
        #[sysml::attr(dimensionless)]
        pub slave_log_pdelay: Option<i32>,
    }

    /// A jump of a grandmaster's time.
    #[sysml::data]
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    pub struct TimeStep {
        #[sysml::attr(name = "atTime")]
        pub at_s: Seconds,
        /// Positive: forwards.
        #[sysml::attr(name = "change")]
        pub by_s: Seconds,
    }

    /// One time domain. A system may hold several, each with its own profile and domainNumber;
    /// the lowest domainNumber is the main one. `grandmaster` names the GM clock.
    ///
    /// A saved network has the profile's values beside the domain's own, and the grandmaster as
    /// a node index.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct GptpDomain {
        #[sysml::usage_name(default = "gptp".into())]
        pub name: String,
        #[serde(flatten)]
        #[sysml::attr]
        pub profile: GptpProfile,
        /// The node whose clock is the grandmaster, or one of its further clocks
        /// (`ecu1.clockB`); `None`: the first grandmaster-capable node.
        #[serde(skip)]
        #[sysml::reference(ty = PtpClock, with = main_clock)]
        pub grandmaster: Option<String>,
        /// The links that carry Sync, each with its master end: the whole tree, fixed. Empty: the
        /// shortest paths from the grandmaster.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[sysml::attr]
        pub sync_links: Vec<GptpSyncLink>,
        /// What keeps the grandmaster's time.
        #[serde(default, skip_serializing_if = "TimeSource::is_oscillator")]
        #[sysml::attr(default = TimeSource::Oscillator)]
        pub time_source: TimeSource,
        /// Jumps of the grandmaster's time during the run (a GPS correction, a manual set). The
        /// domain is monotonic without them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[sysml::attr]
        pub time_steps: Vec<TimeStep>,
        /// PTP (TAI) seconds the grandmaster's clock reads at simulation time 0; every gPTP
        /// timestamp on the wire is this plus the node's local time.
        #[serde(default = "super::default_ptp_epoch_s")]
        #[sysml::attr(name = "ptpEpoch", ty = "Real", dimensionless, default = crate::spec::DEFAULT_PTP_EPOCH_S)]
        pub ptp_epoch_s: u64,
        /// TAI - UTC (s): hosts stamp application data with UTC (PTP time minus this).
        #[serde(rename = "utc_offset_s", default = "super::default_utc_offset_s")]
        #[sysml::attr(name = "currentUtcOffset", dimensionless, default = 37)]
        pub current_utc_offset_s: i32,
    }

    /// Ethernet wire lengths in bytes, including the FCS and excluding preamble and IFG.
    #[sysml::data]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct FrameSizeLimits {
        #[sysml::attr(unit = "B")]
        pub rx_untagged: u32,
        #[sysml::attr(unit = "B")]
        pub rx_tagged: u32,
        #[sysml::attr(unit = "B")]
        pub tx: u32,
    }

    /// A full-duplex Ethernet MAC/PHY port.
    #[sysml::port(values)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct EthPort {
        #[sysml::usage_name(default = "eth".into())]
        pub name: String,
        /// A link runs at the slower of its two ends.
        #[sysml::attr(name = "linkSpeed", default = gbps(1.0))]
        pub link_speed_bps: BitsPerSecond,
        #[sysml::attr(name = "phyTxLatency")]
        pub phy_tx_latency_s: Seconds,
        #[sysml::attr(name = "phyRxLatency")]
        pub phy_rx_latency_s: Seconds,
        /// Optional 802.1Q tag used by gPTP messages on this modeled port.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(dimensionless)]
        pub gptp_vlan: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr]
        pub frame_size_limits: Option<FrameSizeLimits>,
        /// `None`: derived from the model's structure, unique by construction.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "macAddress", with = mac)]
        pub mac: Option<[u8; 6]>,
        /// "192.168.1.10" or "fd00::10".
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "ipAddress")]
        pub ip: Option<IpAddr>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "prefixLength", dimensionless, max = 128)]
        pub prefix_len: Option<u8>,
        /// VLANs the port carries; empty: `native_vlan` only.
        #[serde(default = "super::default_vlans")]
        #[sysml::attr(dimensionless)]
        pub vlans: Vec<u16>,
        #[serde(
            default = "super::default_vlan",
            skip_serializing_if = "super::is_default_vlan"
        )]
        #[sysml::attr(dimensionless, default = default_vlan())]
        pub native_vlan: u16,
        /// The port's own PCP -> queue map, used when the node's egress gives none; `None`: identity.
        #[serde(default)]
        #[sysml::attr(dimensionless)]
        pub pcp_to_queue: Option<[u8; 8]>,
        /// Configuration checks this port may fail on purpose.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[sysml::attr(with = allowed)]
        pub allow: Vec<Allow>,
        /// What the run has done on this port so far (written by [`crate::sim::LiveSim`]).
        #[serde(skip)]
        #[sysml::skip = "written by the run"]
        pub live: Live<PortLive>,
    }

    /// Full-duplex cable. `delayAsymmetry` is the uncompensable part for gPTP.
    ///
    /// Between `a` and `b` (node name, port name).
    #[sysml::interface(values, a = EthPort, b = EthPort, name = "EthLink")]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Link {
        #[sysml::usage_name]
        pub name: String,
        #[sysml::skip = "an end of the interface: `connect a.p to b.q`"]
        pub a: (String, String),
        #[sysml::skip = "an end of the interface: `connect a.p to b.q`"]
        pub b: (String, String),
        #[sysml::attr(name = "propagationDelay", default = ns(25.0))]
        pub propagation_delay_s: Seconds,
        /// A->b is propagationDelay + delayAsymmetry/2.
        #[sysml::attr(name = "delayAsymmetry")]
        pub delay_asymmetry_s: Seconds,
        #[sysml::attr(dimensionless)]
        pub bit_error_rate: f64,
        /// When the cable is plugged in; 0: before the run starts. The times of the cable are
        /// simulation times.
        #[sysml::attr(name = "connectedAt")]
        pub connected_at_s: Seconds,
        /// When the cable breaks or is pulled out; `None`: never.
        #[sysml::attr(name = "disconnectedAt")]
        pub disconnected_at_s: Option<Seconds>,
        /// When it is in again after `disconnectedAt`; `None`: never.
        #[sysml::attr(name = "reconnectedAt")]
        pub reconnected_at_s: Option<Seconds>,
        /// How long the two ends take to find each other's signal, once both have power and the
        /// cable is in ([`LinkState`]). Until then a frame sent into the link is lost.
        #[sysml::attr(name = "linkUpTime")]
        pub link_up_time_s: Seconds,
        /// Checks this link may fail on purpose ("l2_loop: <reason>").
        #[sysml::attr(with = allowed)]
        pub allow: Vec<Allow>,
    }

    /// One egress port with up to 8 traffic-class queues.
    ///
    /// One setting for all of a node's ports. A saved network has the queue map and the
    /// capacities at each port instead.
    #[sysml::part(values, name = "EgressPort")]
    #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
    pub struct Egress {
        #[sysml::attr]
        pub shaper: ShaperKind,
        /// `None`: identity (PCP p -> queue p; queue 7 served first).
        #[serde(skip)]
        #[sysml::attr(dimensionless)]
        pub pcp_to_queue: Option<[u8; 8]>,
        /// 802.1Qbu / 802.3br.
        #[serde(rename = "preemption")]
        #[sysml::attr]
        pub preemption_enabled: bool,
        /// Per-queue capacity, the same for every queue; `None`: bounded only by the shared buffer.
        #[serde(skip)]
        #[sysml::attr(name = "queues.capacity")]
        pub queue_capacity_b: Option<Bytes>,
        /// Optional buffer cell/block granularity in bytes (e.g. 256 B). `None`: byte-exact.
        #[serde(skip)]
        #[sysml::attr(name = "cellSize", unit = "B")]
        pub cell_size_b: Option<u32>,
        /// Optional per-queue frame/descriptor cap. `None`: unlimited descriptors.
        #[serde(skip)]
        #[sysml::attr(dimensionless)]
        pub max_frames: Option<u32>,
    }

    /// The supply voltage is there.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct PowerOn {}

    /// The supply voltage is gone.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct PowerOff {}

    /// A node's power supply: when it is switched on, and how long the node then takes to run.
    ///
    /// The defaults are a node that runs from the start. Until it runs it sends nothing, takes
    /// nothing in and knows nothing about gPTP; its links are down while it has no power. The
    /// times of the supply are simulation times.
    #[sysml::part(values)]
    #[sysml::exhibit(name = "powerState", state = PowerState)]
    #[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
    #[serde(default)]
    pub struct PowerSupply {
        /// 0: before the run starts.
        #[sysml::attr(name = "onAt")]
        pub on_at_s: Seconds,
        /// From power-on until the node's software runs. A switch with a management controller
        /// counts the controller's own `bootTime` after this.
        #[sysml::attr(name = "bootTime")]
        pub boot_time_s: Seconds,
        /// When the power fails or is switched off; `None`: never.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "offAt")]
        pub off_at_s: Option<Seconds>,
        /// When it is back after `offAt`; `None`: never.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "onAgainAt")]
        pub on_again_at_s: Option<Seconds>,
    }

    /// Whether a node works.
    #[sysml::state(subject = PowerSupply)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PowerState {
        #[sysml::transition(on = PowerOn, to = Starting)]
        Off,
        /// It has power, and its software is not up yet.
        #[sysml::transition(on = PowerOff, to = Off)]
        #[sysml::transition(after = subject.boot_time_s, to = Running)]
        Starting,
        #[sysml::transition(on = PowerOff, to = Off)]
        Running,
    }

    /// The cable is in, and both ends have power.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SignalFound {}

    /// The cable is out, or an end has no power.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SignalLost {}

    /// A link that comes up or goes down during the run.
    ///
    /// The simulator runs this one, one for every [`Link`] that is not up all the time.
    #[sysml::part(values)]
    #[sysml::exhibit(name = "linkState", state = LinkState)]
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub struct LinkStartup {
        /// The link's `linkUpTime`.
        #[sysml::attr(name = "linkUpTime")]
        pub link_up_time_s: Seconds,
    }

    /// Whether frames get through a link.
    #[sysml::state(subject = LinkStartup)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LinkState {
        #[sysml::transition(on = SignalFound, to = Training)]
        Down,
        /// The two ends agree on their signals.
        #[sysml::transition(on = SignalLost, to = Down)]
        #[sysml::transition(after = subject.link_up_time_s, to = Up)]
        Training,
        #[sysml::transition(on = SignalLost, to = Down)]
        Up,
    }

    /// The controller begins to write a new image to its flash.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct UpdateStarted {}

    /// All that an event asked for is done.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct WorkDone {}

    /// The controller's CPU starts from reset.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Restart {}

    /// Write the TCAM rules that the event turns on (or off), one table entry each.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct WriteRules {
        #[sysml::attr]
        pub enable: bool,
    }

    /// Write one other entry of a switch table.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct WriteTable {}

    /// Erase and program one flash sector.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct WriteFlashSector {}

    /// The settings in flash are now those in use.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SettingsSaved {}

    /// Write the TCAM rules as the saved settings have them, and the multicast entries that a
    /// reset of the switch core has cleared.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct RestoreRules {}

    /// The switch core forwards frames again.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct StartForwarding {}

    /// Fill flash sectors, one after the other, until `size` bytes are written.
    #[sysml::action]
    pub fn write_flash(size: f64, sector: f64, work: &mut impl Receives<WriteFlashSector>) {
        let mut left = size;
        while left > 0.0 {
            work.send(WriteFlashSector {});
            left -= sector;
        }
    }

    /// The work of a settings update: switch tables first, then flash.
    #[sysml::action]
    pub fn update_settings(
        event: &ManagementEvent,
        controller: &SwitchManagement,
        work: &mut (impl Receives<WriteRules>
                  + Receives<WriteTable>
                  + Receives<WriteFlashSector>
                  + Receives<SettingsSaved>),
    ) {
        work.send(WriteRules { enable: false });
        work.send(WriteRules { enable: true });
        for _ in 1..=event.table_writes {
            work.send(WriteTable {});
        }
        if event.save {
            write_flash(
                controller.settings_b.value(),
                controller.flash_sector_b.value(),
                work,
            );
            work.send(SettingsSaved {});
        }
    }

    /// The work an event asks of the controller, in order. Other tasks get in between.
    #[sysml::action]
    pub fn handle_event(
        event: &ManagementEvent,
        controller: &SwitchManagement,
        work: &mut (impl Receives<WriteRules>
                  + Receives<WriteTable>
                  + Receives<WriteFlashSector>
                  + Receives<SettingsSaved>
                  + Receives<Restart>),
    ) {
        if event.kind == ManagementEventKind::SettingsUpdate {
            update_settings(event, controller, work);
        } else {
            if event.kind == ManagementEventKind::FirmwareUpdate {
                write_flash(
                    event.image_b.value(),
                    controller.flash_sector_b.value(),
                    work,
                );
            }
            work.send(Restart {});
        }
    }

    /// The first work after a boot.
    #[sysml::action]
    pub fn restore_settings(work: &mut (impl Receives<RestoreRules> + Receives<StartForwarding>)) {
        work.send(RestoreRules {});
        work.send(StartForwarding {});
    }

    /// What a switch's controller is doing. gPTP waits while it boots.
    #[sysml::state(subject = SwitchManagement)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ControllerState {
        #[sysml::transition(on = UpdateStarted, to = Updating)]
        #[sysml::transition(on = Restart, to = Booting)]
        Running,
        #[sysml::transition(on = WorkDone, to = Running)]
        #[sysml::transition(on = Restart, to = Booting)]
        Updating,
        #[sysml::transition(after = subject.boot_time_s, to = Running)]
        Booting,
    }

    /// Something a switch's controller does during the run (one after the other, in time order).
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct ManagementEvent {
        #[sysml::usage_name]
        pub name: String,
        #[sysml::attr(default = ManagementEventKind::SettingsUpdate)]
        pub kind: ManagementEventKind,
        /// Simulation time.
        #[sysml::attr(name = "atTime")]
        pub at_s: Seconds,
        /// `SettingsUpdate`: the bridge's TCAM rules (by name) to turn off, then those to turn on.
        /// Each takes effect when the CPU has written it.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        #[sysml::reference(ty = TcamRule)]
        pub disable_rules: Vec<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        #[sysml::reference(ty = TcamRule)]
        pub enable_rules: Vec<String>,
        /// `SettingsUpdate`: further table entries to write (VLANs, addresses). They cost time only.
        #[sysml::attr(dimensionless)]
        pub table_writes: u32,
        /// `SettingsUpdate`: also write the settings to flash. Without it a reboot brings the old
        /// rules back.
        #[sysml::attr(default = true)]
        pub save: bool,
        /// `FirmwareUpdate`: size of the image.
        #[sysml::attr(name = "imageSize", default = kib(256.0))]
        pub image_b: Bytes,
    }

    /// How a switch's controller directs multicast (IGMP or MLD snooping). Listeners tell the
    /// switch which groups they want; its CPU keeps that list in its RAM and writes the switch's
    /// multicast table, by which the hardware copies the frames. Before that a group is unknown:
    /// `unknownMulticast` says what happens to it. A reboot forgets the list; the switch then asks
    /// the listeners again. The default times and sizes are plausible, not from a data sheet.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct MulticastControl {
        /// CPU time to take in, or to build and send, one message about a group.
        #[sysml::attr(default = fixed(us(30.0)))]
        pub message_work: Dist,
        /// RAM for the list of listeners and for the packets that wait to be forwarded in software.
        #[sysml::attr(name = "memory", default = kib(64.0))]
        pub memory_b: Bytes,
        /// RAM that one listener of one group takes. A listener that finds no room is refused.
        #[sysml::attr(name = "membershipSize", default = Bytes(64.0))]
        pub membership_b: Bytes,
        /// The switch asks again who listens. Who misses two rounds is taken off the list.
        #[sysml::attr(name = "queryInterval", default = Seconds(125.0))]
        pub query_interval_s: Seconds,
        /// Listeners answer within this time, each at a random point of it.
        #[sysml::attr(name = "maxResponseTime", default = Seconds(10.0))]
        pub max_response_s: Seconds,
        /// Packets of a group that the switch's table does not have go to the CPU, which forwards
        /// them to the listeners on its list.
        #[sysml::attr]
        pub software_forwarding: bool,
        /// CPU time to forward one packet in software.
        #[sysml::attr(default = fixed(us(50.0)))]
        pub forward_work: Dist,
    }

    /// A switch's management controller: one CPU on an internal port of the switch core. It
    /// runs the gPTP of every port and every domain, writes the switch tables, keeps the
    /// settings in flash and updates itself. Timestamps are still taken at the ports; the
    /// messages wait for this CPU, so the ports and clocks can disturb each other. The default
    /// times are plausible, not from a data sheet: set your controller's. Its events are parts:
    /// `part update : ManagementEvent { ... }`.
    #[sysml::part(values)]
    #[sysml::exhibit(name = "operation", state = ControllerState)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct SwitchManagement {
        /// The internal port of the switch core it is on. Not one of the bridge's `ports`.
        #[sysml::attr(name = "internalPort", default = "port0".into())]
        pub port: String,
        #[sysml::attr(name = "linkSpeed", default = mbps(100.0))]
        pub link_speed_bps: BitsPerSecond,
        /// Switch core and PHY latency between a front port and the CPU, each way.
        #[sysml::attr(name = "linkLatency", default = us(5.0))]
        pub link_latency_s: Seconds,
        /// Bytes added to a frame on the internal port to name its front port.
        #[sysml::attr(name = "portTag", unit = "B", default = 4)]
        pub port_tag_b: u32,
        /// Tasks that may wait for the CPU. One more is dropped, with its gPTP message.
        #[sysml::attr(dimensionless, default = 32)]
        pub queue_limit: u32,
        /// Take waiting gPTP work before the rest. A task that runs is never interrupted.
        #[sysml::attr]
        pub ptp_first: bool,
        /// CPU time to take in one gPTP message.
        #[sysml::attr(default = fixed(us(20.0)))]
        pub ptp_receive: Dist,
        /// CPU time to build and send one gPTP message.
        #[sysml::attr(default = fixed(us(20.0)))]
        pub ptp_transmit: Dist,
        /// Time to read one hardware timestamp from the switch core (its register bus).
        #[sysml::attr(default = fixed(us(50.0)))]
        pub timestamp_read: Dist,
        /// CPU time of one clock servo update (one per Follow_Up from the grandmaster's side).
        #[sysml::attr(default = fixed(us(20.0)))]
        pub servo_update: Dist,
        /// Time to write one entry of a switch table (TCAM, VLAN, address).
        #[sysml::attr(default = fixed(us(100.0)))]
        pub table_write: Dist,
        /// Other periodic work of the same CPU; `None`: none.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "backgroundPeriod")]
        pub background_period_s: Option<Seconds>,
        #[sysml::attr]
        pub background_work: Dist,
        #[sysml::attr(name = "flashSector", default = kib(4.0))]
        pub flash_sector_b: Bytes,
        /// Time to erase and program one flash sector.
        #[sysml::attr(default = fixed(ms(45.0)))]
        pub flash_sector_write: Dist,
        /// The CPU stands still while a sector is written (code runs from the same flash).
        #[sysml::attr(default = true)]
        pub flash_blocks_cpu: bool,
        /// Size of the saved settings.
        #[sysml::attr(name = "settingsSize", default = kib(4.0))]
        pub settings_b: Bytes,
        /// From reset until the CPU runs again (boot loader, start-up, reading the settings).
        #[sysml::attr(name = "bootTime", default = ms(200.0))]
        pub boot_time_s: Seconds,
        /// A reboot also resets the switch core: no frame is forwarded and the tables are empty until
        /// the CPU has written them again. Otherwise the core goes on with what it has.
        #[sysml::attr]
        pub boot_resets_switch: bool,
        /// The run starts with the CPU booting; otherwise it is already running at t = 0.
        #[sysml::attr]
        pub cold_start: bool,
        /// The bridge's TCAM rules (by name) that the saved settings do not have: off until an event
        /// enables them.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        #[sysml::reference(ty = TcamRule)]
        pub inactive_rules: Vec<String>,
        /// The CPU directs multicast; absent: the multicast table is there from the start.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[sysml::part]
        pub multicast: Option<MulticastControl>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        #[sysml::part]
        pub events: Vec<ManagementEvent>,
        #[serde(skip)]
        #[sysml::skip = "written by the run"]
        pub live: Live<ManagementLive>,
    }

    /// Edits to a single 802.1Q header.
    #[sysml::data]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[serde(deny_unknown_fields)]
    pub enum VlanEdit {
        /// Use the port's VLAN tagging policy when one is configured.
        #[default]
        Preserve,
        /// Preserve the wire tag even when the port has a default policy.
        KeepWire,
        /// Suppress this egress copy.
        Drop,
        /// Wrap the original wire frame with an 802.1ad service tag.
        PushService {
            #[sysml::attr(dimensionless)]
            vid: Option<u16>,
        },
        /// Ensure the admitted VLAN is tagged on egress.
        Tag,
        Replace(#[sysml::attr(name = "vid", dimensionless)] u16),
        Insert {
            #[sysml::attr(dimensionless)]
            vid: u16,
            #[sysml::attr(dimensionless, max = 7)]
            pcp: u8,
        },
        Remove,
    }

    /// Wire and queue settings of one TCAM output copy.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct TcamEgress {
        #[sysml::attr(name = "toPort")]
        pub port: String,
        #[sysml::attr(dimensionless)]
        pub queue: Option<u8>,
        #[sysml::attr]
        pub tag: VlanEdit,
    }

    /// What a matching TCAM rule does.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[serde(deny_unknown_fields)]
    pub enum TcamAction {
        /// Discard the frame (an ACL deny).
        Drop,
        /// Rewrite the frame's VLAN PCP (and its egress queue) to this value.
        SetPcp(#[sysml::attr(name = "pcp", dimensionless, max = 7)] u8),
        /// Override the queue without changing the wire PCP or choosing an egress.
        SetQueue(#[sysml::attr(name = "queue", dimensionless, max = 7)] u8),
        /// Select a single egress for a unicast frame, with optional queue override
        /// and replacement of an existing 802.1Q VID.
        Forward {
            #[sysml::attr(name = "toPort")]
            port: String,
            #[sysml::attr(dimensionless)]
            queue: Option<u8>,
            #[sysml::attr(dimensionless)]
            vlan: Option<u16>,
        },
        /// Combine explicit output ports with the VLAN bridge's L2 decision.
        ForwardVector {
            #[sysml::attr]
            mode: PortVectorMode,
            /// Permit a matched explicit vector to transmit through its ingress.
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            #[sysml::attr]
            allow_ingress: bool,
            #[sysml::attr]
            outputs: Vec<TcamEgress>,
            /// Queue override for every output without a per-port override.
            #[sysml::attr(dimensionless)]
            queue: Option<u8>,
            /// An observational copy. It cannot satisfy a stream listener.
            #[sysml::attr]
            mirror: Option<TcamEgress>,
        },
        /// Only count it.
        #[default]
        Count,
    }

    /// A change to one field of a frame. A frame without the field stays as it is. The IPv4, UDP and
    /// TCP checksums are made right again.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    #[serde(deny_unknown_fields)]
    pub enum PacketEdit {
        /// Another VLAN in the tag; a frame without a tag gets one.
        Vlan(#[sysml::attr(name = "vid", dimensionless)] u16),
        /// The priority in the tag, and so the queue.
        Pcp(#[sysml::attr(name = "pcp", dimensionless, max = 7)] u8),
        /// Take the VLAN tag off.
        #[default]
        Untag,
        DstMac(#[sysml::attr(name = "mac", with = mac_text)] [u8; 6]),
        SrcMac(#[sysml::attr(name = "mac", with = mac_text)] [u8; 6]),
        Dscp(#[sysml::attr(name = "dscp", dimensionless, max = 63)] u8),
        DstIp(#[sysml::attr(name = "ip", with = ip_text)] Ip),
        SrcIp(#[sysml::attr(name = "ip", with = ip_text)] Ip),
        /// The UDP or TCP port.
        DstPort(#[sysml::attr(name = "l4Port", dimensionless)] u16),
        SrcPort(#[sysml::attr(name = "l4Port", dimensionless)] u16),
        /// The bits of `mask` at `offset` become those of `value`.
        Bytes {
            #[sysml::attr(dimensionless)]
            offset: u16,
            #[sysml::attr(with = bytes)]
            value: Vec<u8>,
            #[sysml::attr(with = bytes)]
            mask: Vec<u8>,
        },
    }

    /// A ternary match on a frame's bytes: `(frame[offset + i] & mask[i]) == (value[i] & mask[i])`.
    /// The rules of a stage are checked in order; the first match acts.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct TcamRule {
        #[sysml::usage_name]
        pub name: String,
        #[serde(default, skip_serializing_if = "TcamStage::is_ingress")]
        #[sysml::attr(default = TcamStage::Ingress)]
        pub stage: TcamStage,
        /// Of an egress rule: the ports it is for. Empty matches any.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[sysml::attr]
        pub egress_ports: Vec<String>,
        /// Empty matches any ingress port. An egress rule with ports leaves the switch's own
        /// messages alone.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[sysml::attr]
        pub ingress_ports: Vec<String>,
        /// Match the normalized control key of a framed monitor copy.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[sysml::attr]
        pub match_envelope: bool,
        /// Reserve four zero bytes at the tag position of an untagged frame.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[sysml::attr]
        pub normalize_untagged: bool,
        /// Optional switch counter shared with other rules on the same bridge.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(dimensionless)]
        pub counter: Option<u16>,
        /// Select an internal VID and rewrite the outer tag before VLAN admission.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(dimensionless)]
        pub ingress_vlan: Option<u16>,
        #[sysml::attr(dimensionless)]
        pub offset: u16,
        #[sysml::attr(with = bytes)]
        pub value: Vec<u8>,
        #[sysml::attr(with = bytes)]
        pub mask: Vec<u8>,
        #[sysml::attr(name = "act")]
        pub action: TcamAction,
        /// Changes to the frame, in order, before the action. At ingress they come before the VLAN
        /// and address tables, which see the changed frame.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[sysml::attr]
        pub edits: Vec<PacketEdit>,
    }

    /// A permanent unicast destination in the forwarding database.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct StaticMacEntry {
        #[sysml::attr(dimensionless)]
        pub fid: u16,
        #[sysml::attr(with = mac_text)]
        pub mac: [u8; 6],
        #[sysml::attr(name = "toPort")]
        pub port: String,
    }

    /// A configured multicast group within a forwarding database.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct StaticGroupEntry {
        #[sysml::attr(dimensionless)]
        pub fid: u16,
        #[sysml::attr(with = mac_text)]
        pub mac: [u8; 6],
        #[sysml::attr]
        pub ports: Vec<String>,
    }

    /// Bounded dynamic unicast learning. Static entries have separate storage.
    #[sysml::data]
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct MacLearning {
        #[sysml::attr(dimensionless)]
        pub capacity: u32,
        #[sysml::attr(dimensionless)]
        pub age_ns: u64,
        #[sysml::attr]
        pub prevent_moves: bool,
    }

    /// Switch. timeAware bridges correct gPTP for residence time; transparent ones do not. A
    /// switch whose gPTP is run by a controller on an internal port adds `part management :
    /// SwitchManagement { ... }`; without one gPTP costs no time.
    ///
    /// A saved network has the ports, the clock, the power and the grandmaster ability at the node
    /// instead, and older names for two of the values (`rename`).
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct Bridge {
        #[sysml::attr(default = BridgeKind::TimeAware)]
        pub kind: BridgeKind,
        #[serde(rename = "cut_through")]
        #[sysml::attr(default = ForwardingMode::StoreAndForward)]
        pub forwarding: ForwardingMode,
        #[sysml::attr(default = Dist { mean: us(2.0), ..Dist::default() })]
        pub fabric_latency: Dist,
        #[sysml::attr(name = "sharedBuffer")]
        pub shared_buffer_b: Option<Bytes>,
        /// Multicast forwarding table size (entries); `None`: unlimited.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(dimensionless)]
        pub multicast_entries: Option<u32>,
        /// What to do with a multicast frame no table entry matches.
        #[serde(rename = "flood_unknown_multicast", default)]
        #[sysml::attr(default = UnknownMulticast::Flood)]
        pub unknown_multicast: UnknownMulticast,
        #[serde(default)]
        #[sysml::attr(default = LoopProtection::None)]
        pub loop_protection: LoopProtection,
        /// Configuration checks this bridge may fail on purpose.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[sysml::attr(with = allowed)]
        pub allow: Vec<Allow>,
        #[serde(skip)]
        #[sysml::part]
        pub clock: PtpClock,
        #[serde(skip)]
        #[sysml::attr(name = "isGrandmasterCapable")]
        pub grandmaster_capable: bool,
        #[serde(skip)]
        #[sysml::part]
        pub power: PowerSupply,
        #[serde(skip)]
        #[sysml::port]
        pub ports: Vec<EthPort>,
        #[serde(flatten)]
        #[sysml::part]
        pub egress: Egress,
        /// How deep the classifier looks into a frame (bytes): packets keep at least this many bytes
        /// eagerly, and a TCAM rule beyond it never matches.
        #[serde(default = "super::default_parser_depth")]
        #[sysml::attr(name = "parserDepth", unit = "B", default = default_parser_depth())]
        pub parser_depth_b: u32,
        /// Classifier rules on the frame's bytes, for frames that come in and for frames that go
        /// out; of each kind the first match acts.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[sysml::part]
        pub tcam: Vec<TcamRule>,
        /// Require a TCAM egress decision for data crossing this bridge.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[sysml::attr]
        pub tcam_only: bool,
        /// VLAN admission and MAC forwarding on TCAM rules without an egress.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::part(with = l2_view)]
        pub l2: Option<L2Forwarding>,
        /// The controller on an internal port that runs the switch's gPTP and writes its tables.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::part]
        pub management: Option<SwitchManagement>,
    }

    /// A saved network has the shaper at the node instead.
    #[sysml::part(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct Nic {
        #[sysml::attr(dimensionless, default = 8)]
        pub tx_queues: u32,
        #[sysml::attr(name = "interruptCoalescing")]
        pub interrupt_coalescing_s: Seconds,
        #[sysml::attr(default = true)]
        pub hw_timestamping: bool,
        /// Egress token-bucket rate for data; `None`: line rate.
        #[serde(skip)]
        #[sysml::attr(name = "shapingRate")]
        pub shaping_rate_bps: Option<BitsPerSecond>,
        #[serde(skip)]
        #[sysml::attr(name = "shapingBurst", default = Bytes(1542.0))]
        pub shaping_burst_b: Bytes,
    }

    /// Software path between application and NIC (IP stack, driver, scheduler).
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct HostStack {
        #[sysml::attr]
        pub tx_processing: Dist,
        #[sysml::attr]
        pub rx_processing: Dist,
        /// IP fragment reassembly (Linux ipfrag_time).
        #[sysml::attr(name = "reassemblyTimeout", default = Seconds(30.0))]
        pub reassembly_timeout_s: Seconds,
        /// Linux ipfrag_high_thresh.
        #[sysml::attr(name = "reassemblyBuffer", default = mib(4.0))]
        pub reassembly_buffer_b: Bytes,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "rxSinkRate")]
        pub rx_sink_rate_bps: Option<BitsPerSecond>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "rxSinkBuffer")]
        pub rx_sink_buffer_b: Option<Bytes>,
    }

    /// What one run of a pipeline asks of the station's processor, next to the CPU time of its
    /// `processingDelay`. It has the pipeline's name.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
    #[serde(default)]
    pub struct Workload {
        #[sysml::usage_name]
        pub name: String,
        /// RAM one run needs from its start until its result is ready, beside its input.
        #[sysml::attr(name = "memory")]
        pub memory_b: Bytes,
        /// A run of higher priority goes before, and interrupts, one of lower priority.
        #[sysml::attr(dimensionless)]
        pub priority: u8,
        /// The run's input is worked on at this rate, so larger frames take more CPU time;
        /// `None`: the size makes no difference.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "inputRate")]
        pub input_rate_bps: Option<BitsPerSecond>,
    }

    /// The CPU and the RAM of a station (its `cores`; one if it says nothing). Received frames,
    /// the runs of its pipelines and the frames it sends share them: each waits for a core, and
    /// what finds no room in the RAM is lost. Receiving and sending go before the pipelines.
    /// Without this part they cost nothing and never wait. The default times are assumptions.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct Processor {
        /// RAM for received frames, the pipelines' work and the frames to send.
        #[sysml::attr(name = "memory", default = mib(64.0))]
        pub memory_b: Bytes,
        /// CPU time to take in one Ethernet frame (interrupt, driver, IP stack).
        #[sysml::attr(default = fixed(us(5.0)))]
        pub receive_work: Dist,
        /// CPU time to build one Ethernet frame and hand it to the NIC.
        #[sysml::attr(default = fixed(us(5.0)))]
        pub send_work: Dist,
        /// The CPU copies every byte it receives or sends at this rate; `None`: DMA does it.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "copyRate")]
        pub copy_rate_bps: Option<BitsPerSecond>,
        /// What the pipelines on this station need. One without an entry needs only CPU time.
        #[sysml::part]
        pub workloads: Vec<Workload>,
    }

    /// Any network node with its own clock (sensor, ECU, actuator). Further ports (`port eth1 :
    /// EthPort`) may have their own clocks: `part clock1 : PtpClock { :>> ethPort = "eth1"; }`.
    /// Ports without one use `clock`. A station does not forward between its ports.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
    pub struct EndStation {
        #[sysml::part]
        pub clock: PtpClock,
        #[sysml::attr(name = "isGrandmasterCapable")]
        pub grandmaster_capable: bool,
        /// Relay gPTP `Sync`/`Follow_Up` as a boundary clock without L2 data switching.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[sysml::attr]
        pub gptp_relay: bool,
        #[serde(default, skip_serializing_if = "PowerSupply::is_always_on")]
        #[sysml::part]
        pub power: PowerSupply,
        /// The shaper applies to each port.
        #[sysml::part]
        pub nic: Nic,
        #[sysml::part]
        pub stack: HostStack,
        /// Its CPU and RAM; `None`: not simulated.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::part]
        pub processor: Option<Processor>,
        #[sysml::port]
        pub eth: EthPort,
        #[sysml::part]
        pub egress: Egress,
        /// Further Ethernet ports. The station does not forward between its ports.
        #[sysml::port]
        pub other_ports: Vec<EthPort>,
        /// Further clocks, each tied to a port.
        #[sysml::part]
        pub other_clocks: Vec<PortClock>,
        /// The gPTP domain whose time the station's applications use, by name; `None`: the first
        /// domain that reaches it.
        #[sysml::attr]
        pub time_domain: Option<String>,
    }

    /// Frame release relative to the node's localClock (so sync quality moves the bursts).
    #[sysml::data(name = "ReleaseSpec")]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Release {
        /// No library default: a stream without a period is not simulated (with a warning).
        #[sysml::attr(name = "period")]
        pub period_s: Option<Seconds>,
        /// Offset within period; equal phases = coherent bursts.
        #[sysml::attr(name = "phase")]
        pub phase_s: Seconds,
        /// E.g. 0.9 = data spread over 90 % of the slot.
        #[sysml::attr(dimensionless, default = 0.9)]
        pub active_fraction: f64,
        #[sysml::attr(default = TxPattern::PerLineBurst)]
        pub pattern: TxPattern,
        #[sysml::attr(dimensionless, default = 1)]
        pub lines_per_frame: u32,
    }

    /// Datagrams larger than mtu - ip/udp headers are IP-fragmented.
    #[sysml::data(name = "PacketizationSpec")]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Packetization {
        #[sysml::attr(default = IpVersion::Ipv4)]
        pub ip_version: IpVersion,
        #[sysml::attr(name = "mtu", default = Bytes(1500.0))]
        pub mtu_b: Bytes,
        #[sysml::attr(name = "udpPayloadPerDatagram", default = Bytes(1472.0))]
        pub udp_payload_b: Bytes,
        #[sysml::attr(default = true)]
        pub vlan_tagged: bool,
        #[sysml::attr(dimensionless)]
        pub vid: Option<u16>,
        #[sysml::attr(dimensionless, max = 7)]
        pub pcp: u8,
        #[sysml::attr(dimensionless, max = 63)]
        pub dscp: u8,
    }

    /// A periodic application stream from one talker to one or more listeners.
    ///
    /// A `#stream` flow from `talker.eth` to `listener.eth`.
    #[sysml::flow(abstract)]
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Stream {
        #[sysml::usage_name]
        pub name: String,
        /// The talker, and its port when it has several: `ecu1` or `ecu1.eth1`. The same for the
        /// listener. Without a port the shortest path decides.
        #[sysml::skip = "an end of the flow: `from talker.eth`"]
        pub talker: String,
        #[sysml::skip = "an end of the flow: `to listener.eth`"]
        pub listener: String,
        #[sysml::attr]
        pub criticality: Criticality,
        /// Per datagram: its release -> its last byte delivered.
        #[sysml::attr(name = "deadline")]
        pub deadline_s: Option<Seconds>,
        /// `None`: the talker's release (a sensor's), else the library default. A value given here
        /// replaces the talker's whole release.
        #[sysml::attr]
        pub release: Option<Release>,
        /// `None`: the talker's packetization (a sensor's), else the library default.
        #[sysml::attr]
        pub packetization: Option<Packetization>,
        /// `None`: the talker's average data rate / frame rate / 8.
        #[sysml::attr]
        pub bytes_per_frame: Option<Bytes>,
        /// With `maxBytesPerFrame`, in place of `bytesPerFrame`: the size of every frame is drawn
        /// anew, evenly from the smallest to the largest.
        #[sysml::attr]
        pub min_bytes_per_frame: Option<Bytes>,
        #[sysml::attr]
        pub max_bytes_per_frame: Option<Bytes>,
        /// Multicast group: a talker's streams with the same group are sent once.
        #[sysml::attr]
        pub group: Option<String>,
        #[sysml::attr(with = mac)]
        pub group_mac: Option<[u8; 6]>,
        /// Explicit IPv4 multicast address and UDP destination port.
        #[sysml::attr(name = "udpMulticast", with = udp_group)]
        pub udp_multicast_v4: Option<([u8; 4], u16)>,
        /// Sent to ff:ff:ff:ff:ff:ff and flooded by every bridge.
        #[sysml::attr]
        pub broadcast: bool,
        /// The listener joins the group at this time, not at the start. A switch in the network
        /// must have `MulticastControl`.
        #[sysml::attr(name = "joinAt")]
        pub join_at_s: Option<Seconds>,
        /// The listener leaves the group at this time.
        #[sysml::attr(name = "leaveAt")]
        pub leave_at_s: Option<Seconds>,
        /// Links allocated to the stream (`allocate s to l;`), in order; empty: shortest path.
        #[sysml::skip = "written as `allocate stream to link;`"]
        pub allocated: Vec<String>,
        /// What the run has delivered of this stream so far (written by [`crate::sim::LiveSim`]).
        #[sysml::skip = "written by the run"]
        pub live: Live<StreamLive>,
    }

    /// Scanning sensor: avgDataRate at frameRate, spread over release.activeFraction.
    #[sysml::part(values, name = "NetworkedSensor")]
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Sensor {
        #[sysml::base]
        pub station: EndStation,
        #[sysml::attr(name = "frameRate")]
        pub frame_rate_hz: Option<Hertz>,
        #[sysml::attr(name = "avgDataRate")]
        pub avg_data_rate_bps: Option<BitsPerSecond>,
        #[sysml::attr]
        pub release: Release,
        #[sysml::attr]
        pub packetization: Packetization,
    }

    /// Consumes sensor streams and drives actuators. May also host the grandmaster.
    #[sysml::part(values, name = "ControlEcu")]
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Ecu {
        #[sysml::base]
        pub station: EndStation,
        /// Cores of its `processor`.
        #[sysml::attr(dimensionless)]
        pub cores: Option<u32>,
    }

    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
    pub struct Mcu {
        #[sysml::base]
        pub station: EndStation,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        /// Cores of its `processor`.
        #[sysml::attr(dimensionless)]
        pub cores: Option<u32>,
    }

    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Actuator {
        #[sysml::base]
        pub station: EndStation,
        /// Safe-state if no fresh command.
        #[sysml::attr(name = "commandTimeout")]
        pub command_timeout_s: Option<Seconds>,
        #[sysml::attr(name = "responseTime")]
        pub response_time_s: Option<Seconds>,
    }

    /// Sensor -> network -> controller -> network -> actuator -> plant -> sensor.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct ControlLoop {
        #[sysml::usage_name]
        pub name: String,
        #[sysml::reference(ty = Ecu)]
        pub controller: String,
        #[sysml::reference(ty = Sensor)]
        pub inputs: Vec<String>,
        #[sysml::reference(ty = Actuator)]
        pub outputs: Vec<String>,
        #[sysml::attr(name = "samplePeriod")]
        pub sample_period_s: Option<Seconds>,
        #[sysml::attr]
        pub execution_model: ExecutionModel,
        /// Use UdpDatagram.releaseTimestamp.
        #[sysml::attr]
        pub delay_compensation: bool,
        /// Older inputs count as stale.
        #[sysml::attr(name = "maxInputAge")]
        pub max_input_age_s: Option<Seconds>,
    }

    /// How a camera or periodic ECU pipeline schedules its frame ticks.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(tag = "mode", rename_all = "camelCase")]
    pub enum FrameSync {
        #[default]
        FreeRunning,
        DomainClock {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[sysml::attr]
            domain: Option<String>,
        },
        ExternalSync {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            #[sysml::attr]
            domain: Option<String>,
        },
    }

    /// A MIPI CSI-2 camera channel into an ECU port.
    #[sysml::part(values, name = "MipiChannel")]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct MipiChannelSpec {
        #[sysml::usage_name]
        pub name: String,
        #[sysml::attr]
        pub camera: String,
        #[sysml::reference(ty = EndStation)]
        pub ecu: String,
        #[sysml::attr(name = "inputPort")]
        pub port: String,
        #[serde(default)]
        #[sysml::attr(dimensionless)]
        pub virtual_channel: u8,
        #[sysml::attr(dimensionless, default = 1)]
        pub lanes: u8,
        #[sysml::attr(name = "laneRate")]
        pub lane_rate_bps: BitsPerSecond,
        #[sysml::attr(name = "frameRate")]
        pub frame_rate_hz: Hertz,
        #[serde(default)]
        #[sysml::attr(name = "phase")]
        pub phase_s: Seconds,
        #[serde(default = "super::default_active_fraction")]
        #[sysml::attr(dimensionless, default = 0.8)]
        pub active_fraction: f64,
        #[sysml::attr]
        pub bytes_per_frame: Bytes,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "rxFifo")]
        pub rx_fifo_bytes: Option<Bytes>,
        #[serde(default, skip_serializing_if = "FrameSync::is_free_running")]
        #[sysml::attr]
        pub sync: FrameSync,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(dimensionless)]
        pub drift_ppm: Option<f64>,
    }

    /// An input source sampled by a periodic ECU processing pipeline.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "camelCase")]
    pub enum PipelineInput {
        MipiChannel {
            #[sysml::attr]
            channel: String,
        },
        EthStream {
            #[sysml::attr]
            stream: String,
        },
    }

    /// What triggers a reactive or periodic ECU processing pipeline.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "camelCase")]
    pub enum PipelineTrigger {
        MipiChannel {
            #[sysml::attr]
            channel: String,
        },
        EthStream {
            #[sysml::attr]
            stream: String,
        },
        Periodic {
            #[sysml::attr(name = "frameRate")]
            fps: Hertz,
            #[serde(default)]
            #[sysml::attr(name = "phase")]
            phase_s: Seconds,
            #[serde(default, skip_serializing_if = "FrameSync::is_free_running")]
            #[sysml::attr]
            sync: FrameSync,
            #[serde(default, skip_serializing_if = "Vec::is_empty")]
            #[sysml::attr]
            inputs: Vec<PipelineInput>,
            #[serde(default, skip_serializing_if = "std::ops::Not::not")]
            #[sysml::attr]
            require_fresh_input: bool,
        },
    }

    /// A reactive or periodic ECU processing pipeline: trigger -> processing delay -> Ethernet egress streams.
    #[sysml::part(values, name = "Pipeline")]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct PipelineSpec {
        #[sysml::usage_name]
        pub name: String,
        #[sysml::reference(ty = EndStation)]
        pub ecu: String,
        #[sysml::attr]
        pub trigger: PipelineTrigger,
        #[serde(default)]
        #[sysml::attr]
        pub processing_delay: Dist,
        #[serde(default = "super::default_decimation")]
        #[sysml::attr(dimensionless, default = 1)]
        pub decimation: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[sysml::attr(dimensionless)]
        pub max_in_flight: Option<u32>,
        #[sysml::attr]
        pub emits: Vec<String>,
    }

    /// When SOME/IP service discovery sends its messages, and how long they count.
    ///
    /// AUTOSAR leaves all of these to the project: the defaults are assumptions.
    #[sysml::part(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct DiscoveryTiming {
        /// INITIAL_DELAY: before the first message a node waits for a random time between these
        /// two, so that nodes that start together do not send together.
        #[sysml::attr(name = "initialDelayMin", default = ms(10.0))]
        pub initial_delay_min_s: Seconds,
        #[sysml::attr(name = "initialDelayMax", default = ms(100.0))]
        pub initial_delay_max_s: Seconds,
        /// REPETITIONS_BASE_DELAY: the wait before the first repetition. It doubles each time.
        #[sysml::attr(name = "repetitionsBaseDelay", default = ms(100.0))]
        pub repetitions_base_delay_s: Seconds,
        /// REPETITIONS_MAX: how often the first message is repeated.
        #[sysml::attr(dimensionless, default = 3)]
        pub repetitions_max: u32,
        /// CYCLIC_OFFER_DELAY: between two offers after the repetitions.
        #[sysml::attr(name = "cyclicOfferDelay", default = Seconds(1.0))]
        pub cyclic_offer_delay_s: Seconds,
        /// REQUEST_RESPONSE_DELAY: a random time between these two before the answer to a
        /// multicast message.
        #[sysml::attr(name = "requestResponseDelayMin")]
        pub request_response_delay_min_s: Seconds,
        #[sysml::attr(name = "requestResponseDelayMax", default = ms(50.0))]
        pub request_response_delay_max_s: Seconds,
        /// How long an offer and a subscription count unless they are renewed (whole seconds on
        /// the wire).
        #[sysml::attr(name = "timeToLive", default = Seconds(3.0))]
        pub time_to_live_s: Seconds,
    }

    /// A SOME/IP service with one group of events. Its events are streams of the server; every
    /// listener of one of them is a client. The clients find the service and subscribe to it, and
    /// the server sends a client its events only while it is subscribed.
    #[sysml::part(values, name = "SomeIpService")]
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct SomeIpService {
        #[sysml::usage_name]
        pub name: String,
        #[sysml::reference(ty = EndStation)]
        pub server: String,
        /// The streams that are its events, by name.
        #[sysml::attr]
        pub events: Vec<String>,
        #[sysml::attr(dimensionless, default = 1)]
        pub service_id: u16,
        #[sysml::attr(dimensionless, default = 1)]
        pub instance_id: u16,
        #[sysml::attr(dimensionless, default = 1)]
        pub major_version: u8,
        #[sysml::attr(dimensionless, default = 1)]
        pub eventgroup_id: u16,
        /// From when the server runs until its application offers the service.
        #[serde(skip_serializing_if = "super::is_at_once")]
        #[sysml::attr(name = "readyTime")]
        pub ready_time_s: Seconds,
        /// The simulation time at which the server withdraws the service (StopOffer); absent:
        /// never.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "withdrawnAt")]
        pub withdrawn_at_s: Option<Seconds>,
        #[sysml::part]
        pub timing: DiscoveryTiming,
        /// The multicast address and port of service discovery; absent: 224.224.224.245:30490.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[sysml::attr(name = "udpMulticast", with = udp_group)]
        pub udp_multicast_v4: Option<([u8; 4], u16)>,
    }

    /// The node runs and its link is up: service discovery begins.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct DiscoveryStart {}

    /// The node or its link has gone, or the server withdraws the service.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct DiscoveryStop {}

    /// The server offers the service.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct OfferReceived {}

    /// The server no longer offers the service.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct StopOfferReceived {}

    /// A client asks for the events, or goes on asking for them.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct SubscribeReceived {}

    /// The server no longer offers the service, so nobody is subscribed to it.
    #[sysml::item]
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct OfferEnded {}

    /// A service as its server offers it.
    ///
    /// The simulator runs this one, one for every [`SomeIpService`].
    #[sysml::part(values)]
    #[sysml::exhibit(name = "offerState", state = OfferState)]
    #[derive(Debug, Clone, Default, PartialEq)]
    pub struct ServiceOffer {
        #[sysml::part]
        pub timing: DiscoveryTiming,
        /// The initial delay that was drawn for this start.
        #[sysml::attr(name = "wait")]
        pub wait_s: Seconds,
        /// From the last message to the next one.
        #[sysml::attr(name = "delay")]
        pub delay_s: Seconds,
        /// Repetitions sent since the first offer.
        #[sysml::attr(dimensionless)]
        pub repetitions: u32,
        /// Offers sent in all.
        #[sysml::attr(dimensionless)]
        pub sent: u32,
    }

    #[sysml::action]
    pub fn wait_to_offer(offer: &mut ServiceOffer) {
        offer.delay_s = offer.wait_s;
        offer.repetitions = 0;
    }

    /// The first offer; the repetitions follow.
    #[sysml::action]
    pub fn offer_first(offer: &mut ServiceOffer) {
        offer.sent += 1;
        offer.delay_s = offer.timing.repetitions_base_delay_s;
    }

    #[sysml::action]
    pub fn offer_again(offer: &mut ServiceOffer) {
        offer.sent += 1;
        offer.repetitions += 1;
        offer.delay_s = offer.delay_s * 2.0;
    }

    #[sysml::action]
    pub fn offer_cyclically(offer: &mut ServiceOffer) {
        offer.sent += 1;
        offer.delay_s = offer.timing.cyclic_offer_delay_s;
    }

    /// The phases of a server (AUTOSAR SOME/IP-SD, 5.1.4).
    #[sysml::state(subject = ServiceOffer)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum OfferState {
        /// Not ready: the node, its link or the service is not there.
        #[sysml::transition(on = DiscoveryStart, effect = wait_to_offer(subject), to = InitialWait)]
        Down,
        #[sysml::transition(on = DiscoveryStop, to = Down)]
        #[sysml::transition(after = subject.delay_s, guard = subject.repetitions < subject.timing.repetitions_max, effect = offer_first(subject), to = Repetition)]
        #[sysml::transition(after = subject.delay_s, guard = subject.repetitions >= subject.timing.repetitions_max, effect = offer_cyclically(subject), to = Main)]
        InitialWait,
        #[sysml::transition(on = DiscoveryStop, to = Down)]
        #[sysml::transition(after = subject.delay_s, guard = subject.repetitions + 1 < subject.timing.repetitions_max, effect = offer_again(subject), to = Repetition)]
        #[sysml::transition(after = subject.delay_s, guard = subject.repetitions + 1 >= subject.timing.repetitions_max, effect = offer_cyclically(subject), to = Main)]
        Repetition,
        #[sysml::transition(on = DiscoveryStop, to = Down)]
        #[sysml::transition(after = subject.delay_s, effect = offer_cyclically(subject), to = Main)]
        Main,
    }

    /// A client's search for a service.
    ///
    /// The simulator runs this one, one for every client of a [`SomeIpService`].
    #[sysml::part(values)]
    #[sysml::exhibit(name = "searchState", state = SearchState)]
    #[derive(Debug, Clone, Default, PartialEq)]
    pub struct ServiceSearch {
        #[sysml::part]
        pub timing: DiscoveryTiming,
        /// The initial delay that was drawn for this start.
        #[sysml::attr(name = "wait")]
        pub wait_s: Seconds,
        /// From the last message to the next one; once found, how long the offer still counts.
        #[sysml::attr(name = "delay")]
        pub delay_s: Seconds,
        /// Repetitions sent since the first find.
        #[sysml::attr(dimensionless)]
        pub repetitions: u32,
        /// Finds sent in all.
        #[sysml::attr(dimensionless)]
        pub sent: u32,
    }

    /// At the start, and again when an offer has run out.
    #[sysml::action]
    pub fn wait_to_find(search: &mut ServiceSearch) {
        search.delay_s = search.wait_s;
        search.repetitions = 0;
    }

    /// The first find; the repetitions follow.
    #[sysml::action]
    pub fn find_first(search: &mut ServiceSearch) {
        search.sent += 1;
        search.delay_s = search.timing.repetitions_base_delay_s;
    }

    #[sysml::action]
    pub fn find_again(search: &mut ServiceSearch) {
        search.sent += 1;
        search.repetitions += 1;
        search.delay_s = search.delay_s * 2.0;
    }

    #[sysml::action]
    pub fn count_on_offer(search: &mut ServiceSearch) {
        search.delay_s = search.timing.time_to_live_s;
    }

    /// The phases of a client (AUTOSAR SOME/IP-SD, 5.1.4).
    #[sysml::state(subject = ServiceSearch)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SearchState {
        /// The node or its link is not there.
        #[sysml::transition(on = DiscoveryStart, effect = wait_to_find(subject), to = InitialWait)]
        Down,
        #[sysml::transition(on = DiscoveryStop, to = Down)]
        #[sysml::transition(on = OfferReceived, effect = count_on_offer(subject), to = Found)]
        #[sysml::transition(after = subject.delay_s, guard = subject.repetitions < subject.timing.repetitions_max, effect = find_first(subject), to = Repetition)]
        #[sysml::transition(after = subject.delay_s, guard = subject.repetitions >= subject.timing.repetitions_max, effect = find_first(subject), to = Listening)]
        InitialWait,
        #[sysml::transition(on = DiscoveryStop, to = Down)]
        #[sysml::transition(on = OfferReceived, effect = count_on_offer(subject), to = Found)]
        #[sysml::transition(on = StopOfferReceived, to = Listening)]
        #[sysml::transition(after = subject.delay_s, guard = subject.repetitions + 1 < subject.timing.repetitions_max, effect = find_again(subject), to = Repetition)]
        #[sysml::transition(after = subject.delay_s, guard = subject.repetitions + 1 >= subject.timing.repetitions_max, effect = find_again(subject), to = Listening)]
        Repetition,
        /// It has asked often enough and waits for an offer.
        #[sysml::transition(on = DiscoveryStop, to = Down)]
        #[sysml::transition(on = OfferReceived, effect = count_on_offer(subject), to = Found)]
        Listening,
        #[sysml::transition(on = DiscoveryStop, to = Down)]
        #[sysml::transition(on = OfferReceived, effect = count_on_offer(subject), to = Found)]
        #[sysml::transition(on = StopOfferReceived, to = Listening)]
        #[sysml::transition(after = subject.delay_s, effect = wait_to_find(subject), to = InitialWait)]
        Found,
    }

    /// What a server knows of one client.
    ///
    /// The simulator runs this one, one for every client of a [`SomeIpService`].
    #[sysml::part(values)]
    #[sysml::exhibit(name = "subscriptionState", state = SubscriptionState)]
    #[derive(Debug, Clone, Copy, Default, PartialEq)]
    pub struct Subscription {
        /// How long it counts unless the client renews it.
        #[sysml::attr(name = "timeToLive")]
        pub time_to_live_s: Seconds,
    }

    /// Whether the server sends a client its events.
    #[sysml::state(subject = Subscription)]
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SubscriptionState {
        #[sysml::transition(on = SubscribeReceived, to = Subscribed)]
        NotSubscribed,
        #[sysml::transition(on = SubscribeReceived, to = Subscribed)]
        #[sysml::transition(on = OfferEnded, to = NotSubscribed)]
        #[sysml::transition(after = subject.time_to_live_s, to = NotSubscribed)]
        Subscribed,
    }

    /// Run control. Everything is overridable from the CLI with --set path=value.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct SimulationConfig {
        #[sysml::attr(name = "duration", default = Seconds(1.0))]
        pub duration_s: Seconds,
        #[sysml::attr(name = "warmup")]
        pub warmup_s: Seconds,
        #[sysml::attr(dimensionless, default = 1)]
        pub seed: u64,
        #[sysml::attr(default = TraceLevel::Events)]
        pub trace_level: TraceLevel,
        #[sysml::attr(name = "traceSampleInterval", default = ms(1.0))]
        pub trace_sample_interval_s: Seconds,
    }

    /// The surroundings of the network.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Environment {
        /// Air temperature in degrees Celsius.
        #[sysml::attr(name = "ambientCelsius", dimensionless, default = 25.0)]
        pub ambient_c: f64,
    }

    /// A value or part that is a placeholder until the modeller fills it in.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Draft {
        /// Model path of the drafted value (`cam.eth.linkSpeed`).
        #[sysml::attr]
        pub path: String,
        /// The value assumed, as text.
        #[sysml::attr(name = "assumed")]
        pub value: String,
        /// Why, or what the modeller should decide.
        #[sysml::attr]
        pub note: String,
    }

    // The entries of a bridge's layer 2 tables, as SysML lists them (`L2Forwarding` keeps maps).

    /// VLAN-aware unicast forwarding of a bridge: its tables.
    #[sysml::part(values, name = "L2Forwarding")]
    #[derive(Debug, Clone, PartialEq)]
    pub struct L2Tables {
        #[sysml::attr]
        pub vlans: Vec<VlanEntry>,
        /// Wire tagging of a VLAN's members; a member without an entry keeps the packet's tag.
        #[sysml::attr]
        pub egress_tags: Vec<EgressTag>,
        /// The VLAN of untagged and priority-tagged ingress; a port without one admits neither.
        #[sysml::attr]
        pub pvids: Vec<PortVlan>,
        #[sysml::attr]
        pub static_entries: Vec<StaticMacEntry>,
        #[sysml::attr]
        pub static_groups: Vec<StaticGroupEntry>,
        #[sysml::attr]
        pub ingress_priority: Vec<PortPriority>,
        #[sysml::attr]
        pub ingress_meters: Vec<PortMeter>,
        #[sysml::attr]
        pub mirror_envelopes: Vec<PortEnvelope>,
        /// Eligible egress ports for unknown unicast, still limited to VLAN members.
        #[sysml::attr]
        pub flood_unknown_unicast: Vec<String>,
        #[sysml::attr]
        pub flood_unknown_multicast: Vec<String>,
        #[sysml::attr]
        pub flood_broadcast: Vec<String>,
        #[sysml::attr]
        pub learning: Option<MacLearning>,
    }

    /// A VLAN's member ports and its forwarding database. VLAN 0: the untagged domain.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq)]
    pub struct VlanEntry {
        #[sysml::attr(dimensionless)]
        pub vid: u16,
        #[sysml::attr(dimensionless)]
        pub fid: u16,
        #[sysml::attr]
        pub ports: Vec<String>,
    }

    #[sysml::data]
    #[derive(Debug, Clone, PartialEq)]
    pub struct EgressTag {
        #[sysml::attr(dimensionless)]
        pub vid: u16,
        #[sysml::attr(name = "onPort")]
        pub port: String,
        #[sysml::attr]
        pub mode: VlanTagMode,
    }

    #[sysml::data]
    #[derive(Debug, Clone, PartialEq)]
    pub struct PortVlan {
        #[sysml::attr(name = "onPort")]
        pub port: String,
        #[sysml::attr(dimensionless)]
        pub vid: u16,
    }

    /// The queue of each PCP of a port's tagged ingress, before the TCAM rules.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq)]
    pub struct PortPriority {
        #[sysml::attr(name = "onPort")]
        pub port: String,
        /// One per PCP; -1: no override.
        #[sysml::attr(dimensionless, default = [-1; 8])]
        pub queues: [i16; 8],
        #[sysml::attr]
        pub include_dei: bool,
    }

    /// An ingress token bucket with an exact rational bit rate.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq)]
    pub struct PortMeter {
        #[sysml::attr(name = "onPort")]
        pub port: String,
        #[sysml::attr]
        pub traffic: MeterTraffic,
        #[sysml::attr(name = "rateNumerator", unit = "bit/s")]
        pub rate_numerator_bps: u64,
        #[sysml::attr(dimensionless, default = 1)]
        pub rate_denominator: u32,
        #[sysml::attr(name = "burst", unit = "B")]
        pub burst_b: u32,
    }

    /// An eight-byte monitor envelope that replaces a VLAN tag on this port.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq)]
    pub struct PortEnvelope {
        #[sysml::attr(name = "onPort")]
        pub port: String,
        /// The outer EtherType, two marker bytes and two control bytes.
        #[sysml::attr(with = bytes)]
        pub prefix: Vec<u8>,
    }
}
