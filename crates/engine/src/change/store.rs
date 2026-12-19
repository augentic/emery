//! Saves checked requests and reads only complete versions through the change store.

use std::fmt::{self, Display, Formatter};

use omnia_sdk::{Error, bad_request, not_found, server_error};
pub use wit::{Delivery, Entry, Failure, Id, Page, Size, State, Summary, Version};

use super::generated::emery::change::store as wit;
use super::{Request, is_commit};

// How many open changes one page of a listing asks for.
const PAGE: u32 = 100;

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

impl Display for State {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Open => "open",
            Self::Completed(_) => "completed",
            Self::Abandoned => "abandoned",
        })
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

// The change store a run opened by name, each failure an error naming the
// store and the change. A stale write is `change-moved`, a conflict.
pub struct Named {
    store: Store,
    name: String,
}

impl Named {
    pub async fn open(name: &str) -> Result<Self, Error> {
        let store = Store::open(name.to_owned()).await.map_err(|failure| {
            server_error!("the `{name}` change store cannot be opened: {}", described(&failure))
        })?;
        Ok(Self {
            store,
            name: name.to_owned(),
        })
    }

    pub async fn read(&self, id: Id) -> Result<Entry, Error> {
        self.store.read(id).await.map_err(|failure| self.refused(failure, id, "read"))
    }

    pub async fn create(&self, request: Request) -> Result<Entry, Error> {
        let name = &self.name;
        self.store.create(request).await.map_err(|failure| match failure {
            Failure::Invalid(_) | Failure::TooLarge(_) => {
                bad_request!(
                    "the `{name}` change store refused the change: {}",
                    described(&failure)
                )
            }
            failure => {
                server_error!(
                    "the `{name}` change store cannot save the change: {}",
                    described(&failure)
                )
            }
        })
    }

    // Replaces `entry`, the version this run read, with `request`.
    pub async fn update(&self, entry: &Entry, request: Request) -> Result<Entry, Error> {
        self.store
            .update(entry.id, entry.version.clone(), request)
            .await
            .map_err(|failure| self.refused(failure, entry.id, "save"))
    }

    // Abandons `entry`, the version this run read.
    pub async fn abandon(&self, entry: &Entry) -> Result<(), Error> {
        self.store
            .abandon(entry.id, entry.version.clone())
            .await
            .map_err(|failure| self.refused(failure, entry.id, "abandon"))
    }

    // Completes `entry`, the version this run read and built, with `built`.
    pub async fn complete(&self, entry: &Entry, built: Delivery) -> Result<(), Error> {
        self.store
            .complete(built, entry.version.clone())
            .await
            .map_err(|failure| self.refused(failure, entry.id, "complete"))
    }

    // Every open change for `target`, page by page, in number order.
    pub async fn list(&self, target: &str) -> Result<Vec<Summary>, Error> {
        let name = &self.name;
        let mut changes = Vec::new();
        let mut cursor = None;
        loop {
            let page =
                self.store.list(target.to_owned(), cursor, PAGE).await.map_err(|failure| {
                    server_error!(
                        "the `{name}` change store cannot list changes: {}",
                        described(&failure)
                    )
                })?;
            changes.extend(page.changes);
            match page.next {
                Some(next) => cursor = Some(next),
                None => return Ok(changes),
            }
        }
    }

    fn refused(&self, failure: Failure, id: Id, doing: &str) -> Error {
        let name = &self.name;
        match failure {
            Failure::NotFound => not_found!("the `{name}` change store holds no change {id}"),
            Failure::Conflict => Error::conflict(
                "change-moved",
                format!(
                    "change {id} in the `{name}` change store moved after this run read it, so \
                     this run could not {doing} it; the newer version stands"
                ),
            ),
            Failure::Invalid(_) | Failure::TooLarge(_) => bad_request!(
                "the `{name}` change store refused change {id}: {}",
                described(&failure)
            ),
            failure => server_error!(
                "the `{name}` change store cannot {doing} change {id}: {}",
                described(&failure)
            ),
        }
    }
}

// Refuses `entry` unless it is open: a completed or abandoned change is
// read, never edited or built. `doing` says what the run would do.
pub fn still_open(entry: &Entry, doing: &str) -> Result<(), Error> {
    if entry.is_open() {
        return Ok(());
    }
    Err(Error::bad_request(
        "change-closed",
        format!(
            "change {} is {}, so it cannot be {doing}; open a new change instead",
            entry.id, entry.state
        ),
    ))
}

// What a change store's failure means, for a description.
fn described(failure: &Failure) -> String {
    match failure {
        Failure::Denied => "access is denied".to_owned(),
        Failure::Unavailable => "it is unavailable".to_owned(),
        Failure::NotFound => "it holds no such change".to_owned(),
        Failure::Invalid(reason) => format!("the request is invalid: {reason}"),
        Failure::Conflict => "the change moved while it was read".to_owned(),
        Failure::Incomplete => "the change cannot be read whole".to_owned(),
        Failure::Interrupted => "the write was interrupted".to_owned(),
        Failure::TooLarge(size) => {
            format!("the request is {} bytes, over the {} allowed", size.actual, size.maximum)
        }
    }
}
