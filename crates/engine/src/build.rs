//! Builds a change at the proposal a reviewer approved through a target adapter, commits it as a private candidate, and verifies a clean copy of that commit.
//!
//! [`build`] reads what is current for the target and the change named,
//! resolves the change against it into a complete proposal, and holds that
//! proposal to the one approved. It derives the assignment from the two and
//! puts it to the adapter twice: a build, then a verification that may not
//! change what it judges. Between the two, the engine writes the proposed
//! specification beside what the build left and commits both as the
//! candidate, without moving a target branch. The verification runs in a
//! clean working copy of that commit, and the engine derives the verdict
//! from its check results. A verdict that does not pass is repaired once: a
//! second build in a fresh tree at the base, holding what the first wrote
//! and handed its failures, then a second candidate and verification. A
//! passing candidate becomes the result only while the result branch stands
//! where it did, and the change is then completed. A change the result
//! branch already holds a proven delivery of is completed, or reported,
//! without building again.

mod delivery;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Context as _;
use emery_adapter::target::{
    self as target_adapter, Assignment, Check, Failure, Outcome, Provenance, Report, Status, Task,
    Verdict,
};
use emery_adapter::{BadPath, SPECIFICATION, beneath};
use omnia_sdk::vcs::{Change, ChangeKind};
use omnia_sdk::{Error, mounts, server_error};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use self::delivery::Receipt;
pub(crate) use self::delivery::delivered;
use crate::adapter::{self, AdapterRef, Loaded};
use crate::blueprint::{Blueprint, Documents, Summary};
use crate::change::{
    Access, Delivery, Entry, Id, Named, OVERWRITTEN, Resolved, State, StoreRef, UNCERTAIN,
    identify, still_open,
};
use crate::current::Current;
use crate::files::{self, Blob, EntryKind};
use crate::vcs::{BuildRepo, WorkingCopy};
use crate::{RETRIES, is_retryable, secrets, vcs};

/// Builds change [`BuildInput::change`] at the proposal a reviewer approved, commits it as a private candidate, and verifies a clean copy of that commit.
///
/// What is current for the target is the tip of its result branch
/// `emery/<target>` where the branch exists, else the commit the repository
/// stands at. The change is read whole from [`BuildInput::store`] and
/// resolved against that commit as [`review`](crate::show::review) does.
/// The resolved proposal's ID must be [`BuildInput::proposal`], the ID its
/// review showed: it binds the target, the base commit and the three
/// documents, so an edit to the change, a moved base or a changed contract
/// each need a fresh review. Regrouping the change's work items alone does
/// not. Each check is made before any adapter loads or any tree is claimed.
///
/// The assignment is the change list between the specification that commit
/// holds and the proposed one, the proposed specification whole beside it as
/// reference. Its `keep` records are those the build keeps standing:
///
/// - on any build, every requirement the change list leaves untouched;
/// - on a target's first build, where the result branch does not exist yet
///   over an existing specification, every decision and contract the change
///   list leaves untouched too;
/// - on a build whose change adds, changes, or retires a definition
///   contract, every decision the change list leaves untouched. A recorded
///   example is no definition.
///
/// The verification judges each kept requirement, and each kept decision
/// where the change edits a definition. A kept contract, and a kept
/// decision otherwise, needs no check of its own.
///
/// The build runs in a tree claimed for this run alone beneath
/// [`WORKTREES`](vcs::WORKTREES), so no other run's tree is ever removed: a
/// working copy cut at that commit. A new target's is cut at the first
/// commit [`run`](crate::change::run) gave its repository, and the
/// adapter first initialises it: a repository the engine keeps, with no
/// result branch, whose base specification holds no record.
/// Each task is lent its tree, writable, to that adapter alone and for that
/// call alone: a build or a verification under the name `workspace`, an
/// init under `init`. The adapter reaches the rest of the project read-only.
/// After each task the tree must still stand on the commit it was cut at.
/// What the build changed may not touch `spec/` or carry a credential. The
/// engine then writes the proposed specification under `spec/`, holds it to
/// the secret gate, and commits everything pending as the candidate, a commit
/// whose parent is the base and which no branch names. Its message is the
/// delivery's receipt: trailers naming the proposal (`Emery-Proposal`), the
/// store (`Emery-Store`), the change (`Emery-Change`) and the digest of the
/// change's version built (`Emery-Request`). Only a candidate on the result
/// branch is evidence that it was delivered.
///
/// A retry finds that receipt before anything else is held to the change,
/// and before any adapter loads or any tree is claimed. A commit is a
/// delivery of the change only when it is reachable from the result branch,
/// its trailers name the store and the change, and the proposal ID
/// recomputed from its first parent and its `spec/` is the one it names. A
/// completed change's recorded commit is held to the same proof. Where one
/// is proven:
///
/// - an open change whose current version that commit built, named by its
///   proposal, is completed and nothing else, at the version the run read;
/// - a completed change, named by its proposal, is reported as it stands;
/// - each answers [`Publication::AlreadyPublished`], whatever the branch
///   holds since.
///
/// Each verification attempt runs in a fresh working copy of the candidate.
/// The three documents must match the approved proposal before the copy is lent.
/// A verification that changes a tracked file's contents or replaces it with
/// a link is refused; a new file it writes is its checks' own output, and an
/// ignored file is no part of what a commit carries. The verdict passes
/// only when [`Verdict::unmet`](emery_adapter::target::Verdict::unmet)
/// answers nothing: every check passed, bar an unsupported check of a
/// contract its consumers' checks prove, no replay is a model's reading,
/// and every record the assignment
/// needs judged has a check, naming the contract it must honour where it
/// must honour one.
///
/// A verdict that does not pass is repaired once. The failed candidate's
/// copy goes, and a second build runs in a fresh tree at the base holding
/// every path the first build changed, as the candidate carried it, and is
/// handed the verdict's
/// [`failures`](emery_adapter::target::Verdict::failures). What the repair
/// left is held to the same gates and committed as a second candidate, a
/// child of the base, and verified as the first was. A new target is not
/// initialised again. Only a verdict that does not pass is repaired.
///
/// A build or a verification that fails upstream or runs out of the
/// backend's time is put once more within its attempt: a build from the
/// base, a verification from the same candidate. A pass publishes that
/// commit to the result branch only while it stands as it did when the
/// change was resolved. The checkout never moves. The change is then
/// completed with the proposal and commit that delivered it, over the
/// version the run read, so a later edit or abandonment is never
/// overwritten. A post-commit error names the candidate and its repository,
/// and an error in the repair names the candidate it repairs.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::NotFound`]:
///   - when the store holds no change of that number;
///   - with code `revision-not-found`, when the repository the target names
///     does not exist or has no default branch, or no longer holds the
///     commit the change was authored at, or the current commit does not
///     descend from it;
///   - with code `spec-not-generated`, when the target's repository has no
///     commit.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when the run is refused:
///   - when the target's name is not kebab-case;
///   - with code `checkout-ahead` or `checkout-diverged`, when the
///     repository's head holds commits the result branch lacks;
///   - when Git made the result branch at a new target's first commit, its
///     repository's initial branch spelled `emery/<target>`;
///   - with code `target-unmanaged`, `spec-malformed`, and the other
///     refusals of what the target holds that [`run`](crate::change::run)
///     names;
///   - with code `destination-unconfirmed`, when a remote change store's
///     destination is not the one [`StoreRef::confirmation`] names, before
///     the change is read;
///   - when the change store refuses to open for a delivery;
///   - with code `change-closed`, when the change is abandoned, or is
///     completed by a commit the result branch does not hold, that carries
///     no receipt of that delivery, or that does not resolve to the proposal
///     recorded, naming it;
///   - when a commit on the result branch carries the change's receipt but
///     does not resolve to the proposal it names, naming both, so the
///     delivery cannot be established;
///   - when the change is for another target, or fails its
///     [check](crate::change::Request::check);
///   - with code `proposal-unresolved`, when an original the change holds
///     conflicts with what is current, or the result breaks a link;
///   - with code `proposal-stale`, when the resolved proposal's ID is not
///     the one approved, naming both; or when the change's delivery names
///     another proposal than the one approved, its description holding
///     [`DELIVERED_AS`];
///   - when the change no longer changes anything at what is current;
///   - an adapter [`run`](crate::change::run) would refuse: one that
///     is not a target adapter ([`Axis::Target`](crate::Axis)), an
///     incompatible one (code `unsupported-version`), a release the store
///     lacks whose namespace the deployment routes nowhere, a pre-compiled
///     artifact, or one resolving to other bytes than its pin (code
///     `refused`);
///   - with code `repository-required`, when the target names the project
///     checkout as its repository ([`vcs::PROJECT`]) and the project is no
///     repository;
///   - with code `checkout-uncommitted`, when the project checkout holds pending
///     changes outside `.emery/`, listed, or has no commit, since only a
///     repository the engine keeps holds a new target;
///   - with code `spec-rewritten`, when a path the initialisation or the
///     build changed lies under `spec/`, each listed;
///   - with code `secret-detected`, when a document of the proposal carries
///     a credential, before any adapter loads, its description holding
///     [`PROPOSAL_LEAK`]; or when such a path carries one; each listed with
///     what it carries;
///   - with code `verify-failed`, when the copy lacks the exact proposed specification,
///     the verification changed the tree it judged, naming each path, or the
///     repair's verdict does not pass either, naming each check of it that
///     failed or was skipped and each record no check judged;
///   - the initialisation, when the adapter refuses the tree;
///   - a build or a verification the adapter refuses.
/// - Returns [`omnia_sdk::ErrorKind::Conflict`] with code `change-moved` when
///   the change moved after the run read it, and the change stays as the
///   later write left it. A move found just before publication publishes
///   nothing; one found at completion names the published commit. A change
///   edited after a version of it was delivered is refused so too, naming
///   that commit, when the approval named is that delivery's.
/// - Returns [`omnia_sdk::ErrorKind::Conflict`] with code
///   `change-overwritten` when the store found a write landed over another
///   hand's edit or event, as a store that cannot refuse one does, naming
///   the published commit and whether the change stands completed.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when the adapter answers a task with
///   an outcome of another kind, a task moved the tree's head, a report
///   breaks the report gate, a verdict breaks
///   [`Verdict::findings`](emery_adapter::target::Verdict::findings), no tree
///   can be claimed or lent to the adapter, the candidate commits nothing,
///   or the change store or version control fails; with code
///   `change-uncertain` when the change store cannot show whether the
///   completion landed, naming the published commit.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when the adapter, its acquisition, the
///   model, or the repository's remote fails upstream; a build or a
///   verification is put twice before it does.
pub async fn build(input: BuildInput) -> Result<BuildOutput, Error> {
    // what is current, read before the change so a target no build may
    // change is refused first
    let repo = BuildRepo::settle(&input.name, input.repository.as_deref())?;
    let current = Current::resolve(&repo, &input.name).await?;
    current.modifiable()?;
    if current.blueprint()?.is_none() {
        repo.kept()?;
        return Err(current.not_generated());
    }
    current.unclaimed(&repo).await?;

    // the change, finished where the result branch holds its delivery
    let store =
        Named::open(&input.store, Access::Deliver(input.store.confirmation.clone())).await?;
    let entry = store.read(input.change).await?;
    if let Some(resumed) = delivery::resume(&repo, &current, &store, &entry, &input).await? {
        return Ok(resumed);
    }

    // the change, resolved over what is current and held to its approval
    still_open(&entry, "built")?;
    let resolved = entry.request.over(&repo, &current).await?;
    let summary = approved(&entry, &resolved, &input.proposal)?;
    repo.base(&resolved.base).await?;
    leak_free(&resolved)?;

    let Loaded { id: adapter, .. } =
        adapter::load_target(&input.adapter, input.digest.as_deref()).await?;

    // the assignment: the change list, and the records it leaves untouched
    // that are judged too
    let keep = kept(
        &resolved.proposed,
        &summary,
        current.result.is_none(),
        resolved.changes.edits_contract(),
    );
    let assignment = Assignment {
        proposal: resolved.proposal.clone(),
        base: resolved.base.clone(),
        operations: resolved.changes.operations(),
        keep,
        specification: resolved.proposed.clone().into_specification(),
    };
    tracing::info!(
        change = entry.id,
        proposal = %assignment.proposal,
        adapter = %adapter,
        base = %assignment.base,
        operations = assignment.operations.len(),
        keep = assignment.keep.len(),
        "building"
    );

    // the build, the candidate it leaves, then the verification of a clean
    // copy of that commit, repaired once where its verdict does not pass
    let run = Run {
        adapter: &adapter,
        target: &input.name,
        store: &input.store.name,
        entry: &entry,
        repo: &repo,
        initialise: current.is_new(&repo),
        assignment: &assignment,
        documents: &resolved.documents,
    };
    let passed = run.attempts().await?;
    let (commit, repaired) = (passed.commit, passed.repaired.as_deref());
    let at = repo.path();

    // the change, still the version built, then the verified candidate
    // published
    unmoved(&store, &entry)
        .await
        .map_err(|error| naming(left(&passed.copy, error), &at, Some(commit.as_str()), repaired))?;
    passed
        .copy
        .publish(&current.branch, &commit, current.result.as_deref())
        .await
        .map_err(|error| naming(left(&passed.copy, error), &at, Some(commit.as_str()), repaired))?;

    // the change, completed with what delivered it, then the copy removed
    let delivered = Delivery {
        id: entry.id,
        digest: entry.digest.clone(),
        proposal: assignment.proposal.clone(),
        commit: commit.clone(),
    };
    deliver(&store, &entry, delivered, passed.copy, &current.branch)
        .await
        .map_err(|error| naming(error, &at, Some(commit.as_str()), repaired))?;

    let unproven = unproven(&resolved.proposed, &passed.verdict);
    let report = passed.report;
    let uncovered = report.uncovered(&assignment).into_iter().map(str::to_owned).collect();
    Ok(BuildOutput {
        change: entry.id,
        proposal: assignment.proposal,
        target: input.name,
        repository: at,
        branch: current.branch,
        base: assignment.base,
        result: commit.clone(),
        publication: Publication::Published(Work {
            changes: summary,
            keep: assignment.keep,
            unproven,
            initialised: passed.scaffolded.paths(),
            covered: report.covered,
            uncovered,
            written: passed.written,
            checks: passed.verdict.checks,
        }),
    })
}

/// The words a `proposal-stale` refusal holds when the change was delivered as another proposal.
///
/// [`build`] raises it before any adapter loads, naming the delivered
/// proposal and its commit. Only that proposal ID reports or finishes the
/// delivery, so a caller can key a recovery hint on it.
pub const DELIVERED_AS: &str = "was delivered as proposal";

/// The words a `secret-detected` refusal holds when the proposal's own documents carry the credential.
///
/// [`build`] raises it before any adapter loads. Building again refuses
/// the same documents, so a caller can key a recovery hint that sends the
/// operator back to the sources and the change.
pub const PROPOSAL_LEAK: &str = "as proposed carries a credential";

/// Opens the description of each refusal [`build`] raises after its result branch moved, before the published commit.
///
/// The change may not have been completed. [`COMPLETED`] and
/// [`COMPLETION_UNKNOWN`] say when it was, or when the store cannot show it,
/// so a caller can key a recovery hint on each.
pub const PUBLISHED: &str = "published `";

/// The words a `change-overwritten` refusal after publication holds when the change was completed over another hand's event.
pub const COMPLETED: &str = "and completed change";

/// The words a refusal after publication holds when the store cannot show whether the change was completed.
pub const COMPLETION_UNKNOWN: &str = "was completed is unknown";

/// The change a build delivers, the proposal approved for it, the target it runs through, and the repository it builds in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct BuildInput {
    /// The change's number in the store.
    pub change: Id,
    /// The ID of the proposal a reviewer approved, as `emery show change` showed it.
    pub proposal: String,
    /// The change store the change is read from and completed in.
    pub store: StoreRef,
    /// The kebab-case name the target's repository is kept under.
    ///
    /// The caller's own name for the target, or the adapter's
    /// ([`AdapterRef::name`]) when the caller gives none. The repository a
    /// build clones or creates sits at [`vcs::target_path`] of it.
    pub name: String,
    /// The target adapter the proposal is built through.
    pub adapter: AdapterRef,
    /// The `sha256:` digest the adapter's component must resolve to.
    ///
    /// The run passes it on the load, and the loader holds the resolved
    /// bytes to it, stored or fetched. `None` trusts whatever the load
    /// resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The repository the target lives in.
    ///
    /// A URL names a clone of it, read from its default branch as the
    /// remote holds it. [`vcs::PROJECT`] names the project's own
    /// repository, read from the commit its checkout sits on. `None` names
    /// the repository the engine creates under the name and keeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}

/// What a successful [`build`] delivered, and how.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct BuildOutput {
    /// The change delivered, now completed.
    pub change: Id,
    /// The proposal delivered.
    pub proposal: String,
    /// The target it was built for.
    pub target: String,
    /// The repository the target lives in, as a path beneath the project
    /// root: `.` for the project's own, or [`vcs::target_path`] of the
    /// target's name for the one it names or the engine created.
    pub repository: String,
    /// The target's result branch, `emery/<target>`.
    pub branch: String,
    /// The commit the change was resolved against and the build started from.
    pub base: String,
    /// The candidate commit the verification judged, published on the result
    /// branch: the build's changes and the proposed specification over the
    /// base.
    pub result: String,
    /// Whether this run built and published the result, or found it published.
    ///
    /// It serialises as an `outcome` field beside the others, with the
    /// [`Work`] of a [`Publication::Published`] flattened beside it.
    #[serde(flatten)]
    pub publication: Publication,
}

/// How a [`build`] delivered its [`BuildOutput::result`].
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum Publication {
    /// This run built, verified and published the result, then completed the change.
    Published(Work),
    /// The result branch already held the result, proven from Git, so this run built nothing.
    ///
    /// The branch may have moved past it since. An open change is completed;
    /// a completed one is reported as it stands.
    AlreadyPublished,
}

/// The build and verification a [`Publication::Published`] result came from.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Work {
    /// Every record the proposal adds, changes, or retires.
    pub changes: Summary,
    /// The records the proposal leaves as they were that the build kept
    /// standing: on any build, every requirement; on a target's first build
    /// over an existing specification, every one; and on a build whose change
    /// adds, changes, or retires a definition contract, every decision.
    ///
    /// The verification judged each kept requirement, and each kept decision
    /// where a definition changed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
    /// The requirements the build judged with no passing replay of a
    /// recorded example that the adapter's code decided, in id order.
    ///
    /// Their checks rest on the build's own tests or a model's reading.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unproven: Vec<String>,
    /// The paths a new target's initialisation scaffolded, sorted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub initialised: Vec<String>,
    /// The ids the build reported satisfied. A report is never a verdict.
    pub covered: Vec<String>,
    /// The ids of the assignment the build did not report satisfied.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uncovered: Vec<String>,
    /// The paths the build changed, relative to the tree's root and sorted,
    /// read from the tree rather than the adapter's report: each it wrote or
    /// removed, and none the initialisation scaffolded that the build left
    /// as it was.
    pub written: Vec<String>,
    /// Every check the verification reported: each passed, or is an
    /// unsupported check of a contract its consumers' checks proved.
    pub checks: Vec<Check>,
}

// Refuses to publish once change `entry` moved while it was built: an edit
// or abandonment in that time stops the build before the result branch
// moves.
async fn unmoved(store: &Named, entry: &Entry) -> Result<(), Error> {
    let now = store.read(entry.id).await?;
    if now.version == entry.version {
        return Ok(());
    }
    Err(Error::conflict(
        "change-moved",
        format!(
            "change {} moved while it was built, so its verified candidate was not published; the \
             newer version stands",
            entry.id
        ),
    ))
}

// Completes `entry` with `delivered`, whose commit is published on `branch`,
// then removes `copy`. Each failure says the branch moved, and a cleanup
// that fails beside the completion is named with it.
async fn deliver(
    store: &Named, entry: &Entry, delivered: Delivery, copy: WorkingCopy, branch: &str,
) -> Result<(), Error> {
    let commit = delivered.commit.clone();
    let completed = complete(store, entry, delivered, branch).await;
    let removed = remove_copy(copy).await;
    match (completed, removed) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(cleanup)) => Err(crate::describe(&cleanup, |description| {
            format!("{}, but cleanup failed: {description}", published(&commit, branch))
        })),
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(cleanup)) => Err(crate::describe(&error, |description| {
            format!("{description}\n\ncleanup failed too: {}", cleanup.description())
        })),
    }
}

// Completes `entry`, the version this run read, with `delivered`, whose
// commit is published on `branch`. A failure says the branch moved, and
// what became of the completion: an overwrite may be an earlier write's
// the store settled first, so the change as it now stands decides it.
async fn complete(
    store: &Named, entry: &Entry, delivered: Delivery, branch: &str,
) -> Result<(), Error> {
    let commit = delivered.commit.clone();
    let Err(error) = store.complete(entry, delivered.clone()).await else {
        return Ok(());
    };
    let id = entry.id;
    let outcome = match error.code() {
        OVERWRITTEN => match store.read(id).await.map(|now| now.state) {
            Ok(State::Completed(recorded)) if recorded == delivered => {
                format!(" {COMPLETED} {id}, but")
            }
            Ok(_) => format!(", but change {id} was not completed:"),
            Err(_) => format!(", but whether change {id} {COMPLETION_UNKNOWN}:"),
        },
        UNCERTAIN => format!(", but whether change {id} {COMPLETION_UNKNOWN}:"),
        _ => format!(", but change {id} was not completed:"),
    };
    Err(crate::describe(&error, |description| {
        format!("{}{outcome} {description}", published(&commit, branch))
    }))
}

// Where a refusal after publication opens: `commit`, published to `branch`.
fn published(commit: &str, branch: &str) -> String {
    format!("{PUBLISHED}{commit}` to `{branch}`")
}

// The change list of change `entry` as resolved, when it resolves to the
// `approved` proposal and still changes something there. A refusal names
// the commit the approval was resolved over only where the change's own
// commit and the resolved documents give that ID; nothing else proves it.
fn approved(entry: &Entry, resolved: &Resolved, approved: &str) -> Result<Summary, Error> {
    let id = entry.id;
    if resolved.proposal != approved {
        let mut detail = json!({
            "proposal": approved,
            "resolved": resolved.proposal,
            "base": resolved.base,
        });
        let request = &entry.request;
        if identify(&request.target, &request.authored_at, &resolved.documents) == approved {
            detail["approved-base"] = json!(request.authored_at);
        }
        return Err(Error::bad_request(
            "proposal-stale",
            format!(
                "change {id} resolves to proposal `{}` at `{}`, not the approved proposal \
                 `{approved}`; nothing was built",
                resolved.proposal, resolved.base
            ),
        )
        .with_detail(detail));
    }
    let summary = resolved.changes.summary();
    if summary.is_empty() {
        return Err(omnia_sdk::bad_request!(
            "change {id} changes nothing at `{}`, which holds every edit it makes already; \
             nothing was built",
            resolved.base
        ));
    }
    Ok(summary)
}

// Refuses proposed documents that carry a credential. Source text reaches
// them and no build can change them, so this comes before any adapter loads.
fn leak_free(resolved: &Resolved) -> Result<(), Error> {
    let leaks: Vec<String> = resolved
        .documents
        .named()
        .into_iter()
        .filter_map(|(name, body)| {
            let path = format!("{SPECIFICATION}/{name}");
            secrets::carried_by(&path, body).map(|credential| format!("- {path}: {credential}"))
        })
        .collect();
    if leaks.is_empty() {
        return Ok(());
    }
    Err(Error::bad_request(
        "secret-detected",
        format!(
            "proposal `{}` {PROPOSAL_LEAK}, so nothing was built:\n{}",
            resolved.proposal,
            leaks.join("\n")
        ),
    ))
}

// What one build shares: the adapter, the target the tree is claimed for,
// the store and change version it delivers, the repository, whether the
// adapter initialises the tree first, the assignment, and the proposed
// specification's documents.
struct Run<'a> {
    adapter: &'a str,
    target: &'a str,
    store: &'a str,
    entry: &'a Entry,
    repo: &'a BuildRepo,
    initialise: bool,
    assignment: &'a Assignment,
    documents: &'a Documents<Vec<u8>>,
}

// What the attempt that passed left: its build's report and scaffold, the
// paths it changed, its candidate, the copy that verified it and the
// verdict, and the failed candidate it repaired, if any.
struct Passed {
    report: Report,
    scaffolded: Snapshot,
    written: Vec<String>,
    commit: String,
    copy: WorkingCopy,
    verdict: Verdict,
    repaired: Option<String>,
}

// The one repair a run makes: the failed candidate, what it carried over
// the base, and why its verdict did not pass.
struct Repair {
    candidate: String,
    carried: Carried,
    failures: Vec<Failure>,
}

// What a build left: its tree, a working copy no other run claims, what
// the initialisation scaffolded there, and the adapter's report.
struct Built {
    tree: WorkingCopy,
    scaffolded: Snapshot,
    report: Report,
}

impl Run<'_> {
    // Builds, commits and verifies the proposal, and once more after a
    // verdict that does not pass, starting from what the failed candidate
    // carried. An error after the first candidate names it. An error in the
    // repair also says why the repaired candidate's verdict did not pass,
    // since that candidate's copy is gone.
    async fn attempts(&self) -> Result<Passed, Error> {
        let at = self.repo.path();
        let mut repair: Option<Repair> = None;
        loop {
            let repaired = repair.as_ref().map(|repair| repair.candidate.as_str());
            let named = |error, candidate: Option<&str>| {
                let error = naming(error, &at, candidate, repaired);
                match &repair {
                    Some(repair) => self.unmet_before(&error, repair),
                    None => error,
                }
            };
            let Built {
                tree,
                scaffolded,
                report,
            } = self.build(repair.as_ref()).await.map_err(|error| named(error, None))?;
            let (pending, written, commit) = self
                .commit(&tree, &scaffolded, repair.is_some())
                .await
                .map_err(|error| named(left(&tree, error), None))?;
            let (copy, verdict) = self
                .judge(tree, &commit)
                .await
                .map_err(|error| named(error, Some(commit.as_str())))?;
            let failures = verdict.failures(self.assignment);
            if failures.is_empty() {
                tracing::info!(candidate = %commit, checks = verdict.checks.len(), "verified");
                return Ok(Passed {
                    report,
                    scaffolded,
                    written,
                    commit,
                    copy,
                    verdict,
                    repaired: repaired.map(str::to_owned),
                });
            }
            let unmet: Vec<String> = failures
                .iter()
                .map(|failure| format!("- {}", failure.describe(self.assignment)))
                .collect();
            if repair.is_some() {
                let refusal = self.unverified(
                    format!(
                        "the verification of proposal `{}` did not pass:\n{}",
                        self.assignment.proposal,
                        unmet.join("\n")
                    ),
                    Unmet::verdict(&verdict.checks, &failures),
                );
                return Err(naming(left(&copy, refusal), &at, Some(commit.as_str()), repaired));
            }
            tracing::warn!(
                candidate = %commit,
                unmet = %unmet.join("; "),
                "the verdict did not pass; building once more from the base"
            );

            // what the failed candidate carried, read from its verification
            // copy before the copy goes
            let carried = Carried::take(copy.path(), &pending, scaffolded, &written)
                .map_err(|error| named(left(&copy, error), Some(commit.as_str())))?;
            remove_copy(copy).await.map_err(|error| named(error, Some(commit.as_str())))?;
            repair = Some(Repair {
                candidate: commit,
                carried,
                failures,
            });
        }
    }

    // A `verify-failed` refusal of the assignment's proposal, its detail
    // naming the proposal, the base and why; `naming` and `left_if_present`
    // add the candidate, its repository and the tree left.
    fn unverified(&self, description: String, unmet: Unmet<'_>) -> Error {
        let detail = Unverified {
            proposal: &self.assignment.proposal,
            base: &self.assignment.base,
            unmet,
        };
        match serde_json::to_value(detail).context("a `verify-failed` detail does not serialise") {
            Ok(detail) => Error::bad_request("verify-failed", description).with_detail(detail),
            Err(error) => error.into(),
        }
    }

    // `error`, from the repair of `repair`'s candidate, ending with why that
    // candidate's verdict did not pass.
    fn unmet_before(&self, error: &Error, repair: &Repair) -> Error {
        let unmet: Vec<String> = repair
            .failures
            .iter()
            .map(|failure| format!("- {}", failure.describe(self.assignment)))
            .collect();
        crate::describe(error, |description| {
            format!(
                "{description}\n\nthe verification of candidate `{}` did not pass:\n{}",
                repair.candidate,
                unmet.join("\n")
            )
        })
    }

    // A build that fails upstream or runs out of time is put again in a
    // fresh tree, since the first may have written part of it; the first is
    // removed, and a repair's fresh tree is given what it carries again. Any
    // other failure leaves the tree, named.
    async fn build(&self, repair: Option<&Repair>) -> Result<Built, Error> {
        let task = Task::Build {
            assignment: self.assignment.clone(),
            failures: repair.map_or_default(|repair| repair.failures.clone()),
        };
        let mut attempt = 0;
        loop {
            attempt += 1;
            let (tree, scaffolded) = self.cut(repair.map(|repair| &repair.carried)).await?;
            match self.dispatch(tree.path(), &task).await {
                Ok(outcome) => {
                    return match self.built(&tree, &task, outcome).await {
                        Ok(report) => Ok(Built {
                            tree,
                            scaffolded,
                            report,
                        }),
                        Err(error) => Err(left(&tree, error)),
                    };
                }
                Err(error) if attempt < RETRIES && is_retryable(&error) => {
                    tracing::warn!(
                        attempt,
                        description = %error.description(),
                        "the build failed upstream or timed out; building again"
                    );
                    tree.remove().await?;
                }
                Err(error) => return Err(left(&tree, error)),
            }
        }
    }

    // The report the build answered, from a tree still on the commit it was
    // cut at.
    async fn built(
        &self, tree: &WorkingCopy, task: &Task, outcome: Outcome,
    ) -> Result<Report, Error> {
        self.unmoved(tree.path(), &self.assignment.base, "the build").await?;
        let Outcome::Built(report) = outcome else {
            return Err(server_error!("`{}` answered {outcome} to {task}", self.adapter));
        };
        let findings = report.findings(self.assignment);
        if !findings.is_empty() {
            return Err(server_error!(
                "`{}` returned an invalid report:\n{}",
                self.adapter,
                findings.join("\n")
            ));
        }
        tracing::info!(covered = report.covered.len(), reported = report.written.len(), "built");
        Ok(report)
    }

    // The candidate stands in the target's repository, so the build's tree
    // goes before a clean copy of the commit is cut for the verification:
    // the copy, and its verdict, passing or not.
    async fn judge(
        &self, tree: WorkingCopy, commit: &str,
    ) -> Result<(WorkingCopy, Verdict), Error> {
        tracing::info!(candidate = %commit, "committed");
        remove_copy(tree).await?;
        self.verify(&self.repo.path(), commit).await
    }

    // What the build left, held to the `spec/` and secret gates, then
    // committed beside the proposed specification, which the secret gate
    // holds too since source text reaches it: what the build left pending,
    // the paths it changed, and the commit. A repair's commit says it is the
    // second attempt, so it never shares an id with the candidate it
    // repairs.
    async fn commit(
        &self, tree: &WorkingCopy, scaffolded: &Snapshot, repairing: bool,
    ) -> Result<(Vec<Change>, Vec<String>, String), Error> {
        let at = tree.path();
        let pending = tree.pending().await?;
        gated(at, "the build", &pending)?;
        let left = Snapshot::take(at, &pending)?;
        let written = scaffolded.differing(&left).map(str::to_owned).collect();

        // the proposed specification, then the candidate
        let mut documents = Vec::new();
        for (name, body) in self.documents.named() {
            let path = format!("{SPECIFICATION}/{name}");
            files::write(at, &path, body)?;
            // the secret gate reads every change but a deletion alike
            documents.push(Change {
                path,
                kind: ChangeKind::Modified,
            });
        }
        let leaks = secrets::findings(at, &documents)?;
        if !leaks.is_empty() {
            return Err(secrets::refusal("the proposal", &leaks));
        }
        let proposal = &self.assignment.proposal;
        let receipt = Receipt {
            proposal: proposal.clone(),
            store: self.store.to_owned(),
            change: self.entry.id,
            request: self.entry.digest.clone(),
        };
        let commit = vcs::commit(at, &receipt.message(repairing)).await?.ok_or_else(|| {
            server_error!("the candidate of proposal `{proposal}` committed nothing")
        })?;
        Ok((pending, written, commit))
    }

    async fn verified(&self, at: &str, task: &Task, outcome: Outcome) -> Result<Verdict, Error> {
        let Outcome::Verified(verdict) = outcome else {
            return Err(server_error!("`{}` answered {outcome} to {task}", self.adapter));
        };
        let findings = verdict.findings(self.assignment);
        if !findings.is_empty() {
            return Err(server_error!(
                "`{}` returned an invalid verdict:\n{}",
                self.adapter,
                findings.join("\n")
            ));
        }
        let proposal = &self.assignment.proposal;

        // the tree as the verification left it, then the verdict
        let rewritten: Vec<String> = vcs::pending(at)
            .await?
            .into_iter()
            .filter(|change| change.kind != ChangeKind::Added)
            .map(|change| change.path)
            .collect();
        if !rewritten.is_empty() {
            return Err(self.unverified(
                format!(
                    "the verification of proposal `{proposal}` changed the tree it judged, so its \
                     verdict is refused:\n- {}",
                    rewritten.join("\n- ")
                ),
                Unmet::Rewritten {
                    rewritten: &rewritten,
                },
            ));
        }
        Ok(verdict)
    }

    // Ignored and untracked output can survive an upstream failure. Each
    // attempt gets its own checkout, not just the same HEAD.
    async fn verify(&self, repo: &str, commit: &str) -> Result<(WorkingCopy, Verdict), Error> {
        let task = Task::Verify(self.assignment.clone());
        let mut attempt = 0;
        loop {
            attempt += 1;
            let copy = WorkingCopy::claim(repo, self.target, commit).await?;
            let at = copy.path();
            let left = |error| left_if_present(error, at);
            self.check_documents(at).map_err(left)?;
            match self.dispatch(at, &task).await {
                Ok(outcome) => {
                    self.unmoved(at, commit, "the verification").await.map_err(left)?;
                    let verdict = self.verified(at, &task, outcome).await.map_err(left)?;
                    return Ok((copy, verdict));
                }
                Err(error) if attempt < RETRIES && is_retryable(&error) => {
                    self.unmoved(at, commit, "the verification").await.map_err(left)?;
                    tracing::warn!(
                        attempt,
                        description = %error.description(),
                        "the verification failed upstream or timed out; verifying again"
                    );
                    remove_copy(copy).await?;
                }
                Err(error) => return Err(left(error)),
            }
        }
    }

    // Writing a document before commit doesn't mean a checkout returns its
    // bytes: the repository's attributes can convert them. Check what the
    // verifier will read.
    fn check_documents(&self, at: &str) -> Result<(), Error> {
        for (name, body) in self.documents.named() {
            let path = format!("{SPECIFICATION}/{name}");
            if kind_at(at, &path)? != Some(EntryKind::File) || files::read(at, &path)? != *body {
                return Err(self.unverified(
                    format!(
                        "the candidate copy does not hold `{path}` byte for byte as approved; check \
                         the repository's ignore and checkout rules. Verification was not run"
                    ),
                    Unmet::Document { document: &path },
                ));
            }
        }
        Ok(())
    }

    // A tree claimed for the build: a working copy at the base, which the
    // adapter initialises first for a new target. A repair's tree is given
    // what the failed candidate carried instead, its scaffold among it.
    async fn cut(&self, carried: Option<&Carried>) -> Result<(WorkingCopy, Snapshot), Error> {
        let base = &self.assignment.base;
        let tree = WorkingCopy::claim(&self.repo.path(), self.target, base).await?;
        let scaffolded = match carried {
            Some(carried) => carried.replay(tree.path()).map(|()| carried.scaffolded.clone()),
            None if self.initialise => self.initialised(&tree).await,
            None => return Ok((tree, Snapshot::default())),
        };
        match scaffolded {
            Ok(scaffolded) => Ok((tree, scaffolded)),
            Err(error) => Err(left(&tree, error)),
        }
    }

    // Has the adapter scaffold its layout into a new target's tree and
    // answers what the tree then holds, held to the `spec/` and secret
    // gates. A new target is always a repository the engine keeps, so it is
    // given a `.gitignore` of the engine's own directory where the layout
    // holds none, and its first result ignores it too. Not put again on a
    // failure upstream: an init puts no turn, so a failure is the adapter's.
    async fn initialised(&self, tree: &WorkingCopy) -> Result<Snapshot, Error> {
        let at = tree.path();
        tracing::info!(tree = at, "initialising");
        let outcome = self.dispatch(at, &Task::Init).await?;
        if outcome != Outcome::Initialised {
            return Err(server_error!("`{}` answered {outcome} to {}", self.adapter, Task::Init));
        }
        self.unmoved(at, &self.assignment.base, "the initialisation").await?;
        let mut pending = tree.pending().await?;
        gated(at, "the initialisation", &pending)?;
        let (path, content) = IGNORE;
        if !pending.iter().any(|change| change.path == path) && kind_at(at, path)?.is_none() {
            files::write(at, path, content)?;
            pending.push(Change {
                path: path.to_owned(),
                kind: ChangeKind::Added,
            });
        }
        tracing::info!(scaffolded = pending.len(), "initialised");
        Snapshot::take(at, &pending)
    }

    // Puts `task` to the adapter in the tree at `at`, lent writable to that
    // adapter alone for this one call: an init under `INIT_LEND`, a build or
    // a verification under `LEND`. The adapter reaches no other tree it may
    // write, and the lend ends before the call returns, so a lend left live
    // makes the next one refused.
    async fn dispatch(&self, at: &str, task: &Task) -> Result<Outcome, Error> {
        let name = if matches!(task, Task::Init) { INIT_LEND } else { LEND };
        let _lend =
            mounts::lend_directory(at, self.adapter, name, true).await.map_err(|error| {
                crate::describe(&error, |description| {
                    format!("lending the tree at `{at}` to `{}`: {description}", self.adapter)
                })
            })?;
        target_adapter::run(self.adapter, name, task).await
    }

    // Refuses the tree at `at` when its head is no longer `cut`, the commit
    // it was cut at: what `task` changed would read as pending against
    // another commit than the one it was given.
    async fn unmoved(&self, at: &str, cut: &str, task: &str) -> Result<(), Error> {
        let head = vcs::head(at).await?;
        if head.as_deref() == Some(cut) {
            return Ok(());
        }
        let head = head.map_or_else(|| "no commit".to_owned(), |commit| format!("`{commit}`"));
        Err(server_error!(
            "after {task}, the tree's head is {head}, where it was cut at `{cut}`: `{}` made or \
             moved commits of its own",
            self.adapter
        ))
    }
}

// The detail of a `verify-failed` refusal before the candidate is named.
#[derive(Serialize)]
struct Unverified<'a> {
    proposal: &'a str,
    base: &'a str,
    #[serde(flatten)]
    unmet: Unmet<'a>,
}

// Why a verification did not pass, as fields beside the proposal.
#[derive(Serialize)]
#[serde(untagged)]
enum Unmet<'a> {
    Verdict { checks: &'a [Check], failed: Vec<usize>, unjudged: Vec<Unjudged<'a>> },
    // each tracked path the verification changed
    Rewritten { rewritten: &'a [String] },
    // the document the candidate copy does not hold as approved
    Document { document: &'a str },
}

impl<'a> Unmet<'a> {
    // `Verdict::failures` returns checks in verdict order. Match each once:
    // status alone cannot say whether an unsupported contract check failed.
    fn verdict(checks: &'a [Check], failures: &'a [Failure]) -> Self {
        let mut remaining = checks.iter().enumerate();
        let mut failed = Vec::new();
        let mut unjudged = Vec::new();
        for failure in failures {
            match failure {
                Failure::Check(check) => {
                    if let Some((index, _)) = remaining.find(|(_, item)| *item == check) {
                        failed.push(index);
                    }
                }
                Failure::Unjudged {
                    obligation,
                    scenario,
                    contract,
                    example,
                } => unjudged.push(Unjudged {
                    obligation,
                    scenario: scenario.as_deref(),
                    contract: contract.as_deref(),
                    example: example.as_deref(),
                }),
            }
        }
        Self::Verdict {
            checks,
            failed,
            unjudged,
        }
    }
}

// A record, or one scenario of it, that no check judged, with the contract
// the check had to name or the recorded example it had to replay.
#[derive(Serialize)]
struct Unjudged<'a> {
    obligation: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scenario: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    contract: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    example: Option<&'a str>,
}

// What a failed candidate carried over its base, which its repair starts
// from: what the initialisation scaffolded, as the candidate carries it, and
// each path the build left pending with what the candidate carries there,
// `None` for a deletion.
struct Carried {
    scaffolded: Snapshot,
    paths: Vec<(String, Option<Blob>)>,
}

impl Carried {
    // Read from the failed candidate's verification copy, the paths its build
    // left `pending`. The build's own tree is no source: the repository's
    // attributes can make a checkout differ from what the build wrote. The
    // copy holds a checkout of the candidate at every such path, since a
    // verification that changed one had its verdict refused. A scaffolded
    // path the build left as it was, outside `written`, is read from the copy
    // too, so the repair's `written` compares checkout with checkout.
    fn take(
        at: &str, pending: &[Change], scaffolded: Snapshot, written: &[String],
    ) -> Result<Self, Error> {
        let mut baseline = BTreeMap::new();
        for (path, held) in scaffolded.0 {
            let held = if written.contains(&path) {
                held
            } else {
                let change = Change {
                    path: path.clone(),
                    kind: held.kind,
                };
                Held::read(at, &change)?
            };
            baseline.insert(path, held);
        }
        let scaffolded = Snapshot(baseline);

        let mut paths = Vec::with_capacity(pending.len());
        for change in pending {
            let blob = if change.kind == ChangeKind::Deleted {
                None
            } else {
                let blob = files::blob(at, &change.path)?;
                Some(blob.ok_or_else(|| {
                    server_error!("the candidate copy at `{at}` holds nothing at `{}`", change.path)
                })?)
            };
            paths.push((change.path.clone(), blob));
        }
        Ok(Self { scaffolded, paths })
    }

    // Deletions go first, so a file can take a path a directory held.
    fn replay(&self, at: &str) -> Result<(), Error> {
        for (path, _) in self.paths.iter().filter(|(_, blob)| blob.is_none()) {
            files::replace(at, path, None)?;
        }
        for (path, blob) in &self.paths {
            if blob.is_some() {
                files::replace(at, path, blob.as_ref())?;
            }
        }
        tracing::info!(
            tree = at,
            replayed = self.paths.len(),
            "replayed what the failed build left"
        );
        Ok(())
    }
}

// What a tree held at each path pending at one moment, by path.
#[derive(Clone, Default)]
struct Snapshot(BTreeMap<String, Held>);

// How one pending path stood: how it differs from the head, and what stood
// there.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Held {
    kind: ChangeKind,
    content: Content,
}

// What stood at a path as a commit would carry it: nothing, or a file's or a
// link's bytes by digest, a link's being the target it names, so a file
// swapped for a link spelling its bytes differs. A file's mode is not read:
// the guest's filesystem shows none, and a mode change reaches the snapshot
// only as the `Modified` git reports for a file the head tracks.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Content {
    Absent,
    File([u8; 32]),
    Link([u8; 32]),
}

impl Held {
    fn read(at: &str, change: &Change) -> Result<Self, Error> {
        let content = if change.kind == ChangeKind::Deleted {
            Content::Absent
        } else {
            match files::read_entry(at, &change.path)? {
                None => Content::Absent,
                Some((EntryKind::Link, bytes)) => Content::Link(Sha256::digest(&bytes).into()),
                Some((_, bytes)) => Content::File(Sha256::digest(&bytes).into()),
            }
        };
        Ok(Self {
            kind: change.kind,
            content,
        })
    }
}

impl Snapshot {
    fn take(at: &str, pending: &[Change]) -> Result<Self, Error> {
        let mut held = BTreeMap::new();
        for change in pending {
            held.insert(change.path.clone(), Held::read(at, change)?);
        }
        Ok(Self(held))
    }

    // The paths the snapshot holds, sorted.
    fn paths(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }

    // Each path either snapshot holds that `later` does not hold alike,
    // sorted: one changed, one only the earlier holds, and one only `later`
    // does.
    fn differing<'a>(&'a self, later: &'a Self) -> impl Iterator<Item = &'a str> {
        let paths: BTreeSet<&str> =
            self.0.keys().chain(later.0.keys()).map(String::as_str).collect();
        paths.into_iter().filter(|path| self.0.get(*path) != later.0.get(*path))
    }
}

// The requirements of `proposed` no passing replay the adapter's code decided
// proves. A build judges each requirement the proposal holds: added, changed
// or kept.
fn unproven(proposed: &Blueprint, verdict: &Verdict) -> Vec<String> {
    let replayed = verdict.checks.iter().filter(|check| {
        check.example.is_some()
            && check.status == Status::Passed
            && check.provenance == Provenance::Code
    });
    proposed.unproven(replayed.map(|check| check.obligation.as_str()))
}

// The records of `proposed` no operation names that a build keeps, in record
// order: every requirement; every decision on a target's first build or where
// the change edits a definition; every contract on a target's first build.
fn kept(proposed: &Blueprint, summary: &Summary, first: bool, definitions: bool) -> Vec<String> {
    let requirements = proposed.requirements().iter().map(|requirement| &requirement.id);
    let decisions = proposed.decisions().iter().map(|decision| &decision.id);
    let decisions = decisions.filter(|_| first || definitions);
    let contracts = proposed.contracts().iter().map(|contract| &contract.id).filter(|_| first);
    requirements
        .chain(decisions)
        .chain(contracts)
        .filter(|id| !summary.names(id))
        .cloned()
        .collect()
}

// What stands at `path` beneath the working copy at `at`, walked a directory
// at a time so no link on the way is followed; `None` when nothing does, or
// something on the way is no directory.
fn kind_at(at: &str, path: &str) -> Result<Option<EntryKind>, Error> {
    let segments: Vec<&str> = path.split('/').filter(|segment| !segment.is_empty()).collect();
    let Some((file, directories)) = segments.split_last() else {
        return Ok(None);
    };
    let mut directory = String::from(".");
    for segment in directories {
        let entries = files::list(at, &directory)?;
        match entries.iter().find(|entry| entry.name == *segment) {
            Some(entry) if entry.kind == EntryKind::Directory => {}
            _ => return Ok(None),
        }
        directory =
            if directory == "." { (*segment).to_owned() } else { format!("{directory}/{segment}") };
    }
    let entries = files::list(at, &directory)?;
    Ok(entries.into_iter().find(|entry| entry.name == *file).map(|entry| entry.kind))
}

// Holds what `wrote` left pending at `at` to the two gates every change a
// build keeps passes: no path under `spec/`, which only the engine writes,
// then the secret gate. The specification guard reads nothing, so it runs
// first and a refusal reads no file.
fn gated(at: &str, wrote: &str, pending: &[Change]) -> Result<(), Error> {
    let rewritten: Vec<String> = pending
        .iter()
        .filter(|change| matches!(beneath(&change.path), Err(BadPath::Specification)))
        .map(|change| format!("- {}", change.path))
        .collect();
    if !rewritten.is_empty() {
        return Err(Error::bad_request(
            "spec-rewritten",
            format!(
                "what {wrote} wrote touches `{SPECIFICATION}/`, which only the engine writes, so \
                 none of it is kept:\n{}",
                rewritten.join("\n")
            ),
        ));
    }
    let leaks = secrets::findings(at, pending)?;
    if !leaks.is_empty() {
        return Err(secrets::refusal(wrote, &leaks));
    }
    Ok(())
}

// `error`, naming the candidate it came after in repository `repo`, and the
// failed candidate the run was repairing; as it was where it names neither.
fn naming(error: Error, repo: &str, candidate: Option<&str>, repaired: Option<&str>) -> Error {
    let named = match (candidate, repaired) {
        (Some(candidate), None) => format!("candidate `{candidate}` in repository `{repo}`"),
        (Some(candidate), Some(repaired)) => format!(
            "candidate `{candidate}` in repository `{repo}`, which repaired candidate `{repaired}`"
        ),
        (None, Some(repaired)) => {
            format!("the repair of candidate `{repaired}` in repository `{repo}`")
        }
        (None, None) => return error,
    };
    crate::describe_with_fields(
        &error,
        |description| format!("{description}\n\n{named}"),
        &[("candidate", candidate), ("repaired", repaired), ("repository", Some(repo))],
    )
}

// `error`, naming the tree it leaves for inspection.
fn left(tree: &WorkingCopy, error: Error) -> Error {
    left_if_present(error, tree.path())
}

async fn remove_copy(copy: WorkingCopy) -> Result<(), Error> {
    let at = copy.path().to_owned();
    copy.remove().await.map_err(|error| left_if_present(error, &at))
}

fn left_if_present(error: Error, at: &str) -> Error {
    if !matches!(kind_at(".", at.trim_start_matches("./")), Ok(Some(EntryKind::Directory))) {
        return error;
    }
    crate::describe_with_fields(
        &error,
        |description| format!("{description}\n\nthe tree is left for inspection at `{at}`"),
        &[("tree", Some(at))],
    )
}

// The file a new target's tree holds beside what the adapter's init
// scaffolded, in a repository the engine keeps whose layout holds no ignore
// file of its own.
const IGNORE: (&str, &[u8]) = (".gitignore", b".emery/\n");

// The preopen name a build or a verification reaches the tree of its call
// by: its `workspace`. Every such lend shares it, so one never released is
// refused by the next rather than passing beside it. The host runs a target
// adapter's toolchain only under this name.
const LEND: &str = "workspace";

// The preopen name an init reaches its tree by, so the host runs no
// toolchain for it. An init and the first build share one tree, so an init
// lend never released is refused by that build's lend of the same directory.
const INIT_LEND: &str = "init";
