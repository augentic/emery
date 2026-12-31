//! Resolves a change request against what is current for its target into a complete proposal.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::str::FromStr;

use emery_adapter::spec::{Requirement, Specification};
use omnia_sdk::{Error, bad_request, server_error};
use sha2::{Digest as _, Sha256};

use super::Request;
use crate::blueprint::{Blueprint, Change, Changes, Documents, Record, Summary};
use crate::current::{Base, Current};
use crate::id::{self, AdrId, BadId, ConId, ReqId, ScnId, is_placeholder};
use crate::vcs::{BuildRepo, TargetRef, Used};

/// Opens the description of each refusal to resolve a change request, so a caller can key a hint on it.
///
/// [`review`](crate::show::review) and [`build`](crate::build::build) raise
/// it with codes `proposal-unresolved` and `revision-not-found`, and
/// [`run`](super::run) with code `revision-not-found`.
pub const CHANGE_REQUEST: &str = "the change request for target";

// A request resolved, with what its review shows beside the resolution.
pub struct Resolved {
    pub proposal: String,
    pub base: String,
    // What is current: the specification at `base`.
    pub current: Blueprint,
    pub proposed: Blueprint,
    // The bytes the proposal ID authenticates.
    pub documents: Documents<Vec<u8>>,
    pub changes: Changes,
    pub numbered: BTreeMap<String, String>,
    pub intervening: Vec<String>,
    // The request's operations that change nothing at `base`, each named as
    // the request names it.
    pub applied: Summary,
    // The IDs the history reachable from `base` held, which additions are
    // numbered above.
    pub used: Used,
}

impl Request {
    // Resolves the request against what is current for `target`, by the rule
    // `show::review` documents.
    pub(crate) async fn resolve(&self, target: &TargetRef) -> Result<Resolved, Error> {
        let repo = target.repo()?;
        self.matches(&target.name)?;
        let current = Current::resolve(&repo, &target.name).await?;
        self.over(&repo, &current).await
    }

    // As `resolve`, against `current`, what is current for the request's
    // target in `repo`, which the caller read already.
    pub(crate) async fn over(
        &self, repo: &BuildRepo, current: &Current,
    ) -> Result<Resolved, Error> {
        // the request on its own
        self.matches(&current.target)?;

        // what is current
        let held = match &current.base {
            Base::Blueprint { blueprint, .. } => blueprint.clone(),
            Base::Unmanaged => return Err(current.unmanaged()),
            Base::New => return Err(current.not_generated()),
        };
        let Some(commit) = current.commit.as_deref() else {
            return Err(current.not_generated());
        };
        self.against(repo, commit, held).await
    }

    // As `over`, against `commit`, a past commit of `repo` that holds a
    // specification, such as the base a delivery of the request was built
    // on. The caller holds the request to its target.
    pub(crate) async fn at(&self, repo: &BuildRepo, commit: &str) -> Result<Resolved, Error> {
        match Base::at(repo, commit).await? {
            Base::Blueprint { blueprint, .. } => self.against(repo, commit, blueprint).await,
            Base::New | Base::Unmanaged => {
                Err(server_error!("commit `{commit}` holds no system specification"))
            }
        }
    }

    // The request resolved against `commit` of `repo`, which holds `held`.
    async fn against(
        &self, repo: &BuildRepo, commit: &str, held: Blueprint,
    ) -> Result<Resolved, Error> {
        // what the request was authored over
        let base = &held;
        self.reachable(repo, commit).await?;
        let authored = self.authored(repo).await?;
        let used = repo.used(commit).await?;

        // the edits, each added scenario numbered above every one its
        // requirement held, applied and numbered as a whole proposal
        let proposed = Specification {
            requirements: self.numbered_scenarios(&used, base.requirements())?,
            ..self.proposed.clone()
        };
        let (proposed, numbered) = apply(base, &used, commit, &self.base, &proposed, |refusals| {
            unresolved(&self.target, refusals)
        })?;
        let changes = Changes::between(base, &proposed);
        let documents = proposed.documents()?.map(String::into_bytes);
        let proposal = identify(&self.target, commit, &documents);
        let applied = self.applied(&changes.summary(), &numbered);
        Ok(Resolved {
            proposal,
            base: commit.to_owned(),
            intervening: intervening(base, &authored),
            current: held,
            proposed,
            documents,
            changes,
            numbered,
            applied,
            used,
        })
    }

    // Whether the request adds a scenario to a requirement it edits, which
    // only the history can number.
    pub(crate) fn adds_scenarios(&self) -> bool {
        self.proposed.requirements.iter().any(|requirement| {
            self.original(requirement).is_some_and(|original| {
                requirement
                    .scenarios
                    .iter()
                    .any(|s| original.scenarios.iter().all(|held| held.id != s.id))
            })
        })
    }

    // The request's proposed requirements with their scenarios numbered as
    // review shows them, which a refinement addresses them by:
    //
    // - an added requirement's from `SCN-001`, in order;
    // - each scenario added to a requirement the request edits above every
    //   scenario id that requirement held in `used` or holds in the
    //   request's original, one already above them keeping its number;
    // - a requirement `current` already holds as proposed as it stands, so
    //   an edit applied elsewhere is never renumbered into a conflict.
    pub(crate) fn numbered_scenarios(
        &self, used: &Used, current: &[Requirement],
    ) -> Result<Vec<Requirement>, Error> {
        let mut proposed = self.proposed.requirements.clone();
        for requirement in &mut proposed {
            if is_placeholder(&requirement.id, Requirement::PREFIX) {
                for (scenario, id) in requirement.scenarios.iter_mut().zip(ScnId::sequence()) {
                    scenario.id = id.to_string();
                }
                continue;
            }
            if current.contains(requirement) {
                continue;
            }
            let Some(original) = self.original(requirement) else { continue };
            let held: Vec<ScnId> =
                original.scenarios.iter().map(|s| id::held(&s.id)).collect::<Result<_, _>>()?;
            let history = requirement.id.parse::<ReqId>().ok().and_then(|r| used.scenarios.get(&r));
            let floor = held.iter().chain(history).max().copied();
            let mut additions = Vec::new();
            let mut above = Vec::new();
            for (position, scenario) in requirement.scenarios.iter().enumerate() {
                let scenario: ScnId = id::held(&scenario.id)?;
                if held.contains(&scenario) {
                    continue;
                }
                if floor.is_none_or(|floor| scenario > floor) {
                    above.push(scenario);
                } else {
                    additions.push(position);
                }
            }
            let mut free = ScnId::free_after(floor.into_iter().chain(above));
            for position in additions {
                let id = free.next().ok_or_else(|| {
                    server_error!("the scenario ids of {} are exhausted", requirement.id)
                })?;
                requirement.scenarios[position].id = id.to_string();
            }
        }
        Ok(proposed)
    }

    // The record a proposed requirement replaces, `None` for an addition.
    fn original(&self, requirement: &Requirement) -> Option<&Requirement> {
        self.base.requirements.iter().find(|original| original.id == requirement.id)
    }

    // Refuses a request that fails its check or changes another target.
    pub(crate) fn matches(&self, target: &str) -> Result<(), Error> {
        self.check()
            .map_err(|refusal| bad_request!("{CHANGE_REQUEST} `{}`: {refusal}", self.target))?;
        if target != self.target {
            return Err(bad_request!(
                "the change request is for target `{}`, not `{target}`",
                self.target
            ));
        }
        Ok(())
    }

    // The operations the request makes that `changes` lacks, an addition
    // matched under the number `numbered` gave its placeholder.
    fn applied(&self, changes: &Summary, numbered: &BTreeMap<String, String>) -> Summary {
        let made = |change: &Change| {
            let id = numbered.get(&change.id).unwrap_or(&change.id);
            changes.0.iter().any(|done| done.operation == change.operation && done.id == *id)
        };
        let requested = Summary::between(&self.base, &self.proposed);
        Summary(requested.0.into_iter().filter(|change| !made(change)).collect())
    }

    pub(crate) async fn reachable(&self, repo: &BuildRepo, commit: &str) -> Result<(), Error> {
        let authored = &self.authored_at;
        if !repo.holds(authored).await? {
            return Err(self.unavailable(format!("`{}` no longer holds", repo.path())));
        }
        if !repo.descends(authored, commit).await? {
            return Err(
                self.unavailable(format!("the current commit `{commit}` does not descend from"))
            );
        }
        Ok(())
    }

    // Both review and reconciliation compare additions against the same
    // reachable specification, before reconciliation moves `authored-at`.
    pub(crate) async fn authored(&self, repo: &BuildRepo) -> Result<Blueprint, Error> {
        match Base::at(repo, &self.authored_at).await? {
            Base::Blueprint { blueprint, .. } => Ok(blueprint),
            Base::New | Base::Unmanaged => Err(self.unavailable("holds no specification")),
        }
    }

    fn unavailable(&self, why: impl Display) -> Error {
        Error::not_found(
            "revision-not-found",
            format!(
                "{CHANGE_REQUEST} `{}` was authored at commit `{}`, which {why}; \
                 abandon the request and author it again over the current specification",
                self.target, self.authored_at
            ),
        )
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

// The specification `held` becomes at `commit` once `base` and `proposed`
// apply, with the permanent ID each placeholder took. Additions are numbered
// above every ID `used` or `held` holds. A conflicting original or a broken
// rule of a specification is refused as `refused` words it.
pub fn apply(
    held: &Blueprint, used: &Used, commit: &str, base: &Specification, proposed: &Specification,
    refused: impl Fn(&[String]) -> Error,
) -> Result<(Blueprint, BTreeMap<String, String>), Error> {
    // the edits, record by record
    let mut edits = Edits::at(commit);
    let mut requirements =
        edits.apply(held.requirements(), &base.requirements, &proposed.requirements);
    let mut decisions = edits.apply(held.decisions(), &base.decisions, &proposed.decisions);
    let mut contracts = edits.apply(held.contracts(), &base.contracts, &proposed.contracts);
    if !edits.conflicts.is_empty() {
        return Err(refused(&edits.conflicts));
    }

    // the additions, numbered above every id the history held
    let mut numbered = BTreeMap::new();
    let free =
        ReqId::free_after(used.requirement.into_iter().chain(held_ids(held.requirements())?));
    number(&mut requirements, free, &mut numbered)?;
    let free = AdrId::free_after(used.decision.into_iter().chain(held_ids(held.decisions())?));
    number(&mut decisions, free, &mut numbered)?;
    let free = ConId::free_after(used.contract.into_iter().chain(held_ids(held.contracts())?));
    number(&mut contracts, free, &mut numbered)?;
    for contract in &mut contracts {
        for id in &mut contract.requirements {
            if let Some(permanent) = numbered.get(id) {
                id.clone_from(permanent);
            }
        }
    }

    // the whole specification, held to a specification's rules
    let blueprint = Blueprint::new(requirements, decisions, contracts)
        .map_err(|refusal| refused(&[refusal.to_string()]))?;
    Ok((blueprint, numbered))
}

// A proposal's ID: a digest over the target, the commit it was resolved
// against, and the three documents, each framed by its length.
pub fn identify(target: &str, commit: &str, documents: &Documents<Vec<u8>>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"emery proposal\n");
    let bodies = documents.named().into_iter().map(|(_, body)| body.as_slice());
    for field in [target.as_bytes(), commit.as_bytes()].into_iter().chain(bodies) {
        hasher.update(field.len().to_string().as_bytes());
        hasher.update(b"\n");
        hasher.update(field);
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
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
pub fn intervening(base: &Blueprint, authored: &Blueprint) -> Vec<String> {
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
            "{CHANGE_REQUEST} `{target}` cannot be resolved against the current commit: {}; \
             reconcile the request",
            conflicts.join("; ")
        ),
    )
}
