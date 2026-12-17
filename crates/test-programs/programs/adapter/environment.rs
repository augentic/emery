//! Source adapter that checks its environment and drives a scripted model turn.

#![cfg(target_arch = "wasm32")]

use emery_adapter::source::{Evidence, SourceKind, SourceMetadata};
use emery_sdk::export::{self, Guest};
use omnia_sdk::model::{Message, Request, Role};
use test_programs::boundary::{ENGINE_VAR, HOST_VAR, MODEL_ANSWER};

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
        let env = wasip3::cli::environment::get_environment();
        assert!(!ENGINE_VAR.reaches(&env) && !HOST_VAR.reaches(&env));
        let reply = Request::builder()
            .messages(vec![Message {
                role: Role::User,
                content: "check adapter boundary".into(),
            }])
            .build()
            .complete()
            .await
            .expect("model call")
            .expect("scripted reply");
        assert_eq!(reply.answer, MODEL_ANSWER);
        Ok(Evidence { claims: Vec::new() }.into())
    }
}

emery_sdk::export::export!(Adapter with_types_in emery_sdk::export);
