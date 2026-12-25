//! The small words of SysML (`ordered`, `private`, `<shortName>`) that the model has no place for.
//! The element is read without the word, so the word is listed as not read.

use super::*;
use ast::{DefKind, FeatureSpecialization, MemberKind, UsageKind, Visibility};

/// What holds the members.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Holder {
    /// The members are parameters: their direction is read.
    Behavior,
    /// Whether a member is a `ref` is read.
    ConnectionDef,
    Other,
}

impl LifterCtx {
    /// To be called when the members are read: one that is on the list already is left out.
    pub(super) fn report_words(&mut self, at: Place, members: &[ast::Member], holder: Holder) {
        for m in members {
            if self.not_read.contains(&m.span.start) {
                continue;
            }
            let mut lost = lost_words(m, holder);
            lost.extend(lost_visibility(m));
            for word in lost {
                let detail = format!("the element is read without its `{word}`");
                self.record(at, m.span.start, "word", detail);
            }
            let (body, holder) = match &m.kind {
                MemberKind::Usage(u) => (&u.body, usage_holder(u.kind)),
                MemberKind::Definition(d) => (&d.body, def_holder(d.kind)),
                _ => continue,
            };
            self.report_words(at, body.as_deref().unwrap_or_default(), holder);
        }
    }
}

fn def_holder(kind: DefKind) -> Holder {
    use DefKind::*;
    match kind {
        Action | State | Calc | Constraint | Analysis | Verification | Case => Holder::Behavior,
        Connection => Holder::ConnectionDef,
        _ => Holder::Other,
    }
}

fn usage_holder(kind: UsageKind) -> Holder {
    use UsageKind::*;
    match kind {
        Action | Perform | State | Exhibit | Calc | Constraint | Analysis => Holder::Behavior,
        _ => Holder::Other,
    }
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
            about.into_iter().chain(locale).collect()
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
    let has_direction = prefix.direction.is_some() && holder != Holder::Behavior;
    let keeps_ref = is_part || prefix.is_end || holder == Holder::ConnectionDef;
    let keeps_short_name = is_attribute(u) || matches!(u.kind, Requirement | Calc);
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
