//! Seeds staging and revision trees for CLI scenarios.

use emery_engine::{RUN_KEY, STAGED_CONTAINER, STAGED_KEY};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::files::Files;
use super::storage::Storage;

pub fn seed(files: &Files, spec: &[u8], design: &[u8], plan: &[u8]) -> String {
    files.seed(spec, design, plan)
}

// The documents of the empty pair a new target's first commit holds.
pub const EMPTY_SPEC: &[u8] = b"{\n  \"emery\": 11,\n  \"requirements\": []\n}\n";
pub const EMPTY_DESIGN: &[u8] = b"{\n  \"emery\": 11,\n  \"decisions\": []\n}\n";

// Stages `spec` and `design` for `target` as a run of `specify` would,
// under the target's next run number, drafted over `commit` with the result
// branch at `result`, `None` for absent. Returns the proposal's id.
pub async fn stage(
    storage: &Storage, target: &str, commit: &str, result: Option<&str>, spec: &[u8], design: &[u8],
) -> String {
    let id = proposal(target, commit, spec, design);
    let run = next_run(storage, target).await;
    documents(storage, &id, run, spec, design, b"{}").await;
    let record = ready(run, &id, target, commit, result);
    storage.insert_state(&slot(target), record.as_bytes()).await;
    id
}

// Writes one run's documents of proposal `id`, as staging writes them.
pub async fn documents(
    storage: &Storage, id: &str, run: u64, spec: &[u8], design: &[u8], citations: &[u8],
) {
    for (name, body) in
        [("spec.json", spec), ("design.json", design), ("citations.json", citations)]
    {
        storage.insert_object(STAGED_CONTAINER, &format!("{id}/{run}/{name}"), body).await;
    }
}

// The record of run `run`, which staged proposal `id` for `target`.
pub fn ready(run: u64, id: &str, target: &str, commit: &str, result: Option<&str>) -> String {
    let mut binding = json!({ "target": target, "commit": commit });
    if let Some(result) = result {
        binding["result"] = result.into();
    }
    json!({ "state": "ready", "run": run, "id": id, "binding": binding }).to_string()
}

// The record of run `run`, which claimed its target and has not finished.
pub fn drafting(run: u64) -> String {
    json!({ "state": "drafting", "run": run }).to_string()
}

// The run number `target`'s counter handed out last, `0` before any run.
pub async fn last_run(storage: &Storage, target: &str) -> u64 {
    storage.state(&run_key(target)).await.map_or(0, |bytes| {
        String::from_utf8(bytes).expect("a decimal counter").parse().expect("a run number")
    })
}

// Takes `target`'s next run number, as a claim does.
pub async fn next_run(storage: &Storage, target: &str) -> u64 {
    let run = last_run(storage, target).await + 1;
    storage.insert_state(&run_key(target), run.to_string().as_bytes()).await;
    run
}

// The key `target`'s staged record is kept under.
pub fn slot(target: &str) -> String {
    format!("{STAGED_KEY}.{target}")
}

// The key `target`'s run counter is kept under.
pub fn run_key(target: &str) -> String {
    format!("{RUN_KEY}.{target}")
}

// The record at `target`'s slot whatever the run's state, `None` when no
// run has claimed the target.
pub async fn record(storage: &Storage, target: &str) -> Option<Value> {
    let raw = storage.state(&slot(target)).await?;
    Some(serde_json::from_slice(&raw).expect("staged record JSON"))
}

// A proposal's id, as the engine derives it.
pub fn proposal(target: &str, commit: &str, spec: &[u8], design: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"emery proposal\n");
    for field in [target.as_bytes(), commit.as_bytes(), spec, design] {
        hasher.update(field.len().to_string().as_bytes());
        hasher.update(b"\n");
        hasher.update(field);
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

pub fn revision(spec: &[u8], design: &[u8], plan: &[u8]) -> String {
    let mut hasher = Sha256::new();
    for body in [spec, design, plan] {
        hasher.update((body.len() as u64).to_be_bytes());
        hasher.update(body);
    }
    hex::encode(hasher.finalize())
}
