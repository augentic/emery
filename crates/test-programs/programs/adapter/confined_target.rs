//! Target adapter that reports, at every call, what the shipped grants let it reach.
//!
//! Each `run` puts its report to the model as one turn and acts on the
//! answer: a build fails upstream on [`UPSTREAM`], and a verification fails
//! its checks on [`FAIL`]. `metadata` declares the preopens it sees as its
//! `emery-version` when registered as [`METADATA_ID`]. It writes nothing
//! there, since a filesystem call in a synchronous export traps.

#![cfg(target_arch = "wasm32")]

use emery_adapter::target::{Outcome, Report, Status, Task};
use emery_sdk::target::export::{self, Guest};
use omnia_sdk::Error;
use omnia_sdk::model::{Message, Request, Role};
use test_programs::confined::{
    FAIL, METADATA_ID, UPSTREAM, declared, observe, preopens, write_lent,
};
use test_programs::script::passing;

struct Adapter;

impl Guest for Adapter {
    fn metadata(id: export::AdapterId) -> export::TargetMetadata {
        let mut metadata = emery_sdk::target::metadata();
        if id == METADATA_ID {
            metadata.emery_version = Some(declared(&preopens()));
        }
        export::TargetMetadata::from(metadata)
    }

    async fn run(
        _: export::AdapterId, workspace: String, task: export::Task,
    ) -> Result<export::Outcome, export::Error> {
        let task = Task::from(task);
        let outcome = match task {
            Task::Init => {
                let report = observe("init", Some(&workspace));
                reported(&report).await?;
                written(&workspace, "probe/init.txt", &report)?;
                Outcome::Initialised
            }
            Task::Build { assignment, failures } => {
                let name = if failures.is_empty() { "build" } else { "repair" };
                let report = observe(name, Some(&workspace));
                if reported(&report).await? == UPSTREAM {
                    return Err(Error::bad_gateway("probe", "the probe failed upstream").into());
                }
                let path = format!("probe/{name}.txt");
                written(&workspace, &path, &report)?;
                Outcome::Built(Report {
                    covered: assignment.obligations().map(str::to_owned).collect(),
                    written: vec![path],
                })
            }
            Task::Verify(assignment) => {
                let report = observe("verify", Some(&workspace));
                let status =
                    if reported(&report).await? == FAIL { Status::Failed } else { Status::Passed };
                let mut verdict = passing(&assignment);
                for check in &mut verdict.checks {
                    check.status = status;
                    check.output.clone_from(&report);
                }
                Outcome::Verified(verdict)
            }
        };
        Ok(outcome.into())
    }
}

// Puts `report` to the model as one turn, answering what it said.
async fn reported(report: &str) -> Result<String, Error> {
    let reply = Request::builder()
        .messages(vec![Message {
            role: Role::User,
            content: report.to_owned(),
        }])
        .build()
        .complete()
        .await?
        .map_err(|exhausted| Error::server_error("probe", format!("{exhausted:?}")))?;
    Ok(reply.answer)
}

fn written(workspace: &str, path: &str, report: &str) -> Result<(), Error> {
    write_lent(workspace, path, report)
        .map_err(|err| Error::server_error("probe", format!("writing `{path}`: {err}")))
}

emery_sdk::target::export::export!(Adapter with_types_in emery_sdk::target::export);
