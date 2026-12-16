//! Verifies current documents and staged proposals through `emery show` over scripted storage.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use emery_engine::STAGED_CONTAINER;
use emery_engine::vcs::REVISION;
use omnia_wasi_vcs::Error;
use serde_json::{Value, json};
use support::provider::Provider;
use support::store::{ready, seed, slot, stage};
use support::vcs::HEAD;
use support::{cli_ok, fail};

// The one-source reference `specify` names; the scripted loader lands any
// exact package reference.
const SOURCE: &str = "acme:source@1.0.0";
// The target every revision verb reads through, into the project checkout.
const PROJECT_CONFIG: &str = "tests/build/project.toml";
// A target naming no repository: absent, a new target, until the first seal.
const CREATED_CONFIG: &str = "tests/build/created.toml";
// Both configs name the target for its adapter's package.
const TARGET: &str = "builder";

const SPEC: &[u8] = include_bytes!("build/spec.json");
const DESIGN: &[u8] = include_bytes!("build/design.json");
const PLAN: &[u8] = include_bytes!("build/plan.json");
// The grammar 11 pair the order-export journey seeds its target with.
const PAIR_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const PAIR_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
// The pair the order-export change proposes.
const PROPOSED_SPEC: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");
const PROPOSED_DESIGN: &[u8] = include_bytes!("../design/order-export/proposed/design.json");

// The order-export change list as `show amendment` renders it.
const ORDER_CHANGES: &str = "# Changes

3 changes: retire REQ-001, change REQ-002, change ADR-001

## Retire REQ-001

### Requirement: orders.export-csv

ID: REQ-001
Route: GET /orders/export/csv

An authorized operator can download their visible orders as CSV.

#### Scenario 1

- **GIVEN** an operator has export permission
- **WHEN** the operator downloads the CSV export
- **THEN** they receive their visible orders as CSV

## Change REQ-002

**Before**

### Requirement: orders.export-json

ID: REQ-002
Route: GET /orders/export/json

An authorized operator can download their visible orders as JSON.

#### Scenario 1

- **GIVEN** an operator has export permission
- **WHEN** the operator downloads the JSON export
- **THEN** they receive their visible orders as JSON

**After**

### Requirement: orders.export-json

ID: REQ-002
Route: GET /orders/export/json

An authorized operator can download their visible orders as JSON and see how many were included.

#### Scenario 1

- **GIVEN** an operator has export permission
- **WHEN** the operator downloads the JSON export
- **THEN** they receive their visible orders as JSON

#### Scenario 2

- **GIVEN** an operator has export permission
- **GIVEN** two orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains those two orders and reports a count of 2

#### Scenario 3

- **GIVEN** an operator has export permission
- **GIVEN** no orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains no orders and reports a count of 0

## Change ADR-001

**Before**

### ADR-001: JSON order export response

Requirements: [REQ-002]

#### Context

Clients consume the orders included in a single export.

#### Decision

Return a JSON object with an orders array.

**After**

### ADR-001: JSON order export response

Requirements: [REQ-002]

#### Context

Clients consume the orders included in a single export.

#### Decision

Return a JSON object with an orders array and an integer orderCount alongside it. Set orderCount to the number of entries in that array.
";

// The order-export proposal's pair as `show amendment` renders it after its
// change list.
const PROPOSED_PAIR: &str = "# Specification

### Requirement: orders.export-json

ID: REQ-002
Route: GET /orders/export/json

An authorized operator can download their visible orders as JSON and see how many were included.

#### Scenario 1

- **GIVEN** an operator has export permission
- **WHEN** the operator downloads the JSON export
- **THEN** they receive their visible orders as JSON

#### Scenario 2

- **GIVEN** an operator has export permission
- **GIVEN** two orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains those two orders and reports a count of 2

#### Scenario 3

- **GIVEN** an operator has export permission
- **GIVEN** no orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains no orders and reports a count of 0

### Requirement: orders.export-permission

ID: REQ-003

Only an operator with export permission may download an order export.

#### Scenario 1

- **GIVEN** an operator does not have export permission
- **WHEN** the operator requests an order export
- **THEN** the request is denied without disclosing any orders

# Design

## ADR-001: JSON order export response

Requirements: [REQ-002]

### Context

Clients consume the orders included in a single export.

### Decision

Return a JSON object with an orders array and an integer orderCount alongside it. Set orderCount to the number of entries in that array.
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
        "spec.json": {"emery": 12, "requirements": [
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
        "design.json": {"emery": 12, "decisions": [
            {"id": "ADR-002", "title": "Interactive quotes", "context": "Checkout waits.",
             "decision": "Use HTTP.", "consequences": ["Slow calls delay checkout."]},
            {"id": "ADR-001", "title": "Currency", "context": "We settle in pounds.",
             "decision": "Store pence.", "consequences": []}
        ]},
        "contracts.json": {"emery": 12, "contracts": [
            {"id": "CON-002", "name": "Tariffs", "description": "Delivery rates.",
             "requirements": ["REQ-007", "REQ-006"], "content": "| Zone A | £5 |\n"},
            {"id": "CON-001", "name": "Currencies", "description": "Allowed currencies.",
             "requirements": [], "content": "- GBP\n"}
        ]}
    })
}

fn system_target(documents: &Value) -> Provider {
    let provider = Provider::idle();
    for (name, document) in documents.as_object().expect("documents") {
        provider.files.holds_bytes(
            REVISION,
            &format!("spec/{name}"),
            document.to_string().as_bytes(),
        );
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
        assert!(body.starts_with(&format!("---\nemery: 12\ncommit: {HEAD}\n---\n\n")), "{body}");
        for text in expected {
            assert!(body.contains(text), "{body}");
        }
    }
    assert_eq!(provider.storage.snapshot().await, before);

    let config = provider.write_project(
        "roadmap.toml",
        concat!(
            include_str!("build/project.toml"),
            "\n[roadmap]\nrepository = \"acme/shop\"\nproject = 1\n"
        ),
    );
    for argv in [
        &["emery", "specify", SOURCE, "--config", PROJECT_CONFIG][..],
        &["emery", "build", "--config", PROJECT_CONFIG],
        &["emery", "roadmap", "--config", &config],
    ] {
        let envelope = fail(&provider, argv, 1, "spec-unsupported").await;
        assert!(envelope["message"].as_str().unwrap().contains("grammar 12"), "{envelope}");
        assert!(envelope["hint"].as_str().unwrap().contains("emery show"), "{envelope}");
    }
    read_only(&provider);

    let empty = system_target(&json!({
        "spec.json": {"emery": 12, "requirements": []},
        "design.json": {"emery": 12, "decisions": []},
        "contracts.json": {"emery": 12, "contracts": []}
    }));
    let resp = cli_ok(&empty, &["emery", "show", "spec", "--config", PROJECT_CONFIG]).await;
    assert_eq!(
        resp.stdout,
        format!("---\nemery: 12\ncommit: {HEAD}\n---\n\n# Specification\n").as_bytes()
    );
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

#[tokio::test]
async fn system_documents_invalid() {
    let mut cases = vec![
        ("/spec.json/emery", json!(11), "spec-unsupported", "spec.json"),
        ("/contracts.json/emery", json!("12"), "spec-unsupported", "contracts.json"),
        ("/plan.json", json!({}), "spec-ambiguous", "plan.json"),
        ("/design.json/request", json!(1), "spec-malformed", "request"),
        ("/spec.json/requirements/0/trigger", json!({}), "spec-malformed", "trigger"),
        ("/design.json/decisions/0/requirements", json!([]), "spec-malformed", "requirements"),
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
        let provider = system_target(&documents);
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

// A grammar 11 pair at the commit a target resolves to is shown as it
// stands: `show spec` and `show design` render each document under front
// matter naming the grammar and the commit, the envelope carrying the typed
// document, while the plan, which a pair has none of, is refused.
#[tokio::test]
async fn pair_target() {
    let provider = holding(&[("spec.json", PAIR_SPEC), ("design.json", PAIR_DESIGN)]);

    let resp = cli_ok(&provider, &["emery", "show", "spec", "--config", PROJECT_CONFIG]).await;
    let shown = String::from_utf8_lossy(&resp.stdout);
    assert!(
        shown.starts_with(&format!("---\nemery: 11\ncommit: {HEAD}\n---\n\n# Specification\n")),
        "{shown}"
    );
    assert!(shown.contains("orders.export-csv"), "{shown}");
    let resp = cli_ok(
        &provider,
        &["emery", "--format", "json", "show", "design", "--config", PROJECT_CONFIG],
    )
    .await;
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    let document: Value = serde_json::from_slice(PAIR_DESIGN).expect("the design is JSON");
    assert_eq!(envelope["revision"], HEAD, "{envelope}");
    assert_eq!(envelope["document"], document, "{envelope}");
    assert!(
        envelope["body"].as_str().is_some_and(|body| body.contains("# Design\n")),
        "{envelope}"
    );

    assert!(provider.vcs.messages().is_empty(), "nothing is committed");
}

// What a target's `spec/` holds beside or in place of a valid pair is
// refused, by `show` and by `specify` before any source is extracted, under
// the code that names the recovery: one document alone is incomplete; a
// document that is not JSON, holds a field the grammar lacks, or breaks a
// record rule malformed; stamps that differ, or match as no number this
// reads, unsupported; and a grammar 10 file or a contracts document left
// beside the pair ambiguous. No hint says to regenerate or start over.
#[tokio::test]
#[expect(clippy::too_many_lines, reason = "one table row per pair refusal")]
async fn pair_refused() {
    type Holding = Vec<(&'static str, Vec<u8>)>;
    let malformed = br#"{"emery": 11, "requirements": [{"id": "REQ-001"}]}"#;
    let other = br#"{"emery": 12, "decisions": []}"#;
    let (spec, design) = (parsed(PROPOSED_SPEC), parsed(PROPOSED_DESIGN));
    let pair = |spec: &Value, design: &Value| {
        vec![
            ("spec.json", spec.to_string().into_bytes()),
            ("design.json", design.to_string().into_bytes()),
        ]
    };
    let spec_edit = |edit: fn(&mut Value)| {
        let mut edited = spec.clone();
        edit(&mut edited);
        pair(&edited, &design)
    };
    let design_edit = |edit: fn(&mut Value)| {
        let mut edited = design.clone();
        edit(&mut edited);
        pair(&spec, &edited)
    };
    let stamped = |stamp: Option<Value>| {
        let (mut spec, mut design) = (spec.clone(), design.clone());
        for document in [&mut spec, &mut design] {
            let fields = document.as_object_mut().expect("an object");
            match &stamp {
                Some(stamp) => fields.insert("emery".to_owned(), stamp.clone()),
                None => fields.remove("emery"),
            };
        }
        pair(&spec, &design)
    };
    let cases: Vec<(Holding, &str, &str)> = vec![
        (vec![("spec.json", PAIR_SPEC.to_vec())], "spec-incomplete", "`design.json` is missing"),
        (vec![("design.json", PAIR_DESIGN.to_vec())], "spec-incomplete", "`spec.json` is missing"),
        (
            vec![("spec.json", b"{".to_vec()), ("design.json", PAIR_DESIGN.to_vec())],
            "spec-malformed",
            "`spec.json` is not a grammar 11 document",
        ),
        (
            vec![("spec.json", malformed.to_vec()), ("design.json", PAIR_DESIGN.to_vec())],
            "spec-malformed",
            "`spec.json` is not a grammar 11 document",
        ),
        // grammar 10 names each scenario; grammar 11 does not
        (
            spec_edit(|spec| spec["requirements"][0]["scenarios"][0]["name"] = json!("downloads")),
            "spec-malformed",
            "unknown field `name`",
        ),
        // a trigger field the grammar lacks would be dropped on write
        (
            spec_edit(|spec| spec["requirements"][0]["trigger"]["http"]["query"] = json!("all")),
            "spec-malformed",
            "unknown field `query`",
        ),
        (
            spec_edit(|spec| spec["requirements"][0]["trigger"]["message"] = json!("x")),
            "spec-malformed",
            "`spec.json` is not a grammar 11 document",
        ),
        (
            spec_edit(|spec| {
                let first = spec["requirements"][0].clone();
                spec["requirements"].as_array_mut().expect("requirements").push(first);
            }),
            "spec-malformed",
            "`REQ-002` is stated more than once",
        ),
        (
            design_edit(|design| {
                let first = design["decisions"][0].clone();
                design["decisions"].as_array_mut().expect("decisions").push(first);
            }),
            "spec-malformed",
            "`ADR-001` is decided more than once",
        ),
        (
            spec_edit(|spec| spec["requirements"][1]["scenarios"] = json!([])),
            "spec-malformed",
            "`REQ-003` states no scenario",
        ),
        (
            spec_edit(|spec| spec["requirements"][0]["statement"] = json!("  ")),
            "spec-malformed",
            "`REQ-002` has an empty `statement`",
        ),
        (
            design_edit(|design| design["decisions"][0]["context"] = json!("")),
            "spec-malformed",
            "`ADR-001` has an empty `context`",
        ),
        (
            design_edit(|design| {
                design["decisions"][0]["requirements"] = json!(["REQ-001", "REQ-002"]);
            }),
            "spec-malformed",
            "`ADR-001` applies to `REQ-001`, which the specification does not state",
        ),
        (
            spec_edit(|spec| spec["requirements"][0]["trigger"]["http"]["method"] = json!("get")),
            "spec-malformed",
            "`REQ-002` has a trigger that `get /orders/export/json` reads as `GET \
             /orders/export/json`",
        ),
        (
            spec_edit(|spec| spec["requirements"][0]["trigger"]["http"]["method"] = json!("FETCH")),
            "spec-malformed",
            "`REQ-002` has a trigger that `FETCH /orders/export/json`",
        ),
        (
            spec_edit(|spec| spec["requirements"][0]["trigger"] = json!({"message": "two words"})),
            "spec-malformed",
            "`REQ-002` has a trigger that `two words`",
        ),
        (
            vec![("spec.json", PAIR_SPEC.to_vec()), ("design.json", other.to_vec())],
            "spec-unsupported",
            "12",
        ),
        (stamped(None), "spec-unsupported", "stamped emery grammar (none)"),
        (stamped(Some(json!("11"))), "spec-unsupported", "stamped emery grammar \"11\""),
        (
            vec![
                ("spec.json", PAIR_SPEC.to_vec()),
                ("design.json", PAIR_DESIGN.to_vec()),
                ("plan.json", PLAN.to_vec()),
            ],
            "spec-ambiguous",
            "holds `plan.json` beside the grammar 11 pair",
        ),
        (
            vec![
                ("spec.json", PAIR_SPEC.to_vec()),
                ("design.json", PAIR_DESIGN.to_vec()),
                ("contracts.json", br#"{"emery": 11, "contracts": []}"#.to_vec()),
            ],
            "spec-ambiguous",
            "holds `contracts.json` beside the grammar 11 pair",
        ),
    ];
    for (files, code, named) in cases {
        let files: Vec<(&str, &[u8])> =
            files.iter().map(|(name, body)| (*name, body.as_slice())).collect();
        let provider = holding(&files);
        for argv in [
            vec!["emery", "show", "spec", "--config", PROJECT_CONFIG],
            vec!["emery", "specify", SOURCE, "--config", PROJECT_CONFIG],
        ] {
            let envelope = fail(&provider, &argv, 1, code).await;
            let message = envelope["message"].as_str().expect("a message");
            assert!(message.starts_with(&format!("`spec/` at commit `{HEAD}`")), "{envelope}");
            assert!(message.contains(named), "{code}: {envelope}");
            let hint = envelope["hint"].as_str().expect("a hint");
            for never in ["--fresh", "regenerate", "delete"] {
                assert!(!hint.contains(never), "{code}: {envelope}");
            }
        }
        assert!(provider.source.calls().is_empty(), "{code}: no source is extracted");
    }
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
// over: CSV retired with its old route and scenario, JSON changed with its
// count scenarios, and ADR-001 revised, while the permission rule, which
// the change leaves alone, appears only in the complete proposed pair. The
// Markdown renders the same list the JSON carries.
#[tokio::test]
async fn amendment_changes() {
    let provider = holding(&[("spec.json", PAIR_SPEC), ("design.json", PAIR_DESIGN)]);
    let id = stage(&provider.storage, TARGET, HEAD, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

    let resp = cli_ok(
        &provider,
        &["emery", "--format", "json", "show", "amendment", "--config", PROJECT_CONFIG],
    )
    .await;

    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    let document = &envelope["document"];
    let (base_spec, base_design) = (parsed(PAIR_SPEC), parsed(PAIR_DESIGN));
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
        changes[0]["old"]["trigger"],
        json!({"http": {"method": "GET", "path": "/orders/export/csv"}})
    );
    assert_eq!(
        changes[0]["old"]["scenarios"][0]["then"],
        "they receive their visible orders as CSV"
    );
    let counts: Vec<&Value> = changes[1]["new"]["scenarios"]
        .as_array()
        .expect("scenarios")
        .iter()
        .map(|s| &s["then"])
        .collect();
    assert!(
        counts.contains(&&json!("it contains those two orders and reports a count of 2")),
        "{counts:?}"
    );
    assert!(
        counts.contains(&&json!("it contains no orders and reports a count of 0")),
        "{counts:?}"
    );
    assert_eq!(document["spec"], spec, "REQ-003 stands in the complete proposed pair");
    assert_eq!(document["design"], design);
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
        "---\nemery: 11\nproposal: {id}\ntarget: {TARGET}\nbase: {HEAD}\n---\n\n{ORDER_CHANGES}\n{PROPOSED_PAIR}"
    );
    assert_eq!(shown, expected);
    assert_eq!(envelope["body"], *shown, "the JSON body is the text output");
}

// Once the target repository no longer holds the commit a proposal was
// drafted over, the review is refused naming that commit, with no fallback
// to where the repository stands now.
#[tokio::test]
async fn amendment_base_unavailable() {
    let provider = holding(&[("spec.json", PAIR_SPEC), ("design.json", PAIR_DESIGN)]);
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

// A new target specified and not yet built shows the empty pair its first
// commit holds, read at that commit, whatever is staged over it.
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

// A target whose repository is gone holds no revision to show, and says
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

// A grammar 10 `spec/` whose specification a hand merge of two branches
// that each sealed one left conflicted reads as no revision, and is refused
// rather than served: `show` fails `spec-mismatch` naming the commit and
// what failed to read, hinted to restore the whole directory.
#[tokio::test]
async fn show_hand_merged() {
    let hand_merged = b"<<<<<<< a\n{\"emery\": 8}\n=======\n{\"emery\": 8}\n>>>>>>> b\n";
    let provider = Provider::idle();
    seed(&provider.files, hand_merged, DESIGN, PLAN);

    let envelope =
        fail(&provider, &["emery", "show", "spec", "--config", PROJECT_CONFIG], 1, "spec-mismatch")
            .await;

    let message = envelope["message"].as_str().expect("a message");
    assert!(
        message.starts_with(&format!("`spec/` at commit `{HEAD}` holds documents")),
        "{envelope}"
    );
    assert!(message.contains("edited or merged by hand"), "{envelope}");
    assert!(
        envelope["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("git restore --source=<good-commit>")),
        "{envelope}"
    );
}

// A hand merge that kept one side's `spec.json` beside the other side's
// `design.json` and `plan.json` leaves three documents that each read, yet
// read as no one revision's: the plan places a requirement the
// specification does not state and leaves one it states unplaced. It is
// refused the same way, the description naming the breaks, so the hint
// says to restore a known-good revision.
#[tokio::test]
async fn show_hand_mixed() {
    let mut plan: Value = serde_json::from_slice(PLAN).expect("the plan fixture");
    plan["parts"][1]["requirements"] = serde_json::json!(["REQ-003", "REQ-005"]);
    let provider = Provider::idle();
    seed(&provider.files, SPEC, DESIGN, plan.to_string().as_bytes());

    let envelope =
        fail(&provider, &["emery", "show", "spec", "--config", PROJECT_CONFIG], 1, "spec-mismatch")
            .await;

    let message = envelope["message"].as_str().expect("a message");
    assert_eq!(
        message,
        format!(
            "`spec/` at commit `{HEAD}` holds documents that read as no one revision's \
             (`REQ-005` is placed by `PART-002` and is no requirement of the specification; \
             `REQ-004` is placed by no part), so they were edited or merged by hand; a seal \
             writes them whole"
        ),
        "{envelope}"
    );
    assert!(
        envelope["hint"]
            .as_str()
            .is_some_and(|hint| hint.contains("git restore --source=<good-commit>")),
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
