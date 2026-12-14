//! Test-only command guest driving the engine's roadmap operations, one per invocation.

#![cfg(target_arch = "wasm32")]

use emery_engine::roadmap::{self, Destination, Pin};
use emery_engine::vcs::TargetRef;
use omnia_sdk::Error;
use omnia_sdk::command::Response;
use serde::{Deserialize, Serialize};
use test_programs::helpers::scenario;

omnia_sdk::command::export!(run);

// One operation: pin the proposal staged for `target`, recheck `pin`,
// draft and save a breakdown under `lineage`, refine its `revision` from
// `feedback`, or load a saved `revision`; or, for a `destination`, resolve
// it, create an issue through it, add issue `issue` to its project, or
// publish the saved `revision` of its lineage to it; or trace the saved
// `revision` against what its lineage published, or confirm a carry across
// a replacement with a `confirmation`.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", tag = "op")]
enum Scenario {
    Pin { target: TargetRef },
    Recheck { pin: Pin },
    Draft { target: TargetRef, lineage: String },
    Refine { target: TargetRef, lineage: String, revision: String, feedback: String },
    Load { target: String, lineage: String, revision: String },
    Destination { target: String, destination: Destination },
    Create { target: String, destination: Destination, title: String, body: String },
    Add { target: String, destination: Destination, issue: String },
    Publish { target: TargetRef, revision: String, destination: Destination },
    Trace { target: TargetRef, lineage: String, revision: String },
    Confirm { target: TargetRef, lineage: String, revision: String, confirmation: String },
}

#[derive(Serialize)]
struct Added {
    item: String,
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
        Scenario::Destination { target, destination } => {
            destination.resolve(&target).await.map(|resolved| json_line(&resolved))
        }
        Scenario::Create {
            target,
            destination,
            title,
            body,
        } => async { destination.resolve(&target).await?.create_issue(&title, &body).await }
            .await
            .map(|issue| json_line(&issue)),
        Scenario::Add {
            target,
            destination,
            issue,
        } => async { destination.resolve(&target).await?.ensure_membership(&issue).await }
            .await
            .map(|item| json_line(&Added { item })),
        Scenario::Publish {
            target,
            revision,
            destination,
        } => roadmap::publish(target, &revision, &destination)
            .await
            .map(|published| json_line(&published)),
        Scenario::Trace {
            target,
            lineage,
            revision,
        } => roadmap::trace(target, &lineage, &revision).await.map(|trace| json_line(&trace)),
        Scenario::Confirm {
            target,
            lineage,
            revision,
            confirmation,
        } => roadmap::confirm(target, &lineage, &revision, &confirmation)
            .await
            .map(|trace| json_line(&trace)),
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
