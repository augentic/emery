//! Holds each target's staged proposal in the engine's own storage.
//!
//! A target has one slot, keyed `staged.<target>`: a record naming the
//! proposal and the target as `specify` read it, beside the proposal's
//! documents under its id in the `staged` container.
//!
//! - [`invalidate`] clears a target's slot before a run drafts anything, so
//!   a run that fails, stops, or finds nothing to change leaves nothing of an
//!   earlier proposal eligible.
//! - [`stage`] fills an empty slot once every document is written.
//! - [`proposal`] reads one back whole, its documents held to its id, so a
//!   document rewritten beneath the engine is refused rather than served.
//!
//! Another target's slot is never read or written.

use std::collections::BTreeMap;

use anyhow::Context;
use omnia_sdk::blobstore::{self, Container};
use omnia_sdk::keyvalue::types::Precondition;
use omnia_sdk::{Error, keyvalue, server_error};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::current::Current;
use crate::pair::{Companion, Pair};
use crate::revision::Cited;

/// The state-store key every target's staged record is kept under, as `staged.<target>`.
pub const STAGED_KEY: &str = "staged";

/// The blob container holding each staged proposal's documents under `<id>/`.
pub const STAGED_CONTAINER: &str = "staged";

// The explanation kept beside a proposal: the claims behind each record it
// adds, changes, or retires, by record id. A citation explains; it binds
// nothing.
pub type Citations = BTreeMap<String, Vec<Cited>>;

const CITATIONS: &str = "citations.json";

// The key a target's record is kept under. A target's name is kebab-case,
// so the key is a portable one.
fn slot(target: &str) -> String {
    format!("{STAGED_KEY}.{target}")
}

fn key(id: &str, name: &str) -> String {
    format!("{id}/{name}")
}

async fn open_staged() -> Result<Container, Error> {
    if blobstore::exists(STAGED_CONTAINER).await? {
        blobstore::open(STAGED_CONTAINER).await
    } else {
        blobstore::create(STAGED_CONTAINER).await
    }
}

// The target a proposal was drafted for, as `Current` read it then: the
// commit read, `None` for a new target with no commit, and where the result
// branch stood, `None` before it existed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Binding {
    target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<String>,
}

impl Binding {
    pub fn of(current: &Current) -> Self {
        Self {
            target: current.target.clone(),
            commit: current.commit.clone(),
            result: current.result.clone(),
        }
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn commit(&self) -> Option<&str> {
        self.commit.as_deref()
    }

    pub fn result(&self) -> Option<&str> {
        self.result.as_deref()
    }
}

// The record at a target's slot.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Record {
    id: String,
    binding: Binding,
}

// The proposal a target's slot names, read back whole.
pub struct Proposal {
    pub id: String,
    pub binding: Binding,
    pub pair: Pair,
    // The bytes the proposal ID authenticates, not a reserialization of `pair`.
    pub documents: [(Companion, Vec<u8>); 2],
    pub citations: Citations,
}

// A proposal's id: a digest over the target, the commit it was drafted
// over, and both documents as stored, each framed by its length.
fn identify(binding: &Binding, spec: &[u8], design: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"emery proposal\n");
    for field in [
        binding.target.as_bytes(),
        binding.commit.as_deref().unwrap_or("").as_bytes(),
        spec,
        design,
    ] {
        hasher.update(field.len().to_string().as_bytes());
        hasher.update(b"\n");
        hasher.update(field);
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

// Clears `target`'s slot, so no proposal staged before is eligible, and
// prunes the documents it named; an empty slot is cleared already.
//
// # Errors
//
// A server error when the slot cannot be read, or another writer changed it
// before it was cleared: the run stops before it drafts anything, and no
// earlier proposal is said to be superseded.
pub async fn invalidate(target: &str) -> Result<(), Error> {
    let bucket = keyvalue::default().await?;
    let key = slot(target);
    let Some(entry) = bucket.get(key.clone()).await.map_err(|error| {
        server_error!("reading the staged proposal of target `{target}`: {error}")
    })?
    else {
        return Ok(());
    };
    bucket
        .delete(key, Some(entry.revision))
        .await
        .map_err(|error| {
            server_error!("clearing the staged proposal of target `{target}`: {error}")
        })?
        .map_err(|_conflict| {
            server_error!(
                "clearing the staged proposal of target `{target}`: another writer changed it \
                 first, so nothing was drafted"
            )
        })?;
    match serde_json::from_slice::<Record>(&entry.value) {
        Ok(record) => prune(&record.id).await,
        Err(error) => tracing::warn!(target, %error, "the cleared record did not decode"),
    }
    tracing::info!(target, "the staged proposal is no longer eligible");
    Ok(())
}

// A document that will not delete stays as an inert orphan no record
// names, so the failure is logged rather than raised.
async fn prune(id: &str) {
    let Ok(container) = open_staged().await else { return };
    for name in [Companion::Spec.to_string(), Companion::Design.to_string(), CITATIONS.to_owned()] {
        if let Err(error) = container.remove(&key(id, &name)).await {
            tracing::warn!(%id, name, %error, "a cleared proposal's document could not be pruned");
        }
    }
}

// Stages `pair` for the target `binding` names: both documents and the
// citations written under the proposal's id, then the record set where the
// slot is empty. Returns the proposal's id.
//
// # Errors
//
// A server error when storage fails, or another run filled the slot after
// this one cleared it.
pub async fn stage(binding: Binding, pair: &Pair, citations: &Citations) -> Result<String, Error> {
    let [(_, spec), (_, design)] = pair.documents()?;
    let id = identify(&binding, spec.as_bytes(), design.as_bytes());
    let cited = serde_json::to_string_pretty(citations).context("serialising the citations")?;

    let container = open_staged().await?;
    for (name, body) in [
        (Companion::Spec.to_string(), spec.as_str()),
        (Companion::Design.to_string(), design.as_str()),
        (CITATIONS.to_owned(), cited.as_str()),
    ] {
        container
            .write(&key(&id, &name), body.as_bytes())
            .await
            .context("writing a staged proposal document")?;
    }

    let target = binding.target.clone();
    let record = Record {
        id: id.clone(),
        binding,
    };
    keyvalue::default()
        .await?
        .set_json_if(&slot(&target), &record, None, Precondition::Absent)
        .await
        .context("recording the staged proposal")?
        .map_err(|_conflict| {
            server_error!(
                "another run staged a proposal for target `{target}` while this one drafted; this \
                 proposal was not staged"
            )
        })?;
    tracing::info!(target, proposal = %id, "staged");
    Ok(id)
}

// The record at `target`'s slot, `None` when nothing is staged for it.
async fn record(target: &str) -> Result<Option<Record>, Error> {
    let Some(entry) = keyvalue::default().await?.get(slot(target)).await.map_err(|error| {
        server_error!("reading the staged proposal of target `{target}`: {error}")
    })?
    else {
        return Ok(None);
    };
    Ok(Some(serde_json::from_slice(&entry.value).context("decoding the staged proposal")?))
}

// The id of the proposal staged for `target`, `None` when nothing is.
pub async fn proposal_id(target: &str) -> Result<Option<String>, Error> {
    Ok(record(target).await?.map(|record| record.id))
}

// The proposal staged for `target`, read back whole, `None` when nothing
// is staged for it.
//
// # Errors
//
// A server error when storage fails, a document is missing, or the
// documents no longer read as the pair the id names.
pub async fn proposal(target: &str) -> Result<Option<Proposal>, Error> {
    let Some(Record { id, binding }) = record(target).await? else {
        return Ok(None);
    };
    let container = open_staged().await?;
    let read = async |name: String| -> Result<Vec<u8>, Error> {
        let bytes = container
            .read(&key(&id, &name))
            .await
            .context("reading a staged proposal document")?
            .ok_or_else(|| server_error!("staged proposal `{id}` does not contain `{name}`"))?;
        Ok(bytes.to_vec())
    };
    let spec = read(Companion::Spec.to_string()).await?;
    let design = read(Companion::Design.to_string()).await?;
    let cited = read(CITATIONS.to_owned()).await?;
    if identify(&binding, &spec, &design) != id {
        return Err(server_error!(
            "staged proposal `{id}` does not hold the documents its id names"
        ));
    }
    let pair = Pair::read(Some(&spec), Some(&design))
        .map_err(|refusal| server_error!("staged proposal `{id}`: {refusal}"))?
        .ok_or_else(|| server_error!("staged proposal `{id}` holds no pair"))?;
    let citations = serde_json::from_slice(&cited).context("decoding the staged citations")?;
    Ok(Some(Proposal {
        id,
        binding,
        pair,
        documents: [(Companion::Spec, spec), (Companion::Design, design)],
        citations,
    }))
}

// The `spec-not-generated` refusal of a verb that reads the current
// revision, saying why `current` holds none and naming the proposal staged
// for the target where one stands and is not built.
pub async fn not_generated(current: &Current) -> Error {
    let mut clauses = vec![format!(
        "no specification revision is current for target `{}`: {}",
        current.target,
        current.absence()
    )];
    match proposal_id(&current.target).await {
        Ok(Some(id)) => clauses.push(format!("proposal `{id}` is staged and not built")),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "the staged record is unreadable"),
    }
    Error::not_found("spec-not-generated", clauses.join("; "))
}

/// Returns the `build-target-required` refusal for `verb` when no `[target]` names a repository.
#[must_use]
pub fn target_required(verb: &str) -> Error {
    Error::bad_request(
        "build-target-required",
        format!(
            "the specification has no repository to live in: {verb} needs a `[target]` table \
             naming one"
        ),
    )
}

// The `nothing-staged` refusal of a verb that reads `target`'s proposal.
pub fn nothing_staged(target: &str) -> Error {
    Error::not_found("nothing-staged", format!("no proposal is staged for target `{target}`"))
}
