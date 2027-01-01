//! Keeps independent, versioned change requests on one machine.

#![cfg(not(target_arch = "wasm32"))]

use std::sync::Arc;

use emery_change_host::store::{
    Delivery, Entry, Failure, Id, Milestone, Page, Request, Size, State, Summary, Unit,
};
use emery_change_host::{Answer, Backend};
use omnia::Digest;
use omnia_wasi_blobstore::{BlobStoreClient, Etag, Precondition as BlobCondition};
use omnia_wasi_keyvalue::{Bucket, Error, KeyValueClient, Lifetime, Precondition};
use serde::{Deserialize, Serialize};

const PREFIX: &str = "change.";
const MAX_BYTES: u64 = 8 * 1024 * 1024;

// Include the previous revision in the immutable bytes. A request edited
// back to its original contents must not revive the original version. A
// version written before milestones has no link and reads as none; one
// with no link is written in that same layout.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: Id,
    previous: Option<String>,
    state: State,
    #[serde(deserialize_with = "emery_change_host::StoredRequest::deserialize")]
    request: Request,
    digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    milestone_of: Option<Id>,
}

impl Record {
    fn entry(self, version: String) -> Entry {
        Entry {
            id: self.id,
            version,
            state: self.state,
            request: self.request,
            digest: self.digest,
            milestone_of: self.milestone_of,
        }
    }
}

// Never send provider errors (which may name host paths) to the guest.
fn storage(error: &omnia::anyhow::Error, otherwise: Failure) -> Failure {
    match error.downcast_ref::<Error>() {
        Some(Error::Denied(_)) => Failure::Denied,
        _ => otherwise,
    }
}

// A pointer is published only after its version is written, so anything
// missing behind one is a version that cannot be read whole: `Incomplete`,
// never `Unavailable`.
fn behind_pointer(error: &omnia::anyhow::Error) -> Failure {
    match error.downcast_ref::<Error>() {
        Some(Error::NotFound(_)) => Failure::Incomplete,
        _ => unavailable(error),
    }
}

fn unavailable(error: &omnia::anyhow::Error) -> Failure {
    storage(error, Failure::Unavailable)
}

// The host's field names replace each WIT hyphen with one underscore.
fn check_size(request: &Request) -> Result<(), Failure> {
    let actual = serde_json::to_vec(request).map_err(|_encode| Failure::Unavailable)?.len() as u64;
    if actual > MAX_BYTES {
        return Err(Failure::TooLarge(Size {
            actual,
            maximum: MAX_BYTES,
            unit: Unit::Bytes,
        }));
    }
    Ok(())
}

fn object(id: Id, hash: Digest) -> String {
    format!("{id}/{}", hash.to_string().replace(':', "-"))
}

// The blob container every version is written to.
const CONTAINER: &str = "changes";

/// A local store opened over the host's storage capabilities.
#[derive(Clone)]
pub struct Store {
    bucket: Arc<dyn Bucket>,
    blobs: Arc<dyn BlobStoreClient>,
}

impl Store {
    /// Opens the local change store in the host's default bucket and `changes` container.
    ///
    /// Opening and reading write nothing, so reading a store that holds no
    /// change leaves storage as it stood. The first save creates the container.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Denied`] if the host refuses access, or [`Failure::Unavailable`]
    /// if the key-value capability cannot open its bucket.
    pub async fn open(
        keys: &dyn KeyValueClient, blobs: impl BlobStoreClient + 'static,
    ) -> Result<Self, Failure> {
        let bucket =
            keys.open_bucket("default".into()).await.map_err(|error| unavailable(&error))?;
        Ok(Self {
            bucket,
            blobs: Arc::new(blobs),
        })
    }

    /// Saves a request under a new number, independent of its target's other requests.
    ///
    /// A request opened from change `milestone_of` as a milestone keeps
    /// that link through every later version.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::TooLarge`] before allocating a number, or a storage [`Failure`].
    pub async fn create(
        &self, request: Request, digest: String, milestone_of: Option<Id>,
    ) -> Result<Entry, Failure> {
        check_size(&request)?;
        let next = self
            .bucket
            .increment("change-number".into(), 1, None)
            .await
            .map_err(|error| unavailable(&error))?;
        let id = Id::try_from(next).map_err(|_negative| Failure::Incomplete)?;
        if id == 0 {
            return Err(Failure::Incomplete);
        }
        self.save(Record {
            id,
            previous: None,
            state: State::Open,
            request,
            digest,
            milestone_of,
        })
        .await
    }

    async fn save(&self, mut record: Record) -> Result<Entry, Failure> {
        let bytes = serde_json::to_vec(&record).map_err(|_encode| Failure::Unavailable)?;
        let hash = Digest::of(&bytes);
        let name = object(record.id, hash);
        let written = self
            .blobs
            .create_container(CONTAINER.into())
            .await
            .map_err(|error| unavailable(&error))?
            .write_data(name, bytes.into(), Some(BlobCondition::Absent))
            .await
            .map_err(|err| storage(&err, Failure::Interrupted))?;
        if let Err(existing) = written
            && existing != Some(Etag::from(hash.to_string()))
        {
            return Err(Failure::Incomplete);
        }

        // publish only over the version the caller saw
        let when = record
            .previous
            .take()
            .map_or(Precondition::Absent, |version| Precondition::Matches(version.into()));
        let revision = self
            .bucket
            .set(
                format!("{PREFIX}{}", record.id),
                hash.to_string().into_bytes(),
                Lifetime::Replace(None),
                Some(when),
            )
            .await
            .map_err(|err| storage(&err, Failure::Interrupted))?
            .map_err(|_changed| Failure::Conflict)?;
        Ok(record.entry(revision.into()))
    }

    /// Reads one whole version, including a completed or abandoned request.
    ///
    /// # Errors
    ///
    /// - [`Failure::NotFound`] for an unknown number.
    /// - [`Failure::Incomplete`] for inconsistent data.
    /// - [`Failure::Denied`] if the host refuses access.
    /// - [`Failure::Unavailable`] if storage fails.
    pub async fn read(&self, id: Id) -> Result<Entry, Failure> {
        let (record, version) = self.load(id).await?;
        Ok(record.entry(version))
    }

    async fn load(&self, id: Id) -> Result<(Record, String), Failure> {
        let pointer = self
            .bucket
            .get(format!("{PREFIX}{id}"))
            .await
            .map_err(|error| unavailable(&error))?
            .ok_or(Failure::NotFound)?;
        let hash = std::str::from_utf8(&pointer.value)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(Failure::Incomplete)?;
        let blobs = self
            .blobs
            .get_container(CONTAINER.into())
            .await
            .map_err(|error| behind_pointer(&error))?;
        let bytes = blobs
            .get_data(object(id, hash), 0..u64::MAX)
            .await
            .map_err(|error| behind_pointer(&error))?
            .ok_or(Failure::Incomplete)?;
        if Digest::of(&bytes) != hash {
            return Err(Failure::Incomplete);
        }
        let record: Record =
            serde_json::from_slice(&bytes).map_err(|_decode| Failure::Incomplete)?;
        if record.id != id {
            return Err(Failure::Incomplete);
        }
        Ok((record, pointer.revision.into()))
    }

    /// Lists the changes opened from change `id` as milestones, in any state, in number order.
    ///
    /// A change that cannot be read whole is left out, so one damaged change
    /// never stops another from being read.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Denied`] if the host refuses access, or
    /// [`Failure::Unavailable`] if storage fails.
    pub async fn milestones(&self, id: Id) -> Result<Vec<Milestone>, Failure> {
        let mut milestones = Vec::new();
        for number in self.numbers().await? {
            let record = match self.load(number).await {
                Ok((record, _)) => record,
                Err(Failure::Incomplete | Failure::NotFound) => continue,
                Err(failure) => return Err(failure),
            };
            if record.milestone_of == Some(id) {
                milestones.push(Milestone {
                    id: number,
                    state: record.state,
                });
            }
        }
        Ok(milestones)
    }

    // Every change number the store holds, in order.
    async fn numbers(&self) -> Result<Vec<Id>, Failure> {
        let mut ids = self
            .bucket
            .keys()
            .await
            .map_err(|error| unavailable(&error))?
            .iter()
            .filter_map(|key| key.strip_prefix(PREFIX))
            .map(|number| number.parse::<Id>().map_err(|_invalid| Failure::Incomplete))
            .collect::<Result<Vec<_>, _>>()?;
        ids.sort_unstable();
        Ok(ids)
    }

    /// Lists open requests for one target in number order.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Invalid`] on a zero limit or invalid cursor, or the
    /// [`Failure`] from reading the store.
    pub async fn list(
        &self, target: &str, cursor: Option<&str>, limit: u32,
    ) -> Result<Page, Failure> {
        if limit == 0 {
            return Err(Failure::Invalid("page size must be positive".into()));
        }
        let after = match cursor {
            None => 0,
            Some(cursor) => cursor
                .split_once(':')
                .filter(|(name, _)| *name == target)
                .and_then(|(_, number)| number.parse::<Id>().ok())
                .ok_or_else(|| Failure::Invalid("invalid change cursor".into()))?,
        };
        let mut changes = Vec::<Summary>::new();
        for id in self.numbers().await?.into_iter().filter(|&id| id > after) {
            let (record, version) = self.load(id).await?;
            if record.request.target != target || record.state != State::Open {
                continue;
            }
            if changes.len() == limit as usize {
                let next = changes.last().map(|last| format!("{target}:{}", last.id));
                return Ok(Page { changes, next });
            }
            changes.push(Summary {
                id,
                version,
                title: record.request.title,
            });
        }
        Ok(Page { changes, next: None })
    }

    async fn observed(&self, id: Id, expected: &str) -> Result<Record, Failure> {
        let (mut record, version) = self.load(id).await?;
        if version != expected {
            return Err(Failure::Conflict);
        }
        record.previous = Some(version);
        Ok(record)
    }

    /// Replaces an open request without changing its number or target.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Conflict`] on a stale version, terminal state or changed
    /// target, [`Failure::TooLarge`] on excess size, or a storage [`Failure`].
    pub async fn update(
        &self, id: Id, expected: &str, request: Request, digest: String,
    ) -> Result<Entry, Failure> {
        let mut record = self.observed(id, expected).await?;
        if record.state != State::Open || record.request.target != request.target {
            return Err(Failure::Conflict);
        }
        check_size(&request)?;
        record.request = request;
        record.digest = digest;
        self.save(record).await
    }

    /// Closes an open request without recording a delivery.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Conflict`] on a stale or closed request, or a storage [`Failure`].
    pub async fn abandon(&self, id: Id, expected: &str) -> Result<(), Failure> {
        let mut record = self.observed(id, expected).await?;
        if record.state != State::Open {
            return Err(Failure::Conflict);
        }
        record.state = State::Abandoned;
        self.save(record).await.map(drop)
    }

    /// Records the exact delivery once.
    ///
    /// An identical retry succeeds without a write at either the version used
    /// to complete the request or the resulting version.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Conflict`] on any other version, different digest, abandonment
    /// or different delivery, or a storage [`Failure`].
    pub async fn complete(&self, built: Delivery, expected: &str) -> Result<(), Failure> {
        let (mut record, version) = self.load(built.id).await?;
        if record.digest != built.digest {
            return Err(Failure::Conflict);
        }
        match record.state {
            State::Open if version == expected => {
                record.previous = Some(version);
                record.state = State::Completed(built);
                self.save(record).await.map(drop)
            }
            State::Completed(delivery)
                if delivery == built
                    && (version == expected || record.previous.as_deref() == Some(expected)) =>
            {
                Ok(())
            }
            _ => Err(Failure::Conflict),
        }
    }
}

impl Backend for Store {
    fn conditional_update(&self) -> bool {
        true
    }

    fn create(
        &self, request: Request, digest: String, milestone_of: Option<Id>,
    ) -> Answer<'_, Entry> {
        Box::pin(self.create(request, digest, milestone_of))
    }

    fn read(&self, id: Id) -> Answer<'_, Entry> {
        Box::pin(self.read(id))
    }

    fn milestones(&self, id: Id) -> Answer<'_, Vec<Milestone>> {
        Box::pin(self.milestones(id))
    }

    fn list<'a>(
        &'a self, target: &'a str, cursor: Option<&'a str>, limit: u32,
    ) -> Answer<'a, Page> {
        Box::pin(self.list(target, cursor, limit))
    }

    fn update<'a>(
        &'a self, id: Id, expected: &'a str, request: Request, digest: String,
    ) -> Answer<'a, Entry> {
        Box::pin(self.update(id, expected, request, digest))
    }

    fn abandon<'a>(&'a self, id: Id, expected: &'a str) -> Answer<'a, ()> {
        Box::pin(self.abandon(id, expected))
    }

    fn complete<'a>(&'a self, built: Delivery, expected: &'a str) -> Answer<'a, ()> {
        Box::pin(self.complete(built, expected))
    }
}
