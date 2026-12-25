//! The small words of SysML (`ordered`, `private`, `<shortName>`) and the parts of a declaration
//! (`:> x`, `[2]`, `= 1`) that the model has no place for. The element is read without them, so they are
//! listed as not read.

use super::*;
use ast::{DefKind, FeatureSpecialization, MemberKind, UsageKind, Visibility};

/// What holds the members.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Holder {
    ActionDef,
    /// An action, a perform, a loop or a state: its parameters are arguments.
    Behavior,
    Calc,
    Analysis,
    /// Whether a member is a `ref` is read.
    ConnectionDef,
    InterfaceDef,
    Enum,
    Other,
}

impl Holder {
    /// The members are parameters: their direction is read.
    fn has_parameters(self) -> bool {
        use Holder::*;
        matches!(self, ActionDef | Behavior | Calc | Analysis)
    }

    /// A comment in it becomes part of its documentation.
    fn makes_comments_docs(self) -> bool {
        self.has_parameters() || self == Holder::Enum
    }
}

impl LifterCtx {
    /// To be called when the members are read: one that is on the list already is left out.
    pub(super) fn report_words(&mut self, at: Place, members: &[ast::Member], holder: Holder) {
        for m in members {
            if self.not_read.contains(&m.span.start) {
                continue;
            }
            let mut lost = lost_words(m, holder);
            lost.extend(declared(m).map_or(Vec::new(), |u| lost_parts(m, u, holder)));
            lost.extend(lost_visibility(m));
            for word in lost {
                let detail = format!("the element is read without its `{word}`");
                self.record(at, m.span.start, "word", detail);
            }
            let (body, holder) = match &m.kind {
                MemberKind::Usage(u) => (&u.body, usage_holder(u.kind)),
                MemberKind::StateSubaction {
                    action: Some(u), ..
                } => (&u.body, Holder::Behavior),
                MemberKind::Objective(u) => (&u.body, Holder::Other),
                MemberKind::Definition(d) => (&d.body, def_holder(d.kind)),
                _ => continue,
            };
            self.report_words(at, body.as_deref().unwrap_or_default(), holder);
        }
    }
}

fn def_holder(kind: DefKind) -> Holder {
    match kind {
        DefKind::Action => Holder::ActionDef,
        DefKind::State => Holder::Behavior,
        DefKind::Calc | DefKind::Constraint => Holder::Calc,
        DefKind::Analysis | DefKind::Verification | DefKind::Case => Holder::Analysis,
        DefKind::Connection => Holder::ConnectionDef,
        DefKind::Interface => Holder::InterfaceDef,
        DefKind::Enum => Holder::Enum,
        _ => Holder::Other,
    }
}

fn usage_holder(kind: UsageKind) -> Holder {
    use UsageKind::*;
    match kind {
        Action | Perform | State | Exhibit | IfNode | WhileLoop | ForLoop => Holder::Behavior,
        Calc | Constraint => Holder::Calc,
        Analysis => Holder::Analysis,
        _ => Holder::Other,
    }
}

/// What the member declares.
fn declared(m: &ast::Member) -> Option<&ast::Usage> {
    match &m.kind {
        MemberKind::Usage(u) | MemberKind::Subject(u) | MemberKind::Return(u) => Some(u),
        MemberKind::RequirementVerification(u) => Some(u),
        MemberKind::StateSubaction { action, .. } => action.as_ref(),
        _ => None,
    }
}

/// The parts of a declaration that the model has a place for, as the words that [`lost_parts`] uses
/// (`one :>`: the first of them).
/// The kinds that are not here are not read at all, or keep everything.
fn kept_parts(m: &ast::Member, u: &ast::Usage, holder: Holder) -> Option<&'static [&'static str]> {
    use UsageKind::*;
    const VALUE: &str = "= value";
    const DEFAULT: &str = "default";
    const ONE: &str = "one :>";
    Some(match (&m.kind, u.kind, holder) {
        (MemberKind::Subject(_), ..) => &[],
        (MemberKind::Return(_), ..) => &["[n]", VALUE, ONE],
        (MemberKind::RequirementVerification(_), ..) => &["::>"],
        (MemberKind::StateSubaction { .. }, ..) => &[":>", ":>>", "[n]", "::>"],
        (_, Default | Enum, Holder::Enum) => &["<shortName>"],
        (_, Default | Part, Holder::InterfaceDef) if u.prefix.is_end => &["[n]"],
        (_, Port, Holder::InterfaceDef) if u.prefix.is_end => &["[n]"],
        (_, Part | Ref | Default, Holder::ConnectionDef) if !is_attribute(u) => &[":>", "[n]"],
        (_, _, Holder::ActionDef) if u.prefix.direction.is_some() => &[],
        (_, Attribute, Holder::ActionDef | Holder::Behavior) => &[VALUE],
        (_, Default, Holder::Behavior) => &[":>", ":>>", "::>", "[n]", VALUE],
        (_, Attribute | Default, Holder::Analysis) => &[":>", ":>>", "[n]", VALUE, DEFAULT],
        (_, Attribute | Default, Holder::Calc)
            if u.prefix.direction == Some(ast::FeatureDirection::In) =>
        {
            &["[n]", VALUE, DEFAULT, ONE]
        }
        (_, Attribute | Default, Holder::Calc) => &[VALUE],
        // `end cause ::> a;`: an end of a connection.
        (_, Default, Holder::Other) if u.prefix.is_end => return None,
        (_, Attribute | Default | Enum, _) => {
            &[":>", ":>>", "[n]", VALUE, DEFAULT, ":=", "<shortName>"]
        }
        (_, Part | Ref, _) => &["second type", ":>", ":>>", "[n]", VALUE, DEFAULT],
        (_, Item | Port, _) => &[":>", ":>>", "[n]"],
        (_, Occurrence, _) if u.prefix.portion.is_some() => &["second type", ":>", ":>>", "[n]"],
        (_, Action | Perform, _) => &[":>", ":>>", "[n]", "::>", "<shortName>"],
        (_, State | Exhibit, _) => &[],
        (_, Requirement, _) => &[":>", "[n]", "<shortName>"],
        (_, Connection | Interface | Flow, _) => &[":>", "[n]"],
        (_, Satisfy, _) => &["::>"],
        (_, Calc | Analysis | View, _) => &["<shortName>"],
        _ => return None,
    })
}

/// The parts of the declaration `u` that are there and not kept.
fn lost_parts(m: &ast::Member, u: &ast::Usage, holder: Holder) -> Vec<&'static str> {
    use FeatureSpecialization::{Redefines, References, Subsets, TypedBy};
    let Some(kept) = kept_parts(m, u, holder) else {
        return Vec::new();
    };
    let declaration = &u.declaration;
    let has = |is: fn(&FeatureSpecialization) -> bool| declaration.specializations.iter().any(is);
    let is_initial = |v: &ast::FeatureValue| {
        matches!(
            v.kind,
            ast::ValueKind::Initial | ast::ValueKind::DefaultInitial
        )
    };
    let is_initial = u.value.as_deref().is_some_and(is_initial);
    // Of a usage, `usage_words` lists the short name.
    let is_usage = matches!(m.kind, MemberKind::Usage(_));
    let keeps_subset = kept.contains(&"one :>") && all_subsets(declaration).len() == 1;
    let there = [
        (
            has(|s| matches!(s, TypedBy(_))) && holder == Holder::Enum,
            "type",
        ),
        (all_typed_by(declaration).len() > 1, "second type"),
        (has(|s| matches!(s, Subsets(_))) && !keeps_subset, ":>"),
        (has(|s| matches!(s, Redefines(_))), ":>>"),
        (has(|s| matches!(s, References(_))), "::>"),
        (declaration.multiplicity.is_some(), "[n]"),
        (u.value.is_some(), "= value"),
        (is_default(u), "default"),
        (is_initial, ":="),
        (
            declaration.id.short_name.is_some() && !is_usage,
            "<shortName>",
        ),
    ];
    only_lost(there.map(|(is_there, part)| (is_there && !kept.contains(&part), part)))
}

fn lost_visibility(m: &ast::Member) -> Option<&'static str> {
    let keeps_private = match &m.kind {
        MemberKind::Import(_) => return None,
        MemberKind::Usage(u) => is_attribute(u),
        _ => false,
    };
    match m.visibility? {
        Visibility::Public => None,
        Visibility::Private => (!keeps_private).then_some("private"),
        Visibility::Protected => Some("protected"),
    }
}

fn lost_words(m: &ast::Member, holder: Holder) -> Vec<&'static str> {
    match &m.kind {
        MemberKind::Usage(u) => usage_words(u, holder),
        MemberKind::Definition(d) => definition_words(d),
        MemberKind::Import(i) => Vec::from_iter(i.is_import_all.then_some("all")),
        MemberKind::Doc(d) => Vec::from_iter(d.locale.is_some().then_some("locale")),
        MemberKind::Comment(c) => {
            let about = (!c.about.is_empty()).then_some("about");
            let locale = c.locale.is_some().then_some("locale");
            let is_doc = holder.makes_comments_docs() && c.id.name.is_some();
            let name = is_doc.then_some("name");
            about.into_iter().chain(locale).chain(name).collect()
        }
        _ => Vec::new(),
    }
}

fn definition_words(d: &ast::Definition) -> Vec<&'static str> {
    use DefKind::*;
    let keeps_abstract = !matches!(d.kind, Calc | Analysis | Verification);
    let keeps_short_name = matches!(d.kind, Requirement | Metadata | Calc);
    let lost = [
        (d.prefix.is_abstract && !keeps_abstract, "abstract"),
        (d.prefix.is_individual && d.kind != Part, "individual"),
        (
            d.id.short_name.is_some() && !keeps_short_name,
            "<shortName>",
        ),
    ];
    only_lost(lost)
}

fn usage_words(u: &ast::Usage, holder: Holder) -> Vec<&'static str> {
    use UsageKind::*;
    let (prefix, declaration) = (&u.prefix, &u.declaration);
    let is_part = matches!(u.kind, Part | Ref);
    let is_link = matches!(u.kind, Connection | Interface | Flow);
    let has_direction = prefix.direction.is_some() && !holder.has_parameters();
    let keeps_ref = is_part || prefix.is_end || holder == Holder::ConnectionDef;
    let keeps_short_name = matches!(u.kind, Requirement | Calc)
        || u.kind == Enum && holder != Holder::Enum
        || is_attribute(u) && !holder.has_parameters();
    let crosses = |s: &FeatureSpecialization| matches!(s, FeatureSpecialization::Crosses(_));
    let ends = match &u.detail {
        ast::UsageDetail::Connector { ends } => ends.as_slice(),
        _ => &[],
    };
    let lost = [
        (prefix.is_abstract && !is_link, "abstract"),
        (prefix.is_derived, "derived"),
        (prefix.is_constant, "constant"),
        (prefix.is_individual && !is_part, "individual"),
        (prefix.is_ref && !keeps_ref, "ref"),
        (has_direction && (is_part || u.kind == Port), "in/out"),
        (
            declaration.is_ordered && !is_part && !is_attribute(u),
            "ordered",
        ),
        (
            declaration.is_nonunique && !is_attribute(u) && !is_link,
            "nonunique",
        ),
        (
            declaration.id.short_name.is_some() && !keeps_short_name,
            "<shortName>",
        ),
        (declaration.specializations.iter().any(crosses), "crosses"),
        (
            ends.iter().any(|e| e.multiplicity.is_some()),
            "[multiplicity] of an end",
        ),
    ];
    only_lost(lost)
}

fn only_lost<const N: usize>(words: [(bool, &'static str); N]) -> Vec<&'static str> {
    let lost = words.into_iter().filter(|(is_lost, _)| *is_lost);
    lost.map(|(_, word)| word).collect()
}
