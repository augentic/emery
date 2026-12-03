//! GitHub Issues and Projects v2 backend for the `emery:board` capability.
//!
//! Connects [`GitHub`] from [`ConnectOptions`] at runtime start-up and serves
//! [`BoardClient`] requests against the GitHub API.

#![cfg(not(target_arch = "wasm32"))]

use std::fmt;

use emery_board::{BoardClient, BoardRef, Card, Error, FutureResult};
use futures::FutureExt as _;
use omnia::{Connect, FromEnv};
use tracing::instrument;

/// Connection options for the [`GitHub`] backend.
#[derive(Clone, FromEnv)]
#[env(crate = omnia)]
pub struct ConnectOptions {
    /// Token for GitHub API requests (`GITHUB_TOKEN`), optional at start-up.
    #[env(from = "GITHUB_TOKEN")]
    pub token: Option<String>,
    /// Base URL of the GitHub API.
    #[env(default = "https://api.github.com")]
    pub api: String,
}

impl fmt::Debug for ConnectOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectOptions")
            .field("api", &self.api)
            .field("authenticated", &self.token.iter().any(|token| !token.is_empty()))
            .finish_non_exhaustive()
    }
}

/// GitHub backend implementing [`BoardClient`].
#[derive(Clone)]
pub struct GitHub {
    options: ConnectOptions,
}

impl fmt::Debug for GitHub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHub")
            .field("api", &self.options.api)
            .field("authenticated", &self.options.token.is_some())
            .finish_non_exhaustive()
    }
}

impl Connect for GitHub {
    type ConnectOptions = ConnectOptions;

    #[instrument(name = "GitHub::connect", skip(options))]
    async fn connect_with(mut options: Self::ConnectOptions) -> anyhow::Result<Self> {
        options.token = options.token.filter(|token| !token.is_empty());
        Ok(Self { options })
    }
}

fn not_built<T: Send + 'static>() -> FutureResult<T> {
    futures::future::ready(Err(Error::Other("the GitHub backend is not built".into()).into()))
        .boxed()
}

impl BoardClient for GitHub {
    fn find(&self, _at: BoardRef, _label: String) -> FutureResult<Vec<Card>> {
        not_built()
    }

    fn create(
        &self, _at: BoardRef, _title: String, _body: String, _label: String,
    ) -> FutureResult<Card> {
        not_built()
    }

    fn place(
        &self, _at: BoardRef, _number: u32, _column: String, _key: String, _revision: String,
    ) -> FutureResult<()> {
        not_built()
    }

    fn rewrite(
        &self, _at: BoardRef, _number: u32, _title: String, _body: String,
    ) -> FutureResult<()> {
        not_built()
    }

    fn stamp(
        &self, _at: BoardRef, _number: u32, _key: Option<String>, _revision: String,
    ) -> FutureResult<()> {
        not_built()
    }

    fn comment(&self, _at: BoardRef, _number: u32, _body: String) -> FutureResult<()> {
        not_built()
    }

    fn close(&self, _at: BoardRef, _number: u32) -> FutureResult<()> {
        not_built()
    }

    fn archive(&self, _at: BoardRef, _number: u32) -> FutureResult<()> {
        not_built()
    }
}
