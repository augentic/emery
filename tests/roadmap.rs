//! Verifies the roadmap review's pin and recheck of a staged proposal through the engine guest driver.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use emery_engine::roadmap::Pin;
use emery_engine::vcs::{PROJECT, REVISION, TargetRef};
use omnia_sdk::bad_gateway;
use omnia_sdk::command::Response;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use support::provider::{Provider, evidence, requirement};
use support::storage::staged;
use support::store::{seed, stage};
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

#[derive(Serialize)]
#[serde(rename_all = "kebab-case", tag = "op")]
enum Scenario {
    Pin { target: TargetRef },
    Recheck { pin: Pin },
}

#[derive(Debug, Deserialize)]
struct PinnedView {
    pin: Pin,
    base: PairView,
    proposed: PairView,
    changes: Vec<ChangeView>,
}

impl PinnedView {
    fn change_summary(&self) -> Vec<String> {
        self.changes.iter().map(|change| format!("{} {}", change.operation, change.id)).collect()
    }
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

impl SpecView {
    fn requirement(&self, id: &str) -> Option<&Value> {
        self.requirements.iter().find(|requirement| requirement["id"] == id)
    }
}

#[derive(Debug, Deserialize)]
struct DesignView {
    decisions: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct ChangeView {
    operation: String,
    id: String,
    old: Option<Value>,
    new: Option<Value>,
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

// A provider over the project checkout, whose head holds the order-export
// pair and no result branch.
fn holding() -> Provider {
    let provider = Provider::idle();
    provider.files.holds_bytes(REVISION, "spec/spec.json", PAIR_SPEC);
    provider.files.holds_bytes(REVISION, "spec/design.json", PAIR_DESIGN);
    provider
}

// The order-export amendment staged over the checkout's head; returns the
// provider and the proposal's id.
async fn order_export() -> (Provider, String) {
    let provider = holding();
    let id =
        stage(&provider.storage, TARGET, Some(HEAD), None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    (provider, id)
}

// Runs one driver operation, holding it to write no storage and no commit,
// branch, or repository.
async fn drive(provider: &Provider, scenario: Scenario) -> Response {
    let before = provider.storage.snapshot().await;
    let payload = serde_json::to_string(&scenario).expect("scenario JSON");
    let resp = provider.drive(ENGINE_ROADMAP, [payload]).await;
    assert_eq!(provider.storage.snapshot().await, before, "the review writes no storage");
    let writes: Vec<String> = provider
        .vcs
        .calls()
        .into_iter()
        .filter(|call| WRITES.iter().any(|write| call.starts_with(write)))
        .collect();
    assert!(writes.is_empty(), "the review writes no repository: {writes:?}");
    resp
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

// --- pinning ---

// The order-export amendment is pinned with what it changes and what it
// keeps: the CSV retirement, the JSON and decision changes, and the
// permission rule standing unchanged in the proposed pair.
#[tokio::test]
async fn order_export_pinned() {
    let (provider, id) = order_export().await;

    let view = pinned(&provider, project_target()).await;

    assert_eq!(view.pin.proposal(), id);
    assert_eq!(view.pin.target(), &project_target());
    assert_eq!(view.pin.commit(), Some(HEAD));
    assert_eq!(view.pin.result(), None);
    assert_eq!(view.change_summary(), ["retire REQ-001", "change REQ-002", "change ADR-001"]);
    let retired = &view.changes[0];
    assert!(retired.old.is_some() && retired.new.is_none(), "{retired:?}");
    let permission = view
        .proposed
        .spec
        .requirement("REQ-003")
        .expect("the permission rule stands in the proposed pair");
    assert_eq!(Some(permission), view.base.spec.requirement("REQ-003"), "and stands unchanged");

    recheck_ok(&provider, view.pin).await;
}

// A new target's proposal is pinned against an empty pair.
#[tokio::test]
async fn bootstrap() {
    let provider = Provider::idle();
    stage(&provider.storage, TARGET, None, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

    let view = pinned(&provider, bootstrap_target()).await;

    assert_eq!(view.change_summary(), ["add REQ-002", "add REQ-003", "add ADR-001"]);
    assert!(view.base.spec.requirements.is_empty(), "{view:?}");
    assert!(view.base.design.decisions.is_empty(), "{view:?}");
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
    let (mut provider, _) = order_export().await;
    provider.source.evidence.insert("docs".to_owned(), Err(bad_gateway!("the adapter exploded")));
    assert_eq!(cli(&provider, &SPECIFY).await.exit, 4);
    pin_refused(&provider, project_target(), 2, "nothing-staged").await;

    let (mut provider, _) = order_export().await;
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

    let (provider, id) = order_export().await;
    assert_eq!(cli(&provider, &["emery", "specify", "--config", PROJECT_CONFIG]).await.exit, 1);
    assert_eq!(pinned(&provider, project_target()).await.pin.proposal(), id);
}

// --- rechecking ---

// A slot a later `specify` cleared leaves nothing for the pin to stand on.
#[tokio::test]
async fn recheck_cleared() {
    let (mut provider, _) = order_export().await;
    let view = pinned(&provider, project_target()).await;

    provider.source.evidence.insert("docs".to_owned(), Err(bad_gateway!("the adapter exploded")));
    assert_eq!(cli(&provider, &SPECIFY).await.exit, 4);

    recheck_refused(&provider, view.pin, 2, "nothing-staged").await;
}

// Another proposal staged over the same standing stops the pinned review,
// naming both, and is never selected in its place.
#[tokio::test]
async fn recheck_replaced() {
    let (provider, id) = order_export().await;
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
    let (provider, id) = order_export().await;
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
    let (provider, _) = order_export().await;
    let view = pinned(&provider, project_target()).await;

    provider.vcs.labelleds.script(".", Ok(HEAD.to_owned()));

    let refusal = recheck_refused(&provider, view.pin, 1, "proposal-stale").await;
    refusal.assert_mentions("now stands at");
}
