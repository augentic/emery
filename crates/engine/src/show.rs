//! Reads documents from what is current for a target, or from a saved change.
//!
//! [`show`] returns the selected document as Markdown and structured JSON,
//! together with the commit it was read at. [`review`] resolves a saved
//! change request against what is current.

mod review;

use std::fmt::Display;

use anyhow::Context as _;
use omnia_sdk::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use strum::{AsRefStr, EnumString, VariantArray};

use crate::blueprint::Blueprint;
use crate::change::{Access, Id, Named, StoreRef};
use crate::current::{Base, Current};
use crate::target_required;
use crate::vcs::TargetRef;

/// Returns one document of what is current for a target.
///
/// What is current for [`ShowInput::target`] is the tip of the target's
/// result branch where it exists, else the commit the repository stands at,
/// whatever the checkout holds beyond it. Both views require the whole
/// system specification, its contracts document included, to be valid; a
/// new target's first commit holds an empty specification.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code `spec-not-generated` when the
///   target's repository is absent or has no commit.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code `build-target-required` when
///   no target names the repository, with code `target-unmanaged` for code with no
///   specification, and with code `spec-incomplete`, `spec-malformed` or `spec-ambiguous`
///   for a specification Emery would not write.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when version control or serialisation
///   fails.
pub async fn show(input: ShowInput) -> Result<ShowOutput, Error> {
    let (commit, blueprint) = input.read().await?;
    match input.artifact {
        Artifact::Spec => ShowOutput::at(blueprint.spec(), commit),
        Artifact::Design => ShowOutput::at(blueprint.design(), commit),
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
    let target = input.target.as_ref().ok_or_else(|| target_required("`emery show`"))?;
    let entry = Named::open(&input.store, Access::Read).await?.read(input.change).await?;
    let resolved = entry.request.resolved(target).await?;
    tracing::debug!(change = input.change, proposal = %resolved.proposal, "change resolved");
    ShowOutput::review(&entry, &resolved)
}

/// Selects the saved change request [`review`] resolves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ChangeInput {
    /// The change's number in the store.
    pub change: Id,
    /// The change store the request is read from.
    pub store: StoreRef,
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
        self.target.as_ref().ok_or_else(|| target_required("`emery show`"))
    }

    // What is current for `self.target`, and the commit it was read at.
    async fn read(&self) -> Result<(String, Blueprint), Error> {
        let repo = self.required_target()?.repo()?;
        let current = Current::resolve(&repo, &self.required_target()?.name).await?;
        let blueprint = match current.base {
            Base::Blueprint { blueprint, .. } => blueprint,
            Base::Unmanaged => return Err(current.unmanaged()),
            Base::New => return Err(current.not_generated()),
        };
        tracing::debug!(artifact = self.artifact.as_ref(), "documents read");
        Ok((current.commit.unwrap_or_default(), blueprint))
    }
}

/// A document available from what is current for a target.
///
/// String parsing, [`AsRef::as_ref`], and Serde use the lowercase names `spec`
/// and `design`.
///
/// # Examples
///
/// ```
/// use emery_engine::show::Artifact;
///
/// let artifact: Artifact = "spec".parse()?;
/// assert_eq!(artifact, Artifact::Spec);
/// assert_eq!(Artifact::Design.as_ref(), "design");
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
}

/// A rendered document and its structured representation.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct ShowOutput {
    /// The commit read, or a reviewed change's proposal ID.
    pub revision: String,
    /// The Markdown projection, opened by front matter naming what was read.
    pub body: String,
    /// The typed document serialised as JSON.
    pub document: Value,
}

impl ShowOutput {
    fn at<D: Serialize + Display>(document: &D, commit: String) -> Result<Self, Error> {
        let value = serde_json::to_value(document).context("a document does not serialise")?;
        Ok(Self {
            body: format!("---\ncommit: {commit}\n---\n\n{document}"),
            revision: commit,
            document: value,
        })
    }
}
