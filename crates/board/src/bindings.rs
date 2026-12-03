//! Wasmtime component bindings and store dispatch for `emery:board`.

use std::future::Future;

use omnia_core::{FutureResult, HostView, Provides, StoreCtx};
use wasmtime::component::{Accessor, Linker};

mod generated {
    wasmtime::component::bindgen!({
        world: "imports",
        path: "wit",
        imports: {
            default: store | tracing | trappable,
        },
    });
}

use self::generated::emery::board::cards as wit;
use crate::{Board, BoardClient, BoardRef, Card, Error};

type HostResult<T = ()> = wasmtime::Result<Result<T, wit::Error>>;

pub fn add_to_linker<B: Provides<Board>>(linker: &mut Linker<StoreCtx<B>>) -> anyhow::Result<()> {
    Ok(wit::add_to_linker::<_, Board>(linker, StoreCtx::view::<Board>)?)
}

// Release the store borrow before awaiting the backend future.
fn call<T, R, F>(
    accessor: &Accessor<T, Board>, op: F,
) -> impl Future<Output = Result<R, wit::Error>> + use<T, R, F>
where
    F: FnOnce(&dyn BoardClient) -> FutureResult<R>,
{
    let future = accessor.with(|mut store| op(store.get().client));
    async move { future.await.map_err(|error| Error::from(error).into()) }
}

impl wit::Host for HostView<'_, dyn BoardClient> {}

impl<T> wit::HostWithStore<T> for Board {
    async fn find(
        accessor: &Accessor<T, Self>, at: wit::Board, label: String,
    ) -> HostResult<Vec<wit::Card>> {
        let found = call(accessor, |client| client.find(at.into(), label)).await;
        Ok(found.map(|cards| cards.into_iter().map(wit::Card::from).collect()))
    }

    async fn create(
        accessor: &Accessor<T, Self>, at: wit::Board, title: String, body: String, label: String,
    ) -> HostResult<wit::Card> {
        let created = call(accessor, |client| client.create(at.into(), title, body, label)).await;
        Ok(created.map(wit::Card::from))
    }

    async fn place(
        accessor: &Accessor<T, Self>, at: wit::Board, number: u32, column: String, key: String,
        revision: String,
    ) -> HostResult {
        Ok(call(accessor, |client| client.place(at.into(), number, column, key, revision)).await)
    }

    async fn rewrite(
        accessor: &Accessor<T, Self>, at: wit::Board, number: u32, title: String, body: String,
    ) -> HostResult {
        Ok(call(accessor, |client| client.rewrite(at.into(), number, title, body)).await)
    }

    async fn stamp(
        accessor: &Accessor<T, Self>, at: wit::Board, number: u32, key: Option<String>,
        revision: String,
    ) -> HostResult {
        Ok(call(accessor, |client| client.stamp(at.into(), number, key, revision)).await)
    }

    async fn comment(
        accessor: &Accessor<T, Self>, at: wit::Board, number: u32, body: String,
    ) -> HostResult {
        Ok(call(accessor, |client| client.comment(at.into(), number, body)).await)
    }

    async fn close(accessor: &Accessor<T, Self>, at: wit::Board, number: u32) -> HostResult {
        Ok(call(accessor, |client| client.close(at.into(), number)).await)
    }

    async fn archive(accessor: &Accessor<T, Self>, at: wit::Board, number: u32) -> HostResult {
        Ok(call(accessor, |client| client.archive(at.into(), number)).await)
    }
}

impl From<wit::Board> for BoardRef {
    fn from(board: wit::Board) -> Self {
        Self {
            repository: board.repository,
            project: board.project,
        }
    }
}

impl From<Card> for wit::Card {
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

impl From<Error> for wit::Error {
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
