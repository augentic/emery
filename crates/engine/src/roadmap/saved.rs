//! Keeps saved breakdown revisions and each target's roadmap head in the engine's own storage.
//!
//! A revision is immutable and content-addressed: the canonical JSON of a
//! [`Breakdown`] stands in the [`CONTAINER`] container as `<id>.json`, its
//! id a digest of those bytes. Each target's roadmap has one head, keyed
//! `<HEAD_KEY>.<target>.default`, naming the revision that stands for it.
//!
//! - [`Head::read`] reads the head a draft will replace, and [`Head::require`]
//!   holds a refinement to the revision it was asked to refine.
//! - [`Head::install`] saves a revision, then moves the head to it by a
//!   conditional write over the head as read, so a draft another one
//!   overtook installs nothing.
//! - [`Stored::load`] reads a revision back whole, held to its id, and
//!   [`Stored::drafted_for`] holds it to the proposal staged now.
//!
//! Nothing here reads or writes the staged proposal, `spec/`, or GitHub.

use anyhow::Context;
use omnia_sdk::keyvalue::Precondition;
use omnia_sdk::{Error, bad_request, blobstore, conflict, keyvalue, not_found, server_error};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::breakdown::{Breakdown, VERSION};
use super::{LINEAGE, Pinned};

/// The state-store key every target's roadmap head is kept under, as `roadmap.<target>.default`.
pub const HEAD_KEY: &str = "roadmap";

/// The blob container holding every saved breakdown revision as `<id>.json`.
pub const CONTAINER: &str = "roadmap";

// The target's name is kebab-case, so the key is a portable one and no two
// targets share it.
fn head_key(target: &str) -> String {
    format!("{HEAD_KEY}.{target}.{LINEAGE}")
}

fn object(revision: &str) -> String {
    format!("{revision}.json")
}

// A revision's id: a digest over its stored bytes.
fn identify(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"emery breakdown\n");
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

// Whether `text` is spelled as `identify` spells an id: 64 lowercase hex
// digits.
fn is_revision_id(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

// The value at a roadmap's head key.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Pointer {
    revision: String,
}

// A saved revision: its id and the breakdown it holds.
#[derive(Clone)]
pub struct Stored {
    pub id: String,
    pub breakdown: Breakdown,
}

impl Stored {
    // The revision `id` saved for `target`'s roadmap, read whole and held
    // to its id. Refusals are as `roadmap::load` documents.
    pub async fn load(target: &str, id: &str) -> Result<Self, Error> {
        if !emery_adapter::is_kebab(target) {
            return Err(bad_request!("target `{target}` is not a kebab-case name"));
        }
        if !is_revision_id(id) {
            return Err(bad_request!("`{id}` is not a breakdown revision id"));
        }
        let missing = || not_found!("no breakdown revision `{id}` is saved for target `{target}`");

        if !blobstore::exists(CONTAINER).await? {
            return Err(missing());
        }
        let bytes = blobstore::open(CONTAINER)
            .await?
            .read(&object(id))
            .await
            .context("reading a breakdown revision")?
            .ok_or_else(missing)?;
        if identify(&bytes) != id {
            return Err(server_error!("breakdown revision `{id}` does not match its id"));
        }

        // the version before the shape, so another version is named as such
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).context("decoding a breakdown revision")?;
        if value["version"] != VERSION {
            return Err(server_error!(
                "breakdown revision `{id}` is stored under version {}; this reads {VERSION}",
                value["version"]
            ));
        }
        let breakdown: Breakdown =
            serde_json::from_value(value).context("decoding a breakdown revision")?;
        if !breakdown.belongs_to(target) {
            return Err(missing());
        }
        Ok(Self {
            id: id.to_owned(),
            breakdown,
        })
    }

    // Whether the revision was drafted for the proposal `pinned` names, over
    // the same target standing.
    pub fn is_for(&self, pinned: &Pinned) -> bool {
        self.breakdown.pin() == &pinned.pin
    }

    // Requires the revision to be `is_for` `pinned`.
    //
    // # Errors
    //
    // A bad request with code `proposal-stale` otherwise.
    pub fn drafted_for(&self, pinned: &Pinned) -> Result<(), Error> {
        if self.is_for(pinned) {
            return Ok(());
        }
        let drafted = self.breakdown.pin();
        Err(Error::bad_request(
            "proposal-stale",
            format!(
                "breakdown revision `{}` was drafted for proposal `{}`, which is no longer staged \
                 for target `{}` as it was; carry the breakdown to proposal `{}` first",
                self.id, drafted.proposal, pinned.pin.target.name, pinned.pin.proposal,
            ),
        ))
    }
}

// The head of a target's roadmap as a draft read it: the revision
// standing for it, if any, and the precondition a write over it holds to.
pub struct Head {
    target: String,
    standing: Option<Stored>,
    when: Precondition,
}

impl Head {
    // # Errors
    //
    // A server error when storage fails, or the head names a revision that
    // does not read back.
    pub async fn read(target: &str) -> Result<Self, Error> {
        let entry =
            keyvalue::default().await?.get_json_entry::<Pointer>(&head_key(target)).await.map_err(
                |error| server_error!("reading the breakdown head of `{target}`: {error}"),
            )?;
        let (standing, when) = match entry {
            None => (None, Precondition::Absent),
            Some((pointer, revision)) => {
                let stored = Stored::load(target, &pointer.revision).await.map_err(|error| {
                    server_error!(
                        "the breakdown head of `{target}` names revision `{}`, which does not \
                         read: {}",
                        pointer.revision,
                        error.description()
                    )
                })?;
                (Some(stored), Precondition::Matches(revision))
            }
        };
        Ok(Self {
            target: target.to_owned(),
            standing,
            when,
        })
    }

    // The revision the head names, if any.
    pub const fn standing(&self) -> Option<&Stored> {
        self.standing.as_ref()
    }

    // The revision the head names, required to be `expected`.
    //
    // # Errors
    //
    // - A bad request when `expected` is not a revision id.
    // - Not found when the target's roadmap has no head.
    // - A `conflict` when the head names another revision.
    pub fn require(&self, expected: &str) -> Result<&Stored, Error> {
        if !is_revision_id(expected) {
            return Err(bad_request!("`{expected}` is not a breakdown revision id"));
        }
        let target = &self.target;
        let standing = self
            .standing
            .as_ref()
            .ok_or_else(|| not_found!("no breakdown is saved for target `{target}`"))?;
        if standing.id != expected {
            return Err(conflict!(
                "the breakdown head of target `{target}` is revision `{}`, not revision \
                 `{expected}`; refine the revision that stands",
                standing.id
            ));
        }
        Ok(standing)
    }

    // Saves `breakdown` and moves the head to it.
    //
    // # Errors
    //
    // - A `conflict` when another draft moved the head since it was read;
    //   that draft's head stands and this revision is removed again.
    // - A server error when storage fails.
    pub async fn install(self, breakdown: Breakdown) -> Result<Stored, Error> {
        let mut bytes =
            serde_json::to_vec_pretty(&breakdown).context("serialising the breakdown")?;
        bytes.push(b'\n');
        let revision = identify(&bytes);
        let name = object(&revision);

        // an identical revision already saved is another head's too, so it
        // is neither rewritten nor removed
        let container = if blobstore::exists(CONTAINER).await? {
            blobstore::open(CONTAINER).await?
        } else {
            blobstore::create(CONTAINER).await?
        };
        let fresh = !container.contains(&name).await.context("reading a breakdown revision")?;
        if fresh {
            container.write(&name, &bytes).await.context("writing a breakdown revision")?;
        }

        let target = &self.target;
        let written = keyvalue::default()
            .await?
            .set_json_if(
                &head_key(target),
                &Pointer {
                    revision: revision.clone(),
                },
                None,
                self.when,
            )
            .await
            .context("moving the breakdown head")?;
        let Err(conflict) = written else {
            tracing::info!(target, revision, "breakdown saved");
            return Ok(Stored {
                id: revision,
                breakdown,
            });
        };

        let newer = conflict
            .current
            .as_ref()
            .and_then(|entry| serde_json::from_slice::<Pointer>(&entry.value).ok())
            .map(|pointer| pointer.revision);
        if fresh && newer.as_deref() != Some(revision.as_str()) {
            prune(&container, &name).await;
        }
        let by =
            newer.map_or_else(|| "another draft".to_owned(), |newer| format!("revision `{newer}`"));
        Err(conflict!(
            "the breakdown head of target `{target}` moved while this draft was made: {by} stands \
             in its place, and this draft saved nothing"
        ))
    }
}

// A revision that will not delete stays as an inert orphan no head names,
// so the failure is logged rather than raised.
async fn prune(container: &blobstore::Container, name: &str) {
    if let Err(error) = container.remove(name).await {
        tracing::warn!(name, %error, "an uninstalled breakdown revision could not be pruned");
    }
}
