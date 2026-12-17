//! Test-only command guest that resolves change requests through the engine against what is current for a target.
//!
//! Its JSON argument names the target and lists the requests. For each it
//! prints one answer, in order:
//!
//! - `resolution` with the engine's resolution, when the request resolves;
//! - `refused` with the error's code, exit code and description otherwise.

#![cfg(target_arch = "wasm32")]

use emery_engine::change::Request;
use emery_engine::vcs::TargetRef;
use omnia_sdk::command::Response;
use serde::Deserialize;
use serde_json::json;
use test_programs::helpers::scenario;

omnia_sdk::command::export!(run);

#[derive(Deserialize)]
struct Scenario {
    target: TargetRef,
    requests: Vec<Request>,
}

async fn run() -> Response {
    let Scenario { target, requests } = scenario();
    let mut answers = Vec::new();
    for request in &requests {
        answers.push(match request.resolve(&target).await {
            Ok(resolution) => json!({ "resolution": resolution }),
            Err(error) => json!({ "refused": {
                "code": error.code(),
                "exit-code": error.exit_code(),
                "message": error.description(),
            }}),
        });
    }
    let json = serde_json::to_string(&answers).expect("the answers serialise");
    Response::success(format!("{json}\n"))
}
