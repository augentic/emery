//! Verifies the roadmap review through the shipped `emery roadmap` command, and its pin, recheck, saved and refined breakdown, GitHub destination gate, publication, and trace of affected issues through the engine guest driver.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use emery_engine::roadmap::{
    CONTAINER, DESTINATION_MOVED, Destination, HEAD_KEY, PROJECTION_KEY, Pin,
};
use emery_engine::vcs::{PROJECT, REVISION, TargetRef};
use omnia_sdk::bad_gateway;
use omnia_sdk::command::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use support::github::{
    Exchange, ISSUE_ID, ISSUE_URL, ITEM_ID, PROJECT as BOARD, PROJECT_ID, PROJECT_URL, REPOSITORY,
    Resolved, issue_id, issue_url, item_id,
};
use support::provider::{Provider, evidence, requirement};
use support::storage::staged;
use support::store::{documents, drafting, next_run, proposal, ready, record, seed, slot, stage};
use support::vcs::{HEAD, entry};
use support::{cli, envelope_bytes};
use test_programs::ENGINE_ROADMAP;

// The project target, `repository = "."`, under the name `builder`.
const PROJECT_CONFIG: &str = "tests/build/project.toml";
const TARGET: &str = "builder";
// The argv of a `specify` run over the scripted source `docs`.
const SPECIFY: [&str; 5] = ["emery", "specify", "acme:docs@1.0.0", "--config", PROJECT_CONFIG];

// A commit the checkout does not stand at, and the tip of a result branch
// an operator published.
const ELSEWHERE: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
const PUBLISHED: &str = "e1f2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4";

// The order-export pair, and the amendment it is proposed into.
const PAIR_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const PAIR_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
const PROPOSED_SPEC: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");
const PROPOSED_DESIGN: &[u8] = include_bytes!("../design/order-export/proposed/design.json");
const EMPTY_DESIGN: &[u8] = b"{\n  \"emery\": 11,\n  \"decisions\": []\n}\n";

// The version-control calls that would write a commit, a branch, or a repository.
const WRITES: [&str; 5] = ["commit ", "label ", "init ", "clone ", "pushed "];

// The name a target's one roadmap is stored and marked under.
const LINEAGE: &str = "default";
// A revision id no draft saved.
const UNSAVED: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[derive(Serialize)]
#[serde(rename_all = "kebab-case", tag = "op")]
enum Scenario {
    Pin { target: TargetRef },
    Recheck { pin: Pin },
    Draft { target: TargetRef },
    Refine { target: TargetRef, revision: String, feedback: Option<String> },
    Load { target: String, revision: String },
    Destination { target: String, destination: Destination },
    Create { target: String, destination: Destination, title: String, body: String },
    Add { target: String, destination: Destination, issue: String },
    Publish { target: TargetRef, revision: String, destination: Destination },
    Trace { target: TargetRef, revision: String },
}

// The operator's feedback asking for the order-export work as one item.
const COMBINE: &str = "Combine the export changes into one item.";

fn refine_of(revision: &str, feedback: &str) -> Scenario {
    Scenario::Refine {
        target: project_target(),
        revision: revision.to_owned(),
        feedback: Some(feedback.to_owned()),
    }
}

const fn draft_of(target: TargetRef) -> Scenario {
    Scenario::Draft { target }
}

fn load_of(target: &str, revision: &str) -> Scenario {
    Scenario::Load {
        target: target.to_owned(),
        revision: revision.to_owned(),
    }
}

#[derive(Debug, Deserialize)]
struct PinnedView {
    pin: Pin,
    base: PairView,
    proposed: PairView,
    changes: Vec<ChangeView>,
}

#[derive(Debug, Deserialize)]
struct PairView {
    spec: SpecView,
    design: DesignView,
}

#[derive(Debug, Deserialize)]
struct SpecView {
    requirements: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct DesignView {
    decisions: Vec<Value>,
}

// A change as an envelope lists it; a pinned change also carries its
// records, which these assertions do not read.
#[derive(Debug, Deserialize)]
struct ChangeView {
    operation: String,
    id: String,
}

fn listed(changes: &[ChangeView]) -> Vec<String> {
    changes.iter().map(|change| format!("{} {}", change.operation, change.id)).collect()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct SavedView {
    revision: String,
    breakdown: BreakdownView,
    covered: Vec<ChangeView>,
    uncovered: Vec<ChangeView>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct BreakdownView {
    version: u32,
    lineage: String,
    pin: Pin,
    parent: Option<String>,
    changes: Vec<ChangeView>,
    items: Vec<ItemView>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct ItemView {
    id: String,
    title: String,
    outcome: String,
    done_when: Vec<String>,
    records: Vec<ReferenceView>,
    flagged: Option<String>,
}

impl ItemView {
    fn records(&self) -> Vec<String> {
        self.records.iter().map(|record| format!("{} {}", record.effect, record.id)).collect()
    }
}

impl BreakdownView {
    fn ids(&self) -> Vec<&str> {
        self.items.iter().map(|item| item.id.as_str()).collect()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct QuestionView {
    ask: String,
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "outcome")]
enum RefinedView {
    Saved(Box<SavedView>),
    Asked { revision: String, question: QuestionView },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "outcome")]
enum DraftedView {
    Saved(Box<SavedView>),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReferenceView {
    id: String,
    effect: String,
}

#[derive(Debug, Deserialize)]
struct Rechecked {
    rechecked: String,
}

#[derive(Debug, Deserialize)]
struct Refusal {
    error: String,
    message: String,
}

impl Refusal {
    fn assert_mentions(&self, fragment: &str) {
        assert!(self.message.contains(fragment), "expected `{fragment}` in `{}`", self.message);
    }
}

fn project_target() -> TargetRef {
    TargetRef {
        name: TARGET.to_owned(),
        repository: Some(PROJECT.to_owned()),
    }
}

fn bootstrap_target() -> TargetRef {
    TargetRef {
        name: TARGET.to_owned(),
        repository: None,
    }
}

// The model's first breakdown of the order-export amendment: the CSV
// retirement alone, and the JSON count with its decision, held to the
// unchanged permission rule.
fn breakdown_answer() -> String {
    json!({ "items": [csv_item(), json_item()] }).to_string()
}

fn csv_item() -> Value {
    json!({
        "title": "Remove CSV export",
        "outcome": "Operators can no longer download their visible orders as CSV.",
        "done_when": ["A request for the CSV export returns no orders"],
        "records": ["REQ-001"],
    })
}

fn json_item() -> Value {
    json!({
        "title": "Report the visible-order count in JSON",
        "outcome": "The JSON export reports how many visible orders it includes.",
        "done_when": [
            "Two visible orders export with a count of 2",
            "No visible orders export with a count of 0",
            "An operator without export permission is denied without any orders",
        ],
        "records": ["REQ-002", "ADR-001", "REQ-003"],
    })
}

// A provider over the project checkout, whose head holds the order-export
// pair and no result branch, and whose model gives `answers`.
fn holding_answering<T: Into<String>>(answers: impl IntoIterator<Item = T>) -> Provider {
    let provider = Provider::answering(answers);
    provider.files.holds_bytes(REVISION, "spec/spec.json", PAIR_SPEC);
    provider.files.holds_bytes(REVISION, "spec/design.json", PAIR_DESIGN);
    provider
}

fn holding() -> Provider {
    holding_answering(Vec::<String>::new())
}

// The order-export amendment staged over the checkout's head of `provider`;
// returns the proposal's id.
async fn stage_order_export(provider: &Provider) -> String {
    stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await
}

async fn staged_order_export() -> (Provider, String) {
    let provider = holding();
    let id = stage_order_export(&provider).await;
    (provider, id)
}

// Runs one driver operation, holding it to write no commit, branch, or
// repository.
async fn run(provider: &Provider, scenario: Scenario) -> Response {
    let payload = serde_json::to_string(&scenario).expect("scenario JSON");
    let resp = provider.drive(ENGINE_ROADMAP, [payload]).await;
    let writes: Vec<String> = provider
        .vcs
        .calls()
        .into_iter()
        .filter(|call| WRITES.iter().any(|write| call.starts_with(write)))
        .collect();
    assert!(writes.is_empty(), "the review writes no repository: {writes:?}");
    resp
}

// Runs one driver operation, holding it to write no storage either.
async fn drive(provider: &Provider, scenario: Scenario) -> Response {
    let before = provider.storage.snapshot().await;
    let resp = run(provider, scenario).await;
    assert_eq!(provider.storage.snapshot().await, before, "the operation writes no storage");
    resp
}

fn is_head_key(key: &str) -> bool {
    key.starts_with(&format!("{HEAD_KEY}."))
}

fn head_key() -> String {
    format!("{HEAD_KEY}.{TARGET}.{LINEAGE}")
}

fn head_record(revision: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({ "revision": revision })).expect("head JSON")
}

// Drafts a breakdown, holding it to write the roadmap's head and the one
// revision it names, and nothing else: no staged proposal, pair, or branch.
async fn drafted(provider: &Provider, target: TargetRef) -> SavedView {
    let (stdout, revision) = saves(provider, draft_of(target)).await;
    let DraftedView::Saved(saved) = serde_json::from_slice(&stdout).expect("a saved draft");
    assert_eq!(saved.revision, revision);
    *saved
}

// Refines the revision `revision` from `feedback`, holding the refinement
// to save as a draft does.
async fn refined(provider: &Provider, revision: &str, feedback: &str) -> SavedView {
    let (stdout, saved_as) = saves(provider, refine_of(revision, feedback)).await;
    let RefinedView::Saved(saved) = serde_json::from_slice(&stdout).expect("the refined view")
    else {
        panic!("a saved refinement: {}", String::from_utf8_lossy(&stdout));
    };
    assert_eq!(saved.revision, saved_as);
    assert_eq!(saved.breakdown.parent.as_deref(), Some(revision), "it names what it refined");
    *saved
}

async fn refine_refused(provider: &Provider, revision: &str, exit: u8, code: &str) -> Refusal {
    let resp = drive(provider, refine_of(revision, COMBINE)).await;
    parse_refusal(&resp, exit, code)
}

// Runs `scenario`, holding it to write the roadmap's head and the one
// revision it names; returns its stdout and that revision.
async fn saves(provider: &Provider, scenario: Scenario) -> (Vec<u8>, String) {
    let before = provider.storage.snapshot().await;
    let resp = run(provider, scenario).await;
    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    let saved: Value = serde_json::from_slice(&resp.stdout).expect("the saved view");
    let revision = saved["revision"].as_str().expect("a saved revision").to_owned();

    let after = provider.storage.snapshot().await;
    let object = format!("{CONTAINER}/{revision}.json");
    assert_eq!(
        changed(&before.state, &after.state),
        [head_key()],
        "only the roadmap's head changes"
    );
    assert_eq!(after.state[&head_key()], head_record(&revision));
    assert_eq!(changed(&before.objects, &after.objects), [object], "only the revision is added");
    (resp.stdout, revision)
}

fn changed(before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let keys: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    keys.into_iter().filter(|key| before.get(*key) != after.get(*key)).cloned().collect()
}

async fn draft_refused(provider: &Provider, target: TargetRef, exit: u8, code: &str) -> Refusal {
    let resp = run(provider, draft_of(target)).await;
    parse_refusal(&resp, exit, code)
}

async fn loaded(provider: &Provider, revision: &str) -> Value {
    let resp = drive(provider, load_of(TARGET, revision)).await;
    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    serde_json::from_slice(&resp.stdout).expect("the loaded view")
}

async fn roadmap_untouched(provider: &Provider) {
    let snapshot = provider.storage.snapshot().await;
    assert!(
        !snapshot.state.keys().any(|key| is_head_key(key)),
        "no head is moved: {:?}",
        snapshot.state.keys()
    );
    assert!(provider.storage.list_objects(CONTAINER).await.is_empty(), "no revision is saved");
}

async fn pinned(provider: &Provider, target: TargetRef) -> PinnedView {
    let resp = drive(provider, Scenario::Pin { target }).await;
    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    serde_json::from_slice(&resp.stdout).expect("the pinned view")
}

async fn pin_refused(provider: &Provider, target: TargetRef, exit: u8, code: &str) -> Refusal {
    let resp = drive(provider, Scenario::Pin { target }).await;
    parse_refusal(&resp, exit, code)
}

async fn recheck_ok(provider: &Provider, pin: Pin) {
    let expected = pin.proposal().to_owned();
    let resp = drive(provider, Scenario::Recheck { pin }).await;
    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    let outcome: Rechecked = serde_json::from_slice(&resp.stdout).expect("recheck outcome");
    assert_eq!(outcome.rechecked, expected);
}

async fn recheck_refused(provider: &Provider, pin: Pin, exit: u8, code: &str) -> Refusal {
    let resp = drive(provider, Scenario::Recheck { pin }).await;
    parse_refusal(&resp, exit, code)
}

fn parse_refusal(resp: &Response, exit: u8, code: &str) -> Refusal {
    assert_eq!(resp.exit, exit, "{code}: {}", String::from_utf8_lossy(&resp.stderr));
    assert!(resp.stdout.is_empty(), "{code}: a refusal writes nothing to stdout");
    let refusal: Refusal =
        serde_json::from_slice(envelope_bytes(&resp.stderr)).expect("one JSON refusal");
    assert_eq!(refusal.error, code, "{refusal:?}");
    refusal
}

// --- drafting ---

// The order-export amendment is pinned and broken down into two items: the
// CSV retirement, and the JSON count with its decision under the unchanged
// permission rule. The saved revision reads back the same, with no model
// turn, even once a later `specify` has cleared the proposal.
#[tokio::test]
async fn order_export() {
    let mut provider = holding_answering([breakdown_answer()]);
    let id = stage_order_export(&provider).await;

    let saved = drafted(&provider, project_target()).await;

    let breakdown = &saved.breakdown;
    assert_eq!(breakdown.pin.proposal(), id);
    assert_eq!(breakdown.pin.target(), &project_target());
    assert_eq!(breakdown.pin.commit(), HEAD);
    assert_eq!(breakdown.pin.result(), None);
    assert_eq!(listed(&breakdown.changes), ["retire REQ-001", "change REQ-002", "change ADR-001"]);
    assert_eq!((breakdown.version, breakdown.lineage.as_str()), (2, LINEAGE));
    assert_eq!(breakdown.parent, None);

    let [csv, json] = &breakdown.items[..] else {
        panic!("two items: {:?}", breakdown.items);
    };
    assert_eq!((csv.id.as_str(), csv.title.as_str()), ("ITEM-001", "Remove CSV export"));
    assert_eq!(csv.records(), ["retire REQ-001"]);
    assert_eq!(json.id, "ITEM-002");
    assert_eq!(json.records(), ["change REQ-002", "change ADR-001", "keep REQ-003"]);
    assert_eq!(json.done_when.len(), 3);
    assert_ne!(json.outcome, "");
    assert_eq!(listed(&saved.covered), listed(&breakdown.changes));
    assert!(saved.uncovered.is_empty(), "{saved:?}");
    provider.model.assert_exhausted();

    // the revision reads back whole, with no model turn
    let reloaded = loaded(&provider, &saved.revision).await;
    assert_eq!(reloaded["breakdown"]["items"][1]["id"], "ITEM-002");
    recheck_ok(&provider, breakdown.pin.clone()).await;

    provider.source.evidence.insert("docs".to_owned(), Err(bad_gateway!("the adapter exploded")));
    assert_eq!(cli(&provider, &SPECIFY).await.exit, 4);
    assert_eq!(loaded(&provider, &saved.revision).await, reloaded);
    provider.model.assert_exhausted();
}

// A change no item names is reported as uncovered, not invented.
#[tokio::test]
async fn uncovered() {
    let provider = holding_answering([json!({ "items": [json_item()] }).to_string()]);
    stage_order_export(&provider).await;

    let saved = drafted(&provider, project_target()).await;

    assert_eq!(listed(&saved.covered), ["change REQ-002", "change ADR-001"]);
    assert_eq!(listed(&saved.uncovered), ["retire REQ-001"]);
    provider.model.assert_exhausted();
}

// A change in a field no summary line carries, here a requirement's
// trigger, still reaches the model as both sides state it.
#[tokio::test]
async fn trigger_change() {
    let mut item = json_item();
    item["records"] = json!(["REQ-002"]);
    let provider = holding_answering([json!({ "items": [item] }).to_string()]);
    let mut spec: Value = serde_json::from_slice(PAIR_SPEC).expect("spec JSON");
    spec["requirements"][1]["trigger"]["http"]["path"] = json!("/orders/export.json");
    let spec = serde_json::to_vec_pretty(&spec).expect("spec JSON");
    stage(&provider.storage, TARGET, HEAD, None, &spec, PAIR_DESIGN).await;

    let saved = drafted(&provider, project_target()).await;

    assert_eq!(listed(&saved.covered), ["change REQ-002"]);
    let brief = provider.model.seen()[0].messages.join("\n");
    for path in ["/orders/export/json", "/orders/export.json"] {
        assert!(brief.contains(path), "the brief carries `{path}`: {brief}");
    }
    provider.model.assert_exhausted();
}

// A record the proposal neither states nor retires, an id the model
// gives, and an item that changes nothing, are findings the model repairs
// before anything is saved.
#[tokio::test]
async fn corrected() {
    let mut unknown = csv_item();
    unknown["records"] = json!(["REQ-001", "REQ-009"]);
    unknown["id"] = json!("ITEM-001");
    let mut constraint = json_item();
    constraint["records"] = json!(["REQ-003"]);
    let rejected = json!({ "items": [unknown, constraint] }).to_string();
    let provider = holding_answering([rejected, breakdown_answer()]);
    stage_order_export(&provider).await;

    let saved = drafted(&provider, project_target()).await;

    let exchanges = provider.model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the first answer is rejected");
    assert!(correction.contains("item 1 names `REQ-009`"), "{correction}");
    assert!(correction.contains("item 1 gives the id `ITEM-001`"), "{correction}");
    assert!(correction.contains("item 2 names no record the proposal adds"), "{correction}");
    assert_eq!(saved.breakdown.items.len(), 2);
    provider.model.assert_exhausted();
}

// Answers that never pass the checks, or never have the answer's shape,
// save nothing. A draft no feedback guides has nothing to ask about.
#[tokio::test]
async fn refused_answers() {
    let mut unknown = csv_item();
    unknown["records"] = json!(["REQ-009"]);
    let unguided = json!({ "question": { "ask": "clarify", "text": "Which grouping?" } });
    let cases = [
        (json!({ "items": [unknown] }).to_string(), 1, "exhausted"),
        (unguided.to_string(), 1, "exhausted"),
        ("not a breakdown".to_owned(), 3, "invalid"),
    ];
    for (answer, exit, code) in cases {
        let provider = holding_answering([answer]);
        stage_order_export(&provider).await;

        let resp = drive(&provider, draft_of(project_target())).await;

        parse_refusal(&resp, exit, code);
        provider.model.assert_exhausted();
    }
}

// A later `specify` claiming the target while the model answers leaves
// the pin standing on nothing, and nothing is saved.
#[tokio::test]
async fn superseded() {
    let provider = holding_answering([breakdown_answer()]);
    stage_order_export(&provider).await;
    provider.faults.after_read(&slot(TARGET), drafting(2));

    draft_refused(&provider, project_target(), 2, "nothing-staged").await;

    roadmap_untouched(&provider).await;
    let later = record(&provider.storage, TARGET).await.expect("the later claim");
    assert_eq!(later, serde_json::from_str::<Value>(&drafting(2)).expect("record JSON"));
    provider.model.assert_exhausted();
}

// Another draft moving the head while the model answers keeps its head,
// and this draft's revision is not left behind.
#[tokio::test]
async fn head_moved() {
    let provider = holding_answering([breakdown_answer()]);
    stage_order_export(&provider).await;
    provider.faults.after_read(&head_key(), head_record(UNSAVED));

    let refusal = draft_refused(&provider, project_target(), 5, "conflict").await;

    refusal.assert_mentions(&format!("revision `{UNSAVED}`"));
    assert_eq!(provider.storage.state(&head_key()).await, Some(head_record(UNSAVED)));
    assert!(provider.storage.list_objects(CONTAINER).await.is_empty(), "nothing is saved");
}

// A second draft of the roadmap replaces the head, names the revision it
// replaced, and numbers its items above every earlier one; the earlier
// revision still reads.
#[tokio::test]
async fn redrafted() {
    let provider = holding_answering([breakdown_answer(), breakdown_answer()]);
    stage_order_export(&provider).await;

    let first = drafted(&provider, project_target()).await;
    let second = drafted(&provider, project_target()).await;

    assert_eq!(second.breakdown.parent.as_deref(), Some(first.revision.as_str()));
    let ids: Vec<&str> = second.breakdown.items.iter().map(|item| item.id.as_str()).collect();
    assert_eq!(ids, ["ITEM-003", "ITEM-004"]);
    assert_eq!(loaded(&provider, &first.revision).await["revision"], first.revision);
    provider.model.assert_exhausted();
}

// A revision another target saved, or none did, is not found; a malformed
// id or target is refused.
#[tokio::test]
async fn unsaved_revisions() {
    let provider = holding_answering([breakdown_answer()]);
    stage_order_export(&provider).await;
    let saved = drafted(&provider, project_target()).await;

    for (target, revision, exit, code) in [
        (TARGET, UNSAVED, 2, "not_found"),
        ("other", saved.revision.as_str(), 2, "not_found"),
        (TARGET, "not-an-id", 1, "bad_request"),
        ("Not Kebab", saved.revision.as_str(), 1, "bad_request"),
    ] {
        let resp = drive(&provider, load_of(target, revision)).await;
        parse_refusal(&resp, exit, code);
    }
    provider.model.assert_exhausted();
}

// --- refining ---

// The JSON item, kept under `id`, now covering the CSV retirement too.
fn combined_item(id: &str) -> Value {
    let mut item = json_item();
    item["id"] = json!(id);
    item["title"] = json!("Replace CSV export with a counted JSON export");
    item["records"] = json!(["REQ-001", "REQ-002", "ADR-001", "REQ-003"]);
    item
}

// The refinement `COMBINE` asks for: the JSON item takes over the CSV
// retirement, and the CSV item is flagged.
fn merge_answer() -> String {
    json!({
        "items": [combined_item("ITEM-002")],
        "flagged": [{ "id": "ITEM-001", "reason": "ITEM-002 now covers the CSV retirement" }],
    })
    .to_string()
}

fn kept(mut item: Value, id: &str) -> Value {
    item["id"] = json!(id);
    item
}

// A provider holding the order-export breakdown as the roadmap's head,
// whose model then gives `answers`; returns the head's revision.
async fn drafted_answering<T: Into<String>>(
    answers: impl IntoIterator<Item = T>,
) -> (Provider, String) {
    let answers = std::iter::once(breakdown_answer()).chain(answers.into_iter().map(Into::into));
    let provider = holding_answering(answers);
    stage_order_export(&provider).await;
    let revision = drafted(&provider, project_target()).await.revision;
    (provider, revision)
}

// Combining the two items keeps the JSON item's id on the combined work,
// which covers the CSV retirement and keeps the permission rule, and flags
// the CSV item with its content. No new id is allocated, and the revision
// refined still reads.
#[tokio::test]
async fn merged() {
    let (provider, first) = drafted_answering([merge_answer()]).await;

    let saved = refined(&provider, &first, COMBINE).await;

    let breakdown = &saved.breakdown;
    assert_eq!(breakdown.ids(), ["ITEM-002", "ITEM-001"]);
    let [json, csv] = &breakdown.items[..] else {
        panic!("two items: {:?}", breakdown.items);
    };
    assert_eq!(
        json.records(),
        ["retire REQ-001", "change REQ-002", "change ADR-001", "keep REQ-003"]
    );
    assert_eq!(json.title, "Replace CSV export with a counted JSON export");
    assert_eq!(json.flagged, None);
    assert_eq!(csv.flagged.as_deref(), Some("ITEM-002 now covers the CSV retirement"));
    assert_eq!(
        (csv.title.as_str(), csv.records()),
        ("Remove CSV export", vec!["retire REQ-001".to_owned()])
    );
    assert_eq!(listed(&saved.covered), listed(&breakdown.changes));
    assert!(saved.uncovered.is_empty(), "{saved:?}");
    assert_eq!(loaded(&provider, &first).await["revision"], first);

    let brief = provider.model.seen()[1].messages.join("\n");
    for fragment in [COMBINE, &format!("Revision `{first}`"), "\"id\":\"ITEM-001\""] {
        assert!(brief.contains(fragment), "the brief carries `{fragment}`: {brief}");
    }
    provider.model.assert_exhausted();
}

// A flagged item covers nothing, so a change only it names is uncovered.
#[tokio::test]
async fn flagged_uncovered() {
    let flag_csv = json!({
        "items": [kept(json_item(), "ITEM-002")],
        "flagged": [{ "id": "ITEM-001", "reason": "The operator defers the CSV retirement" }],
    });
    let (provider, first) = drafted_answering([flag_csv.to_string()]).await;

    let saved = refined(&provider, &first, "Set the CSV removal aside.").await;

    assert_eq!(listed(&saved.uncovered), ["retire REQ-001"]);
    provider.model.assert_exhausted();
}

// Splitting the JSON item keeps its id on the part the answer names and
// numbers the other above every id the roadmap held.
#[tokio::test]
async fn split() {
    let mut count = kept(json_item(), "ITEM-002");
    count["records"] = json!(["REQ-002", "REQ-003"]);
    let mut decision = json_item();
    decision["title"] = json!("Record the count decision");
    decision["records"] = json!(["ADR-001"]);
    let answer = json!({ "items": [kept(csv_item(), "ITEM-001"), count, decision] });
    let (provider, first) = drafted_answering([answer.to_string()]).await;

    let saved = refined(&provider, &first, "Split the decision from the count.").await;

    assert_eq!(saved.breakdown.ids(), ["ITEM-001", "ITEM-002", "ITEM-003"]);
    assert_eq!(saved.breakdown.items[2].records(), ["change ADR-001"]);
    assert!(saved.uncovered.is_empty(), "{saved:?}");
    provider.model.assert_exhausted();
}

// Retitling and reordering keep every id, and the items follow the
// answer's order.
#[tokio::test]
async fn renamed() {
    let mut csv = kept(csv_item(), "ITEM-001");
    csv["title"] = json!("Retire the CSV export");
    let answer = json!({ "items": [kept(json_item(), "ITEM-002"), csv] });
    let (provider, first) = drafted_answering([answer.to_string()]).await;

    let saved = refined(&provider, &first, "Put the JSON work first; say retire.").await;

    assert_eq!(saved.breakdown.ids(), ["ITEM-002", "ITEM-001"]);
    assert_eq!(saved.breakdown.items[1].title, "Retire the CSV export");
    provider.model.assert_exhausted();
}

// An item left unaccounted for, an id given twice, an id the breakdown
// does not hold, an id moved to work sharing none of its changes, a
// flag reason over more than one line, and an unknown record are findings
// the model repairs before anything is saved.
#[tokio::test]
async fn refine_corrected() {
    let mut unknown_record = kept(json_item(), "ITEM-002");
    unknown_record["records"] = json!(["REQ-002", "ADR-001", "REQ-009"]);
    let rejected = json!({
        "items": [unknown_record, kept(csv_item(), "ITEM-002")],
        "flagged": [{ "id": "ITEM-009", "reason": "No longer\nneeded" }],
    });
    let (provider, first) = drafted_answering([rejected.to_string(), merge_answer()]).await;

    let saved = refined(&provider, &first, COMBINE).await;

    let exchanges = provider.model.exchanges();
    let correction = exchanges[1].outcome.as_ref().expect_err("the first answer is rejected");
    for finding in [
        "`ITEM-001` is not accounted for",
        "`ITEM-002` is given 2 times",
        "flagged item 1 gives `ITEM-009`, which the breakdown does not hold",
        "flagged item 1 `reason` spans more than one line",
        "item 2 keeps `ITEM-002` but names none of the changes it named before",
        "item 1 names `REQ-009`",
    ] {
        assert!(correction.contains(finding), "`{finding}` in {correction}");
    }
    assert_eq!(saved.breakdown.ids(), ["ITEM-002", "ITEM-001"]);
    provider.model.assert_exhausted();
}

// Answers that never pass the checks save nothing, and the head stands.
#[tokio::test]
async fn refine_refused_answers() {
    let unaccounted = json!({ "items": [kept(json_item(), "ITEM-002")] });
    let (provider, first) = drafted_answering([unaccounted.to_string()]).await;

    refine_refused(&provider, &first, 1, "exhausted").await;

    assert_eq!(provider.storage.state(&head_key()).await, Some(head_record(&first)));
    provider.model.assert_exhausted();
}

// A revision that is not the head, a roadmap with no head, and blank
// feedback are refused before the model is asked.
#[tokio::test]
async fn refine_stale() {
    let (provider, first) = drafted_answering(Vec::<String>::new()).await;
    let refusal = refine_refused(&provider, UNSAVED, 5, "conflict").await;
    refusal.assert_mentions(&format!("is revision `{first}`"));
    let resp = drive(&provider, refine_of(&first, "  ")).await;
    parse_refusal(&resp, 1, "bad_request");
    provider.model.assert_exhausted();

    let (provider, _) = staged_order_export().await;
    refine_refused(&provider, UNSAVED, 2, "not_found").await;
    roadmap_untouched(&provider).await;
}

// Another draft moving the head while the model answers keeps its head,
// and the refinement's revision is not left behind.
#[tokio::test]
async fn refine_head_moved() {
    let (provider, first) = drafted_answering([merge_answer()]).await;
    provider.faults.after_read(&head_key(), head_record(UNSAVED));

    let resp = run(&provider, refine_of(&first, COMBINE)).await;

    parse_refusal(&resp, 5, "conflict").assert_mentions(&format!("revision `{UNSAVED}`"));
    assert_eq!(provider.storage.state(&head_key()).await, Some(head_record(UNSAVED)));
    assert_eq!(provider.storage.list_objects(CONTAINER).await.len(), 1, "only the draft stands");
    provider.model.assert_exhausted();
}

// A later `specify` claiming the target while the model answers leaves
// the refinement nothing to stand on, and the head stands.
#[tokio::test]
async fn refine_superseded() {
    let (provider, first) = drafted_answering([merge_answer()]).await;
    provider.faults.after_read(&slot(TARGET), drafting(2));

    let resp = run(&provider, refine_of(&first, COMBINE)).await;

    parse_refusal(&resp, 2, "nothing-staged");
    assert_eq!(provider.storage.state(&head_key()).await, Some(head_record(&first)));
    assert_eq!(provider.storage.list_objects(CONTAINER).await.len(), 1, "only the draft stands");
    provider.model.assert_exhausted();
}

// Feedback that would change an obligation, or that the records cannot
// ground, comes back as a question; nothing is saved.
#[tokio::test]
async fn obligation_feedback() {
    for ask in ["specify", "clarify"] {
        let text = "Keeping the CSV export changes REQ-001, which the proposal retires.";
        let answer = json!({ "question": { "ask": ask, "text": text } });
        let (provider, first) = drafted_answering([answer.to_string()]).await;

        let resp = drive(&provider, refine_of(&first, "Keep the CSV export after all.")).await;

        assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
        let RefinedView::Asked { revision, question } =
            serde_json::from_slice(&resp.stdout).expect("the refined view")
        else {
            panic!("a question: {}", String::from_utf8_lossy(&resp.stdout));
        };
        assert_eq!(
            (revision.as_str(), question.ask.as_str(), question.text.as_str()),
            (first.as_str(), ask, text)
        );
        assert!(staged(&provider.storage, TARGET).await.is_some(), "the proposal stands");
        provider.model.assert_exhausted();
    }
}

// --- pinning ---

// A new target's proposal is pinned against the empty pair its first commit
// holds.
#[tokio::test]
async fn bootstrap() {
    let provider = Provider::idle();
    provider.started(TARGET);
    stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

    let view = pinned(&provider, bootstrap_target()).await;

    assert_eq!(listed(&view.changes), ["add REQ-002", "add REQ-003", "add ADR-001"]);
    assert!(view.base.spec.requirements.is_empty(), "{view:?}");
    assert!(view.base.design.decisions.is_empty(), "{view:?}");
    assert_eq!(view.proposed.spec.requirements.len(), 2, "{view:?}");
    assert_eq!(view.proposed.design.decisions.len(), 1, "{view:?}");
}

// Nothing staged for the target is nothing to review, whatever another
// target has staged; nothing falls back to the current pair.
#[tokio::test]
async fn nothing_staged() {
    let provider = holding();
    stage(&provider.storage, "other", HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

    let refusal = pin_refused(&provider, project_target(), 2, "nothing-staged").await;

    refusal.assert_mentions(&format!("target `{TARGET}`"));
    assert!(staged(&provider.storage, "other").await.is_some(), "another target's stands");
}

// A proposal drafted over another commit, or before the result branch was
// published over the same one, is stale.
#[tokio::test]
async fn stale() {
    let provider = holding();
    stage(&provider.storage, TARGET, ELSEWHERE, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    let refusal = pin_refused(&provider, project_target(), 1, "proposal-stale").await;
    refusal.assert_mentions(&format!("`{ELSEWHERE}`"));

    let provider = holding();
    provider.vcs.labelleds.script(".", Ok(PUBLISHED.to_owned()));
    provider.vcs.descends.script(".", Ok(true));
    stage(&provider.storage, TARGET, PUBLISHED, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    pin_refused(&provider, project_target(), 1, "proposal-stale").await;
}

// What `build` refuses of the target, the review refuses too, before it
// reads any proposal.
#[tokio::test]
async fn unreviewable_targets() {
    let provider = Provider::idle();
    seed(
        &provider.files,
        include_bytes!("build/spec.json"),
        include_bytes!("build/design.json"),
        include_bytes!("build/plan.json"),
    );
    stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    pin_refused(&provider, project_target(), 1, "spec-legacy").await;

    let provider = Provider::idle();
    provider.files.holds(REVISION, "src/lib.rs", "pub fn orders() {}\n");
    pin_refused(&provider, project_target(), 1, "target-unmanaged").await;

    // the checkout holds commits the published result branch lacks
    let provider = holding();
    provider.vcs.labelleds.script(".", Ok(PUBLISHED.to_owned()));
    provider.vcs.descends.script(".", Ok(false));
    provider.vcs.descends.script(".", Ok(true));
    stage(&provider.storage, TARGET, PUBLISHED, Some(PUBLISHED), PROPOSED_SPEC, PROPOSED_DESIGN)
        .await;
    pin_refused(&provider, project_target(), 1, "checkout-ahead").await;
}

// A `specify` that clears the slot and then fails, or finds nothing to
// change, leaves no older proposal to pin; one refused before it clears
// the slot leaves the proposal pinnable.
#[tokio::test]
async fn after_specify() {
    let (mut provider, _) = staged_order_export().await;
    provider.source.evidence.insert("docs".to_owned(), Err(bad_gateway!("the adapter exploded")));
    assert_eq!(cli(&provider, &SPECIFY).await.exit, 4);
    pin_refused(&provider, project_target(), 2, "nothing-staged").await;

    let (mut provider, _) = staged_order_export().await;
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![requirement(
            "orders.export-json",
            "An authorized operator can download their visible orders as JSON.",
        )])),
    );
    let resp = cli(&provider, &SPECIFY).await;
    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    pin_refused(&provider, project_target(), 2, "nothing-staged").await;

    let (provider, id) = staged_order_export().await;
    assert_eq!(cli(&provider, &["emery", "specify", "--config", PROJECT_CONFIG]).await.exit, 1);
    assert_eq!(pinned(&provider, project_target()).await.pin.proposal(), id);
}

// --- rechecking ---

// A slot a later `specify` cleared leaves nothing for the pin to stand on.
#[tokio::test]
async fn recheck_cleared() {
    let (mut provider, _) = staged_order_export().await;
    let view = pinned(&provider, project_target()).await;

    provider.source.evidence.insert("docs".to_owned(), Err(bad_gateway!("the adapter exploded")));
    assert_eq!(cli(&provider, &SPECIFY).await.exit, 4);

    recheck_refused(&provider, view.pin, 2, "nothing-staged").await;
}

// Another proposal staged over the same standing stops the pinned review,
// naming both, and is never selected in its place.
#[tokio::test]
async fn recheck_replaced() {
    let (provider, id) = staged_order_export().await;
    let view = pinned(&provider, project_target()).await;

    let replacement =
        stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, EMPTY_DESIGN).await;
    let refusal = recheck_refused(&provider, view.pin, 1, "proposal-stale").await;

    refusal.assert_mentions(&format!("proposal `{id}`"));
    refusal.assert_mentions(&format!("proposal `{replacement}`"));
}

// The same proposal restaged once the result branch was published at the
// same commit carries the pinned id, and still stops the pinned review.
#[tokio::test]
async fn recheck_restaged() {
    let (provider, id) = staged_order_export().await;
    let view = pinned(&provider, project_target()).await;

    provider.vcs.labelleds.script(".", Ok(HEAD.to_owned()));
    let restaged =
        stage(&provider.storage, TARGET, HEAD, Some(HEAD), PROPOSED_SPEC, PROPOSED_DESIGN).await;
    assert_eq!(restaged, id, "the id does not name the result branch's standing");

    let refusal = recheck_refused(&provider, view.pin, 1, "proposal-stale").await;
    refusal.assert_mentions("is no longer staged");
}

// The target moving beneath an unchanged slot stops the pinned review.
#[tokio::test]
async fn recheck_moved() {
    let (provider, _) = staged_order_export().await;
    let view = pinned(&provider, project_target()).await;

    provider.vcs.labelleds.script(".", Ok(HEAD.to_owned()));

    let refusal = recheck_refused(&provider, view.pin, 1, "proposal-stale").await;
    refusal.assert_mentions("now stands at");
}

#[tokio::test]
async fn published_proposal() {
    let (provider, _) = staged_order_export().await;
    let view = pinned(&provider, project_target()).await;
    provider.vcs.labelleds.script(".", Ok(PUBLISHED.to_owned()));
    provider.vcs.commit_with_parents(".", &support::vcs::entry(PUBLISHED, "published"), &[HEAD]);
    provider.files.holds_bytes(REVISION, "spec/spec.json", PROPOSED_SPEC);
    provider.files.holds_bytes(REVISION, "spec/design.json", PROPOSED_DESIGN);
    pin_refused(&provider, project_target(), 1, "proposal-stale").await;
    recheck_refused(&provider, view.pin, 1, "proposal-stale").await;
}

// --- GitHub destination ---

// The issue title and body the gated writes send.
const TITLE: &str = "Remove CSV export";
const BODY: &str = "Operators can no longer download their visible orders as CSV.";

fn named() -> Destination {
    Destination {
        project: BOARD,
        repository: REPOSITORY.to_owned(),
    }
}

fn destination_of() -> Scenario {
    Scenario::Destination {
        target: TARGET.to_owned(),
        destination: named(),
    }
}

fn create_of(title: &str, body: &str) -> Scenario {
    Scenario::Create {
        target: TARGET.to_owned(),
        destination: named(),
        title: title.to_owned(),
        body: body.to_owned(),
    }
}

fn add_of() -> Scenario {
    Scenario::Add {
        target: TARGET.to_owned(),
        destination: named(),
        issue: ISSUE_ID.to_owned(),
    }
}

// Runs one destination operation over exactly `exchanges`, holding it to
// write no storage, working copy, or `spec/`, and to send the operations
// `sent` and no others.
async fn gated(
    provider: &Provider, scenario: Scenario, exchanges: impl IntoIterator<Item = Exchange>,
    sent: &[&str],
) -> Response {
    let before = provider.github.sent().len();
    let stored = provider.storage.snapshot().await;
    provider.github.expect(exchanges);
    let resp = drive(provider, scenario).await;
    provider.github.assert_exhausted();
    assert_eq!(provider.github.sent()[before..], *sent, "the GitHub requests sent");
    assert_eq!(provider.storage.snapshot().await, stored, "no storage write");
    assert!(provider.files.writes().is_empty(), "no `spec/` write");
    assert!(provider.files.worktree_writes().is_empty(), "no working-copy write");
    resp
}

fn ok_json(resp: &Response) -> Value {
    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    serde_json::from_slice(&resp.stdout).expect("one JSON answer")
}

// The destination as GitHub resolves it from `resolved`.
async fn resolved_destination(provider: &Provider, resolved: &Resolved) -> Value {
    let resp = gated(provider, destination_of(), [Exchange::resolve(resolved)], &["Resolve"]).await;
    ok_json(&resp)
}

// A write through the destination, refused with `code` before any write
// request: only the resolves of the destination and of the gate's recheck,
// as `resolves` lists them, are sent.
async fn write_refused(
    provider: &Provider, scenario: Scenario, resolves: &[Resolved], exit: u8, code: &str,
) -> Refusal {
    let exchanges: Vec<Exchange> = resolves.iter().map(Exchange::resolve).collect();
    let sent = vec!["Resolve"; exchanges.len()];
    let resp = gated(provider, scenario, exchanges, &sent).await;
    parse_refusal(&resp, exit, code)
}

fn private_repository() -> Resolved {
    Resolved {
        repository_visibility: "PRIVATE".to_owned(),
        ..Resolved::default()
    }
}

// The destination resolves with both visibilities and flags the issues of
// a public repository behind a private board; each write rechecks it
// before going through, and nothing is stored.
#[tokio::test]
async fn resolved_destinations() {
    let provider = Provider::idle();
    let resolved = Resolved::default();

    let answer = resolved_destination(&provider, &resolved).await;
    assert_eq!(answer["target"], TARGET);
    assert_eq!(answer["requested"], json!({"project": BOARD, "repository": REPOSITORY}));
    assert_eq!(answer["repository"]["name"], REPOSITORY);
    assert_eq!(answer["repository"]["visibility"], "public");
    assert_eq!(answer["project"]["visibility"], "private");
    assert_eq!(answer["public-issues"], true);
    let private = resolved_destination(&provider, &private_repository()).await;
    assert_eq!(private["public-issues"], false);

    let issue = gated(
        &provider,
        create_of(TITLE, BODY),
        [Exchange::resolve(&resolved), Exchange::resolve(&resolved), Exchange::create(TITLE, BODY)],
        &["Resolve", "Resolve", "Create"],
    )
    .await;
    assert_eq!(ok_json(&issue), json!({ "id": ISSUE_ID, "url": ISSUE_URL }));

    let added = gated(
        &provider,
        add_of(),
        [Exchange::resolve(&resolved), Exchange::resolve(&resolved), Exchange::membership()],
        &["Resolve", "Resolve", "Membership"],
    )
    .await;
    assert_eq!(ok_json(&added), json!({ "item": ITEM_ID }));
}

// A destination whose visibility cannot be verified, from an answer that
// lacks it or a read that fails, is refused before any write.
#[tokio::test]
async fn unverified_visibility() {
    let provider = Provider::idle();
    let resolved = Resolved::default();

    let mut unstated = Exchange::resolve(&resolved);
    unstated.response["data"]["repository"]
        .as_object_mut()
        .expect("the repository")
        .remove("visibility");
    for failing in [unstated, Exchange::resolve(&resolved).answered(503)] {
        let resp = gated(&provider, create_of(TITLE, BODY), [failing.clone()], &["Resolve"]).await;
        parse_refusal(&resp, 4, "bad_gateway");

        let resp = gated(
            &provider,
            create_of(TITLE, BODY),
            [Exchange::resolve(&resolved), failing],
            &["Resolve", "Resolve"],
        )
        .await;
        parse_refusal(&resp, 4, "bad_gateway");
    }
}

// A repository or project that resolves to another node between the
// destination's resolve and a write's recheck stops the write, naming the
// new node.
#[tokio::test]
async fn changed_destination() {
    let provider = Provider::idle();
    let cases = [
        (
            create_of(TITLE, BODY),
            "R_2",
            Resolved {
                repository_id: "R_2".to_owned(),
                ..Resolved::default()
            },
        ),
        (
            add_of(),
            "PVT_2",
            Resolved {
                project_id: "PVT_2".to_owned(),
                ..Resolved::default()
            },
        ),
    ];
    for (scenario, node, moved) in cases {
        let refusal =
            write_refused(&provider, scenario, &[Resolved::default(), moved], 5, "conflict").await;
        refusal.assert_mentions("changed during the run");
        refusal.assert_mentions(&format!("to `{node}`"));
        refusal.assert_mentions("nothing was sent");
    }
}

// A credential in the outgoing title or body is refused before the write
// rechecks or sends anything, and the refusal never repeats it.
#[tokio::test]
async fn secret_in_issue() {
    let provider = Provider::idle();
    let token = format!("ghp_{}", "a1".repeat(18));

    for (field, scenario) in [
        ("title", create_of(&format!("Rotate {token}"), BODY)),
        ("body", create_of(TITLE, &format!("The key is {token}."))),
    ] {
        let resp =
            gated(&provider, scenario, [Exchange::resolve(&Resolved::default())], &["Resolve"])
                .await;
        assert!(!String::from_utf8_lossy(&resp.stderr).contains(&token), "the value stays out");
        let refusal = parse_refusal(&resp, 1, "secret-detected");
        refusal.assert_mentions(&format!("the issue {field} carries a GitHub token"));
    }
}

// A malformed request is refused before GitHub is asked anything.
#[tokio::test]
async fn malformed_destination() {
    let provider = Provider::idle();
    let malformed = [
        Destination {
            repository: "sandbox".to_owned(),
            ..named()
        },
        Destination {
            repository: "-disposable/sandbox".to_owned(),
            ..named()
        },
        Destination {
            project: 0,
            ..named()
        },
    ];
    for destination in malformed {
        let scenario = Scenario::Destination {
            target: TARGET.to_owned(),
            destination,
        };
        let resp = gated(&provider, scenario, [], &[]).await;
        parse_refusal(&resp, 1, "bad_request");
    }
}

// --- publishing ---

// The issue numbers GitHub gives the CSV and JSON items' issues.
const CSV_ISSUE: u32 = 21;
const JSON_ISSUE: u32 = 22;

fn publish_of(revision: &str) -> Scenario {
    Scenario::Publish {
        target: project_target(),
        revision: revision.to_owned(),
        destination: named(),
    }
}

fn projection_key() -> String {
    format!("{PROJECTION_KEY}.{TARGET}.{LINEAGE}")
}

fn digest(kind: &str, parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("emery roadmap {kind}\n").as_bytes());
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

// The word every marker of the target's roadmap carries on the scripted project.
fn roadmap_word() -> String {
    digest("lineage", &[PROJECT_ID, TARGET, LINEAGE])
}

fn item_word(item: &str) -> String {
    digest("item", &[PROJECT_ID, TARGET, LINEAGE, item])
}

fn marker(item: &str) -> String {
    format!("<!-- emery-roadmap v1 lineage {} item {} -->", roadmap_word(), item_word(item))
}

// The body an item publishes as: its outcome, conditions, references, and
// marker.
fn body(item: &Value, id: &str, references: &[&str]) -> String {
    let mut body = format!("{}\n\n## Done when\n\n", item["outcome"].as_str().expect("an outcome"));
    for condition in item["done_when"].as_array().expect("conditions") {
        writeln!(body, "- {}", condition.as_str().expect("a condition")).expect("a string");
    }
    body.push_str("\n## Emery references\n\n");
    for reference in references {
        writeln!(body, "- {reference}").expect("a string");
    }
    write!(body, "\nWork item `{id}` for Emery target `{TARGET}`.\n\n{}\n", marker(id))
        .expect("a string");
    body
}

fn csv_body() -> String {
    body(&csv_item(), "ITEM-001", &["Withdraws `REQ-001`"])
}

fn json_body() -> String {
    body(
        &json_item(),
        "ITEM-002",
        &["Changes `REQ-002`", "Changes `ADR-001`", "Preserves `REQ-003`"],
    )
}

fn csv_title() -> String {
    csv_item()["title"].as_str().expect("a title").to_owned()
}

fn json_title() -> String {
    json_item()["title"].as_str().expect("a title").to_owned()
}

// Creating and adding an item's issue: each write behind its destination
// recheck.
fn creates(title: &str, body: &str, number: u32) -> [Exchange; 4] {
    creates_in(&Resolved::default(), title, body, number)
}

// As `creates`, where the destination resolves from `resolved`.
fn creates_in(resolved: &Resolved, title: &str, body: &str, number: u32) -> [Exchange; 4] {
    [
        Exchange::resolve(resolved),
        Exchange::create_numbered(title, body, number),
        Exchange::resolve(resolved),
        Exchange::membership_numbered(number),
    ]
}

// The opening of a publication: the destination's resolve, then, for a
// roadmap with no state, the search for its markers.
fn opening(first: bool) -> Vec<Exchange> {
    opening_in(&Resolved::default(), first)
}

fn opening_in(resolved: &Resolved, first: bool) -> Vec<Exchange> {
    let mut exchanges = vec![Exchange::resolve(resolved)];
    if first {
        exchanges.push(Exchange::find(&roadmap_word(), &[], false));
    }
    exchanges
}

// A publication creating and adding both order-export issues, after
// `opening(first)`.
fn publishes_both(first: bool) -> Vec<Exchange> {
    publishes_both_in(&Resolved::default(), first)
}

fn publishes_both_in(resolved: &Resolved, first: bool) -> Vec<Exchange> {
    let mut exchanges = opening_in(resolved, first);
    exchanges.extend(creates_in(resolved, &csv_title(), &csv_body(), CSV_ISSUE));
    exchanges.extend(creates_in(resolved, &json_title(), &json_body(), JSON_ISSUE));
    exchanges
}

// A provider whose roadmap head is the order-export breakdown; returns the
// head's revision.
async fn publishable() -> (Provider, String) {
    drafted_answering(Vec::<String>::new()).await
}

// Runs one publication over exactly `exchanges`, holding it to take no
// model turn, to write no repository, `spec/`, or working copy, and to
// change no storage but the roadmap's publishing state.
async fn publishing(
    provider: &Provider, revision: &str, exchanges: impl IntoIterator<Item = Exchange>,
) -> Response {
    publishing_beside(provider, revision, exchanges, &[]).await
}

// As `publishing`, where another run also writes the keys `others`.
async fn publishing_beside(
    provider: &Provider, revision: &str, exchanges: impl IntoIterator<Item = Exchange>,
    others: &[String],
) -> Response {
    let exchanges: Vec<Exchange> = exchanges.into_iter().collect();
    let expected: Vec<String> =
        exchanges.iter().map(|exchange| exchange.operation.clone()).collect();
    let sent_before = provider.github.sent().len();
    let turns = provider.model.seen().len();
    let before = provider.storage.snapshot().await;
    provider.github.expect(exchanges);

    let resp = run(provider, publish_of(revision)).await;

    provider.github.assert_exhausted();
    assert_eq!(provider.github.sent()[sent_before..], expected, "the GitHub requests sent");
    assert_eq!(provider.model.seen().len(), turns, "no model turn");
    assert!(provider.files.writes().is_empty(), "no `spec/` write");
    assert!(provider.files.worktree_writes().is_empty(), "no working-copy write");
    let after = provider.storage.snapshot().await;
    let changed_keys = changed(&before.state, &after.state);
    assert!(
        changed_keys.iter().all(|key| *key == projection_key() || others.contains(key)),
        "only the publishing state changes: {changed_keys:?}"
    );
    assert_eq!(changed(&before.objects, &after.objects), Vec::<String>::new());
    resp
}

// The publishing state as stored.
async fn projection(provider: &Provider) -> Option<Value> {
    let bytes = provider.storage.state(&projection_key()).await?;
    Some(serde_json::from_slice(&bytes).expect("publishing state JSON"))
}

fn progress(published: &Value) -> Vec<String> {
    published["items"]
        .as_array()
        .expect("the items")
        .iter()
        .map(|item| {
            format!(
                "{} {}",
                item["id"].as_str().unwrap_or(""),
                item["progress"].as_str().unwrap_or("")
            )
        })
        .collect()
}

fn creates_sent(provider: &Provider) -> usize {
    provider.github.sent().iter().filter(|operation| *operation == "Create").count()
}

// A first publication searches the repository for the roadmap's markers,
// then creates each item's issue once and puts it on the project, saving
// each step. Publishing the same revision again writes nothing and asks
// GitHub only to resolve the destination.
#[tokio::test]
async fn publish_new() {
    let (provider, revision) = publishable().await;
    let exchanges = publishes_both(true);

    let published = ok_json(&publishing(&provider, &revision, exchanges).await);

    assert_eq!(published["revision"], revision);
    assert_eq!(published["repository"], REPOSITORY);
    assert_eq!(published["project"], PROJECT_URL);
    assert_eq!(progress(&published), ["ITEM-001 published", "ITEM-002 published"]);
    assert_eq!(published["items"][0]["issue"]["url"], issue_url(CSV_ISSUE));
    assert_eq!(published["items"][1]["project-item"], item_id(JSON_ISSUE));
    assert_eq!(published["flagged"], json!([]));
    assert_eq!(published["uncovered"], json!([]));

    let state = projection(&provider).await.expect("the publishing state");
    assert_eq!(
        (state["project"].as_str(), state["repository"].as_str()),
        (Some(PROJECT_ID), Some("R_1"))
    );
    let csv = &state["items"][0];
    assert_eq!(csv["phase"], "published");
    assert_eq!(csv["content"]["body"], csv_body());
    assert_eq!(state["version"], 3);
    assert_eq!(csv["content"]["records"]["REQ-001"]["effect"], "retire");
    assert_eq!(
        csv["content"]["records"]["REQ-001"]["fingerprint"].as_str().map(str::len),
        Some(64)
    );
    let json = &state["items"][1]["content"]["records"];
    let effects: Vec<String> = json
        .as_object()
        .expect("records")
        .iter()
        .map(|(id, record)| format!("{} {id}", record["effect"].as_str().unwrap_or("")))
        .collect();
    assert_eq!(effects, ["change ADR-001", "change REQ-002", "keep REQ-003"]);

    // a clean repeat is write-free
    let before = provider.storage.snapshot().await;
    let repeated = ok_json(&publishing(&provider, &revision, opening(false)).await);
    assert_eq!(provider.storage.snapshot().await, before, "a clean repeat writes nothing");
    assert_eq!(repeated, published);
    assert_eq!(creates_sent(&provider), 2);
    provider.model.assert_exhausted();
}

// A lost create answer leaves the item pending. Resuming finds the one
// issue carrying its marker, adds it to the project once a read finds no
// card, and goes on; the issue is created once.
#[tokio::test]
async fn lost_create() {
    let (provider, revision) = publishable().await;
    let resolved = Resolved::default();
    let mut lost = opening(true);
    lost.extend([
        Exchange::resolve(&resolved),
        Exchange::create_numbered(&csv_title(), &csv_body(), CSV_ISSUE).answered(503),
    ]);

    let resp = publishing(&provider, &revision, lost).await;

    let refusal = parse_refusal(&resp, 4, "bad_gateway");
    refusal.assert_mentions("`ITEM-001` pending-create");
    refusal.assert_mentions("`ITEM-002` unattempted");
    assert_eq!(projection(&provider).await.expect("state")["items"][0]["phase"], "pending-create");

    let mut resumed = opening(false);
    resumed.extend([
        Exchange::find(&item_word("ITEM-001"), &[(CSV_ISSUE, &csv_body())], false),
        Exchange::card(CSV_ISSUE, None),
        Exchange::resolve(&resolved),
        Exchange::membership_numbered(CSV_ISSUE),
    ]);
    resumed.extend(creates(&json_title(), &json_body(), JSON_ISSUE));
    let published = ok_json(&publishing(&provider, &revision, resumed).await);

    assert_eq!(progress(&published), ["ITEM-001 published", "ITEM-002 published"]);
    assert_eq!(published["items"][0]["issue"]["url"], issue_url(CSV_ISSUE));
    assert_eq!(creates_sent(&provider), 2, "one create per issue");
    provider.model.assert_exhausted();
}

// A lost add answer leaves the issue pending membership. Resuming reads
// the card the add left and keeps its item id, adding nothing again.
#[tokio::test]
async fn lost_membership() {
    let (provider, revision) = publishable().await;
    let resolved = Resolved::default();
    let mut lost = opening(true);
    lost.extend([
        Exchange::resolve(&resolved),
        Exchange::create_numbered(&csv_title(), &csv_body(), CSV_ISSUE),
        Exchange::resolve(&resolved),
        Exchange::membership_numbered(CSV_ISSUE).answered(503),
    ]);

    let resp = publishing(&provider, &revision, lost).await;

    let refusal = parse_refusal(&resp, 4, "bad_gateway");
    refusal.assert_mentions(&format!("`ITEM-001` pending-membership ({})", issue_url(CSV_ISSUE)));

    let mut resumed = opening(false);
    resumed.push(Exchange::card(CSV_ISSUE, Some(false)));
    resumed.extend(creates(&json_title(), &json_body(), JSON_ISSUE));
    let published = ok_json(&publishing(&provider, &revision, resumed).await);

    assert_eq!(published["items"][0]["project-item"], item_id(CSV_ISSUE));
    assert_eq!(published["items"][0]["issue"]["url"], issue_url(CSV_ISSUE));
    let memberships = provider.github.sent().iter().filter(|op| *op == "Membership").count();
    assert_eq!(memberships, 2, "the CSV issue's lost add and the JSON issue's, no other");
    assert_eq!(creates_sent(&provider), 2);
}

// A pending create that no search can settle stops before any write:
// no issue carries its marker yet, two do, only another item's marker
// matches, the search could not read every match, or it failed.
#[tokio::test]
async fn uncertain_create() {
    let (provider, revision) = publishable().await;
    let mut lost = opening(true);
    lost.extend([
        Exchange::resolve(&Resolved::default()),
        Exchange::create_numbered(&csv_title(), &csv_body(), CSV_ISSUE).answered(503),
    ]);
    parse_refusal(&publishing(&provider, &revision, lost).await, 4, "bad_gateway");
    let word = item_word("ITEM-001");
    let (csv, json) = (csv_body(), json_body());

    let cases = [
        (Exchange::find(&word, &[], false), "no issue carries its marker yet"),
        (
            Exchange::find(&word, &[(CSV_ISSUE, &csv), (30, &csv)], false),
            "2 issues carry its marker",
        ),
        (Exchange::find(&word, &[(JSON_ISSUE, &json)], false), "no issue carries its marker yet"),
        (Exchange::find(&word, &[(CSV_ISSUE, &csv)], true), "more issues than it could read"),
        (Exchange::find(&word, &[], false).answered(503), "searching for it failed"),
    ];
    for (search, why) in cases {
        let before = provider.storage.snapshot().await;
        let mut exchanges = opening(false);
        exchanges.push(search);

        let resp = publishing(&provider, &revision, exchanges).await;

        let refusal = parse_refusal(&resp, 5, "publish-uncertain");
        refusal.assert_mentions(why);
        refusal.assert_mentions("`ITEM-001` pending-create");
        refusal.assert_mentions("`ITEM-002` unattempted");
        assert_eq!(provider.storage.snapshot().await, before, "{why}: nothing is saved");
    }
    assert_eq!(creates_sent(&provider), 1, "the lost create alone");
}

// A create GitHub refuses, for a permission or as invalid, leaves no
// issue, so the item is unbound and a later run creates it.
#[tokio::test]
async fn refused_create() {
    let mut invalid = Exchange::create_numbered(&csv_title(), &csv_body(), CSV_ISSUE);
    invalid.response = json!({"data": null, "errors": [{"type": "UNPROCESSABLE"}]});
    let denied = Exchange::create_numbered(&csv_title(), &csv_body(), CSV_ISSUE).answered(403);
    for refusal in [denied, invalid] {
        let (provider, revision) = publishable().await;
        let mut refused = opening(true);
        refused.extend([Exchange::resolve(&Resolved::default()), refusal]);

        let resp = publishing(&provider, &revision, refused).await;

        parse_refusal(&resp, 1, "bad_request").assert_mentions("`ITEM-001` unattempted");
        assert_eq!(projection(&provider).await.expect("state")["items"], json!([]));

        let again = publishes_both(false);
        let published = ok_json(&publishing(&provider, &revision, again).await);
        assert_eq!(progress(&published), ["ITEM-001 published", "ITEM-002 published"]);
    }
}

// A destination recheck that fails before a create is sent leaves nothing
// pending, so a later run creates the issue rather than searching for it.
#[tokio::test]
async fn unsent_create() {
    let (provider, revision) = publishable().await;
    let mut failing = opening(true);
    failing.push(Exchange::resolve(&Resolved::default()).answered(503));

    let resp = publishing(&provider, &revision, failing).await;

    parse_refusal(&resp, 4, "bad_gateway").assert_mentions("`ITEM-001` unattempted");
    assert_eq!(projection(&provider).await, None, "nothing is saved");

    let again = publishes_both(true);
    let published = ok_json(&publishing(&provider, &revision, again).await);
    assert_eq!(progress(&published), ["ITEM-001 published", "ITEM-002 published"]);
    assert_eq!(creates_sent(&provider), 2);
}

// An archived card found on resuming an add stops the run; the card is
// not added again.
#[tokio::test]
async fn archived_card() {
    let (provider, revision) = publishable().await;
    let resolved = Resolved::default();
    let mut lost = opening(true);
    lost.extend([
        Exchange::resolve(&resolved),
        Exchange::create_numbered(&csv_title(), &csv_body(), CSV_ISSUE),
        Exchange::resolve(&resolved),
        Exchange::membership_numbered(CSV_ISSUE).answered(503),
    ]);
    parse_refusal(&publishing(&provider, &revision, lost).await, 4, "bad_gateway");

    let mut resumed = opening(false);
    resumed.push(Exchange::card(CSV_ISSUE, Some(true)));
    let resp = publishing(&provider, &revision, resumed).await;

    let refusal = parse_refusal(&resp, 5, "publish-uncertain");
    refusal.assert_mentions("archived card");
    refusal.assert_mentions("`ITEM-002` unattempted");
}

// Issues already carrying the roadmap's markers, open or closed, on the
// board or not, stop a first publication before any write.
#[tokio::test]
async fn projection_missing() {
    let (provider, revision) = publishable().await;
    let exchanges = [
        Exchange::resolve(&Resolved::default()),
        Exchange::find(&roadmap_word(), &[(9, &json_body())], false),
    ];

    let resp = publishing(&provider, &revision, exchanges).await;

    let refusal = parse_refusal(&resp, 5, "projection-missing");
    refusal.assert_mentions(&issue_url(9));
    refusal.assert_mentions("restore its saved state");
    assert_eq!(projection(&provider).await, None, "nothing is saved");

    // more matches than one search reads cannot show the roadmap unpublished
    let exchanges = [
        Exchange::resolve(&Resolved::default()),
        Exchange::find(&roadmap_word(), &[(9, "quotes the marker word alone")], true),
    ];
    let resp = publishing(&provider, &revision, exchanges).await;
    parse_refusal(&resp, 5, "projection-missing").assert_mentions("than one search reads");
    assert_eq!(projection(&provider).await, None, "nothing is saved");
}

// A later `specify` claiming the target once the first issue is
// published stops the run before the second item.
#[tokio::test]
async fn publish_superseded() {
    let (provider, revision) = publishable().await;
    // the third save of the state marks the first item published
    provider.faults.after_nth_write(&projection_key(), 3, &slot(TARGET), drafting(2));
    let mut exchanges = opening(true);
    exchanges.extend(creates(&csv_title(), &csv_body(), CSV_ISSUE));

    let resp = publishing_beside(&provider, &revision, exchanges, &[slot(TARGET)]).await;

    let refusal = parse_refusal(&resp, 2, "nothing-staged");
    refusal.assert_mentions(&format!("`ITEM-001` published ({})", issue_url(CSV_ISSUE)));
    refusal.assert_mentions("`ITEM-002` unattempted");
    assert_eq!(creates_sent(&provider), 1);
}

// A revision that is not the roadmap's head, and one drafted for a
// proposal no longer staged, are refused before any write.
#[tokio::test]
async fn publish_stale() {
    let (provider, first) = drafted_answering([breakdown_answer()]).await;
    let exchanges = publishes_both(true);
    ok_json(&publishing(&provider, &first, exchanges).await);

    let second = drafted(&provider, project_target()).await.revision;
    let resp = publishing(&provider, &first, []).await;
    parse_refusal(&resp, 5, "conflict").assert_mentions(&format!("is revision `{second}`"));

    stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, EMPTY_DESIGN).await;
    let resp = publishing(&provider, &second, []).await;
    parse_refusal(&resp, 1, "proposal-stale");
    assert_eq!(creates_sent(&provider), 2);
    provider.model.assert_exhausted();
}

// A flagged item is reported and never published.
#[tokio::test]
async fn publish_flagged() {
    let (provider, first) = drafted_answering([merge_answer()]).await;
    let revision = refined(&provider, &first, COMBINE).await.revision;
    let combined = combined_item("ITEM-002");
    let mut exchanges = opening(true);
    exchanges.extend(creates(title_of(&combined), &combined_body(&combined), JSON_ISSUE));

    let published = ok_json(&publishing(&provider, &revision, exchanges).await);

    assert_eq!(progress(&published), ["ITEM-002 published"]);
    assert_eq!(published["flagged"], json!(["ITEM-001"]));
    provider.model.assert_exhausted();
}

// --- updating ---

// The body the combined JSON item publishes as.
fn combined_body(item: &Value) -> String {
    body(
        item,
        "ITEM-002",
        &["Withdraws `REQ-001`", "Changes `REQ-002`", "Changes `ADR-001`", "Preserves `REQ-003`"],
    )
}

// A provider whose roadmap published both order-export issues, as 21 and
// 22, from its first breakdown; its model then gives `answers`. Returns
// the published revision.
async fn published_both<T: Into<String>>(
    answers: impl IntoIterator<Item = T>,
) -> (Provider, String) {
    let (provider, revision) = Box::pin(drafted_answering(answers)).await;
    ok_json(&Box::pin(publishing(&provider, &revision, publishes_both(true))).await);
    (provider, revision)
}

// Updating issue `number` from `from` to `to`, each a title and body:
// the destination recheck, the read just before the write, then the
// write.
fn updates(number: u32, from: (&str, &str), to: (&str, &str)) -> [Exchange; 3] {
    [
        Exchange::resolve(&Resolved::default()),
        Exchange::issue(number, from.0, from.1, Some(false)),
        Exchange::update(number, to.0, to.1),
    ]
}

fn sent(provider: &Provider, operation: &str) -> usize {
    provider.github.sent().iter().filter(|sent| *sent == operation).count()
}

// Combining the two items updates the JSON issue in place, at the same
// URL, and leaves the flagged CSV issue unread and unwritten. Once its
// card is archived on GitHub, a further refinement still updates the JSON
// issue, and neither reads nor adds the CSV card. A repeat writes nothing.
#[tokio::test]
async fn publish_refine() {
    let mut retitled = combined_item("ITEM-002");
    retitled["title"] = json!("Replace the CSV export with a counted JSON export");
    let rename = json!({
        "items": [retitled.clone()],
        "flagged": [{ "id": "ITEM-001", "reason": "ITEM-002 now covers the CSV retirement" }],
    });
    let (provider, first) = published_both([merge_answer(), rename.to_string()]).await;
    let merged = refined(&provider, &first, COMBINE).await.revision;
    let combined = combined_item("ITEM-002");
    let (json, joined) =
        ((json_title(), json_body()), (title_of(&combined), combined_body(&combined)));
    let mut exchanges = opening(false);
    exchanges.push(Exchange::issue(JSON_ISSUE, &json.0, &json.1, Some(false)));
    exchanges.extend(updates(JSON_ISSUE, (&json.0, &json.1), (joined.0, &joined.1)));

    let published = ok_json(&publishing(&provider, &merged, exchanges).await);

    assert_eq!(progress(&published), ["ITEM-002 published"]);
    assert_eq!(published["items"][0]["issue"]["url"], issue_url(JSON_ISSUE));
    assert_eq!(published["items"][0]["project-item"], item_id(JSON_ISSUE));
    assert_eq!(published["flagged"], json!(["ITEM-001"]));
    let state = projection(&provider).await.expect("the publishing state");
    assert_eq!(state["revision"], merged);
    let (csv, json_content) = (&state["items"][0]["content"], &state["items"][1]["content"]);
    assert_eq!((&csv["title"], &csv["body"]), (&json!(csv_title()), &json!(csv_body())));
    assert_eq!(
        (&json_content["title"], &json_content["body"]),
        (&json!(joined.0), &json!(joined.1))
    );
    assert_eq!(json_content["records"]["REQ-001"]["effect"], "retire");
    assert_eq!(state["items"][1].get("update"), None);

    // the CSV card is archived on GitHub; Emery never reads it
    let again = refined(&provider, &merged, "Say replace the CSV export.").await.revision;
    let renamed = (title_of(&retitled), combined_body(&retitled));
    let mut exchanges = opening(false);
    exchanges.push(Exchange::issue(JSON_ISSUE, joined.0, &joined.1, Some(false)));
    exchanges.extend(updates(JSON_ISSUE, (joined.0, &joined.1), (renamed.0, &renamed.1)));
    let published = ok_json(&publishing(&provider, &again, exchanges).await);
    assert_eq!(progress(&published), ["ITEM-002 published"]);

    // a clean repeat is write-free
    let before = provider.storage.snapshot().await;
    let repeated = ok_json(&publishing(&provider, &again, opening(false)).await);
    assert_eq!(provider.storage.snapshot().await, before, "a clean repeat writes nothing");
    assert_eq!(repeated, published);
    assert_eq!((sent(&provider, "Create"), sent(&provider, "Update")), (2, 2));
    assert_eq!(sent(&provider, "Membership"), 2, "no card is added again");
    provider.model.assert_exhausted();
}

// The split revision: the CSV issue unchanged, the JSON issue reworded to
// the count alone, and a new item for the decision.
async fn split_published() -> (Provider, String) {
    let mut count = kept(json_item(), "ITEM-002");
    count["records"] = json!(["REQ-002", "REQ-003"]);
    let mut decision = json_item();
    decision["title"] = json!("Record the count decision");
    decision["records"] = json!(["ADR-001"]);
    let answer = json!({ "items": [kept(csv_item(), "ITEM-001"), count, decision] });
    let (provider, first) = published_both([answer.to_string()]).await;
    let revision = refined(&provider, &first, "Split the decision from the count.").await.revision;
    (provider, revision)
}

fn count_body() -> String {
    body(&json_item(), "ITEM-002", &["Changes `REQ-002`", "Preserves `REQ-003`"])
}

fn decision_item() -> Value {
    let mut decision = json_item();
    decision["title"] = json!("Record the count decision");
    decision
}

// An issue that no longer stands as Emery last applied it stops a mixed
// revision before any write, its later create included: an edited title or
// body, an archived card, a missing card, or an issue GitHub no longer
// finds. A body the web editor saved with `\r\n`, and a card the operator
// added again, still stand.
#[tokio::test]
async fn update_conflict() {
    let (provider, revision) = split_published().await;
    let (title, text) = (json_title(), json_body());
    let mut gone = Exchange::issue(JSON_ISSUE, &title, &text, Some(false));
    gone.response = json!({"data": {"node": null}});
    let cases = [
        (Exchange::issue(JSON_ISSUE, "Count JSON orders", &text, Some(false)), "its title changed"),
        (Exchange::issue(JSON_ISSUE, &title, "Edited.", Some(false)), "its body changed"),
        (
            Exchange::issue(JSON_ISSUE, &title, &text, Some(true)),
            "its card on the project is archived",
        ),
        (Exchange::issue(JSON_ISSUE, &title, &text, None), "its card is no longer on the project"),
        (gone, "GitHub no longer finds it"),
    ];
    for (read, why) in cases {
        let before = provider.storage.snapshot().await;
        let mut exchanges = opening(false);
        exchanges.push(read);

        let resp = publishing(&provider, &revision, exchanges).await;

        let refusal = parse_refusal(&resp, 5, "issue-conflict");
        refusal.assert_mentions(why);
        refusal.assert_mentions(&format!("item `ITEM-002` ({})", issue_url(JSON_ISSUE)));
        refusal.assert_mentions("so Emery wrote nothing");
        refusal.assert_mentions("refine the breakdown so the item is flagged");
        assert_eq!(provider.storage.snapshot().await, before, "{why}: nothing is saved");
    }

    // an edit landing after the preflight stops the update and what follows
    let mut exchanges = opening(false);
    exchanges.extend([
        Exchange::issue(JSON_ISSUE, &title, &text, Some(false)),
        Exchange::resolve(&Resolved::default()),
        Exchange::issue(JSON_ISSUE, &title, "Edited meanwhile.", Some(false)),
    ]);
    let resp = publishing(&provider, &revision, exchanges).await;
    let refusal = parse_refusal(&resp, 5, "issue-conflict");
    refusal.assert_mentions("just before Emery updated it");
    refusal.assert_mentions(&format!("`ITEM-001` published ({})", issue_url(CSV_ISSUE)));
    refusal.assert_mentions(&format!("`ITEM-002` unattempted ({})", issue_url(JSON_ISSUE)));
    refusal.assert_mentions("`ITEM-003` unattempted");
    assert_eq!((sent(&provider, "Create"), sent(&provider, "Update")), (2, 0));

    // once the issue stands as applied, the update and the create go ahead
    let saved = text.replace('\n', "\r\n");
    let mut readded = Exchange::issue(JSON_ISSUE, &title, &saved, Some(false));
    readded.response["data"]["node"]["projectItems"]["nodes"][0]["id"] = json!("PVTI_99");
    let mut exchanges = opening(false);
    exchanges.extend([readded.clone(), Exchange::resolve(&Resolved::default()), readded]);
    exchanges.push(Exchange::update(JSON_ISSUE, &title, &count_body()));
    exchanges.extend(creates(
        title_of(&decision_item()),
        &body(&decision_item(), "ITEM-003", &["Changes `ADR-001`"]),
        30,
    ));
    let published = ok_json(&publishing(&provider, &revision, exchanges).await);
    assert_eq!(
        progress(&published),
        ["ITEM-001 published", "ITEM-002 published", "ITEM-003 published"]
    );
    assert_eq!(published["items"][1]["issue"]["url"], issue_url(JSON_ISSUE));
    assert_eq!(published["items"][1]["project-item"], "PVTI_99");
    provider.model.assert_exhausted();
}

// A create whose answer was lost resumes even once a refinement flags its
// item: the issue is found by its marker and put on the project, once.
#[tokio::test]
async fn publish_stranded() {
    let (provider, first) = drafted_answering([merge_answer()]).await;
    let mut lost = opening(true);
    lost.extend([
        Exchange::resolve(&Resolved::default()),
        Exchange::create_numbered(&csv_title(), &csv_body(), CSV_ISSUE).answered(503),
    ]);
    parse_refusal(&publishing(&provider, &first, lost).await, 4, "bad_gateway");
    let merged = refined(&provider, &first, COMBINE).await.revision;
    let combined = combined_item("ITEM-002");

    let mut exchanges = opening(false);
    exchanges.extend(creates(title_of(&combined), &combined_body(&combined), JSON_ISSUE));
    exchanges.extend([
        Exchange::find(&item_word("ITEM-001"), &[(CSV_ISSUE, &csv_body())], false),
        Exchange::card(CSV_ISSUE, None),
        Exchange::resolve(&Resolved::default()),
        Exchange::membership_numbered(CSV_ISSUE),
    ]);
    let published = ok_json(&publishing(&provider, &merged, exchanges).await);

    assert_eq!(progress(&published), ["ITEM-002 published"]);
    let state = projection(&provider).await.expect("state");
    assert_eq!(state["items"][0]["phase"], "published");
    assert_eq!(state["items"][0]["issue"]["url"], issue_url(CSV_ISSUE));
    assert_eq!(sent(&provider, "Create"), 2, "one create per issue");
    provider.model.assert_exhausted();
}

// A lost update answer leaves the update pending. Resuming reads the
// issue: showing the update, it is settled with no write; showing what
// Emery applied before, the update is sent once more; showing anything
// else, the run stops. The issue is never created again.
#[tokio::test]
async fn lost_update() {
    let combined = combined_item("ITEM-002");
    let (json, joined) =
        ((json_title(), json_body()), (title_of(&combined), combined_body(&combined)));
    let resumes = [
        ("desired", vec![Exchange::issue(JSON_ISSUE, joined.0, &joined.1, Some(false))], 1),
        (
            "old",
            {
                let mut retry = vec![Exchange::issue(JSON_ISSUE, &json.0, &json.1, Some(false))];
                retry.extend(updates(JSON_ISSUE, (&json.0, &json.1), (joined.0, &joined.1)));
                retry
            },
            2,
        ),
    ];
    for (observed, resumed, updates_sent) in resumes {
        let (provider, first) = published_both([merge_answer()]).await;
        let merged = refined(&provider, &first, COMBINE).await.revision;
        let mut lost = opening(false);
        lost.push(Exchange::issue(JSON_ISSUE, &json.0, &json.1, Some(false)));
        let [resolve, read, update] =
            updates(JSON_ISSUE, (&json.0, &json.1), (joined.0, &joined.1));
        lost.extend([resolve, read, update.answered(503)]);

        let resp = publishing(&provider, &merged, lost).await;

        let refusal = parse_refusal(&resp, 4, "bad_gateway");
        refusal.assert_mentions(&format!("`ITEM-002` pending-update ({})", issue_url(JSON_ISSUE)));
        let state = projection(&provider).await.expect("state");
        assert_eq!(state["items"][1]["update"]["title"], joined.0, "{observed}");
        assert_eq!(state["items"][1]["content"]["title"], json.0, "{observed}: still as applied");

        let mut exchanges = opening(false);
        exchanges.extend(resumed);
        let published = ok_json(&publishing(&provider, &merged, exchanges).await);

        assert_eq!(progress(&published), ["ITEM-002 published"], "{observed}");
        let state = projection(&provider).await.expect("state");
        assert_eq!(state["items"][1]["content"]["title"], joined.0, "{observed}");
        assert_eq!(state["items"][1].get("update"), None, "{observed}");
        assert_eq!(sent(&provider, "Update"), updates_sent, "{observed}");
        assert_eq!(sent(&provider, "Create"), 2, "{observed}: one issue each");
    }

    // an issue showing neither stops the run, and the update stays pending
    let (provider, first) = published_both([merge_answer()]).await;
    let merged = refined(&provider, &first, COMBINE).await.revision;
    let mut lost = opening(false);
    lost.push(Exchange::issue(JSON_ISSUE, &json.0, &json.1, Some(false)));
    let [resolve, read, update] = updates(JSON_ISSUE, (&json.0, &json.1), (joined.0, &joined.1));
    lost.extend([resolve, read, update.answered(503)]);
    parse_refusal(&publishing(&provider, &merged, lost).await, 4, "bad_gateway");
    let before = provider.storage.snapshot().await;
    let mut exchanges = opening(false);
    exchanges.push(Exchange::issue(JSON_ISSUE, "Edited", &json.1, Some(false)));
    let resp = publishing(&provider, &merged, exchanges).await;
    parse_refusal(&resp, 5, "issue-conflict")
        .assert_mentions("matches neither what Emery last applied nor the update it sent");
    assert_eq!(provider.storage.snapshot().await, before, "nothing is saved");
}

// --- tracing ---

// The issue number GitHub gives the audit item's issue.
const AUDIT_ISSUE: u32 = 23;

// Two statements the provisional record `REQ-004` is given by two proposals.
const AUDITED: &str = "Each order export is recorded in the audit log.";
const NOTIFIED: &str = "Each order export notifies the operator by email.";

// The operator's feedback carrying the breakdown to a new proposal.
const CARRY: &str = "Carry the breakdown over to the new proposal.";

fn trace_of(revision: &str) -> Scenario {
    Scenario::Trace {
        target: project_target(),
        revision: revision.to_owned(),
    }
}

// `document` with `edit` applied, as pretty JSON.
fn edited(document: &[u8], edit: impl FnOnce(&mut Value)) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(document).expect("a fixture document");
    edit(&mut value);
    let mut bytes = serde_json::to_vec_pretty(&value).expect("JSON");
    bytes.push(b'\n');
    bytes
}

// The order-export proposal, adding `REQ-004` stated as `statement`.
fn audited_spec(statement: &str) -> Vec<u8> {
    edited(PROPOSED_SPEC, |spec| {
        spec["requirements"].as_array_mut().expect("requirements").push(json!({
            "id": "REQ-004",
            "subject": "orders.export-audit",
            "statement": statement,
            "scenarios": [{
                "given": ["an operator has export permission"],
                "when": "the operator downloads an order export",
                "then": "the export is recorded",
            }],
        }));
    })
}

// `spec` with the JSON export's first scenario reworded, and nothing else.
fn reworded_scenario(spec: &[u8]) -> Vec<u8> {
    edited(spec, |spec| {
        spec["requirements"][0]["scenarios"][0]["then"] =
            json!("they receive every order visible to them as JSON");
    })
}

// The traced breakdown's items: the CSV retirement under the permission
// rule, the JSON count with its decision, and the audit record under the
// permission rule.
fn traced_csv() -> Value {
    let mut item = csv_item();
    item["records"] = json!(["REQ-001", "REQ-003"]);
    item
}

fn traced_json() -> Value {
    let mut item = json_item();
    item["records"] = json!(["REQ-002", "ADR-001"]);
    item
}

fn audit_item() -> Value {
    json!({
        "title": "Record each order export",
        "outcome": "Every order export an operator downloads is recorded.",
        "done_when": ["A JSON export leaves one record"],
        "records": ["REQ-004", "REQ-003"],
    })
}

fn title_of(item: &Value) -> &str {
    item["title"].as_str().expect("a title")
}

// A provider whose roadmap published the three traced items, as issues
// 21, 22 and 23, from a breakdown of the order-export proposal adding
// `REQ-004` as `AUDITED`; its model then gives `answers`. Returns the
// published revision.
async fn published_audit<T: Into<String>>(
    answers: impl IntoIterator<Item = T>,
) -> (Provider, String) {
    let first = json!({ "items": [traced_csv(), traced_json(), audit_item()] }).to_string();
    let provider =
        holding_answering(std::iter::once(first).chain(answers.into_iter().map(Into::into)));
    stage(&provider.storage, TARGET, HEAD, None, &audited_spec(AUDITED), PROPOSED_DESIGN).await;
    let revision = drafted(&provider, project_target()).await.revision;

    let mut exchanges = opening(true);
    let csv = body(&traced_csv(), "ITEM-001", &["Withdraws `REQ-001`", "Preserves `REQ-003`"]);
    exchanges.extend(creates(title_of(&traced_csv()), &csv, CSV_ISSUE));
    let json = body(&traced_json(), "ITEM-002", &["Changes `REQ-002`", "Changes `ADR-001`"]);
    exchanges.extend(creates(title_of(&traced_json()), &json, JSON_ISSUE));
    let audit = body(&audit_item(), "ITEM-003", &["Adds `REQ-004`", "Preserves `REQ-003`"]);
    exchanges.extend(creates(title_of(&audit_item()), &audit, AUDIT_ISSUE));
    let published = ok_json(&publishing(&provider, &revision, exchanges).await);
    assert_eq!(
        progress(&published),
        ["ITEM-001 published", "ITEM-002 published", "ITEM-003 published"]
    );
    (provider, revision)
}

// The refinement that keeps each traced item as it stands.
fn carried_answer() -> String {
    json!({
        "items": [
            kept(traced_csv(), "ITEM-001"),
            kept(traced_json(), "ITEM-002"),
            kept(audit_item(), "ITEM-003"),
        ],
    })
    .to_string()
}

// Traces `revision`, holding it to take no model turn, send no GitHub
// request, and write nothing.
async fn traced(provider: &Provider, revision: &str) -> Value {
    let (sent, turns) = (provider.github.sent().len(), provider.model.seen().len());
    let resp = drive(provider, trace_of(revision)).await;
    assert_eq!(provider.github.sent().len(), sent, "no GitHub request");
    assert_eq!(provider.model.seen().len(), turns, "no model turn");
    ok_json(&resp)
}

// Each traced issue as `ITEM-NNN <issue> <action>`.
fn actions(trace: &Value) -> Vec<String> {
    issues(trace)
        .iter()
        .map(|traced| {
            format!(
                "{} {} {}",
                traced["item"].as_str().unwrap_or(""),
                traced["issue"]["url"].as_str().unwrap_or("-"),
                traced["action"].as_str().unwrap_or("")
            )
        })
        .collect()
}

fn issues(trace: &Value) -> &Vec<Value> {
    trace["issues"].as_array().expect("the traced issues")
}

fn traced_issue<'a>(trace: &'a Value, item: &str) -> &'a Value {
    issues(trace).iter().find(|traced| traced["item"] == item).expect("the item's issue")
}

// The findings for `item`'s issue, each as `<kind> <record>`, and the items
// a moved or linked record names, each with its issue.
fn findings(trace: &Value, item: &str) -> Vec<String> {
    let traced = traced_issue(trace, item);
    traced["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|finding| {
            let mut line = finding["kind"].as_str().unwrap_or("").to_owned();
            if let Some(record) = finding["record"].as_str() {
                write!(line, " {record}").expect("a string");
            }
            for (key, arrow) in [("to", "->"), ("from", "<-")] {
                for holder in finding[key].as_array().into_iter().flatten() {
                    write!(
                        line,
                        " {arrow} {} {}",
                        holder["item"].as_str().unwrap_or(""),
                        holder["issue"]["url"].as_str().unwrap_or("-")
                    )
                    .expect("a string");
                }
            }
            line
        })
        .collect()
}

// A new proposal edits a scenario of the JSON count, withdraws the
// permission rule two issues preserve, and moves the CSV retirement to
// the audit item, flagging the CSV item. The JSON issue's wording stands,
// yet it is affected; the withdrawal is reported on both issues and closes
// neither; the move names both issues; and the CSV issue, left with no
// record, is report-only and keeps its binding.
#[tokio::test]
async fn trace_affected() {
    let mut audit = kept(audit_item(), "ITEM-003");
    audit["title"] = json!("Record each order export and retire the CSV export");
    audit["records"] = json!(["REQ-004", "REQ-001", "REQ-003"]);
    let refinement = json!({
        "items": [kept(traced_json(), "ITEM-002"), audit],
        "flagged": [{ "id": "ITEM-001", "reason": "ITEM-003 now covers the CSV retirement" }],
    });
    let (provider, published) = published_audit([refinement.to_string()]).await;
    let proposal = edited(&reworded_scenario(&audited_spec(AUDITED)), |spec| {
        spec["requirements"].as_array_mut().expect("requirements").retain(|r| r["id"] != "REQ-003");
    });
    let id = stage(&provider.storage, TARGET, HEAD, None, &proposal, PROPOSED_DESIGN).await;
    let revision = refined(&provider, &published, CARRY).await.revision;
    let state = projection(&provider).await;

    let trace = traced(&provider, &revision).await;

    assert_eq!(
        (trace["revision"].as_str(), trace["proposal"].as_str()),
        (Some(revision.as_str()), Some(id.as_str()))
    );
    assert_eq!(trace["published"], published);
    let (csv, json, audit) = (issue_url(CSV_ISSUE), issue_url(JSON_ISSUE), issue_url(AUDIT_ISSUE));
    assert_eq!(
        actions(&trace),
        [
            format!("ITEM-001 {csv} report-only"),
            format!("ITEM-002 {json} unchanged"),
            format!("ITEM-003 {audit} update"),
        ]
    );
    assert_eq!(
        findings(&trace, "ITEM-001"),
        [
            "flagged".to_owned(),
            format!("moved REQ-001 -> ITEM-003 {audit}"),
            "withdrawn REQ-003".to_owned(),
            format!("moved REQ-003 -> ITEM-003 {audit}"),
        ]
    );
    assert_eq!(findings(&trace, "ITEM-002"), ["changed REQ-002"]);
    assert_eq!(
        findings(&trace, "ITEM-003"),
        ["withdrawn REQ-003".to_owned(), format!("linked REQ-001 <- ITEM-001 {csv}")]
    );
    assert_eq!(
        traced_issue(&trace, "ITEM-001")["findings"][0]["reason"],
        "ITEM-003 now covers the CSV retirement"
    );
    assert_eq!(trace["create"], json!([]));
    assert_eq!(projection(&provider).await, state, "every binding stands");
    provider.model.assert_exhausted();
}

// A refinement under the proposal the issues were published from needs no
// confirmation, even for an added record: a retitled item would update,
// and the rest stand unchanged with nothing to report.
#[tokio::test]
async fn trace_routine() {
    let mut csv = kept(traced_csv(), "ITEM-001");
    csv["title"] = json!("Retire the CSV export");
    let refinement = json!({
        "items": [csv, kept(traced_json(), "ITEM-002"), kept(audit_item(), "ITEM-003")],
    });
    let (provider, published) = published_audit([refinement.to_string()]).await;
    let revision = refined(&provider, &published, "Say retire.").await.revision;

    let trace = traced(&provider, &revision).await;

    assert_eq!(
        actions(&trace),
        [
            format!("ITEM-001 {} update", issue_url(CSV_ISSUE)),
            format!("ITEM-002 {} unchanged", issue_url(JSON_ISSUE)),
            format!("ITEM-003 {} unchanged", issue_url(AUDIT_ISSUE)),
        ]
    );
    for item in ["ITEM-001", "ITEM-002", "ITEM-003"] {
        assert_eq!(findings(&trace, item), Vec::<String>::new(), "{item}");
    }
    provider.model.assert_exhausted();
}

// A new proposal over the same base gives the added `REQ-004` other
// content. The audit item kept under its id is saved as new work, so the
// audit issue is separated: no item stands under its id, and the trace
// names the item that delivers `REQ-004` now. A refinement of the same
// proposal keeps the separation.
#[tokio::test]
async fn trace_replacement() {
    let kept_new = json!({
        "items": [
            kept(traced_csv(), "ITEM-001"),
            kept(traced_json(), "ITEM-002"),
            kept(audit_item(), "ITEM-004"),
        ],
    });
    let (provider, published) = published_audit([carried_answer(), kept_new.to_string()]).await;
    stage(&provider.storage, TARGET, HEAD, None, &audited_spec(NOTIFIED), PROPOSED_DESIGN).await;
    let state = projection(&provider).await;

    let saved = refined(&provider, &published, CARRY).await;
    let trace = traced(&provider, &saved.revision).await;

    assert_eq!(saved.breakdown.ids(), ["ITEM-001", "ITEM-002", "ITEM-004"]);
    let (csv, audit) = (issue_url(CSV_ISSUE), issue_url(AUDIT_ISSUE));
    assert_eq!(
        actions(&trace),
        [
            format!("ITEM-001 {csv} unchanged"),
            format!("ITEM-002 {} unchanged", issue_url(JSON_ISSUE)),
            format!("ITEM-003 {audit} separated"),
        ]
    );
    assert_eq!(
        findings(&trace, "ITEM-003"),
        [
            "dropped".to_owned(),
            format!("moved REQ-003 -> ITEM-001 {csv} -> ITEM-004 -"),
            "replacement REQ-004".to_owned(),
            "moved REQ-004 -> ITEM-004 -".to_owned(),
        ]
    );
    assert_eq!(trace["create"], json!(["ITEM-004"]));
    assert_eq!(projection(&provider).await, state, "every binding stands");

    // a refinement of the same proposal keeps the new work's id
    let again = refined(&provider, &saved.revision, "Say notify.").await;
    assert_eq!(again.breakdown.ids(), ["ITEM-001", "ITEM-002", "ITEM-004"]);
    let trace = traced(&provider, &again.revision).await;
    assert_eq!(traced_issue(&trace, "ITEM-003")["action"], "separated");
    assert_eq!(trace["create"], json!(["ITEM-004"]));
    provider.model.assert_exhausted();
}

// Has the operator publish the result branch at `PUBLISHED`, a child of
// the checkout's head holding `spec` beside the proposed design.
fn publish_result_branch(provider: &Provider, spec: &[u8]) {
    provider.files.holds_bytes(REVISION, "spec/spec.json", spec);
    provider.files.holds_bytes(REVISION, "spec/design.json", PROPOSED_DESIGN);
    provider.vcs.labelleds.script(".", Ok(PUBLISHED.to_owned()));
    provider.vcs.commit_with_parents(".", &entry(PUBLISHED, "the published pair"), &[HEAD]);
}

// Once the result branch holds `REQ-004` exactly as it was published, a
// proposal changing it is a change to a current record: the audit issue is
// carried with no confirmation, and the items it delivered are report-only.
#[tokio::test]
async fn trace_continuity() {
    let refinement = json!({
        "items": [kept(audit_item(), "ITEM-003")],
        "flagged": [
            { "id": "ITEM-001", "reason": "The CSV export is retired" },
            { "id": "ITEM-002", "reason": "The JSON count is delivered" },
        ],
    });
    let (provider, published) = published_audit([refinement.to_string()]).await;
    publish_result_branch(&provider, &audited_spec(AUDITED));
    stage(
        &provider.storage,
        TARGET,
        PUBLISHED,
        Some(PUBLISHED),
        &audited_spec(NOTIFIED),
        PROPOSED_DESIGN,
    )
    .await;
    let revision = refined(&provider, &published, CARRY).await.revision;

    let trace = traced(&provider, &revision).await;

    let audit = issue_url(AUDIT_ISSUE);
    assert_eq!(
        actions(&trace),
        [
            format!("ITEM-001 {} report-only", issue_url(CSV_ISSUE)),
            format!("ITEM-002 {} report-only", issue_url(JSON_ISSUE)),
            format!("ITEM-003 {audit} update"),
        ]
    );
    assert_eq!(findings(&trace, "ITEM-003"), ["changed REQ-004"]);
    assert_eq!(
        findings(&trace, "ITEM-001"),
        [
            "flagged".to_owned(),
            "absent REQ-001".to_owned(),
            "unlinked REQ-001".to_owned(),
            format!("moved REQ-003 -> ITEM-003 {audit}"),
        ]
    );
    assert_eq!(findings(&trace, "ITEM-002"), ["flagged", "unlinked ADR-001", "unlinked REQ-002"]);
    provider.model.assert_exhausted();
}

// A breakdown drafted for an earlier proposal is refined against the one
// staged now: a kept item sharing only an unchanged constraint with what it
// named is a finding, and every id that names a change it named survives.
#[tokio::test]
async fn refine_carried() {
    let mut moved = kept(json_item(), "ITEM-002");
    moved["records"] = json!(["REQ-001", "REQ-003"]);
    let rejected = json!({ "items": [kept(csv_item(), "ITEM-001"), moved] });
    let accepted =
        json!({ "items": [kept(csv_item(), "ITEM-001"), kept(json_item(), "ITEM-002")] });
    let (provider, first) = drafted_answering([rejected.to_string(), accepted.to_string()]).await;
    let id = stage(
        &provider.storage,
        TARGET,
        HEAD,
        None,
        &reworded_scenario(PROPOSED_SPEC),
        PROPOSED_DESIGN,
    )
    .await;

    let saved = refined(&provider, &first, CARRY).await;

    let exchanges = provider.model.exchanges();
    let correction = exchanges[1].outcome.as_ref().expect_err("the first answer is rejected");
    let finding = "item 2 keeps `ITEM-002` but names none of the changes it named before";
    assert!(correction.contains(finding), "`{finding}` in {correction}");
    assert_eq!(saved.breakdown.ids(), ["ITEM-001", "ITEM-002"]);
    assert_eq!(saved.breakdown.pin.proposal(), id);
    let brief = provider.model.seen()[1].messages.join("\n");
    assert!(brief.contains("another proposal or target standing"), "the brief says so: {brief}");
    provider.model.assert_exhausted();
}

// An item whose create answer was lost has no issue yet: it is pending,
// not listed to create, and the item never started is.
#[tokio::test]
async fn trace_pending() {
    let (provider, revision) = publishable().await;
    let mut lost = opening(true);
    lost.extend([
        Exchange::resolve(&Resolved::default()),
        Exchange::create_numbered(&csv_title(), &csv_body(), CSV_ISSUE).answered(503),
    ]);
    parse_refusal(&publishing(&provider, &revision, lost).await, 4, "bad_gateway");

    let trace = traced(&provider, &revision).await;

    assert_eq!(actions(&trace), ["ITEM-001 - pending"]);
    assert_eq!(trace["create"], json!(["ITEM-002"]));
    assert_eq!(trace["published"], revision);
}

// A roadmap with nothing published traces no issue and lists every item
// to create.
#[tokio::test]
async fn trace_unpublished() {
    let (provider, revision) = drafted_answering(Vec::<String>::new()).await;

    let trace = traced(&provider, &revision).await;

    assert_eq!(trace["issues"], json!([]));
    assert_eq!(trace["create"], json!(["ITEM-001", "ITEM-002"]));
    assert_eq!(trace.get("published"), None);
}

// A fresh draft numbers new items, so every published item is dropped and
// report-only, each reference naming the new items it moved to, which
// have no issue yet.
#[tokio::test]
async fn trace_redrafted() {
    let redraft = json!({ "items": [traced_csv(), traced_json(), audit_item()] }).to_string();
    let (provider, _) = published_audit([redraft]).await;
    let revision = drafted(&provider, project_target()).await.revision;

    let trace = traced(&provider, &revision).await;

    assert_eq!(
        actions(&trace),
        [
            format!("ITEM-001 {} report-only", issue_url(CSV_ISSUE)),
            format!("ITEM-002 {} report-only", issue_url(JSON_ISSUE)),
            format!("ITEM-003 {} report-only", issue_url(AUDIT_ISSUE)),
        ]
    );
    assert_eq!(
        findings(&trace, "ITEM-001"),
        ["dropped", "moved REQ-001 -> ITEM-004 -", "moved REQ-003 -> ITEM-004 - -> ITEM-006 -"]
    );
    assert_eq!(trace["create"], json!(["ITEM-004", "ITEM-005", "ITEM-006"]));
    provider.model.assert_exhausted();
}

// An item with a binding is never renumbered as new work, even once no
// revision holds it: new work is numbered above every bound item.
#[tokio::test]
async fn numbered_above_bindings() {
    let refinement = json!({
        "items": [kept(csv_item(), "ITEM-001"), kept(json_item(), "ITEM-002"), decision_item()],
    });
    let (provider, first) = published_both([refinement.to_string()]).await;
    let mut state = projection(&provider).await.expect("state");
    let mut stray = state["items"][0].clone();
    stray["item"] = json!("ITEM-009");
    state["items"].as_array_mut().expect("bindings").push(stray);
    let bytes = serde_json::to_vec(&state).expect("state JSON");
    provider.storage.insert_state(&projection_key(), &bytes).await;

    let saved = refined(&provider, &first, "Record the count decision on its own.").await;

    assert_eq!(saved.breakdown.ids(), ["ITEM-001", "ITEM-002", "ITEM-010"]);
    provider.model.assert_exhausted();
}

// An item flagged while carried to a proposal that keeps every record it
// changed can stand again under that proposal: the change it named still
// counts once it is a `keep`.
#[tokio::test]
async fn refine_unflagged() {
    let carried = json!({
        "items": [kept(csv_item(), "ITEM-001")],
        "flagged": [{ "id": "ITEM-002", "reason": "The JSON count is set aside" }],
    });
    let mut restored = kept(json_item(), "ITEM-002");
    restored["records"] = json!(["REQ-002", "REQ-001"]);
    let unflagged = json!({ "items": [kept(csv_item(), "ITEM-001"), restored] });
    let (provider, first) = drafted_answering([carried.to_string(), unflagged.to_string()]).await;
    let base: Value = serde_json::from_slice(PAIR_SPEC).expect("the base spec");
    let count = base["requirements"]
        .as_array()
        .expect("requirements")
        .iter()
        .find(|requirement| requirement["id"] == "REQ-002")
        .expect("the base's REQ-002")
        .clone();
    let proposal = edited(PROPOSED_SPEC, |spec| spec["requirements"][0] = count);
    stage(&provider.storage, TARGET, HEAD, None, &proposal, PAIR_DESIGN).await;

    let flagged = refined(&provider, &first, CARRY).await;
    let saved = refined(&provider, &flagged.revision, "Let the JSON count stand again.").await;

    assert_eq!(listed(&saved.breakdown.changes), ["retire REQ-001"]);
    assert_eq!(saved.breakdown.ids(), ["ITEM-001", "ITEM-002"]);
    assert_eq!(saved.breakdown.items[1].flagged, None);
    assert_eq!(saved.breakdown.items[1].records(), ["keep REQ-002", "retire REQ-001"]);
    provider.model.assert_exhausted();
}

// Another proposal's `REQ-004` became current, and the staged proposal
// withdraws it. The record the audit issue was published with never became
// current, so the issue is separated from the withdrawal, which the audit
// item kept under its id delivers as new work.
#[tokio::test]
async fn trace_replaced_withdrawal() {
    let refinement = json!({
        "items": [kept(audit_item(), "ITEM-003")],
        "flagged": [
            { "id": "ITEM-001", "reason": "The CSV export is retired" },
            { "id": "ITEM-002", "reason": "The JSON count is delivered" },
        ],
    });
    let (provider, published) = published_audit([refinement.to_string()]).await;
    publish_result_branch(&provider, &audited_spec(NOTIFIED));
    stage(&provider.storage, TARGET, PUBLISHED, Some(PUBLISHED), PROPOSED_SPEC, PROPOSED_DESIGN)
        .await;
    let revision = refined(&provider, &published, CARRY).await.revision;

    let trace = traced(&provider, &revision).await;

    assert_eq!(traced_issue(&trace, "ITEM-003")["action"], "separated");
    assert_eq!(
        findings(&trace, "ITEM-003"),
        [
            "dropped",
            "moved REQ-003 -> ITEM-004 -",
            "replacement REQ-004",
            "moved REQ-004 -> ITEM-004 -"
        ]
    );
    assert_eq!(trace["create"], json!(["ITEM-004"]));
    provider.model.assert_exhausted();
}

// --- the `emery roadmap` command ---

// The project's target beside a destination: the issue `repository` and the
// number of a board its owner's organization holds.
fn roadmap_config(repository: &str, project: u32) -> String {
    format!(
        "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n\n\
         [roadmap]\nrepository = \"{repository}\"\nproject = {project}\n"
    )
}

// Runs `emery --format json roadmap --config roadmap.toml` with `flags`
// over exactly `exchanges`, holding it to send those requests alone and to
// write no commit, branch, `spec/`, or working copy.
async fn roadmap(
    provider: &Provider, flags: &[&str], exchanges: impl IntoIterator<Item = Exchange>,
) -> Response {
    roadmap_as(provider, "json", flags, exchanges).await
}

async fn roadmap_as(
    provider: &Provider, format: &str, flags: &[&str],
    exchanges: impl IntoIterator<Item = Exchange>,
) -> Response {
    let config = provider.write_project("roadmap.toml", roadmap_config(REPOSITORY, BOARD));
    let mut argv = vec!["emery", "--format", format, "roadmap", "--config", config.as_str()];
    argv.extend(flags);
    roadmap_argv(provider, &argv, exchanges).await
}

// Runs `argv` over exactly `exchanges`, holding it as `roadmap` does.
async fn roadmap_argv(
    provider: &Provider, argv: &[&str], exchanges: impl IntoIterator<Item = Exchange>,
) -> Response {
    let exchanges: Vec<Exchange> = exchanges.into_iter().collect();
    let expected: Vec<String> =
        exchanges.iter().map(|exchange| exchange.operation.clone()).collect();
    let sent_before = provider.github.sent().len();
    provider.github.expect(exchanges);

    let resp = cli(provider, argv).await;

    provider.github.assert_exhausted();
    assert_eq!(provider.github.sent()[sent_before..], expected, "the GitHub requests sent");
    let writes: Vec<String> = provider
        .vcs
        .calls()
        .into_iter()
        .filter(|call| WRITES.iter().any(|write| call.starts_with(write)))
        .collect();
    assert!(writes.is_empty(), "the review writes no repository: {writes:?}");
    assert!(provider.files.writes().is_empty(), "no `spec/` write");
    assert!(provider.files.worktree_writes().is_empty(), "no working-copy write");
    resp
}

// The envelope of a refused `emery roadmap`, with its exit code and code.
fn roadmap_refused(resp: &Response, exit: u8, code: &str) -> Value {
    assert_eq!(resp.exit, exit, "{code}: {}", String::from_utf8_lossy(&resp.stderr));
    assert!(resp.stdout.is_empty(), "{code}: a refusal writes nothing to stdout");
    let envelope: Value =
        serde_json::from_slice(envelope_bytes(&resp.stderr)).expect("one JSON envelope");
    assert_eq!(envelope["error"], code, "{envelope}");
    envelope
}

fn message(envelope: &Value) -> &str {
    envelope["message"].as_str().expect("a message")
}

// The published outcome of an `emery roadmap` call that succeeded.
fn reviewed(resp: &Response) -> Value {
    let reviewed = ok_json(resp);
    assert_eq!(reviewed["outcome"], "published", "{reviewed}");
    reviewed
}

// The operator's whole loop through the shipped command: the first bare
// call drafts and publishes, with no confirmation asked; feedback refines
// and updates the same issue; and a bare call resumes with no model turn,
// writing nothing on a clean repeat.
#[tokio::test]
async fn roadmap_review() {
    let provider = holding_answering([breakdown_answer(), merge_answer()]);
    stage_order_export(&provider).await;
    let resolved = Resolved::default();

    // first call: drafted and published
    let mut exchanges = vec![Exchange::resolve(&resolved)];
    exchanges.extend(publishes_both(true));
    let first = reviewed(&roadmap(&provider, &[], exchanges).await);
    assert_eq!(first["breakdown"], "drafted");
    let published = &first["published"];
    assert_eq!(published["project"], PROJECT_URL);
    assert_eq!(published["public-issues"], true);
    assert_eq!(progress(published), ["ITEM-001 published", "ITEM-002 published"]);
    assert_eq!(published["items"][1]["issue"]["url"], issue_url(JSON_ISSUE));

    // refined: the JSON issue keeps its URL
    let combined = combined_item("ITEM-002");
    let (json, joined) =
        ((json_title(), json_body()), (title_of(&combined), combined_body(&combined)));
    let mut exchanges = vec![Exchange::resolve(&resolved)];
    exchanges.extend(opening(false));
    exchanges.push(Exchange::issue(JSON_ISSUE, &json.0, &json.1, Some(false)));
    exchanges.extend(updates(JSON_ISSUE, (&json.0, &json.1), (joined.0, &joined.1)));
    let refined = reviewed(&roadmap(&provider, &["--feedback", COMBINE], exchanges).await);
    assert_eq!(refined["breakdown"], "refined");
    assert_eq!(progress(&refined["published"]), ["ITEM-002 published"]);
    assert_eq!(refined["published"]["items"][0]["issue"], published["items"][1]["issue"]);
    assert_eq!(refined["published"]["flagged"], json!(["ITEM-001"]));
    let affected = actions(&refined["trace"]);
    assert_eq!(
        affected,
        [
            format!("ITEM-001 {} report-only", issue_url(CSV_ISSUE)),
            format!("ITEM-002 {} update", issue_url(JSON_ISSUE)),
        ]
    );
    provider.model.assert_exhausted();

    // resumed: no model turn, and a clean repeat writes nothing
    let before = provider.storage.snapshot().await;
    let mut exchanges = vec![Exchange::resolve(&resolved)];
    exchanges.extend(opening(false));
    let resumed = reviewed(&roadmap(&provider, &[], exchanges).await);
    assert_eq!(resumed["breakdown"], "resumed");
    assert_eq!(resumed["published"], refined["published"]);
    assert_eq!(provider.storage.snapshot().await, before, "a clean repeat writes nothing");
    assert_eq!((sent(&provider, "Create"), sent(&provider, "Update")), (2, 1));
    provider.model.assert_exhausted();
}

// A project-root `[roadmap]` naming only the issue repository and the
// board's number publishes; the board is looked up in the repository
// owner's organization.
#[tokio::test]
async fn minimal_roadmap_config() {
    let provider = holding_answering([breakdown_answer()]);
    stage_order_export(&provider).await;
    provider.write_project("emery.toml", roadmap_config(REPOSITORY, BOARD));
    let resolve = Exchange::resolve(&Resolved::default());
    assert_eq!(
        resolve.variables,
        json!({"owner": "disposable", "repo": "sandbox", "org": "disposable", "number": 7})
    );
    let mut exchanges = vec![resolve];
    exchanges.extend(publishes_both(true));

    let resp = roadmap_argv(&provider, &["emery", "--format", "json", "roadmap"], exchanges).await;

    let first = reviewed(&resp);
    assert_eq!(first["published"]["project"], PROJECT_URL);
    assert_eq!(progress(&first["published"]), ["ITEM-001 published", "ITEM-002 published"]);
    provider.model.assert_exhausted();
}

// Neither the organization nor a roadmap name is a setting: either is an
// unknown field, even with the value Emery would use, refused before any
// model turn or GitHub request.
#[tokio::test]
async fn removed_roadmap_keys() {
    let (provider, _) = staged_order_export().await;
    let before = provider.storage.snapshot().await;

    for (key, line) in
        [("organization", "organization = \"disposable\""), ("lineage", "lineage = \"default\"")]
    {
        let config = provider.write_project(
            "removed.toml",
            format!("{}{line}\n", roadmap_config(REPOSITORY, BOARD)),
        );
        let argv = ["emery", "--format", "json", "roadmap", "--config", config.as_str()];
        let resp = roadmap_argv(&provider, &argv, []).await;

        let envelope = roadmap_refused(&resp, 1, "bad_request");
        assert!(message(&envelope).contains(&format!("unknown field `{key}`")), "{envelope}");
    }
    assert_eq!(provider.storage.snapshot().await, before, "nothing is written");
    provider.model.assert_exhausted();
}

// The first call publishes to a public repository behind a private board,
// and says once, after the repository, that its issues are public; a
// private repository's are not reported public.
#[tokio::test]
async fn public_destination() {
    let provider = holding_answering([breakdown_answer()]);
    stage_order_export(&provider).await;
    let mut exchanges = vec![Exchange::resolve(&Resolved::default())];
    exchanges.extend(publishes_both(true));

    let resp = roadmap_as(&provider, "text", &[], exchanges).await;

    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    let text = String::from_utf8(resp.stdout).expect("utf-8 text");
    assert!(
        text.contains(
            "  issues in disposable/sandbox\n  the issues are public: anyone can read them\n"
        ),
        "{text}"
    );

    let provider = holding_answering([breakdown_answer()]);
    stage_order_export(&provider).await;
    let private = private_repository();
    let mut exchanges = vec![Exchange::resolve(&private)];
    exchanges.extend(publishes_both_in(&private, true));
    let first = reviewed(&roadmap(&provider, &[], exchanges).await);
    assert_eq!(first["published"]["public-issues"], false);
}

// The text output names the board, each item's issue, the flagged item,
// and the issues the revision affects.
#[tokio::test]
async fn roadmap_text() {
    let (provider, _) = published_both([merge_answer()]).await;
    let combined = combined_item("ITEM-002");
    let (json, joined) =
        ((json_title(), json_body()), (title_of(&combined), combined_body(&combined)));
    let mut exchanges = vec![Exchange::resolve(&Resolved::default())];
    exchanges.extend(opening(false));
    exchanges.push(Exchange::issue(JSON_ISSUE, &json.0, &json.1, Some(false)));
    exchanges.extend(updates(JSON_ISSUE, (&json.0, &json.1), (joined.0, &joined.1)));

    let resp = roadmap_as(&provider, "text", &["--feedback", COMBINE], exchanges).await;

    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    let text = String::from_utf8(resp.stdout).expect("utf-8 text");
    assert!(text.starts_with("published breakdown "), "{text}");
    assert!(text.contains("(refined)"), "{text}");
    assert!(text.contains(&format!("  board {PROJECT_URL}\n")), "{text}");
    assert!(text.contains("  issues in disposable/sandbox\n"), "{text}");
    assert!(text.contains(&format!("  `ITEM-002` published ({})\n", issue_url(JSON_ISSUE))));
    assert!(text.contains("  flagged, left for you to reconcile: ITEM-001\n"), "{text}");
    assert!(
        text.contains(&format!(
            "    item `ITEM-001` ({}) report-only: flagged (ITEM-002 now covers the CSV retirement)",
            issue_url(CSV_ISSUE)
        )),
        "{text}"
    );
}

// A publication that stops partway fails with the publication's exit code
// and envelope, naming each item's progress and the issue it has; a bare
// call then resumes it with no model turn and creates nothing twice.
#[tokio::test]
async fn roadmap_partial() {
    let (provider, _) = publishable().await;
    let resolved = Resolved::default();
    let mut lost = vec![Exchange::resolve(&resolved)];
    lost.extend(opening(true));
    lost.extend([
        Exchange::resolve(&resolved),
        Exchange::create_numbered(&csv_title(), &csv_body(), CSV_ISSUE),
        Exchange::resolve(&resolved),
        Exchange::membership_numbered(CSV_ISSUE).answered(503),
    ]);

    let resp = roadmap(&provider, &[], lost).await;

    let envelope = roadmap_refused(&resp, 4, "bad_gateway");
    assert_eq!(envelope["exit-code"], 4);
    let text = message(&envelope);
    assert!(
        text.contains(&format!("`ITEM-001` pending-membership ({})", issue_url(CSV_ISSUE))),
        "{text}"
    );
    assert!(text.contains("`ITEM-002` unattempted"), "{text}");

    let mut resumed = vec![Exchange::resolve(&resolved)];
    resumed.extend(opening(false));
    resumed.push(Exchange::card(CSV_ISSUE, Some(false)));
    resumed.extend(creates(&json_title(), &json_body(), JSON_ISSUE));
    let published = reviewed(&roadmap(&provider, &[], resumed).await);
    assert_eq!(published["breakdown"], "resumed");
    assert_eq!(progress(&published["published"]), ["ITEM-001 published", "ITEM-002 published"]);
    assert_eq!(published["published"]["items"][0]["issue"]["url"], issue_url(CSV_ISSUE));
    assert_eq!(creates_sent(&provider), 2);
    provider.model.assert_exhausted();
}

// With nothing staged, the call is refused before GitHub is asked anything,
// and nothing falls back to the current pair.
#[tokio::test]
async fn roadmap_nothing_staged() {
    let provider = holding();
    let before = provider.storage.snapshot().await;

    let resp = roadmap(&provider, &[], []).await;

    let envelope = roadmap_refused(&resp, 2, "nothing-staged");
    assert!(envelope["hint"].as_str().is_some_and(|hint| hint.contains("emery specify")));
    assert_eq!(provider.storage.snapshot().await, before, "nothing is written");
    roadmap_untouched(&provider).await;
}

// A new proposal rewords a scenario of the JSON count. A bare call carries
// the breakdown to it with one model turn and no feedback, keeps both
// issues, and updates only the JSON issue the reconciliation retitles. A
// bare repeat takes no model turn and writes nothing. Feedback on a later
// proposal guides its reconciliation, in the same one turn.
#[tokio::test]
async fn roadmap_reconciles_new_proposal() {
    let mut counted = kept(json_item(), "ITEM-002");
    counted["title"] = json!("Report the visible-order count in each JSON export");
    let carried = json!({ "items": [kept(csv_item(), "ITEM-001"), counted.clone()] }).to_string();
    let (provider, _) = published_both([carried.clone(), carried]).await;
    let reworded = reworded_scenario(PROPOSED_SPEC);
    let id = stage(&provider.storage, TARGET, HEAD, None, &reworded, PROPOSED_DESIGN).await;
    let resolved = Resolved::default();
    let (json, retitled) = ((json_title(), json_body()), (title_of(&counted), json_body()));

    let mut exchanges = vec![Exchange::resolve(&resolved)];
    exchanges.extend(opening(false));
    exchanges.push(Exchange::issue(JSON_ISSUE, &json.0, &json.1, Some(false)));
    exchanges.extend(updates(JSON_ISSUE, (&json.0, &json.1), (retitled.0, &retitled.1)));
    let first = reviewed(&roadmap(&provider, &[], exchanges).await);

    let seen = provider.model.seen();
    assert_eq!(seen.len(), 2, "the first draft, then one reconciliation");
    let system = seen[1].system.as_deref().expect("a system prompt");
    assert!(system.starts_with("# Refine a work breakdown"), "{system}");
    let request = seen[1].messages.join("\n");
    assert!(request.contains("another proposal or target standing"), "{request}");
    assert!(!request.contains("## Feedback"), "no feedback is sent: {request}");
    assert_eq!(first["breakdown"], "reconciled");
    assert_eq!(first["trace"]["proposal"], id);
    assert_eq!(
        actions(&first["trace"]),
        [
            format!("ITEM-001 {} unchanged", issue_url(CSV_ISSUE)),
            format!("ITEM-002 {} update", issue_url(JSON_ISSUE)),
        ]
    );
    assert_eq!(findings(&first["trace"], "ITEM-002"), ["changed REQ-002"]);
    let published = &first["published"];
    assert_eq!(progress(published), ["ITEM-001 published", "ITEM-002 published"]);
    assert_eq!(published["items"][1]["issue"]["url"], issue_url(JSON_ISSUE), "the same issue");
    assert_eq!(published["separated"], json!([]));
    assert_eq!((creates_sent(&provider), sent(&provider, "Update")), (2, 1));

    // a bare repeat: no model turn, and nothing written
    let before = provider.storage.snapshot().await;
    let mut exchanges = vec![Exchange::resolve(&resolved)];
    exchanges.extend(opening(false));
    let repeated = reviewed(&roadmap(&provider, &[], exchanges).await);
    assert_eq!(repeated["breakdown"], "resumed");
    assert_eq!(repeated["published"], first["published"]);
    assert_eq!(provider.storage.snapshot().await, before, "a clean repeat writes nothing");

    // feedback on a later proposal guides its one reconciliation turn
    stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    let mut exchanges = vec![Exchange::resolve(&resolved)];
    exchanges.extend(opening(false));
    let guided = reviewed(&roadmap(&provider, &["--feedback", COMBINE], exchanges).await);
    assert_eq!(guided["breakdown"], "reconciled");
    let seen = provider.model.seen();
    assert_eq!(seen.len(), 3, "one more turn");
    let request = seen[2].messages.join("\n");
    assert!(request.contains(&format!("## Feedback\n\n{COMBINE}")), "{request}");
    assert_eq!((creates_sent(&provider), sent(&provider, "Update")), (2, 1));
    provider.model.assert_exhausted();
}

// A staged proposal drafted over another commit, or one already built to
// the result branch, is refused before any model turn, GitHub request, or
// write; the hint says to propose again. A proposal staged in place of the
// one the review pinned, while the model reconciles, is never reconciled
// or published in its place: nothing is saved or published.
#[tokio::test]
async fn roadmap_refuses_stale_proposal() {
    let (provider, _) = published_both(Vec::<String>::new()).await;
    stage(&provider.storage, TARGET, ELSEWHERE, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    let before = provider.storage.snapshot().await;
    let envelope = roadmap_refused(&roadmap(&provider, &[], []).await, 1, "proposal-stale");
    assert!(message(&envelope).contains(&format!("`{ELSEWHERE}`")), "{envelope}");
    let hint = envelope["hint"].as_str().expect("a hint");
    assert!(hint.contains("run `emery specify` again"), "{hint}");
    assert_eq!(provider.storage.snapshot().await, before, "nothing is written");

    let (provider, _) = published_both(Vec::<String>::new()).await;
    publish_result_branch(&provider, PROPOSED_SPEC);
    let before = provider.storage.snapshot().await;
    roadmap_refused(&roadmap(&provider, &[], []).await, 1, "proposal-stale");
    assert_eq!(provider.storage.snapshot().await, before, "nothing is written");
    provider.model.assert_exhausted();

    let carried = json!({ "items": [kept(csv_item(), "ITEM-001"), kept(json_item(), "ITEM-002")] });
    let (provider, _) = published_both([carried.to_string()]).await;
    let reworded = reworded_scenario(PROPOSED_SPEC);
    let pinned = stage(&provider.storage, TARGET, HEAD, None, &reworded, PROPOSED_DESIGN).await;
    let later = proposal(TARGET, HEAD, PROPOSED_SPEC, EMPTY_DESIGN);
    let run = next_run(&provider.storage, TARGET).await;
    documents(&provider.storage, &later, run, PROPOSED_SPEC, EMPTY_DESIGN, b"{}").await;
    provider.faults.after_read(&slot(TARGET), ready(run, &later, TARGET, HEAD, None));
    let state = projection(&provider).await;
    let head = provider.storage.state(&head_key()).await;
    let resp = roadmap(&provider, &[], [Exchange::resolve(&Resolved::default())]).await;
    let envelope = roadmap_refused(&resp, 1, "proposal-stale");
    let text = message(&envelope);
    assert!(text.contains(&pinned) && text.contains(&later), "both are named: {text}");
    assert_eq!(projection(&provider).await, state, "nothing is published");
    assert_eq!(provider.storage.state(&head_key()).await, head, "nothing is saved");
    provider.model.assert_exhausted();
}

// The operator's grouping guidance on the first call, with no breakdown
// saved.
const GROUPED: &str = "Group the export changes in one issue";

// The order-export work as one new item, as `GROUPED` asks.
fn grouped_item() -> Value {
    let mut item = combined_item("ITEM-001");
    item.as_object_mut().expect("an item").remove("id");
    item
}

// Feedback on the first call guides the draft itself: the draft request
// carries it, and only the combined item is created and boarded.
#[tokio::test]
async fn roadmap_first_feedback() {
    let grouped = grouped_item();
    let provider = holding_answering([json!({ "items": [grouped.clone()] }).to_string()]);
    stage_order_export(&provider).await;
    let references =
        ["Withdraws `REQ-001`", "Changes `REQ-002`", "Changes `ADR-001`", "Preserves `REQ-003`"];
    let mut exchanges = vec![Exchange::resolve(&Resolved::default())];
    exchanges.extend(opening(true));
    exchanges.extend(creates(
        title_of(&grouped),
        &body(&grouped, "ITEM-001", &references),
        CSV_ISSUE,
    ));

    let first = reviewed(&roadmap(&provider, &["--feedback", GROUPED], exchanges).await);

    let seen = provider.model.seen();
    assert_eq!(seen.len(), 1, "one draft turn");
    let system = seen[0].system.as_deref().expect("a system prompt");
    assert!(system.starts_with("# Draft a work breakdown"), "a draft, not a refinement");
    let request = seen[0].messages.join("\n");
    assert!(request.contains(&format!("## Feedback\n\n{GROUPED}")), "{request}");
    assert_eq!(first["breakdown"], "drafted");
    assert_eq!(progress(&first["published"]), ["ITEM-001 published"]);
    assert_eq!(first["published"]["uncovered"], json!([]));
    assert_eq!(creates_sent(&provider), 1);
    provider.model.assert_exhausted();
}

// Feedback that is unclear, or would keep a requirement the proposal
// retires, saves and publishes nothing, on a first draft or over a
// published breakdown. The JSON names the revision only once one stands.
// The text gives the obstacle and the next step, never the feedback.
#[tokio::test]
async fn roadmap_feedback_next_step() {
    let cases = [
        (
            "clarify",
            "Make the work better.",
            "The feedback names no change or grouping the records support.",
            "the feedback is unclear",
            "run `emery roadmap --feedback` again with clearer, self-contained feedback",
        ),
        (
            "specify",
            "Keep the CSV export after all.",
            "Keeping the CSV export changes REQ-001, which the proposal retires.",
            "the feedback would change a requirement or decision",
            "make that change with `emery specify`",
        ),
    ];
    for (ask, feedback, explanation, obstacle, next) in cases {
        let question = json!({ "ask": ask, "text": explanation });
        let answer = json!({ "question": question }).to_string();
        let fresh = holding_answering([answer.clone(), answer.clone()]);
        stage_order_export(&fresh).await;
        let (published, first) = published_both([answer.clone(), answer]).await;

        for (provider, revision) in [(fresh, None), (published, Some(first))] {
            let before = provider.storage.snapshot().await;
            let resolve = [Exchange::resolve(&Resolved::default())];

            let json = roadmap(&provider, &["--feedback", feedback], resolve.clone()).await;
            let text = roadmap_as(&provider, "text", &["--feedback", feedback], resolve).await;

            let asked = ok_json(&json);
            assert_eq!(asked["outcome"], "asked", "{ask}: {asked}");
            assert_eq!(asked["question"], question, "{ask}");
            assert_eq!(asked.get("revision").and_then(Value::as_str), revision.as_deref());
            assert!(asked.get("published").is_none(), "{ask}: {asked}");
            assert_eq!(text.exit, 0, "{}", String::from_utf8_lossy(&text.stderr));
            let text = String::from_utf8(text.stdout).expect("utf-8 text");
            let stands = revision
                .as_deref()
                .map(|revision| format!("; breakdown {} stands", &revision[..12]));
            assert!(
                text.starts_with(&format!(
                    "nothing saved or published: {obstacle}{}\n",
                    stands.unwrap_or_default()
                )),
                "{text}"
            );
            assert!(text.contains(&format!("  {explanation}\n")), "{text}");
            assert!(text.contains(&format!("  next: {next}")), "{text}");
            assert!(!text.contains(feedback), "the feedback is not echoed: {text}");
            assert_eq!(provider.storage.snapshot().await, before, "nothing is saved");
            provider.model.assert_exhausted();
        }
    }
}

// Blank feedback is refused before anything is read, with or without a
// saved breakdown. Feedback left out is no feedback, as `roadmap_review`
// shows.
#[tokio::test]
async fn roadmap_blank_feedback() {
    let (fresh, _) = staged_order_export().await;
    let (published, _) = published_both(Vec::<String>::new()).await;

    for provider in [fresh, published] {
        let before = provider.storage.snapshot().await;
        for blank in ["", " \n\t "] {
            let resp = roadmap(&provider, &["--feedback", blank], []).await;

            let envelope = roadmap_refused(&resp, 1, "bad_request");
            assert!(message(&envelope).contains("the feedback is blank"), "{envelope}");
        }
        assert_eq!(provider.storage.snapshot().await, before, "nothing is written");
        provider.model.assert_exhausted();
    }
}

// A credential the guided draft puts in an issue is screened as any other:
// the call stops before the issue is sent, and never repeats it. A
// credential in the feedback itself is refused before it reaches the model
// or a saved breakdown, so a retry without it starts clean.
#[tokio::test]
async fn roadmap_guided_secret() {
    let token = format!("ghp_{}", "a1".repeat(18));
    let mut grouped = grouped_item();
    grouped["outcome"] = json!(format!("The export authenticates with {token}."));
    let provider = holding_answering([json!({ "items": [grouped] }).to_string()]);
    stage_order_export(&provider).await;
    let mut exchanges = vec![Exchange::resolve(&Resolved::default())];
    exchanges.extend(opening(true));

    let resp = roadmap(&provider, &["--feedback", GROUPED], exchanges).await;

    assert!(!String::from_utf8_lossy(&resp.stderr).contains(&token), "the value stays out");
    let envelope = roadmap_refused(&resp, 1, "secret-detected");
    assert!(message(&envelope).contains("the issue body carries a GitHub token"), "{envelope}");
    assert_eq!(creates_sent(&provider), 0);
    provider.model.assert_exhausted();

    let (provider, _) = staged_order_export().await;
    let before = provider.storage.snapshot().await;
    let leaked = format!("Group the export changes under {token}");

    let resp = roadmap(&provider, &["--feedback", &leaked], []).await;

    assert!(!String::from_utf8_lossy(&resp.stderr).contains(&token), "the value stays out");
    let envelope = roadmap_refused(&resp, 1, "secret-detected");
    assert!(message(&envelope).contains("the feedback carries a GitHub token"), "{envelope}");
    let hint = envelope["hint"].as_str().expect("a hint");
    assert!(hint.contains("remove the credential from `--feedback`"), "{hint}");
    assert_eq!(provider.storage.snapshot().await, before, "nothing is written");
    provider.model.assert_exhausted();
}

// The audit item's reconciliation onto a proposal that states `NOTIFIED`
// for `REQ-004`, keeping the audit item's id on that work.
fn notified_item() -> Value {
    json!({
        "title": "Notify the operator of each order export",
        "outcome": "Every order export an operator downloads notifies the operator by email.",
        "done_when": ["A JSON export sends one email"],
        "records": ["REQ-004", "REQ-003"],
    })
}

fn notified_body(item: &Value, id: &str, verb: &str) -> String {
    body(item, id, &[&format!("{verb} `REQ-004`"), "Preserves `REQ-003`"])
}

// The issue number GitHub gives the work a reused id now names.
const NOTIFIED_ISSUE: u32 = 24;

// The separated pair a publication reports for the audit issue.
fn audit_separation() -> Value {
    json!([{
        "record": "REQ-004",
        "original": { "item": "ITEM-003", "issue": {
            "id": issue_id(AUDIT_ISSUE), "url": issue_url(AUDIT_ISSUE),
        } },
        "new": [{ "item": "ITEM-004", "issue": {
            "id": issue_id(NOTIFIED_ISSUE), "url": issue_url(NOTIFIED_ISSUE),
        } }],
    }])
}

// A new proposal gives the audit issue's `REQ-004`, never current as
// published, other content. Whether the model keeps the audit item's id on
// the new work or flags it beside new work, with or without feedback, and
// for a withdrawal of the record too, the audit issue is never read or
// written: the work gets `ITEM-004` and an issue of its own, and the text
// and JSON pair both URLs. A bare repeat and a later refinement keeping
// the new work reuse its issue and leave the audit issue alone.
#[tokio::test]
async fn roadmap_separates_reused_id() {
    let notified = notified_item();
    let kept_answer = json!({
        "items": [
            kept(traced_csv(), "ITEM-001"),
            kept(traced_json(), "ITEM-002"),
            kept(notified.clone(), "ITEM-003"),
        ],
    });
    let flagged_answer = json!({
        "items": [kept(traced_csv(), "ITEM-001"), kept(traced_json(), "ITEM-002"), notified.clone()],
        "flagged": [{ "id": "ITEM-003", "reason": "REQ-004 now names other work" }],
    });
    // the base holds the CSV retirement and the JSON count once built
    let withdrawn_answer = json!({
        "items": [kept(notified.clone(), "ITEM-003")],
        "flagged": [
            { "id": "ITEM-001", "reason": "The CSV export is retired" },
            { "id": "ITEM-002", "reason": "The JSON count is delivered" },
        ],
    });
    let cases: [(&str, Value, &[&str]); 3] = [
        ("kept", kept_answer, &[]),
        ("flagged", flagged_answer, &["--feedback", CARRY]),
        ("withdrawn", withdrawn_answer, &[]),
    ];
    for (case, answer, flags) in cases {
        let (verb, standing): (&str, &[&str]) = if case == "withdrawn" {
            ("Withdraws", &["ITEM-004 published"])
        } else {
            ("Adds", &["ITEM-001 published", "ITEM-002 published", "ITEM-004 published"])
        };
        let mut renamed = notified.clone();
        renamed["title"] = json!("Email the operator for each order export");
        let mut later = answer.clone();
        for item in later["items"].as_array_mut().expect("items") {
            if item["title"] == notified["title"] {
                *item = kept(renamed.clone(), "ITEM-004");
            }
        }
        let (provider, _) = published_audit([answer.to_string(), later.to_string()]).await;
        if case == "withdrawn" {
            publish_result_branch(&provider, &audited_spec(NOTIFIED));
            let (spec, design) = (PROPOSED_SPEC, PROPOSED_DESIGN);
            stage(&provider.storage, TARGET, PUBLISHED, Some(PUBLISHED), spec, design).await;
        } else {
            let spec = audited_spec(NOTIFIED);
            stage(&provider.storage, TARGET, HEAD, None, &spec, PROPOSED_DESIGN).await;
        }
        let resolved = Resolved::default();
        let original = projection(&provider).await.expect("state")["items"][2].clone();

        let body = notified_body(&notified, "ITEM-004", verb);
        let mut exchanges = vec![Exchange::resolve(&resolved)];
        exchanges.extend(opening(false));
        exchanges.extend(creates(title_of(&notified), &body, NOTIFIED_ISSUE));
        let first = reviewed(&roadmap(&provider, flags, exchanges).await);

        assert_eq!(first["breakdown"], "reconciled", "{case}");
        assert_eq!(traced_issue(&first["trace"], "ITEM-003")["action"], "separated", "{case}");
        let published = &first["published"];
        assert_eq!(progress(published), standing, "{case}");
        assert_eq!(published["separated"], audit_separation(), "{case}");
        assert_eq!(creates_sent(&provider), 4, "{case}: one new issue");
        assert_eq!(sent(&provider, "Update"), 0, "{case}: nothing is updated");
        let state = projection(&provider).await.expect("state");
        assert_eq!(state["items"][2], original, "{case}: the audit binding stands");

        // a bare repeat, as text: the pair, no model turn, nothing written
        let before = provider.storage.snapshot().await;
        let mut exchanges = vec![Exchange::resolve(&resolved)];
        exchanges.extend(opening(false));
        let resp = roadmap_as(&provider, "text", &[], exchanges).await;
        assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
        let text = String::from_utf8(resp.stdout).expect("utf-8 text");
        assert!(text.contains("(resumed)"), "{case}: {text}");
        assert!(
            text.contains(&format!(
                "  REQ-004 names other work now: item `ITEM-003` ({}) left as it is; new work in \
                 item `ITEM-004` ({})\n",
                issue_url(AUDIT_ISSUE),
                issue_url(NOTIFIED_ISSUE)
            )),
            "{case}: {text}"
        );
        assert_eq!(provider.storage.snapshot().await, before, "{case}: a repeat writes nothing");

        // a later refinement keeping the new work updates its issue alone
        let renamed_body = notified_body(&renamed, "ITEM-004", verb);
        let mut exchanges = vec![Exchange::resolve(&resolved)];
        exchanges.extend(opening(false));
        exchanges.push(Exchange::issue(NOTIFIED_ISSUE, title_of(&notified), &body, Some(false)));
        exchanges.extend(updates(
            NOTIFIED_ISSUE,
            (title_of(&notified), &body),
            (title_of(&renamed), &renamed_body),
        ));
        let refined = reviewed(&roadmap(&provider, &["--feedback", "Say email."], exchanges).await);
        assert_eq!(refined["breakdown"], "refined", "{case}");
        assert_eq!(refined["published"]["separated"], audit_separation(), "{case}");
        assert_eq!((creates_sent(&provider), sent(&provider, "Update")), (4, 1), "{case}");
        let state = projection(&provider).await.expect("state");
        assert_eq!(state["items"][2], original, "{case}: the audit binding still stands");
        provider.model.assert_exhausted();
    }
}

// A publication of separated work stops once its issue is created, before
// it is on the board. A bare call resumes it with no model turn or second
// create, puts it on the board, and pairs both URLs.
#[tokio::test]
async fn roadmap_resumes_separated_create() {
    let notified = notified_item();
    let answer = json!({
        "items": [
            kept(traced_csv(), "ITEM-001"),
            kept(traced_json(), "ITEM-002"),
            kept(notified.clone(), "ITEM-003"),
        ],
    });
    let (provider, _) = published_audit([answer.to_string()]).await;
    stage(&provider.storage, TARGET, HEAD, None, &audited_spec(NOTIFIED), PROPOSED_DESIGN).await;
    let resolved = Resolved::default();
    let body = notified_body(&notified, "ITEM-004", "Adds");
    let mut lost = vec![Exchange::resolve(&resolved)];
    lost.extend(opening(false));
    lost.extend([
        Exchange::resolve(&resolved),
        Exchange::create_numbered(title_of(&notified), &body, NOTIFIED_ISSUE),
        Exchange::resolve(&resolved),
        Exchange::membership_numbered(NOTIFIED_ISSUE).answered(503),
    ]);

    let envelope = roadmap_refused(&roadmap(&provider, &[], lost).await, 4, "bad_gateway");
    let pending = format!("`ITEM-004` pending-membership ({})", issue_url(NOTIFIED_ISSUE));
    assert!(message(&envelope).contains(&pending), "{envelope}");

    let mut resumed = vec![Exchange::resolve(&resolved)];
    resumed.extend(opening(false));
    resumed.extend([
        Exchange::card(NOTIFIED_ISSUE, None),
        Exchange::resolve(&resolved),
        Exchange::membership_numbered(NOTIFIED_ISSUE),
    ]);
    let published = reviewed(&roadmap(&provider, &[], resumed).await);

    assert_eq!(published["breakdown"], "resumed");
    assert_eq!(
        progress(&published["published"]),
        ["ITEM-001 published", "ITEM-002 published", "ITEM-004 published"]
    );
    assert_eq!(published["published"]["separated"], audit_separation());
    assert_eq!((creates_sent(&provider), sent(&provider, "Update")), (4, 0));
    provider.model.assert_exhausted();
}

// A target's published roadmap never moves to another destination: a
// `[roadmap]` naming another repository or board, or names GitHub now
// resolves to other nodes, is refused before anything is drafted or
// written, and the hint says to restore the destination.
#[tokio::test]
async fn roadmap_moved() {
    let (provider, _) = published_both(Vec::<String>::new()).await;
    let ids = |repository_id: &str, project_id: &str| Resolved {
        repository_id: repository_id.to_owned(),
        project_id: project_id.to_owned(),
        ..Resolved::default()
    };
    let moves = [
        ("repository", "disposable/other", BOARD, ids("R_2", PROJECT_ID)),
        ("board", REPOSITORY, 8, ids("R_1", "PVT_2")),
        ("node ids", REPOSITORY, BOARD, ids("R_2", "PVT_2")),
    ];
    let before = provider.storage.snapshot().await;

    for (moved, repository, project, resolved) in moves {
        let resolved = Resolved {
            repository_name: repository.to_owned(),
            ..resolved
        };
        let resolve = Exchange::resolve_at(repository, project, &resolved);
        let config = provider.write_project("moved.toml", roadmap_config(repository, project));
        for flags in [&["--feedback", COMBINE][..], &[][..]] {
            let mut argv = vec!["emery", "--format", "json", "roadmap", "--config", &config];
            argv.extend(flags);
            let resp = roadmap_argv(&provider, &argv, [resolve.clone()]).await;

            let envelope = roadmap_refused(&resp, 5, "conflict");
            assert!(message(&envelope).contains(DESTINATION_MOVED), "{moved}: {envelope}");
            let hint = envelope["hint"].as_str().expect("a hint");
            assert!(hint.contains("restore `repository` and `project`"), "{moved}: {hint}");
            assert!(!hint.contains("lineage"), "{moved}: {hint}");
        }
    }
    assert_eq!(provider.storage.snapshot().await, before, "nothing is written");
    provider.model.assert_exhausted();
}

// A configuration naming no destination is refused before any model turn
// or write.
#[tokio::test]
async fn roadmap_unconfigured() {
    let (provider, _) = staged_order_export().await;
    let config = provider.write_project(
        "target-only.toml",
        "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n",
    );
    let resp = cli(&provider, &["emery", "--format", "json", "roadmap", "--config", &config]).await;
    let envelope = roadmap_refused(&resp, 1, "bad_request");
    assert!(message(&envelope).contains("`[roadmap]`"), "{envelope}");
    assert!(envelope["hint"].as_str().is_some_and(|hint| hint.contains("`[roadmap]`")));
    roadmap_untouched(&provider).await;
}
