//! What an action does, step by step, and what starts a transition besides an item: the parts of
//! SysML v2 behavior that both the emitted text and the running Rust come from.

use serde::{Deserialize, Serialize};
use sysml_core::{Fields, PartField, UnitOfField};

use crate::names::escape_sysml_name;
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
    /// `nodes` one after the other. An attribute is no step, so nothing comes before it.
    pub fn sequence(nodes: Vec<ActionNode>) -> Vec<BodyStep> {
        let step = |(i, node)| BodyStep {
            is_then: i > 0 && !matches!(node, ActionNode::Local { .. }),
            node,
        };
        nodes.into_iter().enumerate().map(step).collect()
    }

    /// `first start;`
    pub fn start() -> BodyStep {
        BodyStep {
            is_then: false,
            node: ActionNode::First("start".into()),
        }
    }

    /// `then done;`
    pub fn done() -> BodyStep {
        let target = "done".into();
        BodyStep {
            // The succession itself says `then`.
            is_then: false,
            node: ActionNode::Succession {
                source: None,
                target,
            },
        }
    }

    /// `then action name : Type;`
    pub fn action(name: String, type_name: Option<String>, is_then: bool) -> BodyStep {
        let usage = ActionUsage {
            name,
            type_name,
            ..ActionUsage::default()
        };
        BodyStep {
            is_then,
            node: ActionNode::Perform(Box::new(usage)),
        }
    }

    /// The action, if the step is one that is performed.
    pub fn performed(&self) -> Option<&ActionUsage> {
        match &self.node {
            ActionNode::Perform(usage) => Some(usage),
            _ => None,
        }
    }
}

/// `action a; first start; then action b : B; then done;`: a body that says no more than which
/// actions there are, as `#[sysml::action]` on a struct does.
#[derive(Debug, Default, PartialEq)]
pub struct ActionList<'a> {
    /// The parts of the action, in no order.
    pub parts: Vec<&'a ActionUsage>,
    pub has_start: bool,
    /// Each with a name and a type at most.
    pub steps: Vec<&'a BodyStep>,
    pub has_done: bool,
}

impl<'a> ActionList<'a> {
    /// A list of steps, with or without the start and the end.
    pub fn steps(body: &'a [BodyStep]) -> Option<Self> {
        let is_plain = |s: &BodyStep| {
            s.performed().is_some_and(|u| {
                let ActionUsage {
                    name, type_name, ..
                } = u.clone();
                *s == BodyStep::action(name, type_name, s.is_then)
            })
        };
        let has_start = body.first() == Some(&BodyStep::start());
        let steps = &body[usize::from(has_start)..];
        let has_done = steps.last() == Some(&BodyStep::done());
        let steps = &steps[..steps.len() - usize::from(has_done)];
        steps.iter().all(is_plain).then(|| Self {
            parts: Vec::new(),
            has_start,
            steps: steps.iter().collect(),
            has_done,
        })
    }

    /// Parts, which can only stand before the start of the steps, and steps. A single action with
    /// arguments is no part but a step: a call.
    pub fn parts_and_steps(body: &'a [BodyStep]) -> Option<Self> {
        let is_call = |s: &BodyStep| s.performed().is_some_and(|u| !u.arguments.is_empty());
        if matches!(body, [one] if is_call(one)) {
            return None;
        }
        let start = body.iter().position(|s| *s == BodyStep::start());
        let (parts, steps) = body.split_at(start.unwrap_or(body.len()));
        match (Self::unordered(parts), Self::steps(steps)) {
            (Some(parts), Some(steps)) => Some(Self {
                parts: parts.parts,
                ..steps
            }),
            _ => Self::steps(body),
        }
    }

    /// Actions in no order, whatever they say.
    pub fn unordered(body: &'a [BodyStep]) -> Option<Self> {
        let part = |s: &'a BodyStep| s.performed().filter(|_| !s.is_then);
        let parts = body.iter().map(part).collect::<Option<_>>()?;
        Some(Self {
            parts,
            ..Self::default()
        })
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
    Perform(Box<ActionUsage>),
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

/// Every action performed in `body`, those inside other steps included.
pub fn performed(body: &[BodyStep]) -> Vec<&ActionUsage> {
    let mut out = Vec::new();
    for step in body {
        match &step.node {
            ActionNode::Perform(usage) => {
                out.push(&**usage);
                out.extend(performed(&usage.body));
            }
            ActionNode::If {
                then_body,
                else_body,
                ..
            } => {
                out.extend(performed(then_body));
                out.extend(else_body.iter().flat_map(|b| performed(b)));
            }
            ActionNode::While { body, .. } | ActionNode::For { body, .. } => {
                out.extend(performed(body))
            }
            _ => {}
        }
    }
    out
}

/// The fields of what `path` (`target.settings`) leads to. `name` picks the name of a part that
/// the path has.
fn fields_at<'a>(
    path: &str,
    roots: &[(&str, &'a Fields)],
    name: fn(&PartField) -> &'static str,
) -> Option<&'a Fields> {
    let mut path = path.split('.').map(str::trim);
    let root = path.next()?;
    let mut fields = roots.iter().find(|(of, _)| *of == root)?.1;
    for step in path {
        fields = fields.parts.iter().find(|p| name(p) == step)?.fields;
    }
    Some(fields)
}

/// `text` with the real names of the fields of `roots`: `target.bootTimeS` becomes
/// `target.bootTime` (for generated code).
#[doc(hidden)]
pub fn with_field_names(text: &str, roots: &[(&str, &Fields)]) -> String {
    let mut out = Formula::from(text);
    out.rename(|n| {
        let fields = fields_at(n.owner?, roots, |part| part.written)?;
        let mut names = fields.renamed.iter();
        let (_, name) = names.find(|(written, _)| *written == n.text)?;
        Some(escape_sysml_name(name))
    });
    out.to_string()
}

/// The text of `accept after`: a number needs its `unit` there, a quantity (`""`) has it.
#[doc(hidden)]
pub fn after_text(text: String, unit: &str, roots: &[(&str, &Fields)]) -> String {
    let text = Formula::from(text);
    let is_quantity = text.names().iter().any(|n| {
        let of = n
            .owner
            .and_then(|of| fields_at(of, roots, |part| part.sysml));
        let is_it = |f: &UnitOfField| f.is_quantity && f.sysml == n.text;
        of.is_some_and(|fields| fields.units.iter().any(is_it))
    });
    match is_quantity || unit.is_empty() {
        true => text.to_string(),
        false => format!("{text} [{unit}]"),
    }
}

/// The arguments of a call of the action `A` in `owner`, in the order of its parameters.
fn bind<A: SysmlAction>(owner: &str, values: &[String]) -> Vec<Argument> {
    let params = A::action_params();
    let hidden: Vec<&str> = params.iter().filter_map(|p| p.known_as()).collect();
    let bind = |(p, value): (&crate::AttributeUsage, &String)| Argument {
        direction: p.direction.unwrap_or_default(),
        name: p.known_as().unwrap_or_default().to_string(),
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
    ActionNode::Perform(Box::new(perform_usage::<A>(type_name, owner, name, values)))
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
    use super::{qualify, with_field_names, Fields};

    #[test]
    fn fields_get_their_real_names() {
        const TARGET: Fields = Fields {
            renamed: &[("bootTimeS", "bootTime")],
            units: &[],
            parts: &[],
        };
        let names = |t| with_field_names(t, &[("target", &TARGET)]);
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
