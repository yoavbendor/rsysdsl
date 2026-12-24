//! Elaboration: lifted SysML IR -> [`NetSpec`], through the Rust model
//! ([`Network::from_sysml`], then [`Network::to_spec`]). Values the simulator cannot interpret go
//! to `NetSpec::warnings` and are never dropped silently.

use sysml_ir::Model;

use crate::net::{FromSysml, Network};
use crate::spec::NetSpec;

/// Parse `"1.0E9"` with unit `"bit / s"`, or a CLI value like `"2 [ms]"`, into SI base units
/// (bit/s for rates, bytes for sizes).
pub fn parse_quantity(value: &str, unit: Option<&str>) -> Result<f64, String> {
    sysml_ir::values::in_unit(value, unit, None)
}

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

pub(crate) fn glob(pat: &str, s: &str) -> bool {
    match pat.find('*') {
        None => pat == s,
        Some(i) => {
            let (pre, post) = (&pat[..i], &pat[i + 1..]);
            s.len() >= pre.len() + post.len() && s.starts_with(pre) && s.ends_with(post)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ElaborateOptions {
    /// Name of the system part usage; default: the unique top-level part containing a GptpDomain.
    pub root: Option<String>,
    pub overrides: Vec<Override>,
}

/// Elaborate the system part of `model` into a [`NetSpec`].
pub fn elaborate(model: &Model, opts: &ElaborateOptions) -> Result<NetSpec, String> {
    let read = Network::from_sysml(model, opts)?;
    let mut spec = read.network.to_spec()?;
    spec.warnings.splice(0..0, read.warnings);
    spec.code_defaults = read.defaulted;
    if !read.unread.is_empty() {
        spec.warnings.push(format!(
            "lift: set in the model, but not read by the simulator: {}",
            read.unread.join(", ")
        ));
    }
    Ok(spec)
}

/// Lift SysML units and elaborate; lift problems are added to the warnings.
pub fn elaborate_units(
    units: &[(String, String)],
    opts: &ElaborateOptions,
) -> Result<NetSpec, String> {
    let (model, unsupported) = lift(units)?;
    let mut spec = elaborate(&model, opts)?;
    spec.warnings.extend(unsupported);
    Ok(spec)
}

/// Lift SysML units and read the network, before it is resolved for the simulator.
pub fn network_from_units(
    units: &[(String, String)],
    opts: &ElaborateOptions,
) -> Result<FromSysml, String> {
    let (model, unsupported) = lift(units)?;
    let mut read = Network::from_sysml(&model, opts)?;
    read.warnings.extend(unsupported);
    Ok(read)
}

/// The model, and what the lifter does not support.
fn lift(units: &[(String, String)]) -> Result<(Model, Vec<String>), String> {
    let lifted = sysml_lift::lift_sysml_units(units);
    if !lifted.parse_errors.is_empty() {
        return Err(format!("parse errors: {:?}", lifted.parse_errors));
    }
    let say = |u: &sysml_lift::UnsupportedConstruct| {
        format!(
            "lift: unsupported {} in {} ({}:{})",
            u.kind, u.context, u.file, u.line
        )
    };
    let unsupported = lifted.unsupported.iter().map(say).collect();
    Ok((lifted.model, unsupported))
}
