//! GitHub component bindings shared by the probe and the adapter that is refused.

#![allow(
    clippy::same_length_and_capacity,
    missing_docs,
    reason = "wit-bindgen generates enum helpers and lifts canonical buffers with exact capacity"
)]

// A guest linking `emery-engine` carries the engine's bindings of the same
// world, and the linker concatenates custom sections of one name into one
// that no longer decodes; the suffix keeps this copy's section apart.
wit_bindgen::generate!({
    path: "../../wit/github",
    world: "imports",
    type_section_suffix: "test-programs",
});

pub use emery::github::projection;
