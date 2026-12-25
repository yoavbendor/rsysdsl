//! What an action does, step by step, and what starts a transition besides an item: the parts of
//! SysML v2 behavior that both the emitted text and the running Rust come from.

use serde::{Deserialize, Serialize};
use sysml_core::UnitOfField;

use crate::{ActionUsage, Direction, Formula, SysmlAction};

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
    pub expr: Formula,
}

impl TimedTrigger {
    pub fn new(kind: TriggerKind, expr: impl Into<Formula>) -> Self {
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
        condition: Option<Formula>,
        target: String,
    },
    /// `fork`, `join`, `merge` and `decide` nodes.
    Control { kind: ControlKind, name: String },
    /// `attribute name : Type = value;`
    Local {
        name: String,
        type_name: Option<String>,
        value: Option<Formula>,
    },
    /// `assign target := value;`
    Assign { target: Formula, value: Formula },
    /// `if condition { ... } else { ... }`
    If {
        condition: Formula,
        then_body: Vec<BodyStep>,
        else_body: Option<Vec<BodyStep>>,
    },
    /// `while condition { ... } until condition;` (`loop` without `condition`)
    While {
        condition: Option<Formula>,
        body: Vec<BodyStep>,
        until: Option<Formula>,
    },
    /// `for var in sequence { ... }`
    For {
        var: String,
        sequence: Formula,
        body: Vec<BodyStep>,
    },
    /// `send payload via port to target;`
    Send {
        payload: Option<Formula>,
        via: Option<Formula>,
        to: Option<Formula>,
    },
    /// `accept name : Item;`, `accept after 1.0 [s];`
    Accept {
        name: Option<String>,
        item_type: Option<String>,
        trigger: Option<TimedTrigger>,
        via: Option<Formula>,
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
    pub value: Formula,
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
    let mut out = Formula::from(text);
    out.rename(|n| {
        let fields = roots.iter().filter(|(root, _)| n.owner == Some(root));
        let mut names = fields.flat_map(|(_, renamed)| *renamed);
        let name = names.find(|(written, _)| *written == n.text);
        name.map(|(_, name)| name.to_string())
    });
    out.to_string()
}

/// The text of `accept after`: a number needs its `unit` there, a quantity (`""`) has it.
#[doc(hidden)]
pub fn after_text(text: String, unit: &str, roots: &[(&str, &[UnitOfField])]) -> String {
    let text = Formula::from(text);
    let is_quantity = text.names().iter().any(|n| {
        let mut fields = roots.iter().filter(|(root, _)| n.owner == Some(root));
        fields.any(|(_, f)| f.iter().any(|f| f.is_quantity && f.sysml == n.text))
    });
    match is_quantity || unit.is_empty() {
        true => text.to_string(),
        false => format!("{text} [{unit}]"),
    }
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
fn qualify(value: &str, hidden: &[&str], owner: &str) -> Formula {
    let mut value = Formula::from(value);
    value.rename(|n| {
        let is_hidden = hidden.contains(&n.text.trim_matches('\''));
        let is_root = n.owner.is_none() && !n.is_called;
        (is_root && is_hidden).then(|| format!("{owner}::{}", n.text))
    });
    value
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
