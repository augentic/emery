//! Test-only command guest that checks what environment the runtime grants the engine and an adapter.

#![cfg(target_arch = "wasm32")]

use emery_adapter::source::{self, SourceInput};
use omnia_sdk::command::Response;
use omnia_sdk::plugins::{self, Release, Source};
use test_programs::boundary::{ADAPTER, ENGINE_VAR, HOST_VAR};

omnia_sdk::command::export!(run);

async fn run() -> Response {
    // the host holds both variables, and grants only the engine's own
    let env = wasip3::cli::environment::get_environment();
    assert!(ENGINE_VAR.is_set_in(&env));
    assert!(!HOST_VAR.reaches(&env));

    // the adapter checks its own environment as it runs
    let release = Release {
        reference: ADAPTER.into(),
        registry: None,
        pin: None,
    };
    plugins::load(Source::Release(release))
        .await
        .expect("environment adapter loads")
        .expect("no conflict");
    let (id, _) = ADAPTER.split_once('@').expect("a versioned reference");
    source::extract(id, &SourceInput::value("probe", "")).await.expect("environment adapter ran");
    Response::success(format!("{ADAPTER} checked\n"))
}
