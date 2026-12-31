//! The small words of SysML (`ordered`, `private`, `<shortName>`) and the parts of a declaration
//! (`:> x`, `[2]`, `= 1`) that the model has no place for. The element is read without them, so they are
//! listed as not read.

use super::{statements, *};
use ast::{DefKind, FeatureSpecialization, MemberKind, UsageKind, Visibility};

/// What holds the members.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Holder {
    ActionDef,
    /// An action, a perform, a loop or a state: its parameters are arguments.
    Behavior,
    /// The body of an `if` or a loop.
    Block,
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
    /// Metadata or `satisfy`: its members give values to attributes.
    Values,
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
            lost.extend(lost_visibility(m, holder));
            if let Some(u) = declared(m) {
                lost.extend(lost_in_usage(m, u, holder));
            }
            let is_derivation = |u: &ast::Usage| derivation(u).is_some();
            let is_derivation = declared(m).is_some_and(is_derivation);
            lost.retain(|word| !is_derivation || *word != "#metadata");
            for word in lost {
                let detail = format!("the element is read without its `{word}`");
                self.record(at, m.span.start, "word", detail);
            }
            match &m.kind {
                // The marks of its ends are what makes them so.
                MemberKind::Usage(_) if is_derivation => {}
                MemberKind::Usage(u) => self.report_inside(at, u, usage_holder(u)),
                MemberKind::StateSubaction {
                    action: Some(u), ..
                } => self.report_inside(at, u, Holder::Behavior),
                MemberKind::Objective(u) => self.report_inside(at, u, Holder::Other),
                MemberKind::Definition(d) => {
                    let body = d.body.as_deref().unwrap_or_default();
                    self.report_words(at, body, def_holder(d.kind));
                }
                _ => {}
            }
        }
    }

    /// The members of `u`, and of the actions in it.
    fn report_inside(&mut self, at: Place, u: &ast::Usage, holder: Holder) {
        self.report_words(at, u.body.as_deref().unwrap_or_default(), holder);
        for action in statements::inner_actions(u) {
            let holder = match u.kind {
                UsageKind::Transition => Holder::Behavior,
                _ => Holder::Block,
            };
            self.report_inside(at, action, holder);
        }
    }
}

/// Everything about `u` that has no place in the model, but for its members. `m` is the member that
/// holds it.
fn lost_in_usage(m: &ast::Member, u: &ast::Usage, holder: Holder) -> Vec<&'static str> {
    let mut lost = usage_words(m, u, holder);
    lost.extend(lost_parts(m, u, holder));
    lost.extend(statements::lost_in_statement(u));
    for action in statements::inner_actions(u) {
        lost.extend(lost_in_usage(m, action, Holder::Behavior));
    }
    lost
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
        Metadata | Satisfy => Holder::Values,
        Part => Holder::Part,
        _ => Holder::Other,
    }
}

/// What the member declares.
fn declared(m: &ast::Member) -> Option<&ast::Usage> {
    match &m.kind {
        MemberKind::Usage(u) | MemberKind::Subject(u) | MemberKind::Return(u) => Some(u),
        MemberKind::RequirementVerification(u) | MemberKind::Objective(u) => Some(u),
        MemberKind::Stakeholder(u) | MemberKind::Actor(u) | MemberKind::FramedConcern(u) => Some(u),
        MemberKind::RequirementConstraint { usage, .. } => Some(usage),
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
    const ATTRIBUTE: &[&str] = &[":>", ":>>", "[n]", VALUE, DEFAULT, ":="];
    Some(match (&m.kind, u.kind, holder) {
        _ if is_portion(u, holder) => &["second type", ":>", ":>>", "[n]"],
        (MemberKind::Subject(_) | MemberKind::Objective(_), ..) => &[],
        (MemberKind::Stakeholder(_) | MemberKind::Actor(_) | MemberKind::FramedConcern(_), ..) => {
            &[]
        }
        (MemberKind::Return(_), _, Holder::Analysis) => &[VALUE, ":>>"],
        (MemberKind::Return(_), ..) => &["[n]", VALUE, ONE],
        (MemberKind::RequirementVerification(_), ..) => &["::>"],
        (MemberKind::RequirementConstraint { .. }, ..) | (_, AssertConstraint, _) => &[],
        (_, Default | Enum, Holder::Enum) => &[],
        (_, _, Holder::InterfaceDef) if u.prefix.is_end => &["[n]"],
        (_, Part, Holder::PartDef) if u.prefix.is_variant => &[],
        (_, Part | Ref | Default, Holder::ConnectionDef) if !is_attribute(u) => &[":>", "[n]"],
        (_, _, Holder::ActionDef) if u.prefix.direction.is_some() => ATTRIBUTE,
        // `in :>> x = 1`: `x` is the name of the argument.
        _ if is_argument(u, holder) && u.declaration.id.name.is_none() => &[":>>", VALUE],
        _ if is_argument(u, holder) => &[VALUE],
        (_, Attribute, Holder::ActionDef | Holder::Behavior | Holder::Block) => &[VALUE],
        (_, Attribute | Default, Holder::Analysis) => &[":>", ":>>", "[n]", VALUE, DEFAULT],
        (_, Attribute | Default, Holder::Calc)
            if u.prefix.direction == Some(ast::FeatureDirection::In) =>
        {
            &["[n]", VALUE, DEFAULT, ONE]
        }
        (_, Attribute | Default, Holder::Calc) => &[VALUE],
        // `end cause ::> a;`: an end of a connection.
        (_, Default, Holder::Link) if u.prefix.is_end => return None,
        (_, Attribute | Default | Enum, _) => ATTRIBUTE,
        (_, Part | Ref, _) => &["second type", ":>", ":>>", "[n]", VALUE, DEFAULT],
        (_, Item | Port, _) => &[":>", ":>>", "[n]"],
        (_, Action | Perform | Accept | Send | Assign | IfNode | WhileLoop | ForLoop, _) => {
            &[":>", ":>>", "[n]", "::>"]
        }
        (_, Fork | Join | Merge | Decide | Succession | Transition, _) => &[],
        (_, Allocation | Binding, _) => &[],
        (_, State | Exhibit, _) => &[],
        (_, Requirement, _) => &[":>", "[n]"],
        (_, Connection | Interface | Flow, _) => &[":>", "[n]"],
        (_, Satisfy, _) => &["::>"],
        (_, Calc | Analysis | View, _) => &[],
        _ => return None,
    })
}

/// A snapshot or a time slice of a part.
fn is_portion(u: &ast::Usage, holder: Holder) -> bool {
    u.prefix.portion.is_some() && holder == Holder::Part
}

/// `in x = 1` in an action that is used, `x = 1` in metadata.
fn is_argument(u: &ast::Usage, holder: Holder) -> bool {
    match holder {
        Holder::Behavior => u.prefix.direction.is_some(),
        Holder::Values => is_attribute(u),
        _ => false,
    }
}

/// The model has a place for the name of `u`.
fn keeps_name(m: &ast::Member, u: &ast::Usage, holder: Holder) -> bool {
    let has_reference = first_references(&u.declaration).is_some();
    match (&m.kind, u.kind) {
        _ if is_portion(u, holder) => true,
        (MemberKind::Objective(_) | MemberKind::RequirementConstraint { .. }, _)
        | (_, UsageKind::AssertConstraint | UsageKind::Succession) => false,
        // `verify r;`: `r` is the requirement.
        (MemberKind::RequirementVerification(_), _) => !has_reference && type_of(u).is_none(),
        (_, UsageKind::Satisfy) => !has_reference,
        _ => true,
    }
}

/// The model has a place for the type of `u`.
fn keeps_type(m: &ast::Member, u: &ast::Usage, holder: Holder) -> bool {
    use UsageKind::*;
    match (&m.kind, u.kind, holder) {
        _ if is_portion(u, holder) => true,
        (MemberKind::Return(_) | MemberKind::Subject(_), ..) => true,
        (MemberKind::Stakeholder(_) | MemberKind::Actor(_) | MemberKind::FramedConcern(_), ..) => {
            true
        }
        (MemberKind::Objective(_) | MemberKind::RequirementConstraint { .. }, ..)
        | (_, AssertConstraint, _) => false,
        (MemberKind::RequirementVerification(_), ..) | (_, Satisfy, _) => {
            first_references(&u.declaration).is_none()
        }
        (_, _, Holder::Enum) => false,
        (_, Fork | Join | Merge | Decide | Succession | Transition, _) => false,
        (_, Allocation | Binding, _) => false,
        _ if is_argument(u, holder) => false,
        (_, Attribute | Default, Holder::Calc) => {
            u.prefix.direction == Some(ast::FeatureDirection::In)
        }
        _ => true,
    }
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
            declaration.id.name.is_some() && !keeps_name(m, u, holder),
            "name",
        ),
        (
            has(|s| matches!(s, TypedBy(_))) && !keeps_type(m, u, holder),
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
        MemberKind::Import(i) => only_lost(
            [
                (i.is_import_all, "all"),
                (!i.filters.is_empty(), "[filter]"),
            ],
            &[],
        ),
        MemberKind::Doc(d) => {
            let locale = (d.locale.is_some(), "locale");
            only_lost(names(&d.id, locale), &[])
        }
        MemberKind::Package(p) => {
            let metadata = (!p.metadata.is_empty(), "#metadata");
            only_lost(names(&p.id, metadata), &["name"])
        }
        MemberKind::Dependency(d) => {
            let metadata = (d.metadata.len() > 1, "#metadata");
            only_lost(names(&d.id, metadata), &[])
        }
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

/// The names in `id`, and one more thing that is there or not.
fn names(id: &ast::Identification, other: (bool, &'static str)) -> [(bool, &'static str); 3] {
    [
        (id.name.is_some(), "name"),
        (id.short_name.is_some(), "<shortName>"),
        other,
    ]
}

fn definition_words(d: &ast::Definition) -> Vec<&'static str> {
    use DefKind::*;
    let there = [
        (d.prefix.is_abstract, "abstract"),
        (d.prefix.is_variation, "variation"),
        (d.prefix.is_individual, "individual"),
        (!d.prefix.metadata.is_empty(), "#metadata"),
        (d.id.short_name.is_some(), "<shortName>"),
        (d.kind == Enum && !d.specializes.is_empty(), ":>"),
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
    const ATTRIBUTE: &[&str] = &["private", DIRECTION, "ordered", "nonunique", "<shortName>"];
    let is_link = matches!(
        holder,
        Holder::ConnectionDef | Holder::InterfaceDef | Holder::Link
    );
    match u.kind {
        _ if u.prefix.is_end && is_link => &["end", "ref"],
        _ if is_portion(u, holder) => &["snapshot/timeslice"],
        State if holder == Holder::Behavior => &[],
        _ if holder == Holder::ActionDef && u.prefix.direction.is_some() => ATTRIBUTE,
        _ if holder.has_parameters() && u.prefix.direction.is_some() => &[DIRECTION],
        Attribute | Default | Enum => match holder {
            Holder::Enum => &[],
            _ if holder.has_parameters() => &[],
            Holder::Values | Holder::Block => &[],
            Holder::MetadataDef => &[DIRECTION, "ordered", "nonunique", "<shortName>"],
            _ => ATTRIBUTE,
        },
        Part | Ref => match holder {
            Holder::ConnectionDef => &["ref"],
            // What a variant is stands in the definition that it names.
            Holder::PartDef if u.kind == Part && u.prefix.is_variant => &["variant"],
            // `ref part target : Fan;`: what a state machine is about.
            Holder::Behavior => &["ref"],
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
