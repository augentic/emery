//! Implements the WebAssembly interface shared by target adapters and the engine.
//!
//! Adapters implement [`export::Guest`], while the engine invokes them
//! through [`metadata`] and [`run`]. Contract records and errors are
//! converted at this boundary.

mod generated {
    #![allow(
        missing_docs,
        unsafe_code,
        clippy::pedantic,
        clippy::nursery,
        reason = "wit-bindgen generated bindings are not hand-maintained; the generated code cannot carry this workspace's lint posture"
    )]

    wit_bindgen::generate!({
        world: "target-adapter",
        path: "../../wit",
        // `run` alone is `async func` in the WIT, so no `async:` list is needed
        generate_all,
        pub_export_macro: true,
        // the shared `types` are the source generation's, so one Rust type
        // stands for each of them on both axes
        with: {
            "emery:adapter/types@0.1.0": crate::source::types,
        },
        // the world imports and exports one interface, so the export's
        // records alias the import's and one Rust type stands for each
        merge_structurally_equal_types: true,
    });
}

use omnia_sdk::{Error, bad_gateway, bad_request};

use self::generated::emery::adapter::target as wit;
use crate::source::types;
use crate::target::{
    Assignment, Check, Decision, Failure, Item, Operation, Outcome, Report, Requirement, Scenario,
    Status, TargetMetadata, Task, Verdict,
};
use crate::{Route, Trigger};

/// The WebAssembly guest interface implemented by a target adapter.
///
/// This module exposes the generated `Guest` trait, its records, and the
/// `export!` macro.
pub mod export {
    // The root glob carries the bindgen support items the `export!` macro
    // expands against; the second names the world's records and `Guest`.
    pub use super::generated::exports::emery::adapter::target::*;
    pub use super::generated::*;
}

#[must_use]
pub fn metadata(id: &str) -> TargetMetadata {
    wit::metadata(id).into()
}

// A failure names the adapter; the caller names the task it put.
pub async fn run(id: &str, workspace: &str, task: &Task) -> Result<Outcome, Error> {
    let outcome = wit::run(id.to_owned(), workspace.to_owned(), task.clone().into())
        .await
        .map_err(|err| match err {
            types::Error::InvalidRequest(detail) => bad_request!("adapter `{id}`: {detail}"),
            types::Error::Internal(detail) => bad_gateway!("adapter `{id}`: {detail}"),
        })?;
    Ok(outcome.into())
}

impl From<TargetMetadata> for wit::TargetMetadata {
    fn from(metadata: TargetMetadata) -> Self {
        Self {
            emery_version: metadata.emery_version,
        }
    }
}

impl From<wit::TargetMetadata> for TargetMetadata {
    fn from(metadata: wit::TargetMetadata) -> Self {
        Self {
            emery_version: metadata.emery_version,
        }
    }
}

impl From<Assignment> for wit::Assignment {
    fn from(assignment: Assignment) -> Self {
        Self {
            proposal: assignment.proposal,
            base: assignment.base,
            operations: assignment.operations.into_iter().map(Into::into).collect(),
            keep: assignment.keep,
            requirements: assignment.requirements.into_iter().map(Into::into).collect(),
            decisions: assignment.decisions.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wit::Assignment> for Assignment {
    fn from(assignment: wit::Assignment) -> Self {
        Self {
            proposal: assignment.proposal,
            base: assignment.base,
            operations: assignment.operations.into_iter().map(Into::into).collect(),
            keep: assignment.keep,
            requirements: assignment.requirements.into_iter().map(Into::into).collect(),
            decisions: assignment.decisions.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<Operation> for wit::Operation {
    fn from(operation: Operation) -> Self {
        match operation {
            Operation::Add { id } => Self::Add(id),
            Operation::Change { old } => Self::Change(old.into()),
            Operation::Retire { old } => Self::Retire(old.into()),
        }
    }
}

impl From<wit::Operation> for Operation {
    fn from(operation: wit::Operation) -> Self {
        match operation {
            wit::Operation::Add(id) => Self::Add { id },
            wit::Operation::Change(old) => Self::Change { old: old.into() },
            wit::Operation::Retire(old) => Self::Retire { old: old.into() },
        }
    }
}

impl From<Item> for wit::Item {
    fn from(item: Item) -> Self {
        match item {
            Item::Requirement(requirement) => Self::Requirement(requirement.into()),
            Item::Decision(decision) => Self::Decision(decision.into()),
        }
    }
}

impl From<wit::Item> for Item {
    fn from(item: wit::Item) -> Self {
        match item {
            wit::Item::Requirement(requirement) => Self::Requirement(requirement.into()),
            wit::Item::Decision(decision) => Self::Decision(decision.into()),
        }
    }
}

impl From<Requirement> for wit::Requirement {
    fn from(requirement: Requirement) -> Self {
        Self {
            id: requirement.id,
            subject: requirement.subject,
            statement: requirement.statement,
            trigger: requirement.trigger.map(Into::into),
            scenarios: requirement.scenarios.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wit::Requirement> for Requirement {
    fn from(requirement: wit::Requirement) -> Self {
        Self {
            id: requirement.id,
            subject: requirement.subject,
            statement: requirement.statement,
            trigger: requirement.trigger.map(Into::into),
            scenarios: requirement.scenarios.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<Decision> for wit::Decision {
    fn from(decision: Decision) -> Self {
        Self {
            id: decision.id,
            title: decision.title,
            requirements: decision.requirements,
            context: decision.context,
            decision: decision.decision,
        }
    }
}

impl From<wit::Decision> for Decision {
    fn from(decision: wit::Decision) -> Self {
        Self {
            id: decision.id,
            title: decision.title,
            requirements: decision.requirements,
            context: decision.context,
            decision: decision.decision,
        }
    }
}

impl From<Trigger> for wit::Trigger {
    fn from(trigger: Trigger) -> Self {
        match trigger {
            Trigger::Http(route) => Self::Http(route.into()),
            Trigger::Message(name) => Self::Message(name),
        }
    }
}

impl From<wit::Trigger> for Trigger {
    fn from(trigger: wit::Trigger) -> Self {
        match trigger {
            wit::Trigger::Http(route) => Self::Http(route.into()),
            wit::Trigger::Message(name) => Self::Message(name),
        }
    }
}

impl From<Route> for wit::Route {
    fn from(route: Route) -> Self {
        Self {
            method: route.method,
            path: route.path,
        }
    }
}

impl From<wit::Route> for Route {
    fn from(route: wit::Route) -> Self {
        Self {
            method: route.method,
            path: route.path,
        }
    }
}

impl From<Scenario> for wit::Scenario {
    fn from(scenario: Scenario) -> Self {
        Self {
            given: scenario.given,
            when: scenario.when,
            then: scenario.then,
        }
    }
}

impl From<wit::Scenario> for Scenario {
    fn from(scenario: wit::Scenario) -> Self {
        Self {
            given: scenario.given,
            when: scenario.when,
            then: scenario.then,
        }
    }
}

impl From<Verdict> for wit::Verdict {
    fn from(verdict: Verdict) -> Self {
        Self {
            checks: verdict.checks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<wit::Verdict> for Verdict {
    fn from(verdict: wit::Verdict) -> Self {
        Self {
            checks: verdict.checks.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<Check> for wit::Check {
    fn from(check: Check) -> Self {
        Self {
            name: check.name,
            obligation: check.obligation,
            scenario: check.scenario,
            command: check.command,
            status: check.status.into(),
            output: check.output,
        }
    }
}

impl From<wit::Check> for Check {
    fn from(check: wit::Check) -> Self {
        Self {
            name: check.name,
            obligation: check.obligation,
            scenario: check.scenario,
            command: check.command,
            status: check.status.into(),
            output: check.output,
        }
    }
}

impl From<Failure> for wit::Failure {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Check(check) => Self::Check(check.into()),
            Failure::Unjudged { obligation, scenario } => {
                Self::Unjudged(wit::Unjudged { obligation, scenario })
            }
        }
    }
}

impl From<wit::Failure> for Failure {
    fn from(failure: wit::Failure) -> Self {
        match failure {
            wit::Failure::Check(check) => Self::Check(check.into()),
            wit::Failure::Unjudged(unjudged) => Self::Unjudged {
                obligation: unjudged.obligation,
                scenario: unjudged.scenario,
            },
        }
    }
}

impl From<Status> for wit::Status {
    fn from(status: Status) -> Self {
        match status {
            Status::Passed => Self::Passed,
            Status::Failed => Self::Failed,
            Status::Skipped => Self::Skipped,
        }
    }
}

impl From<wit::Status> for Status {
    fn from(status: wit::Status) -> Self {
        match status {
            wit::Status::Passed => Self::Passed,
            wit::Status::Failed => Self::Failed,
            wit::Status::Skipped => Self::Skipped,
        }
    }
}

impl From<Report> for wit::Report {
    fn from(report: Report) -> Self {
        Self {
            covered: report.covered,
            written: report.written,
        }
    }
}

impl From<wit::Report> for Report {
    fn from(report: wit::Report) -> Self {
        Self {
            covered: report.covered,
            written: report.written,
        }
    }
}

impl From<Task> for wit::Task {
    fn from(task: Task) -> Self {
        match task {
            Task::Init => Self::Init,
            Task::Build { assignment, failures } => Self::Build(wit::Build {
                assignment: assignment.into(),
                failures: failures.into_iter().map(Into::into).collect(),
            }),
            Task::Verify(assignment) => Self::Verify(assignment.into()),
        }
    }
}

impl From<wit::Task> for Task {
    fn from(task: wit::Task) -> Self {
        match task {
            wit::Task::Init => Self::Init,
            wit::Task::Build(build) => Self::Build {
                assignment: build.assignment.into(),
                failures: build.failures.into_iter().map(Into::into).collect(),
            },
            wit::Task::Verify(assignment) => Self::Verify(assignment.into()),
        }
    }
}

impl From<Outcome> for wit::Outcome {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Initialised => Self::Initialised,
            Outcome::Built(report) => Self::Built(report.into()),
            Outcome::Verified(verdict) => Self::Verified(verdict.into()),
        }
    }
}

impl From<wit::Outcome> for Outcome {
    fn from(outcome: wit::Outcome) -> Self {
        match outcome {
            wit::Outcome::Initialised => Self::Initialised,
            wit::Outcome::Built(report) => Self::Built(report.into()),
            wit::Outcome::Verified(verdict) => Self::Verified(verdict.into()),
        }
    }
}
