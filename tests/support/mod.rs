//! Shared test harness and scripted capabilities for the CLI suites.

#![expect(dead_code, reason = "shared by suites that each use a subset")]

pub mod faults;
pub mod files;
pub mod github;
pub mod guest;
pub mod prefix;
pub mod provider;
pub mod storage;
pub mod store;
pub mod vcs;

use omnia_sdk::command::Response;
pub use provider::{Provider, cli};
use serde_json::Value;

pub async fn cli_ok(provider: &Provider, argv: &[&str]) -> Response {
    let resp = cli(provider, argv).await;
    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    resp
}

// Guest tracing lines precede the fatal JSON envelope on stderr.
pub fn envelope_bytes(stderr: &[u8]) -> &[u8] {
    let text = std::str::from_utf8(stderr).expect("utf-8 stderr");
    for marker in ["\n{\n  \"error\"", "\n{\"error\"", "{\n  \"error\""] {
        if let Some(idx) = text.rfind(marker) {
            let start = idx + usize::from(marker.starts_with('\n'));
            return &stderr[start..];
        }
    }
    let Some(start) = text.rfind('{') else {
        return stderr;
    };
    &stderr[start..]
}

pub async fn fail(provider: &Provider, argv: &[&str], exit: u8, code: &str) -> Value {
    let before = provider.storage.snapshot().await;
    let envelope = refuse(provider, argv, exit, code).await;
    assert_eq!(provider.storage.snapshot().await, before, "{code}: a refused run writes nothing");
    envelope
}

// The envelope of a run refused once it claimed `target`. The run took the
// target's next run number, left its `drafting` claim, and pruned the
// documents of the proposal staged before it, and wrote nothing else.
pub async fn fail_claimed(
    provider: &Provider, argv: &[&str], exit: u8, code: &str, target: &str,
) -> Value {
    let mut expected = provider.storage.snapshot().await;
    let run = store::last_run(&provider.storage, target).await + 1;
    if let Some(prior) = storage::staged(&provider.storage, target).await {
        let documents = format!(
            "{}/{}/{}/",
            emery_engine::STAGED_CONTAINER,
            prior["id"].as_str().expect("an id"),
            prior["run"]
        );
        expected.objects.retain(|name, _| !name.starts_with(&documents));
    }
    expected.state.insert(store::run_key(target), run.to_string().into_bytes());
    expected
        .state
        .insert(store::slot(target), format!(r#"{{"state":"drafting","run":{run}}}"#).into_bytes());

    let envelope = refuse(provider, argv, exit, code).await;
    assert_eq!(
        provider.storage.snapshot().await,
        expected,
        "{code}: a run refused after its claim leaves the claim alone"
    );
    envelope
}

async fn refuse(provider: &Provider, argv: &[&str], exit: u8, code: &str) -> Value {
    let mut json = vec!["emery", "--format", "json"];
    json.extend(argv.iter().skip(1).copied());
    let resp = cli(provider, &json).await;
    assert_eq!(resp.exit, exit, "{code}: {}", String::from_utf8_lossy(&resp.stderr));
    assert!(
        resp.stdout.is_empty(),
        "{code}: a failure writes nothing to stdout: {}",
        String::from_utf8_lossy(&resp.stdout)
    );
    let envelope: Value =
        serde_json::from_slice(envelope_bytes(&resp.stderr)).expect("one JSON envelope");
    assert_eq!(envelope["error"], code, "{envelope}");
    assert_eq!(envelope["exit-code"], exit, "{envelope}");
    envelope
}
