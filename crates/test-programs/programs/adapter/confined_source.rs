//! Source adapter that refuses its input with a report of what the shipped grants let it reach.

#![cfg(target_arch = "wasm32")]

use emery_adapter::source::{SourceKind, SourceMetadata};
use emery_sdk::export::{self, Guest};
use omnia_sdk::Error;
use test_programs::confined::observe;

struct Adapter;

impl Guest for Adapter {
    fn metadata(_: export::AdapterId) -> export::AdapterMetadata {
        SourceMetadata {
            emery_version: None,
            kind: SourceKind::Documentation,
        }
        .into()
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the generated trait is async; the probe answers at once"
    )]
    async fn extract(
        _: export::AdapterId, _: export::Input,
    ) -> Result<export::Evidence, export::Error> {
        Err(Error::bad_request("probe", observe("extract", None)).into())
    }
}

emery_sdk::export::export!(Adapter with_types_in emery_sdk::export);
