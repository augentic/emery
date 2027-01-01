//! Test-only command guest that drives one configured change store through the engine.
//!
//! It holds only what no command produces on demand:
//!
//! - store failures: an invalid or oversized request, an unknown store or
//!   setting, bytes missing or damaged behind a published pointer, a failed
//!   read, an interrupted write and its retry, and two writers racing;
//! - a write over a version another writer moved, and a completion repeated,
//!   contested or naming the wrong digest;
//! - a page of one change and its cursor;
//! - GitHub writes, confirmation and history checks, which the shipped
//!   runtime refuses while its GitHub store reads alone.

#![cfg(target_arch = "wasm32")]

use emery_engine::change::{Access, Delivery, Failure, Id, Request, Store, StoreRef, Version};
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
    // Opens the store again for editing, with this confirmation of its destination.
    Open(Option<String>),
    // Opens the store again to complete a change, with this confirmation of its destination.
    Deliver(Option<String>),
}

impl Operation {
    async fn run(self, store: &mut Store, chosen: &StoreRef) -> Result<Value, Failure> {
        let entry = match self {
            Self::Open(confirmation) => {
                return reopen(store, chosen, Access::Edit(confirmation)).await;
            }
            Self::Deliver(confirmation) => {
                return reopen(store, chosen, Access::Deliver(confirmation)).await;
            }
            Self::Create(request) => store.create(request, None).await?,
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
                store.create(request, None).await?
            }
        };
        Ok(json!({"entry": entry, "open": entry.is_open()}))
    }
}

async fn reopen(store: &mut Store, chosen: &StoreRef, access: Access) -> Result<Value, Failure> {
    *store = Store::open(chosen.name.clone(), chosen.repository.clone(), access).await?;
    Ok(Value::Null)
}

async fn run() -> Response {
    let operations: Vec<Operation> = scenario();
    let chosen = match emery_cli::change_store(None) {
        Ok(chosen) => chosen,
        Err(error) => return Response::success(json!({"config": error.description()}).to_string()),
    };
    // opened to read, as a remote store needs no confirmation for that; an
    // `Open` or `Deliver` operation opens it again to write
    let opened = Store::open(chosen.name.clone(), chosen.repository.clone(), Access::Read).await;
    let mut store = match opened {
        Ok(store) => store,
        Err(failure) => return Response::success(json!({"failure": failure}).to_string()),
    };
    let mut results = Vec::new();
    for operation in operations {
        results.push(operation.run(&mut store, &chosen).await);
    }
    Response::success(json!(results).to_string())
}
