//! Test-only target adapter built for an older contract than the engine binds.
//!
//! It exports `emery:adapter/target@0.0.1`, with one function standing in for
//! that contract's. The engine refuses it on its exports, so nothing calls it.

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
            package emery:adapter@0.0.1;

            interface target {
                metadata: func(id: string) -> string;
            }

            world outdated-target {
                export target;
            }
        ",
        world: "emery:adapter/outdated-target",
    });

    use super::Adapter;

    export!(Adapter with_types_in self);
}

use self::generated::exports::emery::adapter::target::Guest;

struct Adapter;

impl Guest for Adapter {
    fn metadata(id: String) -> String {
        id
    }
}
