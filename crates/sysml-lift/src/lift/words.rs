//! The small words of SysML (`ordered`, `private`, `<shortName>`) that the model has no place for.
//! The element is read without the word, so the word is listed as not read.

use super::*;
use ast::{DefKind, FeatureSpecialization, MemberKind, UsageKind, Visibility};

impl LifterCtx {
    /// `in_behavior`: the members are parameters, whose direction is always read.
    pub(super) fn report_words(&mut self, at: Place, members: &[ast::Member], in_behavior: bool) {
        for m in members {
            let mut lost = lost_words(m, in_behavior);
            lost.extend(lost_visibility(m));
            for word in lost {
                let detail = format!("the element is read without its `{word}`");
                self.not_lifted(at, m, "word", detail);
            }
            let (body, is_behavior) = match &m.kind {
                MemberKind::Usage(u) => (&u.body, is_behavior_usage(u.kind)),
                MemberKind::Definition(d) => (&d.body, is_behavior_def(d.kind)),
                _ => continue,
            };
            self.report_words(at, body.as_deref().unwrap_or_default(), is_behavior);
        }
    }
}

fn is_behavior_def(kind: DefKind) -> bool {
    use DefKind::*;
    matches!(
        kind,
        Action | State | Calc | Constraint | Analysis | Verification | Case
    )
}

fn is_behavior_usage(kind: UsageKind) -> bool {
    use UsageKind::*;
    matches!(
        kind,
        Action | Perform | State | Exhibit | Calc | Constraint | Analysis
    )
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

fn lost_words(m: &ast::Member, in_behavior: bool) -> Vec<&'static str> {
    match &m.kind {
        MemberKind::Usage(u) => usage_words(u, in_behavior),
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
    let keeps_short_name = matches!(d.kind, Requirement | Metadata);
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

fn usage_words(u: &ast::Usage, in_behavior: bool) -> Vec<&'static str> {
    use UsageKind::*;
    let (prefix, declaration) = (&u.prefix, &u.declaration);
    let is_part = matches!(u.kind, Part | Ref);
    let is_link = matches!(u.kind, Connection | Interface | Flow);
    let has_direction = prefix.direction.is_some() && !in_behavior;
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
        (prefix.is_ref && !is_part && !prefix.is_end, "ref"),
        (has_direction && (is_part || u.kind == Port), "in/out"),
        (declaration.is_ordered && !is_part, "ordered"),
        (
            declaration.is_nonunique && !is_attribute(u) && !is_link,
            "nonunique",
        ),
        (
            declaration.id.short_name.is_some() && !(is_attribute(u) || u.kind == Requirement),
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
