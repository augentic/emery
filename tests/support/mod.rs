//! Shared test harness and scripted capabilities for the CLI suites.

#![expect(dead_code, reason = "shared by suites that each use a subset")]

pub mod change_host;
pub mod faults;
pub mod files;
pub mod guest;
pub mod layout;
pub mod prefix;
pub mod provider;
pub mod storage;
pub mod store;
pub mod vcs;

mod envelope;

pub use envelope::envelope_bytes;
use omnia_sdk::command::Response;
pub use provider::{Provider, cli};
use serde_json::Value;

pub async fn cli_ok(provider: &Provider, argv: &[&str]) -> Response {
    let resp = cli(provider, argv).await;
    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    resp
}

pub async fn fail(provider: &Provider, argv: &[&str], exit: u8, code: &str) -> Value {
    let before = provider.storage.snapshot().await;
    let envelope = refuse(provider, argv, exit, code).await;
    assert_eq!(provider.storage.snapshot().await, before, "{code}: a refused run writes nothing");
    envelope
}

// Has the next read of change `id` answer the version the store holds, then
// another writer save `newer` over it.
pub async fn written_after_read(provider: &Provider, id: u64, newer: &Value) {
    written_after_nth_read(provider, id, 1, newer).await;
}

// As `written_after_read`, once the `nth` read of change `id` answers.
pub async fn written_after_nth_read(provider: &Provider, id: u64, nth: usize, newer: &Value) {
    let key = format!("change.{id}");
    let read = provider.storage.state(&key).await.expect("a pointer");
    store::resave_change(&provider.storage, id, newer).await;
    let written = provider.storage.state(&key).await.expect("a pointer");
    provider.storage.insert_state(&key, &read).await;
    provider.faults.after_nth_read(&key, nth, written);
}

// Has the next read of change `id` answer the version the store holds, then
// another run complete it with `proposal` delivered in `commit`.
pub async fn completed_after_read(provider: &Provider, id: u64, proposal: &str, commit: &str) {
    let key = format!("change.{id}");
    let read = provider.storage.state(&key).await.expect("a pointer");
    store::complete_change(&provider.storage, id, proposal, commit).await;
    let written = provider.storage.state(&key).await.expect("a pointer");
    provider.storage.insert_state(&key, &read).await;
    provider.faults.after_nth_read(&key, 1, written);
}

// The envelope of a refused run, whatever it wrote.
pub async fn refuse(provider: &Provider, argv: &[&str], exit: u8, code: &str) -> Value {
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
