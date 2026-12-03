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

/// GitHub Issues and Projects v2 backend implementing [`BoardClient`].
#[derive(Clone)]
pub struct GitHub {
    api: String,
    token: Option<String>,
}

impl fmt::Debug for GitHub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHub")
            .field("api", &self.api)
            .field("has_token", &self.token.is_some())
            .finish_non_exhaustive()
    }
}

impl Connect for GitHub {
    type ConnectOptions = ConnectOptions;

    #[instrument(name = "GitHub::connect")]
    async fn connect_with(options: Self::ConnectOptions) -> anyhow::Result<Self> {
        Ok(Self {
            api: options.api,
            token: options.token.and_then(non_empty),
        })
    }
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

/// Connection options for the [`GitHub`] backend.
#[derive(Clone, PartialEq, Eq, FromEnv)]
#[env(crate = omnia)]
pub struct ConnectOptions {
    /// Token for GitHub API requests (`GITHUB_TOKEN`), optional at start-up.
    #[env(from = "GITHUB_TOKEN")]
    pub token: Option<String>,
    /// Base URL of the GitHub API.
    #[env(default = "https://api.github.com")]
    pub api: String,
}

impl ConnectOptions {
    /// Creates options targeting `https://api.github.com` with no token.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the GitHub API token, treating an empty string as unset.
    #[must_use]
    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = non_empty(token.into());
        self
    }

    /// Overrides the base URL of the GitHub API.
    #[must_use]
    pub fn with_api(mut self, api: impl Into<String>) -> Self {
        self.api = api.into();
        self
    }

    fn has_token(&self) -> bool {
        self.token.as_deref().is_some_and(|token| !token.is_empty())
    }
}

impl fmt::Debug for ConnectOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectOptions")
            .field("api", &self.api)
            .field("has_token", &self.has_token())
            .finish_non_exhaustive()
    }
}

fn non_empty(value: String) -> Option<String> {
    (!value.is_empty()).then_some(value)
}

fn not_built<T: Send + 'static>() -> FutureResult<T> {
    let error = Error::Other(String::from("the GitHub backend is not built"));
    futures::future::ready(Err(error.into())).boxed()
}
