//! Saves checked requests and reads only complete versions through the change store.

use std::fmt::{self, Display, Formatter};

use omnia_sdk::{Error, bad_request, not_found, server_error};
pub use wit::{
    Access, Delivery, Destination, Entry, Event, Failure, Id, Intervening, Milestone, Page, Size,
    State, Summary, Unit, Version, Visibility,
};

use super::generated::emery::change::store as wit;
use super::{Request, is_commit};

// How many open changes one page of a listing asks for.
const PAGE: u32 = 100;

/// A change store opened by name for one run.
pub struct Store(wit::Store);

/// The change store a run names, and where a remote one writes.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct StoreRef {
    /// The store's name, such as `local` or `github`.
    pub name: String,
    /// A remote store's destination, such as `owner/repository`; `None` for the local store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// The operator's confirmation of a remote destination, for a run that writes there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<String>,
}

impl StoreRef {
    /// The local store, which takes no destination or confirmation.
    #[must_use]
    pub fn local() -> Self {
        Self {
            name: "local".to_owned(),
            repository: None,
            confirmation: None,
        }
    }
}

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
    /// A remote store takes its `destination`; with [`Access::Edit`] or
    /// [`Access::Deliver`], it writes only there, and only when the
    /// confirmation names it as the host resolved it.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Denied`] or [`Failure::Unavailable`] if the host cannot open it,
    /// [`Failure::Invalid`] if the store refuses the destination or access, or
    /// [`Failure::Unconfirmed`] for an unconfirmed remote destination.
    pub async fn open(
        name: String, destination: Option<String>, access: Access,
    ) -> Result<Self, Failure> {
        wit::open(name, destination, access).await.map(Self)
    }

    /// Saves a new request under its own number, opened from change `milestone_of` when one is named.
    ///
    /// # Errors
    ///
    /// Returns [`Failure::Invalid`] for a rejected request or a link the
    /// store does not keep, or the store's [`Failure`].
    pub async fn create(
        &self, request: Request, milestone_of: Option<Id>,
    ) -> Result<Entry, Failure> {
        let digest = checked_digest(&request)?;
        self.0.create(request, digest, milestone_of).await?.checked()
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

    /// Lists the changes opened from change `id` as milestones, in any state, in number order.
    ///
    /// # Errors
    ///
    /// Returns the store's [`Failure`].
    pub async fn milestones(&self, id: Id) -> Result<Vec<Milestone>, Failure> {
        self.0.milestones(id).await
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
    confirmation: Option<String>,
}

impl Named {
    // Opens the store `store` names for `access`.
    pub async fn open(store: &StoreRef, access: Access) -> Result<Self, Error> {
        let StoreRef {
            name,
            repository,
            confirmation,
        } = store;
        let opened = Store::open(name.clone(), repository.clone(), access).await;
        let store = opened.map_err(|failure| match failure {
            Failure::Unconfirmed(destination) => {
                unconfirmed(name, &destination, confirmation.as_deref())
            }
            Failure::Invalid(reason) => {
                bad_request!("the `{name}` change store refused to open: {reason}")
            }
            failure => {
                server_error!("the `{name}` change store cannot be opened: {}", described(&failure))
            }
        })?;
        Ok(Self {
            store,
            name: name.clone(),
            confirmation: confirmation.clone(),
        })
    }

    pub fn require_conditional_update(&self) -> Result<(), Error> {
        if !self.store.0.conditional_update() {
            return Err(Error::bad_request(
                "change-reconcile-unsupported",
                format!(
                    "the `{}` change store cannot prevent an overwrite during reconciliation",
                    self.name
                ),
            ));
        }
        Ok(())
    }

    pub async fn read(&self, id: Id) -> Result<Entry, Error> {
        self.store.read(id).await.map_err(|failure| self.refused(failure, id, "read"))
    }

    // Saves `request` as a new change, a milestone of change `milestone_of`
    // when one is named.
    pub async fn create(&self, request: Request, milestone_of: Option<Id>) -> Result<Entry, Error> {
        let name = &self.name;
        self.store.create(request, milestone_of).await.map_err(|failure| match failure {
            Failure::Invalid(reason) if let Some(of) = milestone_of => {
                bad_request!(
                    "the `{name}` change store cannot open a milestone of change {of}: {reason}"
                )
            }
            Failure::Invalid(_) | Failure::TooLarge(_) => {
                bad_request!(
                    "the `{name}` change store refused the change: {}",
                    described(&failure)
                )
            }
            Failure::Unconfirmed(destination) => {
                unconfirmed(name, &destination, self.confirmation.as_deref())
            }
            Failure::Uncertain(id) => uncertain(name, id),
            Failure::Overwritten(over) => overwritten(name, &over),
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

    // The changes opened from change `id` as milestones, in number order.
    pub async fn milestones(&self, id: Id) -> Result<Vec<Milestone>, Error> {
        self.store
            .milestones(id)
            .await
            .map_err(|failure| self.refused(failure, id, "list the milestones of"))
    }

    // Each completed change opened from change `id` as a milestone, or from
    // one of its milestones in any state, read whole, in number order.
    pub async fn completed_milestones(&self, id: Id) -> Result<Vec<Entry>, Error> {
        let (mut pending, mut completed) = (vec![id], Vec::new());
        while let Some(parent) = pending.pop() {
            for milestone in self.milestones(parent).await? {
                pending.push(milestone.id);
                if matches!(milestone.state, State::Completed(_)) {
                    completed.push(self.read(milestone.id).await?);
                }
            }
        }
        completed.sort_by_key(|entry| entry.id);
        Ok(completed)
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
            Failure::Unconfirmed(destination) => {
                unconfirmed(name, &destination, self.confirmation.as_deref())
            }
            Failure::Uncertain(id) => uncertain(name, id),
            Failure::Overwritten(over) => overwritten(name, &over),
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
            let unit = match size.unit {
                Unit::Bytes => "bytes",
                Unit::Characters => "characters",
            };
            format!("the request is {} {unit}, over the {} allowed", size.actual, size.maximum)
        }
        Failure::Unconfirmed(destination) => {
            format!("writing to `{}` is not confirmed", destination.name)
        }
        Failure::Uncertain(_) => "a write may have landed".to_owned(),
        Failure::Overwritten(over) => {
            format!("the write of change {} landed over {}", over.change, event(over.event))
        }
    }
}

// Refuses writing to `destination` until the operator confirms it.
fn unconfirmed(name: &str, destination: &Destination, given: Option<&str>) -> Error {
    let visibility = match destination.visibility {
        Visibility::Public => "public",
        Visibility::Internal => "internal",
        Visibility::Private => "private",
    };
    let asked = given.map_or_else(String::new, |given| {
        format!(" The confirmation `{given}` does not name it as it stands now.")
    });
    Error::bad_request(
        "destination-unconfirmed",
        format!(
            "the `{name}` change store writes to `{}`, a {visibility} repository, which this run \
             has not confirmed.{asked} Once you have checked who can see it, confirm it as \
             `{}`",
            destination.name, destination.confirmation
        ),
    )
}

// A write the store cannot show landed or not: of change `id`, or of a new
// change when none is named. It may be an earlier run's, settled first.
fn uncertain(name: &str, id: Option<Id>) -> Error {
    let message = id.map_or_else(
        || {
            format!(
                "the `{name}` change store cannot tell whether a new change was saved; list the \
                 target's changes before trying again"
            )
        },
        |id| {
            format!(
                "the `{name}` change store cannot tell whether a write of change {id} landed; \
                 read it before writing again"
            )
        },
    );
    Error::server_error(UNCERTAIN, message)
}

// The code of a write the store cannot show landed or not.
pub const UNCERTAIN: &str = "change-uncertain";

// The code of a write that landed over another hand's event.
pub const OVERWRITTEN: &str = "change-overwritten";

// A write that landed over another hand's event, named.
fn overwritten(name: &str, over: &Intervening) -> Error {
    let kept = if over.kept {
        "the store's history still holds what it replaced"
    } else {
        "what it replaced is no longer in the store's history"
    };
    Error::conflict(
        OVERWRITTEN,
        format!(
            "change {} in the `{name}` change store was saved over {} by `{}` at {}; {kept}",
            over.change,
            event(over.event),
            over.actor,
            over.at
        ),
    )
}

const fn event(event: Event) -> &'static str {
    match event {
        Event::Edited => "an edit",
        Event::Closed => "a close",
        Event::Reopened => "a reopen",
        Event::Renamed => "a rename",
    }
}
