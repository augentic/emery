//! Stands in for the target-adapter host import off `wasm32`, where it is not linked.
//!
//! Each call has the signature of its `bindings` counterpart and panics.

use std::future::Ready;

use omnia_sdk::Error;

use super::{Outcome, TargetMetadata, Task};

pub fn metadata(_: &str) -> TargetMetadata {
    unreachable!("target adapters are invoked only from wasm32 guests")
}

pub fn run(_: &str, _: &str, _: &Task) -> Ready<Result<Outcome, Error>> {
    unreachable!("target adapters are invoked only from wasm32 guests")
}
