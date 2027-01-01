//! Seeds and reads the local change store and the specifications CLI scenarios run over.

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::storage::Storage;

// The documents of the empty specification a new target's first commit holds.
pub const EMPTY_SPEC: &[u8] = b"{\n  \"requirements\": []\n}\n";
pub const EMPTY_DESIGN: &[u8] = b"{\n  \"decisions\": []\n}\n";
pub const EMPTY_CONTRACTS: &[u8] = b"{\n  \"contracts\": []\n}\n";

// `value` with each field name spelled as the host's: each hyphen an
// underscore, or, from the host, back.
fn respelled(value: &Value, from: char, to: char) -> Value {
    match value {
        Value::Object(fields) => fields
            .iter()
            .map(|(name, field)| (name.replace(from, &to.to_string()), respelled(field, from, to)))
            .collect(),
        Value::Array(items) => items.iter().map(|item| respelled(item, from, to)).collect(),
        other => other.clone(),
    }
}

async fn local(storage: &Storage) -> emery_change_local::Store {
    emery_change_local::Store::open(&storage.keyvalue(), storage.blobstore())
        .await
        .expect("the local change store opens")
}

// Saves `request`, a change request as the engine's JSON spells it, in the
// local change store over `storage`, as a new change. Returns its number.
pub async fn save_change(storage: &Storage, request: &Value) -> u64 {
    create(storage, request, None).await
}

// Saves `request` as a new change opened from change `of` as a milestone,
// as another run does. Returns its number.
pub async fn save_milestone(storage: &Storage, request: &Value, of: u64) -> u64 {
    create(storage, request, Some(of)).await
}

async fn create(storage: &Storage, request: &Value, milestone_of: Option<u64>) -> u64 {
    let typed: emery_engine::change::Request =
        serde_json::from_value(request.clone()).expect("a change request");
    typed.check().expect("a valid change request");
    let digest = typed.digest().expect("a digest");
    let saved = local(storage)
        .await
        .create(
            serde_json::from_value(respelled(request, '-', '_')).expect("a host request"),
            digest,
            milestone_of,
        )
        .await
        .expect("the change is saved");
    saved.id
}

// Saves `request` over change `id` at the version the store holds, as
// another writer does.
pub async fn resave_change(storage: &Storage, id: u64, request: &Value) {
    let typed: emery_engine::change::Request =
        serde_json::from_value(request.clone()).expect("a change request");
    let digest = typed.digest().expect("a digest");
    let store = local(storage).await;
    let version = store.read(id).await.expect("the change reads").version;
    store
        .update(
            id,
            &version,
            serde_json::from_value(respelled(request, '-', '_')).expect("a host request"),
            digest,
        )
        .await
        .expect("the change is saved");
}

// Completes change `id` with `proposal` delivered in `commit`, at the
// version the store holds, as another run does.
pub async fn complete_change(storage: &Storage, id: u64, proposal: &str, commit: &str) {
    let store = local(storage).await;
    let entry = store.read(id).await.expect("the change reads");
    let delivered = emery_change_host::store::Delivery {
        id,
        digest: entry.digest,
        proposal: proposal.to_owned(),
        commit: commit.to_owned(),
    };
    store.complete(delivered, &entry.version).await.expect("the change is completed");
}

// `request`, a change request as the engine's JSON spells it, with each
// field name as the host spells it.
pub fn host_spelled(request: &Value) -> Value {
    respelled(request, '-', '_')
}

// Publishes `version`, the bytes of one version of change `id` as the local
// store lays them out, as its current version, as an earlier Emery wrote it.
pub async fn seed_version(storage: &Storage, id: u64, version: &Value) {
    use omnia_wasi_blobstore::BlobStoreClient as _;

    let bytes = serde_json::to_vec(version).expect("a version");
    let hash = omnia::Digest::of(&bytes).to_string();
    storage
        .blobstore()
        .create_container("changes".to_owned())
        .await
        .expect("the container")
        .write_data(format!("{id}/{}", hash.replace(':', "-")), bytes.into(), None)
        .await
        .expect("the version is written")
        .expect("written");
    storage.insert_state(&format!("change.{id}"), hash.as_bytes()).await;
    storage.insert_state("change-number", id.to_string().as_bytes()).await;
}

// Change `id` as the local change store holds it, its request spelled as
// the engine's JSON spells it, beside `id`, `version`, `state` and `digest`.
pub async fn saved_change(storage: &Storage, id: u64) -> Value {
    let entry = local(storage).await.read(id).await.expect("the change reads");
    let mut entry = serde_json::to_value(entry).expect("an entry");
    entry["request"] = respelled(&entry["request"], '_', '-');
    entry
}

// The number the local change store gave its latest change, `0` before any.
pub async fn last_change(storage: &Storage) -> u64 {
    storage.state("change-number").await.map_or(0, |bytes| {
        String::from_utf8(bytes).expect("a decimal counter").parse().expect("a change number")
    })
}

// A change request for `target` authored at `authored_at` that turns the
// documents `current` holds into `proposed`. A record `proposed` holds that
// `current` lacks takes a placeholder, in order, so `proposed` should number
// it as resolution does: above the highest ID of its kind. One work item
// names every record the request holds.
pub fn request_between(
    target: &str, authored_at: &str, current: [&[u8]; 3], proposed: [&[u8]; 3],
) -> Value {
    const KINDS: [(&str, &str); 3] =
        [("requirements", "REQ-"), ("decisions", "ADR-"), ("contracts", "CON-")];
    let mut base = json!({"requirements": [], "decisions": [], "contracts": []});
    let mut after = base.clone();
    let mut placeholders = std::collections::BTreeMap::new();
    let mut records = Vec::new();
    for (at, (kind, prefix)) in KINDS.iter().enumerate() {
        let parsed = |bytes: &[u8]| -> Vec<Value> {
            let document: Value = serde_json::from_slice(bytes).expect("a document");
            document[*kind].as_array().cloned().unwrap_or_default()
        };
        let (old, new) = (parsed(current[at]), parsed(proposed[at]));
        let mut added = 0;
        for record in &new {
            let id = record["id"].as_str().expect("an id");
            match old.iter().find(|held| held["id"] == record["id"]) {
                Some(held) if held == record => {}
                Some(held) => {
                    base[*kind].as_array_mut().expect("a side").push(held.clone());
                    after[*kind].as_array_mut().expect("a side").push(record.clone());
                    records.push(id.to_owned());
                }
                None => {
                    added += 1;
                    let placeholder = format!("{prefix}NEW-{added}");
                    placeholders.insert(id.to_owned(), placeholder.clone());
                    let mut record = record.clone();
                    record["id"] = placeholder.clone().into();
                    after[*kind].as_array_mut().expect("a side").push(record);
                    records.push(placeholder);
                }
            }
        }
        for held in &old {
            if !new.iter().any(|record| record["id"] == held["id"]) {
                base[*kind].as_array_mut().expect("a side").push(held.clone());
                records.push(held["id"].as_str().expect("an id").to_owned());
            }
        }
    }
    for contract in after["contracts"].as_array_mut().expect("contracts") {
        for id in contract["requirements"].as_array_mut().expect("requirements") {
            if let Some(placeholder) = id.as_str().and_then(|id| placeholders.get(id)) {
                *id = placeholder.clone().into();
            }
        }
    }
    json!({
        "target": target, "authored-at": authored_at, "title": "Apply the proposal",
        "intent": "Apply the proposal.",
        "base": base, "proposed": after,
        "work-items": [{"id": "item-1", "title": "Apply the proposal",
            "description": "Apply the proposal.", "records": records}],
        "citations": [],
    })
}

// The id of a proposal with no contract, as the engine derives it.
pub fn proposal(target: &str, commit: &str, spec: &[u8], design: &[u8]) -> String {
    proposal_contracts(target, commit, [spec, design, EMPTY_CONTRACTS])
}

// A proposal's id, as the engine derives it.
pub fn proposal_contracts(
    target: &str, commit: &str, [spec, design, contracts]: [&[u8]; 3],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"emery proposal\n");
    for field in [target.as_bytes(), commit.as_bytes(), spec, design, contracts] {
        hasher.update(field.len().to_string().as_bytes());
        hasher.update(b"\n");
        hasher.update(field);
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}
