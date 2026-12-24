//! Elaboration: lifted SysML IR -> [`NetSpec`].
//!
//! Each feature of the system part is resolved into a value tree. The tree is built from the
//! definition's specialization chain (base first), then the feature's typed definition, then
//! the redefinitions written on the usage. `default` and bound values are treated alike: the
//! most specific one wins. Values the simulator cannot interpret go to `NetSpec::warnings`
//! and are never dropped silently.

use std::collections::{BTreeMap, HashMap};

use sysml_ir::{
    AttributeUsage, ConnectionUsage, FlowUsage, Model, PackageMember, PartDef, PartUsage,
    PortUsage, RequirementUsage,
};

use crate::net::{
    Bridge, ClockServo, Egress, EthPort, GptpDomain, GptpProfile, HostStack, ManagementEvent,
    ManagementEventKind, Nic, PortClock, PtpClock, ShaperKind, SwitchManagement, TimeSource,
    TimeStep, UnknownMulticast,
};
use crate::spec::*;

/// One resolved feature: its value (raw text and unit), its type, and its sub-features.
#[derive(Debug, Clone, Default)]
pub struct Feat {
    pub value: Option<(String, Option<String>)>,
    pub ty: Option<String>,
    pub is_port: bool,
    pub is_part: bool,
    pub is_collection: bool,
    pub kids: BTreeMap<String, Feat>,
}

impl Feat {
    fn overlay(&mut self, other: &Feat) {
        if other.value.is_some() {
            self.value = other.value.clone();
        }
        if other.ty.is_some() {
            self.ty = other.ty.clone();
        }
        self.is_port |= other.is_port;
        self.is_part |= other.is_part;
        self.is_collection |= other.is_collection;
        for (k, v) in &other.kids {
            self.kids.entry(k.clone()).or_default().overlay(v);
        }
    }

    pub fn get(&self, path: &str) -> Option<&Feat> {
        let mut cur = self;
        for seg in path.split('.') {
            cur = cur.kids.get(seg)?;
        }
        Some(cur)
    }

    fn get_mut(&mut self, path: &str) -> Option<&mut Feat> {
        let mut cur = self;
        for seg in path.split('.') {
            cur = cur.kids.get_mut(seg)?;
        }
        Some(cur)
    }

    pub fn raw(&self, path: &str) -> Option<&str> {
        self.get(path)?.value.as_ref().map(|(v, _)| v.as_str())
    }
}

enum DefRef<'a> {
    Part(&'a PartDef),
    Attrs(&'a [AttributeUsage], &'a [String]),
}

/// Definition index over every package (simple names; the last `::` segment).
pub struct Index<'a> {
    defs: HashMap<String, DefRef<'a>>,
    requirements: HashMap<String, &'a RequirementUsage>,
    req_defs: HashMap<String, Vec<String>>,
    pub system_parts: Vec<&'a PartUsage>,
}

fn simple(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name).trim()
}

impl<'a> Index<'a> {
    pub fn new(model: &'a Model) -> Self {
        let mut ix = Index {
            defs: HashMap::new(),
            requirements: HashMap::new(),
            req_defs: HashMap::new(),
            system_parts: Vec::new(),
        };
        for p in &model.packages {
            ix.add_members(&p.members);
        }
        ix
    }

    fn add_members(&mut self, members: &'a [PackageMember]) {
        for m in members {
            match m {
                PackageMember::Package(p) => self.add_members(&p.members),
                PackageMember::PartDef(d) => {
                    self.defs.insert(d.name.clone(), DefRef::Part(d));
                }
                PackageMember::AttributeDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                }
                PackageMember::PortDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                }
                PackageMember::InterfaceDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                }
                PackageMember::FlowDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                }
                PackageMember::RequirementDef(d) => {
                    self.defs
                        .insert(d.name.clone(), DefRef::Attrs(&d.attributes, &d.specializes));
                    self.req_defs.insert(d.name.clone(), d.specializes.clone());
                }
                PackageMember::RequirementUsage(r) => {
                    self.requirements.insert(r.name.clone(), r);
                }
                PackageMember::PartUsage(u) => self.system_parts.push(u),
                _ => {}
            }
        }
    }

    fn specializes(&self, name: &str) -> Vec<String> {
        match self.defs.get(simple(name)) {
            Some(DefRef::Part(d)) => d.specializes.clone(),
            Some(DefRef::Attrs(_, s)) => s.to_vec(),
            None => Vec::new(),
        }
    }

    /// True when `ty` is `base` or specializes it (transitively).
    pub fn is_a(&self, ty: &str, base: &str) -> bool {
        let mut stack = vec![simple(ty).to_string()];
        let mut seen = 0;
        while let Some(t) = stack.pop() {
            if t == base {
                return true;
            }
            seen += 1;
            if seen > 64 {
                break;
            }
            for s in self.specializes(&t) {
                stack.push(simple(&s).to_string());
            }
        }
        false
    }

    /// Value tree of a definition, specializations first.
    pub fn def_tree(&self, name: &str) -> Feat {
        self.def_tree_depth(name, 0)
    }

    fn def_tree_depth(&self, name: &str, depth: usize) -> Feat {
        let mut t = Feat::default();
        if depth > 32 {
            return t;
        }
        let Some(d) = self.defs.get(simple(name)) else {
            return t;
        };
        match d {
            DefRef::Part(pd) => {
                for s in &pd.specializes {
                    t.overlay(&self.def_tree_depth(s, depth + 1));
                }
                for a in &pd.attributes {
                    self.apply_attr(&mut t, a, depth);
                }
                for pu in &pd.parts {
                    self.apply_part(&mut t, pu, depth);
                }
                for p in &pd.ports {
                    self.apply_port(&mut t, p, depth);
                }
            }
            DefRef::Attrs(attrs, specs) => {
                for s in specs.iter() {
                    t.overlay(&self.def_tree_depth(s, depth + 1));
                }
                for a in attrs.iter() {
                    self.apply_attr(&mut t, a, depth);
                }
            }
        }
        t.ty = Some(simple(name).to_string());
        t
    }

    fn apply_attr(&self, t: &mut Feat, a: &AttributeUsage, depth: usize) {
        let Some(key) = a
            .name
            .clone()
            .or_else(|| a.redefines.first().map(|r| simple(r).to_string()))
        else {
            return;
        };
        let node = t.kids.entry(key).or_default();
        if let Some(ty) = &a.type_name {
            if node.ty.as_deref() != Some(simple(ty)) {
                let base = self.def_tree_depth(ty, depth + 1);
                node.overlay(&base);
            }
        }
        if let Some(sub) = a.subsets.first() {
            if let Some(src) = t.kids.get(simple(sub)).cloned() {
                let node = t.kids.get_mut(a.name.as_deref().unwrap_or("")).unwrap();
                let mut merged = src;
                merged.overlay(node);
                *node = merged;
            }
        }
        let key = a
            .name
            .clone()
            .or_else(|| a.redefines.first().map(|r| simple(r).to_string()))
            .unwrap();
        let node = t.kids.get_mut(&key).unwrap();
        if let Some(v) = &a.value {
            node.value = Some((v.clone(), a.unit.clone()));
        }
        if a.multiplicity.as_ref().is_some_and(|m| m.upper != "1") {
            node.is_collection = true;
        }
        for n in &a.nested_attributes {
            self.apply_attr(node, n, depth);
        }
    }

    fn apply_part(&self, t: &mut Feat, pu: &PartUsage, depth: usize) {
        let Some(key) = pu
            .name
            .clone()
            .or_else(|| pu.redefines.first().map(|r| simple(r).to_string()))
        else {
            return;
        };
        let mut node = t.kids.remove(&key).unwrap_or_default();
        if let Some(ty) = pu.type_names.first() {
            let mut base = self.def_tree_depth(ty, depth + 1);
            base.overlay(&node);
            base.ty = Some(simple(ty).to_string());
            node = base;
        }
        node.is_part = !pu.is_ref || node.is_part;
        if pu.multiplicity.as_ref().is_some_and(|m| m.upper != "1") {
            node.is_collection = true;
        }
        if let Some(v) = &pu.default_value {
            node.value = Some((v.clone(), None));
        }
        for a in &pu.attributes {
            self.apply_attr(&mut node, a, depth);
        }
        for p in &pu.nested_parts {
            self.apply_part(&mut node, p, depth);
        }
        for p in &pu.ports {
            self.apply_port(&mut node, p, depth);
        }
        t.kids.insert(key, node);
    }

    fn apply_port(&self, t: &mut Feat, p: &PortUsage, depth: usize) {
        let key = if p.name.is_empty() {
            match p.redefines.first() {
                Some(r) => simple(r).to_string(),
                None => return,
            }
        } else {
            p.name.clone()
        };
        let mut node = t.kids.remove(&key).unwrap_or_default();
        if let Some(sub) = p.subsets.first() {
            if let Some(src) = t.kids.get(simple(sub)) {
                let mut merged = src.clone();
                merged.is_collection = false;
                merged.overlay(&node);
                node = merged;
            }
        }
        if !p.type_name.is_empty() {
            let mut base = self.def_tree_depth(&p.type_name, depth + 1);
            base.overlay(&node);
            node = base;
        }
        node.is_port = true;
        if p.multiplicity.as_ref().is_some_and(|m| m.upper != "1") {
            node.is_collection = true;
        }
        for a in &p.attributes {
            self.apply_attr(&mut node, a, depth);
        }
        t.kids.insert(key, node);
    }

    /// Value tree of a usage-level feature list (body attributes only, no definition defaults).
    fn body_tree(&self, attrs: &[AttributeUsage]) -> Feat {
        let mut t = Feat::default();
        for a in attrs {
            self.apply_attr(&mut t, a, 0);
        }
        t
    }
}

// ------------------------------------------------------------------------------------------
// value parsing
// ------------------------------------------------------------------------------------------

/// Unit factor to SI (seconds, Hz, bit/s, bytes). `None` for an unknown unit.
pub fn unit_factor(unit: &str) -> Option<f64> {
    let u: String = unit.chars().filter(|c| !c.is_whitespace()).collect();
    Some(match u.as_str() {
        "" => 1.0,
        "s" => 1.0,
        "ms" => 1e-3,
        "us" | "μs" | "µs" => 1e-6,
        "ns" => 1e-9,
        "min" => 60.0,
        "Hz" => 1.0,
        "kHz" => 1e3,
        "MHz" => 1e6,
        "bit/s" => 1.0,
        "kbit/s" => 1e3,
        "Mbit/s" => 1e6,
        "Gbit/s" => 1e9,
        "B/s" => 8.0,
        "B" | "byte" => 1.0,
        "kB" => 1e3,
        "KiB" => 1024.0,
        "MB" => 1e6,
        "MiB" => 1_048_576.0,
        "bit" => 0.125,
        _ => return None,
    })
}

/// Parse `"1.0E9"` with unit `"bit / s"`, or a CLI value like `"2 [ms]"`.
pub fn parse_quantity(value: &str, unit: Option<&str>) -> Result<f64, String> {
    let (num, unit_txt) = match value.find('[') {
        Some(i) => (
            value[..i].trim(),
            Some(value[i + 1..].trim_end_matches(']').trim().to_string()),
        ),
        None => (value.trim(), unit.map(str::to_string)),
    };
    let x: f64 = num
        .parse()
        .map_err(|_| format!("not a number: `{value}`"))?;
    let f = match &unit_txt {
        Some(u) => unit_factor(u).ok_or_else(|| format!("unknown unit `{u}` in `{value}`"))?,
        None => 1.0,
    };
    Ok(x * f)
}

/// `TxPattern::paced` -> `paced`.
pub fn enum_literal(v: &str) -> &str {
    simple(v)
}

struct Reader<'w> {
    warnings: &'w mut Vec<String>,
    /// Values the code supplied because neither the model nor the library gave one.
    defaulted: Vec<String>,
}

impl Reader<'_> {
    fn f64(&mut self, t: &Feat, path: &str, ctx: &str) -> Option<f64> {
        let f = t.get(path)?;
        let (v, u) = f.value.as_ref()?;
        match parse_quantity(v, u.as_deref()) {
            Ok(x) => Some(x),
            Err(e) => {
                self.warnings.push(format!("{ctx}.{path}: {e}"));
                None
            }
        }
    }
    fn f64_or(&mut self, t: &Feat, path: &str, ctx: &str, dflt: f64) -> f64 {
        self.f64(t, path, ctx).unwrap_or_else(|| {
            self.defaulted.push(format!("{ctx}.{path} = {dflt}"));
            dflt
        })
    }
    fn lit<'t>(&mut self, t: &'t Feat, path: &str) -> Option<&'t str> {
        t.raw(path).map(enum_literal)
    }
    fn bool_or(&mut self, t: &Feat, path: &str, ctx: &str, dflt: bool) -> bool {
        match t.raw(path) {
            Some("true") => true,
            Some("false") => false,
            _ => {
                self.defaulted.push(format!("{ctx}.{path} = {dflt}"));
                dflt
            }
        }
    }
    fn dist(&mut self, t: &Feat, path: &str, ctx: &str) -> Dist {
        let Some(d) = t.get(path) else {
            self.defaulted.push(format!("{ctx}.{path} = fixed 0"));
            return Dist::default();
        };
        let kind = match d.raw("kind").map(enum_literal) {
            Some("uniform") => DistKind::Uniform,
            Some("normal") => DistKind::Normal,
            Some("exponential") => DistKind::Exponential,
            Some("empirical") => {
                self.warnings.push(format!(
                    "{ctx}.{path}: empirical distributions are not simulated yet; using the mean"
                ));
                DistKind::Fixed
            }
            _ => DistKind::Fixed,
        };
        let c = format!("{ctx}.{path}");
        Dist {
            kind,
            mean: self.f64_or(d, "mean", &c, 0.0),
            spread: self.f64_or(d, "spread", &c, 0.0),
            bound: self.f64_or(d, "bound", &c, 0.0),
        }
    }
}

// ------------------------------------------------------------------------------------------
// overrides (`--set path=value`)
// ------------------------------------------------------------------------------------------

/// One `--set` override: `path` relative to the system part (a leading `<system>.` is
/// stripped); the first segment may be a glob (`*`, `sw*`).
#[derive(Debug, Clone)]
pub struct Override {
    pub path: String,
    pub value: String,
}

impl std::str::FromStr for Override {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let (p, v) = s
            .split_once('=')
            .ok_or_else(|| format!("--set expects path=value, got `{s}`"))?;
        Ok(Override {
            path: p.trim().to_string(),
            value: v.trim().to_string(),
        })
    }
}

fn glob(pat: &str, s: &str) -> bool {
    match pat.find('*') {
        None => pat == s,
        Some(i) => {
            let (pre, post) = (&pat[..i], &pat[i + 1..]);
            s.len() >= pre.len() + post.len() && s.starts_with(pre) && s.ends_with(post)
        }
    }
}

fn apply_override(root: &mut Feat, system: &str, o: &Override) -> Result<usize, String> {
    let path = o
        .path
        .strip_prefix(&format!("{system}."))
        .unwrap_or(&o.path);
    let (first, rest) = match path.split_once('.') {
        Some((f, r)) => (f, Some(r)),
        None => (path, None),
    };
    let (value, unit) = match o.value.find('[') {
        Some(i) => (
            o.value[..i].trim().to_string(),
            Some(o.value[i + 1..].trim_end_matches(']').trim().to_string()),
        ),
        None => (o.value.clone(), None),
    };
    let mut n = 0;
    let keys: Vec<String> = root
        .kids
        .keys()
        .filter(|k| glob(first, k))
        .cloned()
        .collect();
    // A matched part takes the value only where it declares the whole path (with or without a
    // value), so a glob like `*.x` skips parts without `x`, and a mistyped path, which no part
    // declares, is an error rather than a new attribute nobody reads.
    for k in keys {
        let kid = root.kids.get_mut(&k).unwrap();
        let target = match rest {
            Some(r) => kid.get_mut(r),
            None => Some(kid),
        };
        if let Some(t) = target {
            t.value = Some((value.clone(), unit.clone()));
            n += 1;
        }
    }
    if n == 0 {
        return Err(format!("--set {}: no feature matches", o.path));
    }
    Ok(n)
}

// ------------------------------------------------------------------------------------------
// elaboration
// ------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct ElaborateOptions {
    /// Name of the system part usage; default: the unique top-level part containing a GptpDomain.
    pub root: Option<String>,
    pub overrides: Vec<Override>,
}

/// PCP -> queue map from `(q0,...,q7)`. Warns (named `what`) and gives `None` if malformed.
fn parse_pcp_to_queue(r: &mut Reader, v: &str, what: &str) -> Option<[u8; 8]> {
    let items: Vec<u8> = v
        .trim_matches(|c| c == '(' || c == ')')
        .split(',')
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    if items.len() == 8 && items.iter().all(|q| *q < 8) {
        let mut map = [0; 8];
        map.copy_from_slice(&items);
        Some(map)
    } else {
        r.warnings
            .push(format!("{what}: expected 8 queue numbers 0..7, got `{v}`"));
        None
    }
}

/// Bridge-wide egress settings of a node (`egress.*`). They apply to every port of the node,
/// because the model has no per-port egress binding yet.
#[derive(Default)]
struct EgressCfg {
    pcp_to_queue: Option<[u8; 8]>,
    queue_capacity_b: Option<f64>,
}

fn egress_cfg(r: &mut Reader, node: &Feat, ctx: &str) -> EgressCfg {
    let Some(e) = node.get("egress") else {
        return EgressCfg::default();
    };
    let ex = format!("{ctx}.egress");
    EgressCfg {
        pcp_to_queue: e
            .raw("pcpToQueue")
            .and_then(|v| parse_pcp_to_queue(r, v, &format!("{ex}.pcpToQueue"))),
        // The capacity is per queue and uniform over the node's queues; absent = unlimited.
        queue_capacity_b: r.f64(e, "queues.capacity", &ex),
    }
}

fn port_spec(r: &mut Reader, name: &str, t: &Feat, egress: &EgressCfg, ctx: &str) -> PortSpec {
    let c = format!("{ctx}.{name}");
    // The port's own pcpToQueue is a fallback for models without an egress setting.
    let pcp_to_queue = egress
        .pcp_to_queue
        .or_else(|| {
            t.raw("pcpToQueue")
                .and_then(|v| parse_pcp_to_queue(r, v, &format!("{c}.pcpToQueue")))
        })
        .unwrap_or([0, 1, 2, 3, 4, 5, 6, 7]);
    let port = EthPort {
        name: name.to_string(),
        link_speed_bps: r.f64_or(t, "linkSpeed", &c, 1.0e9),
        phy_tx_latency_s: r.f64_or(t, "phyTxLatency", &c, 0.0),
        phy_rx_latency_s: r.f64_or(t, "phyRxLatency", &c, 0.0),
        pcp_to_queue: Some(pcp_to_queue),
        mac: unquoted(t, "macAddress").and_then(|v| match crate::check::parse_mac(&v) {
            Some(m) => Some(m),
            None => {
                r.warnings.push(format!(
                    "{c}.macAddress: `{v}` is not a MAC address; derived instead"
                ));
                None
            }
        }),
        ip: unquoted(t, "ipAddress").and_then(|v| match v.parse() {
            Ok(a) => Some(a),
            Err(_) => {
                r.warnings.push(format!(
                    "{c}.ipAddress: `{v}` is not an IP address; derived instead"
                ));
                None
            }
        }),
        prefix_len: r
            .f64(t, "prefixLength", &c)
            .map(|v| v.clamp(0.0, 128.0) as u8),
        vlans: vlans(r, t, &c),
        allow: allows(r, t, &c),
        ..EthPort::default()
    };
    PortSpec {
        port,
        queue_capacity_b: [egress.queue_capacity_b; 8],
        cell_size_b: None,
        max_frames: None,
    }
}

/// A string attribute without its quotes.
fn unquoted(t: &Feat, path: &str) -> Option<String> {
    let v = t.raw(path)?.trim().trim_matches('"').trim();
    (!v.is_empty()).then(|| v.to_string())
}

/// The items of a SysML list value `(a, "b, c")`: split on commas outside quotes, unquoted.
fn list_items(raw: &str) -> Vec<String> {
    let v = raw.trim();
    let v = v
        .strip_prefix('(')
        .and_then(|x| x.strip_suffix(')'))
        .unwrap_or(v);
    let (mut items, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    for ch in v.chars() {
        match ch {
            '"' => quoted = !quoted,
            ',' if !quoted => items.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    items.push(cur);
    items
        .into_iter()
        .map(|i| i.trim().to_string())
        .filter(|i| !i.is_empty())
        .collect()
}

/// `vlans`, else `(nativeVlan)`.
fn vlans(r: &mut Reader, t: &Feat, c: &str) -> Vec<u16> {
    let mut out = Vec::new();
    for item in t.raw("vlans").map(list_items).unwrap_or_default() {
        match item.parse::<u16>() {
            Ok(v) if (1..=4094).contains(&v) => out.push(v),
            _ => r.warnings.push(format!(
                "{c}.vlans: `{item}` is not a VLAN ID (1..4094); ignored"
            )),
        }
    }
    if out.is_empty() {
        out.push(r.f64_or(t, "nativeVlan", c, 1.0).clamp(1.0, 4094.0) as u16);
    }
    out
}

/// `allow = ("mac_clash: reason", ...)`. A reason is required: an allow without one is ignored.
fn allows(r: &mut Reader, t: &Feat, c: &str) -> Vec<Allow> {
    t.raw("allow")
        .map(list_items)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| parse_allow(&item, &format!("{c}.allow"), r.warnings))
        .collect()
}

pub(crate) fn parse_allow(item: &str, ctx: &str, warnings: &mut Vec<String>) -> Option<Allow> {
    let (check, reason) = item.split_once(':').unwrap_or((item, ""));
    let (check, reason) = (check.trim(), reason.trim());
    if !crate::check::CHECKS.contains(&check) {
        warnings.push(format!(
            "{ctx}: `{check}` is not a configuration check ({}); ignored",
            crate::check::CHECKS.join(", ")
        ));
        return None;
    }
    if reason.is_empty() {
        warnings.push(format!(
            "{ctx}: `{check}` is allowed without a reason (`{check}: <why>`); ignored"
        ));
        return None;
    }
    Some(Allow {
        check: check.to_string(),
        reason: reason.to_string(),
    })
}

fn clock_spec(r: &mut Reader, t: &Feat, ctx: &str) -> PtpClock {
    let empty = Feat::default();
    clock_values(r, t.get("clock").unwrap_or(&empty), format!("{ctx}.clock"))
}

/// An end station's further clocks: its parts of type `PtpClock`, each tied to a port.
fn port_clocks(r: &mut Reader, ix: &Index, node: &Feat, ctx: &str) -> Vec<PortClock> {
    node.kids
        .iter()
        .filter(|(name, f)| {
            *name != "clock" && f.is_part && f.ty.as_deref().is_some_and(|t| ix.is_a(t, "PtpClock"))
        })
        .map(|(name, f)| PortClock {
            name: name.clone(),
            port: unquoted(f, "ethPort").unwrap_or_default(),
            clock: clock_values(r, f, format!("{ctx}.{name}")),
        })
        .collect()
}

/// A bridge's part of type `SwitchManagement`, if it has one.
fn switch_management(
    r: &mut Reader,
    ix: &Index,
    node: &Feat,
    ctx: &str,
) -> Option<SwitchManagement> {
    let parts_of = |f: &'_ Feat, def: &str| -> Vec<String> {
        let mut names: Vec<String> = f
            .kids
            .iter()
            .filter(|(_, k)| k.is_part && k.ty.as_deref().is_some_and(|t| ix.is_a(t, def)))
            .map(|(name, _)| name.clone())
            .collect();
        names.sort();
        names
    };
    let found = parts_of(node, "SwitchManagement");
    let name = found.first()?;
    if found.len() > 1 {
        r.warnings.push(format!(
            "{ctx}: more than one SwitchManagement part ({}); using `{name}`",
            found.join(", ")
        ));
    }
    let m = node.get(name)?;
    let cx = format!("{ctx}.{name}");
    let d = SwitchManagement::default();
    let mut events: Vec<ManagementEvent> = Vec::new();
    for event in parts_of(m, "ManagementEvent") {
        let Some(e) = m.get(&event) else { continue };
        let ex = format!("{cx}.{event}");
        let de = ManagementEvent::default();
        let kind = r.lit(e, "kind").map(str::to_string);
        events.push(ManagementEvent {
            kind: kind
                .as_deref()
                .and_then(ManagementEventKind::parse)
                .unwrap_or_else(|| {
                    r.warnings.push(format!(
                        "{ex}.kind: {kind:?} is not a ManagementEventKind; using settingsUpdate"
                    ));
                    ManagementEventKind::SettingsUpdate
                }),
            at_s: r.f64_or(e, "atTime", &ex, de.at_s),
            table_writes: r.f64_or(e, "tableWrites", &ex, 0.0) as u32,
            save: r.bool_or(e, "save", &ex, de.save),
            image_b: r.f64_or(e, "imageSize", &ex, de.image_b),
            name: event,
            ..de
        });
    }
    Some(SwitchManagement {
        port: unquoted(m, "internalPort").unwrap_or(d.port),
        link_speed_bps: r.f64_or(m, "linkSpeed", &cx, d.link_speed_bps),
        link_latency_s: r.f64_or(m, "linkLatency", &cx, d.link_latency_s),
        port_tag_b: r.f64_or(m, "portTag", &cx, d.port_tag_b.into()) as u32,
        queue_limit: r.f64_or(m, "queueLimit", &cx, d.queue_limit.into()) as u32,
        ptp_first: r.bool_or(m, "ptpFirst", &cx, d.ptp_first),
        ptp_receive: r.dist(m, "ptpReceive", &cx),
        ptp_transmit: r.dist(m, "ptpTransmit", &cx),
        timestamp_read: r.dist(m, "timestampRead", &cx),
        servo_update: r.dist(m, "servoUpdate", &cx),
        table_write: r.dist(m, "tableWrite", &cx),
        background_period_s: r.f64(m, "backgroundPeriod", &cx),
        background_work: r.dist(m, "backgroundWork", &cx),
        flash_sector_b: r.f64_or(m, "flashSector", &cx, d.flash_sector_b),
        flash_sector_write: r.dist(m, "flashSectorWrite", &cx),
        flash_blocks_cpu: r.bool_or(m, "flashBlocksCpu", &cx, d.flash_blocks_cpu),
        settings_b: r.f64_or(m, "settingsSize", &cx, d.settings_b),
        boot_time_s: r.f64_or(m, "bootTime", &cx, d.boot_time_s),
        boot_resets_switch: r.bool_or(m, "bootResetsSwitch", &cx, d.boot_resets_switch),
        cold_start: r.bool_or(m, "coldStart", &cx, d.cold_start),
        // The rules are not in the SysML text, so neither are their names.
        inactive_rules: Vec::new(),
        events,
        live: d.live,
    })
}

fn clock_values(r: &mut Reader, c: &Feat, cx: String) -> PtpClock {
    let empty = Feat::default();
    let s = c.get("servo").unwrap_or(&empty);
    let sx = format!("{cx}.servo");
    let tsp = match r.lit(c, "timestampPoint") {
        Some("mac") => TimestampPoint::Mac,
        Some("software") => {
            r.warnings.push(format!(
                "{cx}.timestampPoint = software: stack timestamping latency is not simulated yet; timestamps are taken at the MAC"
            ));
            TimestampPoint::Software
        }
        Some("phy") => TimestampPoint::Phy,
        other => {
            r.defaulted.push(format!(
                "{cx}.timestampPoint = phy ({other:?} in the model)"
            ));
            TimestampPoint::Phy
        }
    };
    PtpClock {
        nominal_drift_ppm: r.f64_or(c, "nominalDriftPpm", &cx, 25.0),
        drift_ppm: r.f64(c, "driftPpm", &cx),
        start_offset_s: r.f64(c, "startOffset", &cx),
        drift_wander_ppm_per_s: r.f64_or(c, "driftWanderPpmPerS", &cx, 0.0),
        initial_offset_s: r.f64_or(c, "initialOffset", &cx, 1e-3),
        timestamp_resolution_s: r.f64_or(c, "timestampResolution", &cx, 8e-9),
        timestamp_point: tsp,
        timestamp_jitter: r.dist(c, "timestampJitter", &cx),
        servo: ClockServo {
            kp: r.f64_or(s, "kp", &sx, 0.7),
            ki: r.f64_or(s, "ki", &sx, 0.4),
            freq_clamp_ppm: r.f64_or(s, "freqClampPpm", &sx, 500.0),
            max_freq_step_ppm: r.f64_or(s, "maxFreqStepPpm", &sx, 50.0),
            step_threshold_s: r.f64_or(s, "stepThreshold", &sx, 1e-3),
            lock_threshold_s: r.f64_or(s, "lockThreshold", &sx, 1e-6),
            lock_count: r.f64_or(s, "lockCount", &sx, 3.0) as u32,
        },
        domains: c.raw("domains").map(list_items).unwrap_or_default(),
        live: Default::default(),
    }
}

fn traffic(r: &mut Reader, rel: &Feat, pk: &Feat, ctx: &str, bytes: f64) -> Option<TrafficSpec> {
    let rx = format!("{ctx}.release");
    let px = format!("{ctx}.packetization");
    let period = r.f64(rel, "period", &rx);
    let Some(period) = period.filter(|p| *p > 0.0) else {
        r.warnings
            .push(format!("{ctx}: no release.period; stream not simulated"));
        return None;
    };
    let pattern = match r.lit(rel, "pattern") {
        Some("paced") => TxPattern::Paced,
        Some("singleBurst") => TxPattern::SingleBurst,
        _ => TxPattern::PerLineBurst,
    };
    Some(TrafficSpec {
        period_s: period,
        phase_s: r.f64_or(rel, "phase", &rx, 0.0),
        active_fraction: r.f64_or(rel, "activeFraction", &rx, 0.9).clamp(1e-6, 1.0),
        pattern,
        lines_per_frame: r.f64_or(rel, "linesPerFrame", &rx, 1.0).max(1.0) as u32,
        ip_version: if r.lit(pk, "ipVersion") == Some("ipv6") {
            IpVersion::Ipv6
        } else {
            IpVersion::Ipv4
        },
        mtu_b: r.f64_or(pk, "mtu", &px, 1500.0),
        udp_payload_b: r.f64_or(pk, "udpPayloadPerDatagram", &px, 1472.0).max(1.0),
        vlan_tagged: r.bool_or(pk, "vlanTagged", &px, true),
        vid: r.f64(pk, "vid", &px).map(|v| v.clamp(0.0, 4094.0) as u16),
        pcp: r.f64_or(pk, "pcp", &px, 0.0).clamp(0.0, 7.0) as u8,
        dscp: r.f64(pk, "dscp", &px).unwrap_or(0.0).clamp(0.0, 63.0) as u8,
        bytes_per_frame: bytes,
    })
}

fn split_end(e: &str) -> (String, String) {
    let e = e.trim();
    match e.split_once('.') {
        Some((n, p)) => (n.to_string(), p.to_string()),
        None => (e.to_string(), String::new()),
    }
}

/// Elaborate the system part of `model` into a [`NetSpec`].
/// A system part that subsets another top-level part (`part storm :> baseline8 { … }`): the
/// base's parts, links, streams, allocations and requirements, then the variant's. A variant
/// member with the same name, or a redefinition (`part :>> c2 { … }`), merges into the base's
/// (the value tree applies them in this order, so the variant's values win).
fn resolve_variant<'a>(
    ix: &Index<'a>,
    pu: &'a PartUsage,
    depth: usize,
) -> Result<std::borrow::Cow<'a, PartUsage>, String> {
    use std::borrow::Cow;
    let Some(base_name) = pu.subsets.first().map(|b| simple(b)) else {
        return Ok(Cow::Borrowed(pu));
    };
    let Some(base) = ix
        .system_parts
        .iter()
        .copied()
        .find(|p| p.name.as_deref() == Some(base_name))
    else {
        return Ok(Cow::Borrowed(pu));
    };
    if depth > 16 {
        return Err(format!(
            "variant chain through `{base_name}` is too deep (a cycle?)"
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

pub fn elaborate(model: &Model, opts: &ElaborateOptions) -> Result<NetSpec, String> {
    let ix = Index::new(model);
    let root: &PartUsage = match &opts.root {
        Some(name) => ix
            .system_parts
            .iter()
            .copied()
            .find(|p| p.name.as_deref() == Some(name.as_str()))
            .ok_or_else(|| format!("no top-level part `{name}`"))?,
        None => {
            let cands: Vec<&PartUsage> = ix
                .system_parts
                .iter()
                .copied()
                .filter(|p| {
                    p.nested_parts.iter().any(|c| {
                        c.type_names
                            .first()
                            .is_some_and(|t| ix.is_a(t, "GptpDomain"))
                    })
                })
                .collect();
            match cands.as_slice() {
                [one] => one,
                [] => return Err("no top-level part contains a GptpDomain; pass --root".into()),
                _ => return Err("several candidate system parts; pass --root".into()),
            }
        }
    };
    // A variant (`part storm :> baseline8 { … }`) is its base system plus its own members.
    let variant = resolve_variant(&ix, root, 0)?;
    let root: &PartUsage = variant.as_ref();
    let system = root.name.clone().unwrap_or_else(|| "system".into());

    // Value tree of the whole system (its type chain, if any, then its own body).
    let mut tree = Feat::default();
    ix.apply_part(&mut tree, root, 0);
    let mut sys = tree.kids.remove(&system).unwrap_or_default();
    let mut unmatched = Vec::new();
    for o in &opts.overrides {
        if apply_override(&mut sys, &system, o).is_err() {
            unmatched.push(o);
        }
    }

    // Connections, flows and allocations: from the usage, and from its definition chain.
    let mut conns: Vec<&ConnectionUsage> = root.connections.iter().collect();
    let mut flows: Vec<&FlowUsage> = root.flows.iter().collect();
    let mut allocs: Vec<(&str, &str)> = root
        .allocations
        .iter()
        .map(|a| (a.from.as_str(), a.to.as_str()))
        .collect();
    let mut satisfies: Vec<(String, String)> = root
        .satisfies
        .iter()
        .map(|s| (s.requirement.clone(), s.by.clone().unwrap_or_default()))
        .collect();
    if let Some(ty) = root.type_names.first() {
        let mut stack = vec![simple(ty).to_string()];
        while let Some(t) = stack.pop() {
            if let Some(DefRef::Part(d)) = ix.defs.get(&t) {
                conns.extend(d.connections.iter());
                flows.extend(d.flows.iter());
                allocs.extend(
                    d.allocations
                        .iter()
                        .map(|a| (a.from.as_str(), a.to.as_str())),
                );
                satisfies.extend(
                    d.satisfies
                        .iter()
                        .map(|s| (s.requirement.clone(), s.by.clone().unwrap_or_default())),
                );
                stack.extend(d.specializes.iter().map(|s| simple(s).to_string()));
            }
        }
    }

    let mut warnings = Vec::new();
    let mut r = Reader {
        warnings: &mut warnings,
        defaulted: Vec::new(),
    };

    // ---- nodes ----
    let mut nodes = Vec::new();
    let mut gptp_feats: Vec<(String, &Feat)> = Vec::new();
    let mut sim_feat: Option<&Feat> = None;
    let mut loops: Vec<(String, &Feat)> = Vec::new();
    for (name, f) in &sys.kids {
        let Some(ty) = f.ty.as_deref() else { continue };
        if !f.is_part {
            continue;
        }
        let ctx = format!("{system}.{name}");
        if ix.is_a(ty, "GptpDomain") {
            gptp_feats.push((name.clone(), f));
            continue;
        }
        if ix.is_a(ty, "SimulationConfig") {
            sim_feat = Some(f);
            continue;
        }
        if ix.is_a(ty, "ControlLoop") {
            loops.push((name.clone(), f));
            continue;
        }
        let kind = if ix.is_a(ty, "Bridge") {
            NodeKind::Bridge
        } else if ix.is_a(ty, "NetworkedSensor") {
            NodeKind::Sensor
        } else if ix.is_a(ty, "ControlEcu") {
            NodeKind::Ecu
        } else if ix.is_a(ty, "Mcu") {
            NodeKind::Mcu
        } else if ix.is_a(ty, "Actuator") {
            NodeKind::Actuator
        } else if ix.is_a(ty, "EndStation") {
            NodeKind::EndStation
        } else {
            continue;
        };
        let egress = egress_cfg(&mut r, f, &ctx);
        let mut ports = Vec::new();
        for (pn, pf) in &f.kids {
            if pf.is_port && !pf.is_collection {
                ports.push(port_spec(&mut r, pn, pf, &egress, &ctx));
            }
        }
        let bridge = if kind == NodeKind::Bridge {
            let fwd = r.lit(f, "forwarding");
            let shaper = r.lit(f, "egress.shaper").unwrap_or("strictPriority");
            if shaper != "strictPriority" {
                r.warnings.push(format!(
                    "{ctx}.egress.shaper = {shaper}: only strictPriority is simulated yet"
                ));
            }
            if fwd == Some("cutThrough") {
                r.warnings.push(format!(
                    "{ctx}.forwarding = cutThrough: simulated as storeAndForward for now"
                ));
            }
            let preemption = r.bool_or(f, "egress.preemptionEnabled", &ctx, false);
            if preemption {
                r.warnings.push(format!(
                    "{ctx}.egress.preemptionEnabled: 802.3br preemption is not simulated yet"
                ));
            }
            Some(Bridge {
                kind: if r.lit(f, "kind") == Some("transparent") {
                    BridgeKind::Transparent
                } else {
                    BridgeKind::TimeAware
                },
                forwarding: (fwd == Some("cutThrough")).into(),
                fabric_latency: r.dist(f, "fabricLatency", &ctx),
                shared_buffer_b: r.f64(f, "sharedBuffer", &ctx),
                egress: Egress {
                    // A name that is no shaper (warned about above) is the default.
                    shaper: ShaperKind::parse(shaper).unwrap_or_default(),
                    preemption_enabled: preemption,
                    ..Egress::default()
                },
                multicast_entries: r
                    .f64(f, "multicastEntries", &ctx)
                    .map(|v| v.max(0.0).round() as u32),
                unknown_multicast: match r.lit(f, "unknownMulticast") {
                    Some("drop") => UnknownMulticast::Drop,
                    Some("flood") => UnknownMulticast::Flood,
                    other => {
                        r.defaulted.push(format!(
                            "{ctx}.unknownMulticast = flood ({other:?} in the model)"
                        ));
                        UnknownMulticast::Flood
                    }
                },
                loop_protection: match r.lit(f, "loopProtection") {
                    Some("none") => LoopProtection::None,
                    Some("stp") => LoopProtection::Stp,
                    Some("rstp") => LoopProtection::Rstp,
                    Some("mstp") => LoopProtection::Mstp,
                    Some("erps") => LoopProtection::Erps,
                    other => {
                        r.defaulted.push(format!(
                            "{ctx}.loopProtection = none ({other:?} in the model)"
                        ));
                        LoopProtection::None
                    }
                },
                allow: allows(&mut r, f, &ctx),
                parser_depth_b: r.f64_or(f, "parserDepth", &ctx, 128.0).clamp(14.0, 65535.0) as u32,
                management: switch_management(&mut r, &ix, f, &ctx),
                ..Bridge::default()
            })
        } else {
            None
        };
        // Bridges have no host stack: nothing of theirs is read or simulated as one.
        let sx = format!("{ctx}.stack");
        let host = match f.get("stack") {
            Some(st) => HostStack {
                tx_processing: r.dist(st, "txProcessing", &sx),
                rx_processing: r.dist(st, "rxProcessing", &sx),
                reassembly_timeout_s: r.f64_or(st, "reassemblyTimeout", &sx, 30.0),
                reassembly_buffer_b: r.f64_or(st, "reassemblyBuffer", &sx, 4_194_304.0),
                rx_sink_rate_bps: r.f64(st, "rxSinkRate", &sx),
                rx_sink_buffer_b: r.f64(st, "rxSinkBuffer", &sx),
            },
            None => HostStack::none(),
        };
        let egress_shaper = f.get("nic").and_then(|nic| {
            let nx = format!("{ctx}.nic");
            let rate = r.f64(nic, "shapingRate", &nx)?;
            let burst = r.f64_or(nic, "shapingBurst", &nx, 1542.0);
            if rate <= 0.0 || burst <= 0.0 {
                r.warnings.push(format!(
                    "{nx}: shapingRate and shapingBurst must be positive; the NIC is not shaped"
                ));
                return None;
            }
            if let Some(avg) = r.f64(f, "avgDataRate", &ctx).filter(|&a| rate < a) {
                r.warnings.push(format!(
                    "{nx}.shapingRate = {rate} bit/s is below avgDataRate = {avg} bit/s: \
                     the NIC queue grows without bound"
                ));
            }
            Some(ShaperSpec {
                rate_bps: rate,
                burst_b: burst,
            })
        });
        nodes.push(NodeSpec {
            name: name.clone(),
            kind,
            type_name: ty.to_string(),
            clock: clock_spec(&mut r, f, &ctx),
            other_clocks: match kind {
                NodeKind::Bridge => Vec::new(),
                _ => port_clocks(&mut r, &ix, f, &ctx),
            },
            time_domain: match kind {
                NodeKind::Bridge => None,
                _ => unquoted(f, "timeDomain"),
            },
            ports,
            bridge,
            host,
            avg_data_rate_bps: r.f64(f, "avgDataRate", &ctx),
            frame_rate_hz: r.f64(f, "frameRate", &ctx),
            grandmaster_capable: r.bool_or(f, "isGrandmasterCapable", &ctx, false),
            egress_shaper,
            nic: f
                .get("nic")
                .map(|nic| nic_spec(&mut r, nic, &format!("{ctx}.nic"))),
            cores: r.f64(f, "cores", &ctx).map(|c| c.max(0.0) as u32),
            gptp_relay: kind != NodeKind::Bridge && f.raw("gptpRelay") == Some("true"),
        });
    }
    let node_ix = |n: &str| nodes.iter().position(|x| x.name == n);

    // ---- links ----
    let mut links = Vec::new();
    for c in &conns {
        let (Some(from), Some(to)) = (&c.from, &c.to) else {
            continue;
        };
        let (an, ap) = split_end(from);
        let (bn, bp) = split_end(to);
        let ctx = format!(
            "{system}.{}",
            c.name.clone().unwrap_or_else(|| format!("{from}->{to}"))
        );
        let (Some(ai), Some(bi)) = (node_ix(&an), node_ix(&bn)) else {
            r.warnings
                .push(format!("{ctx}: end is not a network node; link ignored"));
            continue;
        };
        let (Some(apx), Some(bpx)) = (
            nodes[ai].ports.iter().position(|p| p.name == ap),
            nodes[bi].ports.iter().position(|p| p.name == bp),
        ) else {
            r.warnings.push(format!(
                "{ctx}: port `{ap}` or `{bp}` not found; link ignored"
            ));
            continue;
        };
        let mut lt = c
            .type_name
            .as_deref()
            .map(|t| ix.def_tree(t))
            .unwrap_or_default();
        lt.overlay(&ix.body_tree(&c.attributes));
        let speed = nodes[ai].ports[apx]
            .link_speed_bps
            .min(nodes[bi].ports[bpx].link_speed_bps);
        links.push(LinkSpec {
            name: c.name.clone().unwrap_or_else(|| format!("{from}->{to}")),
            a: (ai, apx),
            b: (bi, bpx),
            propagation_delay_s: r.f64_or(&lt, "propagationDelay", &ctx, 2.5e-8),
            delay_asymmetry_s: r.f64_or(&lt, "delayAsymmetry", &ctx, 0.0),
            bit_error_rate: r.f64_or(&lt, "bitErrorRate", &ctx, 0.0),
            speed_bps: speed,
            allow: allows(&mut r, &lt, &ctx),
        });
    }
    // `--set linkName.attr=v` on links (links are not parts, so the tree does not hold them).
    for o in &opts.overrides {
        let path = o
            .path
            .strip_prefix(&format!("{system}."))
            .unwrap_or(&o.path);
        let Some((first, attr)) = path.split_once('.') else {
            continue;
        };
        if !matches!(
            attr,
            "propagationDelay" | "delayAsymmetry" | "bitErrorRate" | "allow"
        ) {
            continue;
        }
        let mut hit = false;
        for l in links.iter_mut().filter(|l| glob(first, &l.name)) {
            hit = true;
            if attr == "allow" {
                let ctx = format!("{system}.{}.allow", l.name);
                l.allow = list_items(&o.value)
                    .iter()
                    .filter_map(|i| parse_allow(i, &ctx, r.warnings))
                    .collect();
                continue;
            }
            let v = parse_quantity(&o.value, None)?;
            match attr {
                "propagationDelay" => l.propagation_delay_s = v,
                "delayAsymmetry" => l.delay_asymmetry_s = v,
                _ => l.bit_error_rate = v,
            }
        }
        if hit {
            unmatched.retain(|u| !std::ptr::eq(*u, o));
        }
    }
    if let Some(o) = unmatched.first() {
        return Err(format!("--set {}: no feature or link matches", o.path));
    }

    // ---- streams ----
    let stream_def = ix.def_tree("Stream");
    let mut streams = Vec::new();
    for fl in &flows {
        let is_stream = fl.metadata.iter().any(|m| m == "stream")
            || fl
                .type_name
                .as_deref()
                .is_some_and(|t| ix.is_a(t, "Stream"));
        if !is_stream || fl.is_abstract {
            continue;
        }
        let name = fl.name.clone().unwrap_or_default();
        let ctx = format!("{system}.{name}");
        let (Some(from), Some(to)) = (&fl.from, &fl.to) else {
            continue;
        };
        let (tn, _) = split_end(from);
        let ends = [from, to].map(|e| NetSpec::find_end(&nodes, e));
        let ((ti, talker_port), (li, listener_port)) = match ends {
            [Ok(Some(t)), Ok(Some(l))] => (t, l),
            [Err(e), _] | [_, Err(e)] => {
                r.warnings.push(format!("{ctx}: {e}; stream not simulated"));
                continue;
            }
            _ => {
                r.warnings
                    .push(format!("{ctx}: talker or listener is not a network node"));
                continue;
            }
        };
        let body = ix.body_tree(&fl.attributes);
        let mut merged = stream_def.clone();
        merged.overlay(&body);
        let talker = sys.kids.get(&tn).cloned().unwrap_or_default();
        // Release / packetization: library defaults < talker (sensor) < flow body.
        let mut rel = ix.def_tree("ReleaseSpec");
        if let Some(t) = talker.get("release") {
            rel.overlay(t);
        }
        if let Some(b) = body.get("release") {
            rel.overlay(b);
        }
        let mut pk = ix.def_tree("PacketizationSpec");
        if let Some(t) = talker.get("packetization") {
            pk.overlay(t);
        }
        if let Some(b) = body.get("packetization") {
            pk.overlay(b);
        }
        let bytes = match r.f64(&body, "bytesPerFrame", &ctx) {
            Some(b) => b,
            None => match (nodes[ti].avg_data_rate_bps, nodes[ti].frame_rate_hz) {
                (Some(rate), Some(fps)) if fps > 0.0 => rate / fps / 8.0,
                _ => {
                    r.warnings.push(format!(
                        "{ctx}: no bytesPerFrame and the talker has no avgDataRate/frameRate; stream not simulated"
                    ));
                    continue;
                }
            },
        };
        let Some(tr) = traffic(&mut r, &rel, &pk, &ctx, bytes) else {
            continue;
        };
        streams.push(StreamSpec {
            name,
            talker: ti,
            listener: li,
            talker_port,
            listener_port,
            criticality: r
                .lit(&merged, "criticality")
                .unwrap_or("bestEffort")
                .to_string(),
            deadline_s: r.f64(&merged, "deadline", &ctx),
            traffic: tr,
            allocated_links: Vec::new(),
            broadcast: r.bool_or(&merged, "broadcast", &ctx, false),
            group_mac: None,
            udp_multicast_v4: None,
            group: merged
                .raw("group")
                .map(|g| g.trim().trim_matches('"').to_string())
                .filter(|g| !g.is_empty()),
        });
    }
    for (from, to) in &allocs {
        let Some(s) = streams.iter_mut().find(|s| s.name == *from) else {
            continue;
        };
        match links.iter().position(|l| l.name == *to) {
            Some(li) => s.allocated_links.push(li),
            None => r.warnings.push(format!(
                "{system}: allocate {from} to {to}: `{to}` is not a link"
            )),
        }
    }

    // ---- gPTP domains ----
    let empty = Feat::default();
    if gptp_feats.is_empty() {
        gptp_feats.push(("gptp".into(), &empty));
    }
    let mut domains: Vec<GptpSpec> = gptp_feats
        .iter()
        .map(|(name, f)| gptp_spec(&mut r, name, f, &system, &nodes))
        .collect();
    // The main domain is the one with the lowest number.
    domains.sort_by_key(|d| d.profile.domain_number);
    let gptp = domains.remove(0);
    let other_domains = domains;

    // ---- simulation config ----
    let sf = sim_feat.unwrap_or(&empty);
    let sx = format!("{system}.sim");
    let sim = SimSpec {
        duration_s: r.f64_or(sf, "duration", &sx, 1.0),
        warmup_s: r.f64_or(sf, "warmup", &sx, 0.0),
        seed: r.f64_or(sf, "seed", &sx, 1.0) as u64,
        trace_level: match r.lit(sf, "traceLevel") {
            Some("off") => TraceLevel::Off,
            Some("summary") => TraceLevel::Summary,
            Some("full") => TraceLevel::Full,
            _ => TraceLevel::Events,
        },
        trace_sample_interval_s: r.f64_or(sf, "traceSampleInterval", &sx, 1e-3),
    };
    let control_loops: Vec<ControlLoopSpec> = loops
        .iter()
        .map(|(n, f)| control_loop_spec(&mut r, n, f, &system))
        .collect();
    if !loops.is_empty() {
        r.warnings.push(format!(
            "{system}: control loops ({}) are not closed yet (PLAN P4); their streams are simulated open-loop",
            loops.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }

    // ---- requirements (`satisfy R by x;`) ----
    let mut requirements = Vec::new();
    for (req, by) in &satisfies {
        let Some(ru) = ix.requirements.get(simple(req)) else {
            continue;
        };
        let Some(rt) = ru.type_name.as_deref() else {
            continue;
        };
        let mut t = ix.def_tree(rt);
        t.overlay(&ix.body_tree(&ru.attributes));
        let rx = format!("requirement {}", ru.name);
        let is_req = |base: &str| {
            let mut stack = vec![simple(rt).to_string()];
            while let Some(x) = stack.pop() {
                if x == base {
                    return true;
                }
                if let Some(s) = ix.req_defs.get(&x) {
                    stack.extend(s.iter().map(|y| simple(y).to_string()));
                }
            }
            false
        };
        if is_req("SyncAccuracy") {
            requirements.push(RequirementSpec::SyncAccuracy {
                id: ru.name.clone(),
                max_offset_s: r.f64_or(&t, "maxOffset", &rx, 1e-6),
                settle_time_s: r.f64_or(&t, "settleTime", &rx, 0.0),
                domain: std::iter::once(&gptp)
                    .chain(&other_domains)
                    .position(|d| &d.name == by)
                    .unwrap_or(0),
            });
        } else if is_req("StreamDeadline") {
            // Streams covered: those of a satisfying ControlLoop (inputs -> controller ->
            // outputs), or the satisfying stream itself.
            let mut covered = Vec::new();
            if let Some(lc) = control_loops.iter().find(|l| &l.name == by) {
                for (i, s) in streams.iter().enumerate() {
                    let t = &nodes[s.talker].name;
                    let l = &nodes[s.listener].name;
                    if (lc.inputs.contains(t) && &lc.controller == l)
                        || (&lc.controller == t && lc.outputs.contains(l))
                    {
                        covered.push(i);
                    }
                }
            } else if let Some(i) = streams.iter().position(|s| &s.name == by) {
                covered.push(i);
            }
            requirements.push(RequirementSpec::StreamDeadline {
                id: ru.name.clone(),
                max_loss_ratio: r.f64_or(&t, "maxLossRatio", &rx, 0.0),
                streams: covered,
                by: by.clone(),
            });
        }
    }

    let code_defaults = std::mem::take(&mut r.defaulted);
    let mut spec = NetSpec {
        system,
        nodes,
        links,
        streams,
        gptp,
        other_domains,
        sim,
        requirements,
        control_loops,
        mipi_channels: Vec::new(),
        pipelines: Vec::new(),
        warnings,
        code_defaults,
        findings: Vec::new(),
    };
    spec.findings = crate::check::check_config(&spec);
    Ok(spec)
}

/// A `GptpDomain` part's values.
fn gptp_spec(r: &mut Reader, name: &str, f: &Feat, system: &str, nodes: &[NodeSpec]) -> GptpSpec {
    let empty = Feat::default();
    let gx = format!("{system}.{name}");
    let p = f.get("profile").unwrap_or(&empty);
    let px = format!("{gx}.profile");
    let named = f
        .raw("grandmaster")
        .map(|v| NetSpec::find_clock(nodes, v.trim()));
    if named == Some(None) {
        r.warnings
            .push(format!("{gx}.grandmaster does not name a network node"));
    }
    let grandmaster = named.flatten().or_else(|| {
        let first = nodes.iter().position(|n| n.grandmaster_capable)?;
        Some((first, 0))
    });
    let profile = GptpProfile {
        domain_number: r.f64_or(p, "domainNumber", &px, 0.0).clamp(0.0, 255.0) as u8,
        log_sync_interval: r.f64_or(p, "logSyncInterval", &px, -3.0) as i32,
        log_pdelay_req_interval: r.f64_or(p, "logPdelayReqInterval", &px, 0.0) as i32,
        log_announce_interval: r.f64_or(p, "logAnnounceInterval", &px, 0.0) as i32,
        sync_receipt_timeout: r.f64_or(p, "syncReceiptTimeout", &px, 3.0) as u32,
        allowed_lost_responses: r.f64_or(p, "allowedLostResponses", &px, 3.0) as u32,
        neighbor_prop_delay_thresh_s: r.f64_or(p, "neighborPropDelayThresh", &px, 8e-7),
        bmca_enabled: r.bool_or(p, "bmcaEnabled", &px, false),
        two_step: r.bool_or(p, "twoStep", &px, true),
        as_capable_static: r.bool_or(p, "asCapableStatic", &px, true),
        neighbor_rate_ratio_window: r.f64_or(p, "neighborRateRatioWindow", &px, 8.0) as u32,
        ptp_pcp: r.f64_or(p, "ptpPcp", &px, 7.0).clamp(0.0, 7.0) as u8,
    };
    let domain = GptpDomain {
        name: name.to_string(),
        profile,
        time_source: match r.lit(f, "timeSource") {
            Some("external") => TimeSource::External,
            _ => TimeSource::Oscillator,
        },
        time_steps: r
            .f64(f, "timeStep", &gx)
            .map(|by_s| TimeStep {
                at_s: r.f64_or(f, "timeStepAt", &gx, 0.0),
                by_s,
            })
            .into_iter()
            .collect(),
        ptp_epoch_s: r
            .f64_or(f, "ptpEpoch", &gx, crate::spec::DEFAULT_PTP_EPOCH_S as f64)
            .max(0.0) as u64,
        current_utc_offset_s: r.f64_or(f, "currentUtcOffset", &gx, 37.0) as i32,
        ..GptpDomain::default()
    };
    GptpSpec::resolve(domain, grandmaster, &gx, r.warnings)
}

/// A `ControlLoop` part's values as the spec holds them: its controller and its inputs and
/// outputs, parsed from the part's list text (`(a, b)`). A StreamDeadline covers the streams of
/// the loop built from these values.
fn control_loop_spec(r: &mut Reader, name: &str, f: &Feat, system: &str) -> ControlLoopSpec {
    let lx = format!("{system}.{name}");
    let names = |v: Option<&str>| -> Vec<String> {
        v.map(|s| {
            s.trim_matches(|c| c == '(' || c == ')')
                .split(',')
                .map(|x| x.trim().to_string())
                .collect()
        })
        .unwrap_or_default()
    };
    ControlLoopSpec {
        name: name.to_string(),
        controller: f.raw("controller").unwrap_or_default().to_string(),
        inputs: names(f.raw("inputs")),
        outputs: names(f.raw("outputs")),
        sample_period_s: r.f64(f, "samplePeriod", &lx),
        execution_model: r
            .lit(f, "executionModel")
            .unwrap_or("eventTriggered")
            .to_string(),
        delay_compensation: f.raw("delayCompensation") == Some("true"),
        max_input_age_s: r.f64(f, "maxInputAge", &lx),
    }
}

/// A NIC's values beyond its shaper (library defaults: 8 queues, no coalescing, hardware
/// timestamps). None is simulated yet; a value off the default is reported.
fn nic_spec(r: &mut Reader, nic: &Feat, nx: &str) -> Nic {
    let n = Nic {
        tx_queues: r.f64(nic, "txQueues", nx).unwrap_or(8.0).max(0.0) as u32,
        interrupt_coalescing_s: r.f64(nic, "interruptCoalescing", nx).unwrap_or(0.0),
        hw_timestamping: nic.raw("hwTimestamping") != Some("false"),
        ..Nic::default()
    };
    r.warnings.extend(crate::spec::nic_warnings(&n, nx));
    n
}

/// Lift SysML units and elaborate in one step.
pub fn elaborate_units(
    units: &[(String, String)],
    opts: &ElaborateOptions,
) -> Result<NetSpec, String> {
    let lifted = sysml_lift::lift_sysml_units(units);
    if !lifted.parse_errors.is_empty() {
        return Err(format!("parse errors: {:?}", lifted.parse_errors));
    }
    let mut spec = elaborate(&lifted.model, opts)?;
    for u in &lifted.unsupported {
        spec.warnings.push(format!(
            "lift: unsupported {} in {} ({}:{})",
            u.kind, u.context, u.file, u.line
        ));
    }
    Ok(spec)
}
