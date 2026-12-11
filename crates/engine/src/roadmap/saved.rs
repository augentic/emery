//! Keeps saved breakdown revisions and each lineage's head in the engine's own storage.
//!
//! A revision is immutable and content-addressed: the canonical JSON of a
//! [`Breakdown`] stands in the [`CONTAINER`] container as `<id>.json`, its
//! id a digest of those bytes. Each lineage of a target has one head, keyed
//! `<HEAD_KEY>.<target>.<lineage>`, naming the revision that stands for it.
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
use super::{Pinned, STALE_BREAKDOWN};

/// The state-store key every lineage's head is kept under, as `roadmap.<target>.<lineage>`.
pub const HEAD_KEY: &str = "roadmap";

/// The blob container holding every saved breakdown revision as `<id>.json`.
pub const CONTAINER: &str = "roadmap";

// Both names are kebab-case, so the key is a portable one and no two
// scopes share it.
fn head_key(target: &str, lineage: &str) -> String {
    format!("{HEAD_KEY}.{target}.{lineage}")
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

// The value at a lineage's head key.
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
    // The revision `id` saved for `target`'s roadmap `lineage`, read whole
    // and held to its id. Refusals are as `roadmap::load` documents.
    pub async fn load(target: &str, lineage: &str, id: &str) -> Result<Self, Error> {
        for (what, name) in [("target", target), ("lineage", lineage)] {
            if !emery_adapter::is_kebab(name) {
                return Err(bad_request!("{what} `{name}` is not a kebab-case name"));
            }
        }
        if !is_revision_id(id) {
            return Err(bad_request!("`{id}` is not a breakdown revision id"));
        }
        let missing = || {
            not_found!(
                "no breakdown revision `{id}` is saved for target `{target}`, lineage `{lineage}`"
            )
        };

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
        if !breakdown.belongs_to(target, lineage) {
            return Err(missing());
        }
        Ok(Self {
            id: id.to_owned(),
            breakdown,
        })
    }

    // Requires the revision to have been drafted for the proposal `pinned`
    // names, over the same target standing.
    //
    // # Errors
    //
    // A bad request with code `proposal-stale` otherwise.
    pub fn drafted_for(&self, pinned: &Pinned) -> Result<(), Error> {
        let drafted = self.breakdown.pin();
        if drafted == &pinned.pin {
            return Ok(());
        }
        Err(Error::bad_request(
            "proposal-stale",
            format!(
                "breakdown revision `{}` was drafted for proposal `{}`, which is no longer staged \
                 for target `{}` as it was: {STALE_BREAKDOWN} `{}`",
                self.id, drafted.proposal, pinned.pin.target.name, pinned.pin.proposal,
            ),
        ))
    }
}

// The head of one lineage as a draft read it: the revision standing for
// it, if any, and the precondition a write over it holds to.
pub struct Head {
    target: String,
    lineage: String,
    standing: Option<Stored>,
    when: Precondition,
}

impl Head {
    // # Errors
    //
    // A server error when storage fails, or the head names a revision that
    // does not read back.
    pub async fn read(target: &str, lineage: &str) -> Result<Self, Error> {
        let entry = keyvalue::default()
            .await?
            .get_json_entry::<Pointer>(&head_key(target, lineage))
            .await
            .map_err(|error| {
                server_error!("reading the breakdown head of `{target}`/`{lineage}`: {error}")
            })?;
        let (standing, when) = match entry {
            None => (None, Precondition::Absent),
            Some((pointer, revision)) => {
                let stored =
                    Stored::load(target, lineage, &pointer.revision).await.map_err(|error| {
                        server_error!(
                            "the breakdown head of `{target}`/`{lineage}` names revision `{}`, \
                             which does not read: {}",
                            pointer.revision,
                            error.description()
                        )
                    })?;
                (Some(stored), Precondition::Matches(revision))
            }
        };
        Ok(Self {
            target: target.to_owned(),
            lineage: lineage.to_owned(),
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
    // - Not found when the lineage has no head.
    // - A `conflict` when the head names another revision.
    pub fn require(&self, expected: &str) -> Result<&Stored, Error> {
        if !is_revision_id(expected) {
            return Err(bad_request!("`{expected}` is not a breakdown revision id"));
        }
        let (target, lineage) = (&self.target, &self.lineage);
        let standing = self.standing.as_ref().ok_or_else(|| {
            not_found!("no breakdown is saved for target `{target}`, lineage `{lineage}`")
        })?;
        if standing.id != expected {
            return Err(conflict!(
                "the breakdown head of target `{target}`, lineage `{lineage}`, is revision `{}`, \
                 not revision `{expected}`; refine the revision that stands",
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

        let (target, lineage) = (&self.target, &self.lineage);
        let written = keyvalue::default()
            .await?
            .set_json_if(
                &head_key(target, lineage),
                &Pointer {
                    revision: revision.clone(),
                },
                None,
                self.when,
            )
            .await
            .context("moving the breakdown head")?;
        let Err(conflict) = written else {
            tracing::info!(target, lineage, revision, "breakdown saved");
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
            "the breakdown head of target `{target}`, lineage `{lineage}`, moved while this draft \
             was made: {by} stands in its place, and this draft saved nothing"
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
