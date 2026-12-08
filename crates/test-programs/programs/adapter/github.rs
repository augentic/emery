//! Source adapter that the plugin loader must refuse for importing GitHub.

#![cfg(target_arch = "wasm32")]

use emery_adapter::source::{SourceKind, SourceMetadata};
use emery_sdk::export::{self, Guest};
use test_programs::github::projection;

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
        _: export::AdapterId, _: export::Input,
    ) -> Result<export::Evidence, export::Error> {
        let _ = projection::resolve("unused".into(), "unused".into(), "unused".into(), 1).await;
        unreachable!("an adapter must not be able to call the GitHub host");
    }
}

emery_sdk::export::export!(Adapter with_types_in emery_sdk::export);
