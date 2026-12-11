//! Pins a target's staged proposal for roadmap review, and drafts and saves its work breakdown.
//!
//! A review describes the proposal the operator staged, and no other:
//!
//! - [`pin`] accepts the staged proposal only where
//!   [`build`](crate::build::build) would, recording which proposal it read
//!   and where the target stood.
//! - [`Pin::recheck`] stops a later step once that proposal was cleared or
//!   replaced, or the target moved, without selecting a replacement.
//! - [`draft`] asks the model to group the pinned proposal's changes into
//!   work items, checks every record each item names, and saves the result
//!   as an immutable revision under the target's roadmap lineage.
//! - [`refine`] revises the lineage's saved breakdown from the operator's
//!   feedback, keeping the id of every item that survives, including
//!   across a new proposal of the target.
//! - [`load`] reads a saved revision back without another model turn.
//! - [`destination`] resolves the GitHub issue repository and project a
//!   lineage names and answers whether the operator confirmed them, and
//!   [`authorize`] stores that confirmation. Only an [`Authorized`]
//!   destination writes to GitHub, rechecking it before each write.
//! - [`publish`] creates an issue for each new item of a saved revision and
//!   puts it on the destination's project, and updates the title and body
//!   of each surviving issue that still stands as Emery last applied it,
//!   journaling each write first so an interrupted run resumes without
//!   creating an issue twice or overwriting an edit.
//! - [`trace`] reports which published issues a saved revision affects and
//!   why, without writing, and [`confirm`] stores the operator's
//!   confirmation to carry an issue across a reused record id.
//! - [`review`] is the one operation an operator's client calls: it
//!   composes the steps above into drafting, refining, or resuming a
//!   lineage's breakdown and publishing it.
//!
//! Neither [`pin`] nor [`Pin::recheck`] writes storage. Nothing here writes
//! a branch, the staged proposal, or `spec/`.

mod breakdown;
mod destination;
mod projection;
mod publish;
mod refine;
mod saved;
mod trace;

use emery_adapter::is_kebab;
use omnia_sdk::{Error, bad_request};
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

use self::breakdown::Breakdown;
#[cfg(test)]
pub(crate) use self::breakdown::BreakdownBrief;
pub use self::breakdown::Coverage;
pub use self::destination::{
    Authorized, Challenge, DESTINATION_KEY, Destination, Reason, Standing, authorize, destination,
};
pub use self::projection::{LINEAGE_MOVED, PROJECTION_KEY};
use self::publish::Publisher;
pub use self::publish::{Progress, Publication, Published};
#[cfg(test)]
pub(crate) use self::refine::RefineBrief;
use self::refine::Refinement;
pub use self::refine::{Ask, Question};
pub use self::saved::{CONTAINER, HEAD_KEY};
use self::saved::{Head, Stored};
use self::trace::Tracer;
pub use self::trace::{Action, CARRY_KEY, Finding, Holder, Trace, Traced};
use crate::brief::Brief as _;
pub use crate::github::{Issue, NO_CREDENTIAL};
use crate::pair::{Changes, Design, Pair, Spec, Summary};
use crate::store::{Binding, Eligible};
use crate::vcs::TargetRef;

/// Pins the proposal staged for `target` once it passes the [`build`](crate::build::build) eligibility check.
///
/// Selects `target` the same way [`specify`](crate::specify::specify) does.
/// The proposal must be staged for `target` and drafted over the current
/// commit and result-branch standing. A new target's proposal is compared
/// with an empty pair.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::NotFound`]:
///   - with code `nothing-staged`, when no proposal is staged for `target`;
///   - with code `revision-not-found`, when the repository `target` names does
///     not exist or has no default branch.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`]:
///   - with code `proposal-stale`, when the proposal was drafted over another
///     commit or result-branch standing than what is current;
///   - with `checkout-ahead`, `target-unmanaged`, `spec-legacy`, and the other
///     target refusals that [`build`](crate::build::build) raises;
///   - when the target's name is not kebab-case.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage or version
///   control fails, including when a staged document no longer matches its id.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when the repository's
///   remote fails upstream.
pub async fn pin(target: TargetRef) -> Result<Pinned, Error> {
    let repo = target.repo()?;
    let Eligible { base, proposal, .. } = Eligible::resolve(&repo, &target.name).await?;
    let base = base.unwrap_or_else(Pair::empty);
    let changes = Changes::between(&base, &proposal.pair);
    tracing::info!(target = %target.name, proposal = %proposal.id, "pinned");
    Ok(Pinned {
        pin: Pin {
            target,
            proposal: proposal.id,
            binding: proposal.binding,
        },
        base,
        proposed: proposal.pair,
        changes,
    })
}

/// A record of the proposal a review read and where its target stood.
///
/// Serialises so a later step can recheck the same proposal without pinning again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Pin {
    target: TargetRef,
    proposal: String,
    binding: Binding,
}

impl Pin {
    /// Returns the target the proposal was pinned for.
    #[must_use]
    pub const fn target(&self) -> &TargetRef {
        &self.target
    }

    /// Returns the id of the pinned proposal.
    #[must_use]
    pub fn proposal(&self) -> &str {
        &self.proposal
    }

    /// Returns the commit the pinned proposal was drafted over, or `None` for a new target.
    #[must_use]
    pub fn commit(&self) -> Option<&str> {
        self.binding.commit()
    }

    /// Returns where the result branch stood when the proposal was drafted, or `None` before it existed.
    #[must_use]
    pub fn result(&self) -> Option<&str> {
        self.binding.result()
    }

    /// Requires the pinned proposal to remain the one staged for its target and still eligible.
    ///
    /// Both the proposal id and the target binding must match, since the id
    /// does not cover the result branch's standing.
    ///
    /// # Errors
    ///
    /// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code `nothing-staged`
    ///   when the target's proposal was cleared.
    /// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code
    ///   `proposal-stale` when another proposal, or the same proposal bound to
    ///   another result-branch standing, is staged in its place (naming both),
    ///   or when the target moved since it was drafted.
    /// - Returns every other error class [`pin`] raises.
    pub async fn recheck(&self) -> Result<(), Error> {
        let repo = self.target.repo()?;
        let Eligible {
            current,
            proposal: staged,
            ..
        } = Eligible::resolve(&repo, &self.target.name).await?;
        if (&staged.id, &staged.binding) == (&self.proposal, &self.binding) {
            return Ok(());
        }
        Err(Error::bad_request(
            "proposal-stale",
            format!(
                "proposal `{}`, drafted over {}, is no longer staged for target `{}`: proposal \
                 `{}`, drafted over {}, is staged in its place",
                self.proposal,
                self.binding.standing(&current.branch),
                self.target.name,
                staged.id,
                staged.binding.standing(&current.branch),
            ),
        ))
    }
}

/// The proposal a review pinned, with its baseline pair and derived record changes.
///
/// Serialises as `pin`, the `base` and `proposed` pairs (each as `spec` and
/// `design`), and `changes`: each record added, changed, or retired, by id,
/// with the record as each side holds it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Pinned {
    pin: Pin,
    #[serde(serialize_with = "serialize_pair")]
    base: Pair,
    #[serde(serialize_with = "serialize_pair")]
    proposed: Pair,
    changes: Changes,
}

impl Pinned {
    /// Returns the [`Pin`] recording which proposal was read and where the target stood.
    #[must_use]
    pub const fn pin(&self) -> &Pin {
        &self.pin
    }

    /// Consumes `self` and returns the owned [`Pin`].
    #[must_use]
    pub fn into_pin(self) -> Pin {
        self.pin
    }

    /// Returns the [`Summary`] of records added, changed, or retired.
    #[must_use]
    pub fn summary(&self) -> Summary {
        self.changes.summary()
    }

    /// Requires the pinned proposal to remain staged and eligible; see [`Pin::recheck`].
    ///
    /// # Errors
    ///
    /// Returns the errors [`Pin::recheck`] raises.
    pub async fn recheck(&self) -> Result<(), Error> {
        self.pin.recheck().await
    }
}

impl From<Pinned> for Pin {
    fn from(pinned: Pinned) -> Self {
        pinned.pin
    }
}

/// Drafts a work breakdown of the proposal staged for `target` and saves it under the roadmap `lineage`.
///
/// The proposal is pinned as [`pin`] pins it. The model groups its change
/// list into items, each naming the records it delivers and the unchanged
/// records it must preserve. The engine checks every name against the
/// proposed pair and the records the proposal retires, and numbers each
/// item above every item the lineage held before. A change no item names
/// is reported in [`Saved`] as uncovered, never invented or dropped.
///
/// The pin is rechecked after the model answers. Only then is the
/// revision saved and the lineage's head moved to it, conditionally on the
/// head the draft read. The staged proposal, the pair, and every branch
/// are left as they were.
///
/// # Errors
///
/// - Returns every error class [`pin`] raises, and those [`Pin::recheck`]
///   raises when the proposal was cleared, replaced, or its target moved
///   while the model answered; nothing is saved.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when `lineage` is not
///   kebab-case, or the model's answers ran out before one passed the
///   checks.
/// - Returns [`omnia_sdk::ErrorKind::Conflict`] when another draft moved the
///   lineage's head meanwhile; its revision stands and this one is not
///   saved.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage fails, or no
///   answer of the model has the answer's shape.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when the model fails
///   upstream.
pub async fn draft(target: TargetRef, lineage: &str) -> Result<Saved, Error> {
    if !is_kebab(lineage) {
        return Err(bad_request!("lineage `{lineage}` is not a kebab-case name"));
    }
    let pinned = pin(target).await?;
    let head = Head::read(&pinned.pin.target.name, lineage).await?;

    let accepted = breakdown::BreakdownBrief::new(&pinned).judge().await?;
    pinned.recheck().await?;

    let breakdown = Breakdown::new(&pinned, lineage, head.standing(), accepted)?;
    Ok(head.install(breakdown).await?.into())
}

/// Refines the breakdown revision `revision` saved for `target`'s roadmap `lineage` from the operator's `feedback`.
///
/// Refinement regroups and rewords work; it never changes an obligation.
/// The model is given the pinned proposal's records, the items of
/// `revision`, and `feedback`, and answers one of two ways:
///
/// - A revised breakdown. Every item of `revision` is accounted for once:
///   kept under its id, possibly retitled, reworded, merged with other work,
///   or split, or flagged as no longer standing alone. A kept item still
///   names a change it named before. Only new work gets a fresh id, above
///   every id the lineage held. A flagged item keeps its content and id for
///   the operator to reconcile, and covers no change. The revision is saved
///   as [`draft`] saves one, naming `revision` as its parent.
/// - A question, when the feedback cannot be grounded in the records or
///   would change a requirement or decision, which goes through
///   [`specify`](crate::specify::specify) instead. Nothing is saved.
///
/// `revision` may have been drafted for an earlier proposal of the target,
/// or over another target standing. The refinement then carries its items
/// to the proposal staged now: a kept item names at least one record it
/// named before, rather than one of its changes, and [`trace`] reports
/// what that does to the issues already published.
///
/// The staged proposal, the pair, and every branch are left as they were.
///
/// # Errors
///
/// - Returns every error class [`pin`] raises, and those [`Pin::recheck`]
///   raises when the proposal was cleared, replaced, or its target moved
///   while the model answered; nothing is saved.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when `lineage` is not
///   kebab-case, `revision` is not a revision id, `feedback` is blank, or
///   the model's answers ran out before one passed the checks.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] when no breakdown is saved
///   for the lineage.
/// - Returns [`omnia_sdk::ErrorKind::Conflict`] when `revision` is not the
///   lineage's head, or another draft moved the head while the model
///   answered; the head stands and nothing is saved.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage fails, or no
///   answer of the model has the answer's shape.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when the model fails
///   upstream.
pub async fn refine(
    target: TargetRef, lineage: &str, revision: &str, feedback: &str,
) -> Result<Refined, Error> {
    if !is_kebab(lineage) {
        return Err(bad_request!("lineage `{lineage}` is not a kebab-case name"));
    }
    if feedback.trim().is_empty() {
        return Err(bad_request!("the feedback to refine the breakdown with is blank"));
    }
    let pinned = pin(target).await?;
    let head = Head::read(&pinned.pin.target.name, lineage).await?;
    let prior = head.require(revision)?;

    let entries = match refine::RefineBrief::new(&pinned, prior, feedback).judge().await? {
        Refinement::Asked(question) => {
            return Ok(Refined::Asked {
                revision: revision.to_owned(),
                question,
            });
        }
        Refinement::Revised(entries) => entries,
    };
    pinned.recheck().await?;

    let breakdown = Breakdown::new(&pinned, lineage, Some(prior), entries)?;
    Ok(Refined::Saved(Box::new(head.install(breakdown).await?.into())))
}

/// Publishes the breakdown revision `revision` of `target`'s roadmap lineage to the authorized `destination`, creating new issues and updating surviving ones.
///
/// The lineage is the one `destination` names. Each item that stands as
/// work has one issue in the destination's repository, put on its project.
/// The issue's title is the item's; its body holds the outcome, the
/// conditions that show it done, the records it adds, changes, withdraws,
/// or preserves, and a hidden marker naming the project, target, lineage,
/// and item.
///
/// - An item Emery never started to publish gets a new issue.
/// - An item whose issue the revision would change, as [`trace`] reports
///   with [`Action::Update`], has its title and body updated in place, and
///   nothing else: no comment, label, field, state, or card is touched.
/// - A flagged or dropped item's issue is reported, never read or written.
///
/// Before any write, every issue to update is read, and must stand as
/// Emery last applied it: the same title and body, in the pinned
/// repository, with a card on the project, not archived. Line endings in
/// the body do not count, and a card the operator added again stands.
/// It is read again just before its update is sent. GitHub offers no
/// compare-and-swap, so an edit landing between that read and the update
/// is not caught.
///
/// Every write is announced in the lineage's publishing state before it is
/// sent, and its outcome saved after. Calling `publish` again resumes where
/// a run stopped, and once every issue reads as the revision renders it,
/// it writes nothing. No model turn is taken.
///
/// - An issue whose create may have landed is taken only from exactly one
///   issue of the repository carrying its marker, open or closed, on the
///   project or not. A create is never sent twice.
/// - An issue whose card may be missing is put on the project only once a
///   read finds no card.
/// - An issue whose update may have landed is read: showing the update, it
///   is settled; showing what Emery applied before, the update is sent
///   again.
/// - A lineage this workspace holds no state for is first held to carry no
///   marker in the repository.
///
/// A create or add left pending by a stopped run resumes under whichever
/// revision is the head. Its issue then still reads as it was created, and
/// a later `publish` updates it.
///
/// Before each item, the proposal is rechecked as [`Pin::recheck`] does
/// and `revision` must still be the lineage's head; before each write, the
/// destination is rechecked and the outgoing text screened for credentials.
/// A stop names, in its message, how far each item got; nothing is rolled
/// back. The staged proposal, the pair, and every branch are left as they
/// were.
///
/// # Errors
///
/// - Returns every error class [`pin`] and [`destination`] raise, those
///   [`Pin::recheck`] raises when the proposal was cleared, replaced, or its
///   target moved, and those [`Authorized::create_issue`] raises.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`]:
///   - with code `proposal-stale`, when `revision` was drafted for another
///     proposal or target standing than the one staged;
///   - with code `destination-unconfirmed`, when the destination stands
///     unconfirmed;
///   - when the lineage is not kebab-case or `revision` is not a revision
///     id.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] when no breakdown is saved
///   for the lineage.
/// - Returns [`omnia_sdk::ErrorKind::Conflict`]:
///   - with code `publish-uncertain`, when an issue whose create may have
///     landed is carried by no issue, by several, or cannot be searched for,
///     or its card on the project is archived;
///   - with code `projection-missing`, when this workspace holds no
///     publishing state for the lineage and issues of the repository carry
///     its markers, or more issues match them than one search reads;
///   - with code `issue-conflict`, when an issue to update, or whose
///     update may have landed, no longer stands as Emery last applied it,
///     or an issue waits for [`confirm`], named with its confirmation and
///     [`UNCONFIRMED_CARRY`]; found before any write, nothing is written;
///   - when `revision` is not the lineage's head, the lineage publishes to
///     another project or repository, or another run changed the publishing
///     state.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage fails.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when GitHub is
///   unavailable or answers in an unexpected shape.
pub async fn publish(
    target: TargetRef, revision: &str, destination: &Destination,
) -> Result<Published, Error> {
    let lineage = destination.lineage.as_str();
    if !is_kebab(lineage) {
        return Err(bad_request!("lineage `{lineage}` is not a kebab-case name"));
    }
    let pinned = pin(target).await?;
    let name = pinned.pin.target.name.clone();
    let head = Head::read(&name, lineage).await?;
    let stored = head.require(revision)?.clone();
    stored.drafted_for(&pinned)?;

    let authorized = self::destination(&name, destination).await?.authorized()?;
    Publisher::open(pinned, stored, authorized).await?.run().await
}

/// Reports which issues published for `target`'s roadmap `lineage` the breakdown revision `revision` affects, and why.
///
/// `revision` must be the lineage's head, drafted for the proposal staged
/// now. Each item's issue is compared with what Emery last published for
/// it, record by record, through the records each side names:
///
/// - a record that reads differently, a scenario's change included, is
///   [`Finding::Changed`], even when the issue's wording would not change;
/// - a record the proposal withdraws is [`Finding::Withdrawn`], and never
///   makes the issue obsolete by itself;
/// - a record the item no longer names is [`Finding::Moved`], naming the
///   items and issues that name it now, or [`Finding::Unlinked`]; one it now
///   names is [`Finding::Linked`], naming the issues that named it;
/// - a record published as an addition whose id names different content,
///   and which never became current as published, is
///   [`Finding::Replacement`].
///
/// Each issue's [`Action`] says what the revision would do with it: an
/// item carried across an unconfirmed replacement waits for [`confirm`],
/// a flagged or dropped item is report-only, and an item whose create may
/// have landed unseen is pending. None of them gets a write, and every
/// binding is kept. Standing items Emery never started to publish are
/// listed to create.
///
/// No model turn is taken, GitHub is not called, and nothing is written.
///
/// # Errors
///
/// - Returns every error class [`pin`] raises.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`]:
///   - with code `proposal-stale`, when `revision` was drafted for another
///     proposal or target standing than the one staged;
///   - when `lineage` is not kebab-case or `revision` is not a revision id.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] when no breakdown is saved
///   for the lineage.
/// - Returns [`omnia_sdk::ErrorKind::Conflict`] when `revision` is not the
///   lineage's head.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage fails, or
///   the publishing state or confirmations do not read.
pub async fn trace(target: TargetRef, lineage: &str, revision: &str) -> Result<Trace, Error> {
    Ok(Tracer::open(target, lineage, revision).await?.trace())
}

/// Confirms carrying an issue of `target`'s roadmap `lineage` across the replacement candidate `confirmation` names, and returns the trace that follows.
///
/// `confirmation` is the digest a [`Finding::Replacement`] of [`trace`]
/// gives for `revision`. It is bound to the proposal staged now, the item,
/// its issue, and the record as published and as proposed, so it carries
/// over refinements of the same proposal and is stale once another
/// proposal is staged. Storing it drops the confirmations given for
/// another proposal. A confirmation already stored for the proposal staged
/// now stands, even once its issue is published across the candidate.
/// Nothing is written to GitHub.
///
/// # Errors
///
/// - Returns every error class [`trace`] raises.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when `confirmation`
///   confirms no replacement candidate standing now, and none stored for
///   the proposal staged now; nothing is stored.
/// - Returns [`omnia_sdk::ErrorKind::Conflict`] when another run changed the
///   lineage's confirmations meanwhile.
pub async fn confirm(
    target: TargetRef, lineage: &str, revision: &str, confirmation: &str,
) -> Result<Trace, Error> {
    let mut tracer = Tracer::open(target, lineage, revision).await?;
    tracer.confirm(confirmation).await?;
    Ok(tracer.trace())
}

/// The phrase a `proposal-stale` refusal carries when a saved breakdown was drafted for an earlier proposal.
///
/// Refining the breakdown carries its items to the proposal staged now.
pub const STALE_BREAKDOWN: &str = "refine it with feedback to carry its items to proposal";

/// The phrase an `issue-conflict` refusal carries for an issue waiting on a carry across a replacement candidate.
pub const UNCONFIRMED_CARRY: &str = "replacement candidate";

/// The phrase a [`review`] refusal carries when it is given feedback and no breakdown is saved to refine.
pub const NOTHING_TO_REFINE: &str = "no breakdown is saved to refine with feedback";

/// What an operator asks of [`review`]: the target, its destination, and what this call adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// The target whose staged proposal is reviewed.
    pub target: TargetRef,
    /// The GitHub destination, which names the roadmap lineage.
    pub destination: Destination,
    /// The operator's feedback to refine the lineage's saved breakdown with.
    pub feedback: Option<String>,
    /// The operator's confirmation of the destination, as [`Challenge::confirmation`] gives it.
    pub destination_confirmation: Option<String>,
    /// The operator's confirmations of carries across replacement candidates, as [`Finding::Replacement`] gives them.
    pub carries: Vec<String>,
}

/// Drafts, refines, or resumes the roadmap breakdown of `target`'s staged proposal and publishes it to the destination.
///
/// One call, in order:
///
/// 1. The proposal staged for the target is pinned as [`pin`] pins it.
/// 2. The destination must be the one the lineage published to, if it
///    published, and stand authorized, or be authorized by the request's
///    `destination_confirmation`, as [`authorize`] does. Until then nothing
///    else happens: no model turn, no storage write, and no GitHub write.
/// 3. The breakdown is chosen:
///    - with no breakdown saved for the lineage, one is drafted, as
///      [`draft`] does;
///    - with `feedback`, the saved breakdown is refined, as [`refine`]
///      does; a question in place of a revision ends the call;
///    - otherwise the saved breakdown is published again as it stands,
///      with no model turn.
/// 4. Each of `carries` is confirmed, as [`confirm`] does.
/// 5. The revision is traced, as [`trace`] does, and published, as
///    [`publish`] does.
///
/// Confirming the destination authorizes where Emery writes and who can
/// see it, never the breakdown's content. Nothing here builds, approves a
/// specification, or moves a branch. One writer per target is assumed: a
/// concurrent `review` or `specify` of the same target is not made safe.
///
/// # Errors
///
/// - Returns every error class [`pin`], [`destination`], [`authorize`],
///   [`draft`], [`refine`], [`confirm`], [`trace`], and [`publish`] raise.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`]:
///   - with code `destination-unconfirmed`, when the destination stands
///     unconfirmed and the request gives no confirmation, naming the
///     confirmation that would authorize it as it stands now;
///   - with code `proposal-stale`, when the request gives no feedback and
///     the saved breakdown was drafted for another proposal or target
///     standing than the one staged, carrying [`STALE_BREAKDOWN`];
///   - when the request gives feedback and no breakdown is saved, carrying
///     [`NOTHING_TO_REFINE`].
/// - Returns [`omnia_sdk::ErrorKind::Conflict`] carrying [`LINEAGE_MOVED`]
///   when the lineage published to another project or issue repository
///   than the destination names, before anything is authorized.
pub async fn review(request: Request) -> Result<Reviewed, Error> {
    let Request {
        target,
        destination,
        feedback,
        destination_confirmation,
        carries,
    } = request;
    let lineage = destination.lineage.as_str();

    // the proposal, before GitHub is asked anything
    let pinned = pin(target.clone()).await?;
    let name = pinned.pin.target.name.clone();

    // the destination, kept where the lineage published, before any model
    // turn or write
    let standing = self::destination(&name, &destination).await?;
    standing.require_kept().await?;
    match &destination_confirmation {
        Some(confirmation) => authorize(&name, &destination, confirmation).await?,
        None => standing.authorized()?,
    };

    // the breakdown: drafted, refined, or resumed as saved
    let head = Head::read(&name, lineage).await?;
    let (step, revision) = match (head.standing(), feedback) {
        (None, None) => (BreakdownStep::Drafted, draft(target.clone(), lineage).await?.revision),
        (None, Some(_)) => {
            return Err(bad_request!(
                "{NOTHING_TO_REFINE} for target `{name}`, lineage `{lineage}`; review it without \
                 feedback to draft one"
            ));
        }
        (Some(stored), Some(feedback)) => {
            match refine(target.clone(), lineage, &stored.id, &feedback).await? {
                Refined::Saved(saved) => (BreakdownStep::Refined, saved.revision),
                Refined::Asked { revision, question } => {
                    return Ok(Reviewed::Asked { revision, question });
                }
            }
        }
        (Some(stored), None) => {
            stored.drafted_for(&pinned)?;
            (BreakdownStep::Resumed, stored.id.clone())
        }
    };

    // the operator's carries, then the trace the publication answers
    for carry in &carries {
        confirm(target.clone(), lineage, &revision, carry).await?;
    }
    let trace = trace(target.clone(), lineage, &revision).await?;
    let published = publish(target, &revision, &destination).await?;
    Ok(Reviewed::Published(Box::new(Review {
        breakdown: step,
        trace,
        published,
    })))
}

/// The outcome of a [`review`]: a published breakdown, or a question for the operator.
///
/// Serialises with `outcome` naming the variant: `published` with the
/// fields of [`Review`], or `asked` with the `revision` that still stands
/// and the [`Question`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "outcome")]
pub enum Reviewed {
    /// The breakdown, published.
    Published(Box<Review>),
    /// A question in place of a refined revision; nothing was saved or published.
    Asked {
        /// The revision that still stands as the lineage's head.
        revision: String,
        /// The question in place of a revision.
        question: Question,
    },
}

/// A breakdown [`review`] published: how the revision was reached, what it affects, and where each item's issue stands.
///
/// Serialises as `breakdown` (`drafted`, `refined`, or `resumed`), the
/// [`Trace`] taken before publishing, as `trace`, and the [`Published`]
/// outcome, as `published`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Review {
    breakdown: BreakdownStep,
    trace: Trace,
    published: Published,
}

impl Review {
    /// Returns how the published revision was reached.
    #[must_use]
    pub const fn breakdown(&self) -> BreakdownStep {
        self.breakdown
    }

    /// Returns the trace of the published issues, taken before publishing.
    #[must_use]
    pub const fn trace(&self) -> &Trace {
        &self.trace
    }

    /// Returns where each item's issue stands.
    #[must_use]
    pub const fn published(&self) -> &Published {
        &self.published
    }
}

/// How [`review`] reached the breakdown revision it published.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum BreakdownStep {
    /// No breakdown was saved for the lineage, so one was drafted.
    Drafted,
    /// The saved breakdown was refined from the operator's feedback.
    Refined,
    /// The saved breakdown was published again as it stands, with no model turn.
    Resumed,
}

/// The outcome of a [`refine`]: a saved revision, or a question for the operator.
///
/// Serialises with `outcome` naming the variant: `saved` with the fields of
/// [`Saved`], or `asked` with the `revision` that still stands and the
/// [`Question`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "outcome")]
pub enum Refined {
    /// The refined breakdown, saved as the lineage's head.
    Saved(Box<Saved>),
    /// A question in place of a revision; nothing was saved.
    Asked {
        /// The revision that still stands as the lineage's head.
        revision: String,
        /// The question in place of a revision.
        question: Question,
    },
}

/// Reads the breakdown revision `revision` saved for `target`'s roadmap `lineage`.
///
/// No model turn is taken and the staged proposal is not read, so a
/// revision reads back the same after its proposal is cleared.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when `target` or `lineage`
///   is not kebab-case, or `revision` is not a revision id.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] when no such revision is
///   saved for that target and lineage.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage fails, or the
///   revision no longer matches its id or is stored under another version.
pub async fn load(target: &str, lineage: &str, revision: &str) -> Result<Saved, Error> {
    Ok(Stored::load(target, lineage, revision).await?.into())
}

/// A saved breakdown revision, with the changes its items cover and those none does.
///
/// Serialises as `revision`, the `breakdown` as stored, `covered`, and
/// `uncovered`, each change list in the proposal's order.
///
/// The stored breakdown carries its `version`, `lineage`, the [`Pin`], the
/// `parent` revision it replaced where one stood, the proposal's `changes`,
/// and its `items`. Each item has an engine-allocated `id` (`ITEM-NNN`), a
/// `title`, an `outcome`, its `done-when` conditions, and the `records` it
/// names, each an `id` with its `effect`: `add`, `change`, `retire`, or
/// `keep` for an unchanged record the item must preserve. An item a
/// refinement found no longer standing alone also carries `flagged`, the
/// reason, and covers no change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Saved {
    revision: String,
    breakdown: Breakdown,
    #[serde(flatten)]
    coverage: Coverage,
}

impl Saved {
    /// Returns the id of the saved revision.
    #[must_use]
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// Returns which changes of the pinned proposal the items name, and which none does.
    #[must_use]
    pub const fn coverage(&self) -> &Coverage {
        &self.coverage
    }
}

impl From<Stored> for Saved {
    fn from(Stored { id, breakdown }: Stored) -> Self {
        Self {
            revision: id,
            coverage: breakdown.coverage(),
            breakdown,
        }
    }
}

fn serialize_pair<S: Serializer>(pair: &Pair, serializer: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Documents<'a> {
        spec: &'a Spec,
        design: &'a Design,
    }
    Documents {
        spec: &pair.spec,
        design: &pair.design,
    }
    .serialize(serializer)
}
