//! Command guest for exercising one configured change store through the engine.

#![cfg(target_arch = "wasm32")]

use emery_engine::change::{Delivery, Failure, Id, Request, Store, Version};
use omnia_sdk::command::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use test_programs::helpers::scenario;

omnia_sdk::command::export!(run);

#[derive(Deserialize)]
enum Operation {
    Create(Request),
    Read(Id),
    List(String, Option<String>, u32),
    Update(Id, Version, Request),
    Abandon(Id, Version),
    Complete(Delivery, Version),
    Oversized(Request),
}

impl Operation {
    async fn run(self, store: &Store) -> Result<Value, Failure> {
        let entry = match self {
            Self::Create(request) => store.create(request).await?,
            Self::Read(id) => store.read(id).await?,
            Self::List(target, cursor, limit) => {
                return Ok(json!(store.list(target, cursor, limit).await?));
            }
            Self::Update(id, version, request) => store.update(id, version, request).await?,
            Self::Abandon(id, version) => return Ok(json!(store.abandon(id, version).await?)),
            Self::Complete(delivery, version) => {
                return Ok(json!(store.complete(delivery, version).await?));
            }
            Self::Oversized(mut request) => {
                request.intent.push_str(&"x".repeat(8 * 1024 * 1024));
                store.create(request).await?
            }
        };
        Ok(json!({"entry": entry, "open": entry.is_open()}))
    }
}

async fn run() -> Response {
    let operations: Vec<Operation> = scenario();
    let name = match emery_cli::change_store(None) {
        Ok(name) => name,
        Err(error) => return Response::success(json!({"config": error.description()}).to_string()),
    };
    let store = match Store::open(name).await {
        Ok(store) => store,
        Err(failure) => return Response::success(json!({"failure": failure}).to_string()),
    };
    let mut results = Vec::new();
    for operation in operations {
        results.push(operation.run(&store).await);
    }
    Response::success(json!(results).to_string())
}
