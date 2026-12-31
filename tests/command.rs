//! Verifies CLI argument parsing, help output, and shell completions.

#![cfg(not(target_arch = "wasm32"))]

mod support;
#[path = "support/verbs.rs"]
mod verbs;

use std::collections::BTreeSet;

use omnia_sdk::bad_gateway;
use omnia_sdk::command::USAGE_EXIT;
use serde_json::{Value, json};
use support::files::REVISION;
use support::provider::{Provider, claim, cli, evidence};
use support::store::{EMPTY_CONTRACTS, last_change, request_between, save_change, saved_change};
use support::vcs::{HEAD, entry};
use support::{cli_ok, fail, refuse, written_after_read};

// The target naming the project checkout as the repository the revision lives in.
const PROJECT_CONFIG: &str = "tests/build/project.toml";
// A target naming no repository: absent, a new target, until the first change starts it.
const CREATED_CONFIG: &str = "tests/build/created.toml";
use verbs::verbs;

// A usage error exits `USAGE_EXIT`, so exit 2 always means a `NotFound` envelope.
#[tokio::test]
async fn route_budget() {
    let provider = Provider::idle();

    for removed in [
        &["emery", "init"][..],
        &["emery", "plan", "status"][..],
        &["emery", "plan", "author"][..],
        &["emery", "plan", "refine"][..],
        &["emery", "plan", "execute"][..],
        &["emery", "plan", "archive"][..],
        &["emery", "slice", "list"][..],
        &["emery", "slice", "validate"][..],
        &["emery", "source", "survey"][..],
        &["emery", "source", "extract"][..],
        &["emery", "source", "resolve"][..],
        &["emery", "target", "resolve"][..],
        &["emery", "system", "survey"][..],
        &["emery", "system", "plan"][..],
        &["emery", "system", "review"][..],
        &["emery", "system", "status"][..],
        &["emery", "adapter", "add"][..],
        &["emery", "adapter", "upgrade"][..],
        &["emery", "archive", "prune"][..],
        &["emery", "journal", "show"][..],
        &["emery", "debt"][..],
    ] {
        assert_eq!(cli(&provider, removed).await.exit, USAGE_EXIT, "{removed:?}");
    }

    let help = cli(&provider, &["emery", "--help"]).await;
    assert_eq!(help.exit, 0);
    let help = String::from_utf8_lossy(&help.stdout);
    assert_eq!(verbs(&help), ["build", "change", "completions", "help", "show"]);
    for gone in [
        "init", "plan", "slice", "system", "journal", "debt", "adapter", "apply", "amend",
        "specify",
    ] {
        assert!(
            !help.lines().any(|line| line.trim_start().starts_with(gone)),
            "help must not list `{gone}`: {help}"
        );
    }
}

// The CWD move is hermetic under nextest's process-per-test isolation.
#[tokio::test]
async fn no_sources() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    std::env::set_current_dir(dir.path()).expect("enter empty project");
    let provider = Provider::idle();

    let response = cli(&provider, &["emery", "change"]).await;
    assert_eq!(response.exit, 1);
    let stderr = String::from_utf8_lossy(&response.stderr);
    assert!(stderr.contains("no sources"), "{stderr}");

    let envelope = fail(&provider, &["emery", "change"], 1, "change-source-required").await;
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("`emery change`")),
        "{envelope}"
    );
}

// A bare `--config` names the project-relative `emery.toml` explicitly, so a
// missing file is a read error, never a discovery miss.
#[tokio::test]
async fn default_config() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    std::env::set_current_dir(dir.path()).expect("enter empty project");
    let provider = Provider::idle();

    let envelope = fail(&provider, &["emery", "change", "--config"], 3, "server_error").await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.contains("emery.toml")),
        "{envelope}"
    );
}

// A repeated key is refused whichever carrier repeats it.
#[tokio::test]
async fn duplicate() {
    let provider = Provider::idle();
    for argv in [
        &["emery", "change", "acme:docs@1.0.0", "acme:docs@1.0.0"][..],
        &["emery", "change", "acme:docs@1.0.0", "--description", "acme:docs@1.0.0=inline text"][..],
    ] {
        fail(&provider, argv, 1, "bad_request").await;
    }
}

#[tokio::test]
async fn bad_description() {
    let provider = Provider::idle();
    fail(&provider, &["emery", "change", "--description", "no-equals"], 1, "bad_request").await;
}

// Superseded spellings are gone from the grammar, not aliased: the
// amendment verbs and their flags, the slice build's `--budget` and
// `--jobs`, and the plan and schedule views among them; a `[target] budget`
// is no key of the file.
#[tokio::test]
async fn old_flags() {
    let provider = Provider::idle();
    for argv in [
        &["emery", "amend"][..],
        &["emery", "apply"][..],
        &["emery", "change", "--apply"][..],
        &["emery", "change", "--fresh"][..],
        &["emery", "show", "plan"][..],
        &["emery", "show", "schedule"][..],
        &["emery", "build", "--budget", "1"][..],
        &["emery", "build", "--jobs", "1"][..],
        &["emery", "change", "--sources", "emery.toml"][..],
        &["emery", "change", "--value", "intent=text"][..],
        &["emery", "build", "acme:builder@1.0.0", "--budget", "4"][..],
        &["emery", "build", "acme:builder@1.0.0", "-b", "4"][..],
        &["emery", "build", "acme:builder@1.0.0", "--jobs", "2"][..],
        &["emery", "build", "acme:builder@1.0.0", "-j", "2"][..],
        &["emery", "show", "schedule", "--config", PROJECT_CONFIG][..],
        &["emery", "show", "plan", "--config", PROJECT_CONFIG, "--budget", "4"][..],
    ] {
        assert_eq!(cli(&provider, argv).await.exit, USAGE_EXIT, "{argv:?}");
    }

    let config = provider.write_project(
        "tests/build/budgeted.toml",
        "[target]\nadapter = \"acme:builder@2.1.0\"\nbudget = 6\n",
    );
    let envelope = fail(
        &provider,
        &["emery", "build", "--change", "1", "--proposal", "p", "--config", &config],
        1,
        "bad_request",
    )
    .await;
    assert!(
        envelope["message"].as_str().is_some_and(|message| message.contains("budget")),
        "{envelope}"
    );
}

// The publisher is gone from the grammar, not aliased or kept as a mode, and
// a run that names it reaches no model, storage, or version control.
#[tokio::test]
async fn roadmap_removed() {
    let provider = Provider::idle();
    let before = provider.storage.snapshot().await;
    for argv in [
        &["emery", "roadmap"][..],
        &["emery", "roadmap", "--config", PROJECT_CONFIG][..],
        &["emery", "roadmap", "--feedback", "split the CSV work"][..],
        &["emery", "show", "change", "1", "--feedback", "split"][..],
    ] {
        let response = cli(&provider, argv).await;
        assert_eq!(response.exit, USAGE_EXIT, "{argv:?}");
        assert!(response.stdout.is_empty(), "{argv:?}");
        let stderr = String::from_utf8_lossy(&response.stderr);
        assert!(!stderr.trim_start().starts_with('{'), "no envelope: {stderr}");
    }
    assert_eq!(provider.storage.snapshot().await, before);
    assert!(provider.model.seen().is_empty(), "{:?}", provider.model.seen());
    assert!(provider.source.calls().is_empty(), "{:?}", provider.source.calls());
    assert!(provider.target.calls().is_empty(), "{:?}", provider.target.calls());
    assert!(provider.vcs.calls().is_empty(), "{:?}", provider.vcs.calls());

    let help = cli_ok(&provider, &["emery", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(!help.contains("roadmap") && !help.contains("--feedback"), "{help}");
    let completions = cli_ok(&provider, &["emery", "completions", "zsh"]).await;
    let completions = String::from_utf8_lossy(&completions.stdout);
    for gone in ["roadmap", "--feedback"] {
        assert!(!completions.contains(gone), "{gone}: {completions}");
    }
}

// The runtime reads the verbosity flags from argv before the guest runs, so the
// grammar declares them and the run is otherwise the bare run.
#[tokio::test]
async fn verbosity_flags() {
    let provider = Provider::idle();
    for argv in [
        &["emery", "-v", "show", "spec", "--config", PROJECT_CONFIG][..],
        &["emery", "-vv", "show", "spec", "--config", PROJECT_CONFIG][..],
        &["emery", "--verbose", "show", "spec", "--config", PROJECT_CONFIG][..],
        &["emery", "show", "spec", "--config", PROJECT_CONFIG, "-v"][..],
        &["emery", "-q", "show", "spec", "--config", PROJECT_CONFIG][..],
        &["emery", "-qq", "show", "spec", "--config", PROJECT_CONFIG][..],
        &["emery", "show", "spec", "--config", PROJECT_CONFIG, "--quiet"][..],
    ] {
        fail(&provider, argv, 1, "target-unmanaged").await;
    }

    assert_eq!(
        cli(&provider, &["emery", "-v", "-q", "show", "spec", "--config", PROJECT_CONFIG])
            .await
            .exit,
        USAGE_EXIT
    );

    let help = cli_ok(&provider, &["emery", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("-v, --verbose"), "{help}");
    assert!(help.contains("-q, --quiet"), "{help}");

    // the flattened flags bring none of their own docs into the about text
    let short = cli_ok(&provider, &["emery", "-h"]).await;
    let short = String::from_utf8_lossy(&short.stdout);
    assert_eq!(help.lines().next(), short.lines().next(), "{help}");
}

// A target holding no revision refuses every reader of the current
// revision typed, under the target naming the repository: a new one
// `spec-not-generated`, a checkout of code with no `spec/` `target-unmanaged`.
#[tokio::test]
async fn no_revision() {
    let provider = Provider::idle();

    let response = cli(&provider, &["emery", "show", "spec", "--config", CREATED_CONFIG]).await;
    assert_eq!(response.exit, 2);
    let stderr = String::from_utf8_lossy(&response.stderr);
    assert!(stderr.contains("spec-not-generated"), "{stderr}");
    fail(
        &provider,
        &["emery", "show", "design", "--config", CREATED_CONFIG],
        2,
        "spec-not-generated",
    )
    .await;
    let build = ["emery", "build", "acme:builder@1.0.0", "--change", "1", "--proposal", "p"];
    fail(&provider, &build, 2, "spec-not-generated").await;
    for artifact in ["spec", "design"] {
        fail(
            &provider,
            &["emery", "show", artifact, "--config", PROJECT_CONFIG],
            1,
            "target-unmanaged",
        )
        .await;
    }
}

// `--staged`, `show --repository`, `specify` and `show`'s `amendment` view
// are deleted from the grammar, not aliased; `show` takes the `--config` naming
// the target, and `build` takes the change and its approved proposal.
#[tokio::test]
async fn cutover_grammar() {
    let provider = Provider::idle();
    for argv in [
        &["emery", "show", "spec", "--staged"][..],
        &["emery", "build", "--staged"][..],
        &["emery", "show", "spec", "--repository", "."][..],
        &["emery", "show"][..],
        &["emery", "show", "change"][..],
        &["emery", "show", "change", "one"][..],
        &["emery", "show", "spec", "1"][..],
        &["emery", "show", "amendment"][..],
        &["emery", "show", "amendment", "--config", PROJECT_CONFIG][..],
        &["emery", "specify", "acme:docs@1.0.0"][..],
        &["emery", "build", "acme:builder@1.0.0"][..],
        &["emery", "build", "acme:builder@1.0.0", "--change", "1"][..],
        &["emery", "build", "acme:builder@1.0.0", "--proposal", "p"][..],
        &["emery", "build", "acme:builder@1.0.0", "--change", "one", "--proposal", "p"][..],
    ] {
        assert_eq!(cli(&provider, argv).await.exit, USAGE_EXIT, "{argv:?}");
    }

    let help = cli_ok(&provider, &["emery", "show", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("--config") && !help.contains("amendment"), "{help}");
    assert!(help.contains("change"), "{help}");
    let help = cli_ok(&provider, &["emery", "show", "change", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("<NUMBER>") && help.contains("--config"), "{help}");
    assert!(!help.contains("--staged"), "{help}");
    let help = cli_ok(&provider, &["emery", "change", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("proposal-unresolved") && !help.contains("--apply"), "{help}");
    for flag in [
        "--list",
        "--abandon",
        "--reconcile",
        "--example <FILE>",
        "--description",
        "--config",
        "[NUMBER|SOURCE]...",
    ] {
        assert!(help.contains(flag), "{flag}: {help}");
    }
    let help = cli_ok(&provider, &["emery", "build", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("--change <NUMBER>") && help.contains("--proposal <ID>"), "{help}");

    let completions = cli_ok(&provider, &["emery", "completions", "zsh"]).await;
    let completions = String::from_utf8_lossy(&completions.stdout);
    for gone in ["'apply:", "'amend:", "--staged", "--apply", "specify", "amendment"] {
        assert!(!completions.contains(gone), "{gone}: {completions}");
    }
    for kept in ["--list", "--abandon", "--change", "--proposal"] {
        assert!(completions.contains(kept), "{kept}: {completions}");
    }
    assert!(completions.contains("--repository"), "build keeps its own: {completions}");
    assert!(completions.contains("'change:"), "show reviews a change: {completions}");
}

// A run naming no target on the command line or in a file is refused typed.
// The CWD move is hermetic under nextest's process-per-test isolation.
#[tokio::test]
async fn no_target() {
    let dir = tempfile::TempDir::new().expect("tempdir");
    std::env::set_current_dir(dir.path()).expect("enter empty project");
    let provider = Provider::idle();

    let build = ["emery", "build", "--change", "1", "--proposal", "p"];
    let response = cli(&provider, &build).await;
    assert_eq!(response.exit, 1);
    let stderr = String::from_utf8_lossy(&response.stderr);
    assert!(stderr.contains("no target adapter"), "{stderr}");

    let envelope = fail(&provider, &build, 1, "build-target-required").await;
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("[target]")),
        "the hint names the way out: {envelope}"
    );
}

#[tokio::test]
async fn completions() {
    let provider = Provider::idle();

    let completions = cli_ok(&provider, &["emery", "completions", "zsh"]).await;
    assert_ne!(completions.stdout, [] as [u8; 0]);
    let help = cli_ok(&provider, &["emery", "completions", "--help"]).await;
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("Pipe into your shell's completion directory"));
    assert!(help.contains("emery completions zsh > ~/.zsh/_emery"));
}

// Adapters version independently, so the binary reports its own SemVer.
#[tokio::test]
async fn host_semver() {
    let provider = Provider::idle();
    let response = cli_ok(&provider, &["emery", "--version"]).await;
    let stdout = String::from_utf8_lossy(&response.stdout);
    let expected = format!("emery {}", env!("CARGO_PKG_VERSION"));
    assert!(stdout.trim_end().ends_with(&expected), "{stdout}");
}

// Omnia forwards raw argv; a routed-id argv[0] renders as `emery`.
#[tokio::test]
async fn routed_argv_zero() {
    let provider = Provider::idle();
    let expected = cli(&provider, &["emery", "change", "--no-such-flag"]).await;
    let forwarded = cli(&provider, &["emery:engine@0.1.0", "change", "--no-such-flag"]).await;

    assert_eq!(expected.exit, USAGE_EXIT);
    assert_eq!(forwarded.exit, expected.exit);
    assert_eq!(forwarded.stderr, expected.stderr);
    let stderr = String::from_utf8_lossy(&forwarded.stderr);
    assert!(stderr.contains("Usage: emery change"), "{stderr}");
    assert!(!stderr.contains("emery:engine@0.1.0"));
}

// The order-export specification, the change the journey's sources propose
// over it, and its scripted turns.
const CURRENT_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const CURRENT_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
const PROPOSED_SPEC: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");
const PROPOSED_DESIGN: &[u8] = include_bytes!("../design/order-export/proposed/design.json");
const ORDER_EVIDENCE: &str = include_str!("journey/changes/evidence.json");
const ORDER_GROUPING: &str = include_str!("journey/changes/grouping-turn.json");
const ORDER_SCENARIOS: &str = include_str!("journey/changes/spec-turn.json");
const ORDER_DECISION: &str = include_str!("journey/changes/design-turn.json");
const TARGET: &str = "builder";
const INTENT: &str = "Retire CSV export. Count the orders a JSON export returns.";
const NOTE: &str = "Return the count as an integer named orderCount alongside orders.";

// A leading argument of digits alone is a change's number, even where a
// configured source carries that name.
#[tokio::test]
async fn numeric_source_name() {
    let provider = Provider::idle();
    let extra = "\n[[source]]\nname = \"142\"\nadapter = \"acme:intent@1.0.0\"\n";
    provider.write_project("emery.toml", project_file(&source_digest(), extra));
    let envelope = fail(&provider, &["emery", "change", "142"], 2, "not_found").await;
    assert_eq!(envelope["message"], "the `local` change store holds no change 142");
}

// The project file naming the order-export target in the project checkout,
// its two sources, the intent pinned to the scripted source's digest, and
// any `extra` tables.
fn project_file(intent_digest: &str, extra: &str) -> String {
    format!(
        "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n\n\
         [[source]]\nname = \"intent\"\nadapter = \"acme:intent@1.0.0\"\n\
         digest = \"{intent_digest}\"\ndescription = \"{INTENT}\"\nrank = 1\n\n\
         [[source]]\nname = \"design-note\"\nadapter = \"acme:design-note@1.0.0\"\n\
         description = \"{NOTE}\"\n{extra}"
    )
}

fn source_digest() -> String {
    let bytes = std::fs::read(test_programs::ADAPTER_SCRIPT_SOURCE).expect("the scripted source");
    omnia::Digest::of(&bytes).to_string()
}

async fn json_ok(provider: &Provider, argv: &[&str]) -> Value {
    let mut json = vec!["emery", "--format", "json"];
    json.extend(argv.iter().skip(1).copied());
    serde_json::from_slice(&cli_ok(provider, &json).await.stdout).expect("one JSON document")
}

fn hinted(envelope: &Value, fragment: &str) {
    let hint = envelope["hint"].as_str().unwrap_or_default();
    assert!(hint.contains(fragment), "expected `{fragment}` in the hint: {envelope}");
    for stale in ["specify", "amendment", "roadmap", "--feedback"] {
        assert!(!hint.contains(stale), "`{stale}` in the hint: {envelope}");
    }
}

// The life of two changes to one target: each opened under its own number
// from configured sources, one failed run and one refinement leaving the
// other intact, the open ones listed across pages, one read and abandoned,
// and stale or closed writes refused, while `[roadmap]` selects nothing.
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one store's lifecycle, each step over the changes the last saved"
)]
async fn change_lifecycle() {
    let mut provider =
        Provider::answering([ORDER_GROUPING, ORDER_SCENARIOS, ORDER_DECISION, ORDER_DECISION]);
    for (name, body) in [
        ("spec.json", CURRENT_SPEC),
        ("design.json", CURRENT_DESIGN),
        ("contracts.json", EMPTY_CONTRACTS),
    ] {
        provider.files.holds_bytes(REVISION, &format!("spec/{name}"), body);
    }
    provider.vcs.commit_with_parents(".", &entry(HEAD, "the order export"), &[]);
    let script: Value = serde_json::from_str(ORDER_EVIDENCE).expect("the evidence fixture");
    for (name, body) in script["evidence"].as_object().expect("evidence by source") {
        let evidence = serde_json::from_value(body.clone()).expect("evidence");
        provider.source.evidence.insert(name.clone(), Ok(evidence));
    }
    provider.write_project("emery.toml", project_file(&source_digest(), ""));

    // the configured sources open change 1, under their adapters and pin
    let opened = cli_ok(&provider, &["emery", "change"]).await;
    assert_eq!(
        String::from_utf8_lossy(&opened.stdout),
        format!(
            "opened change 1 for target {TARGET}\n  authored at {}\n  3 changes: retire REQ-001, \
             change REQ-002, change ADR-001\n  review it with `emery show change 1`\n",
            &HEAD[..8]
        )
    );
    let mut sources: Vec<String> = provider
        .source
        .calls()
        .into_iter()
        .map(|(guest, input)| format!("{guest} {}", input.name))
        .collect();
    sources.sort();
    assert_eq!(sources, ["acme:design-note design-note", "acme:intent intent"]);
    let first = saved_change(&provider.storage, 1).await;
    assert_eq!(first["request"]["title"], INTENT);
    assert_eq!(first["request"]["authored-at"], HEAD);
    assert_eq!(first["state"], "Open", "{first}");

    // its review ends with the one build command for exactly that proposal
    let proposal = support::store::proposal(TARGET, HEAD, PROPOSED_SPEC, PROPOSED_DESIGN);
    let review = cli_ok(&provider, &["emery", "show", "change", "1"]).await;
    let review = String::from_utf8_lossy(&review.stdout);
    assert!(
        review.ends_with(&format!(
            "\nBuild exactly this proposal with `emery build --change 1 --proposal {proposal}`.\n"
        )),
        "{review}"
    );

    // a second change on the same target leaves the first as it stands
    let note = format!("design-note={NOTE}");
    let second = json_ok(&provider, &["emery", "change", "-d", &note]).await;
    assert_eq!(
        second,
        json!({"outcome": "opened", "change": 2, "version": second["version"], "target": TARGET,
            "authored-at": HEAD, "changes": [{"operation": "change", "id": "ADR-001"}],
            "uncovered": []})
    );
    provider.model.assert_exhausted();
    assert_eq!(saved_change(&provider.storage, 1).await, first);

    // a failed run saves nothing and leaves both standing
    provider
        .source
        .evidence
        .insert("design-note".to_owned(), Err(bad_gateway!("the adapter exploded")));
    fail(&provider, &["emery", "change", "-d", &note], 4, "bad_gateway").await;
    assert_eq!(last_change(&provider.storage).await, 2);

    // a refinement whose write lands after another run wrote change 1 is
    // refused, and the newer version stands
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![claim(
            emery_adapter::source::ClaimKind::Retire,
            "orders.export-permission",
            ("statement", "Retire the export permission check."),
        )])),
    );
    let refine = ["emery", "change", "1", "-d", "intent=Retire the export permission check."];
    let mut newer = first["request"].clone();
    newer["intent"] = json!("Edited elsewhere.");
    written_after_read(&provider, 1, &newer).await;
    let stale = refuse(&provider, &refine, 5, "change-moved").await;
    assert!(stale["message"].as_str().is_some_and(|m| m.contains("change 1")), "{stale}");
    hinted(&stale, "emery show change <number>");
    assert_eq!(
        saved_change(&provider.storage, 1).await["request"],
        newer,
        "the newer version stands"
    );

    // refining change 1 keeps its earlier edits beside the new one
    let refined = cli_ok(&provider, &refine).await;
    assert_eq!(
        String::from_utf8_lossy(&refined.stdout),
        format!(
            "refined change 1 for target {TARGET}\n  authored at {}\n  1 change: retire REQ-003\n  \
             review it with `emery show change 1`\n",
            &HEAD[..8]
        )
    );
    let refined = saved_change(&provider.storage, 1).await;
    let ids = |side: &str| -> Vec<String> {
        refined["request"][side]["requirements"]
            .as_array()
            .expect("requirements")
            .iter()
            .map(|r| r["id"].as_str().expect("an id").to_owned())
            .collect()
    };
    assert_eq!(ids("base"), ["REQ-001", "REQ-002", "REQ-003"]);
    assert_eq!(ids("proposed"), ["REQ-002"]);
    assert_eq!(refined["request"]["authored-at"], HEAD);
    assert_eq!(
        refined["request"]["intent"], newer["intent"],
        "the refinement read the newer version"
    );
    let decisions = &saved_change(&provider.storage, 2).await["request"]["proposed"]["decisions"];
    assert_eq!(decisions.as_array().map(Vec::len), Some(1), "change 2 is untouched");

    // the open changes are listed across store pages, for this target alone
    let (current, proposed) = (
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    );
    save_change(&provider.storage, &request_between("other", HEAD, current, proposed)).await;
    for _ in 0..99 {
        save_change(&provider.storage, &request_between(TARGET, HEAD, current, proposed)).await;
    }
    let listed = json_ok(&provider, &["emery", "change", "--list"]).await;
    assert_eq!(listed["outcome"], "listed");
    let numbers: Vec<u64> = listed["changes"]
        .as_array()
        .expect("changes")
        .iter()
        .map(|change| change["id"].as_u64().expect("a number"))
        .collect();
    assert_eq!(numbers, [1, 2].into_iter().chain(4..=102).collect::<Vec<_>>());
    let fields: BTreeSet<&str> =
        listed["changes"][0].as_object().expect("a summary").keys().map(String::as_str).collect();
    assert_eq!(fields, BTreeSet::from(["id", "title", "version"]));

    // a change reads whole without Git, and abandons without building or Git
    let read = json_ok(&provider, &["emery", "change", "2"]).await;
    assert_eq!((&read["outcome"], &read["state"]), (&json!("read"), &json!("open")));
    assert_eq!(read["request"]["proposed"]["decisions"][0]["id"], "ADR-001");
    let calls = provider.vcs.calls().len();
    let abandoned = cli_ok(&provider, &["emery", "change", "2", "--abandon"]).await;
    assert_eq!(
        String::from_utf8_lossy(&abandoned.stdout),
        format!("abandoned change 2 for target {TARGET}; Git is unchanged\n")
    );
    assert_eq!(provider.vcs.calls().len(), calls, "abandoning writes no Git");
    assert!(provider.target.calls().is_empty(), "abandoning builds nothing");
    let read = cli_ok(&provider, &["emery", "change", "2"]).await;
    let read = String::from_utf8_lossy(&read.stdout);
    assert!(read.starts_with(&format!("change 2 (abandoned) for target {TARGET}: ")), "{read}");
    let listed = json_ok(&provider, &["emery", "change", "--list"]).await;
    assert_eq!(listed["changes"].as_array().map(Vec::len), Some(100), "change 2 is closed");

    // a closed change cannot be refined or abandoned again
    for argv in
        [&["emery", "change", "2", "-d", &note][..], &["emery", "change", "2", "--abandon"][..]]
    {
        let closed = fail(&provider, argv, 1, "change-closed").await;
        hinted(&closed, "emery change");
    }
    // nor abandoned over a write it did not see
    let mut newer = saved_change(&provider.storage, 4).await["request"].clone();
    newer["title"] = json!("Retitled elsewhere");
    written_after_read(&provider, 4, &newer).await;
    refuse(&provider, &["emery", "change", "4", "--abandon"], 5, "change-moved").await;
    let fourth = saved_change(&provider.storage, 4).await;
    assert_eq!((&fourth["request"], &fourth["state"]), (&newer, &json!("Open")));
    let other = fail(&provider, &["emery", "change", "3"], 1, "bad_request").await;
    assert!(other["message"].as_str().is_some_and(|m| m.contains("`other`")), "{other}");

    // `[roadmap]` selects no store and reaches nothing
    let roadmap = provider.write_project(
        "roadmap.toml",
        project_file(&source_digest(), "\n[roadmap]\nrepository = \"augentic/orders\"\n"),
    );
    let calls = provider.vcs.calls().len();
    let refusal =
        fail(&provider, &["emery", "change", "--list", "--config", &roadmap], 1, "bad_request")
            .await;
    assert!(refusal["message"].as_str().is_some_and(|m| m.contains("roadmap")), "{refusal}");
    assert_eq!(provider.vcs.calls().len(), calls);

    // a pin the adapter does not resolve to is refused before anything is read
    let pinned = provider
        .write_project("pinned.toml", project_file(&format!("sha256:{}", "0".repeat(64)), ""));
    let intent = format!("intent={INTENT}");
    refuse(&provider, &["emery", "change", "-d", &intent, "--config", &pinned], 1, "refused").await;

    // the grammar refuses the rest
    for argv in [
        &["emery", "change", "--list", "1"][..],
        &["emery", "change", "1", "--abandon", "-d", "intent=x"][..],
        &["emery", "change", "--list", "--abandon"][..],
        &["emery", "change", "--list", "--reconcile"][..],
        &["emery", "change", "1", "--abandon", "--reconcile"][..],
    ] {
        assert_eq!(cli(&provider, argv).await.exit, USAGE_EXIT, "{argv:?}");
    }
    fail(&provider, &["emery", "change", "--abandon"], 1, "bad_request").await;
    fail(&provider, &["emery", "change", "--reconcile", "intent"], 1, "bad_request").await;
    fail(&provider, &["emery", "change", "1", "--reconcile"], 1, "bad_request").await;
    fail(&provider, &["emery", "change", "1", "intent", "--abandon"], 1, "bad_request").await;
}
