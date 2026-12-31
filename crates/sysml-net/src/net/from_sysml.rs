//! SysML -> [`Network`].
//!
//! Each feature of the system part is resolved into a value tree ([`Feature`]): the definition's
//! specialization chain (base first), then the feature's typed definition, then the redefinitions
//! written on the usage. `default` and bound values are treated alike: the most specific one
//! wins. The vocabulary types read themselves from that tree, so a setting is read exactly when
//! it is defined ([`super::vocabulary`]). What cannot be read is a warning, and so is a library
//! setting that the model gives and nothing reads.

use std::borrow::Cow;

use sysml_dsl::ir::index::{DefRef, Index};
use sysml_dsl::ir::names::last;
use sysml_dsl::ir::names::unescape_path;
use sysml_dsl::ir::scope::{unique_names, Scoped};
use sysml_dsl::ir::values::{Feature, Reader, SysmlValue};
use sysml_dsl::ir::{ConnectionUsage, FlowUsage, Model, PartUsage, SatisfyStmt};

use super::import::ImportedPart;
use super::*;
use crate::elaborate::{glob, ElaborateOptions, Override};

/// A network read from SysML.
#[derive(Debug, Clone)]
pub struct FromSysml {
    pub network: Network,
    /// What could not be read, or what the model says twice.
    pub warnings: Vec<String>,
    /// Values that neither the model nor a library gave.
    pub defaulted: Vec<String>,
    /// Library settings that the model gives and nothing reads.
    pub unread: Vec<String>,
}

impl Network {
    /// Reads the system part of `model`.
    pub fn from_sysml(model: &Model, opts: &ElaborateOptions) -> Result<FromSysml, String> {
        let scoped = unique_names(model);
        if !scoped.ambiguous.is_empty() {
            return Err(scoped.ambiguous.join("\n"));
        }
        let ix = Index::new(&scoped.model);
        // A variant (`part storm :> baseline8 { … }`) is its base system plus its own members.
        let root = resolve_variant(&ix, find_root(&ix, opts.root.as_deref())?, 0)?;
        let system = root.name.clone().unwrap_or_else(|| "system".into());
        let mut elements = Elements::of(&ix, &root);
        for o in &opts.overrides {
            if elements.set(&system, o) == 0 {
                return Err(format!("--set {}: no feature or link matches", o.path));
            }
        }
        let is_a = |ty: &str, base: &str| ix.is_a(ty, base);
        let mut r = Reader::new(&is_a, &system);
        let mut network = Network::new(&system);
        network.checked = model.checked;
        read_parts(&elements.parts, &scoped, &mut network, &mut r);
        network.links = elements.links.iter().map(|l| l.read(&mut r)).collect();
        read_streams(&ix, &elements, &mut network, &mut r);
        allocate(&elements.allocations, &mut network);
        read_requirements(&ix, &elements.satisfies, &mut network, &mut r);
        Ok(FromSysml {
            network,
            warnings: r.warnings.iter().map(|w| scoped.readable(w)).collect(),
            defaulted: r.defaulted,
            unread: elements.unread(&system),
        })
    }
}

/// The system part: `name`, or the only top-level part with a `GptpDomain`.
fn find_root<'a>(ix: &Index<'a>, name: Option<&str>) -> Result<&'a PartUsage, String> {
    let mut parts = ix.system_parts.iter().copied();
    if let Some(name) = name {
        return parts
            .find(|p| p.name.as_deref() == Some(name))
            .ok_or_else(|| format!("no top-level part `{name}`"));
    }
    let has_domain = |p: &&PartUsage| {
        let mut types = p.nested_parts.iter().filter_map(|c| c.type_names.first());
        types.any(|t| ix.is_a(t, "GptpDomain"))
    };
    let found: Vec<&PartUsage> = parts.filter(has_domain).collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err("no top-level part contains a GptpDomain; pass --root".into()),
        _ => Err("several candidate system parts; pass --root".into()),
    }
}

/// A system part that subsets another top-level part: the base's parts, links, streams,
/// allocations and requirements, then the variant's. A variant member with the same name, or a
/// redefinition (`part :>> c2 { … }`), merges into the base's; the variant's values win.
fn resolve_variant<'a>(
    ix: &Index<'a>,
    pu: &'a PartUsage,
    depth: usize,
) -> Result<Cow<'a, PartUsage>, String> {
    let base = pu.subsets.first().and_then(|b| {
        let named = |p: &&&PartUsage| p.name.as_deref() == Some(last(b));
        ix.system_parts.iter().find(named)
    });
    let Some(base) = base else {
        return Ok(Cow::Borrowed(pu));
    };
    if depth > 16 {
        return Err(format!(
            "variant chain through `{}` is too deep (a cycle?)",
            base.name.as_deref().unwrap_or_default()
        ));
    }
    let mut m = resolve_variant(ix, base, depth + 1)?.into_owned();
    m.name = pu.name.clone();
    m.doc = pu.doc.clone().or(m.doc);
    m.attributes.extend(pu.attributes.iter().cloned());
    m.nested_parts.extend(pu.nested_parts.iter().cloned());
    m.ports.extend(pu.ports.iter().cloned());
    m.connections.extend(pu.connections.iter().cloned());
    m.flows.extend(pu.flows.iter().cloned());
    m.allocations.extend(pu.allocations.iter().cloned());
    m.satisfies.extend(pu.satisfies.iter().cloned());
    Ok(Cow::Owned(m))
}

/// What the system part holds, with every value resolved.
struct Elements {
    /// Its parts and attributes.
    parts: Feature,
    links: Vec<Edge>,
    streams: Vec<Edge>,
    allocations: Vec<(String, String)>,
    satisfies: Vec<SatisfyStmt>,
}

/// A connection or a flow: its ends and its values.
struct Edge {
    name: String,
    from: String,
    to: String,
    /// Those of its type, then its own.
    values: Feature,
    /// Its own alone.
    own: Feature,
}

impl Elements {
    fn of(ix: &Index, root: &PartUsage) -> Self {
        let mut all = Elements {
            parts: ix.part_tree(root),
            links: Vec::new(),
            streams: Vec::new(),
            allocations: Vec::new(),
            satisfies: Vec::new(),
        };
        let allocated = |a: &sysml_dsl::ir::AllocationUsage| {
            let end = |e: &str| unescape_path(e);
            (end(&a.from), end(&a.to))
        };
        // From the usage, then from its definition chain.
        all.add_links(ix, &root.connections);
        all.add_streams(ix, &root.flows);
        all.allocations = root.allocations.iter().map(allocated).collect();
        all.satisfies = root.satisfies.clone();
        let mut chain: Vec<String> = root.type_names.iter().take(1).cloned().collect();
        while let Some(ty) = chain.pop() {
            if let Some(DefRef::Part(d)) = ix.defs.get(last(&ty)) {
                all.add_links(ix, &d.connections);
                all.add_streams(ix, &d.flows);
                all.allocations.extend(d.allocations.iter().map(allocated));
                all.satisfies.extend(d.satisfies.iter().cloned());
                chain.extend(d.specializes.iter().cloned());
            }
        }
        all
    }

    fn add_links(&mut self, ix: &Index, connections: &[ConnectionUsage]) {
        self.links.extend(connections.iter().filter_map(|c| {
            let ty = c.type_name.as_deref().unwrap_or("EthLink");
            Edge::of(ix, &c.name, [&c.from, &c.to], ty, &c.attributes)
        }));
    }

    fn add_streams(&mut self, ix: &Index, flows: &[FlowUsage]) {
        let is_stream = |f: &&FlowUsage| {
            let typed = f.type_name.as_deref();
            !f.is_abstract
                && (f.metadata.iter().any(|m| m == "stream")
                    || typed.is_some_and(|t| ix.is_a(t, "Stream")))
        };
        self.streams
            .extend(flows.iter().filter(is_stream).filter_map(|f| {
                let ty = f.type_name.as_deref().unwrap_or("Stream");
                Edge::of(ix, &f.name, [&f.from, &f.to], ty, &f.attributes)
            }));
    }

    /// Applies `--set`; gives the number of elements it matched. A matched element takes the
    /// value only where it declares the whole path (with or without a value), so a glob like
    /// `*.x` skips parts without `x`, and a mistyped path matches nothing.
    fn set(&mut self, system: &str, o: &Override) -> usize {
        let own = o.path.strip_prefix(system);
        let path = own.and_then(|p| p.strip_prefix('.')).unwrap_or(&o.path);
        let (first, rest) = path.split_once('.').unwrap_or((path, ""));
        let (value, unit) = match o.value.split_once('[') {
            Some((v, unit)) => (v.trim(), Some(unit.trim_end_matches(']').trim())),
            None => (o.value.as_str(), None),
        };
        let mut n = 0;
        for (name, f) in &mut self.parts.kids {
            n += usize::from(glob(first, name) && f.set(rest, value, unit));
        }
        for e in self.links.iter_mut().chain(&mut self.streams) {
            if glob(first, &e.name) && e.values.set(rest, value, unit) {
                let own = rest.split('.').fold(&mut e.own, |f, name| f.entry(name));
                own.value = Some((value.into(), unit.map(str::to_string)));
                n += 1;
            }
        }
        n
    }

    fn unread(&self, system: &str) -> Vec<String> {
        let mut out = Vec::new();
        let edges = self.links.iter().chain(&self.streams);
        let parts = self.parts.kids.iter();
        for (name, f) in parts.chain(edges.map(|e| (&e.name, &e.values))) {
            f.unused(&format!("{system}.{name}"), &mut out);
        }
        out
    }
}

impl Edge {
    fn of(
        ix: &Index,
        name: &Option<String>,
        [from, to]: [&Option<String>; 2],
        ty: &str,
        attributes: &[sysml_dsl::ir::AttributeUsage],
    ) -> Option<Self> {
        let own = ix.body_tree(attributes);
        let mut values = ix.def_tree(ty);
        values.overlay(&own);
        Some(Edge {
            name: name.clone().unwrap_or_default(),
            from: unescape_path(from.as_deref()?),
            to: unescape_path(to.as_deref()?),
            values,
            own,
        })
    }

    /// As a cable: `connect a.p to b.q`.
    fn read(&self, r: &mut Reader) -> Link {
        let end = |e: &str| match e.split_once('.') {
            Some((node, port)) => (node.to_string(), port.to_string()),
            None => (e.to_string(), String::new()),
        };
        let mut link: Link = r.object(&self.name, &self.values);
        (link.a, link.b) = (end(&self.from), end(&self.to));
        link
    }
}

/// The nodes, the time domains and everything else the system is made of. Parts of other types
/// are not the network's.
fn read_parts(system: &Feature, scoped: &Scoped, net: &mut Network, r: &mut Reader) {
    let mut parts: Vec<(&String, &Feature)> = system.kids.iter().collect();
    parts.sort_by_key(|(_, f)| f.order);
    let mut domains: Vec<GptpDomain> = Vec::new();
    for (name, f) in parts {
        let is = |base: &str| f.ty.as_deref().is_some_and(|t| (r.is_a)(t, base));
        if f.is_collection || !(f.is_part || is("Draft")) {
            continue;
        }
        if is("GptpDomain") {
            domains.push(read_domain(name, f, r));
        } else if is("SimulationConfig") {
            net.sim = r.object(name, f);
        } else if is("ControlLoop") {
            net.loops.push(r.object(name, f));
        } else if is("MipiChannel") {
            net.mipi_channels.push(r.object(name, f));
        } else if is("Pipeline") {
            net.pipelines.push(r.object(name, f));
        } else if is("SomeIpService") {
            net.services.push(r.object(name, f));
        } else if is("Environment") {
            net.environment = r.object(name, f);
        } else if is("Draft") {
            net.drafts.push(r.object(name, f));
        } else if let Some(device) = read_device(name, f, r) {
            let type_name = scoped.readable(f.ty.as_deref().unwrap_or(""));
            net.add_node(name, ImportedPart { type_name, device });
        }
    }
    // The main domain is the one with the lowest number.
    domains.sort_by_key(|d| d.profile.domain_number);
    let mut domains = domains.into_iter();
    if let Some(main) = domains.next() {
        net.gptp = main;
    }
    net.other_domains = domains.collect();
}

fn read_device(name: &str, f: &Feature, r: &mut Reader) -> Option<ImportedDevice> {
    let is = |base: &str| f.ty.as_deref().is_some_and(|t| (r.is_a)(t, base));
    Some(if is("Bridge") {
        ImportedDevice::Bridge(r.object(name, f))
    } else if is("NetworkedSensor") {
        ImportedDevice::Sensor(r.object(name, f))
    } else if is("ControlEcu") {
        ImportedDevice::Ecu(r.object(name, f))
    } else if is("Mcu") {
        ImportedDevice::Mcu(r.object(name, f))
    } else if is("Actuator") {
        ImportedDevice::Actuator(r.object(name, f))
    } else if is("EndStation") {
        ImportedDevice::Station(r.object(name, f))
    } else {
        return None;
    })
}

/// A time domain. Older models give one time step as `timeStep` and `timeStepAt`.
fn read_domain(name: &str, f: &Feature, r: &mut Reader) -> GptpDomain {
    let mut domain: GptpDomain = r.object(name, f);
    r.within(name, |r| {
        if let Some(by_s) = number(f, "timeStep", r) {
            let at_s = number(f, "timeStepAt", r).unwrap_or_default();
            domain.time_steps.push(TimeStep {
                at_s: Seconds(at_s),
                by_s: Seconds(by_s),
            });
        }
    });
    domain
}

/// The number `name` of `f` in base units, when it has one.
fn number(f: &Feature, name: &'static str, r: &mut Reader) -> Option<f64> {
    let d = sysml_dsl::ir::values::Decl {
        name,
        ..Default::default()
    };
    let mut v: Option<f64> = None;
    v.read(f, &d, &[], r);
    v
}

/// The streams. What a stream says of its release and packetization is said of its talker's: a
/// flow that gives only a phase has the talker's period.
fn read_streams(ix: &Index, all: &Elements, net: &mut Network, r: &mut Reader) {
    for e in &all.streams {
        let talker = e.from.split('.').next().unwrap_or_default();
        let talker = all.parts.kids.get(talker);
        let is_sensor = talker
            .and_then(|t| t.ty.as_deref())
            .is_some_and(|t| ix.is_a(t, "NetworkedSensor"));
        let mut values = e.values.clone();
        for (what, ty) in [
            ("release", "ReleaseSpec"),
            ("packetization", "PacketizationSpec"),
        ] {
            let given = talker.and_then(|t| t.get(what));
            values.kids.remove(what);
            let own = e.own.get(what);
            // A sensor's release is the stream's unless the stream says otherwise.
            if own.is_none() && (is_sensor || given.is_none()) {
                continue;
            }
            let mut merged = ix.def_tree(ty);
            [given, own]
                .into_iter()
                .flatten()
                .for_each(|f| merged.overlay(f));
            merged.optional = false;
            values.kids.insert(what.into(), merged);
        }
        let mut s: Stream = r.object(&e.name, &values);
        (s.talker, s.listener) = (e.from.clone(), e.to.clone());
        let own_size = s.bytes_per_frame.or(s.max_bytes_per_frame);
        if let (None, false, Some(t)) = (own_size, is_sensor, talker) {
            let rate = number(t, "avgDataRate", r);
            let fps = number(t, "frameRate", r).filter(|f| *f > 0.0);
            s.bytes_per_frame = rate.zip(fps).map(|(rate, fps)| rate / fps / 8.0).map(Bytes);
        }
        copy_used(&values, &e.values);
        net.streams.push(s);
    }
}

/// `values` was read in place of `original`.
fn copy_used(values: &Feature, original: &Feature) {
    original.used.set(original.used.get() | values.used.get());
    for (k, v) in &original.kids {
        if let Some(read) = values.kids.get(k) {
            copy_used(read, v);
        }
    }
}

fn allocate(allocations: &[(String, String)], net: &mut Network) {
    for (stream, link) in allocations {
        net.allocate(stream, &[link]);
    }
}

/// `satisfy R by x;` for the requirement templates the simulator judges.
fn read_requirements(ix: &Index, satisfies: &[SatisfyStmt], net: &mut Network, r: &mut Reader) {
    let outer = std::mem::replace(&mut r.path, "requirement".into());
    for s in satisfies {
        let Some(req) = ix.requirements.get(last(&s.requirement)) else {
            continue;
        };
        let Some(ty) = req.type_name.as_deref() else {
            continue;
        };
        let mut values = ix.def_tree(ty);
        values.overlay(&ix.body_tree(&req.attributes));
        let mut get = |name, or: f64| {
            r.within(&req.name, |r| {
                number(&values, name, r).unwrap_or_else(|| {
                    r.defaulted.push(format!("{}.{name} = {or}", r.path));
                    or
                })
            })
        };
        let kind = if ix.is_a(ty, "SyncAccuracy") {
            RequirementKind::SyncAccuracy {
                max_offset_s: Seconds(get("maxOffset", 1e-6)),
                settle_time_s: Seconds(get("settleTime", 0.0)),
            }
        } else if ix.is_a(ty, "StreamDeadline") {
            RequirementKind::StreamDeadline {
                max_loss_ratio: get("maxLossRatio", 0.0),
            }
        } else {
            continue;
        };
        let by = unescape_path(s.by.as_deref().unwrap_or_default());
        net.satisfy(&req.name, &by, kind);
    }
    r.path = outer;
}
