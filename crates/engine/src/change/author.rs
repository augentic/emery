//! Authors a change request from configured sources: drafts a new request, or refines an open one.
//!
//! A run reconciles its claims as [`sources`](crate::sources) describes,
//! against the target's current specification with the refined request's
//! edits applied, so an
//! earlier edit stands until a claim touches it. What it drafts goes back
//! into the request's two affected sets, compared with the current
//! specification by kind and ID.

use std::collections::BTreeSet;

use emery_adapter::source::SourceContent;
use emery_adapter::spec::{Requirement, Specification};
use omnia_sdk::{Error, bad_request, server_error};

use super::{Citation, NO_LONGER_APPLIES, Request, WorkItem};
use crate::blueprint::{self, Summary};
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
}

// What one authoring run proposes.
pub struct AuthorOutput {
    // Absent when the run changes nothing, so nothing is saved.
    pub request: Option<Request>,
    // Against the request it refined.
    pub changes: Summary,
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
    let before = match &input.request {
        Some(request) => {
            reachable(&repo, request, &commit).await?;
            let used =
                if request.adds_scenarios() { repo.used(&commit).await? } else { Used::default() };
            let proposed = request.numbered_scenarios(&used, &git.requirements)?;
            applied(request, &proposed, &git)?
        }
        None => git.clone(),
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
    } = draft(&before, bootstrap, &extracts).await?;
    reserve(&mut after.requirements, &before.requirements, &git.requirements)?;
    let changes = Summary::between(&before, &after);
    if changes.is_empty() {
        tracing::info!(target = %target.name, "the sources change nothing; nothing is saved");
        return Ok(AuthorOutput {
            request: None,
            changes,
            uncovered: Summary::default(),
            repositories,
        });
    }
    citations.retain(|id, _| changes.names(id));

    // the request as the run leaves it
    let mut request = input.request.unwrap_or_else(|| Request {
        target: target.name,
        authored_at: commit,
        title: words.lines().next().unwrap_or_default().to_owned(),
        intent: words.clone(),
        notes: Vec::new(),
        base: Specification::default(),
        proposed: Specification::default(),
        work_items: Vec::new(),
        citations: Vec::new(),
    });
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
            "the sources leave no work item naming {}, so nothing was saved; name them in a work \
             item of the request first",
            records.join(", ")
        ));
    }
    let uncovered = request
        .check()
        .map_err(|refusal| server_error!("the authored request is invalid: {refusal}"))?;
    Ok(AuthorOutput {
        request: Some(request),
        changes,
        uncovered,
        repositories,
    })
}

// Refuses a request whose `authored-at` the repository no longer holds, or
// that `commit`, the current one, does not descend from. Refining keeps
// `authored-at`, so no later refinement could resolve it.
async fn reachable(repo: &BuildRepo, request: &Request, commit: &str) -> Result<(), Error> {
    let authored = &request.authored_at;
    let why = if !repo.holds(authored).await? {
        format!("`{}` no longer holds", repo.path())
    } else if !repo.descends(authored, commit).await? {
        format!("the current commit `{commit}` does not descend from")
    } else {
        return Ok(());
    };
    Err(Error::not_found(
        "revision-not-found",
        format!(
            "the change request for target `{}` was authored at commit `{authored}`, which {why}; \
             abandon the request and author it again over the current specification",
            request.target
        ),
    ))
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

// The specification as `request` leaves `git`: each original replaced or
// withdrawn in place, then each addition, its requirements as `proposed`
// numbers their scenarios. Each original must stand in `git` byte for byte;
// one that does not is stale, and so is a contract naming a requirement the
// result lacks. Either refuses the run, each named.
fn applied(
    request: &Request, proposed: &[Requirement], git: &Specification,
) -> Result<Specification, Error> {
    let mut stale = Vec::new();
    let applied = Specification {
        requirements: overlay(
            &git.requirements,
            &request.base.requirements,
            proposed,
            |r| &r.id,
            &mut stale,
        ),
        decisions: overlay(
            &git.decisions,
            &request.base.decisions,
            &request.proposed.decisions,
            |d| &d.id,
            &mut stale,
        ),
        contracts: overlay(
            &git.contracts,
            &request.base.contracts,
            &request.proposed.contracts,
            |c| &c.id,
            &mut stale,
        ),
    };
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
    Ok(applied)
}

// One kind's records as a request's sets leave `git`'s, each original that
// `git` no longer holds byte for byte added to `stale`.
fn overlay<R: Clone + PartialEq>(
    git: &[R], base: &[R], proposed: &[R], id: impl Fn(&R) -> &String, stale: &mut Vec<String>,
) -> Vec<R> {
    let find = |records: &'_ [R], key: &String| records.iter().find(|r| id(r) == key).cloned();
    for original in base {
        let key = id(original);
        match find(git, key) {
            Some(standing) if standing == *original => {}
            Some(_) => stale.push(format!(
                "`{key}` changed in Git since the request was reconciled; abandon the request and \
                 author it again over the current specification"
            )),
            None => stale.push(format!(
                "`{key}` is no longer in Git; abandon the request and author it again over the \
                 current specification"
            )),
        }
    }
    let mut records = Vec::with_capacity(git.len());
    for record in git {
        let key = id(record);
        if base.iter().all(|original| id(original) != key) {
            records.push(record.clone());
        } else {
            records.extend(find(proposed, key));
        }
    }
    records.extend(proposed.iter().filter(|r| base.iter().all(|o| id(o) != id(r))).cloned());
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
// dropped and an item left naming none gone, then one item for the run
// naming the records it changed that the request holds. The run's item is
// `item-N` above the highest such number, or the first free one when that
// number would overflow.
fn group(items: &mut Vec<WorkItem>, held: &BTreeSet<String>, changes: &Summary, words: &str) {
    for item in items.iter_mut() {
        item.records.retain(|id| held.contains(id));
    }
    let gone: BTreeSet<String> =
        items.iter().filter(|item| item.records.is_empty()).map(|item| item.id.clone()).collect();
    items.retain(|item| !item.records.is_empty());
    for item in items.iter_mut() {
        item.depends_on.retain(|id| !gone.contains(id));
    }

    let records: Vec<String> =
        changes.0.iter().map(|change| change.id.clone()).filter(|id| held.contains(id)).collect();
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
        depends_on: Vec::new(),
    });
}
