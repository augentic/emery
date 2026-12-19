//! Reads documents from what is current for a target, from the proposal staged for it, or from a saved change.
//!
//! [`show`] returns the selected document as Markdown and structured JSON,
//! together with the identifier of what it was read from. Current documents
//! come from Git. The staged proposal comes from the engine's storage.
//! [`review`] resolves a saved change request against what is current.

mod review;

use std::fmt::Display;

use anyhow::Context as _;
use omnia_sdk::{Error, not_found, server_error};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use strum::{AsRefStr, EnumString, VariantArray};

use crate::blueprint::{Blueprint, Changes};
use crate::change::{Failure, Id, Store};
use crate::current::{Base, Current};
use crate::store::{self, Proposal};
use crate::vcs::TargetRef;

/// Returns one document of what is current for a target, or the proposal staged for it.
///
/// What is current for [`ShowInput::target`] is the tip of the target's
/// result branch where it exists, else the commit the repository stands at,
/// whatever the checkout holds beyond it. Both views require the whole
/// system specification, its contracts document included, to be valid. The
/// [`Amendment`](Artifact::Amendment) reads the proposal `specify` staged for
/// the target and compares it by record id with the specification at the
/// commit it was drafted over, however the result branch has moved since; a
/// new target's first commit holds an empty specification.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code `spec-not-generated` when the
///   target holds no specification, naming a proposal staged for it where
///   one stands, with code `nothing-staged` when the amendment is asked
///   for and no proposal is staged for the target, and with code
///   `revision-not-found` when the target repository no longer holds the
///   commit the proposal was drafted over, naming that commit.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code `build-target-required` when
///   no target names the repository, and the refusals of what the target holds that
///   [`specify`](crate::specify::specify) names otherwise.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage, validation, or serialisation
///   fails, a staged document rewritten beneath the engine among them.
pub async fn show(input: ShowInput) -> Result<ShowOutput, Error> {
    match input.artifact {
        Artifact::Amendment => {
            let target = input.required_target()?;
            let proposal = store::proposal(&target.name).await?;
            tracing::debug!(proposal = %proposal.id, "proposal read");
            let base = baseline(target, &proposal).await?;
            ShowOutput::proposal(&proposal, &Changes::between(&base, &proposal.blueprint))
        }
        Artifact::Spec => {
            let (commit, blueprint) = input.read().await?;
            ShowOutput::at(blueprint.spec(), commit)
        }
        Artifact::Design => {
            let (commit, blueprint) = input.read().await?;
            ShowOutput::at(blueprint.design(), commit)
        }
    }
}

/// Reviews a saved change request, resolved against what is current for its target.
///
/// The request is read whole from [`ChangeInput::store`] and resolved as
/// [`Request::resolve`](crate::change::Request::resolve) does. The review
/// shows, as Markdown and structured JSON:
///
/// - the change's number and state, its target, the commit it was authored
///   at, the commit it was resolved against, and the proposal ID;
/// - each record the proposal adds, changes or retires, whole on each side,
///   with a changed requirement's scenarios named by ID and a line diff of a
///   changed contract's content;
/// - the requirements a contract edit reaches, edited or not;
/// - when the target moved since the request was authored, the request's
///   operations that no longer change anything, and the records Git added
///   since, listed beside the request's additions;
/// - the complete proposed specification.
///
/// The review writes nothing, and reads no source and asks no model. The
/// output's [`revision`](ShowOutput::revision) is the proposal ID.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code
///   `build-target-required` when no target names the repository.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] when the store holds no change
///   of that number.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when the store cannot be
///   opened or the change cannot be read whole, or serialisation fails.
/// - Returns each error [`Request::resolve`](crate::change::Request::resolve)
///   returns otherwise, `proposal-unresolved` and `revision-not-found` among
///   them.
pub async fn review(input: ChangeInput) -> Result<ShowOutput, Error> {
    let target = input.target.as_ref().ok_or_else(|| store::target_required("`emery show`"))?;
    let (id, name) = (input.change, &input.store);
    let changes = Store::open(name.clone()).await.map_err(|failure| {
        server_error!("the `{name}` change store cannot be opened: {}", failed(&failure))
    })?;
    let entry = changes.read(id).await.map_err(|failure| match failure {
        Failure::NotFound => not_found!("the `{name}` change store holds no change {id}"),
        failure => {
            server_error!("the `{name}` change store cannot read change {id}: {}", failed(&failure))
        }
    })?;
    let resolved = entry.request.resolved(target).await?;
    tracing::debug!(change = id, proposal = %resolved.proposal, "change resolved");
    ShowOutput::review(&entry, &resolved)
}

// What a change store's failure means, for a description.
fn failed(failure: &Failure) -> String {
    match failure {
        Failure::Denied => "access is denied".to_owned(),
        Failure::Unavailable => "it is unavailable".to_owned(),
        Failure::NotFound => "it holds no such change".to_owned(),
        Failure::Invalid(reason) => format!("the request is invalid: {reason}"),
        Failure::Conflict => "the change moved while it was read".to_owned(),
        Failure::Incomplete => "the change cannot be read whole".to_owned(),
        Failure::Interrupted => "the read was interrupted".to_owned(),
        Failure::TooLarge(size) => {
            format!("the request is {} bytes, over the {} allowed", size.actual, size.maximum)
        }
    }
}

/// Selects the saved change request [`review`] resolves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ChangeInput {
    /// The change's number in the store.
    pub change: Id,
    /// The name of the change store the request is read from, such as `local`.
    pub store: String,
    /// The target the request changes; a run naming none is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
}

/// Selects the document returned by [`show`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ShowInput {
    /// The artifact projected as Markdown and structured JSON.
    pub artifact: Artifact,
    /// The target the document is read for; a run naming none is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
}

impl ShowInput {
    /// Selects `artifact` for `target`.
    #[must_use]
    pub const fn new(artifact: Artifact, target: Option<TargetRef>) -> Self {
        Self { artifact, target }
    }

    fn required_target(&self) -> Result<&TargetRef, Error> {
        self.target.as_ref().ok_or_else(|| store::target_required("`emery show`"))
    }

    // What is current for `self.target`, and the commit it was read at.
    async fn read(&self) -> Result<(String, Blueprint), Error> {
        let repo = self.required_target()?.repo()?;
        let current = Current::resolve(&repo, &self.required_target()?.name).await?;
        let blueprint = match current.base {
            Base::Blueprint { blueprint, .. } => blueprint,
            Base::Unmanaged => return Err(current.unmanaged()),
            Base::New => return Err(store::not_generated(&current).await),
        };
        tracing::debug!(artifact = self.artifact.as_ref(), "documents read");
        Ok((current.commit.unwrap_or_default(), blueprint))
    }
}

/// Marks the description of a failure to read the commit a staged proposal was drafted over.
///
/// [`show`] raises it for the [`Amendment`](Artifact::Amendment) when the
/// target repository no longer holds that commit, under code
/// `revision-not-found`, and a caller can key its recovery hint on it.
pub const PROPOSAL_BASE: &str = "was drafted over commit";

// The specification `proposal` was drafted over: what its base commit
// holds. A commit's tree never changes, so the review reads the same base
// the drafting did, and never the result branch's tip.
async fn baseline(target: &TargetRef, proposal: &Proposal) -> Result<Blueprint, Error> {
    let commit = proposal.binding.commit();
    let unread = |why: &str| {
        format!(
            "proposal `{}` {PROPOSAL_BASE} `{commit}`, which cannot be read: {why}",
            proposal.id
        )
    };
    match Base::at(&target.repo()?, commit)
        .await
        .map_err(|error| crate::describe(&error, unread))?
    {
        Base::Blueprint { blueprint, .. } => Ok(blueprint),
        Base::New | Base::Unmanaged => Err(server_error!(
            "proposal `{}` {PROPOSAL_BASE} `{commit}`, which holds no specification",
            proposal.id
        )),
    }
}

/// A document available from what is current for a target, or the staged amendment.
///
/// String parsing, [`AsRef::as_ref`], and Serde use the lowercase names `spec`,
/// `design`, and `amendment`.
///
/// # Examples
///
/// ```
/// use emery_engine::show::Artifact;
///
/// let artifact: Artifact = "spec".parse()?;
/// assert_eq!(artifact, Artifact::Spec);
/// assert_eq!(Artifact::Design.as_ref(), "design");
/// assert_eq!(Artifact::Amendment.as_ref(), "amendment");
/// # Ok::<(), strum::ParseError>(())
/// ```
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, AsRefStr, EnumString, VariantArray,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Artifact {
    /// The behavioural specification, rendered as `spec.md`.
    Spec,
    /// The design decisions, rendered as `design.md`.
    Design,
    /// The proposal staged for the target, not its current specification.
    Amendment,
}

/// A rendered document and its structured representation.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct ShowOutput {
    /// The commit read, or the staged proposal's ID.
    pub revision: String,
    /// The Markdown projection, opened by front matter naming what was read.
    pub body: String,
    /// The typed document serialised as JSON.
    pub document: Value,
}

impl ShowOutput {
    // The proposal staged for a target: front matter naming it, the target,
    // and the commit it was drafted over, then `changes`, then the three
    // proposed documents whole. The JSON carries the same typed, and the
    // claims that explain each record `changes` lists.
    fn proposal(proposal: &Proposal, changes: &Changes) -> Result<Self, Error> {
        let binding = &proposal.binding;
        let blueprint = &proposal.blueprint;
        let document = json!({
            "target": binding.target(),
            "base": { "commit": binding.commit(), "result": binding.result() },
            "changes": serde_json::to_value(changes).context("the change list does not serialise")?,
            "spec": serde_json::to_value(blueprint.spec()).context("the proposed spec does not serialise")?,
            "design": serde_json::to_value(blueprint.design()).context("the proposed design does not serialise")?,
            "contracts": serde_json::to_value(blueprint.contract_document()).context("the proposed contracts do not serialise")?,
            "citations": proposal.citations,
        });
        Ok(Self {
            body: format!(
                "---\nproposal: {}\ntarget: {}\nbase: {}\n---\n\n{changes}\n{}\n{}\n{}",
                proposal.id,
                binding.target(),
                binding.commit(),
                blueprint.spec(),
                blueprint.design(),
                blueprint.contract_document()
            ),
            revision: proposal.id.clone(),
            document,
        })
    }

    fn at<D: Serialize + Display>(document: &D, commit: String) -> Result<Self, Error> {
        let value = serde_json::to_value(document).context("a document does not serialise")?;
        Ok(Self {
            body: format!("---\ncommit: {commit}\n---\n\n{document}"),
            revision: commit,
            document: value,
        })
    }
}
