//! The steps of an action as boxes and arrows.

use std::collections::BTreeSet;

use sysml_ir::{ActionDef, ActionNode, ActionUsage};

use super::{ViewerActivityAction, ViewerActivityDiagram, ViewerActivityFlow, ViewerActivityState};

struct Boxes {
    diagram: ViewerActivityDiagram,
    names: BTreeSet<String>,
    /// What stands before the step.
    previous: Option<String>,
}

pub(super) fn diagram(
    a: &ActionDef,
    inputs: Vec<String>,
    outputs: Vec<String>,
) -> ViewerActivityDiagram {
    let mut boxes = Boxes {
        diagram: ViewerActivityDiagram {
            name: a.name.clone(),
            actions: Vec::new(),
            decisions: Vec::new(),
            flows: Vec::new(),
            states: Vec::new(),
        },
        names: BTreeSet::new(),
        previous: None,
    };
    for step in &a.body {
        boxes.node(&step.node, step.is_then);
    }
    // Nothing but a start and an end: the action itself.
    if boxes.diagram.actions.is_empty() {
        boxes.diagram.actions.push(ViewerActivityAction {
            inputs,
            outputs,
            is_definition: Some(true),
            ..action(&a.name, "action")
        });
    }
    boxes.diagram
}

fn action(name: &str, kind: &str) -> ViewerActivityAction {
    ViewerActivityAction {
        name: name.to_string(),
        kind: kind.to_string(),
        id: Some(name.to_string()),
        inputs: Vec::new(),
        outputs: Vec::new(),
        parent: None,
        is_definition: Some(false),
    }
}

/// What a step is called and its kind.
fn label(node: &ActionNode) -> Option<(String, &str)> {
    let with = |what: &str, value: &dyn std::fmt::Display| format!("{what} {value}");
    Some(match node {
        ActionNode::Perform(usage) => {
            let ActionUsage {
                name, type_name, ..
            } = &**usage;
            (name.clone(), type_name.as_deref().unwrap_or("action"))
        }
        ActionNode::Assign { target, value } => (format!("{target} := {value}"), "assign"),
        ActionNode::If { condition, .. } => (with("if", condition), "if"),
        ActionNode::While { condition, .. } => match condition {
            Some(condition) => (with("while", condition), "while"),
            None => ("loop".to_string(), "loop"),
        },
        ActionNode::For { var, sequence, .. } => (format!("for {var} in {sequence}"), "for"),
        ActionNode::Send { payload, to, .. } => {
            let payload = payload.as_ref().map(|p| with("send", p));
            let to = to.as_ref().map(|to| with("to", to));
            let words = payload.into_iter().chain(to);
            (words.collect::<Vec<_>>().join(" "), "send")
        }
        ActionNode::Accept {
            item_type, trigger, ..
        } => match trigger {
            Some(trigger) => (with("accept", trigger), "accept"),
            None => (with("accept", item_type.as_ref()?), "accept"),
        },
        ActionNode::Control { kind, name } => {
            let name = if name.is_empty() {
                kind.keyword()
            } else {
                name
            };
            (name.to_string(), kind.keyword())
        }
        ActionNode::First(_)
        | ActionNode::Succession { .. }
        | ActionNode::Guarded { .. }
        | ActionNode::Local { .. } => return None,
    })
}

impl Boxes {
    fn node(&mut self, node: &ActionNode, is_then: bool) {
        match node {
            ActionNode::First(name) => {
                self.state(name);
                self.previous = Some(name.clone());
            }
            ActionNode::Succession { source, target } => {
                self.state(target);
                let from = source.clone().or(self.previous.clone());
                self.flow(from, target, None);
            }
            ActionNode::Guarded { condition, target } => {
                self.state(target);
                let guard = condition
                    .as_ref()
                    .map_or("else".into(), ToString::to_string);
                self.flow(self.previous.clone(), target, Some(guard));
            }
            _ => {
                let Some((mut name, kind)) = label(node) else {
                    return;
                };
                // The same step twice is two boxes; an action has one, whatever leads to it.
                while !matches!(node, ActionNode::Perform(_)) && self.names.contains(&name) {
                    name.push('\'');
                }
                if self.names.insert(name.clone()) {
                    self.diagram.actions.push(action(&name, kind));
                }
                if is_then {
                    self.flow(self.previous.clone(), &name, None);
                }
                self.previous = Some(name);
            }
        }
    }

    /// `start` and `done` are no actions of the model.
    fn state(&mut self, name: &str) {
        let kind = match name {
            "start" => "initial",
            "done" => "final",
            _ => return,
        };
        if self.names.insert(name.to_string()) {
            self.diagram.states.push(ViewerActivityState {
                name: name.to_string(),
                kind: kind.to_string(),
            });
        }
    }

    fn flow(&mut self, from: Option<String>, to: &str, guard: Option<String>) {
        let to = to.to_string();
        self.diagram
            .flows
            .extend(from.map(|from| ViewerActivityFlow {
                from,
                to,
                condition: None,
                guard,
            }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sysml_ir::{BodyStep, Formula, TimedTrigger, TriggerKind};

    #[test]
    fn every_step_is_drawn() {
        let formula = |text: &str| Formula::from(text);
        let step = |is_then, node| BodyStep { is_then, node };
        let set = ActionNode::Assign {
            target: formula("oven.on"),
            value: formula("true"),
        };
        let wait = ActionNode::Accept {
            name: None,
            item_type: None,
            trigger: Some(TimedTrigger::new(TriggerKind::After, "1 [s]")),
            via: None,
        };
        let guarded = ActionNode::Guarded {
            condition: Some(formula("oven.hot")),
            target: "heat".into(),
        };
        let bake = ActionDef {
            name: "Bake".into(),
            body: vec![
                BodyStep::action("light".into(), None, false),
                BodyStep::start(),
                BodyStep::action("heat".into(), Some("Heat".into()), true),
                step(true, set.clone()),
                step(true, set),
                step(true, wait),
                step(false, guarded),
                BodyStep::done(),
            ],
            ..ActionDef::default()
        };
        let drawn = diagram(&bake, Vec::new(), Vec::new());
        let boxes = drawn
            .actions
            .iter()
            .map(|a| (a.name.as_str(), a.kind.as_str()));
        let expected = [
            ("light", "action"),
            ("heat", "Heat"),
            ("oven.on := true", "assign"),
            ("oven.on := true'", "assign"),
            ("accept after 1 [s]", "accept"),
        ];
        assert_eq!(boxes.collect::<Vec<_>>(), expected);
        let arrow = |f: &ViewerActivityFlow| match &f.guard {
            Some(guard) => format!("{} -> {} if {guard}", f.from, f.to),
            None => format!("{} -> {}", f.from, f.to),
        };
        let expected = [
            "start -> heat",
            "heat -> oven.on := true",
            "oven.on := true -> oven.on := true'",
            "oven.on := true' -> accept after 1 [s]",
            "accept after 1 [s] -> heat if oven.hot",
            "accept after 1 [s] -> done",
        ];
        assert_eq!(drawn.flows.iter().map(arrow).collect::<Vec<_>>(), expected);
        assert_eq!(drawn.states.len(), 2);
    }
}
