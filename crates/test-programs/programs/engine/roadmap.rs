//! Test-only command guest driving the engine's roadmap operations, one per invocation.

#![cfg(target_arch = "wasm32")]

use emery_engine::roadmap::{self, Pin};
use emery_engine::vcs::TargetRef;
use omnia_sdk::Error;
use omnia_sdk::command::Response;
use serde::{Deserialize, Serialize};
use test_programs::helpers::scenario;

omnia_sdk::command::export!(run);

// One operation: pin the proposal staged for `target`, recheck `pin`,
// draft and save a breakdown under `lineage`, refine its `revision` from
// `feedback`, or load a saved `revision`.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", tag = "op")]
enum Scenario {
    Pin { target: TargetRef },
    Recheck { pin: Pin },
    Draft { target: TargetRef, lineage: String },
    Refine { target: TargetRef, lineage: String, revision: String, feedback: String },
    Load { target: String, lineage: String, revision: String },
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
        Scenario::Draft { target, lineage } => {
            roadmap::draft(target, &lineage).await.map(|saved| json_line(&saved))
        }
        Scenario::Refine {
            target,
            lineage,
            revision,
            feedback,
        } => roadmap::refine(target, &lineage, &revision, &feedback)
            .await
            .map(|refined| json_line(&refined)),
        Scenario::Load {
            target,
            lineage,
            revision,
        } => roadmap::load(&target, &lineage, &revision).await.map(|saved| json_line(&saved)),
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
