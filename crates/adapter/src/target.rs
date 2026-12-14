//! Defines target-adapter inputs, outputs, and the host import surface.
//!
//! The engine guest invokes a target through [`metadata`] and [`run`],
//! running a [`Task`] and validating the returned [`Outcome`] with
//! [`Report::findings`] or [`Verdict::findings`], and judging a verdict with
//! [`Verdict::unmet`]. A repair build is handed [`Verdict::failures`].
//!
//! On WebAssembly targets, `export` contains the guest interface implemented
//! by an adapter.

#[cfg(target_arch = "wasm32")]
mod bindings;
mod capability;
mod report;
#[cfg(not(target_arch = "wasm32"))]
mod unlinked;
mod verdict;

#[cfg(target_arch = "wasm32")]
pub use bindings::export;
pub use capability::{
    Action, Assignment, Decision, Item, Judged, Operation, Outcome, Requirement, Scenario,
    TargetMetadata, Task,
};
use omnia_sdk::Error;
pub use report::Report;
pub use verdict::{Check, Failure, Status, Verdict};

#[cfg(target_arch = "wasm32")]
use self::bindings as host;
#[cfg(not(target_arch = "wasm32"))]
use self::unlinked as host;

/// Returns the metadata the adapter registered as `id` declares.
///
/// # Panics
///
/// Panics when called off `wasm32`, where the host import is not linked.
#[must_use]
pub fn metadata(id: &str) -> TargetMetadata {
    host::metadata(id)
}

/// Runs `task` in the tree at `workspace` using the adapter registered as `id`.
///
/// An input refusal is [`omnia_sdk::ErrorKind::BadRequest`]; any other adapter failure is
/// [`omnia_sdk::ErrorKind::BadGateway`]. The outcome must answer `task`, or the caller
/// refuses it.
///
/// # Errors
///
/// Returns [`Error`] when the adapter refuses the call.
///
/// # Panics
///
/// Panics when called off `wasm32`, where the host import is not linked.
pub async fn run(id: &str, workspace: &str, task: &Task) -> Result<Outcome, Error> {
    host::run(id, workspace, task).await
}
