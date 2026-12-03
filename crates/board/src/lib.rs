//! Host-side service for the `emery:board` capability.
//!
//! Links [`Board`] into the runtime linker and dispatches `emery:board/cards`
//! calls to a [`BoardClient`] backend.

#![cfg(not(target_arch = "wasm32"))]

mod bindings;

use std::fmt::{self, Debug};

pub use omnia_core::FutureResult;
use omnia_core::{Host, HostCtx, Provides, StoreCtx};
use wasmtime::component::Linker;

/// Host-side service for `emery:board`.
#[derive(Clone, Copy, Debug, Default, HostCtx)]
#[host_ctx(client = BoardClient)]
pub struct Board;

impl<B: Provides<Self>> Host<B> for Board {
    fn add_to_linker(linker: &mut Linker<StoreCtx<B>>) -> anyhow::Result<()> {
        bindings::add_to_linker(linker)
    }
}

/// Target repository and project board for a [`BoardClient`] call.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BoardRef {
    /// Repository in `owner/name` form.
    pub repository: String,
    /// Project in `owner/number` form.
    pub project: String,
}

impl BoardRef {
    /// Creates a reference to `repository` and `project`.
    #[must_use]
    pub fn new(repository: impl Into<String>, project: impl Into<String>) -> Self {
        Self {
            repository: repository.into(),
            project: project.into(),
        }
    }
}

/// Issue and its project-board state as returned by [`BoardClient`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    /// Issue number in the repository.
    pub number: u32,
    /// Issue title.
    pub title: String,
    /// Issue body text.
    pub body: String,
    /// Whether the issue is open.
    pub open: bool,
    /// Column name on the project, or [`None`] when the issue has no card.
    pub column: Option<String>,
    /// Whether the project card is archived.
    pub archived: bool,
    /// Value of the card's `Emery part` field.
    pub key: Option<String>,
    /// Value of the card's `Emery revision` field.
    pub revision: Option<String>,
}

/// Failure cases classified by a [`BoardClient`] backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Missing or rejected credentials.
    Credential(String),
    /// Required custom field missing on the project, carrying the field's name.
    FieldRequired(String),
    /// Requested repository, project, issue, or column option was not found.
    NotFound(String),
    /// Remote board service did not answer or exhausted its rate limit.
    Unavailable(String),
    /// Unclassified backend failure.
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Credential(detail) => write!(f, "credential: {detail}"),
            Self::FieldRequired(field) => write!(f, "missing required project field `{field}`"),
            Self::NotFound(detail) => write!(f, "not found: {detail}"),
            Self::Unavailable(detail) => write!(f, "unavailable: {detail}"),
            Self::Other(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for Error {}

impl From<anyhow::Error> for Error {
    fn from(error: anyhow::Error) -> Self {
        error.downcast::<Self>().unwrap_or_else(|error| Self::Other(format!("{error:#}")))
    }
}

/// Service contract for `emery:board` backends.
///
/// A backend classifies a failure by returning [`Error`] inside its
/// [`anyhow::Error`]. Any other error reaches the guest as [`Error::Other`]
/// with its full context chain.
pub trait BoardClient: Debug + Send + Sync + 'static {
    /// Every issue carrying `label` on `at`, paired with its card state on the project.
    fn find(&self, at: BoardRef, label: String) -> FutureResult<Vec<Card>>;

    /// Create an open issue on `at` with `title`, `body`, and `label`.
    fn create(
        &self, at: BoardRef, title: String, body: String, label: String,
    ) -> FutureResult<Card>;

    /// Add issue `number` to `at`'s project in `column` and set `key` and `revision`.
    fn place(
        &self, at: BoardRef, number: u32, column: String, key: String, revision: String,
    ) -> FutureResult<()>;

    /// Replace issue `number`'s `title` and `body` on `at`.
    fn rewrite(&self, at: BoardRef, number: u32, title: String, body: String) -> FutureResult<()>;

    /// Update `key` and `revision` on issue `number`'s card on `at`.
    ///
    /// Passing [`None`] for `key` clears the part field.
    fn stamp(
        &self, at: BoardRef, number: u32, key: Option<String>, revision: String,
    ) -> FutureResult<()>;

    /// Post a comment with `body` on issue `number` on `at`.
    fn comment(&self, at: BoardRef, number: u32, body: String) -> FutureResult<()>;

    /// Close issue `number` on `at`.
    fn close(&self, at: BoardRef, number: u32) -> FutureResult<()>;

    /// Archive issue `number`'s card on `at`'s project.
    fn archive(&self, at: BoardRef, number: u32) -> FutureResult<()>;
}
