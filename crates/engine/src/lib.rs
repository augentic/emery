//! Provides transport-independent operations for changing, reading, and building a target's system specification.
//!
//! [`change`] authors numbered change requests from source claims, each
//! reconciled against the target's current specification under authority
//! rank, and keeps them in a change store. [`show`] renders current
//! requirements or decisions, or a saved change resolved into a complete
//! proposal. [`build`] builds the proposal a reviewer approved for a change
//! through a target adapter, and verifies the tree the build leaves without
//! changing it.
//!
//! Command-line parsing and presentation are handled outside this crate.

mod adapter;
mod authority;
mod blueprint;
mod brief;
pub mod build;
pub mod change;
mod current;
mod document;
pub mod files;
mod id;
mod secrets;
pub mod show;
pub mod sources;
pub mod vcs;

use std::path::{Component, Path, PathBuf};

pub use adapter::{AdapterRef, Axis};
pub use authority::Rank;
pub use emery_adapter::ADAPTER_FAILURE;
pub use files::{Entry, EntryKind};
pub use omnia_sdk::ErrorKind;
use omnia_sdk::{Error, bad_request};
use serde_json::Value;

// How many times a question to the model, a build, or a verification is
// put when it fails upstream or runs out of the backend's time: the first
// failure is put once more, the second is the run's.
const RETRIES: usize = 2;

// The heading the backend's correction turn opens with, which a question
// that spent its rounds on a rejected candidate carries whole.
const REJECTED: &str = "## Previous answer (rejected)";

/// Returns whether a failed model turn is one the engine puts once more.
///
/// An upstream failure is, and so is a turn the model backend's time budget
/// ended. A question refused on a
/// rejected candidate is not, since its description carries that candidate,
/// whose text may spell a timeout of its own. The engine reads this once per
/// retried dispatch and brief, and the CLI once more to hint at a re-run.
#[must_use]
pub fn is_retryable(error: &Error) -> bool {
    match error.kind() {
        ErrorKind::BadGateway => true,
        ErrorKind::BadRequest => {
            let description = error.description();
            description.contains("budget exhausted")
                && description.contains("timed out")
                && !description.contains(REJECTED)
        }
        _ => false,
    }
}

// The `build-target-required` refusal of a run with no `[target]` naming a
// repository.
pub(crate) fn target_required() -> Error {
    Error::bad_request(
        "build-target-required",
        "the specification has no repository to live in: the run needs a `[target]` table \
         naming one",
    )
}

/// Normalises an operator path to a path beneath the `.` project preopen.
///
/// `.` components are dropped and `..` steps back over the segment before it.
/// An empty result is `.`, the project root itself.
///
/// This is the operator's rule, over a path typed at the command line or in
/// `emery.toml`, where `..` is a step back as a shell reads it. The
/// adapter's rule for a path a claim or a tool names,
/// [`emery_adapter::beneath`], refuses `..` outright, since a model's path is
/// held to the spelling the tree holds.
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use emery_engine::preopen_path;
///
/// assert_eq!(preopen_path("./docs/../src")?, Path::new("src"));
/// assert_eq!(preopen_path(".")?, Path::new("."));
/// assert!(preopen_path("../outside").is_err());
/// # Ok::<(), omnia_sdk::Error>(())
/// ```
///
/// # Errors
///
/// Returns [`omnia_sdk::ErrorKind::BadRequest`] for an absolute path, or a relative path that
/// escapes above the project root.
pub fn preopen_path(path: impl AsRef<Path>) -> Result<PathBuf, Error> {
    let path = path.as_ref();
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => normalized.push(part),
            Component::ParentDir if normalized.pop() => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(bad_request!(
                    "path `{}` must be relative to the project root",
                    path.display()
                ));
            }
        }
    }

    Ok(if normalized.as_os_str().is_empty() { PathBuf::from(".") } else { normalized })
}

/// Normalises `relative` beneath the project preopen, resolved from `base`.
///
/// # Errors
///
/// Returns [`omnia_sdk::ErrorKind::BadRequest`] when the joined path escapes the project root.
pub fn preopen_join(base: impl AsRef<Path>, relative: impl AsRef<Path>) -> Result<PathBuf, Error> {
    preopen_path(base.as_ref().join(relative))
}

// The error with its description rewritten and its class, code and detail
// kept, so a failure gains where it happened without losing what it was.
pub(crate) fn describe(error: &Error, rewrite: impl FnOnce(&str) -> String) -> Error {
    describe_with_fields(error, rewrite, &[])
}

// Context belongs only on an existing detail object. A refusal with no
// detail must keep its original envelope.
fn describe_with_fields(
    error: &Error, rewrite: impl FnOnce(&str) -> String, fields: &[(&str, Option<&str>)],
) -> Error {
    let described = Error::new(error.kind(), error.code(), rewrite(error.description()));
    let Some(mut detail) = error.detail().cloned() else {
        return described;
    };
    if let Value::Object(object) = &mut detail {
        for &(name, value) in fields {
            if let Some(value) = value {
                object.insert(name.to_owned(), Value::from(value));
            }
        }
    }
    described.with_detail(detail)
}
