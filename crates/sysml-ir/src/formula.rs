//! An expression in a model: a constraint, a value, a guard, a step of a calculation.

use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;
use std::sync::OnceLock;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::expr::{name_len, parse_expr, word_len, Expr, ParseError, KEYWORDS};
use crate::names::segments;

/// An expression as its author wrote it. [`Formula::tree`] is what it says; it is made from the
/// text once, when it is first asked for. In a file, and for `Deref`, a formula is its text.
///
/// ```
/// let limit = sysml_ir::Formula::from("mass <= 2 * maxMass");
/// assert!(limit.tree().is_ok());
/// assert!(limit.starts_with("mass"));
/// ```
#[derive(Clone, Default)]
pub struct Formula {
    text: String,
    tree: OnceLock<Result<Expr, ParseError>>,
}

/// A name in a formula.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NameIn<'a> {
    /// `mass`, `Left::Motor` or `'LM-5'`, as written.
    pub text: &'a str,
    /// `car.motor` for the `load` in `car.motor.load`.
    pub owner: Option<&'a str>,
    /// `f` in `f(x)`.
    pub is_called: bool,
    at: usize,
}

impl Formula {
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// What the formula says, or why it cannot be read: SysML has more than [`Expr`] can hold.
    pub fn tree(&self) -> Result<&Expr, &ParseError> {
        self.tree.get_or_init(|| parse_expr(&self.text)).as_ref()
    }

    /// Every name in it, also when there is no tree. Not what is in a text or a unit.
    pub fn names(&self) -> Vec<NameIn<'_>> {
        let (text, mut at) = (&self.text[..], 0);
        let (mut names, mut path): (Vec<NameIn>, _) = (Vec::new(), 0);
        while let Some(c) = text[at..].chars().next() {
            let rest = &text[at..];
            let name = name_len(rest);
            let len = match c {
                '"' => closing(rest, '"'),
                '[' => closing(rest, ']'),
                '0'..='9' => word_len(rest),
                _ if name > 0 => name,
                _ => c.len_utf8(),
            };
            let is_name = name > 0 && !KEYWORDS.contains(&&rest[..len]);
            if is_name {
                let owner = text[path..at].trim().strip_suffix('.');
                let owner = owner.map(str::trim_end);
                names.push(NameIn {
                    text: &rest[..len],
                    owner,
                    is_called: rest[len..].trim_start().starts_with('('),
                    at,
                });
            } else if c != '.' && !c.is_whitespace() {
                path = at + len;
            }
            at += len;
        }
        names
    }

    /// What it reads of `owner`: `battery.voltage` for `uav.battery.voltage` of `uav`.
    pub fn features_of(&self, owner: &str) -> Vec<String> {
        let Ok(tree) = self.tree() else {
            return Vec::new();
        };
        let (mut out, mut open) = (Vec::new(), vec![tree]);
        while let Some(e) = open.pop() {
            match e {
                Expr::Ref(path) if path.len() > 1 && path[0] == owner => {
                    out.push(path[1..].join("."));
                }
                _ => open.extend(e.parts()),
            }
        }
        out
    }

    /// Whether it calls the calculation `name`.
    pub fn calls(&self, name: &str) -> bool {
        let called = |n: &NameIn| n.is_called && segments(n.text).last() == Some(&name);
        self.names().iter().any(called)
    }

    /// Replaces each name for which `f` has another one.
    pub fn rename(&mut self, mut f: impl FnMut(&NameIn) -> Option<String>) {
        let place = |n: &NameIn| n.at..n.at + n.text.len();
        let new = |n: &NameIn| f(n).map(|name| (place(n), name));
        let new: Vec<_> = self.names().iter().filter_map(new).collect();
        if new.is_empty() {
            return;
        }
        let mut text = std::mem::take(&mut self.text);
        for (place, name) in new.into_iter().rev() {
            text.replace_range(place, &name);
        }
        *self = Formula::from(text);
    }

    /// Writes the features `power` and `motor.load` of `owner` as `Oven::power` and
    /// `Oven::motor.load`. In a body that has a `power` of its own only these mean the owner's.
    pub fn name_owner(&mut self, owner: &str) {
        let is_feature =
            |n: &NameIn| n.owner.is_none() && !n.is_called && segments(n.text).len() == 1;
        self.rename(|n| is_feature(n).then(|| format!("{owner}::{}", n.text)));
    }

    /// The reverse of [`Self::name_owner`].
    pub fn omit_owner(&mut self, owner: &str) {
        self.rename(|n| match segments(n.text)[..] {
            [of, feature] if n.owner.is_none() && of.trim_matches('\'') == owner => {
                Some(feature.to_string())
            }
            _ => None,
        });
    }

    /// As [`Self::rename`], for the names of definitions only: a qualified name, or the name of a
    /// call. A lone `load` is a feature of what is around the formula.
    pub(crate) fn rename_definitions(&mut self, mut f: impl FnMut(&str) -> Option<String>) {
        let is_definition = |n: &NameIn| n.is_called || segments(n.text).len() > 1;
        self.rename(|n| match n.owner.is_none() && is_definition(n) {
            true => f(n.text),
            false => None,
        });
    }
}

/// The length of the text up to and with the next `end`.
fn closing(text: &str, end: char) -> usize {
    text[1..].find(end).map_or(text.len(), |i| i + 2)
}

/// So that `formulas.join("; ")` works.
impl Borrow<str> for Formula {
    fn borrow(&self) -> &str {
        &self.text
    }
}

impl From<String> for Formula {
    fn from(text: String) -> Self {
        let tree = OnceLock::new();
        Formula { text, tree }
    }
}

impl From<&str> for Formula {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl Deref for Formula {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl fmt::Display for Formula {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.text.fmt(f)
    }
}

impl fmt::Debug for Formula {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.text, f)
    }
}

impl PartialEq for Formula {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl Eq for Formula {}

impl PartialEq<str> for Formula {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for Formula {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl Serialize for Formula {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.text.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Formula {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d).map(Formula::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_knows_its_names() {
        let f = Formula::from(
            "Left::f(car . motor.load, 'LM-5') <= 2e3 [kg] and x / car.load != \"no name\"",
        );
        let names: Vec<_> = f
            .names()
            .iter()
            .map(|n| (n.owner, n.text, n.is_called))
            .collect();
        assert_eq!(
            names,
            [
                (None, "Left::f", true),
                (None, "car", false),
                (Some("car"), "motor", false),
                (Some("car . motor"), "load", false),
                (None, "'LM-5'", false),
                (None, "x", false),
                (None, "car", false),
                (Some("car"), "load", false),
            ]
        );
        assert!(f.calls("f") && !f.calls("x"));
    }

    #[test]
    fn the_owner_of_features_can_be_named_and_omitted() {
        let own = "load + motor.load * scale(load) + Other::load";
        let mut f = Formula::from(own);
        f.name_owner("'LM-5'");
        assert_eq!(
            f.as_str(),
            "'LM-5'::load + 'LM-5'::motor.load * scale('LM-5'::load) + Other::load"
        );
        f.omit_owner("LM-5");
        assert_eq!(f.as_str(), own);
    }

    #[test]
    fn a_new_name_makes_a_new_tree() {
        let mut f = Formula::from("load + f(motor.load)");
        let old = f.tree().unwrap().clone();
        f.rename(|n| (n.text == "load" && n.owner.is_none()).then(|| "Car::load".into()));
        assert_eq!(f, "Car::load + f(motor.load)");
        assert_ne!(f.tree().unwrap(), &old);
        f.rename_definitions(|n| Some(format!("New::{n}")));
        assert_eq!(f, "New::Car::load + New::f(motor.load)");
    }

    #[test]
    fn what_the_tree_cannot_hold_is_still_a_formula() {
        let f = Formula::from("sensors->size()");
        assert!(f.tree().is_err());
        assert_eq!(serde_json::to_value(&f).unwrap(), "sensors->size()");
    }

    #[test]
    fn it_reads_every_form_that_a_model_uses() {
        use crate::expr::render;
        for (text, read) in [
            ("1..n + 1", "1..(n + 1)"),
            (
                "new Beep(volume = 2 * v, on = true)",
                "new Beep(volume = (2 * v), on = true)",
            ),
            ("new Beep()", "new Beep()"),
            ("Left::'LM-5'.load", "Left::LM-5.load"),
            ("größe / f(3.5E-2, b)", "(größe / f(0.035, b))"),
            ("if a ? 1 [kg] else -b", "(if a ? 1 [kg] else -b)"),
        ] {
            let formula = Formula::from(text);
            assert_eq!(formula.tree().map(render).as_deref(), Ok(read), "{text}");
        }
        for text in ["", "a +", "f(a,", "new Beep(1)", "'a", "1..", "a = b"] {
            assert!(Formula::from(text).tree().is_err(), "{text}");
        }
    }
}
