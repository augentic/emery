//! Builds the proposal staged for a target through a target adapter, commits it as a private candidate, and verifies a clean copy of that commit.
//!
//! [`build`] reads what is current for the target and the proposal staged
//! for it, derives the assignment from the two, and puts it to the adapter
//! twice: a build, then a verification that may not change what it judges.
//! Between the two, the engine writes the proposed pair beside what the
//! build left and commits both as the candidate, without moving a target branch.
//! The verification runs in a clean working copy of that commit, and the
//! engine derives the verdict from its check results. A verdict that does
//! not pass is repaired once: a second build in a fresh tree at the base,
//! holding what the first wrote and handed its failures, then a second
//! candidate and verification. A passing candidate becomes the result only
//! while the proposal's branch precondition holds.

use std::collections::{BTreeMap, BTreeSet};

use emery_adapter::target::{
    self as target_adapter, Assignment, Check, Failure, Outcome, Report, Task, Verdict,
};
use emery_adapter::{BadPath, SPECIFICATION, beneath};
use omnia_sdk::vcs::{Change, ChangeKind};
use omnia_sdk::{Error, server_error};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::adapter::{self, AdapterRef, Loaded};
use crate::files::{self, Blob, EntryKind};
use crate::pair::{Changes, Companion, Pair, Summary, bound};
use crate::store::{Eligible, Standing};
use crate::vcs::{BuildRepo, WorkingCopy};
use crate::{RETRIES, is_retryable, secrets, vcs};

/// Builds the proposal staged for the target `input` names, commits it as a private candidate, and verifies a clean copy of that commit.
///
/// What is current for the target is the tip of its result branch
/// `emery/<target>` where the branch exists, else the commit the repository
/// stands at. The proposal must have been drafted over that commit. Its
/// assignment is the change list between the pair that commit holds and
/// the proposed pair, the proposed pair whole beside it as reference. On a
/// target's first build, where the result branch does not exist yet over an
/// existing pair, every record the change list leaves untouched is kept, and
/// the verification judges each kept requirement.
///
/// The build runs in a tree claimed for this run alone beneath
/// [`WORKTREES`](vcs::WORKTREES), so no other run's tree is ever removed: a
/// working copy cut at that commit. A new target's is cut at the first
/// commit [`specify`](crate::specify::specify) gave its repository, and the
/// adapter first initialises it: a repository the engine keeps, with no
/// result branch, whose base pair holds no requirement and no decision.
/// After each task the tree must still stand on the commit it was cut at.
/// What the build changed is held to the seal gates. The engine then writes
/// the proposed pair under `spec/`, holds it to the secret gate, and
/// commits everything pending as the candidate, a commit whose parent is
/// the base and which no branch names.
///
/// Each verification attempt runs in a fresh working copy of the candidate.
/// Both documents must match the staged pair before the copy is lent.
/// A verification that changes a tracked file's contents or replaces it with
/// a link is refused; a new file it writes is its checks' own output, and an
/// ignored file is no part of what a commit carries. The verdict passes
/// only when no check failed or was skipped and every record the assignment
/// needs judged has a check
/// ([`Verdict::unmet`](emery_adapter::target::Verdict::unmet)).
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
/// commit to the result branch only while it stands as it did when drafted.
/// The checkout never moves. Building a proposal already published reports
/// its result without loading an adapter. A post-commit error names the
/// candidate and its repository, and an error in the repair names the
/// candidate it repairs.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::NotFound`]:
///   - with code `nothing-staged`, when no proposal is staged for the target;
///   - with code `revision-not-found`, when the repository the target names
///     does not exist or has no default branch.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when the run is refused:
///   - when the target's name is not kebab-case;
///   - with code `checkout-ahead` or `checkout-diverged`, when the
///     repository's head holds commits the result branch lacks;
///   - when Git made the result branch at a new target's first commit, its
///     repository's initial branch spelled `emery/<target>`;
///   - with code `target-unmanaged`, `spec-legacy`, and the other refusals
///     of what the target holds that [`specify`](crate::specify::specify)
///     names;
///   - with code `proposal-stale`, when the proposal was drafted over
///     another commit, or another standing of the result branch, than what
///     is current, a repository that no longer holds a commit among them;
///   - an adapter [`specify`](crate::specify::specify) would refuse: one that
///     is not a target adapter ([`Axis::Target`](crate::Axis)), an
///     incompatible one (code `unsupported-version`), a release the store
///     lacks whose namespace the deployment routes nowhere, a pre-compiled
///     artifact, or one resolving to other bytes than its pin (code
///     `refused`);
///   - with code `repository-required`, when the target names the project
///     checkout as its repository ([`vcs::PROJECT`]) and the project is no
///     repository;
///   - with code `base-not-sealed`, when the project checkout holds pending
///     changes outside `.emery/`, listed, or has no commit, since only a
///     repository the engine keeps holds a new target;
///   - with code `spec-rewritten`, when a path the initialisation or the
///     build changed lies under `spec/`, each listed;
///   - with code `secret-detected`, when a document of the staged proposal
///     carries a credential, before any adapter loads, its description
///     holding [`STAGED_LEAK`]; or when such a path carries one; each
///     listed with what it carries;
///   - with code `verify-failed`, when the copy lacks the exact proposed pair,
///     the verification changed the tree it judged, naming each path, or the
///     repair's verdict does not pass either, naming each check of it that
///     failed or was skipped and each record no check judged;
///   - the initialisation, when the adapter refuses the tree;
///   - a build or a verification the adapter refuses.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when the adapter answers a task with
///   an outcome of another kind, a task moved the tree's head, a report
///   breaks the report gate, a verdict breaks
///   [`Verdict::findings`](emery_adapter::target::Verdict::findings), no tree
///   can be claimed, the candidate commits nothing, or storage or version
///   control fails.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when the adapter, its acquisition, the
///   model, or the repository's remote fails upstream; a build or a
///   verification is put twice before it does.
pub async fn build(input: BuildInput) -> Result<BuildOutput, Error> {
    // what is current, and the proposal staged over it
    let repo = BuildRepo::settle(&input.name, input.repository.as_deref())?;
    let Eligible {
        current,
        standing,
        proposal,
    } = Eligible::resolve(&repo, &input.name).await?;
    let base = match standing {
        Standing::Pending(base) => base,
        Standing::Published(result) => {
            return Ok(BuildOutput {
                proposal: proposal.id,
                target: input.name,
                repository: repo.path(),
                branch: current.branch,
                base: proposal.binding.commit().to_owned(),
                result,
                outcome: BuildOutcome::AlreadyPublished,
            });
        }
    };
    repo.base(proposal.binding.commit()).await?;

    // the staged documents, which source text reaches, held to the secret
    // gate before any adapter loads: no build can change them
    let leaks: Vec<String> = proposal
        .documents
        .iter()
        .filter_map(|(companion, body)| {
            let path = format!("{SPECIFICATION}/{companion}");
            secrets::carried_by(&path, body).map(|credential| format!("- {path}: {credential}"))
        })
        .collect();
    if !leaks.is_empty() {
        return Err(Error::bad_request(
            "secret-detected",
            format!(
                "proposal `{}` {STAGED_LEAK}, so nothing was built:\n{}",
                proposal.id,
                leaks.join("\n")
            ),
        ));
    }

    let Loaded { id: adapter, .. } =
        adapter::load_target(&input.adapter, input.digest.as_deref()).await?;

    // the assignment: the change list, and on a first build every record
    // of the base it leaves as it was, none over a new target's empty pair
    let first = current.result.is_none();
    let changes = Changes::between(&base, &proposal.pair);
    let summary = changes.summary();
    let keep = if first { untouched(&proposal.pair, &summary) } else { Vec::new() };
    let assignment = Assignment {
        proposal: proposal.id.clone(),
        base: proposal.binding.commit().to_owned(),
        operations: changes.operations(),
        keep,
        requirements: proposal.pair.spec.requirements.iter().map(Into::into).collect(),
        decisions: proposal.pair.design.decisions.iter().map(Into::into).collect(),
    };
    tracing::info!(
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
        repo: &repo,
        initialise: current.is_new(&repo),
        assignment: &assignment,
        pair: &proposal.pair,
        documents: &proposal.documents,
    };
    let passed = run.attempts().await?;
    let (commit, repaired) = (passed.commit, passed.repaired.as_deref());
    run.publish(passed.copy, &commit, &current.branch, proposal.binding.result())
        .await
        .map_err(|error| naming(error, &repo.path(), Some(commit.as_str()), repaired))?;

    let report = passed.report;
    let uncovered = report.uncovered(&assignment).into_iter().map(str::to_owned).collect();
    Ok(BuildOutput {
        proposal: proposal.id,
        target: input.name,
        repository: repo.path(),
        branch: current.branch,
        base: assignment.base,
        result: commit.clone(),
        outcome: BuildOutcome::Published(Publication {
            changes: summary,
            keep: assignment.keep,
            initialised: passed.scaffolded.paths(),
            covered: report.covered,
            uncovered,
            written: passed.written,
            candidate: commit,
            checks: passed.verdict.checks,
        }),
    })
}

/// The words a `secret-detected` refusal holds when the staged proposal's own documents carry the credential.
///
/// [`build`] raises it before any adapter loads. Building again refuses
/// the same documents, so a caller can key a recovery hint that sends the
/// operator back to the sources and `specify`.
pub const STAGED_LEAK: &str = "as staged carries a credential";

/// The target a build runs through, and the repository it builds in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct BuildInput {
    /// The kebab-case name the target's repository is kept under.
    ///
    /// The caller's own name for the target, or the adapter's
    /// ([`AdapterRef::name`]) when the caller gives none. Its proposal is
    /// staged under it, and the repository a build clones or creates sits
    /// at [`vcs::target_path`] of it.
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

/// The result of a successful [`build`], including whether it published a commit.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct BuildOutput {
    /// The proposal built.
    pub proposal: String,
    /// The target it was built for.
    pub target: String,
    /// The repository the target lives in, as a path beneath the project
    /// root: `.` for the project's own, or [`vcs::target_path`] of the
    /// target's name for the one it names or the engine created.
    pub repository: String,
    /// The target's result branch, `emery/<target>`.
    pub branch: String,
    /// The commit the proposal was drafted over and the build started from.
    pub base: String,
    /// The commit published on the result branch.
    pub result: String,
    /// Whether this run published the result or found it already there.
    #[serde(flatten)]
    pub outcome: BuildOutcome,
}

/// Whether the build published a verified commit or recognised an existing result.
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum BuildOutcome {
    /// This run built and verified the commit it published.
    Published(Publication),
    /// The proposal was already published; this run dispatched no work.
    AlreadyPublished,
}

/// The work performed by the run that published the verified commit.
#[derive(Debug, Serialize)]
pub struct Publication {
    /// Every record the proposal adds, changes, or retires.
    pub changes: Summary,
    /// The records the proposal leaves as they were that a target's first
    /// build over an existing pair keeps standing; each kept requirement is
    /// among what [`checks`](Self::checks) judged.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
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
    /// The candidate commit the verification judged: the build's changes and
    /// the proposed pair over the base, now published as the result.
    pub candidate: String,
    /// Every check the verification reported, each of which passed.
    pub checks: Vec<Check>,
}

// What one build shares: the adapter, the target the tree is claimed for,
// the repository, whether the adapter initialises the tree first, the
// assignment, and the proposed pair's documents.
struct Run<'a> {
    adapter: &'a str,
    target: &'a str,
    repo: &'a BuildRepo,
    initialise: bool,
    assignment: &'a Assignment,
    pair: &'a Pair,
    documents: &'a [(Companion, Vec<u8>); 2],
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
                let refusal = Error::bad_request(
                    "verify-failed",
                    format!(
                        "the verification of proposal `{}` did not pass:\n{}",
                        self.assignment.proposal,
                        unmet.join("\n")
                    ),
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
            match target_adapter::run(self.adapter, tree.path(), &task).await {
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

    // Publishes the candidate the verification in `copy` passed, then
    // removes the copy.
    async fn publish(
        &self, copy: WorkingCopy, commit: &str, branch: &str, expected: Option<&str>,
    ) -> Result<(), Error> {
        copy.publish(branch, commit, expected).await.map_err(|error| left(&copy, error))?;
        remove_copy(copy).await.map_err(|error| {
            crate::describe(&error, |description| {
                format!("published `{commit}` to `{branch}`, but cleanup failed: {description}")
            })
        })
    }

    // What the build left, held to the seal gates, then committed beside the
    // proposed pair, which the secret gate holds too since source text
    // reaches it: what the build left pending, the paths it changed, and the
    // commit. A repair's commit says it is the second attempt, so it never
    // shares an id with the candidate it repairs.
    async fn commit(
        &self, tree: &WorkingCopy, scaffolded: &Snapshot, repairing: bool,
    ) -> Result<(Vec<Change>, Vec<String>, String), Error> {
        let at = tree.path();
        let pending = tree.pending().await?;
        gated(at, "the build", &pending)?;
        let left = Snapshot::take(at, &pending)?;
        let written = scaffolded.differing(&left).map(str::to_owned).collect();

        // the proposed pair, then the candidate
        let mut documents = Vec::new();
        for (companion, body) in self.documents {
            let path = format!("{SPECIFICATION}/{companion}");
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
        let trailer = if repairing { "\nEmery-Attempt: 2" } else { "" };
        let message = format!("Build proposal {proposal}\n\nEmery-Proposal: {proposal}{trailer}");
        let commit = vcs::commit(at, &message).await?.ok_or_else(|| {
            server_error!("the candidate of proposal `{proposal}` sealed nothing")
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
            .map(|change| format!("- {}", change.path))
            .collect();
        if !rewritten.is_empty() {
            return Err(Error::bad_request(
                "verify-failed",
                format!(
                    "the verification of proposal `{proposal}` changed the tree it judged, so its \
                     verdict is refused:\n{}",
                    rewritten.join("\n")
                ),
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
            self.check_pair(at).map_err(left)?;
            let outcome = target_adapter::run(self.adapter, at, &task).await;
            match outcome {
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
    fn check_pair(&self, at: &str) -> Result<(), Error> {
        for (companion, body) in self.documents {
            let path = format!("{SPECIFICATION}/{companion}");
            if kind_at(at, &path)? != Some(EntryKind::File) || files::read(at, &path)? != *body {
                return Err(Error::bad_request(
                    "verify-failed",
                    format!(
                        "the candidate copy does not hold `{path}` byte for byte as staged; check \
                         the repository's ignore and checkout rules. Verification was not run"
                    ),
                ));
            }
        }
        for (id, pin) in bound::pins(self.pair) {
            let refusal = |why: String| {
                Error::bad_request(
                    "verify-failed",
                    format!("{id}: {why}; verification was not run"),
                )
            };
            if let Some(pin) = pin.map_err(refusal)? {
                bound::check(&pin, Some(at)).map_err(refusal)?;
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
    // answers what the tree then holds, held to the seal gates. A new target
    // is always a repository the engine keeps, so it is given a `.gitignore`
    // of the engine's own directory where the layout holds none, and its
    // first result ignores it too. Not put again on a failure upstream: an
    // init puts no turn, so a failure is the adapter's.
    async fn initialised(&self, tree: &WorkingCopy) -> Result<Snapshot, Error> {
        let at = tree.path();
        tracing::info!(tree = at, "initialising");
        let outcome = target_adapter::run(self.adapter, at, &Task::Init).await?;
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

// The records of `proposed` the change list leaves as they were: every
// requirement, then every decision, no operation names.
fn untouched(proposed: &Pair, summary: &Summary) -> Vec<String> {
    proposed
        .spec
        .requirements
        .iter()
        .map(|requirement| requirement.id.to_string())
        .chain(proposed.design.decisions.iter().map(|decision| decision.id.to_string()))
        .filter(|id| !summary.names(id))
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
    crate::describe(&error, |description| format!("{description}\n\n{named}"))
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
    crate::describe(&error, |description| {
        format!("{description}\n\nthe tree is left for inspection at `{at}`")
    })
}

// The file a new target's tree holds beside what the adapter's init
// scaffolded, in a repository the engine keeps whose layout holds no ignore
// file of its own.
const IGNORE: (&str, &[u8]) = (".gitignore", b".emery/\n");
