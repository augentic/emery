//! Driver for [`emery_sdk::target::verify`]: reads [`VerifyScenario`] JSON from
//! argv and prints a [`Response`] as JSON on stdout. A scenario naming
//! commands runs them through the context instead.

#![cfg(target_arch = "wasm32")]

use std::path::Path;

use emery_sdk::target::VerifyContext;
use test_programs::helpers::{
    VERIFY_PROSE, VERIFY_PROSE_OMIT_PROMPT, emit, err, ok, ran, scenario,
};
use test_programs::protocol::{VERIFY_WORKSPACE, VerifyCheck, VerifyOutcome, VerifyScenario};

omnia_sdk::command::export!(run);

async fn run() {
    let scenario: VerifyScenario = scenario();
    let ctx = VerifyContext::new(scenario.adapter_id, VERIFY_WORKSPACE, scenario.assignment)
        .with_grants(scenario.grants);
    if !scenario.commands.is_empty() {
        emit(ran(&scenario.commands, async |command| ctx.run(command).await).await).await;
        return;
    }
    let docs = if scenario.omit_verify_prompt { VERIFY_PROSE_OMIT_PROMPT } else { VERIFY_PROSE };
    let mut checks = 0_usize;
    let decided = scenario.decided.to_decided();
    let response = match emery_sdk::target::verify(&ctx, docs, decided, |verdict| {
        checks += 1;
        match scenario.check {
            VerifyCheck::None => Ok(Vec::new()),
            VerifyCheck::MembersList => {
                let manifest =
                    std::fs::read_to_string(Path::new(VERIFY_WORKSPACE).join("Cargo.toml"))
                        .map_err(|error| {
                            omnia_sdk::server_error!("reading `Cargo.toml`: {error}")
                        })?;
                let drifted =
                    verdict.unmet(&ctx.assignment).is_empty() && !manifest.contains("crates/*");
                Ok(drifted
                    .then(|| "- `Cargo.toml` lacks the members list".to_owned())
                    .into_iter()
                    .collect())
            }
            VerifyCheck::DirectoryAtManifest => {
                Err(omnia_sdk::bad_request!("a directory stands at `Cargo.toml`"))
            }
        }
    })
    .await
    {
        Ok(verdict) => ok(VerifyOutcome { verdict, checks }),
        Err(error) => err(&error),
    };
    emit(response).await;
}
