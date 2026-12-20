//! Test-only command guest that authors and refines change requests through the engine and keeps them in the configured store.
//!
//! Its JSON argument is a list of operations, each answered in order:
//!
//! - `Author` runs the engine's author over its input. Naming a change, it
//!   refines the request the store holds under that number and saves the
//!   result at the version it read; naming none, it saves the result as a
//!   new change. It answers the output and the change saved, or the
//!   refusal's code and message, saving nothing.
//! - `Read` answers the entry the store holds under a number.

#![cfg(target_arch = "wasm32")]

use emery_engine::change::{Access, AuthorInput, Id, Store, author};
use omnia_sdk::command::Response;
use serde::Deserialize;
use serde_json::{Value, json};
use test_programs::helpers::scenario;

omnia_sdk::command::export!(run);

#[derive(Deserialize)]
enum Operation {
    Author { input: AuthorInput, change: Option<Id> },
    Read(Id),
}

impl Operation {
    async fn run(self, store: &Store) -> Value {
        match self {
            Self::Author { mut input, change } => {
                let read = match change {
                    Some(id) => match store.read(id).await {
                        Ok(entry) => Some(entry),
                        Err(failure) => return json!({ "failure": failure }),
                    },
                    None => None,
                };
                if let Some(entry) = &read {
                    input.request = Some(entry.request.clone());
                }
                let output = match author(input).await {
                    Ok(output) => output,
                    Err(error) => {
                        return json!({ "code": error.code(), "message": error.description() });
                    }
                };
                let saved = match (&output.request, read) {
                    (None, _) => None,
                    (Some(request), Some(entry)) => {
                        Some(store.update(entry.id, entry.version, request.clone()).await)
                    }
                    (Some(request), None) => Some(store.create(request.clone()).await),
                };
                let saved = saved.map(|saved| saved.map(|entry| entry.id));
                json!({ "output": output, "saved": saved })
            }
            Self::Read(id) => json!(store.read(id).await),
        }
    }
}

async fn run() -> Response {
    let operations: Vec<Operation> = scenario();
    let chosen = emery_cli::change_store(None).expect("the change store is configured");
    let store = Store::open(chosen.name, chosen.repository, Access::Edit(None))
        .await
        .expect("the change store opens");
    let mut answers = Vec::new();
    for operation in operations {
        answers.push(operation.run(&store).await);
    }
    Response::success(json!(answers).to_string())
}
