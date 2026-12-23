//! SDK-backed target adapter: builds as the scripted target does, and
//! verifies through `emery_sdk::target::verify` over what the script says
//! its code decided.
//!
//! Each replay of `ctx.replays()` the script names is handed to the SDK as
//! that scripted observation, or skip; one it does not name is left
//! unobserved. The SDK compares, leaves the rest to the model's reading,
//! and records who decided each check. Nothing is run.

#![cfg(target_arch = "wasm32")]

use std::path::Path;

use emery_adapter::target::Task as Asked;
use emery_sdk::target::{Decided, Outcome, TargetAdapter, Task};
use emery_sdk::{Error, server_error};
use test_programs::helpers::VERIFY_PROSE;
use test_programs::protocol::ReplaySpec;
use test_programs::script::{CombinedScript, ScriptCall};
use test_programs::script_io::{
    append_call, claim_build_attempt, claim_verify_attempt, held, read_state, write,
};

struct Adapter;

impl TargetAdapter for Adapter {
    async fn run(task: Task) -> Result<Outcome, Error> {
        let combined = read_state::<CombinedScript>();
        match task {
            Task::Init(ctx) => {
                append_call(&ScriptCall::TargetInit {
                    id: ctx.adapter_id,
                    workspace: ctx.workspace,
                });
                Ok(Outcome::Initialised)
            }
            Task::Build(ctx) => {
                append_call(&ScriptCall::TargetBuild {
                    id: ctx.adapter_id.clone(),
                    workspace: ctx.workspace.clone(),
                    assignment: Box::new(ctx.assignment.clone()),
                    failures: ctx.failures.clone(),
                    held: held(Path::new(&ctx.workspace), Path::new(&ctx.workspace)),
                });
                let asked = Asked::Build {
                    assignment: ctx.assignment,
                    failures: ctx.failures,
                };
                match combined.target.run_at(&asked, claim_build_attempt())? {
                    Outcome::Built(mut report) => {
                        if !combined.target.writes.is_empty() {
                            report.written = write(&ctx.workspace, &combined.target.writes);
                        }
                        Ok(Outcome::Built(report))
                    }
                    outcome => Err(server_error!("the script answered {outcome} to a build")),
                }
            }
            Task::Verify(ctx) => {
                append_call(&ScriptCall::TargetVerify {
                    id: ctx.adapter_id.clone(),
                    workspace: ctx.workspace.clone(),
                    assignment: Box::new(ctx.assignment.clone()),
                });
                let spec = combined
                    .target
                    .decided
                    .get(claim_verify_attempt())
                    .cloned()
                    .unwrap_or_default();

                // the ordinary checks the script decided, then each replay it names
                let command = spec.command.as_deref().unwrap_or("scripted replay");
                let ordinary = spec.checks.iter().cloned().fold(Decided::new(), Decided::check);
                let decided = ctx.replays().iter().fold(ordinary, |decided, replay| {
                    let id = replay.contract.id.as_str();
                    match spec.replays.get(id) {
                        Some(ReplaySpec::Observed(observed)) => {
                            decided.observed(id, command, observed.clone())
                        }
                        Some(ReplaySpec::Skipped(reason)) => decided.skipped(id, command, reason),
                        None => decided,
                    }
                });
                let _ = write(&ctx.workspace, &combined.target.verify_writes);
                emery_sdk::target::verify(&ctx, VERIFY_PROSE, decided, |_| Ok(Vec::new()))
                    .await
                    .map(Outcome::Verified)
            }
        }
    }
}

emery_sdk::export_target!(Adapter);
