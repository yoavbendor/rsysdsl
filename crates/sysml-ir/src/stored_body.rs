//! The body of an action in JSON. Older files have a list of actions apart from any other body, with its
//! start and end as marks: it is still read.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{ActionNode, ActionUsage, BodyStep};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Stored {
    body: Vec<BodyStep>,
    subactions: Vec<ActionUsage>,
    has_initial_start: bool,
    steps: Vec<ListedAction>,
    has_done: bool,
}

#[derive(Deserialize)]
struct ListedAction {
    name: String,
    type_name: Option<String>,
    is_then: bool,
}

pub fn serialize<S: Serializer>(body: &[BodyStep], to: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Body<'a> {
        #[serde(skip_serializing_if = "<[_]>::is_empty")]
        body: &'a [BodyStep],
    }
    Body { body }.serialize(to)
}

pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<BodyStep>, D::Error> {
    let stored = Stored::deserialize(from)?;
    let part = |usage| BodyStep {
        is_then: false,
        node: ActionNode::Perform(Box::new(usage)),
    };
    let mut body: Vec<_> = stored.subactions.into_iter().map(part).collect();
    body.extend(stored.has_initial_start.then(BodyStep::start));
    let step = |a: ListedAction| BodyStep::action(a.name, a.type_name, a.is_then);
    body.extend(stored.steps.into_iter().map(step));
    body.extend(stored.has_done.then(BodyStep::done));
    body.extend(stored.body);
    Ok(body)
}

#[cfg(test)]
mod tests {
    use crate::{ActionDef, ActionUsage, BodyStep};

    /// As files had it that were written before there was one way to store the steps.
    #[test]
    fn older_files_are_read() {
        let part = r#"{"name": "warm", "type_name": null, "multiplicity": null, "redefines": [],
            "has_initial_start": false, "steps": [], "has_done": false, "doc": null}"#;
        let old = format!(
            r#"{{"name": "Bake", "is_abstract": false, "doc": null, "specializes": [], "params": [],
            "subactions": [{part}], "has_initial_start": true, "has_done": true, "refinements": [],
            "steps": [{{"name": "heat", "type_name": "Heat", "is_then": true}}]}}"#
        );
        let read: ActionDef = serde_json::from_str(&old).unwrap();
        let body = vec![
            BodyStep::action("warm".into(), None, false),
            BodyStep::start(),
            BodyStep::action("heat".into(), Some("Heat".into()), true),
            BodyStep::done(),
        ];
        assert_eq!(read.body, body);

        let new = serde_json::to_string(&read).unwrap();
        assert!(
            !new.contains("steps") && new.contains("\"body\":["),
            "{new}"
        );
        assert_eq!(serde_json::from_str::<ActionDef>(&new).unwrap(), read);
        let empty = serde_json::to_string(&ActionUsage::default()).unwrap();
        assert!(!empty.contains("body"), "{empty}");
        assert_eq!(
            serde_json::from_str::<ActionUsage>(&empty).unwrap(),
            ActionUsage::default()
        );
    }
}
