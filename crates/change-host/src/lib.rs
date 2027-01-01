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
use bindings::emery::change::types::{Citation, WorkItem};
pub use bindings::emery::spec::types as spec;
use omnia::futures::future::BoxFuture;
use serde::{Deserialize, Deserializer};
use store::{Delivery, Entry, Failure, Id, Milestone, Page, Request};

// Wasmtime's generated derives ignore unknown fields. Serde's remote
// derives check both records against the bindings without a second copy.
#[derive(Deserialize)]
#[serde(remote = "WorkItem", deny_unknown_fields)]
struct StoredItem {
    id: String,
    title: String,
    description: String,
    records: Vec<String>,
}

fn items<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<WorkItem>, D::Error> {
    #[derive(Deserialize)]
    struct Item(#[serde(deserialize_with = "StoredItem::deserialize")] WorkItem);

    let items = Vec::<Item>::deserialize(input)?;
    Ok(items.into_iter().map(|item| item.0).collect())
}

/// Decodes a stored [`Request`], refusing unknown request and work item fields.
#[derive(Deserialize)]
#[serde(remote = "Request", deny_unknown_fields)]
pub struct StoredRequest {
    target: String,
    authored_at: String,
    title: String,
    intent: String,
    base: spec::Specification,
    proposed: spec::Specification,
    #[serde(deserialize_with = "items")]
    work_items: Vec<WorkItem>,
    citations: Vec<Citation>,
}

/// What a store answers, once its operation finishes.
pub type Answer<'a, T> = BoxFuture<'a, Result<T, Failure>>;

/// The operations of one opened change store, as `emery:change/store` declares them.
///
/// The host checks nothing on a backend's behalf: each operation keeps the
/// rules its WIT docs state.
pub trait Backend: Send + Sync {
    /// Whether [`Self::update`] atomically checks the expected version before publishing.
    fn conditional_update(&self) -> bool;

    /// Saves `request` under a new number, opened from change `milestone_of` when one is named.
    fn create(
        &self, request: Request, digest: String, milestone_of: Option<Id>,
    ) -> Answer<'_, Entry>;

    /// Reads one whole version.
    fn read(&self, id: Id) -> Answer<'_, Entry>;

    /// Lists the changes opened from change `id` as milestones, in any state, in number order.
    fn milestones(&self, id: Id) -> Answer<'_, Vec<Milestone>>;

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
