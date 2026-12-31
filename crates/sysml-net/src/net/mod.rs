//! The network model in Rust: typed parts, links, streams and the gPTP domain.
//!
//! This is the network vocabulary of `SysmlStdNet` written as Rust types. A model is ordinary
//! Rust: it compiles, the compiler checks its types, and [`Network::to_spec`] lowers it into the
//! simulator's resolved [`crate::spec::NetSpec`] with no SysML text in between.
//!
//! - Every type's `Default` is the `SysmlStdNet` library default, so a value left alone is the
//!   library's visible default, never a simulator invention.
//! - Units are in the field names (`_s`, `_bps`, `_b`, `_hz`, `_ppm`), in SI base units.
//! - A model's own part definitions wrap a vocabulary type and add what they like (a price, a
//!   temperature); [`crate::net_node!`] makes them network nodes.
//!
//! ```
//! use sysml_net::net::*;
//!
//! #[derive(Debug, Clone)]
//! struct Camera { sensor: Sensor, price_usd: f64 }
//! sysml_net::net_node!(Camera, sensor: Sensor);
//!
//! let mut cam = Camera { sensor: Sensor::default(), price_usd: 120.0 };
//! cam.sensor.frame_rate_hz = Some(Hertz(30.0));
//! let mut net = Network::new("lab");
//! net.add_node("cam", cam);
//! assert_eq!(net.node("cam").unwrap().type_name(), "Camera");
//! ```

pub use crate::spec::{
    Allow, IngressMeter, IngressPriority, L2Forwarding, MirrorEnvelope, VlanDomain,
};

pub use sysml_dsl::measures::*;

pub mod codegen;
mod discovery;
pub mod draft;
pub mod dynamics;
mod from_sysml;
pub mod import;
pub mod lower;
pub mod management;
pub mod packet;
pub mod reference;
pub mod text;
mod to_sysml;
pub mod typed;
pub mod vocabulary;

pub use dynamics::{DynamicValue, Dynamics, LawInputs, PortLoad};
pub use from_sysml::FromSysml;
pub use management::ManagementLive;
pub use packet::{BufferPool, BufferPoolStats, PayloadBuf, PayloadSlice, HEADROOM};
pub use vocabulary::{net_vocabulary, net_vocabulary::*, Ip, PortClock};

// ---------------------------------------------------------------------------------------------
// Enumerations not already in `spec`
// ---------------------------------------------------------------------------------------------

impl From<bool> for ForwardingMode {
    fn from(cut_through: bool) -> Self {
        if cut_through {
            Self::CutThrough
        } else {
            Self::StoreAndForward
        }
    }
}

impl From<ForwardingMode> for bool {
    fn from(m: ForwardingMode) -> bool {
        m == ForwardingMode::CutThrough
    }
}

impl From<bool> for UnknownMulticast {
    fn from(flood: bool) -> Self {
        if flood {
            Self::Flood
        } else {
            Self::Drop
        }
    }
}

impl From<UnknownMulticast> for bool {
    fn from(m: UnknownMulticast) -> bool {
        m == UnknownMulticast::Flood
    }
}

// ---------------------------------------------------------------------------------------------
// Clocks and gPTP
// ---------------------------------------------------------------------------------------------

impl GptpProfile {
    /// Automotive gPTP: a fixed grandmaster and fixed port roles, no Announce, no best-clock
    /// selection, and ports that are asCapable from start-up. Also the default.
    pub fn automotive() -> Self {
        Self::default()
    }

    /// IEEE 802.1AS: ports become asCapable once Pdelay has measured their link. Its Announce
    /// messages and best-clock selection are not simulated: a warning says so, and the
    /// grandmaster is the domain's [`GptpDomain::grandmaster`].
    pub fn standard() -> Self {
        Self {
            bmca_enabled: true,
            as_capable_static: false,
            ..Self::default()
        }
    }

    /// This profile in domain `number`.
    pub fn in_domain(self, number: u8) -> Self {
        Self {
            domain_number: number,
            ..self
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Ports, links, egress, NICs, host stacks
// ---------------------------------------------------------------------------------------------

/// PCP `p` -> queue `p`; queue 7 is served first.
const IDENTITY_PCP: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 7];

impl EthPort {
    /// The PCP -> queue map in use.
    pub fn queue_map(&self) -> [u8; 8] {
        self.pcp_to_queue.unwrap_or(IDENTITY_PCP)
    }
    pub fn named(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

// ---- live state: what a run writes into the model's instances ----
//
// These fields are never lowered: the simulator writes them, the modeller and the part's laws
// read them. A fresh model (and every run's start) has them at their defaults.

/// Run state held in the model. It reads like a `T` but cannot be written outside this crate.
///
/// ```
/// use sysml_net::net::EthPort;
/// let port = EthPort::default();
/// assert_eq!(port.live.tx_frames, 0);
/// ```
///
/// ```compile_fail
/// use sysml_net::net::EthPort;
/// let mut port = EthPort::default();
/// port.live.tx_frames = 1;
/// ```
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Live<T>(T);

impl<T> Live<T> {
    pub(crate) fn set(&mut self, value: T) {
        self.0 = value;
    }
}

impl<T> std::ops::Deref for Live<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Live<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<T: PartialEq> PartialEq<T> for Live<T> {
    fn eq(&self, other: &T) -> bool {
        self.0 == *other
    }
}

/// A port's run state at the last time the run published it. Counts are since t = 0.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PortLive {
    /// Bytes waiting in each egress queue.
    pub queue_b: [u64; 8],
    pub tx_frames: u64,
    /// Frames dropped on the way out of this port (full queue, shared buffer, link errors).
    pub drops: u64,
    /// Time spent transmitting.
    pub busy_s: f64,
    /// Bits per second served over the last law step.
    pub served_bps: f64,
}

/// A clock's run state at the last time the run published it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ClockLive {
    /// This clock minus the grandmaster's, now (exact, not a measurement).
    pub true_offset_s: f64,
    /// The servo's frequency correction.
    pub freq_adj_ppm: f64,
    /// `unlocked`, `locking`, `locked` or `holdover`; empty before the run starts.
    pub servo_state: &'static str,
    pub syncs: u64,
    /// The largest |true offset| seen at a Sync after the settle time.
    pub max_abs_offset_after_settle_s: f64,
}

/// A stream's run state at the last time the run published it. Counts are after warmup.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StreamLive {
    pub released: u64,
    pub delivered: u64,
    pub lost: u64,
    pub max_latency_s: Option<f64>,
}

/// A requirement's verdict from a run.
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    pub status: sysml_ir::Verdict,
    pub measured: String,
    pub limit: String,
}

impl HostStack {
    /// What a node without a host stack (a bridge) has.
    pub(crate) fn none() -> Self {
        Self {
            tx_processing: Dist::default(),
            rx_processing: Dist::default(),
            reassembly_timeout_s: Seconds(0.0),
            reassembly_buffer_b: Bytes(0.0),
            rx_sink_rate_bps: None,
            rx_sink_buffer_b: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Nodes
// ---------------------------------------------------------------------------------------------

impl PowerSupply {
    /// It has power from the start and keeps it, and runs at once.
    pub fn is_always_on(&self) -> bool {
        *self == Self::default()
    }

    /// Switched on at `on_at_s`; the software runs `boot_time_s` later.
    pub fn late(on_at_s: Seconds, boot_time_s: Seconds) -> Self {
        Self {
            on_at_s,
            boot_time_s,
            ..Self::default()
        }
    }
}

impl Bridge {
    /// A default bridge with ports `p1..=pN`.
    pub fn with_ports(n: usize) -> Self {
        Self {
            ports: (1..=n).map(|i| EthPort::named(&format!("p{i}"))).collect(),
            ..Self::default()
        }
    }
}

/// A node's vocabulary part, borrowed.
#[derive(Debug, Clone, Copy)]
pub enum DeviceRef<'a> {
    Bridge(&'a Bridge),
    Sensor(&'a Sensor),
    Ecu(&'a Ecu),
    Mcu(&'a Mcu),
    Actuator(&'a Actuator),
    Station(&'a EndStation),
}

/// A node's vocabulary part, mutably borrowed.
#[derive(Debug)]
pub enum DeviceMut<'a> {
    Bridge(&'a mut Bridge),
    Sensor(&'a mut Sensor),
    Ecu(&'a mut Ecu),
    Mcu(&'a mut Mcu),
    Actuator(&'a mut Actuator),
    Station(&'a mut EndStation),
}

impl<'a> DeviceMut<'a> {
    /// The end-station part of any node but a bridge.
    pub fn station_mut(self) -> Option<&'a mut EndStation> {
        match self {
            Self::Bridge(_) => None,
            Self::Sensor(s) => Some(&mut s.station),
            Self::Ecu(e) => Some(&mut e.station),
            Self::Mcu(m) => Some(&mut m.station),
            Self::Actuator(a) => Some(&mut a.station),
            Self::Station(s) => Some(s),
        }
    }

    /// The node's power supply.
    pub fn power_mut(self) -> &'a mut PowerSupply {
        match self {
            Self::Bridge(b) => &mut b.power,
            Self::Sensor(s) => &mut s.station.power,
            Self::Ecu(e) => &mut e.station.power,
            Self::Mcu(m) => &mut m.station.power,
            Self::Actuator(a) => &mut a.station.power,
            Self::Station(s) => &mut s.power,
        }
    }

    /// The node's ports and its main clock.
    pub fn ports_and_clock(self) -> (Vec<&'a mut EthPort>, &'a mut PtpClock) {
        let st = match self {
            DeviceMut::Bridge(b) => return (b.ports.iter_mut().collect(), &mut b.clock),
            DeviceMut::Sensor(s) => &mut s.station,
            DeviceMut::Ecu(e) => &mut e.station,
            DeviceMut::Mcu(m) => &mut m.station,
            DeviceMut::Actuator(a) => &mut a.station,
            DeviceMut::Station(s) => s,
        };
        let ports = std::iter::once(&mut st.eth).chain(&mut st.other_ports);
        (ports.collect(), &mut st.clock)
    }
}

impl<'a> DeviceRef<'a> {
    /// The node's ports and its main clock.
    pub fn ports_and_clock(self) -> (Vec<&'a EthPort>, Option<&'a PtpClock>) {
        match self {
            Self::Bridge(b) => (b.ports.iter().collect(), Some(&b.clock)),
            other => other.station().map_or((Vec::new(), None), |st| {
                let ports = std::iter::once(&st.eth).chain(&st.other_ports);
                (ports.collect(), Some(&st.clock))
            }),
        }
    }

    /// The end-station part of any node but a bridge.
    pub fn station(self) -> Option<&'a EndStation> {
        match self {
            Self::Bridge(_) => None,
            Self::Sensor(s) => Some(&s.station),
            Self::Ecu(e) => Some(&e.station),
            Self::Mcu(m) => Some(&m.station),
            Self::Actuator(a) => Some(&a.station),
            Self::Station(s) => Some(s),
        }
    }
}

/// A node's vocabulary part, owned: one variant per [`DeviceRef`] kind.
///
/// Not boxed, so that generated models read plainly; there is one per node.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum ImportedDevice {
    Bridge(Bridge),
    Sensor(Sensor),
    Ecu(Ecu),
    Mcu(Mcu),
    Actuator(Actuator),
    Station(EndStation),
}

impl ImportedDevice {
    pub fn device(&self) -> DeviceRef<'_> {
        match self {
            Self::Bridge(d) => DeviceRef::Bridge(d),
            Self::Sensor(d) => DeviceRef::Sensor(d),
            Self::Ecu(d) => DeviceRef::Ecu(d),
            Self::Mcu(d) => DeviceRef::Mcu(d),
            Self::Actuator(d) => DeviceRef::Actuator(d),
            Self::Station(d) => DeviceRef::Station(d),
        }
    }

    pub fn device_mut(&mut self) -> DeviceMut<'_> {
        match self {
            Self::Bridge(d) => DeviceMut::Bridge(d),
            Self::Sensor(d) => DeviceMut::Sensor(d),
            Self::Ecu(d) => DeviceMut::Ecu(d),
            Self::Mcu(d) => DeviceMut::Mcu(d),
            Self::Actuator(d) => DeviceMut::Actuator(d),
            Self::Station(d) => DeviceMut::Station(d),
        }
    }
}

impl From<DeviceRef<'_>> for ImportedDevice {
    fn from(d: DeviceRef<'_>) -> Self {
        match d {
            DeviceRef::Bridge(b) => Self::Bridge(b.clone()),
            DeviceRef::Sensor(s) => Self::Sensor(s.clone()),
            DeviceRef::Ecu(e) => Self::Ecu(e.clone()),
            DeviceRef::Mcu(m) => Self::Mcu(m.clone()),
            DeviceRef::Actuator(a) => Self::Actuator(a.clone()),
            DeviceRef::Station(s) => Self::Station(s.clone()),
        }
    }
}

/// A network node: a model part whose network behaviour is one vocabulary part.
///
/// Implemented for the vocabulary types themselves and, through [`crate::net_node!`], for a
/// model's own part definitions, which keep any further fields of their own.
pub trait NetNode: std::fmt::Debug + Send + 'static {
    /// The part definition's name ([`crate::spec::NodeSpec::type_name`]).
    fn type_name(&self) -> &str;
    fn device(&self) -> DeviceRef<'_>;
    fn device_mut(&mut self) -> DeviceMut<'_>;
    fn clone_node(&self) -> Box<dyn NetNode>;
    fn as_any(&self) -> &dyn std::any::Any;
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
    /// Whether a run must step this node's laws. `false` promises that [`Self::step_laws`] does
    /// nothing and that no dynamic value depends on run state: a [`crate::sim::LiveSim`] then
    /// skips the node at law steps. The default `true` is always safe.
    fn has_laws(&self) -> bool {
        true
    }
    /// Advance the node's dynamic values over a law step (see [`Dynamics`]); none by default.
    fn step_laws(&mut self, _inputs: &LawInputs) {}
    /// The node's dynamic values (see [`Dynamics`]); none by default.
    fn dynamic_values(&self) -> Vec<DynamicValue> {
        Vec::new()
    }
}

/// `net_node!(MyType, field: Kind)`: `MyType` is a network node whose `field` is the vocabulary
/// part of kind `Kind` (`Bridge`, `Sensor`, `Ecu`, `Mcu`, `Actuator` or `Station`). Its type name
/// is `MyType`. `MyType` must be `Debug + Clone + Send + 'static`. With a trailing `, dynamics`,
/// `MyType` also implements [`Dynamics`] and its laws run in a [`crate::sim::LiveSim`].
#[macro_export]
macro_rules! net_node {
    ($ty:ident, $field:ident : $kind:ident, dynamics) => {
        $crate::net_node!(@impl $ty, $field: $kind,
            fn step_laws(&mut self, inputs: &$crate::net::LawInputs) {
                <$ty as $crate::net::Dynamics>::step(self, inputs)
            }
            fn dynamic_values(&self) -> Vec<$crate::net::DynamicValue> {
                <$ty as $crate::net::Dynamics>::dynamic_values(self)
            }
        );
    };
    ($ty:ident, $field:ident : $kind:ident) => {
        $crate::net_node!(@impl $ty, $field: $kind,
            fn has_laws(&self) -> bool {
                false
            }
        );
    };
    (@impl $ty:ident, $field:ident : $kind:ident, $($extra:item)*) => {
        impl $crate::net::NetNode for $ty {
            fn type_name(&self) -> &str {
                stringify!($ty)
            }
            fn device(&self) -> $crate::net::DeviceRef<'_> {
                $crate::net::DeviceRef::$kind(&self.$field)
            }
            fn device_mut(&mut self) -> $crate::net::DeviceMut<'_> {
                $crate::net::DeviceMut::$kind(&mut self.$field)
            }
            fn clone_node(&self) -> Box<dyn $crate::net::NetNode> {
                Box::new(self.clone())
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
            $($extra)*
        }
    };
}

macro_rules! vocabulary_node {
    ($ty:ident, $kind:ident, $def:literal) => {
        impl NetNode for $ty {
            fn type_name(&self) -> &str {
                $def
            }
            fn has_laws(&self) -> bool {
                false
            }
            fn device(&self) -> DeviceRef<'_> {
                DeviceRef::$kind(self)
            }
            fn device_mut(&mut self) -> DeviceMut<'_> {
                DeviceMut::$kind(self)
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
    };
}
vocabulary_node!(Bridge, Bridge, "Bridge");
vocabulary_node!(Sensor, Sensor, "NetworkedSensor");
vocabulary_node!(Ecu, Ecu, "ControlEcu");
vocabulary_node!(Mcu, Mcu, "Mcu");
vocabulary_node!(Actuator, Actuator, "Actuator");
vocabulary_node!(EndStation, Station, "EndStation");

// ---------------------------------------------------------------------------------------------
// Traffic, control loops, requirements, simulation settings
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum RequirementKind {
    /// `SyncAccuracy`.
    SyncAccuracy {
        max_offset_s: Seconds,
        settle_time_s: Seconds,
    },
    /// `StreamDeadline`: covers the streams of the satisfying control loop, or the satisfying
    /// stream.
    StreamDeadline { max_loss_ratio: f64 },
}

/// `satisfy <id> by <by>;` with the requirement's values.
#[derive(Debug, Clone, PartialEq)]
pub struct Requirement {
    pub id: String,
    pub by: String,
    pub kind: RequirementKind,
    /// The run's verdict, filled in when a [`crate::sim::LiveSim`] run ends.
    pub evidence: Option<Evidence>,
}

// ---------------------------------------------------------------------------------------------
// The network
// ---------------------------------------------------------------------------------------------

/// A named node of the network.
#[derive(Debug)]
pub struct NodeEntry {
    pub name: String,
    pub part: Box<dyn NetNode>,
}

impl Clone for NodeEntry {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            part: self.part.clone_node(),
        }
    }
}

/// The system part: nodes, links, streams, the gPTP domains, control loops and requirements.
#[derive(Debug, Clone, Default)]
pub struct Network {
    pub name: String,
    pub nodes: Vec<NodeEntry>,
    pub links: Vec<Link>,
    pub streams: Vec<Stream>,
    /// The main gPTP domain: a node both reach uses this one's time, unless its `time_domain`
    /// names another.
    pub gptp: GptpDomain,
    /// Further gPTP domains, each with its own grandmaster, tree and profile. Nothing couples
    /// domains; a node may be in one, several or none.
    pub other_domains: Vec<GptpDomain>,
    pub sim: SimulationConfig,
    pub loops: Vec<ControlLoop>,
    pub requirements: Vec<Requirement>,
    pub mipi_channels: Vec<MipiChannelSpec>,
    pub pipelines: Vec<PipelineSpec>,
    /// SOME/IP services whose clients find and subscribe to them during the run.
    pub services: Vec<SomeIpService>,
    pub environment: Environment,
    /// Values and parts not decided yet; reported as warnings.
    pub drafts: Vec<Draft>,
    /// Its crate checks it with `sysml_checks!` (see [`sysml_ir::checked`]).
    pub checked: bool,
}

impl Network {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    pub fn add_node(&mut self, name: &str, part: impl NetNode) -> &mut Self {
        self.nodes.push(NodeEntry {
            name: name.into(),
            part: Box::new(part),
        });
        self
    }

    pub fn node(&self, name: &str) -> Option<&dyn NetNode> {
        self.nodes
            .iter()
            .find(|n| n.name == name)
            .map(|n| n.part.as_ref())
    }

    pub fn node_mut(&mut self, name: &str) -> Option<&mut (dyn NetNode + 'static)> {
        self.nodes
            .iter_mut()
            .find(|n| n.name == name)
            .map(|n| n.part.as_mut())
    }

    /// The node `name` as the model type `T`.
    pub fn part<T: 'static>(&self, name: &str) -> Option<&T> {
        self.node(name)?.as_any().downcast_ref()
    }

    pub fn part_mut<T: 'static>(&mut self, name: &str) -> Option<&mut T> {
        self.node_mut(name)?.as_any_mut().downcast_mut()
    }

    /// The link called `name`.
    pub fn link_mut(&mut self, name: &str) -> Result<&mut Link, String> {
        self.links
            .iter_mut()
            .find(|l| l.name == name)
            .ok_or_else(|| format!("no link `{name}`"))
    }

    /// The stream called `name`.
    pub fn stream_mut(&mut self, name: &str) -> Result<&mut Stream, String> {
        self.streams
            .iter_mut()
            .find(|s| s.name == name)
            .ok_or_else(|| format!("no stream `{name}`"))
    }

    /// The port `port` of the node `node`.
    pub fn port_mut(&mut self, node: &str, port: &str) -> Result<&mut EthPort, String> {
        let part = self
            .node_mut(node)
            .ok_or_else(|| format!("no node `{node}`"))?;
        let (ports, _) = part.device_mut().ports_and_clock();
        ports
            .into_iter()
            .find(|p| p.name == port)
            .ok_or_else(|| format!("node `{node}` has no port `{port}`"))
    }

    /// Every gPTP domain, the main one first.
    pub fn domains(&self) -> impl Iterator<Item = &GptpDomain> {
        std::iter::once(&self.gptp).chain(&self.other_domains)
    }

    /// The gPTP domain called `name`.
    pub fn domain_mut(&mut self, name: &str) -> Result<&mut GptpDomain, String> {
        std::iter::once(&mut self.gptp)
            .chain(&mut self.other_domains)
            .find(|d| d.name == name)
            .ok_or_else(|| format!("no gPTP domain `{name}`"))
    }

    /// The clock of the node `node`.
    pub fn clock_mut(&mut self, node: &str) -> Result<&mut PtpClock, String> {
        let part = self
            .node_mut(node)
            .ok_or_else(|| format!("no node `{node}`"))?;
        Ok(part.device_mut().ports_and_clock().1)
    }

    /// The power supply of the node `node`.
    pub fn power_mut(&mut self, node: &str) -> Result<&mut PowerSupply, String> {
        let part = self
            .node_mut(node)
            .ok_or_else(|| format!("no node `{node}`"))?;
        Ok(part.device_mut().power_mut())
    }

    /// `interface <name> : EthLink connect a.pa to b.pb` with the library's link defaults.
    pub fn connect(&mut self, name: &str, a: (&str, &str), b: (&str, &str)) -> &mut Link {
        self.links.push(Link {
            name: name.into(),
            a: (a.0.into(), a.1.into()),
            b: (b.0.into(), b.1.into()),
            ..Link::default()
        });
        self.links.last_mut().unwrap()
    }

    /// `#stream flow <name> from talker.eth to listener.eth`.
    pub fn stream(&mut self, name: &str, talker: &str, listener: &str) -> &mut Stream {
        self.streams.push(Stream {
            name: name.into(),
            talker: talker.into(),
            listener: listener.into(),
            ..Stream::default()
        });
        self.streams.last_mut().unwrap()
    }

    /// `allocate <stream> to <link>;` for each link in order.
    pub fn allocate(&mut self, stream: &str, links: &[&str]) -> &mut Self {
        if let Some(s) = self.streams.iter_mut().find(|s| s.name == stream) {
            s.allocated.extend(links.iter().map(|l| l.to_string()));
        }
        self
    }

    pub fn satisfy(&mut self, id: &str, by: &str, kind: RequirementKind) -> &mut Self {
        self.requirements.push(Requirement {
            id: id.into(),
            by: by.into(),
            kind,
            evidence: None,
        });
        self
    }

    pub fn mipi_channel(&mut self, ch: MipiChannelSpec) -> &mut Self {
        self.mipi_channels.push(ch);
        self
    }

    pub fn pipeline(&mut self, p: PipelineSpec) -> &mut Self {
        self.pipelines.push(p);
        self
    }

    /// `server` offers a service whose events are its streams `events`.
    pub fn service(&mut self, name: &str, server: &str, events: &[&str]) -> &mut SomeIpService {
        self.services.push(SomeIpService {
            name: name.into(),
            server: server.into(),
            events: events.iter().map(|e| e.to_string()).collect(),
            ..SomeIpService::default()
        });
        self.services.last_mut().expect("just added")
    }
}
