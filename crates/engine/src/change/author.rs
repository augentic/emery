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
use emery_adapter::spec::Specification;
use omnia_sdk::{Error, bad_request, server_error};
use serde::{Deserialize, Serialize};

use super::{Citation, Request, WorkItem};
use crate::blueprint::{self, Summary};
use crate::current::Current;
use crate::sources::{Bound, Citations, Drafted, Extracted, RepositorySource, SourceConfig, draft};
use crate::target_required;
use crate::vcs::{BuildRepo, TargetRef};

/// The sources one authoring run reads, the target, and the request it refines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct AuthorInput {
    /// Sources in declaration order, which reconciliation preserves for stable placeholders.
    pub sources: Vec<SourceConfig>,
    /// The target the request changes; a run naming none is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
    /// The open request the run refines; `None` drafts a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<Request>,
}

/// What one authoring run proposes.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct AuthorOutput {
    /// The request as the run leaves it; absent when the run changes nothing, so nothing is saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<Request>,
    /// Each record the run adds, changes, or retires against the request it refined.
    pub changes: Summary,
    /// Each operation of the request no work item names.
    pub uncovered: Summary,
    /// The sources read from a repository, in declaration order, each at the
    /// commit its revision resolved to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<RepositorySource>,
}

/// Opens the description of the refusal to refine a change request whose edits no longer apply to the current specification.
///
/// [`author`] raises it with code `proposal-unresolved`, so a caller can
/// key a recovery hint on it.
pub const NO_LONGER_APPLIES: &str = "the request no longer applies to the current specification";

/// Drafts a change request for the target `input` names, or refines the request it carries.
///
/// The source list is checked first, then the target, before any adapter
/// loads. What is current for the target is the tip of its result branch,
/// `emery/<target>`, where it exists, else the commit the repository stands
/// at: a system specification. A new target, one whose engine-managed
/// repository is absent or has no commit, is first given its repository and
/// a first commit holding an empty specification, which a run that then
/// fails leaves standing. The refined request's edits are applied to what is
/// current, and claims are matched to the result as
/// [`sources`](crate::sources) describes. The run writes no store: saving the
/// request is the caller's.
///
/// A source read from a repository is checked out at its revision after the
/// adapters load, each repository fetched or cloned once however many
/// sources name it, and its working copy is removed once every source has
/// answered. Sources are extracted concurrently, and the first failure
/// among them ends the run.
///
/// - A record the run leaves alone keeps the request's edit, or is
///   untouched.
/// - A requirement, decision or contract the run adds takes a placeholder
///   above the request's highest of its kind (`REQ-NEW-1`), and keeps it on
///   a later refinement.
/// - `base` holds each changed or retired record as the current
///   specification holds it, and `proposed` each replacement and addition.
///   A record the result holds as the current specification does is in
///   neither.
/// - The run's words are each source's inline text, or `name: path` for a
///   path. They become a new request's title (their first line) and intent,
///   and a work item naming the records the run changed.
/// - A work item's reference to a record that leaves the request is
///   dropped, and an item left naming none goes.
/// - Citations explain the records the request holds, each run adding its
///   own.
///
/// A refined request keeps its `authored-at`, title, intent and notes.
/// Reordering records alone is no change.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when the run is refused:
///   - an empty source list, with code `change-source-required`;
///   - no target, with code `build-target-required`;
///   - a project checkout with no commit, with code `base-not-sealed`;
///   - the repository's head holding commits the result branch lacks, with
///     code `checkout-ahead`, or neither holding the other, with code
///     `checkout-diverged`;
///   - a result branch Git made at a new target's first commit, its
///     repository's initial branch spelled `emery/<target>`;
///   - code with no `spec/`, with code `target-unmanaged`;
///   - a missing document, with code `spec-incomplete`;
///   - an invalid document, record or link, an unknown field among them,
///     with code `spec-malformed`;
///   - unexpected entries under `spec/`, with code `spec-ambiguous`;
///   - the request to refine fails its [check](Request::check), or changes
///     another target;
///   - an original the request holds differs from the current record of its
///     ID, or a contract names a requirement the result lacks, each named,
///     with code `proposal-unresolved`;
///   - a `retire` matching no standing requirement, decision or contract,
///     with code `retire-unmatched`;
///   - sources tied at the top rank that disagree, a top-ranked
///     definition's covered requirement claim that names no requirement of
///     the result or several, a claim that could revise or withdraw two
///     standing records, a scenario no claim evidences an outcome for, a
///     retirement of a requirement a proposed contract names, or a
///     withdrawal naming a contract beside another record or a decision or
///     contract beside a behaviour it names by no record id, each named,
///     with code `proposal-unresolved`;
///   - a target whose name is not kebab-case;
///   - a malformed or repeated source name, or one named `baseline`;
///   - a workspace path outside the project, or outside the repository a
///     source names;
///   - a repository source with inline text in place of a path;
///   - two digests on one adapter, or two adapters naming one guest — two
///     versions of one package;
///   - an adapter that is not a source adapter ([`Axis::Source`](crate::Axis));
///   - a release the store lacks whose namespace the deployment routes
///     nowhere, a pre-compiled artifact, or an adapter that resolves to other
///     bytes than its digest pin, with code `refused`;
///   - an incompatible adapter, with code `unsupported-version`;
///   - a source that refuses its input;
///   - a new target whose sources contribute no requirement claim;
///   - a synthesis answer that cannot be accepted;
///   - the run leaves the request no record to change, or no work item.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code
///   `revision-not-found` when a repository, or the revision a source reads
///   it at, does not exist, or when the repository no longer holds the
///   refined request's `authored-at` commit, or the current commit does not
///   descend from it.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when evidence has
///   [`Evidence::findings`](emery_adapter::source::Evidence::findings), or
///   serialisation or version control fails. A new target's first commit that
///   Git refuses, that holds nothing, or that would hold anything but the
///   three documents is one, naming the repository and each path before any
///   adapter loads.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when an adapter, its
///   acquisition, the model, or a repository's remote fails upstream.
///
/// A loader's or a source's error keeps its own class and code.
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
            applied(request, &git)?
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
        proposed: after,
        mut citations,
    } = draft(&before, bootstrap, &extracts).await?;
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
// withdrawn in place, then each addition. Each original must stand in `git`
// byte for byte; one that does not is stale, and so is a contract naming a
// requirement the result lacks. Either refuses the run, each named.
fn applied(request: &Request, git: &Specification) -> Result<Specification, Error> {
    let mut stale = Vec::new();
    let applied = Specification {
        requirements: overlay(
            &git.requirements,
            &request.base.requirements,
            &request.proposed.requirements,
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
