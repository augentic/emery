//! Seeds staging and revision trees for CLI scenarios.

use emery_engine::{STAGED_CONTAINER, STAGED_KEY};
use sha2::{Digest as _, Sha256};

use super::files::Files;
use super::storage::Storage;

pub fn seed(files: &Files, spec: &[u8], design: &[u8], plan: &[u8]) -> String {
    files.seed(spec, design, plan)
}

// Stages `spec` and `design` for `target` as `specify` would, drafted over
// `commit` with the result branch at `result`, `None` for absent. Returns
// the proposal's id.
pub async fn stage(
    storage: &Storage, target: &str, commit: Option<&str>, result: Option<&str>, spec: &[u8],
    design: &[u8],
) -> String {
    let id = proposal(target, commit, spec, design);
    storage.insert_object(STAGED_CONTAINER, &format!("{id}/spec.json"), spec).await;
    storage.insert_object(STAGED_CONTAINER, &format!("{id}/design.json"), design).await;
    storage.insert_object(STAGED_CONTAINER, &format!("{id}/citations.json"), b"{}").await;
    let mut binding = serde_json::json!({ "target": target });
    if let Some(commit) = commit {
        binding["commit"] = commit.into();
    }
    if let Some(result) = result {
        binding["result"] = result.into();
    }
    let record = serde_json::json!({ "id": id, "binding": binding }).to_string();
    storage.insert_state(&slot(target), record.as_bytes()).await;
    id
}

// The key `target`'s staged record is kept under.
pub fn slot(target: &str) -> String {
    format!("{STAGED_KEY}.{target}")
}

// A proposal's id, as the engine derives it.
pub fn proposal(target: &str, commit: Option<&str>, spec: &[u8], design: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"emery proposal\n");
    for field in [target.as_bytes(), commit.unwrap_or("").as_bytes(), spec, design] {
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
