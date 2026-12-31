//! Authors a change request from configured sources: drafts a new request, or refines an open one.
//!
//! A run reconciles its claims as [`sources`](crate::sources) describes,
//! against the target's current specification with the refined request's
//! edits applied, so an
//! earlier edit stands until a claim touches it. What it drafts goes back
//! into the request's two affected sets, compared with the current
//! specification by kind and ID. [`examples`] instead adds recorded
//! examples an operator states in files, with no source and no turn.

pub mod examples;

use std::collections::{BTreeMap, BTreeSet};

use emery_adapter::source::SourceContent;
use emery_adapter::spec::{Contract, Decision, Requirement, Specification};
use omnia_sdk::{Error, bad_request, server_error};

use super::{Citation, NO_LONGER_APPLIES, Request, WorkItem, resolve};
use crate::blueprint::{self, Blueprint, Record, Summary};
use crate::current::Current;
use crate::id::{self, ScnId};
use crate::sources::{Bound, Citations, Drafted, Extracted, RepositorySource, SourceConfig, draft};
use crate::target_required;
use crate::vcs::{BuildRepo, TargetRef, Used};

// The sources one authoring run reads, the target, and the request it refines.
pub struct AuthorInput {
    // In declaration order, which reconciliation preserves for stable placeholders.
    pub sources: Vec<SourceConfig>,
    pub target: Option<TargetRef>,
    // `None` drafts a new request.
    pub request: Option<Request>,
    pub reconcile: bool,
}

// What one authoring run proposes.
pub struct AuthorOutput {
    // Absent when the run changes nothing, so nothing is saved.
    pub request: Option<Request>,
    // Against the request it refined.
    pub changes: Summary,
    pub dropped: Vec<String>,
    pub additions: Additions,
    // Each operation of the request no work item names.
    pub uncovered: Summary,
    // In declaration order, each at the commit its revision resolved to.
    pub repositories: Vec<RepositorySource>,
}

// Drafts a change request for the target `input` names, or refines the
// request it carries, by the rule `change::run` documents. It writes no
// store: saving the request is the caller's.
pub async fn author(input: AuthorInput) -> Result<AuthorOutput, Error> {
    let words = words(&input.sources);
    let bound = Bound::all(input.sources)?;
    let target = input.target.ok_or_else(target_required)?;
    if let Some(request) = &input.request {
        request
            .check()
            .map_err(|refusal| bad_request!("the request to refine is invalid: {refusal}"))?;
        if request.target != target.name {
            return Err(bad_request!(
                "the request changes `{}`, not `{}`",
                request.target,
                target.name
            ));
        }
    }

    // what is current for the target, read before any load so a target no
    // request may start from is refused unspent
    let repo = target.repo()?;
    let current = Current::start(&repo, &target.name).await?;
    let (Some(blueprint), Some(commit)) = (current.blueprint()?, current.commit.clone()) else {
        return Err(server_error!("`{}` has no commit after it was started", repo.path()));
    };
    let git = blueprint.clone().into_specification();
    let (before, conflicts) = match &input.request {
        Some(request) => applied(request, &repo, &commit, &git, input.reconcile).await?,
        None => (git.clone(), None),
    };

    // the records the claims propose over what the request leaves
    let Extracted {
        extracts,
        repositories,
    } = Bound::extract_all(&bound).await?;
    let bootstrap = current.is_new(&repo) && before.requirements.is_empty();
    let Drafted {
        proposed: mut after,
        mut citations,
    } = draft(&before, bootstrap, &extracts, conflicts.as_ref()).await?;
    reserve(&mut after.requirements, &before.requirements, &git.requirements)?;
    let changes = Summary::between(&before, &after);
    let dropped: Vec<_> = conflicts.into_iter().flatten().filter(|id| !changes.names(id)).collect();
    if changes.is_empty() && dropped.is_empty() {
        tracing::info!(target = %target.name, "the sources change nothing; nothing is saved");
        return Ok(AuthorOutput {
            request: None,
            changes,
            dropped,
            additions: Additions::default(),
            uncovered: Summary::default(),
            repositories,
        });
    }
    citations.retain(|id, _| changes.names(id));

    // the request as the run leaves it
    let mut request = input.request.unwrap_or_else(|| Request {
        target: target.name,
        authored_at: commit.clone(),
        title: words.lines().next().unwrap_or_default().to_owned(),
        intent: words.clone(),
        base: Specification::default(),
        proposed: Specification::default(),
        work_items: Vec::new(),
        citations: Vec::new(),
    });
    let mut additions = Additions::default();
    if input.reconcile {
        check_links(&after, Vec::new())?;
        let authored = request.authored(&repo).await?;
        additions = Additions::between(blueprint, &authored, &request.proposed);
        request.authored_at = commit;
    }
    (request.base, request.proposed) = sides(&git, after);
    let held = held(&request);
    if held.is_empty() {
        return Err(bad_request!(
            "the sources undo every edit the request holds, so nothing was saved; abandon the \
             request instead"
        ));
    }
    cite(&mut request.citations, &held, citations);
    group(&mut request.work_items, &held, &changes, &words);
    if request.work_items.is_empty() {
        let records: Vec<String> = held.iter().map(|id| format!("`{id}`")).collect();
        return Err(bad_request!(
            "the sources leave no work item naming {}, so nothing was saved; open a new change \
             with `emery change` and sources describing the edits to keep",
            records.join(", ")
        ));
    }
    let uncovered = request
        .check()
        .map_err(|refusal| server_error!("the authored request is invalid: {refusal}"))?;
    Ok(AuthorOutput {
        request: Some(request),
        changes,
        dropped,
        additions,
        uncovered,
        repositories,
    })
}

#[derive(Default)]
pub struct Additions {
    pub git: BTreeMap<String, String>,
    pub change: BTreeMap<String, String>,
}

impl Additions {
    fn between(current: &Blueprint, authored: &Blueprint, proposed: &Specification) -> Self {
        let ids: BTreeSet<_> = resolve::intervening(current, authored).into_iter().collect();
        if ids.is_empty() {
            return Self::default();
        }
        Self {
            git: headlines(
                current.requirements(),
                current.decisions(),
                current.contracts(),
                |id, _| ids.contains(id),
            ),
            change: headlines(
                &proposed.requirements,
                &proposed.decisions,
                &proposed.contracts,
                id::is_placeholder,
            ),
        }
    }
}

fn headlines(
    requirements: &[Requirement], decisions: &[Decision], contracts: &[Contract],
    include: impl Fn(&str, &str) -> bool,
) -> BTreeMap<String, String> {
    let requirements = requirements
        .iter()
        .filter(|r| include(&r.id, Requirement::PREFIX))
        .map(|r| (&r.id, &r.subject));
    let decisions =
        decisions.iter().filter(|d| include(&d.id, Decision::PREFIX)).map(|d| (&d.id, &d.title));
    let contracts =
        contracts.iter().filter(|c| include(&c.id, Contract::PREFIX)).map(|c| (&c.id, &c.name));
    requirements
        .chain(decisions)
        .chain(contracts)
        .map(|(id, title)| (id.clone(), title.clone()))
        .collect()
}

// Gives each scenario the run adds under an id the request withdrew from
// the original the next id above every one the original, the request and
// the run hold: resolution reads an id the original holds as that
// scenario, so a withdrawn id is never given to another example.
fn reserve(
    after: &mut [Requirement], before: &[Requirement], git: &[Requirement],
) -> Result<(), Error> {
    let ids = |requirement: Option<&Requirement>| -> Vec<String> {
        requirement.into_iter().flat_map(|r| &r.scenarios).map(|s| s.id.clone()).collect()
    };
    for requirement in after {
        let original = ids(git.iter().find(|r| r.id == requirement.id));
        let prior = ids(before.iter().find(|r| r.id == requirement.id));
        let reused: Vec<usize> = (0..requirement.scenarios.len())
            .filter(|&at| {
                let id = &requirement.scenarios[at].id;
                original.contains(id) && !prior.contains(id)
            })
            .collect();
        if reused.is_empty() {
            continue;
        }
        let held = original.iter().chain(&prior).chain(requirement.scenarios.iter().map(|s| &s.id));
        let held: Vec<ScnId> = held.map(|id| id::held(id)).collect::<Result<_, _>>()?;
        let mut free = ScnId::free_after(held);
        for at in reused {
            let id = free.next().ok_or_else(|| {
                server_error!("the scenario ids of {} are exhausted", requirement.id)
            })?;
            requirement.scenarios[at].id = id.to_string();
        }
    }
    Ok(())
}

// What the author asked for in this run: each source's inline text, or
// `name: path` for a path, in declaration order.
fn words(sources: &[SourceConfig]) -> String {
    let words: Vec<String> = sources
        .iter()
        .map(|source| match &source.content {
            SourceContent::Value(text) => text.trim().to_owned(),
            SourceContent::Workspace(path) => format!("{}: {path}", source.name),
        })
        .collect();
    words.join("\n\n")
}

// Reconciliation sets conflicting edits aside for the sources. It keeps
// the other edits' scenario IDs as stored: only resolution numbers them
// against history, since these edits cannot be redrafted in this run.
async fn applied(
    request: &Request, repo: &BuildRepo, commit: &str, git: &Specification, reconcile: bool,
) -> Result<(Specification, Option<BTreeSet<String>>), Error> {
    request.reachable(repo, commit).await?;
    let numbered;
    let proposed = if reconcile {
        &request.proposed.requirements
    } else {
        let used =
            if request.adds_scenarios() { repo.used(commit).await? } else { Used::default() };
        numbered = request.numbered_scenarios(&used, &git.requirements)?;
        &numbered
    };
    let mut stale = Vec::new();
    let applied = Specification {
        requirements: overlay(
            &git.requirements,
            &request.base.requirements,
            proposed,
            reconcile,
            &mut stale,
        ),
        decisions: overlay(
            &git.decisions,
            &request.base.decisions,
            &request.proposed.decisions,
            reconcile,
            &mut stale,
        ),
        contracts: overlay(
            &git.contracts,
            &request.base.contracts,
            &request.proposed.contracts,
            reconcile,
            &mut stale,
        ),
    };
    if reconcile {
        Ok((applied, Some(stale.into_iter().map(|(id, _)| id).collect())))
    } else {
        let reasons = stale.into_iter().map(|(id, why)| format!("`{id}` {why}")).collect();
        check_links(&applied, reasons)?;
        Ok((applied, None))
    }
}

fn check_links(applied: &Specification, mut stale: Vec<String>) -> Result<(), Error> {
    for contract in &applied.contracts {
        let known = |id: &str| applied.requirements.iter().any(|r| r.id == id);
        if let Err(refusal) = blueprint::validate_contract(contract, known) {
            stale.push(refusal.to_string());
        }
    }
    if !stale.is_empty() {
        let listed: Vec<String> = stale.iter().map(|item| format!("- {item}")).collect();
        return Err(Error::bad_request(
            "proposal-unresolved",
            format!("{NO_LONGER_APPLIES}, so nothing was saved:\n{}", listed.join("\n")),
        ));
    }
    Ok(())
}

// One kind's records as a request's sets leave `git`'s, each original that
// `git` no longer holds byte for byte added to `stale`. In reconciliation
// an edit Git already holds, including a retirement, needs no judgment.
fn overlay<R: Record>(
    git: &[R], base: &[R], proposed: &[R], reconcile: bool, stale: &mut Vec<(String, &'static str)>,
) -> Vec<R> {
    for original in base {
        let standing = git.iter().find(|r| r.id() == original.id());
        if reconcile && standing == proposed.iter().find(|r| r.id() == original.id()) {
            continue;
        }
        let why = match standing {
            Some(standing) if standing == original => continue,
            Some(_) => "changed in Git since the request was reconciled",
            None => "is no longer in Git",
        };
        stale.push((original.id().to_owned(), why));
    }
    let mut records = Vec::with_capacity(git.len());
    for record in git {
        if base.contains(record) {
            records.extend(proposed.iter().find(|r| r.id() == record.id()).cloned());
        } else {
            records.push(record.clone());
        }
    }
    records.extend(proposed.iter().filter(|r| base.iter().all(|o| o.id() != r.id())).cloned());
    records
}

// The request's two sets for `after` over `git`: each record `git` holds
// that `after` changes or lacks in `base`, and each record of `after` that
// `git` lacks or holds otherwise in `proposed`, in `after`'s order.
fn sides(git: &Specification, after: Specification) -> (Specification, Specification) {
    let (base_requirements, requirements) = split(&git.requirements, after.requirements, |r| &r.id);
    let (base_decisions, decisions) = split(&git.decisions, after.decisions, |d| &d.id);
    let (base_contracts, contracts) = split(&git.contracts, after.contracts, |c| &c.id);
    (
        Specification {
            requirements: base_requirements,
            decisions: base_decisions,
            contracts: base_contracts,
        },
        Specification {
            requirements,
            decisions,
            contracts,
        },
    )
}

fn split<R: Clone + PartialEq>(
    git: &[R], after: Vec<R>, id: impl Fn(&R) -> &String,
) -> (Vec<R>, Vec<R>) {
    let base = git
        .iter()
        .filter(|original| after.iter().find(|r| id(r) == id(original)) != Some(*original))
        .cloned()
        .collect();
    let proposed = after
        .into_iter()
        .filter(|record| git.iter().find(|o| id(o) == id(record)) != Some(record))
        .collect();
    (base, proposed)
}

// Every record ID either set of `request` holds.
fn held(request: &Request) -> BTreeSet<String> {
    [&request.base, &request.proposed]
        .into_iter()
        .flat_map(|records| {
            let requirements = records.requirements.iter().map(|r| r.id.clone());
            let decisions = records.decisions.iter().map(|d| d.id.clone());
            let contracts = records.contracts.iter().map(|c| c.id.clone());
            requirements.chain(decisions).chain(contracts)
        })
        .collect()
}

// The request's citations, then the run's own, each once. A citation of a
// record the request no longer holds is dropped, the run's included: a run
// can withdraw an addition, or restore a record as Git holds it.
fn cite(cited: &mut Vec<Citation>, held: &BTreeSet<String>, run: Citations) {
    cited.retain(|citation| held.contains(&citation.record_id));
    for (record_id, claims) in run {
        if !held.contains(&record_id) {
            continue;
        }
        for claim in claims {
            let citation = Citation {
                record_id: record_id.clone(),
                source: claim.source,
                claim: claim.claim,
                path: claim.path,
            };
            if !cited.contains(&citation) {
                cited.push(citation);
            }
        }
    }
}

// The request's work items, each reference to a record it no longer holds
// dropped and an item left naming none gone, then the run's item as
// `append` adds it, naming the records it changed that the request holds.
fn group(items: &mut Vec<WorkItem>, held: &BTreeSet<String>, changes: &Summary, words: &str) {
    items.retain_mut(|item| {
        item.records.retain(|id| held.contains(id));
        !item.records.is_empty()
    });

    let records: Vec<String> =
        changes.0.iter().map(|change| change.id.clone()).filter(|id| held.contains(id)).collect();
    append(items, records, words);
}

// One item for a run naming `records`, none when it names nothing. It is
// `item-N` above the highest such number among `items`, or the first free
// one when that number would overflow.
fn append(items: &mut Vec<WorkItem>, records: Vec<String>, words: &str) {
    if records.is_empty() {
        return;
    }
    let numbers: BTreeSet<u64> =
        items.iter().filter_map(|item| item.id.strip_prefix("item-")?.parse().ok()).collect();
    let number = numbers.last().map_or(Some(1), |highest| highest.checked_add(1));
    let number =
        number.unwrap_or_else(|| (1..=u64::MAX).find(|n| !numbers.contains(n)).unwrap_or(1));
    items.push(WorkItem {
        id: format!("item-{number}"),
        title: words.lines().next().unwrap_or_default().to_owned(),
        description: words.to_owned(),
        records,
    });
}
