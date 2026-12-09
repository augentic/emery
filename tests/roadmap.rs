//! Verifies the roadmap review's pin, recheck, and saved breakdown of a staged proposal through the engine guest driver.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use std::collections::{BTreeMap, BTreeSet};

use emery_engine::roadmap::{CONTAINER, HEAD_KEY, Pin};
use emery_engine::vcs::{PROJECT, REVISION, TargetRef};
use omnia_sdk::bad_gateway;
use omnia_sdk::command::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use support::provider::{Provider, evidence, requirement};
use support::storage::staged;
use support::store::{drafting, record, seed, slot, stage};
use support::vcs::HEAD;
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

// The RFC 0001 order-export pair, and the amendment it is proposed into.
const PAIR_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const PAIR_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
const PROPOSED_SPEC: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");
const PROPOSED_DESIGN: &[u8] = include_bytes!("../design/order-export/proposed/design.json");
const EMPTY_DESIGN: &[u8] = b"{\n  \"emery\": 11,\n  \"decisions\": []\n}\n";

// The version-control calls that would write a commit, a branch, or a repository.
const WRITES: [&str; 5] = ["commit ", "label ", "init ", "clone ", "pushed "];

// The roadmap lineage the drafts are saved under.
const LINEAGE: &str = "review";
// A revision id no draft saved.
const UNSAVED: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[derive(Serialize)]
#[serde(rename_all = "kebab-case", tag = "op")]
enum Scenario {
    Pin { target: TargetRef },
    Recheck { pin: Pin },
    Draft { target: TargetRef, lineage: String },
    Load { target: String, lineage: String, revision: String },
}

fn draft_of(target: TargetRef) -> Scenario {
    Scenario::Draft {
        target,
        lineage: LINEAGE.to_owned(),
    }
}

fn load_of(lineage: &str, revision: &str) -> Scenario {
    Scenario::Load {
        target: TARGET.to_owned(),
        lineage: lineage.to_owned(),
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
}

impl ItemView {
    fn records(&self) -> Vec<String> {
        self.records.iter().map(|record| format!("{} {}", record.effect, record.id)).collect()
    }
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
    stage(&provider.storage, TARGET, Some(HEAD), None, PROPOSED_SPEC, PROPOSED_DESIGN).await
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

// Drafts a breakdown, holding it to write the lineage's head and the one
// revision it names, and nothing else: no staged proposal, pair, or branch.
async fn drafted(provider: &Provider, target: TargetRef) -> SavedView {
    let before = provider.storage.snapshot().await;
    let resp = run(provider, draft_of(target)).await;
    assert_eq!(resp.exit, 0, "{}", String::from_utf8_lossy(&resp.stderr));
    let saved: SavedView = serde_json::from_slice(&resp.stdout).expect("the saved view");

    let after = provider.storage.snapshot().await;
    let object = format!("{CONTAINER}/{}.json", saved.revision);
    assert_eq!(
        changed(&before.state, &after.state),
        [head_key()],
        "only the lineage's head changes"
    );
    assert_eq!(after.state[&head_key()], head_record(&saved.revision));
    assert_eq!(changed(&before.objects, &after.objects), [object], "only the revision is added");
    saved
}

fn changed(before: &BTreeMap<String, Vec<u8>>, after: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
    let keys: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    keys.into_iter().filter(|key| before.get(*key) != after.get(*key)).cloned().collect()
}

async fn draft_refused(provider: &Provider, target: TargetRef, exit: u8, code: &str) -> Refusal {
    let resp = run(provider, draft_of(target)).await;
    parse_refusal(&resp, exit, code)
}

async fn loaded(provider: &Provider, lineage: &str, revision: &str) -> Value {
    let resp = drive(provider, load_of(lineage, revision)).await;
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
    assert_eq!(breakdown.pin.commit(), Some(HEAD));
    assert_eq!(breakdown.pin.result(), None);
    assert_eq!(listed(&breakdown.changes), ["retire REQ-001", "change REQ-002", "change ADR-001"]);
    assert_eq!((breakdown.version, breakdown.lineage.as_str()), (1, LINEAGE));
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
    let reloaded = loaded(&provider, LINEAGE, &saved.revision).await;
    assert_eq!(reloaded["breakdown"]["items"][1]["id"], "ITEM-002");
    recheck_ok(&provider, breakdown.pin.clone()).await;

    provider.source.evidence.insert("docs".to_owned(), Err(bad_gateway!("the adapter exploded")));
    assert_eq!(cli(&provider, &SPECIFY).await.exit, 4);
    assert_eq!(loaded(&provider, LINEAGE, &saved.revision).await, reloaded);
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
    stage(&provider.storage, TARGET, Some(HEAD), None, &spec, PAIR_DESIGN).await;

    let saved = drafted(&provider, project_target()).await;

    assert_eq!(listed(&saved.covered), ["change REQ-002"]);
    let brief = provider.model.seen()[0].messages.join("\n");
    for path in ["/orders/export/json", "/orders/export.json"] {
        assert!(brief.contains(path), "the brief carries `{path}`: {brief}");
    }
    provider.model.assert_exhausted();
}

// A record the proposal neither states nor retires, and an item that
// changes nothing, are findings the model repairs before anything is saved.
#[tokio::test]
async fn corrected() {
    let mut unknown = csv_item();
    unknown["records"] = json!(["REQ-001", "REQ-009"]);
    let mut constraint = json_item();
    constraint["records"] = json!(["REQ-003"]);
    let rejected = json!({ "items": [unknown, constraint] }).to_string();
    let provider = holding_answering([rejected, breakdown_answer()]);
    stage_order_export(&provider).await;

    let saved = drafted(&provider, project_target()).await;

    let exchanges = provider.model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the first answer is rejected");
    assert!(correction.contains("item 1 names `REQ-009`"), "{correction}");
    assert!(correction.contains("item 2 names no record the proposal adds"), "{correction}");
    assert_eq!(saved.breakdown.items.len(), 2);
    provider.model.assert_exhausted();
}

// Answers that never pass the checks, or never have the answer's shape,
// save nothing.
#[tokio::test]
async fn refused_answers() {
    let mut unknown = csv_item();
    unknown["records"] = json!(["REQ-009"]);
    let cases = [
        (json!({ "items": [unknown] }).to_string(), 1, "exhausted"),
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

// A second draft of the lineage replaces the head, names the revision it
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
    assert_eq!(loaded(&provider, LINEAGE, &first.revision).await["revision"], first.revision);
    provider.model.assert_exhausted();
}

// A malformed lineage is refused before any pin or model turn.
#[tokio::test]
async fn malformed_lineage() {
    let (provider, _) = staged_order_export().await;
    let bad = Scenario::Draft {
        target: project_target(),
        lineage: "Not Kebab".to_owned(),
    };

    parse_refusal(&drive(&provider, bad).await, 1, "bad_request");
    provider.model.assert_exhausted();
}

// A revision another lineage saved, or none did, is not found; a malformed
// id or lineage is refused.
#[tokio::test]
async fn unsaved_revisions() {
    let provider = holding_answering([breakdown_answer()]);
    stage_order_export(&provider).await;
    let saved = drafted(&provider, project_target()).await;

    for (lineage, revision, exit, code) in [
        (LINEAGE, UNSAVED, 2, "not_found"),
        ("other", saved.revision.as_str(), 2, "not_found"),
        (LINEAGE, "not-an-id", 1, "bad_request"),
        ("Not Kebab", saved.revision.as_str(), 1, "bad_request"),
    ] {
        let resp = drive(&provider, load_of(lineage, revision)).await;
        parse_refusal(&resp, exit, code);
    }
    provider.model.assert_exhausted();
}

// --- pinning ---

// A new target's proposal is pinned against an empty pair.
#[tokio::test]
async fn bootstrap() {
    let provider = Provider::idle();
    stage(&provider.storage, TARGET, None, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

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
    stage(&provider.storage, "other", Some(HEAD), None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

    let refusal = pin_refused(&provider, project_target(), 2, "nothing-staged").await;

    refusal.assert_mentions(&format!("target `{TARGET}`"));
    assert!(staged(&provider.storage, "other").await.is_some(), "another target's stands");
}

// A proposal drafted over another commit, or before the result branch was
// published over the same one, is stale.
#[tokio::test]
async fn stale() {
    let provider = holding();
    stage(&provider.storage, TARGET, Some(ELSEWHERE), None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    let refusal = pin_refused(&provider, project_target(), 1, "proposal-stale").await;
    refusal.assert_mentions(&format!("`{ELSEWHERE}`"));

    let provider = holding();
    provider.vcs.labelleds.script(".", Ok(PUBLISHED.to_owned()));
    provider.vcs.descends.script(".", Ok(true));
    stage(&provider.storage, TARGET, Some(PUBLISHED), None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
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
    stage(&provider.storage, TARGET, Some(HEAD), None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    pin_refused(&provider, project_target(), 1, "spec-legacy").await;

    let provider = Provider::idle();
    provider.files.holds(REVISION, "src/lib.rs", "pub fn orders() {}\n");
    pin_refused(&provider, project_target(), 1, "target-unmanaged").await;

    // the checkout holds commits the published result branch lacks
    let provider = holding();
    provider.vcs.labelleds.script(".", Ok(PUBLISHED.to_owned()));
    provider.vcs.descends.script(".", Ok(false));
    provider.vcs.descends.script(".", Ok(true));
    stage(
        &provider.storage,
        TARGET,
        Some(PUBLISHED),
        Some(PUBLISHED),
        PROPOSED_SPEC,
        PROPOSED_DESIGN,
    )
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
        stage(&provider.storage, TARGET, Some(HEAD), None, PROPOSED_SPEC, EMPTY_DESIGN).await;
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
        stage(&provider.storage, TARGET, Some(HEAD), Some(HEAD), PROPOSED_SPEC, PROPOSED_DESIGN)
            .await;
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
