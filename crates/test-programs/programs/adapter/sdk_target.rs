//! SDK-backed target adapter: builds as the scripted target does, and
//! verifies through `emery_sdk::target::verify` over what the script says
//! its code decided.
//!
//! Each replay of `ctx.replays()` the script names is handed to the SDK as
//! that scripted observation, or skip. One it does not name is run through
//! the script's harness, when it names one, in the verification's lend
//! through the host's `emery:toolchain`, and what the program printed is
//! handed over as observed; otherwise it is left unobserved. The SDK
//! compares, leaves the rest to the model's reading, and records who
//! decided each check.

#![cfg(target_arch = "wasm32")]

use std::path::Path;

use emery_adapter::spec::{Example, Observed};
use emery_adapter::target::Task as Asked;
use emery_sdk::target::{Command, Decided, Outcome, TargetAdapter, Task, VerifyContext};
use emery_sdk::{Error, server_error};
use test_programs::helpers::VERIFY_PROSE;
use test_programs::protocol::{Harness, ReplaySpec};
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
                let mut decided = spec.checks.iter().cloned().fold(Decided::new(), Decided::check);
                for replay in ctx.replays() {
                    let id = replay.contract.id.as_str();
                    decided = match (spec.replays.get(id), &spec.harness) {
                        (Some(ReplaySpec::Observed(observed)), _) => {
                            decided.observed(id, command, observed.clone())
                        }
                        (Some(ReplaySpec::Skipped(reason)), _) => {
                            decided.skipped(id, command, reason)
                        }
                        (None, Some(harness)) => {
                            match observe(&ctx, harness, &replay.example).await {
                                Ok(observed) => decided.observed(id, command, observed),
                                Err(reason) => decided.skipped(id, command, reason),
                            }
                        }
                        (None, None) => decided,
                    };
                }
                let _ = write(&ctx.workspace, &combined.target.verify_writes);
                emery_sdk::target::verify(&ctx, VERIFY_PROSE, decided, |_| Ok(Vec::new()))
                    .await
                    .map(Outcome::Verified)
            }
        }
    }
}

// What followed `example`'s stimulus over the lent candidate, as `harness`
// printed it, or why the replay did not run. The harness is handed the
// example's state and stimulus alone, never what must follow.
async fn observe(
    ctx: &VerifyContext, harness: &Harness, example: &Example,
) -> Result<Observed, String> {
    let stimulus = serde_json::json!({"given": example.given, "when": example.when});
    let command = Command::new(&harness.program)
        .args(harness.args.iter().cloned().chain([stimulus.to_string()]));
    let exit =
        ctx.run(&command).await.map_err(|error| format!("the harness was refused: {error}"))?;
    if !exit.success() {
        return Err(format!("the harness exited {:?}: {}", exit.code, exit.stderr.trim()));
    }
    serde_json::from_str(&exit.stdout)
        .map_err(|error| format!("the harness printed no observation ({error}): {}", exit.stdout))
}

emery_sdk::export_target!(Adapter);
