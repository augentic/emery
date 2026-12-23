//! Reconciles a run's requirement claims against the current specification, record by record.
//!
//! The specification's requirements stand in the grouping as contributors from
//! [`BASELINE`], each carrying its own id, below every source of the run. A
//! [`ChangeSet`] reads each group the grouping settled:
//!
//! - a group of standing requirements alone keeps each as it stands, unless a
//!   `criterion` of the run covers it, which redrafts its scenarios;
//! - a group holding one standing requirement and claims of the run keeps
//!   the requirement's id and is unchanged, changed, or retired by what the
//!   claims say. Claims in the requirement's own class leave its subject
//!   and statement byte for byte. Beside them, a criterion redrafts only its
//!   scenarios;
//! - a group of claims alone is added under the next free id, unless one
//!   of them only keeps a behaviour, which is unresolved: there is nothing
//!   standing to keep;
//! - a group whose claims could revise two standing requirements, or whose
//!   top-ranked claims disagree, is unresolved, and a `retire` no standing
//!   requirement states is refused.
//!
//! A behaviour source read whole then retires what it falls silent on under
//! the stems it covers.

use std::collections::{BTreeMap, BTreeSet};

use emery_adapter::source::{ClaimKind, SourceKind};
use emery_adapter::spec::Requirement;
use omnia_sdk::{Error, server_error};

use crate::Rank;
use crate::id::{self, Key, ReqId};
use crate::sources::basis::{BASELINE, Basis, Contributor};
use crate::sources::{Cited, Extract, Scope};

// The standing requirements as the grouping reads them: one contributor per
// requirement, under its subject, carrying its id. The kind and rank are
// nominal, since no adapter extracted them and every claim of the run
// stands above them whatever its rank.
pub fn standing(requirements: &[Requirement]) -> Result<Vec<Contributor<'_>>, Error> {
    requirements
        .iter()
        .enumerate()
        .map(|(index, requirement)| {
            Ok(Contributor {
                source: BASELINE,
                kind: SourceKind::Documentation,
                rank: Rank::from(SourceKind::Behaviour),
                id: &requirement.subject,
                path: None,
                statement: requirement.statement.clone(),
                synopsis: None,
                withdraws: false,
                keeps: false,
                target: None,
                record: Some(id::held(&requirement.id)?),
                index,
            })
        })
        .collect()
}

// What the change does to one requirement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Kept,
    Added,
    Changed,
    Retired,
}

// One requirement of the base or the proposal, and the claims of the run
// that touched it: none for one the change leaves alone, which is the one
// kind a source read whole retires by its silence.
pub struct Change<'a> {
    pub id: Key<ReqId>,
    pub class: Class,
    pub base: Option<&'a Requirement>,
    pub sources: Vec<Cited>,
    // The ids of the run's requirement claims that state the requirement
    // the change leaves standing. A criterion or a withdrawal cited beside
    // them names no requirement, and a retired one has none.
    pub stated: Vec<&'a str>,
}

pub struct ChangeSet<'a> {
    // Base records in their standing order, then additions in allocation order.
    pub changes: Vec<Change<'a>>,
    // The bases of the requirements drafted anew, each under the id it
    // takes, in id order.
    pub drafted: Vec<Basis<'a>>,
    // What the operator must resolve before anything is proposed.
    pub unresolved: Vec<String>,
}

impl<'a> ChangeSet<'a> {
    // New requirements take placeholders above those `requirements` hold.
    //
    // # Errors
    //
    // `retire-unmatched` when a `retire` matches no standing requirement.
    pub fn derive(requirements: &'a [Requirement], bases: Vec<Basis<'a>>) -> Result<Self, Error> {
        let unmatched: Vec<&Contributor<'_>> = bases
            .iter()
            .filter(|basis| basis.records().is_empty())
            .flat_map(Basis::withdrawals)
            .collect();
        if !unmatched.is_empty() {
            return Err(retire_unmatched(&unmatched));
        }

        let held: Vec<Key<ReqId>> = requirements
            .iter()
            .map(|requirement| id::held(&requirement.id))
            .collect::<Result<_, _>>()?;
        let mut placing = Placing {
            requirements,
            free: Box::new(id::placeholders(held.clone())),
            set: Self {
                changes: Vec::with_capacity(bases.len()),
                drafted: Vec::new(),
                unresolved: Vec::new(),
            },
        };
        for basis in bases {
            let records = basis.records();
            match records.as_slice() {
                _ if !basis.changed() => placing.standing(basis, &records)?,
                [] => placing.added(basis)?,
                [id] => placing.matched(basis, *id)?,
                _ => placing.ambiguous(&basis, &records)?,
            }
        }
        let mut set = placing.set;
        let order: BTreeMap<Key<ReqId>, usize> =
            held.into_iter().enumerate().map(|(position, id)| (id, position)).collect();
        set.changes.sort_by_key(|change| {
            (order.get(&change.id).copied().unwrap_or(usize::MAX), change.id)
        });
        set.drafted.sort_by_key(|basis| basis.id);
        Ok(set)
    }

    // Changes each standing requirement in `parents` the change set keeps,
    // so a scenario withdrawal touches it: its scenarios are edited, and a
    // source read whole cannot retire it by silence. One the change set
    // retires has no scenario left to edit.
    pub fn touch(&mut self, parents: impl IntoIterator<Item = Key<ReqId>>) {
        for id in parents {
            for change in self.changes.iter_mut().filter(|c| c.id == id && c.class == Class::Kept) {
                change.class = Class::Changed;
            }
        }
    }

    // Retires every requirement a behaviour source read whole falls silent
    // on: under a stem the source's requirement claims cover, a
    // requirement no claim of the change touched is withdrawn by the
    // source's silence and cites the source. A prose source's scope is
    // passed over, since a brief states a change and never its subject
    // whole, and the first source in declaration order to cover a stem is
    // the one cited.
    pub fn retire_by_scope(&mut self, extracts: &[Extract]) {
        for extract in extracts.iter().filter(|extract| extract.scope == Scope::Whole) {
            if extract.kind != SourceKind::Behaviour {
                tracing::info!(
                    source = %extract.source,
                    kind = %extract.kind,
                    "the source is read whole, which only a behaviour source's scope says; \
                     its silence retires nothing"
                );
                continue;
            }
            let covered: BTreeSet<&str> = extract
                .evidence
                .claims
                .iter()
                .filter(|claim| claim.kind == ClaimKind::Requirement)
                .filter_map(|claim| claim.id.as_deref())
                .map(id::stem)
                .collect();
            for change in &mut self.changes {
                let Some(base) = change.base else { continue };
                let untouched = change.class == Class::Kept && change.sources.is_empty();
                if !untouched || !covered.contains(id::stem(&base.subject)) {
                    continue;
                }
                tracing::info!(
                    source = %extract.source,
                    requirement = %change.id,
                    subject = %base.subject,
                    "retired by scope: the source read whole states nothing of it"
                );
                change.class = Class::Retired;
                change.sources = vec![Cited {
                    source: extract.source.clone(),
                    claim: base.subject.clone(),
                    path: None,
                }];
            }
        }
    }
}

// A change set as `derive` places each group of the grouping into it.
struct Placing<'a> {
    requirements: &'a [Requirement],
    free: Box<dyn Iterator<Item = Key<ReqId>> + 'a>,
    set: ChangeSet<'a>,
}

impl<'a> Placing<'a> {
    fn base(&self, id: Key<ReqId>) -> Result<&'a Requirement, Error> {
        let id = id.to_string();
        self.requirements.iter().find(|requirement| requirement.id == id).ok_or_else(|| {
            server_error!("standing requirement {id} is not in the current specification")
        })
    }

    fn keep(&mut self, records: &[Key<ReqId>]) -> Result<(), Error> {
        for &id in records {
            let base = self.base(id)?;
            self.set.changes.push(kept(id, base));
        }
        Ok(())
    }

    // Standing requirements no claim of the run states: each kept, unless a
    // criterion covers the one requirement, whose scenarios are redrafted.
    fn standing(&mut self, basis: Basis<'a>, records: &[Key<ReqId>]) -> Result<(), Error> {
        match (records, basis.covered()) {
            ([id], true) => {
                let base = self.base(*id)?;
                let sources = sources(&basis);
                self.set.drafted.push(basis.redrafted(*id, &base.scenarios));
                self.set.changes.push(Change {
                    id: *id,
                    class: Class::Changed,
                    base: Some(base),
                    sources,
                    stated: Vec::new(),
                });
                Ok(())
            }
            (_, true) => {
                self.set.unresolved.push(format!(
                    "a criterion covers `{}`, which {} share; name the one it covers",
                    basis.subject,
                    listed(records)
                ));
                self.keep(records)
            }
            (_, false) => self.keep(records),
        }
    }

    // Claims standing alone: a requirement added under the next free id.
    fn added(&mut self, basis: Basis<'a>) -> Result<(), Error> {
        let keeps: Vec<String> = basis
            .contributors()
            .filter(|member| member.keeps)
            .map(|member| format!("`{}` from `{}`", member.id, member.source))
            .collect();
        if !keeps.is_empty() {
            self.set.unresolved.push(format!(
                "{} only keeps a behaviour no standing requirement states; name the requirement \
                 it keeps, or state the behaviour",
                keeps.join(", ")
            ));
            return Ok(());
        }
        if basis.statement().is_none() {
            self.set.unresolved.push(conflict(&basis, None));
            return Ok(());
        }
        let id =
            self.free.next().ok_or_else(|| server_error!("the requirement ids are exhausted"))?;
        let sources = sources(&basis);
        let stated = stated(&basis);
        let amended = basis
            .amended(id, &[])
            .ok_or_else(|| server_error!("requirement {id} has no claim to draft from"))?;
        self.set.drafted.push(amended);
        self.set.changes.push(Change {
            id,
            class: Class::Added,
            base: None,
            sources,
            stated,
        });
        Ok(())
    }

    // Claims beside one standing requirement: it is retired, kept, or changed
    // under its id by what they say.
    fn matched(&mut self, mut basis: Basis<'a>, id: Key<ReqId>) -> Result<(), Error> {
        let base = self.base(id)?;
        if basis.withdraws() {
            self.set.changes.push(Change {
                id,
                class: Class::Retired,
                base: Some(base),
                sources: basis.withdrawals().map(Cited::from).collect(),
                stated: Vec::new(),
            });
            return Ok(());
        }
        let sources = sources(&basis);
        let stated = stated(&basis);
        if basis.statement().is_none() {
            self.set.unresolved.push(conflict(&basis, Some(id)));
            self.set.changes.push(kept(id, base));
            return Ok(());
        }

        // compare what the claims state with what stands
        let (restating, outranked): (Vec<Cited>, Vec<Cited>) = {
            let mut restating = Vec::new();
            let mut outranked = Vec::new();
            for (position, class) in basis.classes.iter().enumerate() {
                let claims = class.iter().filter(|member| member.record.is_none());
                let into = if position == 0 { &mut restating } else { &mut outranked };
                into.extend(claims.map(Cited::from));
            }
            (restating, outranked)
        };
        let deferred = basis.defer_to(id);
        let same = basis.statement() == Some(base.statement.as_str())
            && basis.subject == base.subject
            && !basis.covered();

        let class = if same {
            for cited in &restating {
                tracing::info!(
                    source = %cited.source,
                    claim = %cited.claim,
                    requirement = %id,
                    "kept as it stands: the claim says what the requirement states"
                );
            }
            for cited in &outranked {
                tracing::info!(
                    source = %cited.source,
                    claim = %cited.claim,
                    requirement = %id,
                    "outranked: a higher-ranked claim keeps the requirement as it stands"
                );
            }
            Class::Kept
        } else {
            let drafted = if deferred {
                basis.redrafted(id, &base.scenarios)
            } else {
                basis
                    .amended(id, &base.scenarios)
                    .ok_or_else(|| server_error!("requirement {id} has no claim to draft from"))?
            };
            self.set.drafted.push(drafted);
            Class::Changed
        };
        self.set.changes.push(Change {
            id,
            class,
            base: Some(base),
            sources,
            stated,
        });
        Ok(())
    }

    // Claims beside two or more standing requirements sharing a subject: no
    // record can be told for them, so each stands and the operator says.
    fn ambiguous(&mut self, basis: &Basis<'a>, records: &[Key<ReqId>]) -> Result<(), Error> {
        let claims: Vec<String> = basis
            .contributors()
            .filter(|member| member.record.is_none())
            .map(|member| format!("`{}` from `{}`", member.id, member.source))
            .collect();
        self.set.unresolved.push(format!(
            "{} could revise or withdraw {}, which share the subject `{}`; name the one it means",
            claims.join(", "),
            listed(records),
            basis.subject
        ));
        self.keep(records)
    }
}

// The claims of the run behind `basis`: its contributors from the run's
// sources, then the criteria that cover it.
fn sources(basis: &Basis<'_>) -> Vec<Cited> {
    basis
        .contributors()
        .filter(|member| member.record.is_none())
        .map(Cited::from)
        .chain(basis.criteria.iter().cloned())
        .collect()
}

const fn kept(id: Key<ReqId>, base: &Requirement) -> Change<'_> {
    Change {
        id,
        class: Class::Kept,
        base: Some(base),
        sources: Vec::new(),
        stated: Vec::new(),
    }
}

// The ids of the run's requirement claims behind `basis`, each once by
// descending authority: neither a withdrawal nor a criterion, which a basis
// cites beside them.
fn stated<'a>(basis: &Basis<'a>) -> Vec<&'a str> {
    let mut stated = Vec::new();
    for member in basis.contributors() {
        if member.record.is_none() && !member.withdraws && !stated.contains(&member.id) {
            stated.push(member.id);
        }
    }
    stated
}

fn listed(records: &[Key<ReqId>]) -> String {
    records.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
}

// A conflict as the operator resolves it: the subject, the record where
// one stands, and each competing class with its sources and rank.
fn conflict(basis: &Basis<'_>, record: Option<Key<ReqId>>) -> String {
    let at = record.map_or_else(|| "a new requirement".to_owned(), |id| id.to_string());
    format!(
        "`{}` ({at}) is in conflict between sources tied at the top rank: {}",
        basis.subject,
        basis.competing().join(" | ")
    )
}

// The `retire-unmatched` refusal: `retires` withdraw behaviours no
// requirement of the current specification states, so there is nothing to
// retire and a silent pass would lose the withdrawal.
fn retire_unmatched(retires: &[&Contributor<'_>]) -> Error {
    let named = retires
        .iter()
        .map(|retire| format!("`{}` from `{}`", retire.id, retire.source))
        .collect::<Vec<_>>()
        .join(", ");
    let what = if retires.len() > 1 { "withdraw behaviours" } else { "withdraws a behaviour" };
    Error::bad_request(
        "retire-unmatched",
        format!("retire {named} {what} no requirement of the current specification states"),
    )
}
