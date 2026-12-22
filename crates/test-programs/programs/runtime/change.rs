//! Test-only command guest that decodes, checks and digests change requests through the engine.
//!
//! It holds only what no command produces, since every command authors a
//! valid request and stores it under the store's own digest:
//!
//! - a request that does not decode, in any of several spellings;
//! - a request that fails `Request::check`, each rule broken alone;
//! - the digest vector, recomputed outside the engine, and what a digest
//!   covers.
//!
//! Its JSON argument is a list of requests, each as JSON text, so one request
//! can arrive in several spellings. For each it prints one answer, in order:
//!
//! - `malformed` with the reason, when the request does not decode;
//! - `refused` with the engine's refusal, when it fails its check;
//! - otherwise the request encoded again, its `digest`, and the operations
//!   no work item names as `uncovered`.

#![cfg(target_arch = "wasm32")]

use emery_engine::change::Request;
use omnia_sdk::command::Response;
use serde_json::{Value, json};
use test_programs::helpers::scenario;

omnia_sdk::command::export!(run);

async fn run() -> Response {
    let requests: Vec<String> = scenario();
    let answers: Vec<Value> = requests.iter().map(|text| answer(text)).collect();
    let json = serde_json::to_string(&answers).expect("the answers serialise");
    Response::success(format!("{json}\n"))
}

fn answer(text: &str) -> Value {
    let request: Request = match serde_json::from_str(text) {
        Ok(request) => request,
        Err(error) => return json!({ "malformed": error.to_string() }),
    };
    match request.check() {
        Ok(uncovered) => json!({
            "request": request,
            "digest": request.digest().expect("a request digests"),
            "uncovered": uncovered,
        }),
        Err(refusal) => json!({ "refused": refusal.to_string() }),
    }
}
