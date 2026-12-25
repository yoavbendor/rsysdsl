//! What an action does, step by step, and what starts a transition besides an item: the parts of
//! SysML v2 behavior that both the emitted text and the running Rust come from.

use serde::{Deserialize, Serialize};
use sysml_core::UnitOfField;

use crate::{ActionUsage, Direction, SysmlAction};

/// `accept after 1.0 [s]`, `accept at t0`, `accept when temp > 30.0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerKind {
    /// A time after the source state was entered.
    After,
    /// A point in time.
    At,
    /// A condition that becomes true.
    When,
}

impl TriggerKind {
    pub fn keyword(self) -> &'static str {
        match self {
            TriggerKind::After => "after",
            TriggerKind::At => "at",
            TriggerKind::When => "when",
        }
    }
}

/// The trigger of a transition or accept node that is a time or a condition, not an item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimedTrigger {
    pub kind: TriggerKind,
    /// The SysML expression, unit included.
    pub expr: String,
}

impl TimedTrigger {
    pub fn new(kind: TriggerKind, expr: impl Into<String>) -> Self {
        Self {
            kind,
            expr: expr.into(),
        }
    }
}

impl std::fmt::Display for TimedTrigger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.kind.keyword(), self.expr)
    }
}

/// One member of an action body, in source order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BodyStep {
    /// Written `then ...`: starts when the member before it is done.
    #[serde(default)]
    pub is_then: bool,
    pub node: ActionNode,
}

impl BodyStep {
    /// `nodes` one after the other.
    pub fn sequence(nodes: Vec<ActionNode>) -> Vec<BodyStep> {
        let step = |(i, node)| BodyStep {
            is_then: i > 0,
            node,
        };
        nodes.into_iter().enumerate().map(step).collect()
    }
}

/// Expressions are SysML text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionNode {
    /// `first start;`
    First(String),
    /// `then done;`, `first a then b;`
    Succession {
        source: Option<String>,
        target: String,
    },
    /// `if condition then target;` between actions; `else target;` without a condition.
    Guarded {
        condition: Option<String>,
        target: String,
    },
    /// `fork`, `join`, `merge` and `decide` nodes.
    Control { kind: ControlKind, name: String },
    /// `attribute name : Type = value;`
    Local {
        name: String,
        type_name: Option<String>,
        value: Option<String>,
    },
    /// `assign target := value;`
    Assign { target: String, value: String },
    /// `if condition { ... } else { ... }`
    If {
        condition: String,
        then_body: Vec<BodyStep>,
        else_body: Option<Vec<BodyStep>>,
    },
    /// `while condition { ... } until condition;` (`loop` without `condition`)
    While {
        condition: Option<String>,
        body: Vec<BodyStep>,
        until: Option<String>,
    },
    /// `for var in sequence { ... }`
    For {
        var: String,
        sequence: String,
        body: Vec<BodyStep>,
    },
    /// `send payload via port to target;`
    Send {
        payload: Option<String>,
        via: Option<String>,
        to: Option<String>,
    },
    /// `accept name : Item;`, `accept after 1.0 [s];`
    Accept {
        name: Option<String>,
        item_type: Option<String>,
        trigger: Option<TimedTrigger>,
        via: Option<String>,
    },
    /// `action name : Type { in x = value; }`
    Perform {
        name: String,
        type_name: Option<String>,
        arguments: Vec<Argument>,
        /// Its own steps.
        #[serde(default)]
        body: Vec<BodyStep>,
    },
}

/// A parameter of a performed action and the feature or value it is bound to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Argument {
    pub direction: Direction,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlKind {
    Fork,
    Join,
    Merge,
    Decide,
}

impl ControlKind {
    pub fn keyword(self) -> &'static str {
        match self {
            ControlKind::Fork => "fork",
            ControlKind::Join => "join",
            ControlKind::Merge => "merge",
            ControlKind::Decide => "decide",
        }
    }
}

/// Every action type performed in `body`, nested steps included.
pub fn performed_types(body: &[BodyStep]) -> Vec<&str> {
    let mut out = Vec::new();
    for step in body {
        match &step.node {
            ActionNode::Perform {
                type_name, body, ..
            } => {
                out.extend(type_name.as_deref());
                out.extend(performed_types(body));
            }
            ActionNode::If {
                then_body,
                else_body,
                ..
            } => {
                out.extend(performed_types(then_body));
                out.extend(else_body.iter().flat_map(|b| performed_types(b)));
            }
            ActionNode::While { body, .. } | ActionNode::For { body, .. } => {
                out.extend(performed_types(body))
            }
            _ => {}
        }
    }
    out
}

/// The names of the fields of one type that do not follow from their Rust names.
type Renamed = &'static [(&'static str, &'static str)];

/// `text` with the real names of the fields of `roots`: `target.bootTimeS` becomes
/// `target.bootTime` (for generated code).
#[doc(hidden)]
pub fn with_field_names(text: &str, roots: &[(&str, Renamed)]) -> String {
    let mut out = text.to_string();
    for (root, renamed) in roots {
        for (written, name) in *renamed {
            out = replace_path(
                &out,
                &format!("{root}.{written}"),
                &format!("{root}.{name}"),
            );
        }
    }
    out
}

/// The text of `accept after`: a number needs its unit there, a quantity has it.
#[doc(hidden)]
pub fn after_text(text: String, unit: &str, roots: &[(&str, &[UnitOfField])]) -> String {
    let is_quantity = roots.iter().any(|(root, fields)| {
        let quantities = fields.iter().filter(|f| f.is_quantity);
        let mut paths = quantities.map(|f| format!("{root}.{}", f.sysml));
        paths.any(|p| replace_path(&text, &p, "") != text)
    });
    match is_quantity {
        true => text,
        false => text + unit,
    }
}

/// Replaces `path` where it is not a part of a longer one.
fn replace_path(text: &str, path: &str, with: &str) -> String {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(path) {
        let (before, after) = (&rest[..at], &rest[at + path.len()..]);
        let whole = !before.ends_with(|c| is_name(c) || c == '.') && !after.starts_with(is_name);
        out.push_str(before);
        out.push_str(if whole { with } else { path });
        rest = after;
    }
    out + rest
}

/// The arguments of a call of the action `A` in `owner`, in the order of its parameters.
fn bind<A: SysmlAction>(owner: &str, values: &[String]) -> Vec<Argument> {
    let params = A::action_params();
    let hidden: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
    let bind = |(p, value): (&crate::ActionParam, &String)| Argument {
        direction: p.direction,
        name: p.name.clone(),
        value: qualify(value, &hidden, owner),
    };
    params.iter().zip(values).map(bind).collect()
}

/// `oven.power` -> `Finish::oven.power` when the usage declares an `oven` itself: `inout oven =
/// oven` would refer to the new one.
fn qualify(expr: &str, hidden: &[&str], owner: &str) -> String {
    let mut out = String::with_capacity(expr.len());
    let mut rest = expr;
    let mut in_string = false;
    while let Some(c) = rest.chars().next() {
        let is_name = |c: char| c.is_alphanumeric() || c == '_';
        // `'event'`, a name that needs quotes
        let end_quote = rest.strip_prefix('\'').and_then(|r| r.find('\''));
        let word = match end_quote {
            Some(end) if !in_string => end + 2,
            _ => rest.find(|c| !is_name(c)).unwrap_or(rest.len()),
        };
        if word == 0 || in_string {
            in_string ^= c == '"';
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let (name, after) = rest.split_at(word);
        let is_root = !out.ends_with(['.', ':']) && !after.starts_with('(');
        if is_root && hidden.contains(&name.trim_matches('\'')) {
            out.push_str(owner);
            out.push_str("::");
        }
        out.push_str(name);
        rest = after;
    }
    out
}

/// `action name : A { ... }` with these values for its parameters (for generated code);
/// `type_name` is how the package refers to `A`.
#[doc(hidden)]
pub fn perform_node<A: SysmlAction>(
    type_name: String,
    owner: &str,
    name: &str,
    values: &[String],
) -> ActionNode {
    ActionNode::Perform {
        name: name.into(),
        type_name: Some(type_name),
        arguments: bind::<A>(owner, values),
        body: Vec::new(),
    }
}

/// The same as an entry, do, exit or effect action.
#[doc(hidden)]
pub fn perform_usage<A: SysmlAction>(
    type_name: String,
    owner: &str,
    name: &str,
    values: &[String],
) -> ActionUsage {
    ActionUsage {
        name: name.into(),
        type_name: Some(type_name),
        arguments: bind::<A>(owner, values),
        ..ActionUsage::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{qualify, with_field_names};

    #[test]
    fn fields_get_their_real_names() {
        let names = |t| with_field_names(t, &[("target", &[("bootTimeS", "bootTime")])]);
        assert_eq!(names("target.bootTimeS + 1"), "target.bootTime + 1");
        for other in ["target.bootTimeSum", "a.target.bootTimeS", "target.boot"] {
            assert_eq!(names(other), other);
        }
    }

    #[test]
    fn only_a_hidden_name_is_qualified() {
        let q = |e| qualify(e, &["oven", "level"], "Finish");
        assert_eq!(q("oven"), "Finish::oven");
        assert_eq!(q("'oven'.level"), "Finish::'oven'.level");
        assert_eq!(
            q("oven.level + level * limited(oven.power, 1.0)"),
            "Finish::oven.level + Finish::level * limited(Finish::oven.power, 1.0)"
        );
        assert_eq!(
            q("other.oven + \"level\" + level2"),
            "other.oven + \"level\" + level2"
        );
    }
}
