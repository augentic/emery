//! Resolves a change request against what is current for its target into a complete proposal.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::str::FromStr;

use emery_adapter::spec::{Requirement, Specification};
use omnia_sdk::{Error, bad_request, server_error};
use serde::Serialize;

use super::Request;
use crate::blueprint::{Blueprint, Changes, Record, Summary};
use crate::current::{Base, Current};
use crate::id::{self, AdrId, BadId, ConId, ReqId, ScnId, is_placeholder};
use crate::store::{self, Binding};
use crate::vcs::{BuildRepo, TargetRef};

/// A change request resolved against what is current for its target: a complete proposal.
///
/// It serialises with each field named in kebab-case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Resolution {
    /// The proposal's ID, over the target, `base` and the three documents.
    ///
    /// It is the ID `emery specify` would stage these documents under.
    pub proposal: String,
    /// The commit the request was resolved against: what is current for the target.
    pub base: String,
    /// The complete proposed specification.
    pub specification: Specification,
    /// Every record the proposal adds, changes or retires against `base`.
    pub changes: Summary,
    /// The requirements a contract edit reaches, in ID order, edited or not.
    pub affected: Vec<String>,
    /// The permanent ID each placeholder took, by placeholder.
    pub numbered: BTreeMap<String, String>,
    /// The records `base` holds that the request's `authored-at` commit lacked.
    ///
    /// Requirements come first, then decisions, then contracts, each in the
    /// order `base` holds them. Each is listed for review beside the
    /// request's additions and is never matched to one.
    pub intervening: Vec<String>,
}

impl Request {
    /// Resolves the request against what is current for `target` into a complete proposal.
    ///
    /// The request is held to [`check`](Self::check) first. Then each record
    /// in `base` is compared byte for byte with the record of its ID that is
    /// current:
    ///
    /// - equal to the original, its replacement stands, or it retires;
    /// - equal to the replacement already, or already absent for a
    ///   retirement, the edit is no change;
    /// - anything else conflicts.
    ///
    /// A record the request does not hold stands as it is current. Additions
    /// are numbered in the order `proposed` holds them, per kind, above the
    /// highest ID of that kind any commit reachable from the current one held.
    /// An added requirement's scenarios are numbered from `SCN-001`, and a
    /// contract naming a placeholder names its number. The result is held to
    /// every rule a specification keeps.
    ///
    /// Nothing is written, and no model or source is consulted.
    ///
    /// # Errors
    ///
    /// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when the request fails
    ///   its check or names another target, and with code
    ///   `proposal-unresolved` naming each conflict, including a link the
    ///   result breaks. The refusals of what a target holds that
    ///   [`show`](crate::show::show) names apply as well.
    /// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code
    ///   `revision-not-found` when the repository no longer holds the
    ///   `authored-at` commit, or the current commit does not descend from
    ///   it. The request must be authored again. With code
    ///   `spec-not-generated` when the target has no commit.
    /// - Returns [`omnia_sdk::ErrorKind::ServerError`] when version control or
    ///   serialisation fails.
    pub async fn resolve(&self, target: &TargetRef) -> Result<Resolution, Error> {
        // the request on its own
        self.check().map_err(|refusal| {
            bad_request!("the change request for target `{}`: {refusal}", self.target)
        })?;
        if target.name != self.target {
            return Err(bad_request!(
                "the change request is for target `{}`, not `{}`",
                self.target,
                target.name
            ));
        }

        // what is current, and what the request was authored over
        let repo = target.repo()?;
        let current = Current::resolve(&repo, &target.name).await?;
        let (Some(base), Some(binding)) = (current.blueprint()?, Binding::of(&current)) else {
            return Err(store::not_generated(&current).await);
        };
        let commit = binding.commit();
        let authored = self.authored(&repo, commit).await?;
        let used = repo.used(commit).await?;

        // the edits, record by record
        let mut edits = Edits::at(commit);
        let mut requirements =
            edits.apply(base.requirements(), &self.base.requirements, &self.proposed.requirements);
        let mut decisions =
            edits.apply(base.decisions(), &self.base.decisions, &self.proposed.decisions);
        let mut contracts =
            edits.apply(base.contracts(), &self.base.contracts, &self.proposed.contracts);
        if !edits.conflicts.is_empty() {
            return Err(unresolved(&self.target, &edits.conflicts));
        }

        // the additions, numbered above every id the history held
        for requirement in &mut requirements {
            if is_placeholder(&requirement.id, Requirement::PREFIX) {
                for (scenario, id) in requirement.scenarios.iter_mut().zip(ScnId::sequence()) {
                    scenario.id = id.to_string();
                }
            }
        }
        let mut numbered = BTreeMap::new();
        let free =
            ReqId::free_after(used.requirement.into_iter().chain(held_ids(base.requirements())?));
        number(&mut requirements, free, &mut numbered)?;
        let free = AdrId::free_after(used.decision.into_iter().chain(held_ids(base.decisions())?));
        number(&mut decisions, free, &mut numbered)?;
        let free = ConId::free_after(used.contract.into_iter().chain(held_ids(base.contracts())?));
        number(&mut contracts, free, &mut numbered)?;
        for contract in &mut contracts {
            for id in &mut contract.requirements {
                if let Some(permanent) = numbered.get(id) {
                    id.clone_from(permanent);
                }
            }
        }

        // the whole proposal, held to a specification's rules
        let proposed = Blueprint::new(requirements, decisions, contracts)
            .map_err(|refusal| unresolved(&self.target, &[refusal.to_string()]))?;
        let changes = Changes::between(base, &proposed);
        let proposal = store::identify(&binding, &proposed.documents()?);
        Ok(Resolution {
            proposal,
            base: commit.to_owned(),
            changes: changes.summary(),
            affected: changes.affected().to_vec(),
            numbered,
            intervening: intervening(base, &authored),
            specification: proposed.into_specification(),
        })
    }

    // The specification at `authored-at`, which `commit`, the current one,
    // must descend from.
    async fn authored(&self, repo: &BuildRepo, commit: &str) -> Result<Blueprint, Error> {
        let authored = &self.authored_at;
        let unavailable = |why: String| {
            Error::not_found(
                "revision-not-found",
                format!(
                    "the change request for target `{}` was authored at commit `{authored}`, which \
                     {why}; abandon the request and author it again over the current \
                     specification",
                    self.target
                ),
            )
        };
        if !repo.holds(authored).await? {
            return Err(unavailable(format!("`{}` no longer holds", repo.path())));
        }
        if !repo.descends(authored, commit).await? {
            return Err(unavailable(format!(
                "the current commit `{commit}` does not descend from"
            )));
        }
        match Base::at(repo, authored).await? {
            Base::Blueprint { blueprint, .. } => Ok(blueprint),
            Base::New | Base::Unmanaged => Err(unavailable("holds no specification".to_owned())),
        }
    }
}

// The request's edits applied at one commit, and the conflicts they met.
struct Edits<'a> {
    commit: &'a str,
    conflicts: Vec<String>,
}

impl<'a> Edits<'a> {
    const fn at(commit: &'a str) -> Self {
        Self {
            commit,
            conflicts: Vec::new(),
        }
    }

    // The records of one kind once the edits apply to `current`, additions
    // last under their placeholders. An original that no longer matches
    // what is current is a conflict.
    fn apply<R: Record>(&mut self, current: &[R], originals: &[R], proposed: &[R]) -> Vec<R> {
        let commit = self.commit;
        let mut records = current.to_vec();
        for original in originals {
            let id = original.id();
            let replacement = proposed.iter().find(|record| record.id() == id);
            let at = records.iter().position(|record| record.id() == id);
            match (at, replacement) {
                (Some(at), Some(new)) if records[at] == *original => records[at] = new.clone(),
                (Some(at), None) if records[at] == *original => {
                    records.remove(at);
                }
                (Some(at), Some(new)) if records[at] == *new => {}
                (None, None) => {}
                (Some(_), _) => self.conflicts.push(format!(
                    "`{id}` at commit `{commit}` differs from the original the request edits"
                )),
                (None, Some(_)) => self.conflicts.push(format!(
                    "`{id}`, which the request edits, is retired at commit `{commit}`"
                )),
            }
        }
        let additions = proposed.iter().filter(|record| is_placeholder(record.id(), R::PREFIX));
        records.extend(additions.cloned());
        records
    }
}

// Gives each placeholder of `records` the next ID `free` yields, in order.
fn number<R: Record, I: Display>(
    records: &mut [R], mut free: impl Iterator<Item = I>, numbered: &mut BTreeMap<String, String>,
) -> Result<(), Error> {
    for record in records.iter_mut().filter(|record| is_placeholder(record.id(), R::PREFIX)) {
        let id = free
            .next()
            .ok_or_else(|| server_error!("no `{}` ID is left for `{}`", R::PREFIX, record.id()))?
            .to_string();
        numbered.insert(record.id().to_owned(), id.clone());
        *record.id_mut() = id;
    }
    Ok(())
}

// The IDs of records a specification the engine read holds.
fn held_ids<R: Record, T: FromStr<Err = BadId>>(records: &[R]) -> Result<Vec<T>, Error> {
    records.iter().map(|record| id::held(record.id())).collect()
}

// The IDs `base` holds and `authored` lacked, requirements first.
fn intervening(base: &Blueprint, authored: &Blueprint) -> Vec<String> {
    fn added<R: Record>(base: &[R], authored: &[R]) -> Vec<String> {
        let before: BTreeSet<&str> = authored.iter().map(Record::id).collect();
        base.iter().map(Record::id).filter(|id| !before.contains(id)).map(str::to_owned).collect()
    }
    let mut ids = added(base.requirements(), authored.requirements());
    ids.extend(added(base.decisions(), authored.decisions()));
    ids.extend(added(base.contracts(), authored.contracts()));
    ids
}

// The `proposal-unresolved` refusal naming each conflict.
fn unresolved(target: &str, conflicts: &[String]) -> Error {
    Error::bad_request(
        "proposal-unresolved",
        format!(
            "the change request for target `{target}` cannot be resolved against the current \
             commit: {}; reconcile the request",
            conflicts.join("; ")
        ),
    )
}
