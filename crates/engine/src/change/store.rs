//! Saves checked requests and reads only complete versions through the change store.

pub use wit::{Delivery, Entry, Failure, Id, Page, Size, State, Summary, Version};

use super::generated::emery::change::store as wit;
use super::{Request, is_commit};

/// A change store opened by name for one run.
pub struct Store(wit::Store);

fn checked_digest(request: &Request) -> Result<String, Failure> {
    request.check().map_err(|reason| Failure::Invalid(reason.to_string()))?;
    request.digest().map_err(|_encode| Failure::Unavailable)
}

impl Entry {
    fn checked(self) -> Result<Self, Failure> {
        if self.id == 0 || checked_digest(&self.request).as_ref() != Ok(&self.digest) {
            return Err(Failure::Incomplete);
        }
        if let State::Completed(built) = &self.state
            && (built.id != self.id || built.digest != self.digest || !built.valid())
        {
            return Err(Failure::Incomplete);
        }
        Ok(self)
    }

    /// Whether this version may be edited or considered for a new build.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self.state, State::Open)
    }
}

impl Delivery {
    fn valid(&self) -> bool {
        self.proposal.len() == 64 && is_commit(&self.proposal) && is_commit(&self.commit)
    }
}

impl Store {
    /// Opens only the named store, without falling back to another.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Denied`] or [`Failure::Unavailable`] if the host cannot open it.
    pub async fn open(name: String) -> Result<Self, Failure> {
        wit::open(name).await.map(Self)
    }

    /// Saves a new request under its own number.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Invalid`] for a rejected request or the store's [`Failure`].
    pub async fn create(&self, request: Request) -> Result<Entry, Failure> {
        let digest = checked_digest(&request)?;
        self.0.create(request, digest).await?.checked()
    }

    /// Reads a complete request, including one already delivered or abandoned.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Incomplete`] on a failed check or digest mismatch, or
    /// the store's [`Failure`].
    pub async fn read(&self, id: Id) -> Result<Entry, Failure> {
        self.0.read(id).await?.checked()
    }

    /// Lists open requests for one target, starting after the preceding page's cursor.
    ///
    /// # Errors
    ///
    /// Returns the store's [`Failure`] for an invalid cursor, limit or failed read.
    pub async fn list(
        &self, target: String, cursor: Option<String>, limit: u32,
    ) -> Result<Page, Failure> {
        self.0.list(target, cursor, limit).await
    }

    /// Replaces an open request at the observed version.
    ///
    /// # Errors
    ///
    /// As [`Self::create`], or [`Failure::Conflict`] for a stale or closed request.
    pub async fn update(
        &self, id: Id, expected: Version, request: Request,
    ) -> Result<Entry, Failure> {
        let digest = checked_digest(&request)?;
        self.0.update(id, expected, request, digest).await?.checked()
    }

    /// Abandons the observed version without recording a delivery.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Conflict`] for a stale or closed request or the store's [`Failure`].
    pub async fn abandon(&self, id: Id, expected: Version) -> Result<(), Failure> {
        self.0.abandon(id, expected).await
    }

    /// Completes the observed version with its exact delivery.
    ///
    /// An identical retry accepts the version immediately before or after completion.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Invalid`] for a malformed proposal or commit ID,
    /// [`Failure::Conflict`] on a mismatch or abandonment, or the store's [`Failure`].
    pub async fn complete(&self, built: Delivery, expected: Version) -> Result<(), Failure> {
        if !built.valid() {
            return Err(Failure::Invalid("invalid proposal or commit ID".into()));
        }
        self.0.complete(built, expected).await
    }
}
