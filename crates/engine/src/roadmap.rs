//! Pins a target's staged proposal for roadmap review, and rechecks that pin.
//!
//! A review describes the proposal the operator staged, and no other:
//!
//! - [`pin`] accepts the staged proposal only where
//!   [`build`](crate::build::build) would, recording which proposal it read
//!   and where the target stood.
//! - [`Pin::recheck`] stops a later step once that proposal was cleared or
//!   replaced, or the target moved, without selecting a replacement.
//!
//! Neither writes storage, a branch, or `spec/`.

use omnia_sdk::Error;
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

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
