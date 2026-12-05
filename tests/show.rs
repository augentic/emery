//! Verifies `emery show` over a target's proposal, schedules, a grammar 11 pair, and a hand-merged `spec/`, over scripted storage.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use emery_engine::STAGED_CONTAINER;
use emery_engine::vcs::REVISION;
use omnia_sdk::command::USAGE_EXIT;
use serde_json::{Value, json};
use support::provider::{Provider, cli};
use support::store::{seed, slot, stage};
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
// The grammar 11 pair the RFC 0001 journey seeds its target with.
const PAIR_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const PAIR_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
// The pair the order-export change proposes.
const PROPOSED_SPEC: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");
const PROPOSED_DESIGN: &[u8] = include_bytes!("../design/order-export/proposed/design.json");

// The files a target's `spec/` holds, by name.
type Files<'a> = &'a [(&'a str, &'a [u8])];

// A target whose head holds `files` under `spec/` and no result branch.
fn holding(files: Files) -> Provider {
    let provider = Provider::idle();
    for (name, body) in files {
        provider.files.holds_bytes(REVISION, &format!("spec/{name}"), body);
    }
    provider
}

// A grammar 11 pair at the commit a target resolves to is shown as it
// stands: `show spec` and `show design` render each document under front
// matter naming the grammar and the commit, the envelope carrying the typed
// document, while the plan and the schedule, which a pair has none of, are
// refused.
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

    for artifact in ["plan", "schedule"] {
        let envelope = fail(
            &provider,
            &["emery", "show", artifact, "--config", PROJECT_CONFIG],
            1,
            "bad_request",
        )
        .await;
        assert!(
            envelope["message"].as_str().is_some_and(|message| message.contains(&format!(
                "holds a grammar 11 specification pair, which has no {artifact}"
            ))),
            "{envelope}"
        );
    }
    assert!(provider.vcs.messages().is_empty(), "nothing is committed");
}

// What a target's `spec/` holds beside or in place of a valid pair is
// refused, by `show` and by `specify` before any source is extracted, under
// the code that names the recovery: one document alone is incomplete, a
// record breaking the pair's rules malformed, a document under another
// grammar unsupported, and a grammar 10 file left beside the pair
// ambiguous. No hint says to regenerate or start over.
#[tokio::test]
async fn pair_refused() {
    let malformed = br#"{"emery": 11, "requirements": [{"id": "REQ-001"}]}"#;
    let other = br#"{"emery": 12, "decisions": []}"#;
    let cases: [(Files, &str, &str); 4] = [
        (&[("spec.json", PAIR_SPEC)], "spec-incomplete", "`design.json`"),
        (
            &[("spec.json", malformed), ("design.json", PAIR_DESIGN)],
            "spec-malformed",
            "`spec.json`",
        ),
        (&[("spec.json", PAIR_SPEC), ("design.json", other)], "spec-unsupported", "12"),
        (
            &[("spec.json", PAIR_SPEC), ("design.json", PAIR_DESIGN), ("plan.json", PLAN)],
            "spec-ambiguous",
            "holds `plan.json` beside the grammar 11 pair",
        ),
    ];
    for (files, code, named) in cases {
        let provider = holding(files);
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

// The proposal staged for a target renders both documents whole under
// front matter naming it, the target, and the commit it was drafted over.
// The envelope carries the same, each document typed, and the read touches
// no repository.
#[tokio::test]
async fn show_amendment() {
    let provider = Provider::idle();
    let id =
        stage(&provider.storage, TARGET, Some(HEAD), None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

    let resp = cli_ok(&provider, &["emery", "show", "amendment", "--config", PROJECT_CONFIG]).await;
    let shown = String::from_utf8_lossy(&resp.stdout);
    assert!(
        shown.starts_with(&format!(
            "---\nemery: 11\nproposal: {id}\ntarget: {TARGET}\nbase: {HEAD}\n---\n\n# Specification\n"
        )),
        "{shown}"
    );
    assert!(shown.contains("orders.export-json") && shown.contains("# Design\n"), "{shown}");
    assert!(!shown.contains("orders.export-csv"), "the retired requirement is gone: {shown}");
    assert!(provider.vcs.calls().is_empty(), "a proposal is read from the slot alone");

    let resp = cli_ok(
        &provider,
        &["emery", "--format", "json", "show", "amendment", "--config", PROJECT_CONFIG],
    )
    .await;
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["revision"], id, "the envelope names the proposal");
    assert_eq!(
        envelope["document"],
        json!({
            "target": TARGET,
            "base": {"commit": HEAD, "result": null},
            "spec": serde_json::from_slice::<Value>(PROPOSED_SPEC).expect("JSON"),
            "design": serde_json::from_slice::<Value>(PROPOSED_DESIGN).expect("JSON"),
            "citations": {},
        }),
        "{envelope}"
    );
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

    stage(&provider.storage, "other", None, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    fail(&provider, &argv, 2, "nothing-staged").await;
    fail(&provider, &["emery", "show", "amendment"], 1, "build-target-required").await;
}

// A new target holds no revision to show, and says which proposal is staged
// for it, hinted to review it.
#[tokio::test]
async fn proposal_not_built() {
    let provider = Provider::idle();
    let id = stage(&provider.storage, TARGET, None, None, PROPOSED_SPEC, PROPOSED_DESIGN).await;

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
    let id =
        stage(&provider.storage, TARGET, Some(HEAD), None, PROPOSED_SPEC, PROPOSED_DESIGN).await;
    let tampered = String::from_utf8_lossy(PROPOSED_SPEC).replace("as JSON", "as XML");
    provider
        .storage
        .insert_object(STAGED_CONTAINER, &format!("{id}/spec.json"), tampered.as_bytes())
        .await;
    let envelope = fail(&provider, &argv, 3, "server_error").await;
    assert!(
        envelope["message"]
            .as_str()
            .is_some_and(|text| text.contains("does not hold the documents its id names")),
        "{envelope}"
    );

    let provider = Provider::idle();
    let record = json!({"id": "0123456789abcdef", "binding": {"target": TARGET}}).to_string();
    provider.storage.insert_state(&slot(TARGET), record.as_bytes()).await;
    fail(&provider, &argv, 3, "server_error").await;
}

// `show schedule` cuts the sealed plan under the target adapter's metadata
// budget when neither `--budget` nor `[target] budget` sets one, spending no
// model turn; `[target] budget` overrides the adapter's default without
// loading the adapter.
#[tokio::test]
async fn show_schedule() {
    let provider = Provider::idle();
    let id = seed(&provider.files, SPEC, DESIGN, PLAN);

    let resp = cli_ok(&provider, &["emery", "show", "schedule", "--config", PROJECT_CONFIG]).await;
    let expected = format!(
        "---\nemery: 10\nrevision: {id}\n---\n\n# Schedule\n\nBudget: 12 (adapter)\nWaves: \
         [SLICE-001], [SLICE-002]\n\n## Slice: authentication\n\nID: SLICE-001\nPart: PART-001 \
         (1/1)\nWave: 1\nRequirements: [REQ-001, REQ-002]\n\n## Slice: orders\n\nID: \
         SLICE-002\nPart: PART-002 (1/1)\nWave: 2\nRequirements: [REQ-003, REQ-004]\nTypes: \
         [orders.line, orders.order]\n"
    );
    assert_eq!(String::from_utf8_lossy(&resp.stdout), expected);
    provider.model.assert_exhausted();

    let resp = cli_ok(
        &provider,
        &["emery", "--format", "json", "show", "schedule", "--config", PROJECT_CONFIG],
    )
    .await;
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["revision"], id, "{envelope}");
    assert_eq!(envelope["body"], expected, "{envelope}");
    assert_eq!(
        envelope["document"],
        json!({
            "budget": 12,
            "source": "adapter",
            "slices": [
                {
                    "id": "SLICE-001",
                    "part": "PART-001",
                    "name": "authentication",
                    "index": 1,
                    "count": 1,
                    "requirements": ["REQ-001", "REQ-002"],
                    "over-budget": false,
                },
                {
                    "id": "SLICE-002",
                    "part": "PART-002",
                    "name": "orders",
                    "index": 1,
                    "count": 1,
                    "requirements": ["REQ-003", "REQ-004"],
                    "types": ["orders.line", "orders.order"],
                    "over-budget": false,
                },
            ],
            "waves": [["SLICE-001"], ["SLICE-002"]],
            "over-budget": [],
        }),
        "{envelope}"
    );

    // `[target] budget` overrides the adapter's metadata without loading the adapter
    let provider = Provider::idle();
    let config = provider.write_project(
        "tests/build/budget-six.toml",
        "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\nbudget = 6\n",
    );
    seed(&provider.files, SPEC, DESIGN, PLAN);

    let resp =
        cli_ok(&provider, &["emery", "--format", "json", "show", "schedule", "--config", &config])
            .await;
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["document"]["budget"], 6, "{envelope}");
    assert_eq!(envelope["document"]["source"], "config", "{envelope}");
}

// `--budget` cuts a multi-sub-stem part into serial slices, packs untriggered
// sub-stems before triggered ones, keeps a shared-trigger group whole as
// `over-budget`, and skips loading the target adapter.
#[tokio::test]
async fn schedule_budget_flag() {
    let mut spec: Value = serde_json::from_slice(SPEC).expect("spec fixture");
    spec["requirements"][1]["subject"] = json!("orders.validate.schema");
    spec["requirements"][2]["subject"] = json!("orders.create.route");
    spec["requirements"][3]["subject"] = json!("orders.create.persist");
    spec["requirements"][3]["trigger"] = json!({"http": {"method": "POST", "path": "/orders"}});

    let mut plan: Value = serde_json::from_slice(PLAN).expect("plan fixture");
    plan["parts"][0]["requirements"] = json!(["REQ-001"]);
    plan["parts"][1]["requirements"] = json!(["REQ-002", "REQ-003", "REQ-004"]);

    let provider = Provider::idle();
    let id =
        seed(&provider.files, spec.to_string().as_bytes(), DESIGN, plan.to_string().as_bytes());

    let resp = cli_ok(
        &provider,
        &[
            "emery",
            "--format",
            "json",
            "show",
            "schedule",
            "--config",
            PROJECT_CONFIG,
            "--budget",
            "1",
        ],
    )
    .await;
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["revision"], id, "{envelope}");
    assert_eq!(envelope["document"]["budget"], 1, "{envelope}");
    assert_eq!(envelope["document"]["source"], "flag", "{envelope}");
    assert_eq!(
        envelope["document"]["waves"],
        json!([["SLICE-001"], ["SLICE-002"], ["SLICE-003"]]),
        "{envelope}"
    );
    assert_eq!(envelope["document"]["over-budget"], json!(["SLICE-003"]), "{envelope}");
    assert_eq!(
        envelope["document"]["slices"],
        json!([
            {
                "id": "SLICE-001",
                "part": "PART-001",
                "name": "authentication",
                "index": 1,
                "count": 1,
                "requirements": ["REQ-001"],
                "over-budget": false,
            },
            {
                "id": "SLICE-002",
                "part": "PART-002",
                "name": "orders",
                "index": 1,
                "count": 2,
                "requirements": ["REQ-002"],
                "types": ["orders.line", "orders.order"],
                "over-budget": false,
            },
            {
                "id": "SLICE-003",
                "part": "PART-002",
                "name": "orders",
                "index": 2,
                "count": 2,
                "requirements": ["REQ-003", "REQ-004"],
                "over-budget": true,
            },
        ]),
        "{envelope}"
    );

    let text =
        cli_ok(&provider, &["emery", "show", "schedule", "--config", PROJECT_CONFIG, "-b", "1"])
            .await;
    let body = String::from_utf8_lossy(&text.stdout);
    assert_eq!(envelope["body"], body.as_ref());
    assert!(body.contains("Budget: 1 (flag)\nWaves: [SLICE-001], [SLICE-002], [SLICE-003]\nOver budget: [SLICE-003]\n"), "{body}");
    assert!(body.contains("## Slice: orders (1/2)\n\nID: SLICE-002\nPart: PART-002 (1/2)\nWave: 2\nRequirements: [REQ-002]\nTypes: [orders.line, orders.order]\n"), "{body}");
    assert!(body.contains("## Slice: orders (2/2)\n\nID: SLICE-003\nPart: PART-002 (2/2)\nWave: 3\nRequirements: [REQ-003, REQ-004]\nOver budget: true\n"), "{body}");

    let zero =
        cli(&provider, &["emery", "show", "schedule", "--config", PROJECT_CONFIG, "--budget", "0"])
            .await;
    assert_eq!(zero.exit, USAGE_EXIT);
}
