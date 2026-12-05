//! Seals the staged candidate or amendment as the current revision in the target repository.
//!
//! [`apply`] reads what stands in the staging slot — the candidate
//! [`specify`](crate::specify::specify) staged, or the amendment
//! [`amend`](crate::amend::amend) staged — seals its three documents under
//! `spec/` in the repository the target names as one commit on the target's
//! result branch, `emery/<target>`, and clears the slot, so `show` and
//! `build` read it from then on.

use omnia_sdk::Error;
use serde::{Deserialize, Serialize};

use crate::current::Current;
use crate::revision::Diff;
pub use crate::store::StagedKind;
use crate::store::{self, Sealing, StagedItem};
use crate::vcs::{BuildRepo, TargetRef};

/// Seals the staged candidate or amendment as the current revision in the target's repository.
///
/// What is current is read as [`specify`](crate::specify::specify) reads
/// it: the tip of the target's result branch, `emery/<target>`, where it
/// exists, else the commit the repository stands at. A candidate bootstraps
/// a new target: its three documents are written under
/// [`crate::vcs::SPECIFICATION`] and sealed as one commit with no parent,
/// whose message is a [`crate::vcs::RevisionMessage`]. An amendment's three
/// documents are sealed over the commit its base was read at, the base its
/// parent and what it changed the message's
/// [`Summary`](crate::vcs::Summary). Either seals only while the target
/// stands as it did when the item was staged. The result branch then points
/// at the seal. What is current is read at the seal itself, so a target
/// that moved after the item was staged, or while it was drafted, is
/// `proposal-stale`. A repository the engine creates ([`BuildRepo::Target`]
/// with no URL) is created on the first seal, which is its root commit. A
/// result branch whose tip already holds the revision seals nothing and
/// stays where it stands. The checkout is never touched.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::NotFound`]:
///   - with code `nothing-staged`, when nothing is staged;
///   - with code `revision-not-found`, when the repository the target
///     names does not exist or has no default branch, or what the run
///     already holds under the target's name was cloned or created under
///     another origin.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`]:
///   - with code `proposal-stale`, when the item was staged for another
///     target, or the target has moved since, or the amendment's base is
///     no longer current at its commit, or another run moved the result
///     branch or gave the created repository a commit during the seal; the
///     item stays staged;
///   - with code `checkout-ahead` or `checkout-diverged`, when the
///     repository's head holds commits the result branch lacks;
///   - the refusals of what the target holds that
///     [`specify`](crate::specify::specify) names, a candidate sealed over
///     a target that is not new among them;
///   - when the target's name is not kebab-case;
///   - with code `spec-outdated`, when the candidate uses a different
///     grammar;
///   - with code `repository-required`, when the target names the project
///     checkout ([`crate::vcs::PROJECT`]) and the project is no repository;
///   - with code `base-not-sealed`, when the project repository has no
///     commit to seal over;
///   - with code `secret-detected`, when a document carries a credential.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when the remote refuses, cannot be
///   reached, or wants credentials.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage or version control fails,
///   or the candidate no longer matches its identifier.
pub async fn apply(input: ApplyInput) -> Result<ApplyOutput, Error> {
    seal(&input.target.repo()?, &input.target.name).await
}

// Seals whatever is staged over what is current for `target` in `repo`; the
// one sealing step `apply`, `specify --apply`, and `amend --apply` share.
// What is current is read here, never taken from a run's earlier read, so
// a target that moved while an item was drafted is held against its binding.
pub(crate) async fn seal(repo: &BuildRepo, target: &str) -> Result<ApplyOutput, Error> {
    let current = Current::resolve(repo, target).await?;
    current.modifiable()?;
    let (kind, amendment, sealing) =
        match store::staged_item().await?.ok_or_else(store::nothing_staged)? {
            StagedItem::Revision(staged) => {
                (StagedKind::Revision, None, Sealing::candidate(staged, &current, repo).await?)
            }
            StagedItem::Amendment(staged) => {
                let id = staged.id.clone();
                (StagedKind::Amendment, Some(id), Sealing::amendment(staged, &current)?)
            }
        };
    let sealed = store::commit(repo, sealing, &current).await?;
    tracing::info!(
        revision = %sealed.id,
        parent = sealed.parent.as_deref().unwrap_or("none"),
        commit = %sealed.commit,
        branch = %sealed.branch,
        %kind,
        amendment = amendment.as_deref().unwrap_or("none"),
        "sealed"
    );

    Ok(ApplyOutput {
        revision: sealed.id,
        parent: sealed.parent,
        commit: sealed.commit,
        branch: sealed.branch,
        repository: repo.path(),
        kind,
        amendment,
        diff: sealed.diff,
    })
}

/// Where [`apply`] seals what is staged: the target whose repository holds the specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ApplyInput {
    /// The target whose repository the specification lives in.
    pub target: TargetRef,
}

/// The revision a successful [`apply`] sealed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct ApplyOutput {
    /// The content identifier of the revision, now current.
    pub revision: String,
    /// The revision it displaced, by id; `None` on the first seal.
    ///
    /// For a sealed amendment, the base it was prepared against.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The commit the revision stands at in the repository.
    pub commit: String,
    /// The target's result branch, `emery/<target>`, which now points at that commit.
    pub branch: String,
    /// The repository the revision was sealed in, as a path beneath the
    /// project root: `.` for the project's own, or [`crate::vcs::target_path`] of
    /// the target's name.
    pub repository: String,
    /// What kind of staged item was sealed.
    pub kind: StagedKind,
    /// The content identifier of the amendment sealed; absent for a
    /// revision candidate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amendment: Option<String>,
    /// Changes from the displaced revision.
    ///
    /// Absent on the first seal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<Diff>,
}
