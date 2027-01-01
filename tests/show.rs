//! Verifies current documents and saved changes through `emery show` over scripted storage.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use omnia_wasi_vcs::{Entry, Error};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use support::files::REVISION;
use support::layout::laid_out;
use support::provider::Provider;
use support::store::{
    EMPTY_CONTRACTS, complete_change, proposal_contracts, request_between, save_change,
    save_milestone, saved_change,
};
use support::vcs::{HEAD, entry};
use support::{cli_ok, fail};

// The one-source reference `change` names; the scripted loader lands any
// exact package reference.
const SOURCE: &str = "acme:source@1.0.0";
// The target every verb reads through, into the project checkout.
const PROJECT_CONFIG: &str = "tests/build/project.toml";
// A target naming no repository: absent, a new target, until `change` starts it.
const CREATED_CONFIG: &str = "tests/build/created.toml";
// Both configs name the target for its adapter's package.
const TARGET: &str = "builder";

// The specification the order-export journey seeds its target with.
const CURRENT_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const CURRENT_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
// The specification the order-export change proposes.
const PROPOSED_SPEC: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");
const PROPOSED_DESIGN: &[u8] = include_bytes!("../design/order-export/proposed/design.json");

fn parsed(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("JSON")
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

// Saves the order-export change over `HEAD` for the target, whatever the
// target holds. Returns its number.
async fn saved_order_change(provider: &Provider) -> u64 {
    let request = request_between(
        TARGET,
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    );
    save_change(&provider.storage, &request).await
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
    saved_order_change(&provider).await;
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
// version this reads: `show`, `change` and `build` each refuse an
// otherwise valid specification whose `spec.json` carries an `emery` field,
// naming the document and the field, before any adapter loads.
#[tokio::test]
async fn stamped_document() {
    let mut documents = system();
    documents["spec.json"]["emery"] = json!(12);
    let provider = system_target(&documents);
    let id = saved_order_change(&provider).await.to_string();
    for argv in [
        &["emery", "show", "spec", "--config", PROJECT_CONFIG][..],
        &["emery", "show", "change", &id, "--config", PROJECT_CONFIG],
        &["emery", "change", SOURCE, "--config", PROJECT_CONFIG],
        &["emery", "change", &id, SOURCE, "--config", PROJECT_CONFIG],
        &["emery", "build", "--change", &id, "--proposal", "p", "--config", PROJECT_CONFIG],
    ] {
        let envelope = fail(&provider, argv, 1, "spec-malformed").await;
        let message = envelope["message"].as_str().expect("a message");
        assert!(message.starts_with(&format!("`spec/` at commit `{HEAD}`")), "{envelope}");
        assert!(message.contains("`spec.json`") && message.contains("`emery`"), "{envelope}");
    }
    read_only(&provider);
}

// A new target changed and not yet built shows the empty specification its
// first commit holds, read at that commit, whatever change is saved for it.
#[tokio::test]
async fn specified_not_built() {
    let provider = Provider::idle();
    provider.started(TARGET);
    saved_order_change(&provider).await;

    for (artifact, records) in [("spec", "requirements"), ("design", "decisions")] {
        let argv = ["emery", "--format", "json", "show", artifact, "--config", CREATED_CONFIG];
        let shown: Value =
            serde_json::from_slice(&cli_ok(&provider, &argv).await.stdout).expect("one envelope");
        assert_eq!(shown["revision"], HEAD, "{shown}");
        assert_eq!(shown["document"][records], json!([]), "{shown}");
    }
}

// A target whose repository is gone holds no specification to show, whatever
// change is saved for it, and the hint names the way to start one.
#[tokio::test]
async fn proposal_not_built() {
    let provider = Provider::idle();
    saved_order_change(&provider).await;

    let envelope = fail(
        &provider,
        &["emery", "show", "spec", "--config", CREATED_CONFIG],
        2,
        "spec-not-generated",
    )
    .await;

    assert_eq!(
        envelope["message"],
        "no specification is current for target `builder`: `./.emery/vcs/repos/builder` has no commit",
        "{envelope}"
    );
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("`emery change`")),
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
        "base": {"requirements": [csv_export(), json_export()], "decisions": [],
            "contracts": [response(RESPONSE)]},
        "proposed": {"requirements": [counted_export()], "decisions": [],
            "contracts": [response(COUNTED)]},
        "work-items": [
            {"id": "csv", "title": "Retire CSV export", "description": "Withdraw the CSV download.",
             "records": ["REQ-001"]},
            {"id": "count", "title": "Count exported orders", "description": "Report the count.",
             "records": ["REQ-002", "CON-003"]}],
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
         "records": ["REQ-NEW-1"]}));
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
        "intent": "Edit one record.",
        "base": side(from), "proposed": side(to),
        "work-items": [{"id": "edit", "title": "Edit it", "description": "One edit.",
            "records": [from["id"]]}],
        "citations": [],
    })
}

// A target whose history holds `commits` in order, each over the one before,
// each a commit and the documents it holds; the last is current.
fn history(commits: &[(&str, &Value)]) -> Provider {
    let provider = Provider::idle();
    let mut parent: Option<&str> = None;
    for (commit, documents) in commits {
        commit_to(&provider, commit, parent, "documents", documents);
        parent = Some(commit);
    }
    provider
}

// Adds `commit` to the target's history over `parent` under `message`,
// holding `documents`.
fn commit_to(
    provider: &Provider, commit: &str, parent: Option<&str>, message: &str, documents: &Value,
) {
    for (name, document) in documents.as_object().expect("documents") {
        provider.files.holds_bytes(REVISION, &format!("spec/{name}"), &laid_out(document));
    }
    provider.files.commit(REVISION, commit);
    provider.vcs.commit_with_parents(".", &entry(commit, message), parent.as_slice());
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
    reviewed_under(provider, id, PROJECT_CONFIG).await
}

// `reviewed`, with the target, store and plan `config` selects.
async fn reviewed_under(provider: &Provider, id: u64, config: &str) -> (Value, String) {
    let id = id.to_string();
    let argv = ["emery", "--format", "json", "show", "change", &id, "--config", config];
    let envelope = parsed(&cli_ok(provider, &argv).await.stdout);
    let text = cli_ok(provider, &["emery", "show", "change", &id, "--config", config]).await;
    let text = String::from_utf8(text.stdout).expect("UTF-8");
    let body = envelope["body"].as_str().expect("a body");
    let build = format!(
        "\nBuild exactly this proposal with `emery build --change {id} --proposal {} --config \
         {config}`.\n",
        envelope["revision"].as_str().expect("a proposal")
    );
    let next = format!(
        "\nOpen its next milestone as a change of its own with `emery change {id} --milestone \
         --config {config}`.\n"
    );
    if envelope["document"].get("milestones").is_some() {
        assert_eq!(text, format!("{body}{next}"), "a divided change's review ends with its next");
    } else if envelope["document"]["state"] == "open" {
        assert_eq!(text, format!("{body}{build}"), "an open change's review ends with its build");
    } else {
        assert_eq!(text, body, "the JSON body is the text output");
    }
    assert_eq!(envelope["revision"], envelope["document"]["proposal"]);
    (envelope["document"].clone(), text)
}

#[tokio::test]
async fn history_read_bounded() {
    let current = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let mut earlier = current.clone();
    earlier["contracts.json"]["contracts"][0]["id"] = json!("CON-009");
    let ancestors: Vec<_> = (1..200).map(|n| format!("{n:040x}")).collect();
    let mut commits: Vec<_> = ancestors
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), if i < 100 { &earlier } else { &current }))
        .collect();
    commits.push((HEAD, &current));
    let provider = history(&commits);
    let id = save_change(&provider.storage, &timed(HEAD)).await;
    let before = provider.storage.snapshot().await;

    let (document, _) = reviewed(&provider, id).await;

    assert_eq!(document["numbered"]["CON-NEW-1"], "CON-010");
    assert_eq!(provider.storage.snapshot().await, before);
    assert!(provider.files.writes().is_empty(), "no checkout writes remain");

    // current and authored revisions for each of JSON and text
    let calls = provider.vcs.calls();
    let copies: Vec<_> = calls
        .iter()
        .filter(|call| call.starts_with("add ") || call.starts_with("remove "))
        .collect();
    let add = format!("add . {REVISION} {HEAD}");
    let remove = format!("remove {REVISION}");
    assert_eq!(copies, [&add, &remove].repeat(4));

    // every historical path once per review
    let reads = calls.iter().filter(|call| call.starts_with("read "));
    let expected = ancestors.iter().rev().flat_map(|id| {
        ["spec", "design", "contracts"].map(|name| format!("read . {id} spec/{name}.json"))
    });
    assert!(reads.map(String::as_str).eq(expected.clone().chain(expected)));
}

#[tokio::test]
async fn history_read_failure() {
    let current = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let provider = history(&[(PRINTED, &current), (HEAD, &current)]);
    let id = save_change(&provider.storage, &timed(HEAD)).await;
    let before = provider.storage.snapshot().await;
    let path = format!("{PRINTED} spec/contracts.json");

    // a malformed document, a missing one and the bytes of a link itself
    provider.files.checkout_files(PRINTED, vec![("spec/spec.json".into(), b"{".to_vec())]);
    let target = r#"{"contracts":[{"id":"CON-009"}]}"#;
    provider.vcs.reads.script(&path, Ok(Some(Entry::Link(target.into()))));
    let review = ["emery", "--format", "json", "show", "change", "1", "--config", PROJECT_CONFIG];
    let document = parsed(&cli_ok(&provider, &review).await.stdout);
    assert_eq!(document["document"]["numbered"]["CON-NEW-1"], "CON-010");

    // the same path absent, then unreadable
    let (document, _) = reviewed(&provider, id).await;
    assert_eq!(document["numbered"]["CON-NEW-1"], "CON-004");
    provider.vcs.reads.script(&path, Err(Error::Other("blob unavailable".into())));
    let review = ["emery", "show", "change", "1", "--config", PROJECT_CONFIG];
    let error = fail(&provider, &review, 3, "server_error").await;
    for fragment in [PRINTED, "spec/contracts.json", "blob unavailable"] {
        assert!(error["message"].as_str().unwrap().contains(fragment), "{error}");
    }
    provider.vcs.assert_exhausted();
    assert_eq!(provider.storage.snapshot().await, before);
    assert!(provider.files.writes().is_empty(), "a failed read leaves no writes");
    for call in provider.vcs.calls() {
        assert!(!call.starts_with("label ") && !call.starts_with("commit "), "{call}");
        if call.starts_with("add ") {
            assert_eq!(call, format!("add . {REVISION} {HEAD}"));
        }
    }
}

// What `show spec` and `show change` print for change 142 over a history of
// two commits, with another run's copy standing at each name in `left`.
async fn shown_beside(left: &[&str]) -> (Vec<u8>, Value, Provider) {
    const ANCESTOR: &str = "c0ffee0000000000000000000000000000000000";
    let current = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let provider = history(&[(ANCESTOR, &current), (HEAD, &current)]);
    let id = save_change(&provider.storage, &change_142(HEAD)).await;
    for at in left {
        provider.write_project(&format!("{at}/notes.md"), "another run's copy\n");
    }
    let spec = cli_ok(&provider, &["emery", "show", "spec", "--config", PROJECT_CONFIG]).await;
    let (review, _) = reviewed(&provider, id).await;
    (spec.stdout, review, provider)
}

// Another run holds the first revision copy and a former history copy.
#[tokio::test]
async fn read_beside_left() {
    const LEFT: [&str; 2] = [REVISION, "./.emery/vcs/reads/history.1"];
    let (spec_alone, review_alone, _) = shown_beside(&[]).await;

    let (spec, review, provider) = shown_beside(&LEFT).await;

    assert_eq!((spec, review), (spec_alone, review_alone));
    let calls = provider.vcs.calls();
    let beside = "./.emery/vcs/reads/revision.2";
    assert!(calls.iter().any(|call| call.contains(&format!(" {beside} "))), "{calls:?}");
    assert!(calls.contains(&format!("remove {beside}")), "{calls:?}");
    for left in LEFT {
        assert!(!calls.iter().any(|call| call.contains(left)), "{left} untouched: {calls:?}");
        assert_eq!(provider.files.read_at(left, "notes.md"), b"another run's copy\n");
    }
}

// A copy that will not go after its read failed leaves the read's own
// failure; after a read that succeeded, the run fails naming the copy.
#[tokio::test]
async fn read_left_unremoved() {
    let locked = || Err(Error::Other("the copy is locked".to_owned()));
    let show = ["emery", "show", "spec", "--config", PROJECT_CONFIG];

    let provider = system_target(&system());
    provider.files.holds_bytes(REVISION, "spec/contracts.json", b"{");
    provider.vcs.removes.script(REVISION, locked());
    let envelope = fail(&provider, &show, 1, "spec-malformed").await;
    assert!(envelope["message"].as_str().unwrap().contains("contracts.json"), "{envelope}");

    let provider = system_target(&system());
    provider.vcs.removes.script(REVISION, locked());
    let envelope = fail(&provider, &show, 3, "server_error").await;
    let message = envelope["message"].as_str().expect("a message");
    assert!(message.contains(REVISION) && message.contains("the copy is locked"), "{envelope}");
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
    assert!(document.get("notes").is_none());
    assert!(document["work-items"][1].get("depends-on").is_none());

    assert!(
        text.starts_with(&format!(
            "---\nchange: {id}\nstate: open\nproposal: {proposal}\ntarget: {TARGET}\n\
             authored-at: {HEAD}\nbase: {HEAD}\n---\n\n\
             # Change {id}: Retire CSV and count exported orders\n\n\
             Retire CSV export. Show how many orders the JSON export returned, including zero.\n\n\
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
         Verify each against the proposed contracts.\n\n- REQ-002: orders.export-json\n\n\
         Unproven requirements, with no recorded example: REQ-002, REQ-003\n\n# Specification",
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

// A recorded example of `requirement` under `id`: a denied export.
fn example(id: &str, requirement: &str) -> Value {
    let body = json!({
        "when": {"request": {"method": "GET", "path": "/orders/export/json"}},
        "then": {"response": {"status": 403}},
    });
    json!({"id": id, "name": format!("Example of {requirement}"),
        "description": "As the service answered it.", "requirements": [requirement],
        "content": format!("```emery-example/1\n{body}\n```\n")})
}

// A request authored at `HEAD` that retires the requirements `retired` and
// adds the contracts `added`.
fn examples_added(retired: &[Value], added: &[Value]) -> Value {
    let ids: Vec<&Value> = retired.iter().chain(added).map(|record| &record["id"]).collect();
    json!({
        "target": TARGET, "authored-at": HEAD, "title": "Record examples",
        "intent": "Record what the service answered.",
        "base": {"requirements": retired, "decisions": [], "contracts": []},
        "proposed": {"requirements": [], "decisions": [], "contracts": added},
        "work-items": [{"id": "record", "title": "Record examples",
            "description": "Add the examples.", "records": ids}],
        "citations": [],
    })
}

// The review lists, in ID order, each requirement no recorded example names:
// the JSON export's definition contract is no example, and a retired
// requirement is not listed.
#[tokio::test]
async fn review_examples() {
    let current = orders(&[json_export(), permission(REFUSED), csv_export()]);
    let provider = history(&[(HEAD, &current)]);

    // the permission alone recorded
    let id =
        save_change(&provider.storage, &examples_added(&[], &[example("CON-NEW-1", "REQ-003")]))
            .await;
    let (document, text) = reviewed(&provider, id).await;
    assert_eq!(document["unproven"], json!(["REQ-001", "REQ-002"]), "{document}");
    assert!(
        text.contains(
            "\nUnproven requirements, with no recorded example: REQ-001, REQ-002\n\n# Specification"
        ),
        "{text}"
    );

    // CSV retired, and the permission alone recorded
    let added = [example("CON-NEW-1", "REQ-003")];
    let id = save_change(&provider.storage, &examples_added(&[csv_export()], &added)).await;
    let (document, text) = reviewed(&provider, id).await;
    assert_eq!(document["unproven"], json!(["REQ-002"]), "{document}");
    assert!(
        text.contains(
            "\nUnproven requirements, with no recorded example: REQ-002\n\n# Specification"
        ),
        "{text}"
    );

    // CSV retired, and both remaining requirements recorded
    let added = [example("CON-NEW-1", "REQ-003"), example("CON-NEW-2", "REQ-002")];
    let id = save_change(&provider.storage, &examples_added(&[csv_export()], &added)).await;
    let (document, text) = reviewed(&provider, id).await;
    assert_eq!(document["unproven"], json!([]), "{document}");
    assert!(!text.contains("Unproven"), "{text}");
    read_only(&provider);
}

// An example added from a file is reviewed as an added contract, numbered
// above the history's highest, and its requirement leaves the unproven list.
#[tokio::test]
async fn review_example_file() {
    let current = orders(&[json_export(), permission(REFUSED), csv_export()]);
    let provider = history(&[(HEAD, &current)]);
    let id = save_change(&provider.storage, &examples_added(&[csv_export()], &[])).await;
    let denied = r#"{"when": {"request": {"method": "GET", "path": "/orders/export/json"}},
        "then": {"response": {"status": 403}}}"#;
    let file = provider.write_project(
        "denied.json",
        format!(
            r#"[{{"requirement": "REQ-003", "name": "Export denied",
                "description": "An operator without permission is refused.", "example": {denied}}}]"#
        ),
    );
    let id = id.to_string();
    cli_ok(&provider, &["emery", "change", &id, "--example", &file, "--config", PROJECT_CONFIG])
        .await;

    let (document, text) = reviewed(&provider, id.parse().expect("a number")).await;

    assert_eq!(document["numbered"]["CON-NEW-1"], "CON-004", "{document}");
    let operations: Vec<(&Value, &Value)> = document["changes"]
        .as_array()
        .expect("changes")
        .iter()
        .map(|change| (&change["operation"], &change["id"]))
        .collect();
    assert_eq!(
        operations,
        [(&json!("retire"), &json!("REQ-001")), (&json!("add"), &json!("CON-004"))]
    );
    let content = format!("```emery-example/1\n{denied}\n```\n");
    assert_eq!(
        document["contracts"]["contracts"][1],
        json!({"id": "CON-004", "name": "Export denied",
            "description": "An operator without permission is refused.",
            "requirements": ["REQ-003"], "content": content}),
        "{document}"
    );
    assert_eq!(document["unproven"], json!(["REQ-002"]), "{document}");
    assert!(text.contains("CON-004") && text.contains("Export denied"), "{text}");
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
        "base": {"requirements": [], "decisions": [], "contracts": [tariff(500)]},
        "proposed": {"requirements": [], "decisions": [], "contracts": [tariff(525)]},
        "work-items": [{"id": "reprice", "title": "Reprice zone A", "description": "Raise one rate.",
            "records": ["CON-001"]}],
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

// The commit before `AUTHORED`, which held a print layout that `AUTHORED`
// retired, so its ID stands in history alone.
const PRINTED: &str = "5e6f708192a3b4c5d6e7f8091a2b3c4d1a2b3c4d";

// The order export before and after a delivery that lands a daily export
// and logs denied exports: a target whose history holds both, the later
// current, over an earlier commit that held a print layout, and the
// delivered documents.
fn delivered_target() -> (Provider, Value) {
    let layout = json!({"id": "CON-004", "name": "Print layout", "description": "The page layout.",
        "requirements": ["REQ-002"], "content": "A4, portrait.\n"});
    let mut printed = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    printed["contracts.json"]["contracts"].as_array_mut().expect("contracts").push(layout);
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
    (history(&[(PRINTED, &printed), (AUTHORED, &authored), (HEAD, &delivered)]), delivered)
}

// `scheduled` with its schedule's scenario numbered as a draft left it, and
// a contract added for the schedule under a placeholder, in a work item of
// its own.
fn timed(authored_at: &str) -> Value {
    let mut request = scheduled(authored_at);
    request["proposed"]["requirements"][1]["scenarios"][0]["id"] = json!("SCN-004");
    request["proposed"]["contracts"].as_array_mut().expect("contracts").push(json!(
        {"id": "CON-NEW-1", "name": "Export schedule", "description": "When exports run.",
         "requirements": ["REQ-NEW-1"], "content": "Daily at 02:00 UTC.\n"}));
    request["work-items"].as_array_mut().expect("work items").push(json!(
        {"id": "timing", "title": "Time exports", "description": "Fix when exports run.",
         "records": ["CON-NEW-1"]}));
    request
}

// A delivery lands after change 142 was authored. The change reapplies
// whole under a new proposal ID, its additions listed beside the
// delivery's and numbered above every ID history held, and an edit the
// delivery made already changes nothing. Regrouping the work keeps the
// proposal ID, and new contract content does not.
#[tokio::test]
async fn moved_change() {
    let unmoved = history(&[(HEAD, &orders(&[csv_export(), json_export(), permission(REFUSED)]))]);
    let (provider, delivered) = delivered_target();
    let first = save_change(&unmoved.storage, &timed(HEAD)).await;
    let id = save_change(&provider.storage, &timed(AUTHORED)).await;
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
        (
            &json!({"CON-NEW-1": "CON-004", "REQ-NEW-1": "REQ-004"}),
            &json!({"CON-NEW-1": "CON-005", "REQ-NEW-1": "REQ-006"})
        )
    );
    let schedule = &moved["spec"]["requirements"][3];
    assert_eq!(
        (&schedule["id"], &schedule["scenarios"][0]["id"]),
        (&json!("REQ-006"), &json!("SCN-001"))
    );
    let timing = &moved["contracts"]["contracts"][1];
    assert_eq!((&timing["id"], &timing["requirements"]), (&json!("CON-005"), &json!(["REQ-006"])));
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
         Added by this change:\n\n- CON-005 (CON-NEW-1): Export schedule\n\
         - REQ-006 (REQ-NEW-1): orders.export-schedule\n",
        "author the change again over the current specification",
        "- `schedule` Schedule exports: REQ-006 (REQ-NEW-1)\n",
    ] {
        assert!(text.contains(shown), "{shown}\n---\n{text}");
    }

    // regrouped, the proposal stands; with another response, it moves
    let mut regrouped = timed(AUTHORED);
    regrouped["work-items"].as_array_mut().expect("work items").swap(0, 1);
    let mut repriced = timed(AUTHORED);
    repriced["proposed"]["contracts"][0]["content"] = json!("A JSON object with a `count`.\n");
    let regrouped = save_change(&provider.storage, &regrouped).await;
    let repriced = save_change(&provider.storage, &repriced).await;
    assert_eq!(reviewed(&provider, regrouped).await.0["proposal"], moved["proposal"]);
    let (repriced, _) = reviewed(&provider, repriced).await;
    assert_eq!(logical(&repriced), logical(&moved));
    assert_ne!(repriced["proposal"], moved["proposal"]);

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

// After the delivery, a competing edit to the permission, a retirement of
// a requirement an untouched contract names, history the repository no
// longer holds, and a number the store lacks are each refused, with storage
// as it was. The competing edit touches another scenario than the delivery
// did, and still conflicts: an original is compared whole.
#[tokio::test]
async fn stale_change() {
    let (provider, _) = delivered_target();
    let mut audited = permission(REFUSED);
    audited["scenarios"][1]["then"] = json!(["the export proceeds and is audited"]);
    let competing =
        save_change(&provider.storage, &one_edit(AUTHORED, &permission(REFUSED), &audited)).await;
    let contract = save_change(
        &provider.storage,
        &one_edit(AUTHORED, &response("A JSON array of orders.\n"), &response(COUNTED)),
    )
    .await;
    let mut orphaning = one_edit(AUTHORED, &json_export(), &json_export());
    orphaning["proposed"]["requirements"] = json!([]);
    let orphaning = save_change(&provider.storage, &orphaning).await;
    let lost = save_change(&provider.storage, &scheduled(&"f".repeat(40))).await;

    for (change, exit, code, said) in [
        (competing, 1, "proposal-unresolved", "`REQ-003` at commit"),
        (contract, 1, "proposal-unresolved", "`spec/contracts.json` at the current commit"),
        (orphaning, 1, "proposal-unresolved", "`CON-003` names unknown requirement `REQ-002`"),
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
        assert!(hint.contains("the change") && !hint.contains("specify"), "{hint}");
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

// A change authored at a commit whose documents are compact JSON is refused
// while that commit is current, and resolves once a later commit lays them
// out as Emery writes them: only what is current is held to the layout.
#[tokio::test]
async fn compact_base() {
    let documents = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let compacted = |commit: &str| {
        let provider = compact_target(&documents);
        provider.files.commit(REVISION, commit);
        provider.vcs.commit_with_parents(".", &entry(commit, "compact"), &[]);
        provider
    };

    let current = compacted(HEAD);
    let id = save_change(&current.storage, &change_142(HEAD)).await.to_string();
    let argv = ["emery", "show", "change", &id, "--config", PROJECT_CONFIG];
    let envelope = fail(&current, &argv, 1, "spec-malformed").await;
    let message = envelope["message"].as_str().expect("a message");
    assert!(message.contains(&format!("`spec/` at commit `{HEAD}`")), "{message}");
    assert!(message.contains("not laid out as Emery writes it"), "{message}");

    let restored = compacted(AUTHORED);
    commit_to(&restored, HEAD, Some(AUTHORED), "restore the layout", &documents);
    let id = save_change(&restored.storage, &change_142(AUTHORED)).await;
    let (document, _) = reviewed(&restored, id).await;
    assert_eq!((&document["authored-at"], &document["base"]), (&json!(AUTHORED), &json!(HEAD)));
}

#[tokio::test]
async fn reconciled_review() {
    let (mut provider, mut documents) = delivered_target();
    let mut request = timed(AUTHORED);
    request["base"]["requirements"].as_array_mut().unwrap().push(permission(REFUSED));
    request["work-items"][0]["records"] = json!(["REQ-001", "REQ-003"]);
    let id = save_change(&provider.storage, &request).await;
    provider.source.evidence.insert("source".to_owned(), Ok(support::provider::evidence(vec![])));
    let argv = ["emery", "show", "change", &id.to_string(), "--config", PROJECT_CONFIG];
    let refusal = fail(&provider, &argv, 1, "proposal-unresolved").await;
    assert!(refusal["message"].as_str().unwrap().contains("REQ-003"), "{refusal}");
    let run = cli_ok(
        &provider,
        &["emery", "change", &id.to_string(), "--reconcile", SOURCE, "--config", PROJECT_CONFIG],
    )
    .await;
    let output = String::from_utf8_lossy(&run.stdout);
    assert!(output.contains("dropped conflicting edits: REQ-003"), "{output}");
    for addition in [
        "added in Git: REQ-005: orders.export-daily",
        "added by this change: REQ-NEW-1: orders.export-schedule",
        "added by this change: CON-NEW-1: Export schedule",
    ] {
        assert!(output.contains(addition), "{output}");
    }
    let (review, text) = reviewed(&provider, id).await;
    assert_eq!(review["authored-at"], HEAD);
    assert_eq!(review["moved"], false);
    assert_eq!(review["intervening"], json!([]));
    assert!(!text.contains("## The base moved"));
    assert_eq!(review["spec"]["requirements"][1], permission(LOGGED));
    let saved = saved_change(&provider.storage, id).await;
    assert_eq!(saved["request"]["proposed"], request["proposed"]);

    let mut later = documents["spec.json"]["requirements"][3].clone();
    later["id"] = json!("REQ-006");
    later["subject"] = json!("orders.export-monthly");
    documents["spec.json"]["requirements"].as_array_mut().unwrap().push(later);
    commit_to(&provider, LATER, Some(HEAD), "later addition", &documents);
    provider.vcs.labelleds.script(".", Ok(LATER.to_owned()));
    let (review, _) = reviewed(&provider, id).await;
    assert_eq!(review["authored-at"], HEAD);
    assert_eq!(review["moved"], true);
    assert_eq!(review["intervening"], json!(["REQ-006"]));
    assert!(provider.model.seen().is_empty(), "no model turn");
}

#[tokio::test]
async fn reconciled_applied() {
    let authored = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let mut delivered = orders(&[counted_export(), permission(LOGGED)]);
    delivered["design.json"]["decisions"].as_array_mut().unwrap().push(json!({
        "id": "ADR-002", "title": "Export clock", "context": "Operators use different time zones.",
        "decision": "Schedule exports in UTC.", "consequences": []
    }));
    let mut provider = history(&[(AUTHORED, &authored), (HEAD, &delivered)]);
    let mut request = timed(AUTHORED);
    request["base"]["requirements"].as_array_mut().unwrap().push(permission(REFUSED));
    request["work-items"][0]["records"] = json!(["REQ-001", "REQ-003"]);
    let id = save_change(&provider.storage, &request).await;
    provider.source.evidence.insert("source".to_owned(), Ok(support::provider::evidence(vec![])));
    let run = cli_ok(
        &provider,
        &[
            "emery",
            "--format",
            "json",
            "change",
            &id.to_string(),
            "--reconcile",
            SOURCE,
            "--config",
            PROJECT_CONFIG,
        ],
    )
    .await;
    let result = parsed(&run.stdout);
    assert_eq!(result["dropped"], json!(["REQ-003"]), "{result}");
    assert_eq!(result["added-in-git"], json!({"ADR-002": "Export clock"}));
    assert_eq!(
        result["added-by-change"],
        json!({
            "REQ-NEW-1": "orders.export-schedule", "CON-NEW-1": "Export schedule"
        })
    );
    assert!(provider.model.seen().is_empty(), "no judgment of applied edits");
}

// The commit a build delivered change 142 in, over `HEAD`, and one a later
// delivery made over it.
const DELIVERED: &str = "d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0";
const LATER: &str = "a9b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0";

// The message of the commit delivering change `id` as `proposal`, built
// from the version whose digest is `digest`: the delivery's receipt.
fn receipt(proposal: &str, id: u64, digest: &Value) -> String {
    let digest = digest.as_str().expect("a digest");
    format!(
        "Build proposal {proposal}\n\nEmery-Proposal: {proposal}\nEmery-Store: local\n\
         Emery-Change: {id}\nEmery-Request: {digest}"
    )
}

// The change adds a requirement, so a review resolved against what is
// current would number it again, and the later delivery edits a record the
// change delivered, so that review would conflict.
#[tokio::test]
async fn review_completed_change() {
    let provider = history(&[(HEAD, &orders(&[csv_export(), json_export(), permission(REFUSED)]))]);
    let id = save_change(&provider.storage, &scheduled(HEAD)).await;
    let (approved, _) = reviewed(&provider, id).await;
    let proposal = approved["proposal"].as_str().expect("a proposal").to_owned();
    assert_eq!(approved["numbered"], json!({"REQ-NEW-1": "REQ-004"}));

    // the build's delivery, and the change's completion
    let delivered = json!({"spec.json": approved["spec"], "design.json": approved["design"],
        "contracts.json": approved["contracts"]});
    let digest = saved_change(&provider.storage, id).await["digest"].clone();
    commit_to(&provider, DELIVERED, Some(HEAD), &receipt(&proposal, id, &digest), &delivered);
    provider.vcs.labelleds.script(".", Ok(DELIVERED.to_owned()));
    complete_change(&provider.storage, id, &proposal, DELIVERED).await;
    let before = provider.storage.snapshot().await;

    let (document, text) = reviewed(&provider, id).await;
    assert_eq!(provider.storage.snapshot().await, before, "the review writes nothing");
    let mut expected = approved.clone();
    expected["state"] = json!("completed");
    expected["commit"] = json!(DELIVERED);
    assert_eq!(document, expected, "the delivery is the review that approved it");
    assert!(
        text.starts_with(&format!(
            "---\nchange: {id}\nstate: completed\nproposal: {proposal}\ntarget: {TARGET}\n\
             authored-at: {HEAD}\nbase: {HEAD}\ncommit: {DELIVERED}\n---\n\n"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "\n## Delivered\n\nCommit `{DELIVERED}` delivered this proposal, built over \
             `{HEAD}`. The change is completed, so it is never built again.\n\n# Changes\n\n\
             4 changes: retire REQ-001, change REQ-002, add REQ-004, change CON-003\n"
        )),
        "{text}"
    );
    assert!(!text.contains("emery build"), "{text}");

    // a later delivery edits one of its records
    let mut later = delivered.clone();
    later["spec.json"]["requirements"][0]["statement"] =
        json!("An authorized operator can download their visible orders as JSON, counted.");
    commit_to(&provider, LATER, Some(DELIVERED), "a later delivery", &later);
    provider.vcs.labelleds.script(".", Ok(LATER.to_owned()));
    let (after, _) = reviewed(&provider, id).await;
    assert_eq!(after, expected, "the delivery stands as delivered");

    // a plan that would divide the change if it were open
    let config = planned(&provider, "budget = 1\n");
    let (after, _) = reviewed_under(&provider, id, &config).await;
    assert_eq!(after, expected, "a completed change lists no milestones");

    // a recorded commit the repository does not hold, one whose receipt names
    // another change, and the branch's root, which carries no receipt
    let lost = "e".repeat(40);
    for (commit, exit, code, said) in [
        (
            lost.as_str(),
            2,
            "revision-not-found",
            format!(
                "by commit `{lost}`, which result branch `emery/{TARGET}` of `.` no longer \
                 holds, so its delivery cannot be shown"
            ),
        ),
        (
            DELIVERED,
            1,
            "bad_request",
            format!(
                "is completed by commit `{DELIVERED}`, but its message carries no receipt of \
                 that delivery, so that delivery cannot be confirmed"
            ),
        ),
        (
            HEAD,
            1,
            "bad_request",
            format!(
                "is completed by commit `{HEAD}`, but it has no parent, so that delivery cannot \
                 be confirmed"
            ),
        ),
    ] {
        let other = save_change(
            &provider.storage,
            &one_edit(HEAD, &permission(REFUSED), &permission(LOGGED)),
        )
        .await;
        complete_change(&provider.storage, other, &proposal, commit).await;
        let number = other.to_string();
        let argv = ["emery", "show", "change", &number, "--config", PROJECT_CONFIG];
        let envelope = fail(&provider, &argv, exit, code).await;
        let message = envelope["message"].as_str().expect("a message");
        assert!(message.starts_with(&format!("change {other} ")), "{message}");
        assert!(message.contains(&said), "{message}");
        if code == "revision-not-found" {
            assert!(message.contains(&format!("as proposal `{proposal}`")), "{message}");
            let hint = envelope["hint"].as_str().expect("a hint");
            assert!(hint.contains("`emery change <number>`"), "{hint}");
        }
    }
    assert!(provider.model.seen().is_empty(), "no model turn");
    assert!(provider.source.calls().is_empty(), "no extraction");
}

// The receipt proves its own documents, which are not what the change
// resolves to over their parent.
#[tokio::test]
async fn review_forged_delivery() {
    let current = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let provider = history(&[(HEAD, &current)]);
    let id =
        save_change(&provider.storage, &one_edit(HEAD, &permission(REFUSED), &permission(LOGGED)))
            .await;
    let (forged, digest) = (proposal_of(HEAD, &current), saved_change(&provider.storage, id).await);
    commit_to(&provider, DELIVERED, Some(HEAD), &receipt(&forged, id, &digest["digest"]), &current);
    provider.vcs.labelleds.script(".", Ok(DELIVERED.to_owned()));
    complete_change(&provider.storage, id, &forged, DELIVERED).await;
    let number = id.to_string();
    let argv = ["emery", "show", "change", &number, "--config", PROJECT_CONFIG];
    let envelope = fail(&provider, &argv, 1, "bad_request").await;
    let message = envelope["message"].as_str().expect("a message");
    assert!(
        message.starts_with(&format!(
            "change {id} is completed by commit `{DELIVERED}`, but the change resolves over its \
             parent `{HEAD}` to proposal `"
        )) && message.ends_with(&format!("not `{forged}`, so that delivery cannot be confirmed")),
        "{message}"
    );
}

#[tokio::test]
async fn review_abandoned_change() {
    let provider = history(&[(HEAD, &orders(&[csv_export(), json_export(), permission(REFUSED)]))]);
    let id = save_change(&provider.storage, &change_142(HEAD)).await;
    let (open, _) = reviewed(&provider, id).await;
    let number = id.to_string();
    cli_ok(&provider, &["emery", "change", &number, "--abandon", "--config", PROJECT_CONFIG]).await;

    let (document, text) = reviewed(&provider, id).await;
    let mut expected = open.clone();
    expected["state"] = json!("abandoned");
    assert_eq!(document, expected);
    assert!(text.starts_with(&format!("---\nchange: {id}\nstate: abandoned\n")), "{text}");
    assert!(!text.contains("emery build") && !text.contains("## Delivered"), "{text}");
}

// `[change] store` selects the store with no fallback, a change file naming
// no `[change]` reviews from the project's store and one naming no
// `[target]` the project's target, and a target the request does not change
// is refused.
#[tokio::test]
async fn change_config() {
    let current = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    let provider = history(&[(HEAD, &current)]);
    let id = save_change(&provider.storage, &change_142(HEAD)).await.to_string();
    let target = "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n";
    provider.write_project(
        "emery.toml",
        format!("{target}[change]\nstore = \"github\"\nrepository = \"disposable/sandbox\"\n"),
    );
    let elsewhere =
        provider.write_project("elsewhere.toml", format!("{target}[change]\nstore = \"github\"\n"));
    let sources =
        provider.write_project("sources.toml", "[[source]]\nadapter = \"acme:intent@1.0.0\"\n");
    let inherited = provider.write_project("changes.toml", "[change]\nstore = \"local\"\n");
    let other = provider.write_project(
        "other.toml",
        "[target]\nname = \"other\"\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n\n\
         [change]\nstore = \"local\"\n",
    );

    // the project's store, which the suite's offline GitHub client denies,
    // never the local change of that number
    let envelope =
        fail(&provider, &["emery", "show", "change", &id, "--config", &sources], 3, "server_error")
            .await;
    assert_eq!(
        envelope["message"], "the `github` change store cannot be opened: access is denied",
        "{envelope}"
    );

    let envelope = fail(
        &provider,
        &["emery", "show", "change", &id, "--config", &elsewhere],
        1,
        "bad_request",
    )
    .await;
    assert_eq!(
        envelope["message"],
        "the `github` change store refused to open: the github store needs a repository, as \
         `[change] repository`",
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

// --- milestones ---

// A project file naming the suite's target and the `[plan]` table `plan`.
fn planned(provider: &Provider, plan: &str) -> String {
    let body =
        format!("[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n\n[plan]\n{plan}");
    provider.write_project("plan.toml", body)
}

// A requirement the change adds under `id`, with one scenario.
fn added(id: &str, subject: &str) -> Value {
    requirement(
        id,
        subject,
        &format!("A caller can use {subject}."),
        &[scenario("SCN-001", "Use it", &[], &format!("a caller uses {subject}"), "it answers")],
    )
}

// A request authored at `HEAD` from `base` to `proposed`, each a side of a
// change, with one work item naming every record.
fn divided(base: &Value, proposed: &Value) -> Value {
    let mut ids: Vec<Value> = Vec::new();
    for side in [base, proposed] {
        for kind in ["requirements", "decisions", "contracts"] {
            for record in side[kind].as_array().expect("records") {
                if !ids.contains(&record["id"]) {
                    ids.push(record["id"].clone());
                }
            }
        }
    }
    json!({
        "target": TARGET, "authored-at": HEAD, "title": "Grow the service",
        "intent": "Add what the service lacks.", "base": base, "proposed": proposed,
        "work-items": [{"id": "grow", "title": "Grow", "description": "All of it.",
            "records": ids}],
        "citations": [],
    })
}

// Five requirements under three stems, a decision, a definition naming
// requirements of two stems, a recorded example and a system-wide contract.
fn grown() -> Value {
    let tiers = json!({"id": "CON-NEW-1", "name": "Tiers", "description": "Customer tiers.",
        "requirements": ["REQ-NEW-1", "REQ-NEW-4"], "content": "| gold | 10% |\n"});
    let zones = json!({"id": "CON-NEW-3", "name": "Time zones", "description": "Stored times.",
        "requirements": [], "content": "- UTC\n"});
    let clock = json!({"id": "ADR-NEW-1", "title": "Clock", "context": "Times are compared.",
        "decision": "Store UTC.", "consequences": []});
    divided(
        &json!({"requirements": [], "decisions": [], "contracts": []}),
        &json!({
            "requirements": [
                added("REQ-NEW-1", "customers.create"),
                added("REQ-NEW-2", "customers.get"),
                added("REQ-NEW-3", "orders.create"),
                added("REQ-NEW-4", "orders.cancel"),
                added("REQ-NEW-5", "health.ready"),
            ],
            "decisions": [clock],
            "contracts": [tiers, example("CON-NEW-2", "REQ-NEW-3"), zones],
        }),
    )
}

// One milestone as the review's JSON holds it.
fn milestone(records: &[&str], requirements: u32, scenarios: u32, examples: u32) -> Value {
    json!({"records": records, "requirements": requirements, "scenarios": scenarios,
        "examples": examples})
}

// The review of a large change lists its milestones and still shows the
// whole change, whose proposal is the one an undivided review gives.
#[tokio::test]
async fn review_milestones() {
    let provider = history(&[(HEAD, &orders(&[json_export()]))]);
    let id = save_change(&provider.storage, &grown()).await;
    let config = planned(&provider, "budget = 2\n");
    let before = provider.storage.snapshot().await;

    let (document, text) = reviewed_under(&provider, id, &config).await;
    assert_eq!(
        document["milestones"],
        json!([
            milestone(&["REQ-NEW-1", "REQ-NEW-2", "ADR-NEW-1", "CON-NEW-1", "CON-NEW-3"], 2, 2, 0),
            milestone(&["REQ-NEW-3", "REQ-NEW-4", "CON-NEW-1", "CON-NEW-2"], 2, 2, 1),
            milestone(&["REQ-NEW-5"], 1, 1, 0),
        ])
    );
    let listed = "\n## Milestones\n\nThe `[plan]` table divides this change into 3 milestones, \
         delivered in order. The proposal below is still the whole change.\n\n\
         1. REQ-NEW-1, REQ-NEW-2, ADR-NEW-1, CON-NEW-1, CON-NEW-3: adds 2 requirements, 2 \
         scenarios and 0 recorded examples\n\
         2. REQ-NEW-3, REQ-NEW-4, CON-NEW-1, CON-NEW-2: adds 2 requirements, 2 scenarios and 1 \
         recorded example\n\
         3. REQ-NEW-5: adds 1 requirement, 1 scenario and 0 recorded examples\n\n# Changes\n\n";
    let at = text.find(listed).unwrap_or_else(|| panic!("{text}"));
    assert!(text[..at].contains("\n## Work items\n\n- `grow` Grow: "), "{text}");

    let (whole, _) = reviewed(&provider, id).await;
    assert_eq!(document["proposal"], whole["proposal"]);
    assert!(whole.get("milestones").is_none(), "{whole}");
    assert_eq!(provider.storage.snapshot().await, before, "the review writes nothing");
    assert!(provider.model.seen().is_empty(), "no model turn");
    read_only(&provider);
}

// A divided change's review ends with the command that opens its next
// milestone, carrying the run's `--config`, and no build command. A
// milestone's review names the change it was opened from and ends with its
// own build command, unless a smaller budget divides the milestone in turn.
#[tokio::test]
async fn review_milestone_command() {
    let provider = history(&[(HEAD, &orders(&[json_export()]))]);
    let id = save_change(&provider.storage, &grown()).await;
    let config = planned(&provider, "budget = 2\n");

    let (_, text) = reviewed_under(&provider, id, &config).await;
    assert!(
        text.ends_with(&format!(
            "\nOpen its next milestone as a change of its own with `emery change {id} \
             --milestone --config {config}`.\n"
        )),
        "{text}"
    );
    assert!(!text.contains("Build exactly this proposal"), "{text}");

    let mut first = grown();
    first["proposed"]["requirements"].as_array_mut().expect("requirements").truncate(2);
    first["proposed"]["contracts"] = json!([]);
    first["work-items"][0]["records"] = json!(["REQ-NEW-1", "REQ-NEW-2", "ADR-NEW-1"]);
    let milestone = save_milestone(&provider.storage, &first, id).await;
    let (document, text) = reviewed_under(&provider, milestone, &config).await;
    assert_eq!(document["milestone-of"], id, "{document}");
    assert!(text.contains(&format!("\nmilestone-of: {id}\n---\n")), "{text}");
    assert!(
        text.contains(&format!(
            "\n\nA milestone of change {id}, reviewed, approved and built on its own.\n\n"
        )),
        "{text}"
    );
    assert!(
        text.ends_with(&format!(
            "--proposal {} --config {config}`.\n",
            document["proposal"].as_str().expect("a proposal")
        )),
        "{text}"
    );

    // a smaller budget divides the milestone in turn
    let config = planned(&provider, "budget = 1\n");
    let (document, text) = reviewed_under(&provider, milestone, &config).await;
    assert_eq!(document["milestone-of"], id, "{document}");
    assert!(
        text.ends_with(&format!(
            "\nOpen its next milestone as a change of its own with `emery change {milestone} \
             --milestone --config {config}`.\n"
        )),
        "{text}"
    );
}

// The stems `order` names lead, a stem the change does not hold changes
// nothing, and the rest follow in the change's order.
#[tokio::test]
async fn review_milestones_ordered() {
    let provider = history(&[(HEAD, &orders(&[json_export()]))]);
    let id = save_change(&provider.storage, &grown()).await;
    let expected = json!([
        milestone(&["REQ-NEW-5", "ADR-NEW-1", "CON-NEW-3"], 1, 1, 0),
        milestone(&["REQ-NEW-1", "REQ-NEW-2", "CON-NEW-1"], 2, 2, 0),
        milestone(&["REQ-NEW-3", "REQ-NEW-4", "CON-NEW-1", "CON-NEW-2"], 2, 2, 1),
    ]);
    for order in ["[\"health\", \"billing\"]", "[\"health\"]"] {
        let config = planned(&provider, &format!("budget = 2\norder = {order}\n"));
        let (document, _) = reviewed_under(&provider, id, &config).await;
        assert_eq!(document["milestones"], expected, "{order}");
    }
}

// A stem larger than the budget fills milestones in the change's order, and
// the next stem joins what is left of the last.
#[tokio::test]
async fn review_milestones_oversized() {
    let provider = history(&[(HEAD, &orders(&[json_export()]))]);
    let subjects = ["list", "get", "create", "update", "delete"];
    let mut requirements: Vec<Value> = (1..)
        .zip(subjects)
        .map(|(n, verb)| added(&format!("REQ-NEW-{n}"), &format!("orders.{verb}")))
        .collect();
    requirements.push(added("REQ-NEW-6", "health.ready"));
    let empty = json!({"requirements": [], "decisions": [], "contracts": []});
    let proposed = json!({"requirements": requirements, "decisions": [], "contracts": []});
    let id = save_change(&provider.storage, &divided(&empty, &proposed)).await;
    let config = planned(&provider, "budget = 2\n");

    let (document, _) = reviewed_under(&provider, id, &config).await;
    assert_eq!(
        document["milestones"],
        json!([
            milestone(&["REQ-NEW-1", "REQ-NEW-2"], 2, 2, 0),
            milestone(&["REQ-NEW-3", "REQ-NEW-4"], 2, 2, 0),
            milestone(&["REQ-NEW-5", "REQ-NEW-6"], 2, 2, 0),
        ])
    );
}

// A changed and a retired requirement go by the stem of their subject and
// count against the budget. A contract goes by the requirements of the
// change it names, before or after: the response edited to cover health
// checks lands with the JSON export and widens with health, the columns
// retire with the CSV export, a new definition naming the JSON export
// widens when it changes, and an example of the untouched permission goes
// first. A contract edited away from a requirement the first milestone
// retires, onto one a later milestone adds, has no valid cut: narrowed to
// what is delivered it would name none.
#[tokio::test]
async fn review_milestones_edits() {
    let columns = json!({"id": "CON-004", "name": "Columns", "description": "Exported columns.",
        "requirements": ["REQ-001"], "content": "id, total\n"});
    let mut current = orders(&[csv_export(), json_export(), permission(REFUSED)]);
    current["contracts.json"]["contracts"].as_array_mut().expect("contracts").push(columns.clone());
    let provider = history(&[(HEAD, &current)]);
    let mut covered = response(COUNTED);
    covered["requirements"] = json!(["REQ-002", "REQ-NEW-3"]);
    let customers = json!({"id": "CON-NEW-1", "name": "Customer orders",
        "description": "Who may export.", "requirements": ["REQ-NEW-1", "REQ-002"],
        "content": "| gold | all |\n"});
    let request = divided(
        &json!({"requirements": [csv_export(), json_export()], "decisions": [],
            "contracts": [response(RESPONSE), columns.clone()]}),
        &json!({
            "requirements": [
                added("REQ-NEW-1", "customers.create"),
                counted_export(),
                added("REQ-NEW-2", "customers.get"),
                added("REQ-NEW-3", "health.ready"),
            ],
            "decisions": [],
            "contracts": [covered, customers, example("CON-NEW-2", "REQ-003")],
        }),
    );
    let id = save_change(&provider.storage, &request).await;
    let config = planned(&provider, "budget = 2\n");
    let (document, _) = reviewed_under(&provider, id, &config).await;
    assert_eq!(
        document["milestones"],
        json!([
            milestone(&["REQ-NEW-1", "REQ-NEW-2", "CON-NEW-1", "CON-NEW-2"], 2, 2, 1),
            milestone(&["REQ-002", "REQ-001", "CON-003", "CON-NEW-1", "CON-004"], 0, 2, 0),
            milestone(&["REQ-NEW-3", "CON-003"], 1, 1, 0),
        ])
    );

    // the columns, moved from the changed JSON export onto health checks,
    // which stand until health checks are delivered
    let mut held = columns.clone();
    held["requirements"] = json!(["REQ-002"]);
    let mut moved = columns.clone();
    moved["requirements"] = json!(["REQ-NEW-3"]);
    let mut current = orders(&[json_export()]);
    current["contracts.json"]["contracts"].as_array_mut().expect("contracts").push(held.clone());
    let provider = history(&[(HEAD, &current)]);
    let request = divided(
        &json!({"requirements": [json_export()], "decisions": [], "contracts": [held]}),
        &json!({
            "requirements": [
                added("REQ-NEW-1", "customers.create"),
                counted_export(),
                added("REQ-NEW-2", "customers.get"),
                added("REQ-NEW-3", "health.ready"),
            ],
            "decisions": [], "contracts": [moved.clone()],
        }),
    );
    let id = save_change(&provider.storage, &request).await;
    let config = planned(&provider, "budget = 2\norder = [\"orders\"]\n");
    let (document, _) = reviewed_under(&provider, id, &config).await;
    assert_eq!(
        document["milestones"],
        json!([
            milestone(&["REQ-002"], 0, 2, 0),
            milestone(&["REQ-NEW-1", "REQ-NEW-2"], 2, 2, 0),
            milestone(&["REQ-NEW-3", "CON-004"], 1, 1, 0),
        ])
    );

    // the columns of the retired CSV export, moved onto health checks
    moved["requirements"] = json!(["REQ-NEW-3"]);
    let mut current = orders(&[csv_export(), json_export()]);
    current["contracts.json"]["contracts"].as_array_mut().expect("contracts").push(columns.clone());
    let provider = history(&[(HEAD, &current)]);
    let request = divided(
        &json!({"requirements": [csv_export()], "decisions": [], "contracts": [columns]}),
        &json!({
            "requirements": [
                added("REQ-NEW-1", "customers.create"),
                added("REQ-NEW-2", "customers.get"),
                added("REQ-NEW-3", "health.ready"),
            ],
            "decisions": [], "contracts": [moved],
        }),
    );
    let id = save_change(&provider.storage, &request).await;
    reviewed(&provider, id).await;
    let config = planned(&provider, "budget = 2\norder = [\"orders\"]\n");
    let number = id.to_string();
    let argv = ["emery", "show", "change", &number, "--config", &config];
    let envelope = fail(&provider, &argv, 3, "server_error").await;
    assert_eq!(
        envelope["message"],
        format!(
            "the `[plan]` table cuts milestone 1 of the change for target `{TARGET}` into a \
             specification that breaks its rules: `CON-004` would name no requirement delivered \
             by then"
        ),
        "{envelope}"
    );
}

// A plan that does not divide the change leaves its review as it is, and an
// abandoned change lists no milestones.
#[tokio::test]
async fn review_undivided() {
    // the SHA-256 of the review's JSON and text output at `38be8100`, before
    // `[plan]` existed
    const BASE_JSON: &str = "8bef5e76c706ca21f9ed0126aba32a8c72f4ad20fa9c72722c9555b5dd4c2d54";
    const BASE_TEXT: &str = "57bcc6830e3b067e68c307c4724fc87c3430ec2e98b9110627601c04f11ae51b";
    let sha = |bytes: &[u8]| hex::encode(Sha256::digest(bytes));
    let provider = history(&[(HEAD, &orders(&[csv_export(), json_export(), permission(REFUSED)]))]);
    let id = save_change(&provider.storage, &change_142(HEAD)).await;
    let number = id.to_string();

    // no table, and one whose budget the change fits
    let config = planned(&provider, "budget = 3\n");
    for (config, shown) in [(PROJECT_CONFIG, PROJECT_CONFIG), (config.as_str(), "plan.toml")] {
        let argv = ["emery", "--format", "json", "show", "change", &number, "--config", config];
        assert_eq!(sha(&cli_ok(&provider, &argv).await.stdout), BASE_JSON, "{config}");
        let argv = ["emery", "show", "change", &number, "--config", config];
        let text = String::from_utf8(cli_ok(&provider, &argv).await.stdout).expect("UTF-8");
        let text =
            text.replace(&format!("--config {shown}`"), &format!("--config {PROJECT_CONFIG}`"));
        assert_eq!(sha(text.as_bytes()), BASE_TEXT, "{config}");
    }

    cli_ok(&provider, &["emery", "change", &number, "--abandon", "--config", PROJECT_CONFIG]).await;
    let config = planned(&provider, "budget = 1\n");
    let (document, text) = reviewed_under(&provider, id, &config).await;
    assert_eq!(document["state"], "abandoned");
    assert!(document.get("milestones").is_none() && !text.contains("## Milestones"), "{text}");
}

// An open change that still holds records a completed milestone delivered
// is refused, naming the milestone and the command that carries the change
// forward, with the run's `--config`. The refusal compares the two requests
// alone, before any Git proof.
#[tokio::test]
async fn review_milestone_pending() {
    let provider = history(&[(HEAD, &orders(&[json_export()]))]);
    let id = save_change(&provider.storage, &grown()).await;
    let config = planned(&provider, "budget = 2\n");
    let empty = json!({"requirements": [], "decisions": [], "contracts": []});
    let first = divided(
        &empty,
        &json!({"requirements": [added("REQ-NEW-1", "customers.create"),
            added("REQ-NEW-2", "customers.get")], "decisions": [], "contracts": []}),
    );
    let done = save_milestone(&provider.storage, &first, id).await;
    complete_change(&provider.storage, done, &"a".repeat(64), HEAD).await;

    let number = id.to_string();
    let argv = ["emery", "show", "change", &number, "--config", &config];
    let refusal = fail(&provider, &argv, 1, "proposal-unresolved").await;

    let message = refusal["message"].as_str().expect("a message");
    assert!(
        message.ends_with(&format!(
            "change {done}, a milestone of change {id}, delivered REQ-NEW-1, REQ-NEW-2; carry \
             change {id} forward with `emery change {id} --milestone --config {config}`"
        )),
        "{refusal}"
    );
    assert!(refusal["hint"].as_str().is_some_and(|hint| hint.contains("--milestone")), "{refusal}");
}
