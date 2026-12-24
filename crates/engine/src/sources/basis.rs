//! Reconciles requirement claims into deterministic requirement bases.
//!
//! Groups claims by identifier and model-assisted semantic matching, then
//! applies source authority to derive each requirement's winning statement,
//! status, and coverage.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::source::{Claim, ClaimKind, SourceKind};
use emery_adapter::spec::{Requirement, Scenario};
use omnia_sdk::{Error, bad_request, server_error};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Rank;
use crate::brief::{Brief, Review};
use crate::id::{self, Key, ReqId, ScnId};
use crate::sources::{Cited, Extract, reconcile};

// The reserved source name the current specification's requirements
// contribute under.
//
// A run over an existing specification reconciles its sources against the
// requirements it holds, each a `Contributor` from this source, so no
// operator source may take the name.
pub const BASELINE: &str = "baseline";

// A synthesis brief for grouping requirement claims.
//
// The brief contains requirement claims in source order and every acceptance
// criterion identifier. Source authority is withheld from the model. A run
// over an existing specification carries its requirements after the claims,
// as the standing requirements the claims are matched against.
pub struct GroupingBrief<'a> {
    contributors: Vec<Contributor<'a>>,
    criteria: Vec<Criterion<'a>>,
    sources: usize,
    bootstrap: bool,
    baseline: Grouping,
    // How many contributors the run's sources contributed; the rest are
    // the standing requirements.
    changes: usize,
}

impl<'a> GroupingBrief<'a> {
    pub fn new(extracts: &'a [Extract], base: Option<&'a [Requirement]>) -> Result<Self, Error> {
        let standing = base.map_or_else(|| Ok(Vec::new()), reconcile::standing)?;
        let mut contributors: Vec<Contributor<'a>> = Vec::new();
        let mut criteria = Vec::new();

        // ordinary restatements that supersede their source's withdrawal
        let restated: BTreeSet<(&str, &str)> = extracts
            .iter()
            .flat_map(|extract| {
                extract
                    .evidence
                    .claims
                    .iter()
                    .filter(|claim| claim.kind == ClaimKind::Requirement && !claim.keeps_only())
                    .filter_map(move |claim| Some((extract.source.as_str(), claim.id.as_deref()?)))
            })
            .collect();

        for extract in extracts {
            for claim in &extract.evidence.claims {
                let Some(id) = claim.id.as_deref() else { continue };

                let mut target = None;
                let withdraws = match claim.kind {
                    ClaimKind::Requirement => false,
                    ClaimKind::Retire => {
                        let Withdrawal::Requirement(selected) = withdrawal(extract, claim, base)?
                        else {
                            continue;
                        };
                        target = selected;
                        if target.is_none() && restated.contains(&(extract.source.as_str(), id)) {
                            tracing::debug!(
                                source = %extract.source,
                                id,
                                "withdrawal beside its own restatement; the restatement stands"
                            );
                            continue;
                        }
                        true
                    }
                    ClaimKind::Criterion => {
                        criteria.push(Cited {
                            source: extract.source.clone(),
                            claim: id.to_owned(),
                            path: claim.path.clone(),
                        });
                        continue;
                    }
                    _ => continue,
                };

                contributors.push(Contributor {
                    source: &extract.source,
                    kind: extract.kind,
                    rank: extract.rank,
                    id,
                    path: claim.path.as_deref(),
                    statement: claim.statement(),
                    synopsis: claim.synopsis.as_deref(),
                    withdraws,
                    keeps: claim.keeps_only(),
                    target,
                    record: None,
                    index: contributors.len(),
                });
            }
        }

        // the standing requirements after the claims, indexed in place
        let changes = contributors.len();
        contributors.extend(standing.into_iter().enumerate().map(|(offset, member)| Contributor {
            index: changes + offset,
            ..member
        }));

        // count the sources that contribute a requirement claim
        let sources = contributors.iter().map(|claim| claim.source).collect::<BTreeSet<_>>().len();
        let baseline = Grouping::baseline(&contributors);
        let criteria =
            criteria.into_iter().filter_map(|c| Criterion::bind(c, &contributors)).collect();

        Ok(Self {
            contributors,
            criteria,
            sources,
            bootstrap: base.is_none(),
            baseline,
            changes,
        })
    }

    // Whatever the model answers, claims sharing an id stay one group, and
    // one source's distinct ids under one stem stay distinct groups — a group
    // that merges them is split, with no round spent. A bootstrap stating no
    // requirement is refused; a change against standing requirements may
    // state none, every standing requirement then standing alone.
    pub async fn derive(self) -> Result<Vec<Basis<'a>>, Error> {
        if self.bootstrap && self.claims().is_empty() {
            return Err(bad_request!("no source contributed a requirement claim"));
        }

        if self.settled() {
            self.baseline.bases(self.contributors, &self.criteria)
        } else {
            self.judge().await
        }
    }

    // Without standing requirements, one source under one stem settles
    // identity. Otherwise each claim needs a target or a standing subject.
    // Only the model can tell whether differently worded top-ranked
    // statements agree with each other and with the standing requirement.
    // A group with multiple standing requirements is ambiguous either way.
    fn settled(&self) -> bool {
        if self.baseline.groups.iter().any(|group| {
            let members = || group.claims.iter().map(|&i| &self.contributors[i]);
            let mut records = members().filter(|c| c.record.is_some());
            let record = records.next();
            if records.next().is_some() {
                return false;
            }
            let top = members().filter(|c| c.record.is_none()).map(|c| c.rank).min();
            let mut stated = members()
                .filter(|c| c.record.is_none() && Some(c.rank) == top && !c.withdraws)
                .chain(record)
                .map(|c| &c.statement);
            stated.next().is_some_and(|first| stated.any(|statement| statement != first))
        }) {
            return false;
        }
        let standing = self.standing();
        if standing.is_empty() {
            return self.sources < 2 && self.stems() < 2;
        }
        self.claims().iter().all(|claim| {
            claim.target.is_some() || standing.iter().any(|member| member.id == claim.id)
        })
    }

    // The distinct stems among the contributors' ids: the nouns the seams led
    // with, which differ when one source describes one behaviour twice.
    fn stems(&self) -> usize {
        self.contributors.iter().map(Contributor::stem).collect::<BTreeSet<_>>().len()
    }

    fn claims(&self) -> &[Contributor<'a>] {
        &self.contributors[..self.changes]
    }

    fn standing(&self) -> &[Contributor<'a>] {
        &self.contributors[self.changes..]
    }
}

impl<'a> Brief for GroupingBrief<'a> {
    type Answer = Grouping;
    type Output = Vec<Basis<'a>>;

    const NAME: &'static str = "grouping";
    const PROSE: &'static [&'static str] = &["grouping.md"];

    fn tighten(&self, schema: &mut Value) -> Result<(), Error> {
        let last = self.contributors.len().saturating_sub(1);
        for pointer in
            ["/$defs/Group/properties/claims/items", "/$defs/Group/properties/classes/items/items"]
        {
            Self::at(schema, pointer)?.insert("maximum".to_owned(), json!(last));
        }
        Self::at(schema, "/properties/groups")?.insert("minItems".to_owned(), json!(1));
        Ok(())
    }

    fn verify(&self, answer: &Grouping, review: &mut Review) {
        let count = self.contributors.len();
        let mut placed: BTreeMap<usize, usize> = BTreeMap::new();

        for (position, group) in answer.groups.iter().enumerate() {
            if group.claims.is_empty() {
                review.note(format_args!("group {position} has no claims"));
            }

            for &index in &group.claims {
                if index >= count {
                    review.note(format_args!("group {position}: claim {index} does not exist"));
                } else if placed.insert(index, position).is_some() {
                    review.note(format_args!("claim {index} appears in more than one group"));
                }
            }

            let members: BTreeSet<usize> = group.claims.iter().copied().collect();
            let mut classed = BTreeSet::new();
            for class in &group.classes {
                if class.is_empty() {
                    review.note(format_args!("group {position} has an empty class"));
                }

                for &index in class {
                    if !members.contains(&index) {
                        review.note(format_args!(
                            "group {position}: class member {index} is not one of its claims"
                        ));
                    } else if !classed.insert(index) {
                        review.note(format_args!(
                            "group {position}: claim {index} appears in more than one class"
                        ));
                    }
                }

                // a withdrawal never says the same thing as a statement
                let withdraws = class
                    .first()
                    .and_then(|&index| self.contributors.get(index))
                    .is_some_and(|member| member.withdraws);
                if class
                    .iter()
                    .filter_map(|&index| self.contributors.get(index))
                    .any(|member| member.withdraws != withdraws)
                {
                    review.note(format_args!(
                        "group {position}: a `(retire)` claim withdraws a behaviour and cannot \
                         share a class with a statement"
                    ));
                }
            }

            for index in members.difference(&classed) {
                review.note(format_args!("group {position}: claim {index} is in no class"));
            }

            // two standing requirements are two requirements already
            let standing: BTreeSet<&str> = members
                .iter()
                .filter(|&&index| index >= self.changes)
                .filter_map(|&index| self.contributors.get(index).map(|member| member.id))
                .collect();
            if standing.len() > 1 {
                let ids =
                    standing.iter().map(|id| format!("`{id}`")).collect::<Vec<_>>().join(", ");
                review.note(format_args!(
                    "group {position} merges the standing requirements {ids}, which the current \
                     specification holds as distinct requirements"
                ));
            }
        }

        for index in (0..count).filter(|index| !placed.contains_key(index)) {
            review.note(format_args!("claim {index} is in no group"));
        }

        // byte-equal ids may not be split across groups
        for group in &self.baseline.groups {
            let positions: BTreeSet<&usize> =
                group.claims.iter().filter_map(|index| placed.get(index)).collect();
            if positions.len() > 1 {
                let id = self.contributors[group.claims[0]].id;
                review.note(format_args!("claims sharing the id `{id}` are split across groups"));
            }
        }
    }

    fn into_output(self, answer: Grouping) -> Result<Vec<Basis<'a>>, Error> {
        answer.split(&self.contributors).bases(self.contributors, &self.criteria)
    }
}

impl Display for GroupingBrief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let standing = self.standing();
        if standing.is_empty() {
            f.write_str("Group the requirement claims.\n\n")?;
        } else {
            f.write_str("Group the requirement claims against the standing requirements.\n\n")?;
        }
        f.write_str("## Requirement claims (index, source, id, statement, synopsis)\n\n")?;

        for claim in self.claims() {
            let synopsis = claim.synopsis.unwrap_or("-");
            let kind = match (claim.withdraws, claim.keeps) {
                (true, _) => " (retire)",
                (false, true) => " (keep)",
                (false, false) => "",
            };
            writeln!(
                f,
                "- {index} `{source}` `{id}`{kind} — {statement} — {synopsis}",
                index = claim.index,
                source = claim.source,
                id = claim.id,
                statement = claim.statement,
            )?;
        }

        if !standing.is_empty() {
            f.write_str("\n## Standing requirements (index, id, record, statement)\n\n")?;
            for claim in standing {
                let record = claim.record.map_or_else(String::new, |id| format!(" ({id})"));
                writeln!(
                    f,
                    "- {index} `{id}`{record} — {statement}",
                    index = claim.index,
                    id = claim.id,
                    statement = claim.statement,
                )?;
            }
        }

        f.write_str("\n## Baseline\n\n")?;
        let merged: Vec<&Group> =
            self.baseline.groups.iter().filter(|group| group.claims.len() > 1).collect();
        if merged.is_empty() {
            f.write_str("No two claims share an id; every grouping is your judgement.\n")?;
        }

        for group in merged {
            let id = self.contributors[group.claims[0]].id;
            let indices =
                group.claims.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            writeln!(
                f,
                "- claims {indices} share the id `{id}` and are pre-merged; an answer that splits \
                 them across groups is refused."
            )?;
        }

        f.write_str(
            "\nAnswer with every index in exactly one group, and every group's claims in exactly \
             one agreeing class. Two claims of one source that describe one requirement under \
             different stems — the first segment of their ids — are one group, whatever nouns \
             their seams gave them. Two claims of one source with different ids under one stem \
             are distinct requirements: the call that minted them under one noun told them \
             apart, and a group that merges them is split, each id its own requirement.\n",
        )?;
        if !standing.is_empty() {
            f.write_str(
                "\nEach standing requirement is one requirement of the current specification. A \
                 claim that restates, revises, or narrows the behaviour a standing requirement \
                 states joins its group, in the standing requirement's class when it says the \
                 same thing and in a class of its own when it changes a value, a condition, or \
                 an outcome. A claim that only says a standing requirement stays, and states \
                 nothing about what it does, says the same thing: it takes that requirement's \
                 class, which keeps the requirement word for word. A claim stating a behaviour \
                 no standing requirement covers is a group of its own. A standing requirement \
                 no claim touches is a group of its own too. Two standing requirements never \
                 share a group: an answer that merges them \
                 is refused.\n\nA claim marked `(retire)` withdraws the behaviour its id names \
                 rather than stating one: it joins the group of the standing requirement that \
                 states the behaviour, in a class of its own, and is never a group of its own or \
                 of other claims alone, since a withdrawal of a behaviour the specification does \
                 not hold is refused after your answer.\n\nA claim marked `(keep)` says only \
                 that the behaviour its id names stays: it joins the group of the standing \
                 requirement that states the behaviour, however the two spell it. The engine \
                 puts it in that requirement's class whatever class you give it, and refuses \
                 one in a group with no standing requirement.\n",
            )?;
        }
        Ok(())
    }
}

// What a `retire` withdraws. A decision or a contract it names is matched by
// that id beside the claims of its kind, and a scenario it addresses beside
// the restatements of that scenario, never read as the behaviour its claim
// id would name.
pub enum Withdrawal {
    Record,
    Requirement(Option<Key<ReqId>>),
    Scenario(Key<ReqId>, ScnId),
}

// Two records, a scenario address outside the id grammar, and a scenario of
// a requirement the change adds, whose ids review renumbers, are unresolved
// whatever the base holds; a well-formed address no standing requirement
// holds is `retire-unmatched`.
pub fn withdrawal(
    extract: &Extract, claim: &Claim, base: Option<&[Requirement]>,
) -> Result<Withdrawal, Error> {
    let source = &extract.source;
    let id = claim.id.as_deref().unwrap_or("-");
    let records = claim.withdrawn_records().map_err(|unclear| {
        super::unresolved_refusal(&[format!(
            "`{id}` from `{source}` {unclear}: {}",
            claim.statement()
        )])
    })?;
    if records.iter().any(|name| name.starts_with("ADR-") || name.starts_with("CON-")) {
        return Ok(Withdrawal::Record);
    }
    let unmatched = || {
        Error::bad_request(
            "retire-unmatched",
            format!(
                "`{id}` from `{source}` withdraws no standing requirement: {}",
                claim.statement()
            ),
        )
    };
    if records.len() > 1 {
        return Err(super::unresolved_refusal(&[format!(
            "`{id}` from `{source}` withdraws {}; one withdrawal names one record",
            records.join(", ")
        )]));
    }
    if let [name] = records.as_slice()
        && let Some((requirement, scenario)) = name.split_once('/')
    {
        let (Ok(requirement), Ok(scenario)) =
            (requirement.parse::<Key<ReqId>>(), scenario.parse::<ScnId>())
        else {
            return Err(super::unresolved_refusal(&[format!(
                "`{id}` from `{source}` names `{name}`, which is not a scenario address \
                 (`REQ-NNN/SCN-NNN`): {}",
                claim.statement()
            )]));
        };
        if matches!(requirement, Key::New(_)) {
            return Err(super::unresolved_refusal(&[format!(
                "`{id}` from `{source}` withdraws {name}, a scenario of a requirement the change \
                 adds; restate the addition, or withdraw it whole: {}",
                claim.statement()
            )]));
        }
        let held = base
            .and_then(|base| base.iter().find(|r| r.id == requirement.to_string()))
            .is_some_and(|r| r.scenarios.iter().any(|s| s.id == scenario.to_string()));
        if !held {
            return Err(Error::bad_request(
                "retire-unmatched",
                format!(
                    "`{id}` from `{source}` withdraws {name}, a scenario no standing requirement \
                     holds: {}",
                    claim.statement()
                ),
            ));
        }
        return Ok(Withdrawal::Scenario(requirement, scenario));
    }
    let requirements = base.ok_or_else(unmatched)?;
    let Some(name) = records.first() else {
        return Ok(Withdrawal::Requirement(None));
    };
    let target =
        name.parse::<Key<ReqId>>().ok().filter(|_| requirements.iter().any(|r| r.id == *name));
    Ok(Withdrawal::Requirement(Some(target.ok_or_else(unmatched)?)))
}

// A criterion claim of the run: the subject id it covers, and its citation.
struct Criterion<'a> {
    subject: &'a str,
    cited: Cited,
}

impl<'a> Criterion<'a> {
    fn bind(cited: Cited, contributors: &[Contributor<'a>]) -> Option<Self> {
        let subject = owner(&cited.claim, contributors.iter().map(|c| c.id))?;
        Some(Self { subject, cited })
    }
}

// The closest requirement owns the criterion, not every ancestor sharing its prefix.
pub fn owner<'a>(criterion: &str, subjects: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    subjects.filter(|id| id::leads(id, criterion)).max_by_key(|id| id.len())
}

/// A partition of requirement claims into requirements and agreement classes.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Emery grouping answer")]
pub struct Grouping {
    /// One group per requirement.
    groups: Vec<Group>,
}

impl Grouping {
    // Byte-equal ids are one group, in first-appearance order, and
    // whitespace-equal statements one class; every answer must contain this
    // grouping.
    fn baseline(contributors: &[Contributor<'_>]) -> Self {
        let mut groups: Vec<Group> = Vec::new();
        let subjects: BTreeMap<Key<ReqId>, &str> =
            contributors.iter().filter_map(|c| Some((c.record?, c.id))).collect();
        let addressed: BTreeSet<&str> =
            contributors.iter().filter_map(|c| subjects.get(&c.target?).copied()).collect();
        let unqualified: BTreeSet<&str> = contributors
            .iter()
            .filter(|c| c.target.is_none() && c.record.is_none())
            .map(|c| c.id)
            .collect();
        let mut by_id = BTreeMap::new();
        for (index, claim) in contributors.iter().enumerate() {
            let subject =
                claim.target.and_then(|id| subjects.get(&id).copied()).unwrap_or(claim.id);
            let record = if addressed.contains(subject) && !unqualified.contains(subject) {
                claim.record.or(claim.target)
            } else {
                None
            };
            let position = *by_id.entry((subject, record)).or_insert_with(|| {
                groups.push(Group::default());
                groups.len() - 1
            });
            let group = &mut groups[position];
            group.claims.push(index);
            let class = group.classes.iter_mut().find(|class| {
                let lead = &contributors[class[0]];
                lead.withdraws == claim.withdraws
                    && (lead.withdraws || lead.statement == claim.statement)
            });

            match class {
                Some(class) => class.push(index),
                None => group.classes.push(vec![index]),
            }
        }

        Self { groups }
    }

    // One source's distinct ids under one stem are distinct requirements — the
    // call that minted them under one noun told them apart — so a group that
    // merges them is split without a round: the first such id keeps the group
    // and every other member, each further id takes its own claims into a new
    // group, and each group's classes are the answer's cut to its members.
    fn split(self, contributors: &[Contributor<'_>]) -> Self {
        let mut groups = Vec::with_capacity(self.groups.len());
        for group in self.groups {
            // (source, stem) → the distinct ids the group holds under it, in order
            let mut by_stem: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
            for claim in group.claims.iter().filter_map(|&index| contributors.get(index)) {
                let ids = by_stem.entry((claim.source, claim.stem())).or_default();
                if !ids.contains(&claim.id) {
                    ids.push(claim.id);
                }
            }
            let spun: BTreeSet<&str> = by_stem
                .iter()
                .filter(|(_, ids)| ids.len() > 1)
                .inspect(|((source, stem), ids)| {
                    tracing::debug!(
                        source,
                        stem,
                        ?ids,
                        "the grouping merged one source's distinct ids under one stem; split"
                    );
                })
                .flat_map(|(_, ids)| ids.iter().skip(1).copied())
                .collect();
            if spun.is_empty() {
                groups.push(group);
                continue;
            }
            let id_of = |index: usize| contributors.get(index).map(|claim| claim.id);
            let cut = |keep: &dyn Fn(usize) -> bool| Group {
                claims: group.claims.iter().copied().filter(|&index| keep(index)).collect(),
                classes: group
                    .classes
                    .iter()
                    .map(|class| class.iter().copied().filter(|&index| keep(index)).collect())
                    .filter(|class: &Vec<usize>| !class.is_empty())
                    .collect(),
            };
            groups.push(cut(&|index| !id_of(index).is_some_and(|id| spun.contains(id))));
            for id in spun {
                groups.push(cut(&|index| id_of(index) == Some(id)));
            }
        }
        Self { groups }
    }

    // Ordered by each group's earliest claim and keyed from `REQ-001` in
    // that order, a key the change set replaces with the one each takes.
    // The grouping was verified to place every contributor exactly once,
    // so an index it misses or repeats is the engine's own defect.
    fn bases<'a>(
        mut self, contributors: Vec<Contributor<'a>>, criteria: &[Criterion<'a>],
    ) -> Result<Vec<Basis<'a>>, Error> {
        for group in &mut self.groups {
            group.keep(&contributors);
        }
        let mut contributors: Vec<Option<Contributor<'a>>> =
            contributors.into_iter().map(Some).collect();
        let mut groups: Vec<(usize, Vec<Vec<Contributor<'a>>>)> =
            Vec::with_capacity(self.groups.len());
        for group in &self.groups {
            let first = group.claims.iter().copied().min().unwrap_or_default();
            let mut classes = Vec::with_capacity(group.classes.len());
            for class in &group.classes {
                let members = class
                    .iter()
                    .map(|&index| {
                        contributors.get_mut(index).and_then(Option::take).ok_or_else(|| {
                            server_error!(
                                "the grouping names claim {index}, which does not exist or is \
                                 already placed"
                            )
                        })
                    })
                    .collect::<Result<_, _>>()?;
                classes.push(members);
            }
            groups.push((first, classes));
        }
        groups.sort_by_key(|(first, _)| *first);
        groups
            .into_iter()
            .zip(ReqId::sequence().map(Key::Held))
            .map(|((_, classes), id)| Basis::of(id, classes, criteria))
            .collect()
    }
}

/// The claims assigned to one requirement and their agreement classes.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Group {
    /// Indices of every claim describing this requirement.
    claims: Vec<usize>,
    /// Partitions of [`Group::claims`] that express equivalent statements.
    classes: Vec<Vec<usize>>,
}

impl Group {
    // Moves each keep into the class of the group's one standing
    // requirement, whatever class the grouping gave it. A group with no
    // standing requirement, or with two, stands as it is: the change set
    // refuses the first and the second is ambiguous.
    fn keep(&mut self, contributors: &[Contributor<'_>]) {
        let member = |index: usize| contributors.get(index);
        let keeps = |index: usize| member(index).is_some_and(|c| c.keeps);
        if !self.claims.iter().any(|&index| keeps(index)) {
            return;
        }
        let mut records =
            self.claims.iter().copied().filter(|&i| member(i).is_some_and(|c| c.record.is_some()));
        let (Some(record), None) = (records.next(), records.next()) else {
            return;
        };
        for class in &mut self.classes {
            class.retain(|&index| !keeps(index));
        }
        self.classes.retain(|class| !class.is_empty());
        if let Some(class) = self.classes.iter_mut().find(|class| class.contains(&record)) {
            class.extend(self.claims.iter().copied().filter(|&i| keeps(i)));
        }
    }
}

// The reconciliation status of a requirement.
#[derive(Debug, Copy, Clone, PartialEq, Eq, strum::Display)]
#[strum(serialize_all = "kebab-case")]
pub enum Status {
    // All contributors agree, whether or not a criterion covers the
    // requirement.
    Agreed,
    // Highest-authority contributors disagree and require reconciliation.
    Conflict,
    // A higher-authority contributor resolves the disagreement.
    Divergence,
}

// Reconciled facts used to construct one requirement.
//
// Contributors are grouped by agreement, with the winning class first.
#[derive(Debug)]
pub struct Basis<'a> {
    // The requirement's key: provisional from the grouping, then the one
    // the change set gives it.
    pub id: Key<ReqId>,
    // The heading derived from the highest-authority claim identifier.
    pub subject: &'a str,
    // The reconciliation outcome.
    pub status: Status,
    // The criterion claims that cover the requirement, in source order.
    pub criteria: Vec<Cited>,
    // Agreement classes, with the winning class first.
    pub classes: Vec<Vec<Contributor<'a>>>,
    // The standing scenarios a draft revises or adds to.
    pub scenarios: &'a [Scenario],
}

impl<'a> Basis<'a> {
    fn of(
        id: Key<ReqId>, mut classes: Vec<Vec<Contributor<'a>>>, criteria: &[Criterion<'a>],
    ) -> Result<Self, Error> {
        // refuse an empty class, so every class below has a lead
        if classes.is_empty() || classes.iter().any(Vec::is_empty) {
            return Err(server_error!("requirement {id} was grouped with a class of no claims"));
        }
        for class in &mut classes {
            class.sort_by_key(Contributor::order);
        }
        classes.sort_by_key(|class| class[0].order());

        // criteria bound to any contributor in this group
        let criteria: Vec<Cited> = criteria
            .iter()
            .filter(|criterion| {
                classes.iter().flatten().any(|member| member.id == criterion.subject)
            })
            .map(|criterion| criterion.cited.clone())
            .collect();

        let status = Self::settle(&classes);
        Ok(Self {
            id,
            subject: classes[0][0].id,
            status,
            criteria,
            classes,
            scenarios: &[],
        })
    }

    // Whether any criterion claim covers the requirement.
    pub const fn covered(&self) -> bool {
        !self.criteria.is_empty()
    }

    // Classes are non-empty and sorted by authority.
    fn settle(classes: &[Vec<Contributor<'a>>]) -> Status {
        let top = classes[0][0].authority();
        match classes.len() {
            1 => Status::Agreed,
            _ if classes.iter().skip(1).all(|class| class[0].authority() != top) => {
                Status::Divergence
            }
            _ => Status::Conflict,
        }
    }

    // Returns the basis as a change drafts its requirement from it.
    //
    // The requirement takes `id`, and keeps the subject, the
    // change's since the base is ranked below it. The `BASELINE`
    // contributors are left out, since the standing requirement is what the
    // change revises and not a source of it. Status is settled over the
    // change sources alone, while coverage stands as the grouping settled
    // it. Returns `None` when only the baseline contributed.
    #[must_use]
    pub fn amended(mut self, id: Key<ReqId>, scenarios: &'a [Scenario]) -> Option<Self> {
        for class in &mut self.classes {
            class.retain(|member| member.record.is_none());
        }
        self.classes.retain(|class| !class.is_empty());
        if self.classes.is_empty() {
            return None;
        }
        Some(Self {
            id,
            subject: self.subject,
            status: Self::settle(&self.classes),
            criteria: self.criteria,
            classes: self.classes,
            scenarios,
        })
    }

    // Returns the basis of a standing requirement only a criterion of the
    // change touched, drafted anew under its own id: its statement is the
    // standing one, and its scenarios the criterion's.
    #[must_use]
    pub fn redrafted(self, id: Key<ReqId>, scenarios: &'a [Scenario]) -> Self {
        Self {
            id,
            scenarios,
            ..self
        }
    }

    // The standing records among the contributors, in index order.
    pub fn records(&self) -> Vec<Key<ReqId>> {
        let mut records: Vec<(usize, Key<ReqId>)> = self
            .classes
            .iter()
            .flatten()
            .filter_map(|member| member.record.map(|record| (member.index, record)))
            .collect();
        records.sort_unstable();
        records.into_iter().map(|(_, record)| record).collect()
    }

    // Whether a claim of the run's sources contributes, beside any standing
    // requirement.
    pub fn changed(&self) -> bool {
        self.classes.iter().flatten().any(|member| member.record.is_none())
    }

    // Defers to the standing requirement `id` where the winning class holds
    // it, and returns whether it did.
    //
    // Claims in a requirement's class say what it states, or only that it
    // stays. They are left out, so the basis states the requirement as it
    // stands: its statement and its subject.
    pub fn defer_to(&mut self, id: Key<ReqId>) -> bool {
        let defers = self.status != Status::Conflict
            && self.classes[0].iter().any(|member| member.record == Some(id));
        if !defers {
            return false;
        }
        for class in &mut self.classes {
            class.retain(|member| member.record == Some(id));
        }
        self.classes.retain(|class| !class.is_empty());
        self.subject = self.classes[0][0].id;
        self.status = Self::settle(&self.classes);
        true
    }

    // Returns the stem of the subject: the first segment of its dotted id.
    #[must_use]
    pub fn stem(&self) -> &'a str {
        id::stem(self.subject)
    }

    // Returns contributors by descending authority and then source order.
    pub fn contributors(&self) -> impl Iterator<Item = &Contributor<'a>> {
        let mut members: Vec<&Contributor<'a>> = self.classes.iter().flatten().collect();
        members.sort_by_key(|member| member.order());
        members.into_iter()
    }

    // Returns the winning statement, or `None` when the contributors are in
    // conflict or the winning claim withdraws the requirement.
    #[must_use]
    pub fn statement(&self) -> Option<&str> {
        match self.status {
            Status::Conflict => None,
            Status::Agreed | Status::Divergence => {
                let lead = &self.classes[0][0];
                (!lead.withdraws).then_some(lead.statement.as_str())
            }
        }
    }

    // Returns whether the winning claim withdraws the requirement.
    //
    // A `retire` claim leading the winning class withdraws the behaviour
    // the group's standing requirement states, so the requirement is
    // retired rather than restated. A conflict has no winner and answers
    // `false`.
    #[must_use]
    pub fn withdraws(&self) -> bool {
        self.status != Status::Conflict && self.classes[0][0].withdraws
    }

    // Returns the `retire` claims among the contributors, by descending authority.
    pub fn withdrawals(&self) -> impl Iterator<Item = &Contributor<'a>> {
        self.contributors().filter(|member| member.withdraws)
    }

    // The competing classes of a conflict, each as its lead names it:
    // `source (kind, rank N, `claim`): statement`.
    pub fn competing(&self) -> Vec<String> {
        self.classes
            .iter()
            .filter(|class| class[0].record.is_none())
            .map(|class| {
                let lead = &class[0];
                let sources: Vec<&str> = class.iter().map(|member| member.source).collect();
                format!(
                    "{} ({}, rank {}, `{}`): {}",
                    sources.join(", "),
                    lead.kind,
                    lead.rank,
                    lead.id,
                    lead.statement
                )
            })
            .collect()
    }
}

// A source claim contributing to a requirement.
#[derive(Debug)]
pub struct Contributor<'a> {
    pub source: &'a str,
    pub kind: SourceKind,
    pub rank: Rank,
    pub id: &'a str,
    pub path: Option<&'a str>,
    pub statement: String,
    pub synopsis: Option<&'a str>,
    pub withdraws: bool,
    // Whether the claim says only that the behaviour stays, so it joins its
    // standing requirement's class and its statement is never the wording.
    pub keeps: bool,
    // An explicit withdrawal is matched by this record rather than the source's claim ID.
    pub target: Option<Key<ReqId>>,
    // The standing requirement this contributor is, from `BASELINE`; `None`
    // for a claim of the run's sources.
    pub record: Option<Key<ReqId>>,
    // Position in source order, used to break authority ties.
    pub index: usize,
}

impl<'a> Contributor<'a> {
    #[must_use]
    pub fn stem(&self) -> &'a str {
        id::stem(self.id)
    }

    // Where the contributor stands: every claim of the run above every
    // standing requirement, whatever rank a source is configured at, so a
    // change always wins over what it revises; then by rank.
    const fn authority(&self) -> (bool, Rank) {
        (self.record.is_some(), self.rank)
    }

    // The authority order, ties broken by source order.
    const fn order(&self) -> (bool, Rank, usize) {
        let (standing, rank) = self.authority();
        (standing, rank, self.index)
    }
}

impl From<&Contributor<'_>> for Cited {
    fn from(member: &Contributor<'_>) -> Self {
        Self {
            source: member.source.to_owned(),
            claim: member.id.to_owned(),
            path: member.path.map(str::to_owned),
        }
    }
}
