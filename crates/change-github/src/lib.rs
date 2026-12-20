//! Keeps each change request in one GitHub issue, over a native GitHub client.
//!
//! An issue holds a readable summary for people and, after it, the typed
//! request in an HTML comment. Only the typed request is read back: comments
//! and edits to the summary never change it. The issue's number is the
//! change's number.
//!
//! GitHub has no conditional issue write, so the store finds a competing
//! edit rather than prevents one:
//!
//! - before writing, it reads the issue again and refuses a version that
//!   moved ([`Failure::Conflict`]);
//! - it records each write in a journal before sending it;
//! - after writing, it reads the issue's edit history and timeline. An edit
//!   or event between the version read and the write fails the write as
//!   [`Failure::Overwritten`], and an outcome the history cannot show as
//!   [`Failure::Uncertain`].
//!
//! An uncertain write stays in the journal. A lost creation is settled by
//! the next creation of the same request: an issue created holding that
//! request, found by its created body however it was refined since, is the
//! change the retry answers, never created again. A lost edit is settled by
//! the next write to the repository: one that landed over another, or one
//! the history still cannot show, is reported once more and refuses that
//! write; a later write proceeds from a fresh read.
//!
//! An open change's body is measured as it would stand completed, so every
//! change the store accepts can still be completed or abandoned within
//! GitHub's limit.
//!
//! [`Failure::Conflict`]: emery_change_host::store::Failure::Conflict
//! [`Failure::Overwritten`]: emery_change_host::store::Failure::Overwritten
//! [`Failure::Uncertain`]: emery_change_host::store::Failure::Uncertain

#![cfg(not(target_arch = "wasm32"))]

mod api;
mod body;
mod history;
mod journal;
mod store;

pub use api::{Github, HeaderValue, Https, Transport};
pub use store::Store;
