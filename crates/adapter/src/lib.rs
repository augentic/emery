#![warn(missing_docs, clippy::missing_errors_doc)]

//! Defines the contract between the Emery engine and its adapters.
//!
//! Supplies the shared Rust types and `wasm32` guest bindings for the
//! `emery:adapter` WIT package: [`source`] for claim extraction and
//! [`target`] for workspace initialisation, the build of an assignment, and
//! its read-only verification. [`spec`] binds the shared `emery:spec` records
//! of a system specification, which a target's assignment carries.
//!
//! # Examples
//!
//! Create an input and validate an adapter response:
//!
//! ```
//! use emery_adapter::source::{Evidence, SourceInput};
//!
//! let input = SourceInput::workspace("orders", ".");
//! assert_eq!(input.name, "orders");
//!
//! let evidence: Evidence = serde_json::from_str(
//!     r#"{
//!         "claims": [{
//!             "kind": "requirement",
//!             "id": "orders.create",
//!             "statement": "POST /orders creates an order."
//!         }]
//!     }"#,
//! )?;
//! assert!(evidence.findings().is_empty());
//! # Ok::<(), serde_json::Error>(())
//! ```
//!
//! # Vocabulary
//!
//! - **Source adapter**: a component that extracts [`source::Evidence`] from a
//!   [`source::SourceInput`].
//! - **Claim gate**: validation performed by [`source::Evidence::findings`].
//! - **Target adapter**: a component that runs [`target::Task`]s and returns
//!   [`target::Outcome`]s.
//! - **Report gate**: validation performed by [`target::Report::findings`].
//! - **Verdict gate**: validation performed by [`target::Verdict::findings`];
//!   [`target::Verdict::unmet`] decides whether a verdict passes.
//! - **Root-relative path**: a `/`-separated path validated by [`beneath`].
//! - **Trigger**: the surface an `endpoint` claim names, where its source
//!   registered a behaviour: an HTTP [`Route`], `POST /orders/{id}`, in the
//!   one grammar [`Route::parse`] reads, or a message by name, a broker topic
//!   or a socket event, as [`Trigger`] carries either.

mod path;
mod route;
pub mod source;
pub mod spec;
pub mod target;
mod trigger;

/// Opens the description of each failure that names the adapter it came from, before that adapter's reference.
///
/// The [`source`] and [`target`] calls raise it for a failure the adapter
/// reports, and a loader names an adapter it failed to load the same way, so
/// a caller can tell an adapter's failure from another capability's that
/// shares its code.
pub const ADAPTER_FAILURE: &str = "adapter `";

pub use path::{
    BadPath, NoFollow, SKIP_DIRS, SKIP_FILES, SPECIFICATION, Standing, beneath, make_dirs,
    standing, write_whole,
};
pub use route::{BadRoute, METHODS, Route};
pub use trigger::{BadMessage, BadTrigger, Trigger};

/// Returns whether `value` is lowercase kebab-case.
///
/// A valid value matches `[a-z0-9]+(-[a-z0-9]+)*`.
///
/// Claim-id segments, source names, and adapter names all follow this grammar.
///
/// # Examples
///
/// ```
/// use emery_adapter::is_kebab;
///
/// assert!(is_kebab("orders-api"));
/// assert!(!is_kebab("Orders"));
/// assert!(!is_kebab("orders--api"));
/// assert!(!is_kebab(""));
/// ```
#[must_use]
pub fn is_kebab(value: &str) -> bool {
    value.split('-').all(|segment| {
        !segment.is_empty()
            && segment.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}
