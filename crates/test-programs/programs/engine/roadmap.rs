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
// `feedback`, or load a saved `revision`; or, for a `destination`, answer
// its standing, authorize it with a `confirmation`, create an issue
// through it, or add issue `issue` to its project.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", tag = "op")]
enum Scenario {
    Pin { target: TargetRef },
    Recheck { pin: Pin },
    Draft { target: TargetRef, lineage: String },
    Refine { target: TargetRef, lineage: String, revision: String, feedback: String },
    Load { target: String, lineage: String, revision: String },
    Destination { target: String, destination: Destination },
    Authorize { target: String, destination: Destination, confirmation: String },
    Create { target: String, destination: Destination, title: String, body: String },
    Add { target: String, destination: Destination, issue: String },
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
            roadmap::destination(&target, &destination).await.map(|standing| json_line(&standing))
        }
        Scenario::Authorize {
            target,
            destination,
            confirmation,
        } => roadmap::authorize(&target, &destination, &confirmation)
            .await
            .map(|authorized| json_line(&authorized)),
        Scenario::Create {
            target,
            destination,
            title,
            body,
        } => match roadmap::destination(&target, &destination)
            .await
            .and_then(roadmap::Standing::authorized)
        {
            Ok(authorized) => {
                authorized.create_issue(&title, &body).await.map(|issue| json_line(&issue))
            }
            Err(error) => Err(error),
        },
        Scenario::Add {
            target,
            destination,
            issue,
        } => match roadmap::destination(&target, &destination)
            .await
            .and_then(roadmap::Standing::authorized)
        {
            Ok(authorized) => {
                authorized.ensure_membership(&issue).await.map(|item| json_line(&Added { item }))
            }
            Err(error) => Err(error),
        },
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
