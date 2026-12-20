//! Native host bindings of `emery:change`, shared by every change store backend.
//!
//! Each backend implements [`Backend`]. The host hands the engine guest a
//! [`Handle`] over one, so the guest sees one store resource whatever serves
//! it.

#![cfg(not(target_arch = "wasm32"))]

mod bindings {
    #![allow(missing_docs, reason = "generated bindings include undocumented helpers")]

    omnia::wasmtime::component::bindgen!({
        path: ["../../wit/spec", "../../wit/change"],
        world: "emery:change/imports",
        wasmtime_crate: ::omnia::wasmtime,
        with: { "emery:change/store.store": super::Handle },
        additional_derives: [serde::Serialize, serde::Deserialize, PartialEq, Eq],
    });
}

use std::sync::Arc;

pub use bindings::emery::change::store;
pub use bindings::emery::spec::types as spec;
use omnia::futures::future::BoxFuture;
use store::{Delivery, Entry, Failure, Id, Page, Request};

/// What a store answers, once its operation finishes.
pub type Answer<'a, T> = BoxFuture<'a, Result<T, Failure>>;

/// The operations of one opened change store, as `emery:change/store` declares them.
///
/// The host checks nothing on a backend's behalf: each operation keeps the
/// rules its WIT docs state.
pub trait Backend: Send + Sync {
    /// Saves `request` under a new number.
    fn create(&self, request: Request, digest: String) -> Answer<'_, Entry>;

    /// Reads one whole version.
    fn read(&self, id: Id) -> Answer<'_, Entry>;

    /// Lists open requests for `target` in number order, after `cursor`.
    fn list<'a>(&'a self, target: &'a str, cursor: Option<&'a str>, limit: u32)
    -> Answer<'a, Page>;

    /// Replaces an open request at the `expected` version.
    fn update<'a>(
        &'a self, id: Id, expected: &'a str, request: Request, digest: String,
    ) -> Answer<'a, Entry>;

    /// Abandons an open request at the `expected` version.
    fn abandon<'a>(&'a self, id: Id, expected: &'a str) -> Answer<'a, ()>;

    /// Completes a request at the `expected` version with its delivery.
    fn complete<'a>(&'a self, built: Delivery, expected: &'a str) -> Answer<'a, ()>;
}

/// One opened change store, whatever [`Backend`] serves it.
#[derive(Clone)]
pub struct Handle(Arc<dyn Backend>);

impl Handle {
    /// Wraps an opened backend.
    pub fn new(backend: impl Backend + 'static) -> Self {
        Self(Arc::new(backend))
    }

    /// The backend that serves this store.
    #[must_use]
    pub fn backend(&self) -> &dyn Backend {
        &*self.0
    }
}
