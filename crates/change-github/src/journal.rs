//! Writes to one repository's issues, recorded before they are sent and cleared once settled.
//!
//! An entry outlives a run whose write may have landed, so a later run
//! settles it from the issue's history before writing again.

use std::sync::Arc;

use emery_change_host::store::Failure;
use omnia::Digest;
use omnia_wasi_keyvalue::{Bucket, Lifetime};
use serde::{Deserialize, Serialize};

use crate::history::Expected;

// One write that may not have settled.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Pending {
    // a new issue for the request with this digest, numbered above `latest`
    Create { latest: u64, digest: String },
    // an edit of `issue` over the version `expected`, leaving the body with
    // the digest `body`
    Edit { issue: u64, expected: String, body: String, doing: Expected },
}

// The journal of one repository's writes, in the host's key-value bucket.
pub struct Journal {
    bucket: Arc<dyn Bucket>,
    prefix: String,
}

impl Journal {
    // The journal of the repository with GitHub's ID `repository`.
    pub fn new(bucket: Arc<dyn Bucket>, repository: &str) -> Self {
        Self {
            bucket,
            prefix: format!("github.{repository}."),
        }
    }

    // Records `pending`, answering the key that clears it.
    pub async fn record(&self, pending: &Pending) -> Result<String, Failure> {
        let bytes = serde_json::to_vec(pending).map_err(|_encode| Failure::Unavailable)?;
        let key = format!("{}{}", self.prefix, Digest::of(&bytes).to_string().replace(':', "-"));
        self.bucket
            .set(key.clone(), bytes, Lifetime::Replace(None), None)
            .await
            .map_err(|_storage| Failure::Unavailable)?
            .map_err(|_absent| Failure::Unavailable)?;
        Ok(key)
    }

    pub async fn clear(&self, key: &str) -> Result<(), Failure> {
        self.bucket
            .delete(key.to_owned(), None)
            .await
            .map_err(|_storage| Failure::Unavailable)?
            .map_err(|_absent| Failure::Unavailable)
    }

    // Every write recorded and not cleared, by key.
    pub async fn pending(&self) -> Result<Vec<(String, Pending)>, Failure> {
        let keys = self.bucket.keys().await.map_err(|_storage| Failure::Unavailable)?;
        let mut pending = Vec::new();
        for key in keys.into_iter().filter(|key| key.starts_with(&self.prefix)) {
            let Some(entry) =
                self.bucket.get(key.clone()).await.map_err(|_storage| Failure::Unavailable)?
            else {
                continue;
            };
            let write =
                serde_json::from_slice(&entry.value).map_err(|_decode| Failure::Incomplete)?;
            pending.push((key, write));
        }
        Ok(pending)
    }
}
