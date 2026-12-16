//! Binds the shared specification records with strict JSON fields for Git.

#![allow(
    missing_docs,
    unsafe_code,
    clippy::pedantic,
    clippy::nursery,
    reason = "wit-bindgen generated bindings are not hand-maintained"
)]

wit_bindgen::generate!({
    inline: "
        package emery:engine;
        world reader {
            import emery:spec/types@0.1.0;
        }
    ",
    path: "../../wit/spec",
    world: "emery:engine/reader",
    generate_all,
    generate_unused_types: true,
    additional_derives: [serde::Serialize, serde::Deserialize],
    additional_type_attributes: {
        "emery:spec/types@0.1.0/requirement": [#[serde(deny_unknown_fields)]],
        "emery:spec/types@0.1.0/scenario": [#[serde(deny_unknown_fields)]],
        "emery:spec/types@0.1.0/decision": [#[serde(deny_unknown_fields)]],
        "emery:spec/types@0.1.0/contract": [#[serde(deny_unknown_fields)]],
    },
});
