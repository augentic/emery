//! Reconciles requirement claims into deterministic requirement bases.
//!
//! Groups claims by identifier and model-assisted semantic matching, then
//! applies source authority to derive each requirement's winning statement,
//! status, and coverage.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::Trigger;
use emery_adapter::source::{Claim, ClaimKind, SourceKind};
use omnia_sdk::{Error, bad_request, server_error};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Rank;
use crate::brief::{Brief, Review};
use crate::pair::{Scenario, Spec};
use crate::revision::{self, Cited, ReqId, Status};
use crate::specify::facts::{Data, Fact};
use crate::specify::{Extract, reconcile};

// The reserved source name the current pair's requirements contribute under.
//
// A run over an existing pair reconciles its sources against the
// requirements the pair holds, each a `Contributor` from this source, so no
// operator source may take the name.
pub const BASELINE: &str = "baseline";

// A synthesis brief for grouping requirement claims.
//
// The brief contains requirement claims in source order and every acceptance
// criterion identifier. Source authority is withheld from the model. A run
// over an existing pair carries its requirements after the claims, as the
// standing requirements the claims are matched against.
pub struct GroupingBrief<'a> {
    contributors: Vec<Contributor<'a>>,
    criteria: Vec<Criterion<'a>>,
    contracts: Vec<Contract<'a>>,
    sources: usize,
    bootstrap: bool,
    baseline: Grouping,
    // How many contributors the run's sources contributed; the rest are
    // the standing requirements.
    changes: usize,
}

impl<'a> GroupingBrief<'a> {
    pub fn new(extracts: &'a [Extract], base: Option<&'a Spec>) -> Result<Self, Error> {
        let standing = base.map_or_else(Vec::new, reconcile::standing);
        let mut contributors: Vec<Contributor<'a>> = Vec::new();
        let mut criteria = Vec::new();
        let mut contracts = Vec::new();

        // the ids each source states a requirement under, so a withdrawal
        // of one of its own is passed over: a source cannot conflict with
        // itself, and one that withdraws and restates has restated
        let restated: BTreeSet<(&str, &str)> = extracts
            .iter()
            .flat_map(|extract| {
                extract
                    .evidence
                    .claims
                    .iter()
                    .filter(|claim| claim.kind == ClaimKind::Requirement)
                    .filter_map(move |claim| Some((extract.source.as_str(), claim.id.as_deref()?)))
            })
            .collect();

        for extract in extracts {
            for (position, claim) in extract.evidence.claims.iter().enumerate() {
                // a contract binds by its id or its anchor, so it needs no id
                if claim.kind == ClaimKind::Contract {
                    if let Some(Ok(trigger)) = claim.trigger() {
                        contracts.push(Contract {
                            cited: Cited {
                                source: extract.source.clone(),
                                claim: claim.id.clone().unwrap_or_default(),
                                path: claim.path.clone(),
                            },
                            id: claim.id.as_deref(),
                            trigger,
                        });
                    }
                    continue;
                }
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
                    target,
                    record: None,
                    fact: extract.facts.get(&position),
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
            contracts,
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
            self.baseline.bases(self.contributors, &self.criteria, &self.contracts)
        } else {
            self.judge().await
        }
    }

    // Whether the baseline grouping decides every claim, so no call is
    // spent. With no standing requirements, it does for one source whose
    // requirement ids share one stem. Against standing requirements, it does
    // when every claim's id is a standing subject: the claim lands on that
    // requirement by id, and a claim under any other id may revise one
    // under another name, which is the model's to judge.
    fn settled(&self) -> bool {
        // Distinct wording is not evidence that tied sources disagree.
        if self.baseline.groups.iter().any(|group| {
            let changes = || {
                group.claims.iter().map(|&i| &self.contributors[i]).filter(|c| c.record.is_none())
            };
            let top = changes().map(|c| c.rank).min();
            let mut peers = changes().filter(|c| Some(c.rank) == top && !c.withdraws);
            peers.next().is_some_and(|first| peers.any(|c| c.statement != first.statement))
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
        answer.split(&self.contributors).bases(self.contributors, &self.criteria, &self.contracts)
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
            let kind = if claim.withdraws { " (retire)" } else { "" };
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
                 not hold is refused after your answer.\n",
            )?;
        }
        Ok(())
    }
}

enum Withdrawal {
    Decision,
    Requirement(Option<ReqId>),
}

fn withdrawal(extract: &Extract, claim: &Claim, base: Option<&Spec>) -> Result<Withdrawal, Error> {
    let source = &extract.source;
    let id = claim.id.as_deref().unwrap_or("-");
    let records = claim.withdrawn_records().map_err(|name| {
        super::unresolved_refusal(&[format!(
            "`{id}` from `{source}` mentions {name} without identifying what is withdrawn: {}",
            claim.statement()
        )])
    })?;
    if records.iter().any(|name| name.starts_with("ADR-")) {
        return Ok(Withdrawal::Decision);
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
    let spec = base.ok_or_else(unmatched)?;
    match records.as_slice() {
        [] => Ok(Withdrawal::Requirement(None)),
        [name] => {
            let target = name
                .parse::<ReqId>()
                .ok()
                .filter(|id| spec.requirements.iter().any(|r| r.id == *id));
            Ok(Withdrawal::Requirement(Some(target.ok_or_else(unmatched)?)))
        }
        _ => Err(super::unresolved_refusal(&[format!(
            "`{id}` from `{source}` withdraws {}; name one requirement",
            records.join(", ")
        )])),
    }
}

// A criterion claim of the run: the subject id it covers, and its citation.
struct Criterion<'a> {
    subject: &'a str,
    cited: Cited,
}

impl<'a> Criterion<'a> {
    // The closest requirement owns the criterion, not every ancestor sharing its prefix.
    fn bind(cited: Cited, contributors: &[Contributor<'a>]) -> Option<Self> {
        let subject = contributors
            .iter()
            .map(|c| c.id)
            .filter(|id| revision::leads(id, &cited.claim))
            .max_by_key(|id| id.len())?;
        Some(Self { subject, cited })
    }
}

// A `contract` claim carrying a trigger: what binds it to a requirement is
// its id, which the requirement's subject leads with, or its anchor, which a
// contributor's citation meets.
#[derive(Debug)]
struct Contract<'a> {
    cited: Cited,
    id: Option<&'a str>,
    trigger: Trigger,
}

impl Contract<'_> {
    // Whether `id` is this contract's id or a dotted child of it.
    fn leads(&self, id: &str) -> bool {
        self.id.is_some_and(|own| revision::leads(own, id))
    }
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
        let subjects: BTreeMap<ReqId, &str> =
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

    // Ordered by each group's earliest claim and numbered from `REQ-001` in
    // that order. The grouping was verified to place every contributor exactly
    // once, so an index it misses or repeats is the engine's own defect.
    fn bases<'a>(
        &self, contributors: Vec<Contributor<'a>>, criteria: &[Criterion<'a>],
        contracts: &[Contract<'a>],
    ) -> Result<Vec<Basis<'a>>, Error> {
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
            .zip(ReqId::sequence())
            .map(|((_, classes), id)| Basis::of(id, classes, criteria, contracts))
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

// Reconciled facts used to construct one requirement.
//
// Contributors are grouped by agreement, with the winning class first.
#[derive(Debug)]
pub struct Basis<'a> {
    // The requirement identifier, assigned from `REQ-001`.
    pub id: ReqId,
    // The heading derived from the highest-authority claim identifier.
    pub subject: &'a str,
    // The reconciliation outcome.
    pub status: Status,
    // The criterion claims that cover the requirement, in source order.
    pub criteria: Vec<Cited>,
    // What reaches the requirement, where a `contract` claim binds it.
    pub trigger: Option<Trigger>,
    // What a registration binds where the claims only say what the standing
    // requirement states: one from a source whose own claim restates it,
    // through that claim's id or anchor.
    standing_trigger: Option<Trigger>,
    // Agreement classes, with the winning class first.
    pub classes: Vec<Vec<Contributor<'a>>>,
    pub scenarios: &'a [Scenario],
    // The data the winning claims bind, which the record states after the
    // statement; kept apart so drafting checks the statement alone.
    pub bound: Option<&'a Data>,
}

impl<'a> Basis<'a> {
    fn of(
        id: ReqId, mut classes: Vec<Vec<Contributor<'a>>>, criteria: &[Criterion<'a>],
        contracts: &[Contract<'a>],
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

        let status = Self::settle(&classes, !criteria.is_empty());
        let members: Vec<&Contributor<'a>> = classes.iter().flatten().collect();
        let trigger = Self::trigger_of(&members, &contracts.iter().collect::<Vec<_>>());
        let restating: Vec<&Contributor<'a>> =
            classes[0].iter().filter(|member| member.record.is_none()).collect();
        let theirs: Vec<&Contract<'a>> = contracts
            .iter()
            .filter(|contract| {
                restating.iter().any(|member| member.source == contract.cited.source)
            })
            .collect();
        let standing_trigger = Self::trigger_of(&restating, &theirs);

        Ok(Self {
            id,
            subject: classes[0][0].id,
            status,
            criteria,
            trigger,
            standing_trigger,
            classes,
            scenarios: &[],
            bound: None,
        })
    }

    // Whether any criterion claim covers the requirement.
    pub const fn covered(&self) -> bool {
        !self.criteria.is_empty()
    }

    // The status sorted, non-empty `classes` settle to: one class agreed or
    // unknown by coverage, a class alone at the top rank a divergence, two
    // tied there a conflict.
    fn settle(classes: &[Vec<Contributor<'a>>], covered: bool) -> Status {
        let top = classes[0][0].authority();
        match classes.len() {
            1 if covered => Status::Agreed,
            1 => Status::Unknown,
            _ if classes.iter().skip(1).all(|class| class[0].authority() != top) => {
                Status::Divergence
            }
            _ => Status::Conflict,
        }
    }

    // Returns the basis as a change drafts its requirement from it.
    //
    // The requirement takes `id` and `trigger`, and keeps the subject, the
    // change's since the base is ranked below it. The `BASELINE`
    // contributors are left out, since the standing requirement is what the
    // change revises and not a source of it. Status is settled over the
    // change sources alone, while coverage stands as the grouping settled
    // it. Returns `None` when only the baseline contributed.
    #[must_use]
    pub fn amended(
        mut self, id: ReqId, trigger: Option<Trigger>, scenarios: &'a [Scenario],
    ) -> Option<Self> {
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
            status: Self::settle(&self.classes, self.covered()),
            criteria: self.criteria,
            trigger,
            standing_trigger: None,
            classes: self.classes,
            scenarios,
            bound: self.bound,
        })
    }

    // Returns the basis of a standing requirement only a criterion of the
    // change touched, drafted anew under its own id and trigger: its
    // statement is the standing one, and its scenarios the criterion's.
    #[must_use]
    pub fn redrafted(self, id: ReqId, trigger: Option<Trigger>, scenarios: &'a [Scenario]) -> Self {
        Self {
            id,
            trigger,
            scenarios,
            ..self
        }
    }

    // The standing records among the contributors, in index order.
    pub fn records(&self) -> Vec<ReqId> {
        let mut records: Vec<(usize, ReqId)> = self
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
    // it and the claims bind no data, and returns whether it did.
    //
    // Claims in a requirement's class say what it states, or only that it
    // stays. They are left out, so the basis states the requirement as it
    // stands: its statement, its subject, and only a trigger registered by a
    // source whose own claim restates it. Call it once `bind` has settled
    // the data.
    pub fn defer_to(&mut self, id: ReqId) -> bool {
        let defers = self.status != Status::Conflict
            && self.bound.is_none()
            && self.classes[0].iter().any(|member| member.record == Some(id));
        if !defers {
            return false;
        }
        for class in &mut self.classes {
            class.retain(|member| member.record == Some(id));
        }
        self.classes.retain(|class| !class.is_empty());
        self.subject = self.classes[0][0].id;
        self.status = Self::settle(&self.classes, self.covered());
        self.trigger = self.standing_trigger.take();
        true
    }

    // The trigger a contract binds to the requirement `members` state: by
    // id first, the contract whose id the member's leads with, the longest
    // such id for the member highest in authority; else by anchor, the
    // contract whose citation the member's meets, in the same order.
    fn trigger_of(members: &[&Contributor<'a>], contracts: &[&Contract<'a>]) -> Option<Trigger> {
        let mut members = members.to_vec();
        members.sort_by_key(|member| member.order());
        let by_id = members.iter().find_map(|member| {
            contracts
                .iter()
                .filter(|contract| contract.leads(member.id))
                .max_by_key(|contract| contract.id.map_or(0, str::len))
        });
        by_id
            .or_else(|| {
                members.iter().find_map(|member| {
                    let cited = Cited::from(*member);
                    contracts.iter().find(|contract| cited.overlaps(&contract.cited))
                })
            })
            .map(|contract| contract.trigger.clone())
    }

    // Returns the stem of the subject: the first segment of its dotted id.
    #[must_use]
    pub fn stem(&self) -> &'a str {
        revision::stem(self.subject)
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
            Status::Agreed | Status::Unknown | Status::Divergence => {
                let lead = &self.classes[0][0];
                (!lead.withdraws).then_some(lead.statement.as_str())
            }
        }
    }

    // The classes are in authority order. Only a settled winning class may
    // bind data, a reference only to a file the target base `target` holds.
    pub fn bind(&mut self, target: Option<&str>) -> Result<(), String> {
        let class = &self.classes[0];
        let top = class[0].authority();
        let winners = class
            .iter()
            .take_while(|m| m.authority() == top)
            .filter_map(|m| Some((m.source, m.fact?)));
        self.bound = Fact::resolve(winners, target)?;
        Ok(())
    }

    // Returns the requirement's statement as its record states it: the
    // winning statement, then any data it binds.
    #[must_use]
    pub fn stated(&self) -> Option<String> {
        let mut statement = self.statement()?.to_owned();
        if let Some(data) = self.bound {
            data.append_to(&mut statement);
        }
        Some(statement)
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
    // An explicit withdrawal is matched by this record rather than the source's claim ID.
    pub target: Option<ReqId>,
    // The standing requirement this contributor is, from `BASELINE`; `None`
    // for a claim of the run's sources.
    pub record: Option<ReqId>,
    pub fact: Option<&'a Fact>,
    // Position in source order, used to break authority ties.
    pub index: usize,
}

impl<'a> Contributor<'a> {
    #[must_use]
    pub fn stem(&self) -> &'a str {
        revision::stem(self.id)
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
