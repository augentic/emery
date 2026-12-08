//! GitHub component bindings shared by the probe and the adapter that is refused.

#![allow(
    clippy::same_length_and_capacity,
    missing_docs,
    reason = "wit-bindgen generates enum helpers and lifts canonical buffers with exact capacity"
)]

wit_bindgen::generate!({ path: "../../wit/github", world: "imports" });

pub use emery::github::projection;
