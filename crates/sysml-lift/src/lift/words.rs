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
    PartDef,
    /// A part that is used, or a snapshot of one: these have snapshots and time slices.
    Part,
    MetadataDef,
    ConnectionDef,
    InterfaceDef,
    /// A connection or an interface that is used.
    Link,
    Enum,
    Other,
}

impl Holder {
    /// The members are parameters.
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
            if let Some(u) = declared(m) {
                lost.extend(usage_words(m, u, holder));
                lost.extend(lost_parts(m, u, holder));
            }
            lost.extend(lost_visibility(m, holder));
            for word in lost {
                let detail = format!("the element is read without its `{word}`");
                self.record(at, m.span.start, "word", detail);
            }
            let (body, holder) = match &m.kind {
                MemberKind::Usage(u) => (&u.body, usage_holder(u)),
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
        DefKind::Part => Holder::PartDef,
        DefKind::Metadata => Holder::MetadataDef,
        DefKind::Connection => Holder::ConnectionDef,
        DefKind::Interface => Holder::InterfaceDef,
        DefKind::Enum => Holder::Enum,
        _ => Holder::Other,
    }
}

fn usage_holder(u: &ast::Usage) -> Holder {
    use UsageKind::*;
    match u.kind {
        _ if u.prefix.portion.is_some() => Holder::Part,
        Action | Perform | State | Exhibit | IfNode | WhileLoop | ForLoop => Holder::Behavior,
        Calc | Constraint => Holder::Calc,
        Analysis => Holder::Analysis,
        Connection | Interface => Holder::Link,
        Part => Holder::Part,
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
        (_, Default | Enum, Holder::Enum) => &[],
        (_, Default | Part | Port, Holder::InterfaceDef) if u.prefix.is_end => &["[n]"],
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
        (_, Default, Holder::Link) if u.prefix.is_end => return None,
        (_, Attribute | Default | Enum, _) => &[":>", ":>>", "[n]", VALUE, DEFAULT, ":="],
        (_, Part | Ref, _) => &["second type", ":>", ":>>", "[n]", VALUE, DEFAULT],
        (_, Item | Port, _) => &[":>", ":>>", "[n]"],
        (_, Occurrence, _) => &["second type", ":>", ":>>", "[n]"],
        (_, Action | Perform, _) => &[":>", ":>>", "[n]", "::>"],
        (_, State | Exhibit, _) => &[],
        (_, Requirement, _) => &[":>", "[n]"],
        (_, Connection | Interface | Flow, _) => &[":>", "[n]"],
        (_, Satisfy, _) => &["::>"],
        (_, Calc | Analysis | View, _) => &[],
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
    ];
    only_lost(there, kept)
}

fn lost_visibility(m: &ast::Member, holder: Holder) -> Option<&'static str> {
    let keeps_private = match &m.kind {
        MemberKind::Import(_) => return None,
        MemberKind::Usage(u) => kept_words(u, holder).contains(&"private"),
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
    let there = [
        (d.prefix.is_abstract, "abstract"),
        (d.prefix.is_variation, "variation"),
        (d.prefix.is_individual, "individual"),
        (!d.prefix.metadata.is_empty(), "#metadata"),
        (d.id.short_name.is_some(), "<shortName>"),
    ];
    let kept: &[_] = match d.kind {
        Part => &["abstract", "variation", "individual"],
        Requirement | Metadata => &["abstract", "<shortName>"],
        Calc => &["<shortName>"],
        Analysis | Verification | Enum => &[],
        _ => &["abstract"],
    };
    only_lost(there, kept)
}

/// The words before and after a usage that the model has a place for.
fn kept_words(u: &ast::Usage, holder: Holder) -> &'static [&'static str] {
    use UsageKind::*;
    const DIRECTION: &str = "in/out";
    let is_link = matches!(
        holder,
        Holder::ConnectionDef | Holder::InterfaceDef | Holder::Link
    );
    match u.kind {
        _ if u.prefix.is_end && is_link => &["end", "ref"],
        _ if u.prefix.portion.is_some() && holder == Holder::Part => &["snapshot/timeslice"],
        State if holder == Holder::Behavior => &[],
        _ if holder.has_parameters() && u.prefix.direction.is_some() => &[DIRECTION],
        Attribute | Default | Enum => match holder {
            Holder::Enum => &[],
            _ if holder.has_parameters() => &[],
            Holder::MetadataDef => &[DIRECTION, "ordered", "nonunique", "<shortName>"],
            _ => &["private", DIRECTION, "ordered", "nonunique", "<shortName>"],
        },
        Part | Ref => match holder {
            Holder::ConnectionDef => &["ref"],
            Holder::PartDef if u.kind == Part => &["individual", "ref", "ordered", "variant"],
            // `ref part target : Fan;`: what a state machine is about.
            Holder::Behavior => &["ref"],
            _ if holder.has_parameters() => &[],
            _ => &["individual", "ref", "ordered"],
        },
        Item => &[DIRECTION],
        Connection | Interface => &["abstract", "nonunique"],
        Flow => &["abstract", "nonunique", "#metadata"],
        Requirement => &["ref", "<shortName>"],
        Calc => &["<shortName>"],
        _ => &[],
    }
}

/// The words of `u` that are there and not kept.
fn usage_words(m: &ast::Member, u: &ast::Usage, holder: Holder) -> Vec<&'static str> {
    let (prefix, declaration) = (&u.prefix, &u.declaration);
    let crosses = |s: &FeatureSpecialization| matches!(s, FeatureSpecialization::Crosses(_));
    let ends = match &u.detail {
        ast::UsageDetail::Connector { ends } => ends.as_slice(),
        _ => &[],
    };
    let there = [
        (prefix.is_abstract, "abstract"),
        (prefix.is_derived, "derived"),
        (prefix.is_constant, "constant"),
        (prefix.is_individual, "individual"),
        (prefix.is_ref, "ref"),
        (prefix.direction.is_some(), "in/out"),
        (prefix.is_end, "end"),
        (prefix.portion.is_some(), "snapshot/timeslice"),
        (prefix.end_cross.is_some(), "cross feature"),
        (prefix.is_variation, "variation"),
        (prefix.is_variant, "variant"),
        (!prefix.metadata.is_empty(), "#metadata"),
        (declaration.is_ordered, "ordered"),
        (declaration.is_nonunique, "nonunique"),
        (declaration.id.short_name.is_some(), "<shortName>"),
        (declaration.specializations.iter().any(crosses), "crosses"),
        (
            ends.iter().any(|e| e.multiplicity.is_some()),
            "[multiplicity] of an end",
        ),
    ];
    match m.kind {
        MemberKind::Usage(_) => only_lost(there, kept_words(u, holder)),
        _ => only_lost(there, &[]),
    }
}

fn only_lost<const N: usize>(there: [(bool, &'static str); N], kept: &[&str]) -> Vec<&'static str> {
    let there = there.into_iter().filter(|(is_there, _)| *is_there);
    let parts = there.map(|(_, part)| part);
    parts.filter(|part| !kept.contains(part)).collect()
}
