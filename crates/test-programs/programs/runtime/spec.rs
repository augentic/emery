//! Test-only command guest that round-trips a specification through the `emery:spec` bindings.
//!
//! Its world imports `emery:spec/types` alone, so it binds no adapter or
//! store operation. It decodes its JSON argument into the generated records
//! and prints them encoded again, in the spelling the records' derives give.

#![cfg(target_arch = "wasm32")]

mod generated {
    #![allow(
        missing_docs,
        unsafe_code,
        clippy::pedantic,
        clippy::nursery,
        reason = "wit-bindgen generated bindings are not hand-maintained; the generated code cannot carry this workspace's lint posture"
    )]

    wit_bindgen::generate!({
        inline: "
            package test:spec;

            world consumer {
                import emery:spec/types@0.1.0;
            }
        ",
        path: "../../wit/spec",
        world: "test:spec/consumer",
        generate_all,
        // no function of the world uses the records, so each is generated
        // by request
        generate_unused_types: true,
        additional_derives: [serde::Serialize, serde::Deserialize],
    });
}

use omnia_sdk::command::Response;
use test_programs::helpers::scenario;

use self::generated::emery::spec::types::Specification;

omnia_sdk::command::export!(run);

async fn run() -> Response {
    let specification: Specification = scenario();
    let json = serde_json::to_string(&specification).expect("a specification serialises");
    Response::success(format!("{json}\n"))
}
