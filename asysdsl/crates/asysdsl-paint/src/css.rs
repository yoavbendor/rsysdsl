//! Safe declarative CSS Graphical Style Sheet parser and default generator for self-painting parts.
//!
//! Supports:
//! - `part <Name> { prop: value; --custom: value; }`
//! - `part <Name>[state="<Mode>"] { ... }`
//! - `part <Name>[data.<attr> <op> <number>] { ... }`
//!
//! Rejects unsafe constructs (`javascript:`, `<script`, `expression(`, `@import`, untrusted `url(`).

use crate::scene::PaintScene;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CondOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
}

impl CondOp {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "<" => Some(Self::Lt),
            "<=" => Some(Self::Le),
            ">" => Some(Self::Gt),
            ">=" => Some(Self::Ge),
            "==" | "=" => Some(Self::Eq),
            "!=" => Some(Self::Ne),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::Eq => "==",
            Self::Ne => "!=",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PaintCond {
    State {
        mode: String,
    },
    Data {
        attr: String,
        op: CondOp,
        value: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaintRule {
    pub part: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cond: Option<PaintCond>,
    pub props: BTreeMap<String, String>,
}

/// Validate a CSS value against unsafe patterns (no scripts, expressions, or external URLs).
fn is_safe_value(val: &str) -> bool {
    let lo = val.to_ascii_lowercase();
    if lo.contains("javascript:")
        || lo.contains("<script")
        || lo.contains("expression(")
        || lo.contains("@import")
        || lo.contains("</style")
    {
        return false;
    }
    if lo.contains("url(") && !lo.contains("url(#") {
        return false;
    }
    true
}

/// Parse a declarative CSS graphical style sheet into validated `PaintRule` entries.
pub fn parse_paint_css(css: &str) -> Result<Vec<PaintRule>, String> {
    let stripped = strip_comments(css);
    let mut rules = Vec::new();
    let mut pos = 0usize;
    let bytes = stripped.as_bytes();
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let open = stripped[pos..]
            .find('{')
            .map(|o| pos + o)
            .ok_or_else(|| "expected `{` in paint CSS rule".to_string())?;
        let close = stripped[open + 1..]
            .find('}')
            .map(|c| open + 1 + c)
            .ok_or_else(|| "unclosed `{` in paint CSS rule".to_string())?;
        let selector = stripped[pos..open].trim();
        let body = stripped[open + 1..close].trim();
        pos = close + 1;
        let (part, cond) = parse_selector(selector)?;
        let mut props = BTreeMap::new();
        for decl in body.split(';') {
            let decl = decl.trim();
            if decl.is_empty() {
                continue;
            }
            let (k, v) = decl.split_once(':').ok_or_else(|| {
                format!("invalid CSS declaration `{decl}` (expected `key: value`)")
            })?;
            let key = k.trim();
            let val = v.trim();
            if !is_safe_key(key) {
                return Err(format!("unsafe CSS property name `{key}`"));
            }
            if !is_safe_value(val) {
                return Err(format!("unsafe CSS property value `{val}` for `{key}`"));
            }
            props.insert(key.to_string(), val.to_string());
        }
        if !props.is_empty() {
            rules.push(PaintRule { part, cond, props });
        }
    }
    Ok(rules)
}

fn is_safe_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let b = src.as_bytes();
    while i < b.len() {
        if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            if let Some(end) = src[i + 2..].find("*/") {
                i += 2 + end + 2;
                continue;
            }
            break;
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

fn parse_selector(sel: &str) -> Result<(String, Option<PaintCond>), String> {
    let rest = sel
        .strip_prefix("part")
        .map(str::trim_start)
        .unwrap_or(sel)
        .trim();
    if rest.is_empty() {
        return Err("empty paint CSS selector".into());
    }
    let Some(lb) = rest.find('[') else {
        return Ok((rest.to_string(), None));
    };
    let rb = rest[lb + 1..]
        .find(']')
        .map(|i| lb + 1 + i)
        .ok_or_else(|| format!("unclosed `[` in selector `{sel}`"))?;
    let part = rest[..lb].trim().to_string();
    let inner = rest[lb + 1..rb].trim();
    if let Some(rhs) = inner.strip_prefix("state") {
        let mode = rhs
            .trim()
            .trim_start_matches('=')
            .trim_start_matches('=')
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_string();
        return Ok((part, Some(PaintCond::State { mode })));
    }
    if let Some(rhs) = inner.strip_prefix("data.") {
        let rhs = rhs.trim();
        let (attr, op, num_str) = split_data_cond(rhs)
            .ok_or_else(|| format!("invalid data condition `[{inner}]` in selector `{sel}`"))?;
        let value = num_str
            .parse::<f64>()
            .map_err(|_| format!("invalid threshold number `{num_str}` in `[{inner}]`"))?;
        return Ok((part, Some(PaintCond::Data { attr, op, value })));
    }
    Err(format!(
        "unsupported paint CSS selector condition `[{inner}]`"
    ))
}

fn split_data_cond(expr: &str) -> Option<(String, CondOp, &str)> {
    for tok in ["<=", ">=", "==", "!=", "<", ">", "="] {
        if let Some((lhs, rhs)) = expr.split_once(tok) {
            let op = CondOp::parse(tok)?;
            return Some((lhs.trim().to_string(), op, rhs.trim()));
        }
    }
    None
}

/// Automatically synthesize a clean CSS graphical style sheet for every part in `scene`.
pub fn generate_default_css(scene: &PaintScene) -> String {
    let mut out = String::from(
        "/* Auto-generated asysdsl graphical style sheet.\n\
         * Every part binds data, state, actions, and display directly to WASM linear memory.\n\
         */\n\n",
    );
    for p in &scene.parts {
        out.push_str(&format!("part {} {{\n", p.id));
        out.push_str(&format!("  --accent: {};\n", p.display.accent));
        out.push_str(&format!("  --gauge: {};\n", p.display.gauge));
        out.push_str(&format!("  --icon: {};\n", p.display.icon));
        if let Some(m) = &p.display.meter_attr {
            out.push_str(&format!("  --meter: {m};\n"));
            out.push_str(&format!("  --meter-min: {};\n", p.display.meter_min));
            out.push_str(&format!("  --meter-max: {};\n", p.display.meter_max));
        }
        out.push_str("}\n");
        if let Some(st) = &p.state {
            for m in &st.modes {
                let lo = m.to_ascii_lowercase();
                let color = if lo.contains("fault")
                    || lo.contains("err")
                    || lo.contains("over")
                    || lo.contains("hold")
                    || lo.contains("abort")
                {
                    "#ef4444"
                } else if lo.contains("lock") && lo == "locked"
                    || lo.contains("run")
                    || lo.contains("active")
                    || lo.contains("on")
                    || lo.contains("land")
                {
                    "#22c55e"
                } else if lo.contains("warn") || lo.contains("locking") || lo.contains("heat") {
                    "#f59e0b"
                } else {
                    continue;
                };
                out.push_str(&format!(
                    "part {}[state=\"{m}\"] {{\n  --accent: {color};\n  border-color: {color};\n}}\n",
                    p.id
                ));
            }
        }
        out.push('\n');
    }
    out
}
