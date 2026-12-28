//! [`Network`] -> SysML.
//!
//! The inverse of [`Network::from_sysml`]: the vocabulary types write themselves, so whatever a
//! model can hold is written, or [`Network::to_sysml`] fails and names it. Reading the text back
//! gives a network with the same [`crate::spec::NetSpec`] (`tests/sysml_roundtrip.rs`).
//!
//! A node type of the user's own (`net_node!`) becomes a `part def` that specializes the
//! vocabulary's, with the values that all its nodes share; each node holds only what differs.
//! What a run measured (`live`, evidence) is not part of the model and is not written.

use std::collections::{BTreeMap, BTreeSet};

use sysml_dsl::ir::index::Index;
use sysml_dsl::ir::values::{Body, Decl, SysmlStruct, SysmlValue};
use sysml_dsl::ir::{
    AllocationUsage, AttributeUsage, ConnectionKind, ConnectionUsage, FlowUsage, Import, Model,
    Package, PackageMember, PartDef, PartUsage, RequirementUsage, SatisfyStmt,
};

use super::*;

impl Network {
    /// The network as SysML text that imports the library `SysmlStdNet`
    /// ([`crate::STD_NET_SYSML`]). Fails with every value that has no SysML form.
    pub fn to_sysml(&self) -> Result<String, String> {
        self.to_sysml_model().map(|m| sysml_emit::emit_model(&m))
    }

    /// [`Network::to_sysml`] before it becomes text.
    pub fn to_sysml_model(&self) -> Result<Model, String> {
        let mut w = Writer::default();
        let mut system = PartUsage {
            name: Some(self.name.clone()),
            ..PartUsage::default()
        };
        w.check_domains(self);
        let defs = w.nodes(&self.nodes, &mut system);
        for d in self.domains() {
            w.part(&mut system, &d.name, d);
        }
        system.connections = self.links.iter().map(|l| w.link(l)).collect();
        system.flows = self.streams.iter().map(|s| w.stream(s, self)).collect();
        for s in &self.streams {
            let allocate = |link: &String| AllocationUsage {
                from: s.name.clone(),
                to: link.clone(),
                ..AllocationUsage::default()
            };
            system.allocations.extend(s.allocated.iter().map(allocate));
        }
        w.parts(&mut system, &self.loops, |l| &l.name);
        w.parts(&mut system, &self.mipi_channels, |c| &c.name);
        w.parts(&mut system, &self.pipelines, |p| &p.name);
        w.parts(&mut system, &self.services, |s| &s.name);
        w.part_unless_default(&mut system, "sim", &self.sim);
        w.part_unless_default(&mut system, "environment", &self.environment);
        for (i, d) in self.drafts.iter().enumerate() {
            system
                .attributes
                .push(w.draft(&format!("draft{}", i + 1), d));
        }
        let requirements = w.requirements(&self.requirements, &mut system);
        if !w.problems.is_empty() {
            let all = w.problems.join("\n  ");
            return Err(format!("{}: no SysML form for\n  {all}", self.name));
        }
        let mut members: Vec<PackageMember> =
            defs.into_iter().map(PackageMember::PartDef).collect();
        members.push(PackageMember::PartUsage(system));
        members.extend(
            requirements
                .into_iter()
                .map(PackageMember::RequirementUsage),
        );
        let model = Model::new(vec![Package {
            name: format!("{}Model", pascal(&self.name)),
            doc: Some(format!("The network `{}`, written from Rust.", self.name)),
            imports: ["SysmlStdNet", "ScalarValues", "SI"]
                .map(Import::private_star)
                .into(),
            members,
            ..Package::default()
        }]);
        reads_back(&model)?;
        Ok(Model {
            checked: self.checked,
            ..model
        })
    }
}

/// What the reader would drop with a warning has no SysML form either. The library is the Rust
/// vocabulary itself: the hand-written rest is text, and the parser would double the web page.
fn reads_back(model: &Model) -> Result<(), String> {
    let mut all = model.clone();
    all.packages
        .insert(0, super::net_vocabulary::sysml_package());
    let read = Network::from_sysml(&all, &Default::default())?;
    match read.warnings.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "no SysML form for\n  {}",
            read.warnings.join("\n  ")
        )),
    }
}

/// `baseline8` -> `Baseline8`
fn pascal(name: &str) -> String {
    let words = name.split(|c: char| !c.is_alphanumeric());
    words
        .map(|w| {
            let mut c = w.chars();
            let first = c.next().map(|f| f.to_uppercase().to_string());
            first.unwrap_or_default() + c.as_str()
        })
        .collect()
}

#[derive(Default)]
struct Writer {
    problems: Vec<String>,
    /// The names of the system's parts so far.
    parts: BTreeSet<String>,
}

/// A requirement's limit: attribute, value and unit.
type Bound = (&'static str, f64, Option<&'static str>);

impl Writer {
    fn problem(&mut self, what: &str, why: &str) {
        self.problems.push(format!("{what}: {why}"));
    }

    fn keep(&mut self, of: &str, problems: Vec<String>) {
        let named = problems.into_iter().map(|p| format!("{of}.{p}"));
        self.problems.extend(named);
    }

    /// A path in SysML is names joined by dots, so a name cannot hold one.
    fn check_name(&mut self, name: &str) {
        if name.contains(['.', '\'']) {
            self.problem(name, "a name with a dot or a quote cannot be referred to");
        }
    }

    /// SysML has no main domain; the reader takes the one with the lowest number.
    fn check_domains(&mut self, net: &Network) {
        let main = net.gptp.profile.domain_number;
        let numbers: Vec<u8> = net.domains().map(|d| d.profile.domain_number).collect();
        if numbers.iter().any(|n| *n < main) || !numbers.windows(2).all(|p| p[0] <= p[1]) {
            self.problem(
                &net.gptp.name,
                "the main gPTP domain must have the lowest domainNumber, and the others follow in order",
            );
        }
    }

    /// The values of `v` that are not the vocabulary's defaults.
    fn body<T: SysmlStruct>(&mut self, name: &str, v: &T) -> Body {
        let mut body = Body::default();
        v.write_features(&T::default(), &mut body);
        self.keep(name, std::mem::take(&mut body.problems));
        body
    }

    fn usage(&mut self, name: &str, ty: &str, body: Body) -> PartUsage {
        self.check_name(name);
        if !self.parts.insert(name.to_string()) {
            self.problem(name, "two parts of the system have this name");
        }
        let mut part = PartUsage {
            name: Some(name.into()),
            type_names: vec![ty.into()],
            ..PartUsage::default()
        };
        body.extend_part(&mut part);
        part
    }

    fn part<T: SysmlStruct>(&mut self, system: &mut PartUsage, name: &str, v: &T) {
        let body = self.body(name, v);
        let part = self.usage(name, T::TYPE, body);
        system.nested_parts.push(part);
    }

    fn parts<T: SysmlStruct>(
        &mut self,
        system: &mut PartUsage,
        all: &[T],
        name: impl Fn(&T) -> &String,
    ) {
        for v in all {
            self.part(system, name(v), v);
        }
    }

    fn part_unless_default<T: SysmlStruct>(&mut self, system: &mut PartUsage, name: &str, v: &T) {
        if *v != T::default() {
            // The name is ours, so it gives way to one of the model's.
            let mut own = name.to_string();
            while self.parts.contains(&own) {
                own.push('_');
            }
            self.part(system, &own, v);
        }
    }

    /// The nodes, and the definitions of the types that are not the vocabulary's.
    fn nodes(&mut self, nodes: &[NodeEntry], system: &mut PartUsage) -> Vec<PartDef> {
        let mut types: BTreeMap<&str, (&'static str, bool, Vec<usize>)> = BTreeMap::new();
        let mut bodies: Vec<Body> = Vec::new();
        for (i, n) in nodes.iter().enumerate() {
            let (base, body) = self.device(n);
            bodies.push(body);
            let ty = n.part.type_name();
            let of = types
                .entry(ty)
                .or_insert_with(|| (base, n.part.has_laws(), Vec::new()));
            if of.0 != base {
                self.problem(&n.name, &format!("`{ty}` is both a {base} and a {}", of.0));
            }
            of.2.push(i);
        }
        let package = super::net_vocabulary::sysml_package();
        let library = Model::new(vec![package]);
        let library = Index::new(&library);
        let mut defs = Vec::new();
        for (ty, (base, laws, members)) in types {
            if ty == base {
                continue;
            }
            let rest = crate::library::REST.contains(&format!(" def {ty} "));
            if rest || library.defs.contains_key(ty) {
                let node = &nodes[members[0]].name;
                self.problem(
                    node,
                    &format!("its type `{ty}` is another one in the library"),
                );
            }
            let mut def = PartDef {
                name: ty.into(),
                specializes: vec![base.into()],
                doc: laws.then(|| {
                    format!("The Rust type `{ty}` adds laws of its own, which only Rust can run.")
                }),
                ..PartDef::default()
            };
            shared(&mut bodies, &members).extend_part_def(&mut def);
            defs.push(def);
        }
        for (n, body) in nodes.iter().zip(bodies) {
            let part = self.usage(&n.name, n.part.type_name(), body);
            system.nested_parts.push(part);
        }
        defs
    }

    /// The vocabulary type of a node, and the node's values.
    fn device(&mut self, n: &NodeEntry) -> (&'static str, Body) {
        fn of<T: SysmlStruct>(w: &mut Writer, name: &str, v: &T) -> (&'static str, Body) {
            (T::TYPE, w.body(name, v))
        }
        match n.part.device() {
            DeviceRef::Bridge(d) => of(self, &n.name, d),
            DeviceRef::Sensor(d) => of(self, &n.name, d),
            DeviceRef::Ecu(d) => of(self, &n.name, d),
            DeviceRef::Mcu(d) => of(self, &n.name, d),
            DeviceRef::Actuator(d) => of(self, &n.name, d),
            DeviceRef::Station(d) => of(self, &n.name, d),
        }
    }

    fn link(&mut self, l: &Link) -> ConnectionUsage {
        self.check_name(&l.name);
        let end = |(node, port): &(String, String)| match port.is_empty() {
            true => node.clone(),
            false => format!("{node}.{port}"),
        };
        let body = self.body(&l.name, l);
        ConnectionUsage {
            kind: ConnectionKind::Interface,
            name: Some(l.name.clone()).filter(|n| !n.is_empty()),
            type_name: Some(<Link as SysmlStruct>::TYPE.into()),
            from: Some(end(&l.a)),
            to: Some(end(&l.b)),
            attributes: self.attributes(&l.name, body),
            ..ConnectionUsage::default()
        }
    }

    /// A connection and a flow hold attributes only.
    fn attributes(&mut self, of: &str, body: Body) -> Vec<AttributeUsage> {
        if !body.parts.is_empty() || !body.ports.is_empty() {
            self.problem(of, "it can only hold attributes");
        }
        body.attributes
    }

    /// A stream says how it differs from its talker, as the reader takes it.
    fn stream(&mut self, s: &Stream, net: &Network) -> FlowUsage {
        self.check_name(&s.name);
        let talker = net.node(s.talker.split('.').next().unwrap_or_default());
        let mut base = Stream::default();
        let mut own = s.clone();
        if let Some(DeviceRef::Sensor(t)) = talker.map(|t| t.device()) {
            base.release = Some(t.release.clone());
            base.packetization = Some(t.packetization.clone());
            own.release = own.release.or_else(|| base.release.clone());
            own.packetization = own.packetization.or_else(|| base.packetization.clone());
        }
        let mut body = Body::default();
        own.write_features(&base, &mut body);
        self.keep(&s.name, std::mem::take(&mut body.problems));
        // Where a node has several ports, a stream without one leaves the choice to the routes.
        let end = |e: &str| {
            let ports = net.node(e).map(|n| n.device().ports_and_clock().0);
            Some(match ports.as_deref() {
                Some([only]) => format!("{e}.{}", only.name),
                _ => e.to_string(),
            })
        };
        FlowUsage {
            name: Some(s.name.clone()).filter(|n| !n.is_empty()),
            item_type: Some("UdpDatagram".into()),
            from: end(&s.talker),
            to: end(&s.listener),
            metadata: vec!["stream".into()],
            attributes: self.attributes(&s.name, body),
            ..FlowUsage::default()
        }
    }

    fn draft(&mut self, name: &str, d: &Draft) -> AttributeUsage {
        let body = self.body(name, d);
        AttributeUsage {
            name: Some(name.into()),
            type_name: Some(<Draft as SysmlStruct>::TYPE.into()),
            nested_attributes: self.attributes(name, body),
            ..AttributeUsage::default()
        }
    }

    /// The requirement usages; the system satisfies them.
    fn requirements(
        &mut self,
        requirements: &[Requirement],
        system: &mut PartUsage,
    ) -> Vec<RequirementUsage> {
        let mut out: Vec<RequirementUsage> = Vec::new();
        for r in requirements {
            let (ty, values): (&str, Vec<Bound>) = match r.kind {
                RequirementKind::SyncAccuracy {
                    max_offset_s,
                    settle_time_s,
                } => (
                    "SyncAccuracy",
                    vec![
                        ("maxOffset", max_offset_s.0, Some("s")),
                        ("settleTime", settle_time_s.0, Some("s")),
                    ],
                ),
                RequirementKind::StreamDeadline { max_loss_ratio } => (
                    "StreamDeadline",
                    vec![("maxLossRatio", max_loss_ratio, None)],
                ),
            };
            let mut body = Body::default();
            for (name, value, unit) in values {
                let d = Decl {
                    name,
                    unit,
                    ..Decl::default()
                };
                value.write(None, &d, &mut body);
            }
            self.keep(&r.id, std::mem::take(&mut body.problems));
            let usage = RequirementUsage {
                name: r.id.clone(),
                type_name: Some(ty.into()),
                attributes: body.attributes,
                ..RequirementUsage::default()
            };
            match out.iter().find(|u| u.name == r.id) {
                None => out.push(usage),
                Some(same) if *same == usage => {}
                Some(_) => self.problem(&r.id, "two different requirements have this name"),
            }
            system.satisfies.push(SatisfyStmt {
                requirement: r.id.clone(),
                by: Some(r.by.clone()).filter(|b| !b.is_empty()),
                ..SatisfyStmt::default()
            });
        }
        out
    }
}

/// Takes the features that all of `members` have out of their bodies.
fn shared(bodies: &mut [Body], members: &[usize]) -> Body {
    fn common<T: Clone + PartialEq>(
        bodies: &mut [Body],
        members: &[usize],
        of: fn(&mut Body) -> &mut Vec<T>,
    ) -> Vec<T> {
        let mut all = of(&mut bodies[members[0]]).clone();
        for &m in members {
            all.retain(|x| of(&mut bodies[m]).contains(x));
        }
        for &m in members {
            of(&mut bodies[m]).retain(|x| !all.contains(x));
        }
        all
    }
    Body {
        attributes: common(bodies, members, |b| &mut b.attributes),
        parts: common(bodies, members, |b| &mut b.parts),
        ports: common(bodies, members, |b| &mut b.ports),
        problems: Vec::new(),
    }
}
