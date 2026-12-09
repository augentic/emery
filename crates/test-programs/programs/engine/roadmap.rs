//! Test-only command guest driving the engine's roadmap pin and recheck, one per invocation.

#![cfg(target_arch = "wasm32")]

use emery_engine::roadmap::{self, Pin};
use emery_engine::vcs::TargetRef;
use omnia_sdk::Error;
use omnia_sdk::command::Response;
use serde::{Deserialize, Serialize};
use test_programs::helpers::scenario;

omnia_sdk::command::export!(run);

// One operation: pin the proposal staged for `target`, or recheck `pin`.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", tag = "op")]
enum Scenario {
    Pin { target: TargetRef },
    Recheck { pin: Pin },
}

#[derive(Serialize)]
struct Rechecked {
    rechecked: String,
}

#[derive(Serialize)]
struct Refusal {
    error: String,
    message: String,
}

impl From<&Error> for Refusal {
    fn from(error: &Error) -> Self {
        Self {
            error: error.code().to_owned(),
            message: error.description().to_owned(),
        }
    }
}

async fn run() -> Response {
    let outcome = match scenario::<Scenario>() {
        Scenario::Pin { target } => roadmap::pin(target).await.map(|pinned| json_line(&pinned)),
        Scenario::Recheck { pin } => pin.recheck().await.map(|()| {
            json_line(&Rechecked {
                rechecked: pin.proposal().to_owned(),
            })
        }),
    };
    match outcome {
        Ok(line) => Response::success(line),
        Err(error) => Response::failure(json_line(&Refusal::from(&error)), error.exit_code()),
    }
}

fn json_line(value: &impl Serialize) -> String {
    let mut line = serde_json::to_string(value).expect("response JSON serialises");
    line.push('\n');
    line
}
