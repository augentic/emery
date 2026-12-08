//! Builds the proposal staged for a target through a target adapter, commits it as a private candidate, and verifies a clean copy of that commit.
//!
//! [`build`] reads what is current for the target and the proposal staged
//! for it, derives the assignment from the two, and puts it to the adapter
//! twice: a build, then a verification that may not change what it judges.
//! Between the two, the engine writes the proposed pair beside what the
//! build left and commits both as the candidate, without moving a target branch.
//! The verification runs in a clean working copy of that commit, and the
//! engine derives the verdict from its check results. The result branch
//! does not move: the trees are removed once the verification passes, and
//! left for inspection when anything fails.

use std::collections::{BTreeMap, BTreeSet};

use emery_adapter::target::{
    self as target_adapter, Assignment, Check, Outcome, Report, Task, Verdict,
};
use emery_adapter::{BadPath, SPECIFICATION, beneath};
use omnia_sdk::vcs::{Change, ChangeKind};
use omnia_sdk::{Error, server_error};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::adapter::{self, AdapterRef, Loaded};
use crate::current::Current;
use crate::files::{self, EntryKind};
use crate::pair::{Changes, Companion, Pair, Summary};
use crate::store::{self, Proposal};
use crate::vcs::{Bootstrap, BuildRepo, WorkingCopy};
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
/// working copy cut at that commit, or, for a new target, which has no
/// commit to cut one at, a throwaway repository the adapter first
/// initialises. After each task the tree must still stand on the commit it
/// was cut at, or on none for a throwaway repository. What the build
/// changed is held to the seal gates. The engine then writes the proposed
/// pair under `spec/`, holds it to the secret gate, and commits everything
/// pending as the candidate, a commit whose parent is the base and which no
/// branch names; a new target's candidate is the first commit of its
/// throwaway repository.
///
/// Each verification attempt runs in a fresh working copy of the candidate.
/// Both documents must match the staged pair before the copy is lent.
/// A verification that changes a tracked file's contents or replaces it with
/// a link is refused; a new file it writes is its checks' own output, and an
/// ignored file is no part of what a commit carries. The verdict passes
/// only when no check failed or was skipped and every record the assignment
/// needs judged has a check
/// ([`Verdict::unmet`](emery_adapter::target::Verdict::unmet)). A failed
/// verdict ends the run: a later run builds a fresh candidate from the base.
///
/// A build or a verification that fails upstream or runs out of the
/// backend's time is put once more: a build from the base, a verification
/// from the same candidate. The result branch does not move and the checkout is
/// never touched. A post-commit error names the candidate and its repository.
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
///   - with code `target-unmanaged`, `spec-legacy`, and the other refusals
///     of what the target holds that [`specify`](crate::specify::specify)
///     names;
///   - with code `proposal-stale`, when the proposal was drafted over
///     another commit, or another standing of the result branch, than what
///     is current;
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
///     changes outside `.emery/`, listed, or, for a new target, has no
///     commit, since only a repository the engine keeps starts a new target;
///   - with code `spec-rewritten`, when a path the initialisation or the
///     build changed lies under `spec/`, each listed;
///   - with code `secret-detected`, when a document of the staged proposal
///     carries a credential, before any adapter loads, its description
///     holding [`STAGED_LEAK`]; or when such a path carries one; each
///     listed with what it carries;
///   - with code `verify-failed`, when the copy lacks the exact proposed pair,
///     the verification changed the tree it
///     judged, naming each path, or its verdict does not pass, naming each
///     check that failed or was skipped and each record no check judged;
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
    let current = Current::resolve(&repo, &input.name).await?;
    current.modifiable()?;
    let base = current.start(&repo)?.cloned();
    let proposal =
        store::proposal(&input.name).await?.ok_or_else(|| store::nothing_staged(&input.name))?;
    let binding = &proposal.binding;
    if binding.commit() != current.commit.as_deref()
        || binding.result() != current.result.as_deref()
    {
        return Err(stale(&proposal, &current));
    }
    if let Some(commit) = &current.commit {
        repo.base(commit).await?;
    }

    // the staged documents, which source text reaches, held to the secret
    // gate before any adapter loads: no build can change them
    let leaks: Vec<String> = proposal
        .documents
        .iter()
        .filter_map(|(companion, body)| {
            let path = format!("{SPECIFICATION}/{companion}");
            secrets::carried_by(&path, body).map(|what| format!("- {path}: {what}"))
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

    // the assignment: the change list, and on a first build over an
    // existing pair every record it leaves as it was
    let empty = Pair::empty();
    let changes = Changes::between(base.as_ref().unwrap_or(&empty), &proposal.pair);
    let summary = changes.summary();
    let keep = if current.result.is_none() && base.is_some() {
        untouched(&proposal.pair, &summary)
    } else {
        Vec::new()
    };
    let assignment = Assignment {
        proposal: proposal.id.clone(),
        base: binding.commit().map(str::to_owned),
        operations: changes.operations(),
        keep,
        requirements: proposal.pair.spec.requirements.iter().map(Into::into).collect(),
        decisions: proposal.pair.design.decisions.iter().map(Into::into).collect(),
    };
    tracing::info!(
        proposal = %assignment.proposal,
        adapter = %adapter,
        base = assignment.base.as_deref().unwrap_or("none"),
        operations = assignment.operations.len(),
        keep = assignment.keep.len(),
        "building"
    );

    // the build, the candidate it leaves, then the verification of a clean
    // copy of that commit
    let run = Run {
        adapter: &adapter,
        target: &input.name,
        repo: &repo,
        assignment: &assignment,
        documents: &proposal.documents,
    };
    let Built {
        tree,
        scaffolded,
        report,
    } = run.build().await?;
    let (written, commit) = run.commit(&tree, &scaffolded).await.map_err(|e| tree.left(e))?;
    let verdict = run.judge(tree, &commit).await?;

    let uncovered = report.uncovered(&assignment).into_iter().map(str::to_owned).collect();
    Ok(BuildOutput {
        proposal: proposal.id,
        target: input.name,
        repository: repo.path(),
        branch: current.branch,
        base: assignment.base,
        result: current.result,
        changes: summary,
        keep: assignment.keep,
        initialised: scaffolded.paths(),
        covered: report.covered,
        uncovered,
        written,
        candidate: commit,
        checks: verdict.checks,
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

/// What a successful [`build`] built and verified.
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
    /// The commit the proposal was drafted over and the build started from;
    /// `None` for a new target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Where the result branch stands, which the build did not move; `None`
    /// before it exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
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
    /// the proposed pair over the base, which no target branch names and nothing
    /// publishes yet. A new target's is discarded with its throwaway
    /// repository.
    pub candidate: String,
    /// Every check the verification reported, each of which passed.
    pub checks: Vec<Check>,
}

// What one build shares: the adapter, the target the tree is claimed for,
// the repository, the assignment, and the proposed pair's documents.
struct Run<'a> {
    adapter: &'a str,
    target: &'a str,
    repo: &'a BuildRepo,
    assignment: &'a Assignment,
    documents: &'a [(Companion, Vec<u8>); 2],
}

// The tree one build claimed: a working copy cut at the proposal's base,
// or a new target's throwaway repository. No other run claims it, so this
// one alone removes it.
enum Tree {
    Copy(WorkingCopy),
    Bootstrap(Bootstrap),
}

impl Tree {
    fn path(&self) -> &str {
        match self {
            Self::Copy(copy) => copy.path(),
            Self::Bootstrap(bootstrap) => bootstrap.path(),
        }
    }

    async fn pending(&self) -> Result<Vec<Change>, Error> {
        vcs::pending(self.path()).await
    }

    async fn dispose(self) -> Result<(), Error> {
        match self {
            Self::Copy(copy) => copy.remove().await,
            Self::Bootstrap(bootstrap) => bootstrap.discard(),
        }
    }

    // `error`, naming the tree it leaves for inspection.
    fn left(&self, error: Error) -> Error {
        left_if_present(error, self.path())
    }
}

// What a build left: its tree, what the initialisation scaffolded there,
// and the adapter's report.
struct Built {
    tree: Tree,
    scaffolded: Snapshot,
    report: Report,
}

impl Run<'_> {
    // A build that fails upstream or runs out of time is put again in a
    // fresh tree, since the first may have written part of it; the first is
    // removed. Any other failure leaves the tree, named.
    async fn build(&self) -> Result<Built, Error> {
        let task = Task::Build(self.assignment.clone());
        let mut attempt = 0;
        loop {
            attempt += 1;
            let (tree, scaffolded) = self.cut().await?;
            match target_adapter::run(self.adapter, tree.path(), &task).await {
                Ok(outcome) => {
                    return match self.built(&tree, &task, outcome).await {
                        Ok(report) => Ok(Built {
                            tree,
                            scaffolded,
                            report,
                        }),
                        Err(error) => Err(tree.left(error)),
                    };
                }
                Err(error) if attempt < RETRIES && is_retryable(&error) => {
                    tracing::warn!(
                        attempt,
                        description = %error.description(),
                        "the build failed upstream or timed out; building again"
                    );
                    tree.dispose().await?;
                }
                Err(error) => return Err(tree.left(error)),
            }
        }
    }

    // The report the build answered, from a tree still on the commit it was
    // cut at.
    async fn built(&self, tree: &Tree, task: &Task, outcome: Outcome) -> Result<Report, Error> {
        self.unmoved(tree.path(), self.assignment.base.as_deref(), "the build").await?;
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

    // A bootstrap repository holds the only copy of its candidate. Keep it
    // until all verification copies have been removed and the verdict passes.
    async fn judge(&self, tree: Tree, commit: &str) -> Result<Verdict, Error> {
        tracing::info!(candidate = %commit, "committed");
        let repo = match &tree {
            Tree::Copy(_) => self.repo.path(),
            Tree::Bootstrap(bootstrap) => bootstrap.path().to_owned(),
        };
        let judged = async {
            let holder = match tree {
                Tree::Copy(copy) => {
                    remove_copy(copy).await?;
                    None
                }
                Tree::Bootstrap(bootstrap) => Some(bootstrap),
            };
            let verdict = self.verify(&repo, commit).await?;
            if let Some(bootstrap) = holder {
                bootstrap.discard()?;
            }
            Ok(verdict)
        };
        judged.await.map_err(|error| {
            crate::describe(&error, |description| {
                format!("{description}\n\ncandidate `{commit}` in repository `{repo}`")
            })
        })
    }

    // What the build left, held to the seal gates, then committed beside the
    // proposed pair, which the secret gate holds too since source text
    // reaches it: the paths the build changed, and the commit.
    async fn commit(
        &self, tree: &Tree, scaffolded: &Snapshot,
    ) -> Result<(Vec<String>, String), Error> {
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
        let message = format!("Build proposal {proposal}\n\nEmery-Proposal: {proposal}");
        let commit = vcs::commit(at, &message).await?.ok_or_else(|| {
            server_error!("the candidate of proposal `{proposal}` sealed nothing")
        })?;
        Ok((written, commit))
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
        let unmet = verdict.unmet(self.assignment);
        if !unmet.is_empty() {
            return Err(Error::bad_request(
                "verify-failed",
                format!(
                    "the verification of proposal `{proposal}` did not pass:\n{}",
                    unmet.join("\n")
                ),
            ));
        }
        tracing::info!(checks = verdict.checks.len(), "verified");
        Ok(verdict)
    }

    // Ignored and untracked output can survive an upstream failure. Each
    // attempt gets its own checkout, not just the same HEAD.
    async fn verify(&self, repo: &str, commit: &str) -> Result<Verdict, Error> {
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
                    self.unmoved(at, Some(commit), "the verification").await.map_err(left)?;
                    let verdict = self.verified(at, &task, outcome).await.map_err(left)?;
                    remove_copy(copy).await?;
                    return Ok(verdict);
                }
                Err(error) if attempt < RETRIES && is_retryable(&error) => {
                    self.unmoved(at, Some(commit), "the verification").await.map_err(left)?;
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

    // Writing a document before commit doesn't mean Git carried it: a new
    // target's ignore rules can omit it. Check what the verifier will read.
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
        Ok(())
    }

    // A tree claimed for the build: a working copy at the base, or, for a
    // new target, a throwaway repository the adapter initialises.
    async fn cut(&self) -> Result<(Tree, Snapshot), Error> {
        if let Some(base) = &self.assignment.base {
            let copy = WorkingCopy::claim(&self.repo.path(), self.target, base).await?;
            return Ok((Tree::Copy(copy), Snapshot::default()));
        }
        let tree = Tree::Bootstrap(Bootstrap::claim(self.target).await?);
        match self.initialised(&tree).await {
            Ok(scaffolded) => Ok((tree, scaffolded)),
            Err(error) => Err(tree.left(error)),
        }
    }

    // Has the adapter scaffold its layout into a new target's tree and
    // answers what the tree then holds, held to the seal gates. A new target
    // is always a repository the engine keeps (`Current::start`), so it is
    // given a `.gitignore` of the engine's own directory where the layout
    // holds none, and its first result ignores it too. Not put again on a
    // failure upstream: an init puts no turn, so a failure is the adapter's.
    async fn initialised(&self, tree: &Tree) -> Result<Snapshot, Error> {
        let at = tree.path();
        tracing::info!(tree = at, "initialising");
        let outcome = target_adapter::run(self.adapter, at, &Task::Init).await?;
        if outcome != Outcome::Initialised {
            return Err(server_error!("`{}` answered {outcome} to {}", self.adapter, Task::Init));
        }
        self.unmoved(at, None, "the initialisation").await?;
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
    // it was cut at, or, for a throwaway repository not yet committed to,
    // holds any commit: what `task` changed would read as pending against
    // another commit than the one it was given.
    async fn unmoved(&self, at: &str, cut: Option<&str>, task: &str) -> Result<(), Error> {
        let head = vcs::head(at).await?;
        if head.as_deref() == cut {
            return Ok(());
        }
        let spelled = |commit: Option<&str>| {
            commit.map_or_else(|| "no commit".to_owned(), |c| format!("`{c}`"))
        };
        Err(server_error!(
            "after {task}, the tree's head is {}, where it was cut at {}: `{}` made or moved \
             commits of its own",
            spelled(head.as_deref()),
            spelled(cut),
            self.adapter
        ))
    }
}

// What a tree held at each path pending at one moment, by path.
#[derive(Default)]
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

// The `proposal-stale` refusal: the proposal was drafted over another
// standing of the target than what is current.
fn stale(proposal: &Proposal, current: &Current) -> Error {
    let standing = |commit: Option<&str>, result: Option<&str>| {
        let commit = commit.map_or_else(|| "no commit".to_owned(), |commit| format!("`{commit}`"));
        let result = result.map_or_else(|| "absent".to_owned(), |tip| format!("at `{tip}`"));
        format!("{commit}, `{}` {result}", current.branch)
    };
    Error::bad_request(
        "proposal-stale",
        format!(
            "proposal `{}` was drafted over {}, but target `{}` now stands at {}; nothing was \
             built",
            proposal.id,
            standing(proposal.binding.commit(), proposal.binding.result()),
            current.target,
            standing(current.commit.as_deref(), current.result.as_deref()),
        ),
    )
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
