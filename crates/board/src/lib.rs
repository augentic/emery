//! Host-side service for the `emery:board` capability.
//!
//! Links [`Board`] into the runtime linker and dispatches `emery:board/cards`
//! calls to a [`BoardClient`] backend.

#![cfg(not(target_arch = "wasm32"))]

mod generated {
    #![allow(
        missing_docs,
        clippy::pedantic,
        clippy::nursery,
        reason = "wasmtime bindgen output is not hand-maintained"
    )]

    wasmtime::component::bindgen!({
        world: "imports",
        path: "wit",
        imports: {
            default: store | tracing | trappable,
        },
    });
}

use std::fmt::{self, Debug};

pub use omnia_core::FutureResult;
use omnia_core::{Host, HostCtx, HostView, Provides, StoreCtx};
use wasmtime::component::{Accessor, Linker};

use self::generated::emery::board::cards;

/// Host-side service for `emery:board`.
#[derive(Debug, HostCtx)]
#[host_ctx(client = BoardClient)]
pub struct Board;

impl<B: Provides<Self>> Host<B> for Board {
    fn add_to_linker(linker: &mut Linker<StoreCtx<B>>) -> anyhow::Result<()> {
        Ok(cards::add_to_linker::<_, Self>(linker, StoreCtx::view::<Self>)?)
    }
}

/// Target repository and project board for a [`BoardClient`] call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardRef {
    /// Repository in `owner/name` form.
    pub repository: String,
    /// Project in `owner/number` form.
    pub project: String,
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
    /// Status column on the project, or `None` when the issue has no card on the project.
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
    /// Repository, project, issue, or status option was not found.
    NotFound(String),
    /// Remote board service did not answer or exhausted its rate limit.
    Unavailable(String),
    /// Unclassified backend failure.
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Credential(detail)
            | Self::NotFound(detail)
            | Self::Unavailable(detail)
            | Self::Other(detail) => f.write_str(detail),
            Self::FieldRequired(field) => write!(f, "missing required project field `{field}`"),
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
/// A backend classifies failures by returning [`Error`] inside its `anyhow`
/// error; any other error reaches the guest as [`Error::Other`] with its full
/// context chain.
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

    /// Set or clear `key` and set `revision` on issue `number`'s project card on `at`.
    fn stamp(
        &self, at: BoardRef, number: u32, key: Option<String>, revision: String,
    ) -> FutureResult<()>;

    /// Post a comment with `body` on issue `number` on `at`.
    fn comment(&self, at: BoardRef, number: u32, body: String) -> FutureResult<()>;

    /// Close issue `number` on `at` as not planned.
    fn close(&self, at: BoardRef, number: u32) -> FutureResult<()>;

    /// Archive issue `number`'s card on `at`'s project.
    fn archive(&self, at: BoardRef, number: u32) -> FutureResult<()>;
}

impl cards::Host for HostView<'_, dyn BoardClient> {}

impl<T> cards::HostWithStore<T> for Board {
    async fn find(
        accessor: &Accessor<T, Self>, at: cards::Board, label: String,
    ) -> wasmtime::Result<Result<Vec<cards::Card>, cards::Error>> {
        let at = BoardRef::from(at);
        let fut = accessor.with(|mut store| store.get().client.find(at, label));
        Ok(fut
            .await
            .map(|list| list.into_iter().map(cards::Card::from).collect())
            .map_err(into_wit_error))
    }

    async fn create(
        accessor: &Accessor<T, Self>, at: cards::Board, title: String, body: String, label: String,
    ) -> wasmtime::Result<Result<cards::Card, cards::Error>> {
        let at = BoardRef::from(at);
        let fut = accessor.with(|mut store| store.get().client.create(at, title, body, label));
        Ok(fut.await.map(cards::Card::from).map_err(into_wit_error))
    }

    async fn place(
        accessor: &Accessor<T, Self>, at: cards::Board, number: u32, column: String, key: String,
        revision: String,
    ) -> wasmtime::Result<Result<(), cards::Error>> {
        let at = BoardRef::from(at);
        let fut =
            accessor.with(|mut store| store.get().client.place(at, number, column, key, revision));
        Ok(fut.await.map_err(into_wit_error))
    }

    async fn rewrite(
        accessor: &Accessor<T, Self>, at: cards::Board, number: u32, title: String, body: String,
    ) -> wasmtime::Result<Result<(), cards::Error>> {
        let at = BoardRef::from(at);
        let fut = accessor.with(|mut store| store.get().client.rewrite(at, number, title, body));
        Ok(fut.await.map_err(into_wit_error))
    }

    async fn stamp(
        accessor: &Accessor<T, Self>, at: cards::Board, number: u32, key: Option<String>,
        revision: String,
    ) -> wasmtime::Result<Result<(), cards::Error>> {
        let at = BoardRef::from(at);
        let fut = accessor.with(|mut store| store.get().client.stamp(at, number, key, revision));
        Ok(fut.await.map_err(into_wit_error))
    }

    async fn comment(
        accessor: &Accessor<T, Self>, at: cards::Board, number: u32, body: String,
    ) -> wasmtime::Result<Result<(), cards::Error>> {
        let at = BoardRef::from(at);
        let fut = accessor.with(|mut store| store.get().client.comment(at, number, body));
        Ok(fut.await.map_err(into_wit_error))
    }

    async fn close(
        accessor: &Accessor<T, Self>, at: cards::Board, number: u32,
    ) -> wasmtime::Result<Result<(), cards::Error>> {
        let at = BoardRef::from(at);
        let fut = accessor.with(|mut store| store.get().client.close(at, number));
        Ok(fut.await.map_err(into_wit_error))
    }

    async fn archive(
        accessor: &Accessor<T, Self>, at: cards::Board, number: u32,
    ) -> wasmtime::Result<Result<(), cards::Error>> {
        let at = BoardRef::from(at);
        let fut = accessor.with(|mut store| store.get().client.archive(at, number));
        Ok(fut.await.map_err(into_wit_error))
    }
}

fn into_wit_error(error: anyhow::Error) -> cards::Error {
    Error::from(error).into()
}

impl From<cards::Board> for BoardRef {
    fn from(board: cards::Board) -> Self {
        Self {
            repository: board.repository,
            project: board.project,
        }
    }
}

impl From<Card> for cards::Card {
    fn from(card: Card) -> Self {
        Self {
            number: card.number,
            title: card.title,
            body: card.body,
            open: card.open,
            column: card.column,
            archived: card.archived,
            key: card.key,
            revision: card.revision,
        }
    }
}

impl From<Error> for cards::Error {
    fn from(error: Error) -> Self {
        match error {
            Error::Credential(detail) => Self::Credential(detail),
            Error::FieldRequired(field) => Self::FieldRequired(field),
            Error::NotFound(detail) => Self::NotFound(detail),
            Error::Unavailable(detail) => Self::Unavailable(detail),
            Error::Other(detail) => Self::Other(detail),
        }
    }
}
