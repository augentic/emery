//! Verifies current documents and staged proposals through `emery show` over scripted storage.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use emery_engine::STAGED_CONTAINER;
use emery_engine::vcs::REVISION;
use omnia_wasi_vcs::Error;
use serde_json::{Value, json};
use support::layout::laid_out;
use support::provider::Provider;
use support::store::{proposal_contracts, ready, save_change, slot, stage, stage_contracts};
use support::vcs::{HEAD, entry};
use support::{cli_ok, fail};

// The one-source reference `specify` names; the scripted loader lands any
// exact package reference.
const SOURCE: &str = "acme:source@1.0.0";
// The target every verb reads through, into the project checkout.
const PROJECT_CONFIG: &str = "tests/build/project.toml";
// A target naming no repository: absent, a new target, until `specify` starts it.
const CREATED_CONFIG: &str = "tests/build/created.toml";
// Both configs name the target for its adapter's package.
const TARGET: &str = "builder";

// The specification the order-export journey seeds its target with.
const CURRENT_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const CURRENT_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
const CURRENT_CONTRACTS: &[u8] =
    include_bytes!("../design/order-export/current/spec/contracts.json");
const CURRENT: Files = &[
    ("spec.json", CURRENT_SPEC),
    ("design.json", CURRENT_DESIGN),
    ("contracts.json", CURRENT_CONTRACTS),
];
// The specification the order-export change proposes.
const PROPOSED_SPEC: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");
const PROPOSED_DESIGN: &[u8] = include_bytes!("../design/order-export/proposed/design.json");
const PROPOSED_CONTRACTS: &[u8] = include_bytes!("../design/order-export/proposed/contracts.json");

// The order-export change list as `show amendment` renders it.
const ORDER_CHANGES: &str = "# Changes

3 changes: retire REQ-001, change REQ-002, change ADR-001

## Retire REQ-001

### Requirement: orders.export-csv

ID: REQ-001

An authorized operator can download their visible orders as CSV.

#### SCN-001: Download the CSV export

- **GIVEN** an operator has export permission
- **WHEN** the operator downloads the CSV export
- **THEN** they receive their visible orders as CSV

## Change REQ-002

**Before**

### Requirement: orders.export-json

ID: REQ-002

An authorized operator can download their visible orders as JSON.

#### SCN-001: Download the JSON export

- **GIVEN** an operator has export permission
- **WHEN** the operator downloads the JSON export
- **THEN** they receive their visible orders as JSON

**After**

### Requirement: orders.export-json

ID: REQ-002

An authorized operator can download their visible orders as JSON and see how many were included.

#### SCN-001: Download the JSON export

- **GIVEN** an operator has export permission
- **WHEN** the operator downloads the JSON export
- **THEN** they receive their visible orders as JSON

#### SCN-002: Count two visible orders

- **GIVEN** an operator has export permission
- **GIVEN** two orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains those two orders and reports a count of 2

#### SCN-003: Count no visible orders

- **GIVEN** an operator has export permission
- **GIVEN** no orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains no orders and reports a count of 0

## Change ADR-001

**Before**

### ADR-001: JSON order export response

#### Context

Clients consume the orders included in a single export.

#### Decision

Return a JSON object with an orders array.

**After**

### ADR-001: JSON order export response

#### Context

Clients consume the orders included in a single export.

#### Decision

Return a JSON object with an orders array and an integer orderCount alongside it. Set orderCount to the number of entries in that array.
";

// The order-export proposal's three documents as `show amendment` renders
// them after its change list.
const PROPOSED_DOCUMENTS: &str = "# Specification

### Requirement: orders.export-json

ID: REQ-002

An authorized operator can download their visible orders as JSON and see how many were included.

#### SCN-001: Download the JSON export

- **GIVEN** an operator has export permission
- **WHEN** the operator downloads the JSON export
- **THEN** they receive their visible orders as JSON

#### SCN-002: Count two visible orders

- **GIVEN** an operator has export permission
- **GIVEN** two orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains those two orders and reports a count of 2

#### SCN-003: Count no visible orders

- **GIVEN** an operator has export permission
- **GIVEN** no orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains no orders and reports a count of 0

### Requirement: orders.export-permission

ID: REQ-003

Only an operator with export permission may download an order export.

#### SCN-001: Deny an operator without permission

- **GIVEN** an operator does not have export permission
- **WHEN** the operator requests an order export
- **THEN** the request is denied without disclosing any orders

# Design

## ADR-001: JSON order export response

### Context

Clients consume the orders included in a single export.

### Decision

Return a JSON object with an orders array and an integer orderCount alongside it. Set orderCount to the number of entries in that array.

# Contracts
";

// The files a target's `spec/` holds, by name.
type Files<'a> = &'a [(&'a str, &'a [u8])];

fn parsed(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("JSON")
}

// A target whose head holds `files` under `spec/` and no result branch.
fn holding(files: Files) -> Provider {
    let provider = Provider::idle();
    for (name, body) in files {
        provider.files.holds_bytes(REVISION, &format!("spec/{name}"), body);
    }
    provider
}

fn system() -> Value {
    json!({
        "spec.json": {"requirements": [
            {"id": "REQ-007", "subject": "delivery.refund", "statement": "Refund cancelled orders.",
             "scenarios": [{"id": "SCN-001", "name": "Cancel", "given": [],
                 "when": "The order is cancelled", "then": ["The charge is refunded"]}]},
            {"id": "REQ-006", "subject": "delivery.quote", "statement": "Quote delivery charges.",
             "scenarios": [
                 {"id": "SCN-002", "name": "Over limit", "given": ["A heavy parcel"],
                  "when": "A quote is requested", "then": ["No quote is offered"]},
                 {"id": "SCN-001", "name": "At limit", "given": ["Zone A", "A 2 kg parcel"],
                  "when": "A quote is requested", "then": ["The charge is £5", "Tax is included"]}
             ]}
        ]},
        "design.json": {"decisions": [
            {"id": "ADR-002", "title": "Interactive quotes", "context": "Checkout waits.",
             "decision": "Use HTTP.", "consequences": ["Slow calls delay checkout."]},
            {"id": "ADR-001", "title": "Currency", "context": "We settle in pounds.",
             "decision": "Store pence.", "consequences": []}
        ]},
        "contracts.json": {"contracts": [
            {"id": "CON-002", "name": "Tariffs", "description": "Delivery rates.",
             "requirements": ["REQ-007", "REQ-006"], "content": "| Zone A | £5 |\n"},
            {"id": "CON-001", "name": "Currencies", "description": "Allowed currencies.",
             "requirements": [], "content": "- GBP\n"}
        ]}
    })
}

// A target whose head holds `documents` by name, laid out as Emery writes
// them, and no result branch.
fn system_target(documents: &Value) -> Provider {
    let provider = Provider::idle();
    for (name, document) in documents.as_object().expect("documents") {
        let bytes = laid_out(document);
        provider.files.holds_bytes(REVISION, &format!("spec/{name}"), &bytes);
    }
    provider
}

// A target whose head holds `documents` by name as compact JSON.
fn compact_target(documents: &Value) -> Provider {
    let provider = Provider::idle();
    for (name, document) in documents.as_object().expect("documents") {
        let bytes = document.to_string();
        provider.files.holds_bytes(REVISION, &format!("spec/{name}"), bytes.as_bytes());
    }
    provider
}

fn read_only(provider: &Provider) {
    assert!(provider.vcs.calls().contains(&format!("add . {REVISION} {HEAD}")));
    assert!(provider.vcs.messages().is_empty(), "nothing is committed");
    assert!(provider.files.writes().is_empty(), "no documents are rewritten");
    assert!(provider.source.calls().is_empty(), "no extraction");
    assert!(provider.target.calls().is_empty(), "no build");
    assert!(provider.target.inits().is_empty(), "no initialisation");
    assert!(provider.target.verifies().is_empty(), "no verification");
}

#[tokio::test]
async fn system_documents() {
    let documents = system();
    let provider = system_target(&documents);
    stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    let before = provider.storage.snapshot().await;
    for (artifact, expected) in [
        ("spec", ["REQ-006", "SCN-001: At limit", "The charge is £5", "Tax is included"]),
        ("design", ["ADR-002", "Use HTTP.", "Consequences", "Slow calls delay checkout."]),
    ] {
        let resp = cli_ok(
            &provider,
            &["emery", "--format", "json", "show", artifact, "--config", PROJECT_CONFIG],
        )
        .await;
        let envelope = parsed(&resp.stdout);
        assert_eq!(envelope["revision"], HEAD);
        assert_eq!(envelope["document"], documents[format!("{artifact}.json")]);
        let body = envelope["body"].as_str().expect("Markdown");
        assert!(body.starts_with(&format!("---\ncommit: {HEAD}\n---\n\n")), "{body}");
        for text in expected {
            assert!(body.contains(text), "{body}");
        }
    }
    assert_eq!(provider.storage.snapshot().await, before);

    read_only(&provider);

    let empty = system_target(&json!({
        "spec.json": {"requirements": []},
        "design.json": {"decisions": []},
        "contracts.json": {"contracts": []}
    }));
    let resp = cli_ok(&empty, &["emery", "show", "spec", "--config", PROJECT_CONFIG]).await;
    assert_eq!(resp.stdout, format!("---\ncommit: {HEAD}\n---\n\n# Specification\n").as_bytes());
    read_only(&empty);
}

#[tokio::test]
async fn system_documents_incomplete() {
    for name in ["spec.json", "design.json", "contracts.json"] {
        let mut documents = system();
        documents.as_object_mut().unwrap().remove(name);
        let provider = system_target(&documents);
        let envelope = fail(
            &provider,
            &["emery", "show", "spec", "--config", PROJECT_CONFIG],
            1,
            "spec-incomplete",
        )
        .await;
        assert!(envelope["message"].as_str().unwrap().contains(name), "{envelope}");
        read_only(&provider);
    }
}

#[tokio::test]
async fn unreadable_contracts() {
    let provider = system_target(&system());
    provider.files.holds_bytes(REVISION, "spec/contracts.json", b"{");
    for artifact in ["spec", "design"] {
        let envelope = fail(
            &provider,
            &["emery", "show", artifact, "--config", PROJECT_CONFIG],
            1,
            "spec-malformed",
        )
        .await;
        assert!(envelope["message"].as_str().unwrap().contains("contracts.json"), "{envelope}");
    }
    read_only(&provider);
}

// A field given twice is malformed, whichever value a JSON reader would keep:
// a document's list, and a record's field.
#[tokio::test]
async fn duplicate_field() {
    let spec = serde_json::to_string(&system()["spec.json"]).expect("JSON");
    for (doubled, field) in [
        (spec.replacen('{', r#"{"requirements":[],"#, 1), "requirements"),
        (
            spec.replacen(r#"{"id":"REQ-007""#, r#"{"statement":"Shadowed.","id":"REQ-007""#, 1),
            "statement",
        ),
    ] {
        assert_ne!(doubled, spec, "the fixture doubles `{field}`");
        let provider = system_target(&system());
        provider.files.holds_bytes(REVISION, "spec/spec.json", doubled.as_bytes());
        let envelope = fail(
            &provider,
            &["emery", "show", "design", "--config", PROJECT_CONFIG],
            1,
            "spec-malformed",
        )
        .await;
        let message = envelope["message"].as_str().expect("a message");
        assert!(message.contains("`spec.json`"), "{envelope}");
        assert!(message.contains(&format!("duplicate field `{field}`")), "{envelope}");
        read_only(&provider);
    }
}

#[tokio::test]
async fn system_documents_invalid() {
    let mut cases = vec![
        ("/plan.json", json!({}), "spec-ambiguous", "plan.json"),
        ("/design.json/request", json!(1), "spec-malformed", "request"),
        ("/spec.json/requirements/0/trigger", json!({}), "spec-malformed", "trigger"),
        ("/design.json/decisions/0/requirements", json!([]), "spec-malformed", "requirements"),
        (
            "/spec.json/requirements/1/scenarios/0/then",
            json!("No quote"),
            "spec-malformed",
            "spec.json",
        ),
        ("/contracts.json/contracts/0/pin", json!("x"), "spec-malformed", "pin"),
        ("/design.json", json!([12, []]), "spec-malformed", "design.json"),
        // serde reads a record from an array of its fields in order
        (
            "/spec.json/requirements/0",
            json!(["REQ-007", "delivery.refund", "Refund cancelled orders.", [
                {"id": "SCN-001", "name": "Cancel", "given": [],
                 "when": "The order is cancelled", "then": ["The charge is refunded"]}
            ]]),
            "spec-malformed",
            "spec.json",
        ),
        (
            "/spec.json/requirements/1/scenarios/0",
            json!(["SCN-002", "Over limit", [], "A quote is requested", ["No quote"]]),
            "spec-malformed",
            "spec.json",
        ),
    ];
    for (path, value, named) in [
        ("/spec.json/requirements/0/id", json!("REQ-006"), "REQ-006"),
        ("/spec.json/requirements/0/id", json!("REQ-new"), "REQ-new"),
        ("/spec.json/requirements/0/subject", json!(" "), "REQ-007"),
        ("/spec.json/requirements/0/statement", json!(""), "REQ-007"),
        ("/spec.json/requirements/0/scenarios", json!([]), "REQ-007"),
        ("/spec.json/requirements/1/scenarios/0/id", json!("SCN-001"), "SCN-001"),
        ("/spec.json/requirements/1/scenarios/0/id", json!("SCN-000"), "SCN-000"),
        ("/spec.json/requirements/1/scenarios/0/name", json!(" "), "SCN-002"),
        ("/spec.json/requirements/1/scenarios/0/given", json!([" "]), "SCN-002"),
        ("/spec.json/requirements/1/scenarios/0/when", json!(""), "SCN-002"),
        ("/spec.json/requirements/1/scenarios/0/then", json!([]), "SCN-002"),
        ("/spec.json/requirements/1/scenarios/0/then", json!(["ok", " "]), "SCN-002"),
        ("/spec.json/requirements/1/scenarios/0/extra", json!(""), "extra"),
        ("/design.json/decisions/0/id", json!("ADR-001"), "ADR-001"),
        ("/design.json/decisions/0/id", json!("new"), "new"),
        ("/design.json/decisions/0/context", json!(""), "ADR-002"),
        ("/contracts.json/contracts/0/id", json!("CON-001"), "CON-001"),
        ("/contracts.json/contracts/0/id", json!("CON-1"), "CON-1"),
        ("/contracts.json/contracts", json!([{"id": "CON-001"}]), "name"),
        ("/contracts.json/contracts/0/content", json!(" \n\t"), "CON-002"),
        ("/contracts.json/contracts/0/content", json!({"file":"table"}), "contracts.json"),
        ("/contracts.json/contracts/0/requirements", json!(["REQ-009"]), "REQ-009"),
        ("/contracts.json/contracts/0/requirements", json!(["REQ-006", "REQ-006"]), "REQ-006"),
    ] {
        cases.push((path, value, "spec-malformed", named));
    }
    for (path, value, code, named) in cases {
        let mut documents = system();
        if let Some(slot) = documents.pointer_mut(path) {
            *slot = value;
        } else {
            let (parent, key) = path.rsplit_once('/').unwrap();
            documents.pointer_mut(parent).unwrap()[key] = value;
        }
        // compact documents, so each record rule is named before the layout;
        // an unexpected entry beside a valid specification stays laid out
        let provider = if code == "spec-ambiguous" {
            system_target(&documents)
        } else {
            compact_target(&documents)
        };
        // show the other view, so each refusal proves the whole set is read
        let artifact = if path.starts_with("/design") { "spec" } else { "design" };
        let envelope =
            fail(&provider, &["emery", "show", artifact, "--config", PROJECT_CONFIG], 1, code)
                .await;
        let message = envelope["message"].as_str().unwrap();
        assert!(message.contains(named) && message.contains(HEAD), "{path}: {envelope}");
        read_only(&provider);
    }
}

// A document carrying a format version is the format or malformed, never a
// version this reads: `show`, `specify` and `build` each refuse an
// otherwise valid specification whose `spec.json` carries an `emery` field,
// naming the document and the field, before any adapter loads.
#[tokio::test]
async fn stamped_document() {
    let mut documents = system();
    documents["spec.json"]["emery"] = json!(12);
    let provider = system_target(&documents);
    stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    for argv in [
        &["emery", "show", "spec", "--config", PROJECT_CONFIG][..],
        &["emery", "specify", SOURCE, "--config", PROJECT_CONFIG],
        &["emery", "build", "--config", PROJECT_CONFIG],
    ] {
        let envelope = fail(&provider, argv, 1, "spec-malformed").await;
        let message = envelope["message"].as_str().expect("a message");
        assert!(message.starts_with(&format!("`spec/` at commit `{HEAD}`")), "{envelope}");
        assert!(message.contains("`spec.json`") && message.contains("`emery`"), "{envelope}");
    }
    read_only(&provider);
}

#[tokio::test]
async fn show_amendment() {
    let provider = Provider::idle();
    let other_config = provider.write_project(
        "other.toml",
        "[target]\nname = \"other\"\nadapter = \"acme:builder@2.1.0\"\n",
    );
    provider.started("other");
    for (target, field) in [(TARGET, "orderCount"), ("other", "visibleCount")] {
        let design = String::from_utf8_lossy(PROPOSED_DESIGN).replace("orderCount", field);
        stage(&provider.storage, target, HEAD, None, PROPOSED_SPEC, design.as_bytes()).await;
    }
    for (config, own, other) in [
        (PROJECT_CONFIG, "orderCount", "visibleCount"),
        (&other_config, "visibleCount", "orderCount"),
    ] {
        let response = cli_ok(&provider, &["emery", "show", "amendment", "--config", config]).await;
        let shown = String::from_utf8_lossy(&response.stdout);
        assert!(shown.contains(own) && !shown.contains(other), "{shown}");
    }
}

// The order-export proposal is reviewed against the commit it was drafted
// over: CSV retired with its old scenario, JSON changed with its count
// scenarios, and ADR-001 revised, while the permission rule, which the
// change leaves alone, appears only in the complete proposed specification.
// The Markdown renders the same list the JSON carries.
#[tokio::test]
async fn amendment_changes() {
    let provider = holding(CURRENT);
    let id = stage_contracts(
        &provider.storage,
        TARGET,
        HEAD,
        None,
        [PROPOSED_SPEC, PROPOSED_DESIGN, PROPOSED_CONTRACTS],
    )
    .await;

    let resp = cli_ok(
        &provider,
        &["emery", "--format", "json", "show", "amendment", "--config", PROJECT_CONFIG],
    )
    .await;

    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    let document = &envelope["document"];
    let (base_spec, base_design) = (parsed(CURRENT_SPEC), parsed(CURRENT_DESIGN));
    let (spec, design) = (parsed(PROPOSED_SPEC), parsed(PROPOSED_DESIGN));
    assert_eq!(
        document["changes"],
        json!([
            {"operation": "retire", "id": "REQ-001", "old": base_spec["requirements"][0]},
            {"operation": "change", "id": "REQ-002",
             "old": base_spec["requirements"][1], "new": spec["requirements"][0]},
            {"operation": "change", "id": "ADR-001",
             "old": base_design["decisions"][0], "new": design["decisions"][0]},
        ]),
        "{envelope}"
    );
    let changes = &document["changes"];
    assert_eq!(
        changes[0]["old"]["scenarios"][0]["then"],
        json!(["they receive their visible orders as CSV"])
    );
    let counts: Vec<&Value> = changes[1]["new"]["scenarios"]
        .as_array()
        .expect("scenarios")
        .iter()
        .map(|s| &s["then"])
        .collect();
    assert!(
        counts.contains(&&json!(["it contains those two orders and reports a count of 2"])),
        "{counts:?}"
    );
    assert!(
        counts.contains(&&json!(["it contains no orders and reports a count of 0"])),
        "{counts:?}"
    );
    assert_eq!(document["spec"], spec, "REQ-003 stands in the complete proposed specification");
    assert_eq!(document["design"], design);
    assert_eq!(document["contracts"], parsed(PROPOSED_CONTRACTS));
    assert_eq!(document["base"], json!({"commit": HEAD, "result": null}), "{envelope}");

    let calls = provider.vcs.calls();
    assert!(
        calls.contains(&format!("add . {REVISION} {HEAD}")),
        "read at the pinned commit: {calls:?}"
    );
    // opening a working copy reads its head; the branch read is what would
    // find a later commit, and `amendment_pinned_base` in `tests/runtime.rs`
    // moves the branch under real Git
    assert!(
        !calls.iter().any(|call| call.starts_with("labelled ")),
        "the review never reads where the result branch stands now: {calls:?}"
    );
    let cuts: Vec<&String> = calls.iter().filter(|call| call.starts_with("add ")).collect();
    assert_eq!(cuts, [&format!("add . {REVISION} {HEAD}")], "one read, at the pin");

    let resp = cli_ok(&provider, &["emery", "show", "amendment", "--config", PROJECT_CONFIG]).await;
    let shown = String::from_utf8_lossy(&resp.stdout);
    let expected = format!(
        "---\nproposal: {id}\ntarget: {TARGET}\nbase: {HEAD}\n---\n\n{ORDER_CHANGES}\n{PROPOSED_DOCUMENTS}"
    );
    assert_eq!(shown, expected);
    assert_eq!(envelope["body"], *shown, "the JSON body is the text output");
}

// Once the target repository no longer holds the commit a proposal was
// drafted over, the review is refused naming that commit, with no fallback
// to where the repository stands now.
#[tokio::test]
async fn amendment_base_unavailable() {
    let provider = holding(CURRENT);
    let id = stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    provider.vcs.adds.script(REVISION, Err(Error::NotFound(HEAD.to_owned())));

    let envelope = fail(
        &provider,
        &["emery", "show", "amendment", "--config", PROJECT_CONFIG],
        2,
        "revision-not-found",
    )
    .await;

    let message = envelope["message"].as_str().expect("a message");
    assert!(
        message.starts_with(&format!(
            "proposal `{id}` was drafted over commit `{HEAD}`, which cannot be read: "
        )),
        "{envelope}"
    );
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("run `emery specify` again")),
        "{envelope}"
    );
    let calls = provider.vcs.calls();
    assert!(
        !calls.iter().any(|call| call.starts_with("labelled ")),
        "the result branch is not read in its place: {calls:?}"
    );
    assert_eq!(
        calls.iter().filter(|call| call.starts_with("add ")).count(),
        1,
        "no other commit is cut in its place: {calls:?}"
    );
    provider.vcs.assert_exhausted();
}

// `show amendment` reads the target's own slot: nothing staged for it, or a
// proposal staged for another target only, is `nothing-staged`, and a run
// naming no target is refused.
#[tokio::test]
async fn show_amendment_none() {
    let provider = Provider::idle();
    let argv = ["emery", "show", "amendment", "--config", PROJECT_CONFIG];
    let envelope = fail(&provider, &argv, 2, "nothing-staged").await;
    assert_eq!(envelope["message"], "no proposal is staged for target `builder`", "{envelope}");
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("emery specify")),
        "{envelope}"
    );

    stage(&provider.storage, "other", HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    fail(&provider, &argv, 2, "nothing-staged").await;
    fail(&provider, &["emery", "show", "amendment"], 1, "build-target-required").await;
}

// A new target specified and not yet built shows the empty specification its
// first commit holds, read at that commit, whatever is staged over it.
#[tokio::test]
async fn specified_not_built() {
    let provider = Provider::idle();
    provider.started(TARGET);
    stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

    for (artifact, records) in [("spec", "requirements"), ("design", "decisions")] {
        let argv = ["emery", "--format", "json", "show", artifact, "--config", CREATED_CONFIG];
        let shown: Value =
            serde_json::from_slice(&cli_ok(&provider, &argv).await.stdout).expect("one envelope");
        assert_eq!(shown["revision"], HEAD, "{shown}");
        assert_eq!(shown["document"][records], json!([]), "{shown}");
    }
}

// A target whose repository is gone holds no specification to show, and says
// which proposal is still staged for it, hinted to review it.
#[tokio::test]
async fn proposal_not_built() {
    let provider = Provider::idle();
    let id = stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

    let envelope = fail(
        &provider,
        &["emery", "show", "spec", "--config", CREATED_CONFIG],
        2,
        "spec-not-generated",
    )
    .await;

    assert!(
        envelope["message"]
            .as_str()
            .is_some_and(|text| text.contains(&format!("proposal `{id}` is staged and not built"))),
        "{envelope}"
    );
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("emery show amendment")),
        "{envelope}"
    );
}

// A proposal whose stored documents no longer hash to the id its record
// names is corruption, so `show amendment` fails closed rather than
// rendering it; so is a record naming documents the container lacks.
#[tokio::test]
async fn corrupt_proposal() {
    let argv = ["emery", "show", "amendment", "--config", PROJECT_CONFIG];
    let provider = Provider::idle();
    let id = stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    let tampered = String::from_utf8_lossy(PROPOSED_SPEC).replace("as JSON", "as XML");
    provider
        .storage
        .insert_object(STAGED_CONTAINER, &format!("{id}/1/spec.json"), tampered.as_bytes())
        .await;
    let envelope = fail(&provider, &argv, 3, "server_error").await;
    assert!(
        envelope["message"]
            .as_str()
            .is_some_and(|text| text.contains("does not hold the documents its id names")),
        "{envelope}"
    );

    let provider = Provider::idle();
    let record = ready(1, "0123456789abcdef", TARGET, HEAD, None);
    provider.storage.insert_state(&slot(TARGET), record.as_bytes()).await;
    fail(&provider, &argv, 3, "server_error").await;

    provider
        .storage
        .insert_object(STAGED_CONTAINER, "0123456789abcdef/1/spec.json", PROPOSED_SPEC)
        .await;
    let envelope = fail(&provider, &argv, 3, "server_error").await;
    assert!(
        envelope["message"]
            .as_str()
            .is_some_and(|text| text.contains("does not contain `design.json`")),
        "{envelope}"
    );
}

// The commit order-export change 142 was authored at, before a later
// delivery moved the target to `HEAD`.
const AUTHORED: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";

fn scenario(id: &str, name: &str, given: &[&str], when: &str, then: &str) -> Value {
    json!({"id": id, "name": name, "given": given, "when": when, "then": [then]})
}

fn requirement(id: &str, subject: &str, statement: &str, scenarios: &[Value]) -> Value {
    json!({"id": id, "subject": subject, "statement": statement, "scenarios": scenarios})
}

fn csv_export() -> Value {
    requirement(
        "REQ-001",
        "orders.export-csv",
        "An authorized operator can download their visible orders as CSV.",
        &[scenario(
            "SCN-001",
            "Download the CSV export",
            &["an operator has export permission"],
            "the operator downloads the CSV export",
            "they receive their visible orders as CSV",
        )],
    )
}

// The JSON export's one standing scenario.
fn download() -> Value {
    scenario(
        "SCN-001",
        "Download the JSON export",
        &["an operator has export permission"],
        "the operator downloads the JSON export",
        "they receive their visible orders as JSON",
    )
}

fn json_export() -> Value {
    requirement(
        "REQ-002",
        "orders.export-json",
        "An authorized operator can download their visible orders as JSON.",
        &[download()],
    )
}

// The JSON export as change 142 proposes it: the download stands and two
// count scenarios join it.
fn counted_export() -> Value {
    let count = |id: &str, name: &str, visible: &str, then: &str| {
        scenario(
            id,
            name,
            &["an operator has export permission", visible],
            "the operator downloads the JSON export",
            then,
        )
    };
    requirement(
        "REQ-002",
        "orders.export-json",
        "An authorized operator can download their visible orders as JSON and see how many were included.",
        &[
            download(),
            count(
                "SCN-002",
                "Count two visible orders",
                "two orders are visible to them",
                "it contains those two orders and reports a count of 2",
            ),
            count(
                "SCN-003",
                "Count no visible orders",
                "no orders are visible to them",
                "it contains no orders and reports a count of 0",
            ),
        ],
    )
}

// The permission, its denial outcome as given.
fn permission(denied: &str) -> Value {
    let request = |id: &str, name: &str, given: &str, then: &str| {
        scenario(id, name, &[given], "the operator requests an order export", then)
    };
    requirement(
        "REQ-003",
        "orders.export-permission",
        "Only an operator with export permission may download an order export.",
        &[
            request(
                "SCN-001",
                "Deny an operator without permission",
                "an operator does not have export permission",
                denied,
            ),
            request(
                "SCN-002",
                "Allow an operator with permission",
                "an operator has export permission",
                "the export proceeds",
            ),
            request(
                "SCN-003",
                "Audit an allowed export",
                "an operator has export permission",
                "the export is recorded",
            ),
        ],
    )
}

const REFUSED: &str = "the request is denied without disclosing any orders";
const LOGGED: &str = "the request is denied and logged without disclosing any orders";

fn response(content: &str) -> Value {
    json!({"id": "CON-003", "name": "Order export response",
        "description": "The JSON body the client requires.", "requirements": ["REQ-002"],
        "content": content})
}

const RESPONSE: &str = "A JSON object with an `orders` array.\n";
const COUNTED: &str =
    "A JSON object with an `orders` array and an integer `orderCount` equal to its length.\n";

fn decision() -> Value {
    json!({"id": "ADR-001", "title": "JSON order export response",
        "context": "Clients consume the orders included in a single export.",
        "decision": "Return a JSON object.", "consequences": []})
}

// The three documents of the order export, holding `requirements`.
fn orders(requirements: &[Value]) -> Value {
    json!({
        "spec.json": {"requirements": requirements},
        "design.json": {"decisions": [decision()]},
        "contracts.json": {"contracts": [response(RESPONSE)]},
    })
}

// Change 142 of RFC 0005 for this target: retire CSV export, count the
// orders a JSON export returns, and require the count in its response.
fn change_142(authored_at: &str) -> Value {
    json!({
        "target": TARGET,
        "authored-at": authored_at,
        "title": "Retire CSV and count exported orders",
        "intent": "Retire CSV export. Show how many orders the JSON export returned, including zero.",
        "notes": ["Permissions stay as they are."],
        "base": {"requirements": [csv_export(), json_export()], "decisions": [],
            "contracts": [response(RESPONSE)]},
        "proposed": {"requirements": [counted_export()], "decisions": [],
            "contracts": [response(COUNTED)]},
        "work-items": [
            {"id": "csv", "title": "Retire CSV export", "description": "Withdraw the CSV download.",
             "records": ["REQ-001"], "depends-on": []},
            {"id": "count", "title": "Count exported orders", "description": "Report the count.",
             "records": ["REQ-002", "CON-003"], "depends-on": []}],
        "citations": [{"record-id": "CON-003", "source": "design-note", "claim": "orders.response",
            "path": "notes/export.md#L3"}],
    })
}

// `change_142` with daily scheduling added under a placeholder.
fn scheduled(authored_at: &str) -> Value {
    let mut request = change_142(authored_at);
    let schedule = requirement(
        "REQ-NEW-1",
        "orders.export-schedule",
        "An operator can have their orders exported every day.",
        &[scenario(
            "SCN-001",
            "Export daily",
            &[],
            "a day passes",
            "the operator receives that day's export",
        )],
    );
    request["proposed"]["requirements"].as_array_mut().expect("requirements").push(schedule);
    request["work-items"].as_array_mut().expect("work items").push(json!(
        {"id": "schedule", "title": "Schedule exports", "description": "Export every day.",
         "records": ["REQ-NEW-1"], "depends-on": []}));
    request
}

// A request authored at `authored_at` that edits one record, from `from`
// to `to`, each a requirement or a contract.
fn one_edit(authored_at: &str, from: &Value, to: &Value) -> Value {
    let kind = if from["id"].as_str().is_some_and(|id| id.starts_with("CON-")) {
        "contracts"
    } else {
        "requirements"
    };
    let side = |record: &Value| {
        let mut side = json!({"requirements": [], "decisions": [], "contracts": []});
        side[kind] = json!([record]);
        side
    };
    json!({
        "target": TARGET, "authored-at": authored_at, "title": "Edit one record",
        "intent": "Edit one record.", "notes": [],
        "base": side(from), "proposed": side(to),
        "work-items": [{"id": "edit", "title": "Edit it", "description": "One edit.",
            "records": [from["id"]], "depends-on": []}],
        "citations": [],
    })
}

// A target whose history holds `commits` in order, each over the one before,
// each a commit and the documents it holds; the last is current.
fn history(commits: &[(&str, &Value)]) -> Provider {
    let provider = Provider::idle();
    let mut parent: Option<&str> = None;
    for (commit, documents) in commits {
        for (name, document) in documents.as_object().expect("documents") {
            provider.files.holds_bytes(REVISION, &format!("spec/{name}"), &laid_out(document));
        }
        provider.files.commit(REVISION, commit);
        provider.vcs.commit_with_parents(".", &entry(commit, "documents"), parent.as_slice());
        parent = Some(commit);
    }
    provider
}

// The proposal ID of `documents` resolved over `commit`.
fn proposal_of(commit: &str, documents: &Value) -> String {
    let laid = |name: &str| laid_out(&documents[name]);
    let (spec, design, contracts) =
        (laid("spec.json"), laid("design.json"), laid("contracts.json"));
    proposal_contracts(TARGET, commit, [&spec, &design, &contracts])
}

// The review of change `id` as JSON, then as text, which the JSON body
// carries verbatim.
async fn reviewed(provider: &Provider, id: u64) -> (Value, String) {
    let id = id.to_string();
    let argv = ["emery", "--format", "json", "show", "change", &id, "--config", PROJECT_CONFIG];
    let envelope = parsed(&cli_ok(provider, &argv).await.stdout);
    let text =
        cli_ok(provider, &["emery", "show", "change", &id, "--config", PROJECT_CONFIG]).await;
    let text = String::from_utf8(text.stdout).expect("UTF-8");
    assert_eq!(envelope["body"], *text, "the JSON body is the text output");
    assert_eq!(envelope["revision"], envelope["document"]["proposal"]);
    (envelope["document"].clone(), text)
}

// Change 142 reviewed over the commit it was authored at: one whole change,
// CSV retired, the JSON export's scenarios named by ID, the response
// contract's content diffed and the permission untouched, while nothing is
// written, read from a source or asked of a model.
#[tokio::test]
async fn review_named_change() {
    let current = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let provider = history(&[(HEAD, &current)]);
    let id = save_change(&provider.storage, &change_142(HEAD)).await;
    let before = provider.storage.snapshot().await;

    let (document, text) = reviewed(&provider, id).await;
    assert_eq!(provider.storage.snapshot().await, before, "the review writes nothing");

    let proposed = json!({
        "spec.json": {"requirements": [counted_export(), permission(REFUSED)]},
        "design.json": {"decisions": [decision()]},
        "contracts.json": {"contracts": [response(COUNTED)]},
    });
    let proposal = proposal_of(HEAD, &proposed);
    assert_eq!(document["change"], id);
    assert_eq!(document["state"], "open");
    assert_eq!(document["proposal"], proposal);
    assert_eq!((&document["authored-at"], &document["base"]), (&json!(HEAD), &json!(HEAD)));
    assert_eq!(document["moved"], false);
    assert_eq!(document["already-applied"], json!([]));
    assert_eq!(
        document["changes"],
        json!([
            {"operation": "retire", "id": "REQ-001", "old": csv_export()},
            {"operation": "change", "id": "REQ-002", "old": json_export(), "new": counted_export(),
             "scenarios": {"added": ["SCN-002", "SCN-003"], "revised": [], "withdrawn": []}},
            {"operation": "change", "id": "CON-003", "old": response(RESPONSE),
             "new": response(COUNTED), "diff": format!("-{RESPONSE}+{COUNTED}")},
        ])
    );
    assert_eq!(document["affected"], json!(["REQ-002"]));
    assert_eq!(document["intervening"], json!([]));
    assert_eq!(document["numbered"], json!({}));
    assert_eq!(document["spec"], proposed["spec.json"], "REQ-003 stands untouched");
    assert_eq!(document["contracts"], proposed["contracts.json"]);
    assert_eq!(document["work-items"][1]["records"], json!(["REQ-002", "CON-003"]));

    assert!(
        text.starts_with(&format!(
            "---\nchange: {id}\nstate: open\nproposal: {proposal}\ntarget: {TARGET}\n\
             authored-at: {HEAD}\nbase: {HEAD}\n---\n\n\
             # Change {id}: Retire CSV and count exported orders\n\n\
             Retire CSV export. Show how many orders the JSON export returned, including zero.\n\n\
             Permissions stay as they are.\n\n\
             ## Work items\n\n\
             - `csv` Retire CSV export: REQ-001\n\
             - `count` Count exported orders: REQ-002, CON-003\n\n\
             # Changes\n\n\
             3 changes: retire REQ-001, change REQ-002, change CON-003\n\n"
        )),
        "{text}"
    );
    for shown in [
        "## Change REQ-002\n\nScenarios: add SCN-002, SCN-003\n\n**Before**",
        &format!(
            "## Change CON-003\n\nContent:\n\n```diff\n-{RESPONSE}+{COUNTED}```\n\n**Before**"
        ),
        "# Affected behaviours\n\nA contract edit reaches these requirements, edited or not. \
         Verify each against the proposed contracts.\n\n- REQ-002: orders.export-json\n\n# Specification",
        "ID: REQ-003",
    ] {
        assert!(text.contains(shown), "{shown}\n---\n{text}");
    }
    assert!(!text.contains("## The base moved") && !text.contains("## Additions to compare"));

    // scenarios keep their IDs: one moved and unchanged names nothing
    let scenarios = permission(REFUSED)["scenarios"].clone();
    let mut reworded = permission(REFUSED);
    let mut logged = scenarios[0].clone();
    logged["then"] = json!([LOGGED]);
    let audited = scenario(
        "SCN-004",
        "Audit a denied export",
        &["an operator does not have export permission"],
        "the operator requests an order export",
        "the denial is recorded",
    );
    reworded["scenarios"] = json!([scenarios[1], logged, audited]);
    let other =
        save_change(&provider.storage, &one_edit(HEAD, &permission(REFUSED), &reworded)).await;
    let before = provider.storage.snapshot().await;
    let (document, text) = reviewed(&provider, other).await;
    assert_eq!(
        document["changes"][0]["scenarios"],
        json!({"added": ["SCN-004"], "revised": ["SCN-001"], "withdrawn": ["SCN-003"]})
    );
    assert!(text.contains("Scenarios: add SCN-004; revise SCN-001; withdraw SCN-003\n"), "{text}");

    assert_eq!(provider.storage.snapshot().await, before, "the review writes nothing");
    assert!(provider.model.seen().is_empty(), "no model turn");
    read_only(&provider);
}

// A tariff change edits one row of one contract, and every requirement the
// contract applies to is listed for verification, though none is edited.
#[tokio::test]
async fn tariff_change() {
    let table = |charge: u32| {
        format!(
            "| Zone | Up to and including (kg) | Charge (minor units) | Currency |\n\
             | --- | --- | --- | --- |\n| A | 2 | {charge} | GBP |\n| B | 2 | 750 | GBP |\n"
        )
    };
    let tariff = |charge| {
        json!({"id": "CON-001", "name": "Delivery tariffs", "description": "Charge per parcel.",
            "requirements": ["REQ-001", "REQ-002", "REQ-003"], "content": table(charge)})
    };
    let behaviour = |id: &str, subject: &str| {
        requirement(
            id,
            subject,
            "A delivery is priced by the tariff.",
            &[scenario("SCN-001", "Price", &[], "a parcel is priced", "the tariff applies")],
        )
    };
    let requirements = [
        behaviour("REQ-001", "delivery.quote"),
        behaviour("REQ-002", "delivery.charge"),
        behaviour("REQ-003", "delivery.refund"),
        behaviour("REQ-004", "delivery.track"),
    ];
    let documents = |charge| {
        json!({
            "spec.json": {"requirements": requirements},
            "design.json": {"decisions": []},
            "contracts.json": {"contracts": [tariff(charge)]},
        })
    };
    let provider = history(&[(HEAD, &documents(500))]);
    let request = json!({
        "target": TARGET, "authored-at": HEAD, "title": "Raise zone A", "intent": "Zone A costs £5.25.",
        "notes": [],
        "base": {"requirements": [], "decisions": [], "contracts": [tariff(500)]},
        "proposed": {"requirements": [], "decisions": [], "contracts": [tariff(525)]},
        "work-items": [{"id": "reprice", "title": "Reprice zone A", "description": "Raise one rate.",
            "records": ["CON-001"], "depends-on": []}],
        "citations": [],
    });
    let id = save_change(&provider.storage, &request).await;

    let (document, text) = reviewed(&provider, id).await;

    let diff = "\u{20}| Zone | Up to and including (kg) | Charge (minor units) | Currency |\n\
                \u{20}| --- | --- | --- | --- |\n-| A | 2 | 500 | GBP |\n+| A | 2 | 525 | GBP |\n\
                \u{20}| B | 2 | 750 | GBP |\n";
    assert_eq!(
        document["changes"],
        json!([{"operation": "change", "id": "CON-001", "old": tariff(500), "new": tariff(525),
            "diff": diff}])
    );
    assert_eq!(document["affected"], json!(["REQ-001", "REQ-002", "REQ-003"]));
    assert_eq!(document["proposal"], proposal_of(HEAD, &documents(525)));
    assert_eq!(document["spec"]["requirements"], json!(requirements));
    assert!(text.contains(&format!("```diff\n{diff}```")), "{text}");
    for consumer in
        ["- REQ-001: delivery.quote", "- REQ-002: delivery.charge", "- REQ-003: delivery.refund"]
    {
        assert!(text.contains(consumer), "{consumer}: {text}");
    }
    assert!(!text.contains("- REQ-004"), "{text}");

    // a changed line ending, and a dropped final newline, each show
    let last = "| B | 2 | 750 | GBP |";
    let mut ending = tariff(500);
    ending["content"] = json!(table(500).replace(&format!("{last}\n"), &format!("{last}\r\n")));
    let mut unended = tariff(500);
    unended["content"] = json!(table(500).trim_end());
    for (content, shown) in [
        (ending, format!("-{last}\n+{last}\r\n")),
        (unended, format!("-{last}\n+{last}\n\\ No newline at end of file\n")),
    ] {
        let id = save_change(&provider.storage, &one_edit(HEAD, &tariff(500), &content)).await;
        let (document, text) = reviewed(&provider, id).await;
        let diff = document["changes"][0]["diff"].as_str().expect("a diff");
        assert!(diff.ends_with(&shown), "{diff:?}");
        assert!(text.contains(&format!("{shown}```")), "{text}");
    }
    read_only(&provider);
}

// The order export before and after a delivery that lands a daily export
// and logs denied exports: a target whose history holds both, the later
// current, and the delivered documents.
fn delivered_target() -> (Provider, Value) {
    let daily = requirement(
        "REQ-005",
        "orders.export-daily",
        "An operator receives a daily export of their orders.",
        &[scenario(
            "SCN-001",
            "Receive the daily export",
            &[],
            "a day ends",
            "the operator receives that day's orders",
        )],
    );
    let authored = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let delivered = orders(&[csv_export(), json_export(), permission(LOGGED), daily]);
    (history(&[(AUTHORED, &authored), (HEAD, &delivered)]), delivered)
}

// A delivery lands after change 142 was authored. The change reapplies
// whole under a new proposal ID, its additions listed beside the
// delivery's, and an edit the delivery made already changes nothing.
#[tokio::test]
async fn moved_change() {
    let unmoved = history(&[(HEAD, &orders(&[csv_export(), json_export(), permission(REFUSED)]))]);
    let (provider, delivered) = delivered_target();
    let first = save_change(&unmoved.storage, &scheduled(HEAD)).await;
    let id = save_change(&provider.storage, &scheduled(AUTHORED)).await;
    let landed = save_change(
        &provider.storage,
        &one_edit(AUTHORED, &permission(REFUSED), &permission(LOGGED)),
    )
    .await;

    // the same operations over the delivery, under a new proposal ID
    let (before, _) = reviewed(&unmoved, first).await;
    let (moved, text) = reviewed(&provider, id).await;
    let logical = |document: &Value| -> Vec<(Value, Value)> {
        let numbered = document["numbered"].as_object().expect("numbered");
        let placeholder = |id: &Value| {
            numbered
                .iter()
                .find(|(_, held)| *held == id)
                .map_or_else(|| id.clone(), |(name, _)| json!(name))
        };
        let changes = document["changes"].as_array().expect("changes");
        changes
            .iter()
            .map(|change| (change["operation"].clone(), placeholder(&change["id"])))
            .collect()
    };
    assert_eq!(logical(&moved), logical(&before));
    assert_ne!(moved["proposal"], before["proposal"]);
    assert_eq!(
        (&before["numbered"], &moved["numbered"]),
        (&json!({"REQ-NEW-1": "REQ-004"}), &json!({"REQ-NEW-1": "REQ-006"}))
    );
    assert_eq!((&moved["authored-at"], &moved["base"]), (&json!(AUTHORED), &json!(HEAD)));
    assert_eq!(moved["moved"], true);
    assert_eq!(moved["already-applied"], json!([]));
    assert_eq!(moved["intervening"], json!(["REQ-005"]));
    assert_eq!(moved["spec"]["requirements"][1], permission(LOGGED), "the delivery stands");
    for shown in [
        &format!(
            "## The base moved\n\nThe change was authored at `{AUTHORED}`, and what is current is \
             now `{HEAD}`. The proposal ID binds the new base, so review and approve it again.\n\n\
             Every operation the change makes still applies.\n"
        ),
        "## Additions to compare\n\n",
        "Added in Git:\n\n- REQ-005: orders.export-daily\n\n\
         Added by this change:\n\n- REQ-006 (REQ-NEW-1): orders.export-schedule\n",
        "author the change again over the current specification",
        "- `schedule` Schedule exports: REQ-006 (REQ-NEW-1)\n",
    ] {
        assert!(text.contains(shown), "{shown}\n---\n{text}");
    }

    // an edit the delivery made already
    let (landed, text) = reviewed(&provider, landed).await;
    assert_eq!(landed["changes"], json!([]));
    assert_eq!(landed["already-applied"], json!([{"operation": "change", "id": "REQ-003"}]));
    assert_eq!(landed["proposal"], proposal_of(HEAD, &delivered));
    assert!(
        text.contains(
            "These operations change nothing, since what is current holds them already: change REQ-003.\n"
        ),
        "{text}"
    );
    assert!(provider.model.seen().is_empty(), "no model turn");
}

// After the delivery, a competing edit to the permission, history the
// repository no longer holds, and a number the store lacks are each refused,
// with storage as it was.
#[tokio::test]
async fn stale_change() {
    let (provider, _) = delivered_target();
    let competing = save_change(
        &provider.storage,
        &one_edit(AUTHORED, &permission(REFUSED), &permission("the request is denied and audited")),
    )
    .await;
    let contract = save_change(
        &provider.storage,
        &one_edit(AUTHORED, &response("A JSON array of orders.\n"), &response(COUNTED)),
    )
    .await;
    let lost = save_change(&provider.storage, &scheduled(&"f".repeat(40))).await;

    for (change, exit, code, said) in [
        (competing, 1, "proposal-unresolved", "`REQ-003` at commit"),
        (contract, 1, "proposal-unresolved", "`spec/contracts.json` at the current commit"),
        (lost, 2, "revision-not-found", "does not descend from it"),
    ] {
        let change = change.to_string();
        let argv = ["emery", "show", "change", &change, "--config", PROJECT_CONFIG];
        let envelope = fail(&provider, &argv, exit, code).await;
        let message = envelope["message"].as_str().expect("a message");
        let hint = envelope["hint"].as_str().expect("a hint");
        assert!(
            message.starts_with(&format!("the change request for target `{TARGET}`")),
            "{message}"
        );
        assert!(message.contains(said) || hint.contains(said), "{envelope}");
        assert!(hint.contains("the change") && !hint.contains("emery specify"), "{hint}");
    }
    let envelope = fail(
        &provider,
        &["emery", "show", "change", "99", "--config", PROJECT_CONFIG],
        2,
        "not_found",
    )
    .await;
    assert_eq!(envelope["message"], "the `local` change store holds no change 99", "{envelope}");
    assert!(provider.model.seen().is_empty(), "no model turn");
    assert!(provider.source.calls().is_empty(), "no extraction");
}

// `[change] store` selects the store with no fallback, a change file naming
// no `[target]` reviews the project's, and a target the request does not
// change is refused.
#[tokio::test]
async fn change_config() {
    let current = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let provider = history(&[(HEAD, &current)]);
    let id = save_change(&provider.storage, &change_142(HEAD)).await.to_string();
    let target = "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n";
    provider.write_project("emery.toml", target);
    let elsewhere =
        provider.write_project("elsewhere.toml", format!("{target}[change]\nstore = \"github\"\n"));
    let inherited = provider.write_project("changes.toml", "[change]\nstore = \"local\"\n");
    let other = provider.write_project(
        "other.toml",
        "[target]\nname = \"other\"\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n",
    );

    let envelope = fail(
        &provider,
        &["emery", "show", "change", &id, "--config", &elsewhere],
        3,
        "server_error",
    )
    .await;
    assert_eq!(
        envelope["message"], "the `github` change store cannot be opened: it is unavailable",
        "{envelope}"
    );

    let argv = ["emery", "--format", "json", "show", "change", &id, "--config", &inherited];
    let document = &parsed(&cli_ok(&provider, &argv).await.stdout)["document"];
    assert_eq!((&document["target"], &document["base"]), (&json!(TARGET), &json!(HEAD)));

    let envelope =
        fail(&provider, &["emery", "show", "change", &id, "--config", &other], 1, "bad_request")
            .await;
    assert_eq!(
        envelope["message"], "the change request is for target `builder`, not `other`",
        "{envelope}"
    );
}
