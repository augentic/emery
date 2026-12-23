//! Source adapter that refuses its input with a report of what the shipped grants let it reach.
//!
//! Beside the confinement report, it asks the host to run a program, which
//! a source adapter, lent nothing, is refused.

#![cfg(target_arch = "wasm32")]

use emery_adapter::source::{SourceKind, SourceMetadata};
use emery_sdk::export::{self, Guest};
use emery_sdk::spec::Specification;
use emery_sdk::target::{Assignment, BuildContext, Command};
use omnia_sdk::Error;
use test_programs::confined::observe;
use test_programs::toolchain::line;

struct Adapter;

impl Guest for Adapter {
    fn metadata(_: export::AdapterId) -> export::AdapterMetadata {
        SourceMetadata {
            emery_version: None,
            kind: SourceKind::Documentation,
        }
        .into()
    }

    async fn extract(
        id: export::AdapterId, _: export::Input,
    ) -> Result<export::Evidence, export::Error> {
        // a source holds no build context, so it borrows one to ask
        let assignment = Assignment {
            proposal: String::new(),
            base: String::new(),
            operations: Vec::new(),
            keep: Vec::new(),
            specification: Specification::default(),
        };
        let borrowed = BuildContext::new(id, ".", assignment);
        let ran = borrowed.run(&Command::new("true")).await;
        let report = format!("{}\n{}", observe("extract", None), line("toolchain", &ran));
        Err(Error::bad_request("probe", report).into())
    }
}

emery_sdk::export::export!(Adapter with_types_in emery_sdk::export);
