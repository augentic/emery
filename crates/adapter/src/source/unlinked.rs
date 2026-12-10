//! Stands in for the source-adapter host import off `wasm32`, where it is not linked.
//!
//! Each call has the signature of its `bindings` counterpart and panics.

use std::future::Ready;

use omnia_sdk::Error;

use super::{Evidence, SourceInput, SourceMetadata};

pub fn metadata(_: &str) -> SourceMetadata {
    unreachable!("source adapters are invoked only from wasm32 guests")
}

pub fn extract(_: &str, _: &SourceInput) -> Ready<Result<Evidence, Error>> {
    unreachable!("source adapters are invoked only from wasm32 guests")
}
