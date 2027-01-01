//! Reads documents from what is current for a target, or from a saved change.
//!
//! [`show`] returns the selected document as Markdown and structured JSON,
//! together with the commit it was read at. [`review`] resolves a saved
//! change request against what is current, or shows a completed one's
//! delivery.

mod review;

use std::fmt::Display;

use anyhow::Context as _;
use omnia_sdk::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use strum::{AsRefStr, EnumString, VariantArray};

use crate::blueprint::Blueprint;
use crate::change::{Access, Delivery, Entry, Id, Named, Plan, Resolved, State, StoreRef};
use crate::current::{Base, Current};
use crate::vcs::TargetRef;
use crate::{build, target_required};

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

/// Reviews a saved change request, resolved against what is current for its target, or a completed one as delivered.
///
/// The request is read whole from [`ChangeInput::store`]. An open or
/// abandoned request is resolved against what is current for its target.
/// The request is held to [`check`](crate::change::Request::check) first.
/// Then each record in its `base` is compared byte for byte with the record
/// of its ID that is current:
///
/// - equal to the original, its replacement stands, or it retires;
/// - equal to the replacement already, or already absent for a
///   retirement, the edit is no change;
/// - anything else conflicts.
///
/// A record the request does not hold stands as it is current. Additions
/// are numbered in the order `proposed` holds them, per kind, above the
/// highest ID of that kind any commit reachable from the current one held.
/// An added requirement's scenarios are numbered from `SCN-001`, and a
/// contract naming a placeholder names its number. The result is held to
/// every rule a specification keeps.
///
/// A completed request shows its delivery once Git proves it: the result
/// branch reaches the commit the store records, its message carries the
/// receipt of that delivery, and its first parent and `spec/` resolve to the
/// proposal the store records. The request is then resolved against that
/// first parent, as its build was, and must yield the same proposal. The
/// review shows, as Markdown and structured JSON:
///
/// - the change's number and state, its target, the commit it was authored
///   at, the commit it was resolved against, and the proposal ID;
/// - for a completed change, the commit that delivered it;
/// - each record the proposal adds, changes or retires, whole on each side,
///   with a changed requirement's scenarios named by ID and a line diff of a
///   changed contract's content;
/// - the requirements a contract edit reaches, edited or not;
/// - when the target moved since the request was authored, the request's
///   operations that no longer change anything, and the records Git added
///   since, listed beside the request's additions;
/// - the complete proposed specification;
/// - for a milestone, the change it was opened from.
///
/// For an open change that [`ChangeInput::plan`] divides, the review also
/// lists its milestones in delivery order: the records each holds, as the
/// request names them, and how many requirements, scenarios and recorded
/// examples it adds. The proposal is still the whole change. Each
/// milestone's specification, with the milestones before it applied to what
/// is current, is held to every rule a specification keeps.
///
/// An open change that still holds a record a completed milestone opened
/// from it, or from one of its milestones, delivered is refused, as
/// [`run`](crate::change::run) matches a delivered record when it opens a
/// milestone.
///
/// The review writes nothing, and reads no source and asks no model. The
/// output's [`revision`](ShowOutput::revision) is the proposal ID.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code
///   `build-target-required` when no target names the repository; when the
///   request names another target; and with code
///   `proposal-unresolved` naming each conflict, including a link the
///   result breaks, the description opening with
///   [`CHANGE_REQUEST`](crate::change::CHANGE_REQUEST); and with code
///   `proposal-unresolved` for an open change that still holds a record a
///   completed milestone delivered, the description opening with
///   [`MILESTONE_DELIVERED`]. The
///   refusals of what a target holds that [`show`] names apply as well.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] when the store holds no change
///   of that number; with code `revision-not-found` when the repository no
///   longer holds the request's `authored-at` commit, or the current commit
///   does not descend from it, so the request must be authored again; with
///   code `spec-not-generated` when the target has no commit; and with code
///   `revision-not-found` when the result branch does not reach a completed
///   change's delivery, the description closing with [`DELIVERY_LOST`].
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when a completed change's
///   delivery cannot be confirmed: the commit carries no receipt of it, or
///   does not resolve to its proposal.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when the store cannot be
///   opened or the change cannot be read whole, a stored request that fails
///   its check among them; when a milestone's specification breaks a rule;
///   or when version control or serialisation fails.
pub async fn review(input: ChangeInput) -> Result<ShowOutput, Error> {
    let target = input.target.as_ref().ok_or_else(target_required)?;
    let store = Named::open(&input.store, Access::Read).await?;
    let entry = store.read(input.change).await?;
    if entry.is_open() {
        carried_forward(&store, &entry).await?;
    }
    let resolved = match &entry.state {
        State::Completed(delivery) => {
            delivered(target, &input.store.name, &entry, delivery).await?
        }
        State::Open | State::Abandoned => entry.request.resolve(target).await?,
    };
    tracing::debug!(change = input.change, proposal = %resolved.proposal, "change resolved");
    let milestones = match (&entry.state, &input.plan) {
        (State::Open, Some(plan)) => entry.request.milestones(plan, &resolved)?,
        _ => None,
    };
    ShowOutput::review(&entry, &resolved, milestones.as_deref())
}

/// Closes the description of the refusal to review a completed change whose delivery the result branch no longer reaches.
///
/// [`review`] raises it with code `revision-not-found`, so a caller can key
/// a recovery hint on it.
pub const DELIVERY_LOST: &str = "no longer holds, so its delivery cannot be shown";

// Completed change `entry`, kept in the store named `store`, resolved
// against the base its `delivery` was built on, once Git proves it.
async fn delivered(
    target: &TargetRef, store: &str, entry: &Entry, delivery: &Delivery,
) -> Result<Resolved, Error> {
    entry.request.matches(&target.name)?;
    let repo = target.repo()?;
    let current = Current::resolve(&repo, &target.name).await?;
    build::delivered(&repo, &current, store, entry, delivery).await
}

/// Opens the description of the refusal to review an open change that still holds records a completed milestone delivered.
///
/// [`review`] raises it with code `proposal-unresolved`, and the
/// description closes with the `emery change <number> --milestone` command
/// that carries the change forward, so a caller can key a hint on it.
pub const MILESTONE_DELIVERED: &str =
    "the change still holds records a completed milestone delivered";

// Refuses open change `entry` while it holds a record a completed milestone
// opened from it delivered.
async fn carried_forward(store: &Named, entry: &Entry) -> Result<(), Error> {
    let id = entry.id;
    for milestone in store.completed_milestones(id).await? {
        let records = entry.request.delivered_by(&milestone.request);
        if records.is_empty() {
            continue;
        }
        let records = records.into_iter().collect::<Vec<_>>().join(", ");
        return Err(Error::bad_request(
            "proposal-unresolved",
            format!(
                "{MILESTONE_DELIVERED}: change {}, a milestone of change {id}, delivered \
                 {records}; carry change {id} forward with `emery change {id} --milestone`",
                milestone.id
            ),
        ));
    }
    Ok(())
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
    /// How an open change too large to build at once is divided into milestones; none divides no change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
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
        self.target.as_ref().ok_or_else(target_required)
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
