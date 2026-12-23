//! Driver for [`emery_sdk::survey::surfaces`], [`emery_sdk::survey::seams`] and
//! [`emery_sdk::survey::Survey::extract`]:
//! reads [`SurveyCommand`] JSON from argv and prints a [`Response`] as JSON on stdout.

#![cfg(target_arch = "wasm32")]

use emery_sdk::Context;
use emery_sdk::survey::Facts;
use test_programs::helpers::{SURVEY_PROSE, SURVEY_PROSE_OMIT_PROMPT, emit, err, ok, scenario};
use test_programs::protocol::{SurveyCommand, SurveyScenario};
use test_programs::seams;

omnia_sdk::command::export!(run);

async fn run() {
    match scenario::<SurveyCommand>() {
        SurveyCommand::Surfaces(scenario) => run_surfaces(&scenario).await,
        SurveyCommand::Seams(scenario) => emit(seams::run(&scenario).await).await,
        SurveyCommand::Mined(scenario) => emit(seams::mined(&scenario).await).await,
    }
}

async fn run_surfaces(scenario: &SurveyScenario) {
    let input = scenario.input.source_input();
    let ctx = Context::new(&scenario.adapter_id, input);
    let facts = Facts {
        modules: &scenario.facts.modules,
        text: &scenario.facts.text,
        files: &scenario.facts.files,
    };
    let docs = if scenario.omit_survey_prompt { SURVEY_PROSE_OMIT_PROMPT } else { SURVEY_PROSE };
    let response =
        match emery_sdk::survey::surfaces(&ctx, docs, &facts, scenario.check.into_fn()).await {
            Ok(inventory) => ok(inventory),
            Err(error) => err(&error),
        };
    emit(response).await;
}
