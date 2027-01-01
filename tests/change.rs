//! Verifies `emery change` over scripted capabilities: what it saves for a target, and what it refuses.

#![cfg(not(target_arch = "wasm32"))]

mod support;

#[path = "change/drafting.rs"]
mod drafting;
#[path = "change/examples.rs"]
mod examples;
#[path = "change/milestones.rs"]
mod milestones;
#[path = "change/reconciliation.rs"]
mod reconciliation;
#[path = "change/refinement.rs"]
mod refinement;
#[path = "change/scenarios.rs"]
mod scenarios;

use emery_adapter::Trigger;
use emery_adapter::source::{Claim, ClaimKind, Evidence, SourceContent};
use emery_adapter::spec::{Contract, Decision};
use emery_engine::vcs::SPECIFICATION;
use omnia_sdk::{bad_gateway, bad_request};
use omnia_test::host::Backends;
use omnia_wasi_vcs::Error;
use serde_json::{Value, json};
use support::files::REVISION;
use support::layout::laid_out;
use support::provider::{Provider, Rendezvous, claim, digest, evidence, requirement, retire};
use support::store::{
    self as staging, EMPTY_CONTRACTS, last_change, request_between, save_change, saved_change,
};
use support::vcs::{Beside, HEAD, committed_as, entry};
use support::{cli, cli_ok, fail, refuse};

const SOURCE: &str = "acme:source@1.0.0";
// A target no commit holds yet: the repository the engine creates for it.
const CREATED_CONFIG: &str = "tests/build/created.toml";
// That repository, and the first commit the scripted double answers for it.
const CREATED_REPO: &str = "./.emery/vcs/repos/builder";
fn first() -> String {
    committed_as("Start")
}
// A target whose repository is the project checkout, at `HEAD`.
const PROJECT_CONFIG: &str = "tests/build/project.toml";
// Both configs name the target for its adapter's package.
const TARGET: &str = "builder";
// The `[target]` table a project file names to bootstrap a new target.
const TARGET_TABLE: &str = "\n[target]\nadapter = \"acme:builder@2.1.0\"\n";
// The specification the order-export fixture starts from, and the one it
// proposes.
const CURRENT_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const CURRENT_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
const PROPOSED_SPEC: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");
const PROPOSED_DESIGN: &[u8] = include_bytes!("../design/order-export/proposed/design.json");
// The journey's scripted evidence and turns, which draft the proposed specification.
const ORDER_EVIDENCE: &str = include_str!("journey/changes/evidence.json");
const ORDER_DECISION: &str = include_str!("journey/changes/design-turn.json");
const ORDER_ANSWERS: [&str; 3] = [
    include_str!("journey/changes/grouping-turn.json"),
    include_str!("journey/changes/spec-turn.json"),
    ORDER_DECISION,
];

// The scenario draft of the scripted source's one default requirement.
const GREETING_DRAFT: &str = r#"{"requirements": [{"subject": "greeting.behaviour", "scenarios": [
    {"name": "Greet the caller", "given": ["the greeting surface is bound"],
     "when": "`/greeting` is requested", "then": ["the response is `hello`"]}]}]}"#;
// The specification that draft proposes for a new target, as resolved.
const GREETING_SPEC: &str = r#"{
  "requirements": [
    {
      "id": "REQ-001",
      "subject": "greeting.behaviour",
      "statement": "GET /greeting returns the static string 'hello'.",
      "scenarios": [
        {
          "id": "SCN-001",
          "name": "Greet the caller",
          "given": [
            "the greeting surface is bound"
          ],
          "when": "`/greeting` is requested",
          "then": [
            "the response is `hello`"
          ]
        }
      ]
    }
  ]
}
"#;
const EMPTY_DESIGN: &str = "{\n  \"decisions\": []\n}\n";
// A canonical contracts document whose one contract applies to the
// permission rule.
const PERMISSION_CONTRACT: &str = r#"{
  "contracts": [
    {
      "id": "CON-001",
      "name": "Export roles",
      "description": "The roles that hold export permission.",
      "requirements": [
        "REQ-003"
      ],
      "content": "| Role | Export |\n| --- | --- |\n| operator | yes |\n"
    }
  ]
}
"#;
// That contract's definition.
const ROLES_TABLE: &str = "| Role | Export |\n| --- | --- |\n| operator | yes |\n";
// A canonical contracts document holding a charge for each export format,
// applying to the CSV and JSON exports, and the export roles.
const EXPORT_CONTRACTS: &str = r#"{
  "contracts": [
    {
      "id": "CON-001",
      "name": "Export charges",
      "description": "The charge for each export format.",
      "requirements": [
        "REQ-001",
        "REQ-002"
      ],
      "content": "| Format | Charge (minor units) |\n| --- | --- |\n| CSV | 500 |\n| JSON | 700 |\n"
    },
    {
      "id": "CON-002",
      "name": "Export roles",
      "description": "The roles that hold export permission.",
      "requirements": [
        "REQ-003"
      ],
      "content": "| Role | Export |\n| --- | --- |\n| operator | yes |\n"
    }
  ]
}
"#;
const CHARGES: &str =
    "| Format | Charge (minor units) |\n| --- | --- |\n| CSV | 500 |\n| JSON | 700 |\n";
// The charges with the CSV row raised.
const RAISED_CHARGES: &str =
    "| Format | Charge (minor units) |\n| --- | --- |\n| CSV | 525 |\n| JSON | 700 |\n";
// The JSON export response a client prescribes.
const RESPONSE_SCHEMA: &str = "```json\n{\"type\":\"object\",\"required\":[\"orders\",\"orderCount\"],\
    \"properties\":{\"orders\":{\"type\":\"array\"},\"orderCount\":{\"type\":\"integer\"}}}\n```\n";

// The reference an adapter `name` is named by, and the source it binds.
fn reference(name: &str) -> String {
    format!("acme:{name}@1.0.0")
}

// The guest a reference loads and dispatches as, which the scripts key on.
fn guest(name: &str) -> String {
    format!("acme:{name}")
}

// A `--description` value binding `text` under the adapter `name`.
fn describing(name: &str, text: &str) -> String {
    format!("{}={text}", reference(name))
}

// The grouping a judged run over `count` claims of one id expects: one
// agreeing requirement.
fn baseline_grouping(count: usize) -> String {
    let indices = (0..count).collect::<Vec<_>>();
    json!({ "groups": [{"claims": &indices, "classes": [&indices]}] }).to_string()
}

// The grouping a run of one claim expects when the claim revises the
// order-export specification's standing requirement at `at`: the claim
// grouped with it in a class of its own, every other requirement alone.
fn revising(at: usize) -> String {
    let groups: Vec<Value> = (1..=3)
        .map(|record| {
            if record == at + 1 {
                json!({"claims": [0, record], "classes": [[0], [record]]})
            } else {
                json!({"claims": [record], "classes": [[record]]})
            }
        })
        .collect();
    json!({ "groups": groups }).to_string()
}

// A scenario draft of one scenario per subject.
fn scenarios(subjects: &[&str]) -> String {
    let requirements: Vec<Value> = subjects
        .iter()
        .map(|subject| {
            json!({"subject": subject, "scenarios": [{
                "name": format!("Exercise {subject}"),
                "when": format!("{subject} is exercised"),
                "then": [format!("{subject} is observed")],
            }]})
        })
        .collect();
    json!({ "requirements": requirements }).to_string()
}

fn decision(text: &str) -> Claim {
    let mut claim = Claim::new(ClaimKind::Decision).with_extra("decision", text);
    claim.path = Some("note.md#L1".to_owned());
    claim
}

// A `contract` claim requiring `content` for the requirement claims `covers`.
fn contract(id: &str, content: &str, covers: Value) -> Claim {
    Claim::new(ClaimKind::Contract)
        .with_id(id)
        .at("docs/export.md#L4-L6")
        .with_synopsis("The definition the client requires")
        .with_extra(Claim::CONTENT, content)
        .with_extra(Claim::REQUIREMENTS, covers)
}

fn criterion(id: &str, text: &str) -> Claim {
    claim(ClaimKind::Criterion, id, ("criterion", text))
}

// A provider over the project checkout, whose head holds `spec`, `design`,
// and no contract under `spec/`, and no result branch.
fn holding(answers: &[&str], spec: &[u8], design: &[u8]) -> Provider {
    holding_contracts(answers, [spec, design, EMPTY_CONTRACTS])
}

// A provider over the project checkout, whose head holds the three
// documents under `spec/`, laid out as Emery writes them, and no result
// branch.
fn holding_contracts(answers: &[&str], documents: [&[u8]; 3]) -> Provider {
    holding_bytes(
        answers,
        documents.map(|document| laid_out(&parsed(document))).each_ref().map(Vec::as_slice),
    )
}

// A provider whose head holds the three documents byte for byte, the head
// in the checkout's history so a change authored there resolves.
fn holding_bytes(answers: &[&str], [spec, design, contracts]: [&[u8]; 3]) -> Provider {
    let provider = Provider::answering(answers.iter().copied());
    provider.vcs.commit_with_parents(".", &entry(HEAD, "the target"), &[]);
    provider.files.holds_bytes(REVISION, &format!("{SPECIFICATION}/spec.json"), spec);
    provider.files.holds_bytes(REVISION, &format!("{SPECIFICATION}/design.json"), design);
    provider.files.holds_bytes(REVISION, &format!("{SPECIFICATION}/contracts.json"), contracts);
    provider
}

// Scripts the journey's two order-export sources.
fn order_sources(provider: &mut Provider) {
    let script: Value = serde_json::from_str(ORDER_EVIDENCE).expect("the evidence fixture");
    for (name, body) in script["evidence"].as_object().expect("evidence by source") {
        let evidence: Evidence = serde_json::from_value(body.clone()).expect("evidence");
        provider.source.evidence.insert(name.clone(), Ok(evidence));
    }
}

// The argv of a run over `sources` against the project checkout's specification.
fn over_current(sources: &[&str]) -> Vec<String> {
    let mut argv = vec!["emery".to_owned(), "change".to_owned()];
    argv.extend(sources.iter().map(|name| reference(name)));
    argv.extend(["--config".to_owned(), PROJECT_CONFIG.to_owned()]);
    argv
}

fn argv(owned: &[String]) -> Vec<&str> {
    owned.iter().map(String::as_str).collect()
}

fn parsed(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("JSON")
}

// The order-export change over `HEAD` for `target`.
fn order_request(target: &str) -> Value {
    request_between(
        target,
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
}

// The review of the latest change, resolved for the target `config` names.
async fn review_at(provider: &Provider, config: &str) -> Value {
    let change = last_change(&provider.storage).await.to_string();
    let argv = ["emery", "--format", "json", "show", "change", &change, "--config", config];
    let envelope: Value =
        serde_json::from_slice(&cli_ok(provider, &argv).await.stdout).expect("one JSON envelope");
    envelope["document"].clone()
}

// The review of the latest change through the config that selects its
// repository: a change authored at a new target's first commit is the
// managed repository's, any other the checkout's.
async fn review(provider: &Provider) -> Value {
    let change = saved_change(&provider.storage, last_change(&provider.storage).await).await;
    let config =
        if change["request"]["authored-at"] == first() { CREATED_CONFIG } else { PROJECT_CONFIG };
    review_at(provider, config).await
}

// The latest change's proposal: its review, then its requirements and
// decisions as resolved, laid out as Emery writes them.
async fn proposal(provider: &Provider) -> (Value, Vec<u8>, Vec<u8>) {
    let document = review(provider).await;
    let (spec, design) = (laid_out(&document["spec"]), laid_out(&document["design"]));
    (document, spec, design)
}

// The claims the latest change cites for `record`, as `source:claim`, an
// addition named by the ID resolution gave it.
async fn citations(provider: &Provider, record: &str) -> Vec<String> {
    let document = review(provider).await;
    let numbered = document["numbered"].as_object().cloned().unwrap_or_default();
    let named = numbered
        .iter()
        .find(|(_, permanent)| *permanent == record)
        .map_or(record, |(placeholder, _)| placeholder.as_str());
    let cited: Vec<String> = document["citations"]
        .as_array()
        .expect("citations")
        .iter()
        .filter(|cited| cited["record-id"] == named)
        .map(|cited| {
            format!(
                "{}:{}",
                cited["source"].as_str().unwrap_or(""),
                cited["claim"].as_str().unwrap_or("")
            )
        })
        .collect();
    assert!(!cited.is_empty(), "no citations for {record}: {document}");
    cited
}

// The summary line a `change` run's text output states its changes in.
fn assert_changes(stdout: &[u8], line: &str) {
    let stdout = String::from_utf8_lossy(stdout);
    assert!(stdout.contains(&format!("\n  {line}\n")), "expected `{line}` in:\n{stdout}");
}

// Sources that change nothing save nothing, and say so.
fn assert_unchanged(stdout: &[u8]) {
    let stdout = String::from_utf8_lossy(stdout);
    assert!(stdout.starts_with("nothing saved for target "), "{stdout}");
}

// The change list `show change` reviews for the latest change.
async fn reviewed(provider: &Provider) -> Value {
    review(provider).await["changes"].clone()
}

fn assert_message(envelope: &Value, fragment: &str) {
    let message = envelope["message"].as_str().unwrap_or("");
    assert!(message.contains(fragment), "expected `{fragment}` in: {envelope}");
}

// --- a new target ---

// A new target is bootstrapped with additions alone. Its repository is
// created with a first commit holding an empty specification, and the
// change is saved under its own number beside another target's, authored at
// that commit, and resolved for review with its addition numbered from the
// first. Nothing else is committed.
#[tokio::test]
async fn bootstrap() {
    let provider = Provider::answering([GREETING_DRAFT]);
    provider.write_project("emery.toml", "[target]\nadapter = \"acme:project@1.0.0\"\n");
    let other = request_between(
        "project",
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    );
    save_change(&provider.storage, &other).await;
    let config = provider.write_project("changes/team's proposal.toml", TARGET_TABLE);

    let resp = cli_ok(&provider, &["emery", "change", SOURCE, "--config", &config]).await;

    let summary = String::from_utf8_lossy(&resp.stdout);
    let quoted: Vec<_> = summary.split('`').skip(1).step_by(2).collect();
    let [review] = quoted[..] else { panic!("a review command: {summary}") };
    assert_eq!(
        shlex::split(review).expect("a shell command"),
        ["emery", "show", "change", "2", "--config", config.as_str()],
        "the review selects the same target"
    );
    assert_eq!(
        summary,
        format!(
            "opened change 2 for target {TARGET}\n  authored at {}\n  1 change: add REQ-NEW-1\n  \
             review it with `{review}`\n",
            &first()[..8]
        )
    );
    let saved = saved_change(&provider.storage, 2).await;
    assert_eq!(saved["request"]["authored-at"], first());
    assert_eq!(
        saved["request"]["base"],
        json!({"requirements": [], "decisions": [], "contracts": []}),
        "a new target's change holds additions alone"
    );
    assert_eq!(saved_change(&provider.storage, 1).await["request"], other, "the other stands");

    let document = review_at(&provider, &config).await;
    let (spec, design) = (laid_out(&document["spec"]), laid_out(&document["design"]));
    assert_eq!((&document["target"], &document["base"]), (&json!(TARGET), &json!(first())));
    assert_eq!(
        document["proposal"],
        staging::proposal(TARGET, &first(), &spec, &design),
        "the id names the documents"
    );
    assert_eq!(String::from_utf8_lossy(&spec), GREETING_SPEC, "spec.json is canonical");
    assert_eq!(String::from_utf8_lossy(&design), EMPTY_DESIGN, "no decision is stated");
    assert_eq!(laid_out(&document["contracts"]), EMPTY_CONTRACTS, "no contract is stated");
    assert_eq!(document["numbered"], json!({"REQ-NEW-1": "REQ-001"}));
    assert_eq!(document["citations"][0]["record-id"], "REQ-NEW-1");
    assert_eq!(document["citations"][0]["claim"], "greeting.behaviour");

    // the repository, started once with the empty specification
    provider.vcs.assert_subsequence(
        &[format!("init {CREATED_REPO}"), format!("commit {CREATED_REPO} Start target {TARGET}")],
        "the repository is created, then given its first commit",
    );
    assert_eq!(provider.vcs.messages(), [format!("Start target {TARGET}")], "one commit");
    assert_eq!(provider.files.read_at(CREATED_REPO, "spec/spec.json"), staging::EMPTY_SPEC);
    assert_eq!(provider.files.read_at(CREATED_REPO, "spec/design.json"), staging::EMPTY_DESIGN);
    assert_eq!(provider.files.read_at(CREATED_REPO, "spec/contracts.json"), EMPTY_CONTRACTS);
    provider.model.assert_exhausted();
}

// A first commit that holds nothing, as an ignore rule covering `spec/`
// leaves it, ends the run before any source is read: the repository is
// named, and nothing is saved.
#[tokio::test]
async fn first_commit_empty() {
    let provider = Provider::idle();
    provider.vcs.commits.script(CREATED_REPO, Ok(None));

    let envelope = fail(
        &provider,
        &["emery", "change", SOURCE, "--config", CREATED_CONFIG],
        3,
        "server_error",
    )
    .await;

    assert_message(&envelope, "`./.emery/vcs/repos/builder` holds nothing");
    assert!(provider.source.calls().is_empty(), "no source is dispatched");
}

// A first commit that would carry one document alone, as an ignore rule
// covering the others leaves it, is not made: the repository and each
// missing document are named, and no source is read.
#[tokio::test]
async fn first_commit_partial() {
    let provider = Provider::idle();
    let spec = omnia_wasi_vcs::Change {
        path: "spec/spec.json".to_owned(),
        kind: omnia_wasi_vcs::ChangeKind::Added,
    };
    provider.vcs.pending.script(CREATED_REPO, Ok(vec![spec]));

    let envelope = fail(
        &provider,
        &["emery", "change", SOURCE, "--config", CREATED_CONFIG],
        3,
        "server_error",
    )
    .await;

    assert_message(
        &envelope,
        "`./.emery/vcs/repos/builder` would not hold the empty specification alone",
    );
    assert_message(&envelope, "`spec/design.json` is left out");
    assert_message(&envelope, "`spec/contracts.json` is left out");
    assert!(provider.vcs.messages().is_empty(), "nothing is committed");
    assert!(provider.source.calls().is_empty(), "no source is dispatched");
}

// Git's refusal of a first commit another run's commit holds the index for.
fn index_locked() -> Error {
    Error::Other("unable to create '.git/index.lock': File exists".to_owned())
}

fn empty_checkout() -> Vec<(String, Vec<u8>)> {
    [
        ("spec/spec.json", staging::EMPTY_SPEC),
        ("spec/design.json", staging::EMPTY_DESIGN),
        ("spec/contracts.json", EMPTY_CONTRACTS),
        (".git", b"gitdir: ../worktrees/revision.1\n"),
    ]
    .into_iter()
    .map(|(path, bytes)| (path.to_owned(), bytes.to_vec()))
    .collect()
}

// Another run makes the first commit while this run starts the same new
// target, so this run's commit fails on Git's index lock. The first commit
// standing then has no parent and holds the empty specification alone: the
// run takes it as its own, with no second commit.
#[tokio::test]
async fn first_commit_raced() {
    let provider = Provider::answering([GREETING_DRAFT]);
    let theirs = committed_as("Theirs");
    provider.vcs.commits.script(CREATED_REPO, Err(index_locked()));
    provider.vcs.started_beside(
        CREATED_REPO,
        Beside {
            commit: theirs.clone(),
            checkout: empty_checkout(),
            ..Beside::default()
        },
    );

    cli_ok(&provider, &["emery", "change", SOURCE, "--config", CREATED_CONFIG]).await;

    assert_eq!(saved_change(&provider.storage, 1).await["request"]["authored-at"], theirs);
    assert_eq!(provider.vcs.messages(), [format!("Start target {TARGET}")], "one attempt");
    assert!(!provider.files.stands(REVISION), "the copy it read is removed");
    provider.model.assert_exhausted();
}

// A document another run is still writing stands half-written when this run
// starts the same new target. The run leaves it as it stands, then finds the
// other run's first commit holding the empty specification alone, and takes
// it with nothing written or committed.
#[tokio::test]
async fn first_commit_overlapped() {
    let provider = Provider::answering([GREETING_DRAFT]);
    let theirs = committed_as("Theirs");
    let half = &staging::EMPTY_SPEC[..8];
    provider.vcs.started_beside(
        CREATED_REPO,
        Beside {
            commit: theirs.clone(),
            writing: vec![("spec/spec.json".to_owned(), half.to_vec())],
            checkout: empty_checkout(),
            ..Beside::default()
        },
    );

    cli_ok(&provider, &["emery", "change", SOURCE, "--config", CREATED_CONFIG]).await;

    assert_eq!(saved_change(&provider.storage, 1).await["request"]["authored-at"], theirs);
    assert!(provider.vcs.messages().is_empty(), "nothing is committed");
    assert_eq!(provider.files.read_at(CREATED_REPO, "spec/spec.json"), half, "nothing truncated");
    provider.model.assert_exhausted();
}

// A first commit that fails is answered by its own error, with no second
// commit, unless the commit standing after it is a parentless one holding
// the empty specification alone.
#[tokio::test]
async fn first_commit_raced_otherwise() {
    let theirs = committed_as("Theirs");
    let other_bytes = {
        let mut documents = empty_checkout();
        documents[0].1 = b"{\"requirements\":[]}".to_vec();
        documents
    };
    let mut extra = empty_checkout();
    extra.push(("notes.md".to_owned(), b"ours\n".to_vec()));
    let mut misspelled = empty_checkout();
    misspelled[0].0 = "spec/Spec.json".to_owned();
    let mut missing_git = empty_checkout();
    missing_git.retain(|(path, _)| path != ".git");
    let cases = [
        None,
        Some(Beside {
            parents: vec![HEAD.to_owned()],
            checkout: empty_checkout(),
            ..Beside::default()
        }),
        Some(Beside {
            checkout: extra,
            ..Beside::default()
        }),
        Some(Beside {
            checkout: other_bytes,
            ..Beside::default()
        }),
        Some(Beside {
            checkout: misspelled,
            ..Beside::default()
        }),
        Some(Beside {
            checkout: missing_git,
            ..Beside::default()
        }),
    ];
    for beside in cases {
        let provider = Provider::idle();
        provider.vcs.commits.script(CREATED_REPO, Err(index_locked()));
        if let Some(beside) = beside {
            let beside = Beside {
                commit: theirs.clone(),
                ..beside
            };
            provider.vcs.started_beside(CREATED_REPO, beside);
        }

        let envelope = fail(
            &provider,
            &["emery", "change", SOURCE, "--config", CREATED_CONFIG],
            3,
            "server_error",
        )
        .await;

        assert_message(&envelope, ".git/index.lock");
        assert_eq!(provider.vcs.messages(), [format!("Start target {TARGET}")], "one attempt");
        assert!(!provider.files.stands(REVISION), "no read copy is left");
        assert!(provider.source.calls().is_empty(), "no source is dispatched");
    }
}

// A new target's sources must state a requirement; a decision alone is no
// specification to start from.
#[tokio::test]
async fn bootstrap_no_requirement() {
    let mut provider = Provider::idle();
    provider
        .source
        .evidence
        .insert("source".to_owned(), Ok(evidence(vec![decision("Serve JSON.")])));

    let envelope =
        fail(&provider, &["emery", "change", SOURCE, "--config", CREATED_CONFIG], 1, "bad_request")
            .await;
    assert_message(&envelope, "no source contributed a requirement claim");
}

// --- the target ---

// A run that resolves no target is refused before any source is extracted,
// whatever it names.
#[tokio::test]
async fn no_target() {
    let provider = Provider::idle();

    let envelope = fail(&provider, &["emery", "change", SOURCE], 1, "build-target-required").await;

    assert_message(&envelope, "the run needs a `[target]` table");
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("add a `[target]` table")),
        "{envelope}"
    );
    assert!(provider.source.calls().is_empty(), "no source is extracted");
}

// The target is the project's whatever names the sources: a run naming its
// sources on the command line, or a change file naming only sources, takes
// the project's `[target]` and none of the project's `[[source]]` tables.
#[tokio::test]
async fn target_inherited() {
    for change in [None, Some("[[source]]\nname = \"change\"\nadapter = \"acme:change@1.0.0\"\n")] {
        let provider = Provider::answering([GREETING_DRAFT]);
        provider.write_project(
            "emery.toml",
            format!(
                "[[source]]\nname = \"project\"\nadapter = \"acme:project@1.0.0\"\n{TARGET_TABLE}"
            ),
        );
        let args = change.map_or_else(
            || vec!["emery".to_owned(), "change".to_owned(), reference("argv")],
            |body| {
                let path = provider.write_project("changes/change.toml", body);
                vec!["emery".to_owned(), "change".to_owned(), "--config".to_owned(), path]
            },
        );

        cli_ok(&provider, &argv(&args)).await;

        let names: Vec<String> =
            provider.source.calls().into_iter().map(|(_, input)| input.name).collect();
        let expected = if change.is_some() { "change" } else { "argv" };
        assert_eq!(names, [expected], "only the run's own sources are read");
        assert_eq!(saved_change(&provider.storage, 1).await["request"]["target"], TARGET);
        let mut review = vec!["emery", "--format", "json", "show", "change", "1"];
        if change.is_some() {
            review.extend(["--config", "changes/change.toml"]);
        }
        let shown = parsed(&cli_ok(&provider, &review).await.stdout);
        assert!(shown.to_string().contains("greeting.behaviour"), "{shown}");
        provider.model.assert_exhausted();
    }
}

// The change store is the project's unless the change file names its own
// `[change]` table: a file naming only sources, or its own target, opens the
// project's `github` store, which the suite's offline client denies, and
// never saves to the local store; a file naming `local` saves there. The
// draft each refused run could save locally is scripted, and only the
// explicit `local` file consumes it.
#[tokio::test]
async fn store_inherited() {
    let project = format!(
        "{TARGET_TABLE}\n[change]\nstore = \"github\"\nrepository = \"disposable/sandbox\"\n"
    );
    let sources = "[[source]]\nname = \"change\"\nadapter = \"acme:change@1.0.0\"\n";
    for own in ["", TARGET_TABLE] {
        let provider = Provider::answering([GREETING_DRAFT]);
        provider.write_project("emery.toml", &project);
        let file = provider.write_project("changes/change.toml", format!("{sources}{own}"));

        let envelope =
            fail(&provider, &["emery", "change", "--config", &file], 3, "server_error").await;

        assert_message(&envelope, "the `github` change store cannot be opened: access is denied");
        assert!(provider.source.calls().is_empty(), "no source is extracted");

        let local = provider
            .write_project("changes/local.toml", format!("{sources}[change]\nstore = \"local\"\n"));
        cli_ok(&provider, &["emery", "change", "--config", &local]).await;
        assert_eq!(saved_change(&provider.storage, 1).await["request"]["target"], TARGET);
        provider.model.assert_exhausted();
    }
}

// --- against a current specification ---

// The order-export amendment: CSV retired, JSON and its decision changed,
// the permission rule carried through byte for byte. Both proposed
// documents equal the fixture's, drafted by one scenario turn and one
// decision turn after a grouping turn, since the JSON claim words its
// standing requirement differently.
#[tokio::test]
async fn order_export() {
    let mut provider = holding(&ORDER_ANSWERS, CURRENT_SPEC, CURRENT_DESIGN);
    order_sources(&mut provider);

    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "design-note"]))).await;

    let (document, spec, design) = proposal(&provider).await;
    assert_eq!((&document["target"], &document["base"]), (&json!(TARGET), &json!(HEAD)));
    assert_eq!(String::from_utf8_lossy(&spec), String::from_utf8_lossy(PROPOSED_SPEC));
    assert_eq!(String::from_utf8_lossy(&design), String::from_utf8_lossy(PROPOSED_DESIGN));
    let stdout = String::from_utf8_lossy(&resp.stdout);
    assert!(
        stdout.contains(&format!(
            "opened change 1 for target {TARGET}\n  authored at {}\n  3 changes: retire REQ-001, \
             change REQ-002, change ADR-001\n",
            &HEAD[..8]
        )),
        "{stdout}"
    );
    assert_eq!(citations(&provider, "REQ-001").await, ["intent:orders.export-csv"]);
    assert_eq!(citations(&provider, "REQ-002").await, ["intent:orders.export-json"]);
    assert_eq!(citations(&provider, "ADR-001").await, ["design-note:-"]);
    let seen = provider.model.seen();
    assert_eq!(seen.len(), 3, "a grouping turn, a scenario turn and a decision turn");
    let scenario_turn = &seen[1].messages[0];
    assert!(scenario_turn.contains("orders.export-json"), "{scenario_turn}");
    assert!(
        !scenario_turn.contains("REQ-003"),
        "a requirement the change leaves alone is never redrafted: {scenario_turn}"
    );
    provider.model.assert_exhausted();
}

// A change stating a decision alone revises it under its id, and leaves the
// specification byte for byte as it stands.
#[tokio::test]
async fn decision_only() {
    let mut provider = holding(&[ORDER_DECISION], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "design-note".to_owned(),
        Ok(evidence(vec![decision(
            "Return the count as an integer named orderCount alongside orders.",
        )])),
    );

    let resp = cli_ok(&provider, &argv(&over_current(&["design-note"]))).await;

    let (_, spec, design) = proposal(&provider).await;
    assert_eq!(spec, CURRENT_SPEC, "the specification is the base's");
    assert_eq!(design, PROPOSED_DESIGN, "the decision is revised under ADR-001");
    assert_changes(&resp.stdout, "1 change: change ADR-001");
    provider.model.assert_exhausted();
}

// A document Git holds in another layout than Emery writes is refused
// before any source runs, even when no claim touches it: a proposal would
// otherwise restage it reformatted.
#[tokio::test]
async fn compact_document() {
    let decisions: Vec<Decision> =
        serde_json::from_value(parsed(CURRENT_DESIGN)["decisions"].take()).expect("decisions");
    let compact =
        format!(r#"{{"decisions":{}}}"#, serde_json::to_string(&decisions).expect("JSON"));
    let indented = String::from_utf8_lossy(CURRENT_DESIGN).replace("\n  ", "\n    ");

    for (design, line) in [(compact.as_bytes(), 1), (indented.as_bytes(), 2)] {
        let documents = [CURRENT_SPEC, design, EXPORT_CONTRACTS.as_bytes()];
        let mut provider = holding_bytes(&[], documents);
        let charges = json!(["orders.export-csv", "orders.export-json"]);
        let claim = contract("orders.export-charges", RAISED_CHARGES, charges);
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));

        let envelope =
            fail(&provider, &argv(&over_current(&["intent"])), 1, "spec-malformed").await;

        assert_message(
            &envelope,
            &format!(
                "`design.json` is not a specification document: line {line} is not laid out as \
                 Emery writes it"
            ),
        );
        let hint = envelope["hint"].as_str().unwrap_or("");
        assert!(hint.contains("restore the named document to the layout Emery writes"), "{hint}");
        assert!(provider.source.calls().is_empty(), "no source adapter runs");
        provider.model.assert_exhausted();
        let calls = provider.vcs.calls();
        assert!(calls.contains(&format!("add . {REVISION} {HEAD}")), "{calls:?}");
        assert!(!calls.iter().any(|call| call.starts_with("read ")), "no history is read");
        assert!(provider.vcs.messages().is_empty(), "nothing is committed");
    }
}

// A decision names no requirement, so it stands when every requirement
// retires, and a change retiring every requirement stages an empty
// specification, which is still a proposal to verify.
#[tokio::test]
async fn retired_to_empty() {
    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![
            retire("orders.export-csv", "Retire CSV order export."),
            retire("orders.export-json", "Retire JSON order export."),
            retire("orders.export-permission", "Retire the export permission."),
        ])),
    );
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!(String::from_utf8_lossy(&spec), "{\n  \"requirements\": []\n}\n");
    assert_eq!(design, CURRENT_DESIGN, "ADR-001 stands without the requirements");
    assert_changes(&resp.stdout, "3 changes: retire REQ-001, retire REQ-002, retire REQ-003");
    let changes = reviewed(&provider).await;
    let base = parsed(CURRENT_SPEC);
    assert_eq!(
        changes[2],
        json!({"operation": "retire", "id": "REQ-003", "old": base["requirements"][2]})
    );
    provider.model.assert_exhausted();
}

// A requirement a proposed contract names cannot retire: the run is
// unresolved, naming the contract and the withdrawal, and stages nothing.
// Stating the contract without it lets it retire. A requirement no contract
// names retires as before, and the contract is carried byte for byte.
#[tokio::test]
async fn retire_under_contract() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, PERMISSION_CONTRACT.as_bytes()];
    let mut provider = holding_contracts(&[], documents);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![retire("orders.export-permission", "Retire the export permission.")])),
    );
    let envelope =
        fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
    assert_message(
        &envelope,
        "`CON-001` (Export roles) names `REQ-003`, which intent:orders.export-permission \
         retires; state the contract without it, or withdraw the contract",
    );
    assert_eq!(last_change(&provider.storage).await, 0, "nothing is staged");

    // moved off the requirement first
    let mut provider = holding_contracts(&[&placing("CON-001", 1)], documents);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![
            retire("orders.export-permission", "Retire the export permission."),
            contract("orders.export-roles", ROLES_TABLE, json!(["orders.export-json"])),
        ])),
    );
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_changes(&resp.stdout, "2 changes: retire REQ-003, change CON-001");
    let contracts = parsed(&resolved_contracts(&provider).await);
    assert_eq!(contracts["contracts"][0]["requirements"], json!(["REQ-002"]), "{contracts}");
    provider.model.assert_exhausted();

    let mut provider = holding_contracts(&[], documents);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![retire("orders.export-csv", "Retire CSV order export.")])),
    );
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_changes(&resp.stdout, "1 change: retire REQ-001");
    let contracts = resolved_contracts(&provider).await;
    assert_eq!(contracts, PERMISSION_CONTRACT.as_bytes(), "carried byte for byte");
    provider.model.assert_exhausted();
}

// The latest change retires every contract and leaves the requirements and
// decisions as they stand.
async fn retired(provider: &Provider) {
    let (_, spec, design) = proposal(provider).await;
    assert_eq!((spec.as_slice(), design.as_slice()), (CURRENT_SPEC, CURRENT_DESIGN));
    assert_eq!(resolved_contracts(provider).await, EMPTY_CONTRACTS, "every contract is retired");
}

// A `retire` whose statement names a contract withdraws that contract, with
// no turn spent, and competes with the definitions stated for it by rank. A
// withdrawal naming a contract the specification lacks is
// `retire-unmatched`, and one naming two records is unresolved.
#[tokio::test]
async fn contract_retired() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, PERMISSION_CONTRACT.as_bytes()];
    let withdrawn = |id: &str| retire(id, "Withdraw the contract CON-001.");
    let raised = "| Role | Export |\n| --- | --- |\n| operator | yes |\n| auditor | yes |\n";
    let restated = |covers: &str| contract("orders.export-roles", raised, json!([covers]));

    // alone, under a claim id that would match `REQ-001`, which stands
    let mut provider = holding_contracts(&[], documents);
    provider
        .source
        .evidence
        .insert("intent".to_owned(), Ok(evidence(vec![withdrawn("orders.export-csv")])));
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_changes(&resp.stdout, "1 change: retire CON-001");
    retired(&provider).await;
    assert_eq!(citations(&provider, "CON-001").await, ["intent:orders.export-csv"]);
    provider.model.assert_exhausted();

    // with the one requirement it names
    let mut provider = holding_contracts(&[], documents);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![
            retire("orders.export-permission", "Retire the export permission."),
            withdrawn("orders.export-roles"),
        ])),
    );
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_changes(&resp.stdout, "2 changes: retire REQ-003, retire CON-001");
    assert_eq!(resolved_contracts(&provider).await, EMPTY_CONTRACTS, "CON-001 is retired");
    provider.model.assert_exhausted();

    // outranked by a restatement
    let claims = vec![
        ("intent", restated("orders.export-permission")),
        ("docs", withdrawn("orders.export-roles")),
    ];
    let provider = defining(&placing("CON-001", 1), documents, claims);
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_changes(&resp.stdout, "1 change: change CON-001");
    let contracts = parsed(&resolved_contracts(&provider).await);
    assert_eq!(contracts["contracts"][0]["content"], raised, "{contracts}");
    assert_eq!(citations(&provider, "CON-001").await, ["intent:orders.export-roles"]);
    provider.model.assert_exhausted();

    // tied with a restatement
    let claims = vec![
        ("docs", restated("orders.export-permission")),
        ("wiki", withdrawn("orders.export-roles")),
    ];
    let provider = defining(&placing("CON-001", 1), documents, claims);
    let envelope = unresolved(&provider, &["docs", "wiki"]).await;
    assert_message(&envelope, "CON-001 is in conflict between sources tied at the top rank");
    assert_eq!(last_change(&provider.storage).await, 0, "nothing is staged");
    provider.model.assert_exhausted();

    // above a restatement whose scope names no requirement, which loses it
    let claims =
        vec![("intent", withdrawn("orders.export-roles")), ("docs", restated("orders.export-xml"))];
    let provider = defining(&placing("CON-001", 1), documents, claims);
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_changes(&resp.stdout, "1 change: retire CON-001");
    retired(&provider).await;
    provider.model.assert_exhausted();

    // twice, by sources that agree
    let mut provider = holding_contracts(&[], documents);
    for (source, claim) in [("docs", "orders.export-roles"), ("wiki", "orders.roles")] {
        provider.source.evidence.insert(source.to_owned(), Ok(evidence(vec![withdrawn(claim)])));
    }
    let resp = cli_ok(&provider, &argv(&over_current(&["docs", "wiki"]))).await;
    assert_changes(&resp.stdout, "1 change: retire CON-001");
    let cited = citations(&provider, "CON-001").await;
    assert_eq!(cited, ["docs:orders.export-roles", "wiki:orders.roles"]);
    provider.model.assert_exhausted();

    // a contract the specification lacks, two records, and a contract beside
    // a behaviour the statement names by no record id
    let mixed = "`orders.export-roles` from `intent` withdraws CON-001 and, in another \
                 directive, something it names by no record ID; name one record per withdrawal";
    for (statement, code, fragment) in [
        (
            "Withdraw CON-009.",
            "retire-unmatched",
            "retire `orders.export-roles` from `intent` (CON-009) withdraws a contract the \
             current specification does not hold",
        ),
        (
            "Withdraw CON-001 and REQ-003.",
            "proposal-unresolved",
            "`orders.export-roles` from `intent` withdraws CON-001, REQ-003; one withdrawal \
             names one contract",
        ),
        ("Retire the export permission. Withdraw CON-001.", "proposal-unresolved", mixed),
        ("Retire the export permission and withdraw CON-001.", "proposal-unresolved", mixed),
    ] {
        let mut provider = holding_contracts(&[], documents);
        let claim = retire("orders.export-roles", statement);
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));
        let envelope = fail(&provider, &argv(&over_current(&["intent"])), 1, code).await;
        assert_message(&envelope, fragment);
        assert_eq!(last_change(&provider.storage).await, 0, "nothing is staged");
        provider.model.assert_exhausted();
    }
}

// Refining a request withdraws a contract it added by its placeholder,
// which leaves the request with no trace of it and its other edit standing.
#[tokio::test]
async fn contract_placeholder_retired() {
    let current = [CURRENT_SPEC, CURRENT_DESIGN, PERMISSION_CONTRACT.as_bytes()];
    let mut proposed = parsed(PERMISSION_CONTRACT.as_bytes());
    proposed["contracts"][0]["description"] = json!("The roles that may export orders.");
    proposed["contracts"].as_array_mut().expect("contracts").push(json!({
        "id": "CON-002", "name": "Export schedule", "description": "When exports run.",
        "requirements": [], "content": "Daily at 02:00.\n"}));
    let proposed = serde_json::to_vec(&proposed).expect("JSON");
    let earlier = request_between(TARGET, HEAD, current, [CURRENT_SPEC, CURRENT_DESIGN, &proposed]);
    let mut provider = holding_contracts(&[], current);
    save_change(&provider.storage, &earlier).await;
    let claim = retire("orders.export-schedule", "Withdraw CON-NEW-1.");
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));

    let mut refine = over_current(&["intent"]);
    refine.insert(2, "1".to_owned());
    let resp = cli_ok(&provider, &argv(&refine)).await;

    assert_changes(&resp.stdout, "1 change: retire CON-NEW-1");
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    let ids = |side: &str| -> Vec<Value> {
        request[side]["contracts"]
            .as_array()
            .expect("contracts")
            .iter()
            .map(|c| c["id"].clone())
            .collect()
    };
    assert_eq!((ids("base"), ids("proposed")), (vec![json!("CON-001")], vec![json!("CON-001")]));
    assert_eq!(request["work-items"][0]["records"], json!(["CON-001"]), "{request}");
    provider.model.assert_exhausted();
}

// A credential the secret gate recognises, and one a contract's table holds.
const AWS_KEY: &str = "AKIAABCDEFGHIJKLMNOP";
const GITHUB_TOKEN: &str = "ghp_0123456789abcdefghijklmnopqrstuvwxyz";

// A credential anywhere in the request a run would save refuses the run
// before any store keeps it, naming each part that carries one and never
// the credential. A refinement is held to the whole request it would save,
// so the stored change keeps its version.
#[tokio::test]
async fn secret_in_change() {
    let refused = |envelope: &Value, parts: &[&str]| {
        let listed: Vec<String> = parts.iter().map(|part| format!("- {part}")).collect();
        assert_eq!(
            envelope["message"],
            format!(
                "the change request carries a credential, so nothing was saved:\n{}",
                listed.join("\n")
            )
        );
        let hint = envelope["hint"].as_str().unwrap_or("");
        assert!(hint.contains("remove the credential from the sources"), "{envelope}");
        assert!(hint.contains("run `emery change` again"), "{envelope}");
    };
    let retiring = |provider: &mut Provider, subject: &str| {
        let claim = retire(subject, "Retire the export.");
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));
    };
    let words = describing("intent", &format!("Retire CSV export; deploy with {AWS_KEY}."));

    // in the author's words, which title and intend the change and its work item
    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    retiring(&mut provider, "orders.export-csv");
    let opening = ["emery", "change", "-d", &words, "--config", PROJECT_CONFIG];
    let envelope = fail(&provider, &opening, 1, "secret-detected").await;
    let aws = "an AWS access key id";
    refused(
        &envelope,
        &[&format!("title: {aws}"), &format!("intent: {aws}"), &format!("work item 1: {aws}")],
    );

    // in a contract's definition, copied byte for byte from its source
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, PERMISSION_CONTRACT.as_bytes()];
    let mut provider = holding_contracts(&[&placing("CON-001", 1)], documents);
    let table = format!("| Role | Export |\n| --- | --- |\n| operator | {GITHUB_TOKEN} |\n");
    let claim = contract("orders.export-roles", &table, json!(["orders.export-permission"]));
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));
    let envelope = fail(&provider, &argv(&over_current(&["intent"])), 1, "secret-detected").await;
    refused(&envelope, &["proposed CON-001: a GitHub token"]);
    assert!(!envelope.to_string().contains(GITHUB_TOKEN), "{envelope}");
    provider.model.assert_exhausted();

    // in a refinement's words, which reach only its new work item
    let mut without_csv = parsed(CURRENT_SPEC);
    without_csv["requirements"].as_array_mut().expect("requirements").remove(0);
    let without_csv = laid_out(&without_csv);
    let earlier = request_between(
        TARGET,
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [&without_csv, CURRENT_DESIGN, EMPTY_CONTRACTS],
    );
    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    save_change(&provider.storage, &earlier).await;
    retiring(&mut provider, "orders.export-json");
    let refining = ["emery", "change", "1", "-d", &words, "--config", PROJECT_CONFIG];
    let envelope = fail(&provider, &refining, 1, "secret-detected").await;
    refused(&envelope, &[&format!("work item 2: {aws}")]);

    // in what the change already holds, whatever the run's words
    let mut stored = earlier;
    stored["work-items"][0]["description"] = json!(format!("Deploy with {AWS_KEY}."));
    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    save_change(&provider.storage, &stored).await;
    let before = saved_change(&provider.storage, 1).await;
    retiring(&mut provider, "orders.export-json");
    let clean = describing("intent", "Retire JSON export.");
    let refining = ["emery", "change", "1", "-d", &clean, "--config", PROJECT_CONFIG];
    let envelope = fail(&provider, &refining, 1, "secret-detected").await;
    refused(&envelope, &[&format!("work item 1: {aws}")]);
    assert!(!envelope.to_string().contains(AWS_KEY), "{envelope}");
    assert_eq!(saved_change(&provider.storage, 1).await, before);

    // in the target's specification alone, which no source can clear: even
    // the change withdrawing the record is refused, sent to `spec/`
    let leaking =
        PERMISSION_CONTRACT.replace("| operator | yes |", &format!("| {GITHUB_TOKEN} | yes |"));
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, leaking.as_bytes()];
    let mut provider = holding_contracts(&[], documents);
    let claim = retire("orders.export-roles", "Withdraw the contract CON-001.");
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));
    let envelope = fail(&provider, &argv(&over_current(&["intent"])), 1, "secret-detected").await;
    assert_eq!(
        envelope["message"],
        "the target's specification already carries a credential in the records this change \
         edits, so nothing was saved:\n- base CON-001: a GitHub token"
    );
    let hint = envelope["hint"].as_str().unwrap_or("");
    assert!(hint.contains("remove it from the named record in `spec/`"), "{envelope}");
    assert!(!envelope.to_string().contains(GITHUB_TOKEN), "{envelope}");
    provider.model.assert_exhausted();
}

// An observed surface or type binds nothing, so it never becomes a
// contract, and a malformed definition refuses the run before any turn.
#[tokio::test]
async fn observed_and_required() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, PERMISSION_CONTRACT.as_bytes()];
    let table = "| Field | Type |\n| --- | --- |\n| orderCount | integer |\n";

    // observed
    let answer = r#"{"requirements": [{"subject": "orders.export-permission", "scenarios": [
        {"name": "Deny an operator without permission",
         "given": ["an operator does not have export permission"],
         "when": "the operator requests an order export",
         "then": ["the request is denied without disclosing any orders"]}]}]}"#;
    let reworded = "Only an operator holding export permission may download an order export.";
    let mut provider = holding_contracts(&[&revising(2), answer], documents);
    let route = Trigger::http("GET /orders/export").expect("a route");
    let message = Trigger::message("orders.export-requested").expect("a message");
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![
            requirement("orders.export-permission", reworded),
            Claim::endpoint(&route).with_id("orders.export"),
            Claim::endpoint(&message).with_id("orders.export-requested"),
            Claim::type_decl("ExportResponse", "interface ExportResponse { orderCount: number }"),
        ])),
    );

    let resp = cli_ok(&provider, &argv(&over_current(&["docs"]))).await;

    assert_changes(&resp.stdout, "1 change: change REQ-003");
    let (_, _, design) = proposal(&provider).await;
    assert_eq!(design, CURRENT_DESIGN, "no decision is added");
    let contracts = resolved_contracts(&provider).await;
    assert_eq!(contracts, PERMISSION_CONTRACT.as_bytes(), "carried byte for byte");
    let brief = &provider.model.seen()[1].messages[0];
    for observed in [
        r#""route":"GET /orders/export""#,
        r#""message":"orders.export-requested""#,
        "interface ExportResponse { orderCount: number }",
    ] {
        assert!(brief.contains(observed), "{observed} in the scenario brief: {brief}");
    }
    provider.model.assert_exhausted();

    // malformed definitions
    let response = contract("orders.export-response", table, json!(["orders.export-json"]));
    let (claims, findings) = malformed_definitions(&response);
    let mut provider = holding_contracts(&[], documents);
    provider.source.evidence.insert("docs".to_owned(), Ok(evidence(claims)));
    let envelope = fail(&provider, &argv(&over_current(&["docs"])), 3, "server_error").await;
    for (index, fragment) in findings.iter().enumerate() {
        assert_message(
            &envelope,
            &format!("claim {index}: `contract` `orders.export-response` {fragment}"),
        );
    }
    provider.model.assert_exhausted();
}

fn malformed_definitions(contract: &Claim) -> (Vec<Claim>, Vec<&'static str>) {
    let mut missing = contract.clone();
    missing.extras.remove(Claim::CONTENT);
    let mut uncovered = contract.clone();
    uncovered.extras.remove(Claim::REQUIREMENTS);
    let content = |text: &str| contract.clone().with_extra(Claim::CONTENT, text);
    let requirements = |ids: Value| contract.clone().with_extra(Claim::REQUIREMENTS, ids);
    [
        (missing, "is missing extra `content`"),
        (content(" \n"), "has blank `content`"),
        (content("https://docs.example.com/export.json"), "`content` is only a URL"),
        (content("mailto:orders@example.com"), "`content` is only a URL"),
        (
            contract.clone().with_extra(Claim::CONTENT, json!({"schema": "table"})),
            "`content` is not text",
        ),
        (contract.clone().with_extra(Claim::ROUTE, "GET /orders"), "carries extra `route`"),
        (
            contract.clone().with_extra(Claim::MESSAGE, "orders.requested"),
            "carries extra `message`",
        ),
        (uncovered, "is missing extra `requirements`"),
        (requirements(json!("orders.list")), "`requirements` is not a list of claim ids"),
        (requirements(json!(["orders.list", 1])), "`requirements` is not a list of claim ids"),
        (requirements(json!(["Orders.List"])), "requirement `Orders.List` does not match"),
        (
            requirements(json!(["orders.list", "orders.list"])),
            "names requirement `orders.list` twice",
        ),
    ]
    .into_iter()
    .unzip()
}

// A contract answer placing the first `count` claims under the standing
// contract `id`, each leaving its name and description as they stand.
fn placing(id: &str, count: usize) -> String {
    let claims: Vec<Value> = (0..count).map(|claim| json!({"claim": claim})).collect();
    json!({"contracts": [{"claims": claims, "id": id}]}).to_string()
}

// A provider holding `documents`, whose model answers `answer` and whose
// sources each state one claim.
fn defining(answer: &str, documents: [&[u8]; 3], claims: Vec<(&str, Claim)>) -> Provider {
    let mut provider = holding_contracts(&[answer], documents);
    for (source, claim) in claims {
        provider.source.evidence.insert(source.to_owned(), Ok(evidence(vec![claim])));
    }
    provider
}

// The envelope of a run over `sources` the sources leave unresolved.
async fn unresolved(provider: &Provider, sources: &[&str]) -> Value {
    let owned = over_current(sources);
    fail(provider, &argv(&owned), 1, "proposal-unresolved").await
}

// The contracts document the latest change resolves to, laid out as Emery writes it.
async fn resolved_contracts(provider: &Provider) -> Vec<u8> {
    laid_out(&review(provider).await["contracts"])
}

// A `contract` claim proposes the contract it states. The model only tells
// which standing contract a claim states, or names a new one; the content
// is the winning claim's byte for byte, and the scope the requirements its
// claim ids name. Records it leaves alone stand byte for byte.
#[tokio::test]
async fn definition_authority() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EXPORT_CONTRACTS.as_bytes()];
    let response = r#"{"contracts": [{"claims": [{"claim": 0, "name": "Order export response",
        "description": "The JSON response the client requires."}]}]}"#;
    let charges = |content: &str, covers: Value| contract("orders.export-charges", content, covers);
    let both = || json!(["orders.export-csv", "orders.export-json"]);
    let base = parsed(EXPORT_CONTRACTS.as_bytes());

    // a prescribed response, as a new contract above those that stand
    let schema = contract("orders.export-response", RESPONSE_SCHEMA, json!(["orders.export-json"]));
    let provider = defining(response, documents, vec![("docs", schema)]);
    let resp = cli_ok(&provider, &argv(&over_current(&["docs"]))).await;
    assert_changes(&resp.stdout, "1 change: add CON-NEW-1");
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!((spec.as_slice(), design.as_slice()), (CURRENT_SPEC, CURRENT_DESIGN));
    let contracts = parsed(&resolved_contracts(&provider).await);
    assert_eq!(contracts["contracts"][0], base["contracts"][0], "CON-001 stands");
    assert_eq!(contracts["contracts"][1], base["contracts"][1], "CON-002 stands");
    assert_eq!(
        contracts["contracts"][2],
        json!({"id": "CON-003", "name": "Order export response",
               "description": "The JSON response the client requires.",
               "requirements": ["REQ-002"], "content": RESPONSE_SCHEMA})
    );
    assert_eq!(citations(&provider, "CON-003").await, ["docs:orders.export-response"]);
    let turn = &provider.model.seen()[0].messages[0];
    assert!(turn.contains("### CON-001: Export charges"), "{turn}");
    provider.model.assert_exhausted();

    // the same instruction as a decision is no contract
    let note = decision("Return a JSON object with an orders array and an integer orderCount.");
    let provider = defining(ORDER_DECISION, documents, vec![("design-note", note)]);
    let resp = cli_ok(&provider, &argv(&over_current(&["design-note"]))).await;
    assert_changes(&resp.stdout, "1 change: change ADR-001");
    assert_eq!(resolved_contracts(&provider).await, EXPORT_CONTRACTS.as_bytes(), "carried");
    provider.model.assert_exhausted();

    // a tariff edit changes one row of one contract and nothing else; the
    // higher-ranked definition wins
    let claims =
        vec![("intent", charges(RAISED_CHARGES, both())), ("docs", charges(CHARGES, both()))];
    let provider = defining(&placing("CON-001", 2), documents, claims);
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_changes(&resp.stdout, "1 change: change CON-001");
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!((spec.as_slice(), design.as_slice()), (CURRENT_SPEC, CURRENT_DESIGN));
    assert_eq!(
        String::from_utf8_lossy(&resolved_contracts(&provider).await),
        EXPORT_CONTRACTS.replace("| CSV | 500 |", "| CSV | 525 |")
    );
    assert_eq!(citations(&provider, "CON-001").await, ["intent:orders.export-charges"]);
    provider.model.assert_exhausted();

    // tied sources whose definitions differ in content, or in scope
    for wiki in [charges(RAISED_CHARGES, both()), charges(CHARGES, json!(["orders.export-json"]))] {
        let claims = vec![("docs", charges(CHARGES, both())), ("wiki", wiki)];
        let provider = defining(&placing("CON-001", 2), documents, claims);
        let envelope = unresolved(&provider, &["docs", "wiki"]).await;
        assert_message(
            &envelope,
            "CON-001 is in conflict between sources tied at the top rank: docs (documentation, \
             rank 2): `orders.export-charges` defines",
        );
        assert_eq!(last_change(&provider.storage).await, 0, "nothing is staged");
        provider.model.assert_exhausted();
    }

    // a covered requirement claim naming no requirement, or two
    let mut twice = parsed(CURRENT_SPEC);
    let mut copy = twice["requirements"][1].clone();
    copy["id"] = json!("REQ-004");
    twice["requirements"].as_array_mut().expect("requirements").push(copy);
    let twice = serde_json::to_vec_pretty(&twice).expect("JSON");
    for (spec, covers, fragment) in [
        (CURRENT_SPEC, "orders.export-xml", "no requirement of the proposal"),
        (twice.as_slice(), "orders.export-json", "each of `REQ-002`, `REQ-004`"),
    ] {
        let claim = contract("orders.export-response", RESPONSE_SCHEMA, json!([covers]));
        let documents = [spec, CURRENT_DESIGN, EXPORT_CONTRACTS.as_bytes()];
        let provider = defining(response, documents, vec![("docs", claim)]);
        let envelope = unresolved(&provider, &["docs"]).await;
        let expected = format!(
            "`orders.export-response` from `docs` covers `{covers}`, which names {fragment}"
        );
        assert_message(&envelope, &expected);
        provider.model.assert_exhausted();
    }

    // a system-wide definition, above every contract id the history held
    let earlier = "c0ffee0000000000000000000000000000000000";
    let claim = contract("orders.export-response", RESPONSE_SCHEMA, json!([]));
    let provider = defining(response, documents, vec![("docs", claim)]);
    provider.vcs.commit_with_parents(".", &entry(HEAD, "the specification"), &[earlier]);
    provider.vcs.commit_with_parents(".", &entry(earlier, "an earlier specification"), &[]);
    let history = br#"{"contracts": [{"id": "CON-005"}]}"#;
    provider.files.checkout_files(earlier, vec![("spec/contracts.json".into(), history.to_vec())]);
    let resp = cli_ok(&provider, &argv(&over_current(&["docs"]))).await;
    assert_changes(&resp.stdout, "1 change: add CON-NEW-1");
    let contracts = parsed(&resolved_contracts(&provider).await);
    assert_eq!(contracts["contracts"][2]["id"], "CON-006", "numbered at review: {contracts}");
    assert_eq!(contracts["contracts"][2]["requirements"], json!([]), "system-wide: {contracts}");
    let read = [format!("read . {earlier} spec/contracts.json")];
    provider.vcs.assert_subsequence(&read, "the earlier contract is read");
    provider.model.assert_exhausted();

    // a contract moved to another requirement keeps its id
    let claim = contract("orders.export-roles", ROLES_TABLE, json!(["orders.export-json"]));
    let provider = defining(&placing("CON-002", 1), documents, vec![("docs", claim)]);
    let resp = cli_ok(&provider, &argv(&over_current(&["docs"]))).await;
    assert_changes(&resp.stdout, "1 change: change CON-002");
    let contracts = parsed(&resolved_contracts(&provider).await);
    let mut moved = base["contracts"][1].clone();
    moved["requirements"] = json!(["REQ-002"]);
    assert_eq!(contracts["contracts"][1], moved);
    provider.model.assert_exhausted();
}

// A recorded example of two exported orders, as a source recorded it.
const TWO_ORDERS: &str = "```emery-example/1\n{\"when\": {\"request\": {\"method\": \"GET\", \"path\": \"/orders/export/json\", \"headers\": {\"x-operator\": \"alice\"}}}, \"then\": {\"response\": {\"status\": 200, \"body\": {\"orders\": [{\"id\": \"A-1\"}, {\"id\": \"A-2\"}]}}}}\n```\n";

const EXAMPLE_ANSWER: &str = r#"{"contracts": [{"claims": [{"claim": 0, "name": "Two orders exported",
    "description": "Alice's export of her two visible orders."}]}]}"#;

// A source states a recorded example as a contract claim: it is saved byte
// for byte as a contract naming the one requirement it is an example of,
// and the review lists that requirement as affected.
#[tokio::test]
async fn example_contract() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS];
    let claim = contract("orders.export-two", TWO_ORDERS, json!(["orders.export-json"]));
    let provider = defining(EXAMPLE_ANSWER, documents, vec![("docs", claim)]);

    let resp = cli_ok(&provider, &argv(&over_current(&["docs"]))).await;

    assert_changes(&resp.stdout, "1 change: add CON-NEW-1");
    let document = review(&provider).await;
    assert_eq!(
        document["contracts"]["contracts"][0],
        json!({"id": "CON-001", "name": "Two orders exported",
               "description": "Alice's export of her two visible orders.",
               "requirements": ["REQ-002"], "content": TWO_ORDERS})
    );
    assert_eq!(document["affected"], json!(["REQ-002"]), "{document}");
    provider.model.assert_exhausted();

    // only the first fence reserves the content
    let definition = format!("~~~json\n{{}}\n~~~\n{TWO_ORDERS}");
    let claim = contract("orders.export-two", &definition, json!([]));
    let provider = defining(EXAMPLE_ANSWER, documents, vec![("docs", claim)]);
    cli_ok(&provider, &argv(&over_current(&["docs"]))).await;
    assert_eq!(review(&provider).await["contracts"]["contracts"][0]["content"], definition);
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn example_bodies() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS];
    for body in [
        json!({"when":{"request":{"method":"POST","path":"/","body":null}},
            "then":{"response":{"status":200,"body":null}}}),
        json!({"when":{"message":{"topic":"order","payload":[]}},
            "then":{"messages":[{"topic":"export","payload":null}]}}),
    ] {
        let content = format!("~~~~ emery-example/1\n{body}\n~~~~");
        let claim = contract("orders.export-two", &content, json!(["orders.export-json"]));
        let provider = defining(EXAMPLE_ANSWER, documents, vec![("docs", claim)]);
        cli_ok(&provider, &argv(&over_current(&["docs"]))).await;
        let saved: Contract =
            serde_json::from_value(review(&provider).await["contracts"]["contracts"][0].take())
                .expect("a saved contract");
        let example = saved.example().expect("valid").expect("a recorded example");
        assert_eq!(serde_json::to_value(&example.when).expect("stimulus"), body["when"]);
        assert_eq!(serde_json::to_value(&example.then).expect("outcome"), body["then"]);
        provider.model.assert_exhausted();
    }
}

// An example recording the upstream replies its service receives is saved
// byte for byte, and each reply reads back whole.
#[tokio::test]
async fn example_upstream() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS];
    let replies = json!([
        {"method": "GET", "url": "https://orders.example.test/visible/alice",
         "response": {"status": 200, "headers": {"content-type": "application/json"},
                      "body": [{"id": "A-1"}, {"id": "A-2"}]}},
        {"method": "GET", "url": "http://orders.example.test/visible/bob",
         "response": {"status": 503}},
    ]);
    let content =
        TWO_ORDERS.replace("{\"when\"", &format!("{{\"given\": {{\"http\": {replies}}}, \"when\""));
    let claim = contract("orders.export-two", &content, json!(["orders.export-json"]));
    let provider = defining(EXAMPLE_ANSWER, documents, vec![("docs", claim)]);

    cli_ok(&provider, &argv(&over_current(&["docs"]))).await;

    let saved: Contract =
        serde_json::from_value(review(&provider).await["contracts"]["contracts"][0].take())
            .expect("a saved contract");
    assert_eq!(saved.content, content);
    let example = saved.example().expect("valid").expect("a recorded example");
    assert_eq!(serde_json::to_value(&example.given.http).expect("replies"), replies);
    provider.model.assert_exhausted();
}

// Content reserved for a recorded example that is not one, or an example
// covering other than exactly one requirement claim, leaves the run
// unresolved and saves nothing.
#[tokio::test]
async fn example_malformed() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS];
    let both = json!(["orders.export-csv", "orders.export-json"]);
    let json = || json!(["orders.export-json"]);
    let fenced = |body: &str| format!("```emery-example/1\n{body}\n```");
    let replies =
        malformed_replies().into_iter().map(|(content, fragment)| (content, json(), fragment));
    for (content, covers, fragment) in [
        (
            fenced(r#"[{},{"request":{"method":"GET","path":"/"}},{"response":{"status":200}}]"#),
            json(),
            "object",
        ),
        (
            fenced(r#"{"when":{"request":{"method":"GET","path":"/"}},"then":{"response":[200]}}"#),
            json(),
            "object",
        ),
        (
            fenced(r#"{"when":{"request":["GET","/"]},"then":{"response":{"status":200}}}"#),
            json(),
            "object",
        ),
        (
            fenced(
                r#"{"when":{"message":{"topic":"order","payload":null}},"then":{"response":null}}"#,
            ),
            json(),
            "object",
        ),
        (
            fenced(
                r#"{"when":{"message":{"topic":"order","payload":[]}},"then":{"messages":null}}"#,
            ),
            json(),
            "sequence",
        ),
        (
            TWO_ORDERS.replace(r#""alice""#, r#""alice","x-operator":"bob""#),
            json(),
            "named more than once",
        ),
        (
            TWO_ORDERS.replace(r#""alice""#, r#""alice","X-Operator":"bob""#),
            json(),
            "named more than once",
        ),
        ("~~~emery-example/2\n{}\n~~~".to_owned(), json(), "is not `emery-example/1`"),
        (
            fenced(
                r#"{"when":{"message":{"topic":"order","payload":null}},"then":{"response":{"status":200}}}"#,
            ),
            json(),
            "a delivered message",
        ),
        (
            fenced(r#"{"when":{"request":{"method":"GET","path":"/"}},"then":{}}"#),
            json(),
            "a request states no",
        ),
        (
            TWO_ORDERS.replace("emery-example/1", "emery-example/2"),
            json(),
            "is not `emery-example/1`",
        ),
        (TWO_ORDERS.replace("\"then\"", "\"than\""), json(), "unknown field `than`"),
        (TWO_ORDERS.replace("\"status\": 200, ", ""), json(), "missing field `status`"),
        (format!("The export:\n\n{TWO_ORDERS}"), json(), "text before"),
        (format!("{TWO_ORDERS}Read it closely.\n"), json(), "text after"),
        (format!("{TWO_ORDERS}\n```json\n{{}}\n```\n"), json(), "more than one fence"),
        (TWO_ORDERS.to_owned(), both, "naming 2 requirements"),
        (TWO_ORDERS.to_owned(), json!([]), "naming 0 requirements"),
    ]
    .into_iter()
    .chain(replies)
    {
        let claim = contract("orders.export-two", &content, covers);
        let provider = defining(EXAMPLE_ANSWER, documents, vec![("docs", claim)]);

        let envelope = unresolved(&provider, &["docs"]).await;

        assert_message(&envelope, "`CON-NEW-1` ");
        assert_message(&envelope, fragment);
        assert_message(&envelope, "as `orders.export-two` from `docs` states it");
        assert_eq!(last_change(&provider.storage).await, 0, "nothing is saved");
        provider.model.assert_exhausted();
    }
}

// Examples whose upstream replies break a rule, each with what the refusal
// names.
fn malformed_replies() -> Vec<(String, &'static str)> {
    let replying = |replies: &str| {
        format!(
            "```emery-example/1\n{{\"given\":{{\"http\":[{replies}]}},\"when\":{{\"request\":{{\"method\":\"GET\",\"path\":\"/\"}}}},\"then\":{{\"response\":{{\"status\":200}}}}}}\n```"
        )
    };
    let reply = |method: &str, url: &str, response: &str| {
        format!(r#"{{"method":"{method}","url":"{url}","response":{response}}}"#)
    };
    let visible = "https://orders.example.test/visible";
    let ok = r#"{"status":200}"#;
    vec![
        (replying(&reply("GET", "/visible", ok)), "not an absolute"),
        (replying(&reply("GET", "ftp://orders.example.test/", ok)), "not an absolute"),
        (replying(&reply("get", visible, ok)), "method `get`"),
        (replying(&format!(r#"{{"method":"GET","url":"{visible}"}}"#)), "missing field `response`"),
        (replying(&reply("GET", visible, r#"{"status":600}"#)), "status `600`"),
        (
            replying(&format!(r#"{{"method":"GET","url":"{visible}","response":{ok},"times":1}}"#)),
            "unknown field `times`",
        ),
        (
            replying(&format!("{},{}", reply("GET", visible, ok), reply("GET", visible, ok))),
            "recorded more than once",
        ),
    ]
}

// A specification holding a malformed recorded example is refused before
// any source is read.
#[tokio::test]
async fn example_malformed_current() {
    let reserved = TWO_ORDERS.replace("emery-example/1", "emery-example/2");
    let contracts = json!({"contracts": [{"id": "CON-001", "name": "Two orders exported",
        "description": "Alice's export.", "requirements": ["REQ-002"], "content": reserved}]})
    .to_string();
    let provider = holding_contracts(&[], [CURRENT_SPEC, CURRENT_DESIGN, contracts.as_bytes()]);

    let envelope = fail(&provider, &argv(&over_current(&["docs"])), 1, "spec-malformed").await;

    assert_message(&envelope, "`CON-001` is reserved for a recorded example");
    assert!(provider.source.calls().is_empty(), "no source is read");
}

// A criterion's id names the requirement it covers only for that
// criterion: a contract covering it covers no requirement, and the run is
// unresolved even though the criterion redrafts that requirement.
#[tokio::test]
async fn contract_scope_criterion() {
    let scenario = r#"{"requirements": [{"subject": "orders.export-permission", "scenarios": [
        {"replaces": {"scenario":"SCN-001","source":"docs","claim":"orders.export-permission.denied"},
         "name": "Deny an operator without permission",
         "given": ["an operator does not have export permission"],
         "when": "the operator requests an order export",
         "then": ["the request is denied with a 403 response", "no orders are disclosed"]}]}]}"#;
    let response = r#"{"contracts": [{"claims": [{"claim": 0, "name": "Denial response",
        "description": "The response a denied export answers."}]}]}"#;
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EXPORT_CONTRACTS.as_bytes()];
    let mut provider = holding_contracts(&[scenario, response], documents);
    let denied = "orders.export-permission.denied";
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![criterion(denied, "A denied request answers 403 with no orders.")])),
    );
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![contract("orders.export-denial", RESPONSE_SCHEMA, json!([denied]))])),
    );

    let envelope = unresolved(&provider, &["docs", "intent"]).await;

    assert_message(
        &envelope,
        &format!(
            "`orders.export-denial` from `intent` covers `{denied}`, which names no requirement \
             of the proposal"
        ),
    );
    provider.model.assert_exhausted();
}

// A withdrawal a source states under the id of its own requirement claim
// names no requirement, even when it loses: a contract covering that id
// covers the one requirement the claim states, not the one the outranked
// withdrawal was cited on.
#[tokio::test]
async fn contract_scope_withdrawal() {
    let json_export = scenarios(&["orders.export-json"]);
    let response = r#"{"contracts": [{"claims": [{"claim": 0, "name": "CSV export layout",
        "description": "The columns a CSV export holds."}]}]}"#;
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EXPORT_CONTRACTS.as_bytes()];
    let grouping = r#"{"groups": [{"claims": [0, 2, 4], "classes": [[0], [2], [4]]},
        {"claims": [1, 3], "classes": [[1, 3]]}, {"claims": [5], "classes": [[5]]}]}"#;
    let mut provider = holding_contracts(&[grouping, &json_export, response], documents);
    let csv = "orders.export-csv";
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![
            requirement(csv, "An authorized operator can download their visible orders as CSV."),
            retire(csv, "Withdraw REQ-002."),
            contract("orders.export-layout", "| Column |\n| --- |\n| id |\n", json!([csv])),
        ])),
    );
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![requirement(
            "orders.export-json",
            "An authorized operator can download their visible orders as JSON, newest first.",
        )])),
    );

    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;

    assert_changes(&resp.stdout, "2 changes: change REQ-002, add CON-NEW-1");
    let contracts = parsed(&resolved_contracts(&provider).await);
    assert_eq!(contracts["contracts"][2]["requirements"], json!(["REQ-001"]), "{contracts}");
    provider.model.assert_exhausted();
}

// A lower-ranked contract claim loses whatever it covers, so a requirement
// claim id it names that resolves to nothing leaves the run resolved when a
// higher-ranked claim's definition wins.
#[tokio::test]
async fn contract_scope_outranked() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EXPORT_CONTRACTS.as_bytes()];
    let standing = &placing("CON-001", 2);
    let both = json!(["orders.export-csv", "orders.export-json"]);
    let claims = vec![
        ("intent", contract("orders.export-charges", RAISED_CHARGES, both)),
        ("docs", contract("orders.export-charges", CHARGES, json!(["orders.export-xml"]))),
    ];
    let provider = defining(standing, documents, claims);

    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;

    assert_changes(&resp.stdout, "1 change: change CON-001");
    assert_eq!(
        String::from_utf8_lossy(&resolved_contracts(&provider).await),
        EXPORT_CONTRACTS.replace("| CSV | 500 |", "| CSV | 525 |")
    );
    provider.model.assert_exhausted();
}

// A contract's name and description follow the winning definition's
// top-ranked claims, as its content does.
#[tokio::test]
async fn contract_rename_authority() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EXPORT_CONTRACTS.as_bytes()];
    let both = || json!(["orders.export-csv", "orders.export-json"]);
    let charges = |content: &str| contract("orders.export-charges", content, both());
    let naming = |claims: Value| json!({"contracts": [{"claims": claims, "id": "CON-001"}]});
    let raised = EXPORT_CONTRACTS.replace("| CSV | 500 |", "| CSV | 525 |");
    let fees = "The fees the wiki lists.";

    // a lower-ranked source renames the contract it loses on
    let answer = naming(json!([
        {"claim": 0},
        {"claim": 1, "name": "Export fees", "description": fees},
    ]));
    let claims = vec![("intent", charges(RAISED_CHARGES)), ("docs", charges(CHARGES))];
    let provider = defining(&answer.to_string(), documents, claims);
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_changes(&resp.stdout, "1 change: change CON-001");
    assert_eq!(String::from_utf8_lossy(&resolved_contracts(&provider).await), raised);
    provider.model.assert_exhausted();

    // the higher-ranked source renames it
    let answer = naming(json!([
        {"claim": 0, "name": "Export fees"},
        {"claim": 1, "name": "Format charges"},
    ]));
    let claims = vec![("intent", charges(RAISED_CHARGES)), ("docs", charges(CHARGES))];
    let provider = defining(&answer.to_string(), documents, claims);
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_changes(&resp.stdout, "1 change: change CON-001");
    assert_eq!(
        String::from_utf8_lossy(&resolved_contracts(&provider).await),
        raised.replace("\"Export charges\"", "\"Export fees\"")
    );
    provider.model.assert_exhausted();

    // the higher-ranked source restates the contract as it stands; the
    // lower-ranked rename changes nothing
    let answer = naming(json!([{"claim": 0}, {"claim": 1, "name": "Export fees"}]));
    let claims = vec![("intent", charges(CHARGES)), ("docs", charges(RAISED_CHARGES))];
    let provider = defining(&answer.to_string(), documents, claims);
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_unchanged(&resp.stdout);
    assert_eq!(last_change(&provider.storage).await, 0, "nothing is staged");
    provider.model.assert_exhausted();
}

// Claims of one rank name a contract once: no claim carries a name, so the
// answer must give tied claims the same one. A claim that leaves it out
// keeps what stands, so it agrees with one that repeats it.
#[tokio::test]
async fn contract_rename_tied() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EXPORT_CONTRACTS.as_bytes()];
    let both = || json!(["orders.export-csv", "orders.export-json"]);
    let charges = |content: &str| contract("orders.export-charges", content, both());
    let naming = |claims: Value| json!({"contracts": [{"claims": claims, "id": "CON-001"}]});
    let raised = EXPORT_CONTRACTS.replace("| CSV | 500 |", "| CSV | 525 |");

    // tied claims named, or described, differently are sent back, and the
    // repaired answer stages the one naming
    for (wiki, (from, to)) in [
        (json!({"claim": 1, "name": "Export fees"}), ("Export charges", "Export fees")),
        (
            json!({"claim": 1, "description": "The fees the wiki lists."}),
            ("The charge for each export format.", "The fees the wiki lists."),
        ),
    ] {
        let split = naming(json!([{"claim": 0}, wiki])).to_string();
        let mut agreed = wiki.clone();
        agreed["claim"] = json!(0);
        let agreed = naming(json!([agreed, wiki])).to_string();
        let mut provider = holding_contracts(&[&split, &agreed], documents);
        for source in ["docs", "wiki"] {
            provider
                .source
                .evidence
                .insert(source.to_owned(), Ok(evidence(vec![charges(RAISED_CHARGES)])));
        }
        let resp = cli_ok(&provider, &argv(&over_current(&["docs", "wiki"]))).await;
        assert_changes(&resp.stdout, "1 change: change CON-001");
        let corrections = corrections(&provider);
        assert!(
            corrections.contains(
                "`CON-001`: contract claims 0 and 1 are of one rank but named or described \
                 differently"
            ),
            "{corrections}"
        );
        assert_eq!(
            String::from_utf8_lossy(&resolved_contracts(&provider).await),
            raised.replace(&format!("\"{from}\""), &format!("\"{to}\""))
        );
        provider.model.assert_exhausted();
    }

    // tied sources, one repeating the standing name and the other leaving it
    // out
    let answer = naming(json!([{"claim": 0, "name": "Export charges"}, {"claim": 1}]));
    let claims = vec![("docs", charges(RAISED_CHARGES)), ("wiki", charges(RAISED_CHARGES))];
    let provider = defining(&answer.to_string(), documents, claims);
    let resp = cli_ok(&provider, &argv(&over_current(&["docs", "wiki"]))).await;
    assert_changes(&resp.stdout, "1 change: change CON-001");
    assert_eq!(String::from_utf8_lossy(&resolved_contracts(&provider).await), raised);
    assert_eq!(
        citations(&provider, "CON-001").await,
        ["docs:orders.export-charges", "wiki:orders.export-charges"]
    );
    provider.model.assert_exhausted();

    // a standing name with a trailing space, repeated without it, keeps
    // its bytes
    let spaced = EXPORT_CONTRACTS.replace("\"Export charges\"", "\"Export charges \"");
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, spaced.as_bytes()];
    let answer = naming(json!([{"claim": 0, "name": "Export charges"}, {"claim": 1}]));
    let claims = vec![("docs", charges(RAISED_CHARGES)), ("wiki", charges(RAISED_CHARGES))];
    let provider = defining(&answer.to_string(), documents, claims);
    let resp = cli_ok(&provider, &argv(&over_current(&["docs", "wiki"]))).await;
    assert_changes(&resp.stdout, "1 change: change CON-001");
    assert_eq!(
        String::from_utf8_lossy(&resolved_contracts(&provider).await),
        spaced.replace("| CSV | 500 |", "| CSV | 525 |")
    );
    provider.model.assert_exhausted();
}

// A decision that restates its choice keeps its id and consequences. One
// that replaces it retires it, and the replacement takes the next id with
// no consequence. Retiring a requirement retires no decision.
#[tokio::test]
async fn decision_supersession() {
    const DESIGN: &str = r#"{
  "decisions": [
    {
      "id": "ADR-001",
      "title": "JSON order export response",
      "context": "Clients consume the orders included in a single export.",
      "decision": "Return a JSON object with an orders array.",
      "consequences": [
        "Clients parse one object per export."
      ]
    }
  ]
}
"#;
    let note = |text: &str| Ok(evidence(vec![decision(text)]));

    // clarified
    let clarified = r#"{"decisions": [{"id": "ADR-001",
        "decision": "Return a JSON object with an orders array, in the order listed."}]}"#;
    let mut provider = holding(&[clarified], CURRENT_SPEC, DESIGN.as_bytes());
    provider.source.evidence.insert("design-note".to_owned(), note("List orders in order."));
    let resp = cli_ok(&provider, &argv(&over_current(&["design-note"]))).await;
    assert_changes(&resp.stdout, "1 change: change ADR-001");
    let (_, _, design) = proposal(&provider).await;
    let design = parsed(&design);
    assert_eq!(design["decisions"][0]["id"], "ADR-001", "{design}");
    assert_eq!(
        design["decisions"][0]["consequences"],
        json!(["Clients parse one object per export."])
    );
    provider.model.assert_exhausted();

    // superseded
    let superseded = r#"{"decisions": [{"supersedes": "ADR-001",
        "title": "Streamed order export response",
        "context": "Large exports exhaust a client's memory.",
        "decision": "Stream orders as newline-delimited JSON."}]}"#;
    let mut provider = holding(&[superseded], CURRENT_SPEC, DESIGN.as_bytes());
    provider
        .source
        .evidence
        .insert("design-note".to_owned(), note("Stream orders as newline-delimited JSON."));
    let resp = cli_ok(&provider, &argv(&over_current(&["design-note"]))).await;
    assert_changes(&resp.stdout, "2 changes: retire ADR-001, add ADR-NEW-1");
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!(spec, CURRENT_SPEC, "the specification is the base's");
    assert_eq!(
        parsed(&design),
        json!({"decisions": [{"id": "ADR-002", "title": "Streamed order export response",
            "context": "Large exports exhaust a client's memory.",
            "decision": "Stream orders as newline-delimited JSON.", "consequences": []}]})
    );
    assert_eq!(citations(&provider, "ADR-001").await, ["design-note:-"]);
    assert_eq!(citations(&provider, "ADR-002").await, ["design-note:-"]);
    provider.model.assert_exhausted();

    // superseded and withdrawn by one source, which agree on the retirement
    let mut provider = holding(&[superseded], CURRENT_SPEC, DESIGN.as_bytes());
    let withdrawn = retire("orders.export-response", "Withdraw ADR-001.");
    let streamed = decision("Stream orders as newline-delimited JSON.");
    provider
        .source
        .evidence
        .insert("design-note".to_owned(), Ok(evidence(vec![withdrawn, streamed])));
    let resp = cli_ok(&provider, &argv(&over_current(&["design-note"]))).await;
    assert_changes(&resp.stdout, "2 changes: retire ADR-001, add ADR-NEW-1");
    let cited = citations(&provider, "ADR-001").await;
    assert_eq!(cited, ["design-note:orders.export-response", "design-note:-"]);
    assert_eq!(citations(&provider, "ADR-002").await, ["design-note:-"], "the decision alone");
    provider.model.assert_exhausted();

    // a requirement retired
    let mut provider = holding(&[], CURRENT_SPEC, DESIGN.as_bytes());
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![retire("orders.export-json", "Retire JSON order export.")])),
    );
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_changes(&resp.stdout, "1 change: retire REQ-002");
    let (_, _, design) = proposal(&provider).await;
    assert_eq!(design, DESIGN.as_bytes(), "every decision stands");
    provider.model.assert_exhausted();
}

// A higher-ranked `retire` agrees with every supersession on the
// retirement and lends no rank to a replacement: two different
// replacements tied below it conflict, in either order the model lists
// them.
#[tokio::test]
async fn decision_replacements_tied() {
    let replacing = |claim: usize, decision: &str| {
        json!({"claims": [claim], "supersedes": "ADR-001", "title": decision,
               "context": "Large exports exhaust a client's memory.", "decision": decision})
    };
    let streamed = replacing(0, "Stream orders as newline-delimited JSON.");
    let paged = replacing(1, "Page orders a hundred at a time.");
    for order in [[&streamed, &paged], [&paged, &streamed]] {
        let answer = json!({ "decisions": order }).to_string();
        let mut provider = holding(&[&answer], CURRENT_SPEC, CURRENT_DESIGN);
        let withdrawn = retire("orders.export-response", "Withdraw ADR-001.");
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![withdrawn])));
        for (source, text) in [("docs", "Stream orders."), ("wiki", "Page orders.")] {
            provider.source.evidence.insert(source.to_owned(), Ok(evidence(vec![decision(text)])));
        }

        let envelope = unresolved(&provider, &["intent", "docs", "wiki"]).await;

        assert_message(
            &envelope,
            "the replacement of ADR-001 is in conflict between sources tied at the top rank",
        );
        provider.model.assert_exhausted();
    }
}

// A `retire` whose statement names a decision withdraws that decision and
// no behaviour, with no turn spent; one naming a decision or a behaviour
// the specification does not hold is `retire-unmatched`, and one naming two
// decisions is unresolved.
#[tokio::test]
async fn decision_withdrawn() {
    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![retire(
            "orders.export-response",
            "Withdraw ADR-001, the JSON order export response decision.",
        )])),
    );
    cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!(spec, CURRENT_SPEC, "JSON export stands");
    assert_eq!(String::from_utf8_lossy(&design), EMPTY_DESIGN);
    assert_eq!(citations(&provider, "ADR-001").await, ["intent:orders.export-response"]);
    provider.model.assert_exhausted();

    // the grouping a withdrawal under no standing subject is put to
    let alone = r#"{"groups": [{"claims": [0], "classes": [[0]]}, {"claims": [1], "classes": [[1]]},
        {"claims": [2], "classes": [[2]]}, {"claims": [3], "classes": [[3]]}]}"#;
    for (claim, answers, fragment) in [
        (
            retire("orders.export-response", "Withdraw ADR-009."),
            &[][..],
            "`orders.export-response` from `intent` (ADR-009) withdraws a decision the current \
             design does not hold",
        ),
        (
            retire("orders.export-xml", "Retire XML order export."),
            &[alone][..],
            "`orders.export-xml` from `intent` withdraws a behaviour no requirement of the \
             current specification states",
        ),
    ] {
        let mut provider = holding(answers, CURRENT_SPEC, CURRENT_DESIGN);
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));
        let envelope =
            fail(&provider, &argv(&over_current(&["intent"])), 1, "retire-unmatched").await;
        assert_message(&envelope, fragment);
        provider.model.assert_exhausted();
    }

    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![retire("orders.export-response", "Withdraw ADR-001 and ADR-002.")])),
    );
    let envelope =
        fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
    assert_message(&envelope, "withdraws ADR-001, ADR-002; one withdrawal names one decision");

    // named once, however the statement's verbs and description run
    for statement in [
        "Deprecate and remove ADR-001.",
        "Withdraw ADR-001, the choice to archive or remove stale orders.",
        "Withdraw ADR-001; drop it from the design.",
        "Withdraw ADR-001; see REQ-002/SCN-001.",
        "Withdraw ADR-001, superseded by SCN-001 in REQ-002.",
        "Withdraw ADR-001 per review and see REQ-002/SCN-001.",
        "Withdraw ADR-001; see REQ-001 and REQ-002.",
        "Withdraw ADR-001; see REQ-002/SCN-001 and REQ-003/SCN-001.",
        "Withdraw ADR-001, superseded by SCN-001 and SCN-002 in REQ-002.",
        "Withdraw ADR-001; see SCN-001 in REQ-002 and SCN-001 in REQ-003.",
    ] {
        let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
        let claim = retire("orders.export-response", statement);
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));
        cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
        let (_, spec, design) = proposal(&provider).await;
        assert_eq!(spec, CURRENT_SPEC, "{statement}");
        assert_eq!(String::from_utf8_lossy(&design), EMPTY_DESIGN, "{statement}");
        provider.model.assert_exhausted();
    }

    // beside a behaviour the statement names by no record id
    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![retire(
            "orders.export-json",
            "Retire JSON order export. Withdraw ADR-001.",
        )])),
    );
    let envelope =
        fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
    assert_message(
        &envelope,
        "`orders.export-json` from `intent` withdraws ADR-001 and, in another directive, \
         something it names by no record ID",
    );
    assert_eq!(last_change(&provider.storage).await, 0, "nothing is staged");
    provider.model.assert_exhausted();
}

// A change request's placeholder names a record as a numbered id does, and
// a specification `change` reads holds none, so no withdrawal naming one
// is put to the grouping turn.
#[tokio::test]
async fn placeholder_withdrawal() {
    for (claim, code, fragment) in [
        (
            retire("orders.export-xml", "Withdraw REQ-NEW-1."),
            "retire-unmatched",
            "`orders.export-xml` from `intent` withdraws no standing requirement: Withdraw \
             REQ-NEW-1.",
        ),
        (
            retire("orders.export-response", "Withdraw ADR-NEW-1."),
            "retire-unmatched",
            "`orders.export-response` from `intent` (ADR-NEW-1) withdraws a decision the current \
             design does not hold",
        ),
        (
            retire("orders.export-csv", "Withdraw the contract CON-NEW-1."),
            "retire-unmatched",
            "`orders.export-csv` from `intent` (CON-NEW-1) withdraws a contract the current \
             specification does not hold",
        ),
        (
            retire("orders.export-xml", "XML export goes, per ADR-NEW-1."),
            "proposal-unresolved",
            "`orders.export-xml` from `intent` mentions ADR-NEW-1 without identifying what is \
             withdrawn",
        ),
    ] {
        let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));
        let envelope = fail(&provider, &argv(&over_current(&["intent"])), 1, code).await;
        assert_message(&envelope, fragment);
        assert_eq!(last_change(&provider.storage).await, 0, "nothing is staged");
        provider.model.assert_exhausted();
    }
}

// The order-export specification with a second scenario under the JSON
// export, `REQ-002/SCN-002`.
fn repeated_download() -> Value {
    let mut spec = parsed(CURRENT_SPEC);
    spec["requirements"][1]["scenarios"].as_array_mut().expect("scenarios").push(json!({
        "id": "SCN-002", "name": "Download again",
        "given": ["the visible orders have not changed"],
        "when": "the operator downloads the JSON export again",
        "then": ["the same orders arrive in the same order"],
    }));
    spec
}

// The scenario draft replacing `REQ-002/SCN-002`, citing the criterion
// `orders.export-json.repeat` of `source`.
fn restating(source: &str) -> String {
    json!({"requirements": [{"subject": "orders.export-json", "scenarios": [{
        "replaces": {"scenario": "SCN-002", "source": source, "claim": "orders.export-json.repeat"},
        "name": "Download again unchanged",
        "given": ["the visible orders have not changed"],
        "when": "the operator downloads the JSON export again",
        "then": ["the same orders arrive in the same order, with nothing added"],
    }]}]})
    .to_string()
}

// The restatement is a criterion, so the requirement is redrafted and the
// draft can cite a claim that votes on that scenario alone.
#[tokio::test]
async fn scenario_withdrawn() {
    let base = repeated_download();
    let held = base.to_string();
    let withdrawal = |statement: &str| retire("orders.export-json-repeat", statement);
    let mut provider = holding(&[], held.as_bytes(), CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![withdrawal("Withdraw REQ-002/SCN-002, the repeated download.")])),
    );
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_changes(&resp.stdout, "1 change: change REQ-002");
    let (_, spec, design) = proposal(&provider).await;
    let mut expected = base.clone();
    expected["requirements"][1]["scenarios"].as_array_mut().expect("scenarios").pop();
    assert_eq!(parsed(&spec), expected, "only SCN-002 goes");
    assert_eq!(design, CURRENT_DESIGN);
    assert_eq!(
        reviewed(&provider).await,
        json!([{"operation": "change", "id": "REQ-002",
                "old": base["requirements"][1], "new": expected["requirements"][1],
                "scenarios": {"added": [], "revised": [], "withdrawn": ["SCN-002"]}}])
    );
    assert_eq!(citations(&provider, "REQ-002").await, ["intent:orders.export-json-repeat"]);
    let shown =
        cli_ok(&provider, &["emery", "show", "change", "1", "--config", PROJECT_CONFIG]).await;
    let shown = String::from_utf8_lossy(&shown.stdout);
    assert!(shown.contains("Scenarios: withdraw SCN-002"), "{shown}");
    provider.model.assert_exhausted();

    // the last scenario, and an address nothing holds
    for (statement, code, fragment) in [
        ("Withdraw REQ-001/SCN-001.", "proposal-unresolved", "a requirement keeps at least one"),
        ("Withdraw REQ-002/SCN-003.", "retire-unmatched", "withdraws REQ-002/SCN-003, a scenario"),
        ("Withdraw REQ-009/SCN-001.", "retire-unmatched", "withdraws REQ-009/SCN-001, a scenario"),
    ] {
        let mut provider = holding(&[], held.as_bytes(), CURRENT_DESIGN);
        provider
            .source
            .evidence
            .insert("intent".to_owned(), Ok(evidence(vec![withdrawal(statement)])));
        let envelope = fail(&provider, &argv(&over_current(&["intent"])), 1, code).await;
        assert_message(&envelope, fragment);
        assert_eq!(last_change(&provider.storage).await, 0, "nothing is saved");
        provider.model.assert_exhausted();
    }

    // against a criterion a draft cites to restate it: the higher rank wins
    let restate =
        criterion("orders.export-json.repeat", "Downloading again returns the same orders.");
    for (withdrawer, restater) in [("docs", "intent"), ("intent", "docs")] {
        let answer = restating(restater);
        let mut provider = holding(&[&answer], held.as_bytes(), CURRENT_DESIGN);
        provider.source.evidence.insert(
            withdrawer.to_owned(),
            Ok(evidence(vec![withdrawal("Withdraw REQ-002/SCN-002.")])),
        );
        provider.source.evidence.insert(restater.to_owned(), Ok(evidence(vec![restate.clone()])));
        cli_ok(&provider, &argv(&over_current(&[withdrawer, restater]))).await;
        let brief = &provider.model.seen()[0].messages[0];
        assert!(brief.contains("`REQ-002/SCN-002` — withdrawn by"), "{brief}");
        let spec = parsed(&proposal(&provider).await.1);
        let scenarios = &spec["requirements"][1]["scenarios"];
        if restater == "intent" {
            assert_eq!(scenarios[1]["id"], "SCN-002", "{scenarios}");
            assert_eq!(scenarios[1]["name"], "Download again unchanged", "the restatement wins");
            assert_eq!(citations(&provider, "REQ-002").await, ["intent:orders.export-json.repeat"]);
        } else {
            assert_eq!(scenarios, &json!([base["requirements"][1]["scenarios"][0]]));
            assert_eq!(
                citations(&provider, "REQ-002").await,
                ["docs:orders.export-json.repeat", "intent:orders.export-json-repeat"]
            );
        }
        provider.model.assert_exhausted();
    }
}

// A criterion alone redrafts the scenarios of the requirement it covers,
// which keeps its id, statement, and subject; the replaced scenario keeps
// its id.
#[tokio::test]
async fn criterion_only() {
    let answer = r#"{"requirements": [{"subject": "orders.export-permission", "scenarios": [
        {"replaces": {"scenario":"SCN-001","source":"docs","claim":"orders.export-permission.denied"},
         "name": "Deny an operator without permission",
         "given": ["an operator does not have export permission"],
         "when": "the operator requests an order export",
         "then": ["the request is denied with a 403 response", "no orders are disclosed"]}]}]}"#;
    let unsupported = answer.replace("orders.export-permission.denied", "orders.other");
    let mut base = parsed(CURRENT_SPEC);
    base["requirements"][0]["subject"] = json!("orders");
    let mut provider =
        holding(&[&unsupported, answer], base.to_string().as_bytes(), CURRENT_DESIGN);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![criterion(
            "orders.export-permission.denied",
            "A denied request answers 403 with no orders.",
        )])),
    );

    let resp = cli_ok(&provider, &argv(&over_current(&["docs"]))).await;

    let (_, spec, design) = proposal(&provider).await;
    let spec = parsed(&spec);
    assert_changes(&resp.stdout, "1 change: change REQ-003");
    assert_eq!(
        reviewed(&provider).await,
        json!([{"operation": "change", "id": "REQ-003",
                "old": base["requirements"][2], "new": spec["requirements"][2],
                "scenarios": {"added": [], "revised": ["SCN-001"], "withdrawn": []}}]),
        "the scenario-only edit, its statement the same on both sides"
    );
    assert_eq!(spec["requirements"][0], base["requirements"][0], "the ancestor is untouched");
    assert_eq!(spec["requirements"][1], base["requirements"][1], "REQ-002 is the base's");
    let changed = &spec["requirements"][2];
    assert_eq!(changed["id"], "REQ-003");
    assert_eq!(changed["statement"], base["requirements"][2]["statement"]);
    assert_eq!(changed["scenarios"].as_array().unwrap().len(), 1, "the old outcome was replaced");
    assert_eq!(changed["scenarios"][0]["id"], "SCN-001", "a replacement keeps its id");
    assert_eq!(
        changed["scenarios"][0]["then"],
        json!(["the request is denied with a 403 response", "no orders are disclosed"])
    );
    assert_eq!(design, CURRENT_DESIGN);
    assert_eq!(
        citations(&provider, "REQ-003").await,
        ["docs:orders.export-permission.denied"],
        "the criterion explains the change"
    );
    provider.model.assert_exhausted();
}

// The engine numbers scenarios: a replaced one keeps its id and name as
// drafted, wherever the answer lists it; a new one takes the next id above
// the highest its requirement holds, whatever gap lies below; and a draft
// repeating an example the requirement states, standing or replaced, adds
// nothing.
#[tokio::test]
async fn scenario_ids_kept() {
    let answer = r#"{"requirements": [{"subject": "orders.export-json", "scenarios": [
        {"name": "Download all visible orders", "given": ["an operator has export permission"],
         "when": "the operator downloads the JSON export",
         "then": ["they receive every visible order as JSON"]},
        {"replaces": {"scenario": "SCN-009", "source": "docs", "claim": "orders.export-json"},
         "name": "Download every visible order", "given": ["an operator has export permission"],
         "when": "the operator downloads the JSON export",
         "then": ["they receive every visible order as JSON"]},
        {"name": "Download the JSON export", "given": ["an operator has export permission"],
         "when": "the operator downloads the JSON export",
         "then": ["they receive their visible orders as JSON"]},
        {"name": "Download with no visible orders",
         "given": ["an operator has export permission", "no orders are visible to them"],
         "when": "the operator downloads the JSON export", "then": ["they receive no orders"]}]}]}"#;
    let mut base = parsed(CURRENT_SPEC);
    let standing = base["requirements"][1]["scenarios"][0].clone();
    let mut second = standing.clone();
    second["id"] = json!("SCN-009");
    second["name"] = json!("Download the visible orders");
    second["then"] = json!(["they receive the visible orders"]);
    base["requirements"][1]["scenarios"] = json!([standing, second]);
    let mut provider =
        holding(&[&revising(1), answer], base.to_string().as_bytes(), CURRENT_DESIGN);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![requirement(
            "orders.export-json",
            "An authorized operator can download every visible order as JSON.",
        )])),
    );

    cli_ok(&provider, &argv(&over_current(&["docs"]))).await;

    let (_, spec, _) = proposal(&provider).await;
    let scenarios = &parsed(&spec)["requirements"][1]["scenarios"];
    let named: Vec<(&str, &str)> = scenarios
        .as_array()
        .expect("scenarios")
        .iter()
        .map(|s| (s["id"].as_str().unwrap_or(""), s["name"].as_str().unwrap_or("")))
        .collect();
    assert_eq!(
        named,
        [
            ("SCN-001", "Download the JSON export"),
            ("SCN-009", "Download every visible order"),
            ("SCN-010", "Download with no visible orders"),
        ],
        "{scenarios}"
    );
    assert_eq!(scenarios[1]["then"], json!(["they receive every visible order as JSON"]));
    provider.model.assert_exhausted();
}

// A reworded statement the grouping finds says what its requirement states
// keeps the reviewed wording, so nothing is saved. One it classes apart is
// a change whose scenarios stand as they were, listed with the record
// whole on both sides.
#[tokio::test]
async fn editorial_statement() {
    let paraphrase = r#"{"groups": [{"claims": [0, 3], "classes": [[0, 3]]},
        {"claims": [1], "classes": [[1]]}, {"claims": [2], "classes": [[2]]}]}"#;
    let answer = r#"{"requirements": [{"subject": "orders.export-permission", "scenarios": [
        {"name": "Deny an operator without permission",
         "given": ["an operator does not have export permission"],
         "when": "the operator requests an order export",
         "then": ["the request is denied without disclosing any orders"]}]}]}"#;
    let reworded = "Only an operator holding export permission may download an order export.";
    let scripted = |answers: &[&str]| {
        let mut provider = holding(answers, CURRENT_SPEC, CURRENT_DESIGN);
        provider.source.evidence.insert(
            "docs".to_owned(),
            Ok(evidence(vec![requirement("orders.export-permission", reworded)])),
        );
        provider
    };

    let provider = scripted(&[paraphrase]);
    let resp = cli_ok(&provider, &argv(&over_current(&["docs"]))).await;
    assert_eq!(
        String::from_utf8_lossy(&resp.stdout),
        format!("nothing saved for target {TARGET}: the sources change nothing\n")
    );
    assert_eq!(last_change(&provider.storage).await, 0, "no change is opened");
    provider.model.assert_exhausted();

    let provider = scripted(&[&revising(2), answer]);
    let resp = cli_ok(&provider, &argv(&over_current(&["docs"]))).await;
    assert_changes(&resp.stdout, "1 change: change REQ-003");
    let base = parsed(CURRENT_SPEC)["requirements"][2].clone();
    let mut new = base.clone();
    new["statement"] = json!(reworded);
    assert_eq!(
        reviewed(&provider).await,
        json!([{"operation": "change", "id": "REQ-003", "old": base, "new": new,
                "scenarios": {"added": [], "revised": [], "withdrawn": []}}])
    );
    provider.model.assert_exhausted();
}

// A criterion whose redraft reproduces its requirement's standing scenario
// changes nothing there, so the review cites only the decision the change
// revises, not the requirement the criterion covered.
#[tokio::test]
async fn citations_follow_changes() {
    let restated = r#"{"requirements": [{"subject": "orders.export-permission", "scenarios": [
        {"name": "Deny an operator without permission",
         "given": ["an operator does not have export permission"],
         "when": "the operator requests an order export",
         "then": ["the request is denied without disclosing any orders"]}]}]}"#;
    let mut base = parsed(CURRENT_SPEC);
    base["requirements"][0]["subject"] = json!("orders");
    let mut provider =
        holding(&[restated, ORDER_DECISION], base.to_string().as_bytes(), CURRENT_DESIGN);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![criterion(
            "orders.export-permission.denied",
            "A denied request discloses no orders.",
        )])),
    );
    provider.source.evidence.insert(
        "design-note".to_owned(),
        Ok(evidence(vec![decision(
            "Return the count as an integer named orderCount alongside orders.",
        )])),
    );

    let resp = cli_ok(&provider, &argv(&over_current(&["docs", "design-note"]))).await;

    assert_changes(&resp.stdout, "1 change: change ADR-001");
    let (document, spec, _) = proposal(&provider).await;
    assert_eq!(parsed(&spec), base, "the redraft reproduced the specification");
    let cited: Vec<&Value> = document["citations"]
        .as_array()
        .expect("citations")
        .iter()
        .map(|cited| &cited["record-id"])
        .collect();
    assert!(!cited.is_empty() && cited.iter().all(|id| *id == "ADR-001"), "{document}");
    provider.model.assert_exhausted();
}

// A behaviour source read whole retires what it falls silent on under the
// stems its requirement claims cover, but not a requirement another source
// says is kept; a prose source's scope retires nothing, so a change
// restating what stands saves nothing, and an earlier change stands.
#[tokio::test]
async fn whole_scope() {
    let config = |name: &str| {
        format!(
            "[[source]]\nname = \"{name}\"\nadapter = \"{}\"\nscope = \"whole\"\n\n[target]\n\
             adapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n",
            reference(name)
        )
    };
    let json_export = requirement(
        "orders.export-json",
        "An authorized operator can download their visible orders as JSON.",
    );

    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert("code".to_owned(), Ok(evidence(vec![json_export.clone()])));
    let path = provider.write_project("whole.toml", config("code"));
    cli_ok(&provider, &["emery", "change", "--config", &path]).await;
    let (_, spec, design) = proposal(&provider).await;
    let spec = parsed(&spec);
    assert_eq!(spec["requirements"].as_array().map(Vec::len), Some(1), "{spec}");
    assert_eq!(spec["requirements"][0], parsed(CURRENT_SPEC)["requirements"][1]);
    assert_eq!(design, CURRENT_DESIGN, "ADR-001 stands");
    assert_eq!(citations(&provider, "REQ-001").await, ["code:orders.export-csv"]);
    provider.model.assert_exhausted();

    let grouping = r#"{"groups": [{"claims": [2], "classes": [[2]]},
        {"claims": [0, 3], "classes": [[0, 3]]}, {"claims": [1, 4], "classes": [[1, 4]]}]}"#;
    let mut provider = holding(&[grouping], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert("code".to_owned(), Ok(evidence(vec![json_export.clone()])));
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![requirement(
            "orders.export-json.authorization",
            "The JSON order export's authorization is kept.",
        )])),
    );
    let beside_intent = format!(
        "{}\n[[source]]\nname = \"intent\"\nadapter = \"{}\"\n",
        config("code"),
        reference("intent")
    );
    let path = provider.write_project("whole.toml", beside_intent);
    let resp = cli_ok(&provider, &["emery", "change", "--config", &path]).await;
    assert_changes(&resp.stdout, "1 change: retire REQ-001");
    let (_, spec, _) = proposal(&provider).await;
    assert_eq!(
        parsed(&spec)["requirements"],
        json!(parsed(CURRENT_SPEC)["requirements"].as_array().expect("requirements")[1..]),
        "the keep holds REQ-003 against the code's silence"
    );
    provider.model.assert_exhausted();

    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    let earlier = order_request(TARGET);
    save_change(&provider.storage, &earlier).await;
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![json_export])));
    let path = provider.write_project("whole.toml", config("intent"));
    let resp = cli_ok(&provider, &["emery", "change", "--config", &path]).await;
    assert_eq!(
        String::from_utf8_lossy(&resp.stdout),
        format!("nothing saved for target {TARGET}: the sources change nothing\n")
    );
    assert_eq!(last_change(&provider.storage).await, 1, "no change is opened");
    assert_eq!(saved_change(&provider.storage, 1).await["request"], earlier, "change 1 stands");
    provider.model.assert_exhausted();
}

// A source that cannot see the specification states a keep in its own
// words, under its own id. The grouping places the claim, and only one it
// classes apart from the permission rule changes the rule's statement. A
// criterion beside a keep redrafts the rule's scenarios alone, and is put to
// the scenario turn whatever stem it covers the rule under.
#[tokio::test]
async fn keep_claim() {
    const KEPT: &str = r#"{"groups": [{"claims": [0, 2], "classes": [[0], [2]]},
        {"claims": [3], "classes": [[3]]}, {"claims": [1, 4], "classes": [[1, 4]]}]}"#;
    const APART: &str = r#"{"groups": [{"claims": [0, 2], "classes": [[0], [2]]},
        {"claims": [3], "classes": [[3]]}, {"claims": [1, 4], "classes": [[1], [4]]}]}"#;
    const AUTHORIZATION: &str = "orders.export-json.authorization";
    let scripted = |answers: &[&str], claim: Claim| {
        let mut provider = holding(answers, CURRENT_SPEC, CURRENT_DESIGN);
        provider.source.evidence.insert(
            "intent".to_owned(),
            Ok(evidence(vec![retire("orders.export-csv", "Retire CSV order export."), claim])),
        );
        provider
    };
    let base = parsed(CURRENT_SPEC);

    let kept = requirement(AUTHORIZATION, "The JSON order export's authorization is kept.");
    let provider = scripted(&[KEPT], kept);
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_changes(&resp.stdout, "1 change: retire REQ-001");
    let (_, spec, _) = proposal(&provider).await;
    assert_eq!(parsed(&spec)["requirements"][1], base["requirements"][2], "REQ-003 stands");
    provider.model.assert_exhausted();

    let logged = "Only operators with export permission may download, and the download is logged.";
    let draft = scenarios(&[AUTHORIZATION]);
    let provider = scripted(&[APART, &draft], requirement(AUTHORIZATION, logged));
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_changes(&resp.stdout, "2 changes: retire REQ-001, change REQ-003");
    let (_, spec, _) = proposal(&provider).await;
    assert_eq!(parsed(&spec)["requirements"][1]["statement"], logged);
    provider.model.assert_exhausted();

    let redraft = r#"{"requirements": [{"subject": "orders.export-permission", "scenarios": [
        {"name": "Deny with a 403 response",
         "given": ["an operator does not have export permission"],
         "when": "the operator requests an order export",
         "then": ["the request is denied with a 403 response and no orders"]}]}]}"#;
    let denied = "A denied request is answered 403 with no orders.";
    let kept = requirement("export.authorization", "The export's authorization is kept.");
    let mut provider = scripted(&[KEPT, redraft], kept);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![criterion("export.authorization.denied", denied)])),
    );
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_changes(&resp.stdout, "2 changes: retire REQ-001, change REQ-003");
    let (_, spec, _) = proposal(&provider).await;
    let changed = &parsed(&spec)["requirements"][1];
    assert_eq!(changed["subject"], base["requirements"][2]["subject"]);
    assert_eq!(changed["statement"], base["requirements"][2]["statement"]);
    let brief = provider.model.seen()[1].messages.join("\n");
    assert!(brief.contains(denied), "the scenario turn is put the criterion: {brief}");
    provider.model.assert_exhausted();
}

// A keep stated under its requirement's own subject is worded apart from
// it, from a prose source or a code source alike. The grouping places it in
// the requirement's class, so the reviewed wording stands.
#[tokio::test]
async fn keep_standing_subject() {
    const KEPT: &str = r#"{"groups": [{"claims": [0, 2], "classes": [[0], [2]]},
        {"claims": [1, 3], "classes": [[1, 3]]}, {"claims": [4], "classes": [[4]]}]}"#;
    let base = parsed(CURRENT_SPEC);
    let keeps = [
        ("intent", "The JSON order export is kept."),
        ("code", "An authorized operator downloads the orders they can see as JSON."),
    ];

    for (source, statement) in keeps {
        let mut provider = holding(&[KEPT], CURRENT_SPEC, CURRENT_DESIGN);
        provider.source.evidence.insert(
            source.to_owned(),
            Ok(evidence(vec![
                retire("orders.export-csv", "Retire CSV order export."),
                requirement("orders.export-json", statement),
            ])),
        );

        let resp = cli_ok(&provider, &argv(&over_current(&[source]))).await;

        assert_changes(&resp.stdout, "1 change: retire REQ-001");
        let (_, spec, _) = proposal(&provider).await;
        assert_eq!(parsed(&spec)["requirements"][0], base["requirements"][1], "{source}");
        provider.model.assert_exhausted();
    }
}

const AUTHORIZATION_APART: &str = r#"{"groups": [{"claims": [0, 2], "classes": [[0], [2]]},
    {"claims": [3], "classes": [[3]]}, {"claims": [1, 4], "classes": [[1], [4]]}]}"#;
const AUTHORIZATION_UNKNOWN: &str = r#"{"requirements": [{"subject": "orders.json-export-authorization",
    "scenarios": [{"name": "Authorization of the export is unchanged",
     "given": ["an operator requests an order export"],
     "when": "the export request is checked for authorization",
     "then": ["[unknown]"]}]}]}"#;
const AUTHORIZATION_FINDING: &str = "`orders.json-export-authorization` (REQ-003): scenario `SCN-002` states no outcome a \
     source evidences; bind a source that states it";

// A source that says only that a behaviour stays marks its claim
// `keep-only`. However the grouping classes the claim beside the standing
// requirement it lands on, the requirement stands word for word and no
// scenario is drafted for it. The same claim unmarked is judged as any
// other: classed apart, it changes the requirement to a statement with no
// outcome, which is refused.
#[tokio::test]
async fn keep_only() {
    const AUTHORIZATION: &str = "orders.json-export-authorization";
    const STAYS: &str = "The authorization of the JSON order export stays as it is.";
    let scripted = |answers: &[&str], claim: Claim| {
        let mut provider = holding(answers, CURRENT_SPEC, CURRENT_DESIGN);
        provider.source.evidence.insert(
            "intent".to_owned(),
            Ok(evidence(vec![retire("orders.export-csv", "Retire CSV order export."), claim])),
        );
        provider
    };
    let base = parsed(CURRENT_SPEC);

    let provider = scripted(&[AUTHORIZATION_APART], kept(AUTHORIZATION, STAYS));
    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_changes(&resp.stdout, "1 change: retire REQ-001");
    let (_, spec, _) = proposal(&provider).await;
    assert_eq!(parsed(&spec)["requirements"][1], base["requirements"][2], "REQ-003 stands");
    provider.model.assert_exhausted();

    let provider =
        scripted(&[AUTHORIZATION_APART, AUTHORIZATION_UNKNOWN], requirement(AUTHORIZATION, STAYS));
    let envelope =
        fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
    assert_message(&envelope, AUTHORIZATION_FINDING);
    assert_eq!(last_change(&provider.storage).await, 0, "nothing is saved");
    provider.model.assert_exhausted();
}

// Beside a keep, a count the sources add is drafted alone. A draft that
// also invents an outcome for the kept requirement is refused for repair,
// and the repaired draft drafts the count alone.
#[tokio::test]
async fn keep_only_beside_addition() {
    const GROUPING: &str = r#"{"groups": [{"claims": [0, 3], "classes": [[0], [3]]},
        {"claims": [4], "classes": [[4]]}, {"claims": [1, 5], "classes": [[1], [5]]},
        {"claims": [2], "classes": [[2]]}]}"#;
    let invented = r#"{"requirements": [
        {"subject": "orders.json-export-authorization", "scenarios": [
            {"name": "Deny a second caller", "given": ["a second operator lacks permission"],
             "when": "that operator requests an order export",
             "then": ["the request is denied"]}]},
        {"subject": "orders.export-count", "scenarios": [
            {"name": "Count the exported orders", "given": ["three orders are exported"],
             "when": "an operator exports the orders", "then": ["the export shows 3"]}]}]}"#;
    let count = scenarios(&["orders.export-count"]);
    let mut provider = holding(&[GROUPING, invented, &count], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![
            retire("orders.export-csv", "Retire CSV order export."),
            kept(
                "orders.json-export-authorization",
                "The authorization of the JSON order export stays as it is.",
            ),
            requirement("orders.export-count", "The number of orders exported is shown."),
        ])),
    );

    let resp = cli_ok(&provider, &argv(&over_current(&["intent"]))).await;

    assert_changes(&resp.stdout, "2 changes: retire REQ-001, add REQ-NEW-1");
    assert!(
        corrections(&provider).contains("`orders.json-export-authorization` is not a requirement"),
        "{}",
        corrections(&provider)
    );
    let (_, spec, _) = proposal(&provider).await;
    let base = parsed(CURRENT_SPEC);
    assert_eq!(parsed(&spec)["requirements"][1], base["requirements"][2], "REQ-003 stands");
    provider.model.assert_exhausted();
}

// A keep lands on no standing requirement, over an amendment or a new
// target, or on a behaviour two standing requirements share.
#[tokio::test]
async fn keep_only_unmatched() {
    let alone = r#"{"groups": [{"claims": [0, 2], "classes": [[0], [2]]},
        {"claims": [3], "classes": [[3]]}, {"claims": [4], "classes": [[4]]},
        {"claims": [1], "classes": [[1]]}]}"#;
    let mut provider = holding(&[alone], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![
            retire("orders.export-csv", "Retire CSV order export."),
            kept("orders.export-audit", "The export audit stays as it is."),
        ])),
    );
    let envelope =
        fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
    assert_message(
        &envelope,
        "`orders.export-audit` from `intent` only keeps a behaviour no standing requirement states",
    );
    provider.model.assert_exhausted();

    let mut provider = Provider::idle();
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![kept("orders.export-audit", "The export audit stays as it is.")])),
    );
    let created = ["emery", "change", &reference("intent"), "--config", CREATED_CONFIG];
    let envelope = fail(&provider, &created, 1, "proposal-unresolved").await;
    assert_message(
        &envelope,
        "`orders.export-audit` from `intent` only keeps a behaviour no standing requirement states",
    );
    provider.model.assert_exhausted();

    let shared =
        String::from_utf8_lossy(CURRENT_SPEC).replace("orders.export-json", "orders.export-csv");
    let mut provider = holding(&[], shared.as_bytes(), CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![kept("orders.export-csv", "The export stays as it is.")])),
    );
    let envelope =
        fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
    assert_message(
        &envelope,
        "`orders.export-csv` from `intent` could revise or withdraw REQ-001, REQ-002",
    );
    provider.model.assert_exhausted();
}

// `keep-only: false` is an ordinary claim, judged as an unmarked one is. A
// marker that is no boolean, or one on another kind, fails the load gate.
#[tokio::test]
async fn keep_only_markers() {
    let stays = requirement(
        "orders.json-export-authorization",
        "The authorization of the JSON order export stays as it is.",
    );
    let mut provider =
        holding(&[AUTHORIZATION_APART, AUTHORIZATION_UNKNOWN], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![
            retire("orders.export-csv", "Retire CSV order export."),
            stays.with_extra(Claim::KEEP_ONLY, false),
        ])),
    );
    let envelope =
        fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
    assert_message(&envelope, AUTHORIZATION_FINDING);
    provider.model.assert_exhausted();

    for (claim, fragment) in [
        (
            requirement("orders.export-json", "The JSON export stays.")
                .with_extra(Claim::KEEP_ONLY, "yes"),
            "claim 0: `requirement` `orders.export-json` `keep-only` is not `true` or `false`",
        ),
        (
            retire("orders.export-csv", "Retire CSV order export.")
                .with_extra(Claim::KEEP_ONLY, true),
            "claim 0: `retire` `orders.export-csv` carries extra `keep-only`",
        ),
    ] {
        let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));
        let envelope = fail(&provider, &argv(&over_current(&["intent"])), 3, "server_error").await;
        assert_message(&envelope, fragment);
        provider.model.assert_exhausted();
    }
}

// A keep beside other claims of its requirement: rank decides between a
// keep and a revision or a withdrawal, either way round, and a tie is a
// conflict, even within one source.
#[tokio::test]
async fn keep_only_authority() {
    const REVISED: &str = "Only operators with export permission may download, and it is logged.";
    let base = parsed(CURRENT_SPEC);
    let ranked = r#"{"groups": [{"claims": [0, 3], "classes": [[0], [3]]},
        {"claims": [4], "classes": [[4]]}, {"claims": [1, 2, 5], "classes": [[1], [2], [5]]}]}"#;
    let keep = || kept("orders.json-export-authorization", "Its authorization stays as it is.");
    let revision = || requirement("orders.export-authorization", REVISED);
    let retired = || retire("orders.export-csv", "Retire CSV order export.");

    let mut provider = holding(&[ranked], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![retired(), keep()])));
    provider.source.evidence.insert("docs".to_owned(), Ok(evidence(vec![revision()])));
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_changes(&resp.stdout, "1 change: retire REQ-001");
    let (_, spec, _) = proposal(&provider).await;
    assert_eq!(parsed(&spec)["requirements"][1], base["requirements"][2], "the keep outranks");
    provider.model.assert_exhausted();

    let draft = scenarios(&["orders.export-authorization"]);
    let mut provider = holding(&[ranked, &draft], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![retired(), revision()])));
    provider.source.evidence.insert("docs".to_owned(), Ok(evidence(vec![keep()])));
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_changes(&resp.stdout, "2 changes: retire REQ-001, change REQ-003");
    let (_, spec, _) = proposal(&provider).await;
    assert_eq!(parsed(&spec)["requirements"][1]["statement"], REVISED, "the revision outranks");
    provider.model.assert_exhausted();

    let tied = r#"{"groups": [{"claims": [2], "classes": [[2]]},
        {"claims": [3], "classes": [[3]]}, {"claims": [0, 1, 4], "classes": [[0], [1], [4]]}]}"#;
    let mut provider = holding(&[tied], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert("docs".to_owned(), Ok(evidence(vec![keep()])));
    provider.source.evidence.insert("wiki".to_owned(), Ok(evidence(vec![revision()])));
    let envelope =
        fail(&provider, &argv(&over_current(&["docs", "wiki"])), 1, "proposal-unresolved").await;
    assert_message(&envelope, "(REQ-003) is in conflict between sources tied at the top rank");
    provider.model.assert_exhausted();

    // a source's withdrawal beside its own keep is no restatement
    let withdrawn = r#"{"groups": [{"claims": [2], "classes": [[2]]},
        {"claims": [0, 1, 3], "classes": [[0], [1], [3]]}, {"claims": [4], "classes": [[4]]}]}"#;
    let mut provider = holding(&[withdrawn], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![
            kept("orders.export-json", "The JSON export stays as it is."),
            retire("orders.export-json", "The JSON export is no longer offered."),
        ])),
    );
    let envelope =
        fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
    assert_message(&envelope, "(REQ-002) is in conflict between sources tied at the top rank");
    provider.model.assert_exhausted();
}

// Keeps join the class the grouping gave their standing requirement, beside
// a claim already there, so nothing changes. A criterion beside a keep
// redrafts the scenarios under the standing statement.
#[tokio::test]
async fn keep_only_beside_class() {
    let base = parsed(CURRENT_SPEC);
    let joined = r#"{"groups": [{"claims": [3], "classes": [[3]]},
        {"claims": [4], "classes": [[4]]}, {"claims": [0, 1, 2, 5], "classes": [[0], [1], [2, 5]]}]}"#;
    let mut provider = holding(&[joined], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![kept("orders.json-export-authorization", "Its authorization stays.")])),
    );
    provider.source.evidence.insert(
        "wiki".to_owned(),
        Ok(evidence(vec![kept("export.permission", "Export permission stays as it is.")])),
    );
    provider.source.evidence.insert(
        "code".to_owned(),
        Ok(evidence(vec![requirement(
            "orders.export-access",
            "Only an operator holding export permission downloads an order export.",
        )])),
    );
    let resp = cli_ok(&provider, &argv(&over_current(&["docs", "wiki", "code"]))).await;
    assert_unchanged(&resp.stdout);
    provider.model.assert_exhausted();

    let redraft = r#"{"requirements": [{"subject": "orders.export-permission", "scenarios": [
        {"name": "Deny with a 403 response",
         "given": ["an operator does not have export permission"],
         "when": "the operator requests an order export",
         "then": ["the request is denied with a 403 response and no orders"]}]}]}"#;
    let denied = "A denied request is answered 403 with no orders.";
    let mut provider = holding(&[AUTHORIZATION_APART, redraft], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![
            retire("orders.export-csv", "Retire CSV order export."),
            kept("export.authorization", "Its authorization stays."),
        ])),
    );
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![criterion("export.authorization.denied", denied)])),
    );
    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    assert_changes(&resp.stdout, "2 changes: retire REQ-001, change REQ-003");
    let (_, spec, _) = proposal(&provider).await;
    let standing = &base["requirements"][2];
    let changed = &parsed(&spec)["requirements"][1];
    assert_eq!(changed["subject"], standing["subject"]);
    assert_eq!(changed["statement"], standing["statement"]);
    assert_eq!(
        changed["scenarios"],
        json!([standing["scenarios"][0], {
            "id": "SCN-002",
            "name": "Deny with a 403 response",
            "given": ["an operator does not have export permission"],
            "when": "the operator requests an order export",
            "then": ["the request is denied with a 403 response and no orders"],
        }]),
        "SCN-001 stands beside the redrafted SCN-002"
    );
    provider.model.assert_exhausted();
}

fn kept(id: &str, statement: &str) -> Claim {
    requirement(id, statement).with_extra(Claim::KEEP_ONLY, true)
}

// Agreement between tied sources cannot resolve which of two standing
// requirements they mean, so even different wording needs no grouping turn.
#[tokio::test]
async fn ambiguous_subject() {
    let shared =
        String::from_utf8_lossy(CURRENT_SPEC).replace("orders.export-json", "orders.export-csv");
    let design = String::from_utf8_lossy(CURRENT_DESIGN).to_string();
    let claims = [
        retire("orders.export-csv", "Retire CSV order export."),
        requirement("orders.export-csv", "An operator can download the orders they can see."),
    ];

    for claim in claims {
        let mut provider = holding(&[], shared.as_bytes(), design.as_bytes());
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![claim])));

        let envelope =
            fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;

        assert_message(
            &envelope,
            "`orders.export-csv` from `intent` could revise or withdraw REQ-001, REQ-002, which \
             share the subject `orders.export-csv`",
        );
        provider.model.assert_exhausted();
    }

    let mut provider = holding(&[], shared.as_bytes(), CURRENT_DESIGN);
    for (source, statement) in [
        ("docs", "An operator can download visible orders."),
        ("wiki", "An operator can download all orders."),
    ] {
        provider.source.evidence.insert(
            source.to_owned(),
            Ok(evidence(vec![requirement("orders.export-csv", statement)])),
        );
    }
    let envelope =
        fail(&provider, &argv(&over_current(&["docs", "wiki"])), 1, "proposal-unresolved").await;
    assert_message(
        &envelope,
        "`orders.export-csv` from `docs`, `orders.export-csv` from `wiki` could revise or \
         withdraw REQ-001, REQ-002, which share the subject `orders.export-csv`",
    );
    provider.model.assert_exhausted();
}

// Everything the sources leave unresolved is named at once — each conflict
// with its competing statements, sources, and ranks, and each scenario no
// source evidences an outcome for — and nothing is saved, while earlier
// changes for this target and another stand.
#[tokio::test]
async fn unresolved_together() {
    let unknown = r#"{"requirements": [{"subject": "orders.export-csv", "scenarios": [
        {"name": "Download with a header row", "when": "the operator downloads the CSV export",
         "then": ["[unknown]"]}]}]}"#;
    let grouping = r#"{"groups":[{"claims":[0,5],"classes":[[0],[5]]},
        {"claims":[1,3,6],"classes":[[1],[3],[6]]},{"claims":[2,4,7],"classes":[[2],[4],[7]]}]}"#;
    let mut provider = holding(&[grouping, unknown], CURRENT_SPEC, CURRENT_DESIGN);
    let (own, other) = (order_request(TARGET), order_request("other"));
    save_change(&provider.storage, &own).await;
    save_change(&provider.storage, &other).await;
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![
            requirement(
                "orders.export-csv",
                "An operator can export orders as CSV with a header row.",
            ),
            requirement("orders.export-json", "JSON export lists every order."),
            requirement("orders.export-permission", "Anyone may export orders."),
        ])),
    );
    provider.source.evidence.insert(
        "wiki".to_owned(),
        Ok(evidence(vec![
            requirement("orders.export-json", "JSON export lists visible orders."),
            requirement("orders.export-permission", "Only administrators may export orders."),
        ])),
    );

    let envelope =
        refuse(&provider, &argv(&over_current(&["docs", "wiki"])), 1, "proposal-unresolved").await;

    assert_message(
        &envelope,
        "`orders.export-json` (REQ-002) is in conflict between sources tied at the top rank: docs \
         (documentation, rank 2, `orders.export-json`): JSON export lists every order. | wiki \
         (documentation, rank 2, `orders.export-json`): JSON export lists visible orders.",
    );
    assert_message(&envelope, "`orders.export-permission` (REQ-003) is in conflict");
    assert_message(
        &envelope,
        "`orders.export-csv` (REQ-001): scenario `SCN-002` states no outcome a source evidences",
    );
    assert!(
        envelope["hint"].as_str().is_some_and(|hint| hint.contains("change a source's `rank`")),
        "{envelope}"
    );
    assert_eq!(last_change(&provider.storage).await, 2, "no change is opened");
    assert_eq!(saved_change(&provider.storage, 1).await["request"], own, "this target's stands");
    assert_eq!(saved_change(&provider.storage, 2).await["request"], other, "another's stands");
    provider.model.assert_exhausted();
}

// Every claim of the run stands above the current specification, so a
// source configured at the lowest rank there is still revises what stands
// rather than tying with it.
#[tokio::test]
async fn lowest_rank_wins() {
    let answer = scenarios(&["orders.export-json"]);
    let mut provider = holding(&[&revising(1), &answer], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![requirement("orders.export-json", "JSON export lists visible orders.")])),
    );
    let path = provider.write_project(
        "lowest.toml",
        format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{}\"\nrank = 4294967295\n\n[target]\nadapter = \
             \"acme:builder@2.1.0\"\nrepository = \".\"\n",
            reference("docs")
        ),
    );

    cli_ok(&provider, &["emery", "change", "--config", &path]).await;

    let (_, spec, _) = proposal(&provider).await;
    assert_eq!(parsed(&spec)["requirements"][1]["statement"], "JSON export lists visible orders.");
    provider.model.assert_exhausted();
}

// A new requirement and a new decision take ids above every id the
// target's history held, not only the base's, so an id a retired record
// held is never given to another.
#[tokio::test]
async fn retired_ids_held() {
    const EARLIER: &str = "c0ffee0000000000000000000000000000000000";
    let grouping = r#"{"groups": [{"claims": [0], "classes": [[0]]}, {"claims": [1], "classes": [[1]]},
        {"claims": [2], "classes": [[2]]}, {"claims": [3], "classes": [[3]]}]}"#;
    let draft = scenarios(&["orders.export-xml"]);
    let decided = r#"{"decisions": [{"title": "XML order export encoding",
        "context": "Clients parse XML exports.", "decision": "Encode XML exports as UTF-8."}]}"#;
    let mut provider = holding(&[grouping, &draft, decided], CURRENT_SPEC, CURRENT_DESIGN);
    provider.vcs.commit_with_parents(".", &entry(HEAD, "the specification"), &[EARLIER]);
    provider.vcs.commit_with_parents(".", &entry(EARLIER, "an earlier specification"), &[]);
    provider.files.checkout_files(
        EARLIER,
        vec![
            ("spec/spec.json".into(), br#"{"requirements": [{"id": "REQ-007"}]}"#.to_vec()),
            ("spec/design.json".into(), br#"{"decisions": [{"id": "ADR-004"}]}"#.to_vec()),
        ],
    );
    provider.source.evidence.insert(
        "intent".to_owned(),
        Ok(evidence(vec![requirement(
            "orders.export-xml",
            "An authorized operator can download their visible orders as XML.",
        )])),
    );
    provider
        .source
        .evidence
        .insert("design-note".to_owned(), Ok(evidence(vec![decision("Encode XML as UTF-8.")])));

    cli_ok(&provider, &argv(&over_current(&["intent", "design-note"]))).await;

    let (_, spec, design) = proposal(&provider).await;
    let (spec, design) = (parsed(&spec), parsed(&design));
    assert_eq!(spec["requirements"][3]["id"], "REQ-008", "above REQ-007, retired since: {spec}");
    assert_eq!(design["decisions"][1]["id"], "ADR-005", "above ADR-004, retired since: {design}");
    assert_eq!(design["decisions"][1]["consequences"], json!([]), "a new decision states none");
    provider.vcs.assert_subsequence(
        &[format!("read . {EARLIER} spec/spec.json"), format!("read . {EARLIER} spec/design.json")],
        "the earlier requirement and decision are read",
    );
    provider.model.assert_exhausted();
}

// --- the target's changes ---

// A run that fails after the target resolves saves nothing and leaves every
// saved change as it stood, this target's and another's, each still
// reviewable: an adapter failure, the model failing after extraction, and a
// run refused before any source is read alike.
#[tokio::test]
async fn independent_changes() {
    let fresh = || async {
        let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
        let requests = [order_request(TARGET), order_request("other")];
        for request in &requests {
            save_change(&provider.storage, request).await;
        }
        provider
            .source
            .evidence
            .insert("docs".to_owned(), Err(bad_gateway!("the adapter exploded")));
        (provider, requests)
    };
    let standing = |provider: Provider, requests: [Value; 2]| async move {
        assert_eq!(last_change(&provider.storage).await, 2, "no change is opened");
        for (number, request) in (1..).zip(&requests) {
            let saved = saved_change(&provider.storage, number).await;
            assert_eq!((&saved["request"], &saved["state"]), (request, &json!("Open")));
        }
        cli_ok(&provider, &["emery", "show", "change", "1", "--config", PROJECT_CONFIG]).await;
    };

    // an adapter failure
    let (provider, requests) = fresh().await;
    refuse(&provider, &argv(&over_current(&["docs"])), 4, "bad_gateway").await;
    standing(provider, requests).await;

    // the model failing after extraction
    let (mut provider, requests) = fresh().await;
    provider.source.evidence.insert(
        "docs".to_owned(),
        Ok(evidence(vec![requirement("orders.export-json", "JSON export lists visible orders.")])),
    );
    let provider = provider.upstream_failing("the model is down");
    refuse(&provider, &argv(&over_current(&["docs"])), 4, "unavailable").await;
    standing(provider, requests).await;

    // refused before any source is read
    let (provider, requests) = fresh().await;
    let mut duplicate = over_current(&["docs"]);
    duplicate.insert(2, reference("docs"));
    fail(&provider, &argv(&duplicate), 1, "bad_request").await;
    standing(provider, requests).await;
}

// A malformed current specification refuses the run before any source is
// read, and a saved change for the target stands.
#[tokio::test]
async fn malformed_current() {
    let stamped = String::from_utf8_lossy(CURRENT_SPEC).replacen('{', "{\n  \"emery\": 12,", 1);
    let provider = holding(&[], stamped.as_bytes(), CURRENT_DESIGN);
    let request = order_request(TARGET);
    save_change(&provider.storage, &request).await;

    fail(&provider, &argv(&over_current(&["docs"])), 1, "spec-malformed").await;

    assert!(provider.source.calls().is_empty(), "no source is read");
    assert_eq!(saved_change(&provider.storage, 1).await["request"], request);
}

#[tokio::test]
async fn missing_ancestor() {
    const ANCESTOR: &str = "c0ffee0000000000000000000000000000000000";
    let provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    provider.vcs.commit_with_parents(".", &entry(HEAD, "the specification"), &[ANCESTOR]);
    let request = order_request(TARGET);
    save_change(&provider.storage, &request).await;
    provider
        .vcs
        .reads
        .script(&format!("{ANCESTOR} spec/spec.json"), Err(Error::NotFound(ANCESTOR.to_owned())));

    let review = ["emery", "show", "change", "1", "--config", PROJECT_CONFIG];
    let envelope = refuse(&provider, &review, 2, "revision-not-found").await;

    assert_message(&envelope, ANCESTOR);
    provider.vcs.assert_exhausted();
    assert_eq!(saved_change(&provider.storage, 1).await["request"], request);
}

// Projects share one backend under their own scope, each saving and
// reviewing its own changes under its own numbers.
#[tokio::test]
async fn multi_project() {
    let backends = Backends::defaults().await;
    let alpha = Provider::scoped(backends.clone(), "alpha", [GREETING_DRAFT]);
    let beta = Provider::scoped(backends, "beta", [GREETING_DRAFT.replace("hello", "howdy")]);

    for provider in [&alpha, &beta] {
        let resp = cli_ok(provider, &["emery", "change", SOURCE, "--config", CREATED_CONFIG]).await;
        assert!(String::from_utf8_lossy(&resp.stdout).starts_with("opened change 1 "));
    }

    let review = ["emery", "show", "change", "1", "--config", CREATED_CONFIG];
    let (alpha_shown, beta_shown) = (cli_ok(&alpha, &review).await, cli_ok(&beta, &review).await);
    let (alpha_shown, beta_shown) =
        (String::from_utf8_lossy(&alpha_shown.stdout), String::from_utf8_lossy(&beta_shown.stdout));
    assert!(alpha_shown.contains("hello") && !alpha_shown.contains("howdy"), "{alpha_shown}");
    assert!(beta_shown.contains("howdy"), "beta reads its own: {beta_shown}");
    alpha.model.assert_exhausted();
    beta.model.assert_exhausted();
}

// --- sources ---

// One adapter named by two sources is gated once, extracted twice.
#[tokio::test]
async fn shared_roots() {
    let adapter = "acme:docs@1.0.0";
    let package = "acme:docs";
    let grouping = baseline_grouping(2);
    let provider = Provider::answering([grouping.as_str(), GREETING_DRAFT]);
    let config = provider.write_project(
        "shared-roots.toml",
        format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{adapter}\"\npath = \"docs\"\n\n\
             [[source]]\nname = \"api\"\nadapter = \"{adapter}\"\npath = \"api\"\n{TARGET_TABLE}"
        ),
    );

    cli_ok(&provider, &["emery", "change", "--config", &config]).await;
    assert_eq!(
        citations(&provider, "REQ-001").await,
        ["docs:greeting.behaviour", "api:greeting.behaviour"],
        "both sources contribute to the one requirement"
    );

    let calls = provider.source.calls();
    assert_eq!(calls.len(), 2, "each source extracts");
    assert!(
        calls.iter().all(|(id, _)| id == package),
        "one adapter identity is gated once: {calls:?}"
    );
    provider.model.assert_exhausted();
}

// Command-line sources layer over the file's: one named as a `[[source]]`
// is, by its package name, takes that entry's place whole, and any other is
// appended after the file's, in argv order.
#[tokio::test]
async fn layered_sources() {
    let grouping = baseline_grouping(3);
    let provider = Provider::answering([grouping.as_str(), GREETING_DRAFT]);
    let config = provider.write_project(
        "layered-sources.toml",
        format!(
            "[[source]]\nadapter = \"acme:docs@1.2.0\"\npath = \"docs\"\nrank = 4\n\n\
             [[source]]\nname = \"api\"\nadapter = \"{}\"\npath = \"api\"\n{TARGET_TABLE}",
            reference("api")
        ),
    );

    cli_ok(
        &provider,
        &[
            "emery",
            "change",
            &reference("docs"),
            "--description",
            &describing("intent", "Ship it."),
            "--config",
            &config,
        ],
    )
    .await;

    let calls = provider.source.calls();
    let by_name: std::collections::BTreeMap<_, _> = calls
        .iter()
        .map(|(id, input)| (input.name.as_str(), (id.as_str(), &input.content)))
        .collect();
    assert_eq!(by_name.len(), 3, "the file's two sources and the appended description");
    let (docs_id, docs_content) = by_name["docs"];
    assert_eq!(docs_id, guest("docs"), "the command-line adapter stands in the file's place");
    assert_eq!(
        *docs_content,
        SourceContent::Workspace(".".into()),
        "the entry's `path` goes with it"
    );
    assert_eq!(
        by_name["api"].0,
        guest("api"),
        "an entry no argument names is read as the file has it"
    );
    assert_eq!(by_name["intent"].1, &SourceContent::Value("Ship it.".into()));
    drop(calls);
    let cited = citations(&provider, "REQ-001").await;
    for source in ["docs:greeting.behaviour", "api:greeting.behaviour", "intent:greeting.behaviour"]
    {
        assert!(cited.iter().any(|cited| cited == source), "every source is cited: {cited:?}");
    }
    provider.model.assert_exhausted();
}

// The rendezvous holds each extract until the other is requested, so an
// engine extracting one source at a time fails naming the one that never
// came.
#[tokio::test]
async fn sources_together() {
    let grouping = baseline_grouping(2);
    let mut provider = Provider::answering([grouping.as_str(), GREETING_DRAFT]);
    provider.source.rendezvous = Some(Rendezvous::from_iter(["docs", "api"]));

    cli_ok(
        &provider,
        &["emery", "change", &reference("docs"), &reference("api"), "--config", CREATED_CONFIG],
    )
    .await;

    assert_eq!(
        citations(&provider, "REQ-001").await,
        ["docs:greeting.behaviour", "api:greeting.behaviour"],
        "both sources contribute, cited in declaration order"
    );
    provider.model.assert_exhausted();
}

// The CWD move is hermetic under nextest's process-per-test isolation.
#[tokio::test]
async fn discovery() {
    let provider = Provider::answering([GREETING_DRAFT]);
    provider.write_project(
        "emery.toml",
        format!("[[source]]\nname = \"docs\"\nadapter = \"acme:docs@1.0.0\"\n{TARGET_TABLE}"),
    );

    cli_ok(&provider, &["emery", "change"]).await;

    assert_eq!(citations(&provider, "REQ-001").await, ["docs:greeting.behaviour"]);
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn description_source() {
    let provider = Provider::answering([GREETING_DRAFT]);

    cli_ok(
        &provider,
        &[
            "emery",
            "change",
            "--description",
            &describing("intent", "Ship it."),
            "--config",
            CREATED_CONFIG,
        ],
    )
    .await;

    assert_eq!(citations(&provider, "REQ-001").await, ["intent:greeting.behaviour"]);
    let calls = provider.source.calls();
    let (id, input) = calls.first().expect("one extract dispatch");
    assert_eq!(*id, guest("intent"), "the adapter dispatches as the guest its reference names");
    assert_eq!(input.name, "intent", "the source is named for the package");
    assert_eq!(input.content, SourceContent::Value("Ship it.".to_string()));
    drop(calls);
    provider.model.assert_exhausted();
}

// The project's sources, which a run naming a source by name selects from
// without replaying the others.
fn named_project(provider: &Provider, intent: &str) {
    provider.write_project(
        "emery.toml",
        format!(
            "[[source]]\nadapter = \"{}\"\ndescription = \"Bootstrap.\"\nrank = 1\n{intent}\n\
             [[source]]\nname = \"docs\"\nadapter = \"{}\"\npath = \"docs\"\n{TARGET_TABLE}",
            reference("intent"),
            reference("api")
        ),
    );
}

// A source named on the command line by its configured name runs alone,
// through that entry's adapter and pin, with the command line's input, for
// the project's target.
#[tokio::test]
async fn source_by_name() {
    for (args, name, guest_name, content) in [
        (
            &["--description", "intent=Retire CSV export."][..],
            "intent",
            "intent",
            SourceContent::Value("Retire CSV export.".into()),
        ),
        (&["docs"][..], "docs", "api", SourceContent::Workspace(".".into())),
    ] {
        let provider = Provider::answering([GREETING_DRAFT]);
        named_project(&provider, "");
        let mut argv = vec!["emery", "change"];
        argv.extend(args);

        cli_ok(&provider, &argv).await;

        let calls = provider.source.calls();
        let [(id, input)] = calls.as_slice() else { panic!("one source runs: {calls:?}") };
        assert_eq!(*id, guest(guest_name), "the configured adapter runs");
        assert_eq!(input.name, name, "under its configured name");
        assert_eq!(input.content, content, "with the command line's input");
        assert!(last_change(&provider.storage).await > 0, "staged for the project target");
        provider.model.assert_exhausted();
    }

    // the entry's pin goes with it, held by the loader
    let provider = Provider::idle();
    named_project(&provider, "digest = \"sha256:9f2c44aa\"\n");
    let envelope = fail(&provider, &["emery", "change", "-d", "intent=x"], 3, "invalid").await;
    assert_message(&envelope, "is not 64 hex characters");
    assert!(provider.source.calls().is_empty(), "a refused pin extracts nothing");
}

// Over `--config`, a source named by name takes the place of the file's
// entry of that name, keeping its adapter, and the file's others still run.
#[tokio::test]
async fn source_name_layered() {
    let grouping = baseline_grouping(2);
    let provider = Provider::answering([grouping.as_str(), GREETING_DRAFT]);
    named_project(&provider, "");

    cli_ok(
        &provider,
        &["emery", "change", "--description", "intent=Ship it.", "--config", "emery.toml"],
    )
    .await;

    let calls = provider.source.calls();
    let by_name: std::collections::BTreeMap<_, _> = calls
        .iter()
        .map(|(id, input)| (input.name.as_str(), (id.as_str(), &input.content)))
        .collect();
    assert_eq!(by_name.len(), 2, "the file's two sources: {calls:?}");
    assert_eq!(
        by_name["intent"],
        (guest("intent").as_str(), &SourceContent::Value("Ship it.".into()))
    );
    assert_eq!(
        by_name["docs"],
        (guest("api").as_str(), &SourceContent::Workspace("./docs".into())),
        "an entry no argument names is read as the file has it"
    );
    drop(calls);
    provider.model.assert_exhausted();
}

// A name no `[[source]]` configures is refused before anything is claimed or
// extracted.
#[tokio::test]
async fn source_name_unconfigured() {
    for args in [&["-d", "notes=Ship it."][..], &["notes"][..]] {
        let provider = Provider::idle();
        named_project(&provider, "");
        let mut argv = vec!["emery", "change"];
        argv.extend(args);

        let envelope = fail(&provider, &argv, 1, "adapter-reference").await;

        assert_eq!(envelope["message"], "`notes` names no configured `[[source]]`");
        assert!(provider.source.calls().is_empty(), "nothing is extracted: {args:?}");
    }
}

#[tokio::test]
async fn source_name_ambiguous() {
    let provider = Provider::idle();
    provider.write_project(
        "emery.toml",
        format!(
            "[[source]]\nadapter = \"acme:intent@1.0.0\"\n\
             [[source]]\nname = \"intent\"\nadapter = \"acme:api@1.0.0\"\n{TARGET_TABLE}"
        ),
    );
    for argv in [
        &["emery", "change", "-d", "intent=Ship it."][..],
        &["emery", "change", "--config=emery.toml", "intent"][..],
    ] {
        let envelope = fail(&provider, argv, 1, "bad_request").await;
        assert_eq!(envelope["message"], "source `intent` appears twice");
        assert!(provider.source.calls().is_empty(), "an ambiguous name extracts nothing");
    }
}

// Over a change file, a name is looked up in that file alone. The project's
// sources resolve no name for it, while its target is still the project's.
#[tokio::test]
async fn source_name_change_file() {
    let change = format!("[[source]]\nname = \"notes\"\nadapter = \"{}\"\n", reference("api"));

    let provider = Provider::idle();
    named_project(&provider, "");
    let config = provider.write_project("changes/notes.toml", &change);
    let envelope = fail(
        &provider,
        &["emery", "change", "-d", "intent=Ship it.", "--config", &config],
        1,
        "adapter-reference",
    )
    .await;
    assert_eq!(envelope["message"], "`intent` names no configured `[[source]]`");
    assert!(provider.source.calls().is_empty(), "the project's `intent` does not run");

    let provider = Provider::answering([GREETING_DRAFT]);
    named_project(&provider, "");
    let config = provider.write_project("changes/notes.toml", &change);
    cli_ok(&provider, &["emery", "change", "-d", "notes=Ship it.", "--config", &config]).await;

    let calls = provider.source.calls();
    let [(id, input)] = calls.as_slice() else { panic!("one source runs: {calls:?}") };
    assert_eq!(*id, guest("api"), "the change file's adapter runs");
    assert_eq!(input.name, "notes");
    assert_eq!(input.content, SourceContent::Value("Ship it.".into()));
    assert!(last_change(&provider.storage).await > 0, "staged for the project target");
    provider.model.assert_exhausted();
}

// --- extraction ---

// Invalid adapter output is an internal error, not the operator's.
#[tokio::test]
async fn extras_missing() {
    let mut provider = Provider::idle();
    let mut bare = requirement("greeting.behaviour", "");
    bare.extras.clear();
    provider.source.evidence.insert("docs".to_string(), Ok(evidence(vec![bare])));

    let envelope = fail(
        &provider,
        &["emery", "change", &reference("docs"), "--config", CREATED_CONFIG],
        3,
        "server_error",
    )
    .await;
    assert_message(
        &envelope,
        "- claim 0: `requirement` `greeting.behaviour` is missing extra `statement`",
    );
}

// The failure reaches the boundary as the adapter put it, alone or beside a
// source that succeeded, and a refusal keeps the adapter's class.
#[tokio::test]
async fn extract_failed() {
    let mut provider = Provider::idle();
    provider
        .source
        .evidence
        .insert("docs".to_string(), Err(bad_gateway!("source `docs`: the adapter exploded")));
    for sources in [vec![reference("docs")], vec![reference("docs"), reference("api")]] {
        let mut args = vec!["emery".to_owned(), "change".to_owned()];
        args.extend(sources);
        args.extend(["--config".to_owned(), CREATED_CONFIG.to_owned()]);
        let envelope = fail(&provider, &argv(&args), 4, "bad_gateway").await;
        assert_message(&envelope, "source `docs`: the adapter exploded");
        assert!(envelope.get("hint").is_none(), "a change run resumes nothing: {envelope}");
    }

    let mut provider = Provider::idle();
    provider
        .source
        .evidence
        .insert("docs".to_string(), Err(bad_request!("source `docs`: the brief is empty")));
    let envelope = fail(
        &provider,
        &["emery", "change", &reference("docs"), "--config", CREATED_CONFIG],
        1,
        "bad_request",
    )
    .await;
    assert_message(&envelope, "source `docs`: the brief is empty");
}

// `docs` hangs forever after both sources arrive, so a run waiting for every
// source would exceed the bound instead of ending on `code`'s refusal.
#[tokio::test]
async fn held_source() {
    let mut provider = Provider::idle();
    provider.source.rendezvous = Some(Rendezvous::from_iter(["docs", "code"]));
    provider.source.held.insert("docs".to_string());
    provider
        .source
        .evidence
        .insert("code".to_string(), Err(bad_request!("source `code`: the brief is empty")));

    let envelope = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        fail(
            &provider,
            &[
                "emery",
                "change",
                &reference("docs"),
                &reference("code"),
                "--config",
                CREATED_CONFIG,
            ],
            1,
            "bad_request",
        ),
    )
    .await
    .expect("the refusal ends the run while `docs` is still pending");

    assert_message(&envelope, "source `code`: the brief is empty");
}

#[tokio::test]
async fn version_too_new() {
    let provider = Provider::idle();
    fail(
        &provider,
        &["emery", "change", "acme:docsv99@1.0.0", "--config", CREATED_CONFIG],
        1,
        "unsupported-version",
    )
    .await;
}

// --- drafting ---

// A scenario draft is held to the requirements listed and returned for
// repair; one the model never repairs is refused, nothing staged.
#[tokio::test]
async fn invalid_draft() {
    let restated = r#"{"requirements": [{"subject": "greeting.behaviour", "scenarios": [
        {"name": "Greet", "when": "get /greeting returns the static string 'hello'",
         "then": ["hello"]}]}]}"#;
    let named = r#"{"requirements": [{"subject": "greeting.behaviour", "scenarios": [
        {"name": "Greet", "when": "the greeting is requested over Kafka", "then": ["hello"]}]}]}"#;
    for (bad, fragment) in [
        (r#"{"requirements": []}"#, "requirement `greeting.behaviour` is not drafted"),
        (restated, "scenario `when` restates the requirement"),
        (named, "names the technology `kafka`"),
    ] {
        let provider = Provider::answering([bad, bad, bad, bad]);
        let resp = cli(&provider, &["emery", "change", SOURCE, "--config", CREATED_CONFIG]).await;
        assert_ne!(resp.exit, 0, "{bad}");
        let stderr = String::from_utf8_lossy(&resp.stderr);
        assert!(stderr.contains(fragment), "expected `{fragment}`: {stderr}");
        assert_eq!(last_change(&provider.storage).await, 0, "nothing is staged");
    }

    let provider = Provider::answering([r#"{"requirements": []}"#, GREETING_DRAFT]);
    cli_ok(&provider, &["emery", "change", SOURCE, "--config", CREATED_CONFIG]).await;
    assert_eq!(String::from_utf8_lossy(&proposal(&provider).await.1), GREETING_SPEC, "repaired");
}

// A decision draft names only standing decisions it may revise, and a new
// one states what a new decision needs.
#[tokio::test]
async fn invalid_decision() {
    for (bad, fragment) in [
        (
            r#"{"decisions": [{"id": "ADR-009", "decision": "Serve XML."}]}"#,
            "`ADR-009` is not a standing decision",
        ),
        (
            r#"{"decisions": [{"decision": "Serve XML."}]}"#,
            "new decision 0 needs a `title` and a `context`",
        ),
    ] {
        let mut provider = holding(&[bad, bad, bad, bad], CURRENT_SPEC, CURRENT_DESIGN);
        provider.source.evidence.insert(
            "intent".to_owned(),
            Ok(evidence(vec![
                retire("orders.export-csv", "Retire CSV order export."),
                decision("Serve XML."),
            ])),
        );
        let resp = cli(&provider, &argv(&over_current(&["intent"]))).await;
        assert_ne!(resp.exit, 0, "{bad}");
        let stderr = String::from_utf8_lossy(&resp.stderr);
        assert!(stderr.contains(fragment), "expected `{fragment}`: {stderr}");
    }
}

// Every correction the model was handed for an answer a check refused.
fn corrections(provider: &Provider) -> String {
    let refused = provider.model.exchanges().into_iter().filter(|x| x.tool == "check");
    refused.filter_map(|x| x.outcome.err()).collect::<Vec<_>>().join("\n")
}

// A contract answer places each claim once, and a new contract names and
// describes it on every claim; an answer that breaks either is returned
// for repair.
#[tokio::test]
async fn invalid_contract() {
    let documents = [CURRENT_SPEC, CURRENT_DESIGN, EXPORT_CONTRACTS.as_bytes()];
    let schema =
        || contract("orders.export-response", RESPONSE_SCHEMA, json!(["orders.export-json"]));
    let named = |claim: usize| {
        json!({"claim": claim, "name": "Order export response",
               "description": "The JSON response the client requires."})
    };
    let answer = |claims: Value| json!({"contracts": [{"claims": claims}]}).to_string();
    let scripted = |answers: &[&str]| {
        let mut provider = holding_contracts(answers, documents);
        for source in ["docs", "wiki"] {
            provider.source.evidence.insert(source.to_owned(), Ok(evidence(vec![schema()])));
        }
        provider
    };
    let unnamed = answer(json!([named(0), {"claim": 1, "name": "Order export response"}]));
    let twice = answer(json!([named(0), named(0)]));
    let missing = answer(json!([named(0)]));
    let mut reworded = named(1);
    reworded["name"] = json!("Order export reply");
    let reworded = answer(json!([named(0), reworded]));
    for (bad, fragment) in [
        (
            &reworded,
            "new contract 0: contract claims 0 and 1 are of one rank but named or described \
             differently",
        ),
        (&unnamed, "new contract 0: contract claim 1 needs a `name` and a `description`"),
        (&twice, "new contract 0: contract claim 0 is unknown or already placed"),
        (&missing, "contract claim 1 was not matched"),
    ] {
        let provider = scripted(&[bad, bad, bad, bad]);
        let resp = cli(&provider, &argv(&over_current(&["docs", "wiki"]))).await;
        assert_ne!(resp.exit, 0, "{bad}");
        let corrections = corrections(&provider);
        assert!(corrections.contains(fragment), "expected `{fragment}`: {corrections}");
        assert_eq!(last_change(&provider.storage).await, 0, "nothing is staged");
    }

    // a repaired answer stages the contract
    let repaired = answer(json!([named(0), named(1)]));
    let provider = scripted(&[&unnamed, &repaired]);
    let resp = cli_ok(&provider, &argv(&over_current(&["docs", "wiki"]))).await;
    assert_changes(&resp.stdout, "1 change: add CON-NEW-1");
    let corrections = corrections(&provider);
    assert!(corrections.contains("contract claim 1 needs a `name`"), "{corrections}");
    provider.model.assert_exhausted();
}

// --- what the target holds ---

// A `spec/` of the operator's own, holding no specification, is no target to start
// from: refused `spec-ambiguous`, nothing written.
#[tokio::test]
async fn spec_occupied() {
    let provider = Provider::idle();
    provider.files.holds_bytes(REVISION, &format!("{SPECIFICATION}/openapi.yaml"), b"");

    let envelope = fail(
        &provider,
        &["emery", "change", SOURCE, "--config", PROJECT_CONFIG],
        1,
        "spec-ambiguous",
    )
    .await;

    assert_message(&envelope, "holds `openapi.yaml` and no system specification");
    assert!(provider.files.writes().is_empty(), "nothing is written");
}

// --- config file ---

// The list is checked whole before a single adapter loads.
#[tokio::test]
#[expect(clippy::too_many_lines, reason = "one table-driven refusal per config gate")]
async fn config_file() {
    struct Case<'a> {
        path: &'a str,
        body: &'a str,
        exit: u8,
        code: &'a str,
        fragment: &'a str,
    }
    let cases = [
        Case {
            path: "emery.toml",
            body: "not toml [",
            exit: 1,
            code: "bad_request",
            fragment: "TOML parse error",
        },
        Case {
            path: "emery.toml",
            body: "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\nbranch = \
             \"main\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "unknown field `branch`",
        },
        Case {
            path: "emery.toml",
            body: "",
            exit: 1,
            code: "change-source-required",
            fragment: "",
        },
        Case {
            path: "emery.toml",
            body: "[sources.docs]\nadapter = \"emery:documentation@1.2.0\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "unknown field `sources`",
        },
        Case {
            path: "emery.toml",
            body: "[[source]]\nname = \"intent\"\nadapter = \"emery:intent@1.0.0\"\nvalue = \"text\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "unknown field `value`",
        },
        Case {
            path: "emery.toml",
            body: "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\npath = \
             \"docs\"\ndescription = \"text\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "both `path` and `description`",
        },
        Case {
            path: "emery.toml",
            body: "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\n\n\
             [[source]]\nname = \"docs\"\nadapter = \"emery:intent@1.0.0\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "appears twice",
        },
        Case {
            path: "emery.toml",
            body: "[[source]]\nname = \"Docs\"\nadapter = \"emery:documentation@1.2.0\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "is not a kebab-case name",
        },
        Case {
            path: "emery.toml",
            body: "[[source]]\nname = \"local\"\nadapter = \"acme:source@1.0.0\"\n\
             digest = \"sha256:9f2c44aa\"\n",
            exit: 3,
            code: "invalid",
            fragment: "is not 64 hex characters",
        },
        Case {
            path: "emery.toml",
            body: "[[source]]\nname = \"upstream\"\nadapter = \"emery:documentation@1.2.0\"\ngit = \
             \"https://github.com/acme/api@v2\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "unknown field `git`",
        },
        Case {
            path: "emery.toml",
            body: "[[source]]\nname = \"upstream\"\nadapter = \"emery:documentation@1.2.0\"\nurl = \
             \"https://example.com/openapi.yaml\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "unknown field `url`",
        },
        Case {
            path: "emery.toml",
            body: "[[source]]\nname = \"ledger\"\nadapter = \"acme:ledger@2.1.0\"\nregistry = \
             \"registry.acme.io\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "unknown field `registry`",
        },
        Case {
            path: "nested/deep/emery.toml",
            body: "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\npath = \
             \"../../../outside\"\n",
            exit: 1,
            code: "bad_request",
            fragment: "../../../outside",
        },
    ];
    for case in cases {
        let provider = Provider::idle();
        // a target, so each refusal is the source's to name
        let body = if case.body.is_empty() {
            String::new()
        } else {
            format!("{}{TARGET_TABLE}", case.body)
        };
        let config = provider.write_project(case.path, body);
        let argv = ["emery", "change", "--config", &config];
        let envelope = fail(&provider, &argv, case.exit, case.code).await;
        if !case.fragment.is_empty() {
            assert_message(&envelope, case.fragment);
        }
        assert!(
            provider.source.calls().is_empty(),
            "a refused list extracts nothing: {}",
            case.body
        );
    }

    let provider = Provider::idle();
    fail(&provider, &["emery", "change", "--config", "nonexistent/emery.toml"], 3, "server_error")
        .await;

    for path in ["/nonexistent/emery.toml", "../emery.toml"] {
        fail(&provider, &["emery", "change", "--config", path], 1, "bad_request").await;
    }
}

// The retired publisher's `[roadmap]` table is an unknown key of the file:
// authoring, review, and build each name it, change nothing, and leave the
// file as the operator wrote it. Without it, the same file stands.
#[tokio::test]
async fn roadmap_table() {
    let provider = Provider::idle();
    let body = format!("[roadmap]\nrepository = \"acme/shop\"\nproject = 1\n{TARGET_TABLE}");
    let config = provider.write_project("emery.toml", &body);
    for argv in [
        &["emery", "change", "--config", &config][..],
        &["emery", "show", "change", "1", "--config", &config][..],
        &["emery", "build", "--change", "1", "--proposal", "p", "--config", &config][..],
    ] {
        let envelope = fail(&provider, argv, 1, "bad_request").await;
        assert_message(&envelope, "unknown field `roadmap`");
    }
    assert_eq!(provider.read_project(&config), body.as_bytes());
    assert!(provider.source.calls().is_empty(), "{:?}", provider.source.calls());
    assert!(provider.target.calls().is_empty(), "{:?}", provider.target.calls());
    assert!(provider.vcs.calls().is_empty(), "{:?}", provider.vcs.calls());
    assert!(provider.model.seen().is_empty(), "{:?}", provider.model.seen());

    provider.write_project(&config, TARGET_TABLE);
    fail(&provider, &["emery", "show", "change", "1", "--config", &config], 2, "not_found").await;
}

// Each malformed `[plan]` table is named before any adapter loads. A change
// file naming no `[plan]` reviews under the project's, and one naming its
// own under that table whole. Only review looks for the project's plan, so
// a change file naming its own target and store reads its change while the
// project file is malformed, and reviews it while a project table other
// than `[plan]` is.
#[tokio::test]
async fn plan_table() {
    for (plan, fragment) in [
        ("budget = 0\n", "budget = 0"),
        ("budget = -1\n", "budget = -1"),
        ("budget = 1.5\n", "budget = 1.5"),
        ("order = [\"orders\"]\n", "missing field `budget`"),
        ("budget = 2\nsize = 3\n", "unknown field `size`"),
        (
            "budget = 2\norder = [\"Orders\"]\n",
            "`order` entry `Orders` is not a lowercase kebab-case stem",
        ),
        ("budget = 2\norder = [\"orders.export\"]\n", "`order` entry `orders.export`"),
    ] {
        let provider = Provider::idle();
        let config = provider.write_project(
            "emery.toml",
            format!("[[source]]\nadapter = \"{SOURCE}\"\n{TARGET_TABLE}\n[plan]\n{plan}"),
        );
        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 1, "bad_request").await;
        assert_message(&envelope, fragment);
        assert!(provider.source.calls().is_empty(), "{plan}");
        assert!(provider.model.seen().is_empty(), "{plan}");
    }

    // the order-export change edits two requirements
    let provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    let request = request_between(
        TARGET,
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    );
    let id = save_change(&provider.storage, &request).await.to_string();
    let target = "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n";
    provider.write_project("emery.toml", format!("{target}\n[plan]\nbudget = 1\n"));
    let inherited = provider.write_project("changes.toml", "[change]\nstore = \"local\"\n");
    let own = provider.write_project("own.toml", "[plan]\nbudget = 2\n");
    for (config, count) in [(&inherited, Some(2)), (&own, None)] {
        let argv = ["emery", "--format", "json", "show", "change", &id, "--config", config];
        let document = &parsed(&cli_ok(&provider, &argv).await.stdout)["document"];
        let milestones = document.get("milestones").and_then(Value::as_array).map(Vec::len);
        assert_eq!(milestones, count, "{config}: {document}");
    }

    let whole =
        provider.write_project("whole.toml", format!("{target}\n[change]\nstore = \"local\"\n"));
    let review = ["emery", "--format", "json", "show", "change", &id, "--config", &whole];
    for (project, count) in [
        ("[roadmap]\nrepository = \"acme/shop\"\n", None),
        ("[roadmap]\nrepository = \"acme/shop\"\n\n[plan]\nbudget = 1\n", Some(2)),
    ] {
        provider.write_project("emery.toml", project);
        let document = &parsed(&cli_ok(&provider, &review).await.stdout)["document"];
        let milestones = document.get("milestones").and_then(Value::as_array).map(Vec::len);
        assert_eq!(milestones, count, "{project}: {document}");
    }
    provider.write_project("emery.toml", "[plan]\nbudget = 0\n");
    let argv = ["emery", "show", "change", &id, "--config", &whole];
    let envelope = fail(&provider, &argv, 1, "bad_request").await;
    assert_message(&envelope, "emery.toml: `[plan]`: ");

    provider.write_project("emery.toml", "not toml [");
    cli_ok(&provider, &["emery", "change", &id, "--config", &whole]).await;
}

// A file's `adapter` is an exact package reference, refused at the field
// otherwise: no path, no bare name, no unversioned or unnamespaced package.
#[tokio::test]
async fn config_reference() {
    let cases: &[(&str, &str)] = &[
        ("./source.wasm", "adapter `./source.wasm` names no version"),
        ("/tmp/source.wasm", "adapter `/tmp/source.wasm` names no version"),
        ("documentation", "adapter `documentation` names no version"),
        ("documentation@1.2.0", "adapter `documentation@1.2.0` names no namespace"),
        ("emery:documentation", "adapter `emery:documentation` names no version"),
        (
            "emery:documentation@latest",
            "adapter `emery:documentation@latest` has an invalid version `latest`",
        ),
    ];
    for (adapter, fragment) in cases {
        let provider = Provider::idle();
        let config = provider.write_project(
            "emery.toml",
            format!("[[source]]\nname = \"docs\"\nadapter = \"{adapter}\"\n"),
        );
        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 1, "bad_request").await;
        assert_message(&envelope, fragment);
        assert!(
            provider.source.calls().is_empty(),
            "a refused reference extracts nothing: {adapter}"
        );
    }
}

// A file's `rank` is a positive integer, refused at the field otherwise.
#[tokio::test]
async fn config_rank() {
    let cases: &[(&str, &str)] = &[
        ("0", "invalid value: integer `0`, expected a nonzero u32"),
        ("-1", "invalid value: integer `-1`, expected a nonzero u32"),
        ("1.5", "invalid type: floating point `1.5`, expected a nonzero u32"),
        ("\"high\"", "invalid type: string \"high\", expected a nonzero u32"),
    ];
    for (rank, fragment) in cases {
        let provider = Provider::idle();
        let config = provider.write_project(
            "emery.toml",
            format!(
                "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\nrank = {rank}\n"
            ),
        );
        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 1, "bad_request").await;
        assert_message(&envelope, fragment);
        assert!(provider.source.calls().is_empty(), "a refused rank extracts nothing: {rank}");
    }
}

// A file's `scope` is `delta` or `whole`, `delta` when omitted, refused at
// the field otherwise. This run reads nothing of it, so acceptance is the
// one observable here: a stated or omitted scope runs as before. What a
// source read whole retires is `whole_scope`'s.
#[tokio::test]
async fn config_scope() {
    for scope in ["scope = \"delta\"\n", "scope = \"whole\"\n", ""] {
        let provider = Provider::answering([GREETING_DRAFT]);
        let config = provider.write_project(
            "emery.toml",
            format!(
                "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\n{scope}{TARGET_TABLE}"
            ),
        );
        cli_ok(&provider, &["emery", "change", "--config", &config]).await;
        provider.model.assert_exhausted();
    }

    let cases: &[(&str, &str)] = &[
        ("\"partial\"", "unknown variant `partial`, expected `delta` or `whole`"),
        ("1", "wanted string or table"),
    ];
    for (scope, fragment) in cases {
        let provider = Provider::idle();
        let config = provider.write_project(
            "emery.toml",
            format!(
                "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\nscope = \
                 {scope}\n"
            ),
        );
        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 1, "bad_request").await;
        assert_message(&envelope, fragment);
        assert!(provider.source.calls().is_empty(), "a refused scope extracts nothing: {scope}");
    }
}

// Path anchoring, inline descriptions, and declaration order, all observed on
// the `SourceInput` the adapter receives.
#[tokio::test]
async fn source_paths() {
    let provider = Provider::answering([baseline_grouping(3).as_str(), GREETING_DRAFT]);
    provider.write_project("nested/placeholder", "");
    provider.write_project("docs/placeholder", "");
    let config = provider.write_project(
        "emery.toml",
        format!(
            "[[source]]\nname = \"zulu\"\nadapter = \"emery:documentation@1.2.0\"\npath = \
             \"nested/../docs\"\n\n\
             [[source]]\nname = \"intent\"\nadapter = \"emery:intent@1.0.0\"\ndescription = \
             \"Ship it.\"\n\n\
             [[source]]\nname = \"alpha\"\nadapter = \"acme:local@1.0.0\"\npath = \"./docs\"\n\
             {TARGET_TABLE}"
        ),
    );

    cli_ok(&provider, &["emery", "change", "--config", &config]).await;

    let calls = provider.source.calls();
    let names: std::collections::BTreeSet<_> =
        calls.iter().map(|(_, input)| input.name.as_str()).collect();
    assert_eq!(
        names,
        std::collections::BTreeSet::from(["alpha", "intent", "zulu"]),
        "every entry extracted"
    );
    drop(calls);
    let cited = citations(&provider, "REQ-001").await;
    for source in ["zulu", "intent", "alpha"] {
        assert!(
            cited.contains(&format!("{source}:greeting.behaviour")),
            "each config entry contributes: {cited:?}"
        );
    }
    let calls = provider.source.calls();
    for name in ["zulu", "alpha"] {
        let (_, input) = calls.iter().find(|(_, input)| input.name == name).expect("dispatched");
        let SourceContent::Workspace(root) = &input.content else {
            panic!("a path source lends a workspace");
        };
        assert!(
            !std::path::Path::new(root).is_absolute(),
            "the lend must stay `.`-relative for the guest preopen: {root}"
        );
        assert!(
            root.ends_with("docs") && !root.contains(".."),
            "`.` and `..` fold away lexically against the file's directory: {root}"
        );
    }
    let (_, input) = calls.iter().find(|(_, input)| input.name == "intent").expect("dispatched");
    assert_eq!(
        input.content,
        SourceContent::Value("Ship it.".to_string()),
        "a file `description` entry supplies inline text"
    );
    drop(calls);
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn name_defaulted() {
    let provider = Provider::answering([baseline_grouping(3).as_str(), GREETING_DRAFT]);
    let config = provider.write_project(
        "emery.toml",
        format!(
            "[[source]]\nadapter = \"emery:documentation@1.2.0\"\n\n             [[source]]\nadapter = \"emery:demo@1.2.0\"\n\n             [[source]]\nadapter = \"{SOURCE}\"\n{TARGET_TABLE}",
        ),
    );

    cli_ok(&provider, &["emery", "change", "--config", &config]).await;

    assert_eq!(
        citations(&provider, "REQ-001").await,
        [
            "documentation:greeting.behaviour",
            "demo:greeting.behaviour",
            "source:greeting.behaviour"
        ],
        "each entry is named for its adapter's package"
    );
    provider.model.assert_exhausted();
}

// --- repository sources ---

mod repository {
    use super::*;

    const URL: &str = "https://example.com/acme/shop.git";
    const CLONE: &str = "./.emery/vcs/repos/f4c82940a714c3c5";
    const CHECKOUT: &str = "./.emery/vcs/reads/source-upstream.1";

    fn upstream(provider: &Provider, body: &str) -> String {
        provider.write_project(
            "emery.toml",
            format!(
                "[[source]]\nname = \"upstream\"\nadapter = \"emery:documentation@1.2.0\"\n\
                 repository = \"{URL}\"\n{body}{TARGET_TABLE}"
            ),
        )
    }

    #[tokio::test]
    async fn repository_source() {
        let provider = Provider::answering([GREETING_DRAFT]);
        let config = upstream(&provider, "revision = \"v1.2.0\"\npath = \"docs/api\"\n");

        let resp = cli_ok(&provider, &["emery", "change", "--config", &config]).await;

        let stdout = String::from_utf8_lossy(&resp.stdout);
        assert!(
            stdout.contains(&format!("\n  upstream read from {URL} at v1.2.0: v1.2.0-commit\n")),
            "{stdout}"
        );
        provider.vcs.assert_subsequence(
            &[
                format!("clone {URL} {CLONE}"),
                format!("resolve {CLONE} v1.2.0"),
                format!("add {CLONE} {CHECKOUT} v1.2.0-commit"),
                format!("remove {CHECKOUT}"),
            ],
            "repository source lifecycle",
        );
        let calls = provider.source.calls();
        let (_, input) = calls.first().expect("one extract dispatch");
        assert_eq!(input.name, "upstream");
        assert_eq!(
            input.content,
            SourceContent::Workspace(format!("{CHECKOUT}/docs/api")),
            "the lend is the path within the working copy"
        );
        assert_eq!(calls.len(), 1, "the adapter loads before the repository is touched");
        drop(calls);
        provider.model.assert_exhausted();

        let provider = Provider::answering([GREETING_DRAFT]);
        let config = upstream(&provider, "revision = \"main\"\n");
        provider.vcs.clones.script(CLONE, Err(Error::Exists(CLONE.to_owned())));
        let resp =
            cli_ok(&provider, &["emery", "--format", "json", "change", "--config", &config]).await;
        let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
        assert_eq!(
            envelope["repositories"],
            serde_json::json!([
                {"source": "upstream", "repository": URL, "revision": "main", "commit": "main-commit"}
            ]),
            "{envelope}"
        );
        provider.vcs.assert_subsequence(
            &[format!("clone {URL} {CLONE}"), format!("fetch {CLONE} origin")],
            "found, so fetched",
        );
        let calls = provider.source.calls();
        assert_eq!(calls[0].1.content, SourceContent::Workspace(CHECKOUT.to_owned()));
        drop(calls);
        provider.model.assert_exhausted();
    }

    // A copy another run holds stands where the read of what is current and
    // the repository source would each claim first. The run reads beside
    // each, leaves each as it stood, and saves what it saves with none there.
    #[tokio::test]
    async fn read_beside_left() {
        const LEFT: [&str; 2] = [REVISION, CHECKOUT];
        let alone = Provider::answering([GREETING_DRAFT]);
        let config = upstream(&alone, "revision = \"main\"\n");
        cli_ok(&alone, &["emery", "change", "--config", &config]).await;

        let provider = Provider::answering([GREETING_DRAFT]);
        let config = upstream(&provider, "revision = \"main\"\n");
        for left in LEFT {
            provider.write_project(&format!("{left}/notes.md"), "another run's copy\n");
        }

        cli_ok(&provider, &["emery", "change", "--config", &config]).await;

        assert_eq!(
            saved_change(&provider.storage, 1).await["request"],
            saved_change(&alone.storage, 1).await["request"],
        );
        let calls = provider.vcs.calls();
        for (left, beside) in LEFT.iter().zip(["revision.2", "source-upstream.2"]) {
            let beside = format!("./.emery/vcs/reads/{beside}");
            assert!(calls.iter().any(|call| call.contains(&format!(" {beside} "))), "{calls:?}");
            assert!(calls.contains(&format!("remove {beside}")), "{calls:?}");
            assert!(!calls.iter().any(|call| call.contains(left)), "{left} untouched: {calls:?}");
            assert_eq!(provider.files.read_at(left, "notes.md"), b"another run's copy\n");
        }
        assert_eq!(
            provider.source.calls()[0].1.content,
            SourceContent::Workspace("./.emery/vcs/reads/source-upstream.2".to_owned())
        );
        provider.model.assert_exhausted();
    }

    fn shared_clone(provider: &Provider) -> String {
        provider.write_project(
            "emery.toml",
            format!(
                "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\n\
                 repository = \"https://example.com/acme/shop.git\"\nrevision = \"main\"\n\n\
                 [[source]]\nname = \"api\"\nadapter = \"emery:documentation@1.2.0\"\n\
                 repository = \"HTTPS://Example.com/acme/shop/\"\nrevision = \"v2\"\npath = \
                 \"api\"\n{TARGET_TABLE}"
            ),
        )
    }

    #[tokio::test]
    async fn repo_shared_clone() {
        let provider = Provider::answering([baseline_grouping(2).as_str(), GREETING_DRAFT]);
        let config = shared_clone(&provider);

        cli_ok(&provider, &["emery", "change", "--config", &config]).await;

        provider.vcs.assert_subsequence(
            &[
                format!("clone {URL} {CLONE}"),
                format!("resolve {CLONE} main"),
                format!("add {CLONE} ./.emery/vcs/reads/source-docs.1 main-commit"),
                format!("resolve {CLONE} v2"),
                format!("add {CLONE} ./.emery/vcs/reads/source-api.1 v2-commit"),
                "remove ./.emery/vcs/reads/source-docs.1".to_owned(),
                "remove ./.emery/vcs/reads/source-api.1".to_owned(),
            ],
            "shared clone",
        );
        let roots: std::collections::BTreeSet<String> = provider
            .source
            .calls()
            .into_iter()
            .map(|(_, input)| match input.content {
                SourceContent::Workspace(ref root) => root.clone(),
                SourceContent::Value(ref text) => text.clone(),
            })
            .collect();
        assert_eq!(
            roots,
            std::collections::BTreeSet::from([
                "./.emery/vcs/reads/source-docs.1".to_owned(),
                "./.emery/vcs/reads/source-api.1/api".to_owned(),
            ]),
            "each source reads in its own working copy"
        );
        provider.model.assert_exhausted();
    }

    #[tokio::test]
    async fn repo_copies_locked() {
        const DOCS: &str = "./.emery/vcs/reads/source-docs.1";
        const API: &str = "./.emery/vcs/reads/source-api.1";
        let provider = Provider::idle();
        let config = shared_clone(&provider);
        provider.vcs.removes.script(DOCS, Err(Error::Other("docs locked".to_owned())));
        provider.vcs.removes.script(API, Err(Error::Other("api locked".to_owned())));

        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 3, "server_error").await;

        assert_message(&envelope, "docs locked");
        provider.vcs.assert_subsequence(
            &[format!("remove {DOCS}"), format!("remove {API}")],
            "both removals attempted in declaration order",
        );
        provider.vcs.assert_exhausted();
    }

    #[tokio::test]
    async fn repo_extract_error() {
        let mut provider = Provider::idle();
        let config = upstream(&provider, "revision = \"main\"\n");
        provider
            .source
            .evidence
            .insert("upstream".to_string(), Err(bad_gateway!("the adapter exploded")));

        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 4, "bad_gateway").await;

        assert_message(&envelope, "the adapter exploded");
        provider.vcs.assert_subsequence(
            &[
                format!("clone {URL} {CLONE}"),
                format!("resolve {CLONE} main"),
                format!("add {CLONE} {CHECKOUT} main-commit"),
                format!("remove {CHECKOUT}"),
            ],
            "extract error cleanup",
        );
        assert!(!provider.files.stands(CHECKOUT), "the claimed copy is removed");
        provider.vcs.assert_exhausted();
    }

    // A source whose revision is missing ends the run, and the copy claimed
    // for the source before it goes.
    #[tokio::test]
    async fn repo_claim_error() {
        const DOCS: &str = "./.emery/vcs/reads/source-docs.1";
        let provider = Provider::idle();
        let config = provider.write_project(
            "emery.toml",
            format!(
                "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\n\
                 repository = \"{URL}\"\nrevision = \"main\"\n\n\
                 [[source]]\nname = \"api\"\nadapter = \"emery:documentation@1.2.0\"\n\
                 repository = \"{URL}\"\nrevision = \"v9\"\n{TARGET_TABLE}"
            ),
        );
        provider.vcs.resolves.script(CLONE, Ok("main-commit".to_owned()));
        provider.vcs.resolves.script(CLONE, Err(Error::NotFound("v9".to_owned())));

        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 2, "revision-not-found")
                .await;

        assert_message(&envelope, &format!("repository `{URL}` has no `v9`"));
        provider.vcs.assert_subsequence(
            &[format!("add {CLONE} {DOCS} main-commit"), format!("remove {DOCS}")],
            "the copy claimed first is removed",
        );
        assert!(!provider.files.stands(DOCS), "no copy is left");
        assert!(provider.source.calls().is_empty(), "no source is asked");
        provider.vcs.assert_exhausted();
    }

    #[tokio::test]
    async fn repo_missing_revision() {
        let provider = Provider::idle();
        let config = upstream(&provider, "revision = \"v9\"\n");

        provider.vcs.resolves.script(CLONE, Err(Error::NotFound("v9".to_owned())));
        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 2, "revision-not-found")
                .await;
        assert_message(&envelope, &format!("repository `{URL}` has no `v9`"));
        assert!(
            envelope["hint"].as_str().is_some_and(|hint| hint.contains("`revision`")),
            "{envelope}"
        );
        assert!(provider.source.calls().is_empty(), "no source is asked");

        provider.vcs.clones.script(CLONE, Err(Error::Access("authentication failed".to_owned())));
        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 4, "bad_gateway").await;
        assert_message(&envelope, &format!("repository `{URL}`: authentication failed"));
        provider.vcs.assert_exhausted();
    }

    #[tokio::test]
    async fn repository_config() {
        let cases: &[(&str, &str)] = &[
            (
                "[[source]]\nname = \"upstream\"\nadapter = \"emery:documentation@1.2.0\"\n\
                 repository = \"https://example.com/acme/shop.git\"\n",
                "source `upstream` sets `repository` without `revision`",
            ),
            (
                "[[source]]\nname = \"upstream\"\nadapter = \"emery:documentation@1.2.0\"\n\
                 revision = \"main\"\n",
                "source `upstream` sets `revision` without `repository`",
            ),
            (
                "[[source]]\nname = \"upstream\"\nadapter = \"emery:intent@1.0.0\"\n\
                 repository = \"https://example.com/acme/shop.git\"\nrevision = \"main\"\n\
                 description = \"Ship it.\"\n",
                "source `upstream` sets both `repository` and `description`",
            ),
            (
                "[[source]]\nname = \"upstream\"\nadapter = \"emery:documentation@1.2.0\"\n\
                 repository = \"https://example.com/acme/shop.git\"\nrevision = \"main\"\n\
                 path = \"../sibling\"\n",
                "source `upstream`: path `../sibling` must lie within the repository",
            ),
        ];
        for (body, fragment) in cases {
            let provider = Provider::idle();
            let config = provider.write_project("emery.toml", body);
            let envelope =
                fail(&provider, &["emery", "change", "--config", &config], 1, "bad_request").await;
            assert_message(&envelope, fragment);
            assert!(provider.source.calls().is_empty(), "a refused list extracts nothing: {body}");
            assert!(provider.vcs.calls().is_empty(), "nothing is asked of version control");
        }
    }
}

mod reference {
    use super::*;

    #[tokio::test]
    async fn exact_ref() {
        let provider = Provider::answering([GREETING_DRAFT]);

        cli_ok(&provider, &["emery", "change", "emery:demo@1.2.0", "--config", CREATED_CONFIG])
            .await;

        let calls = provider.source.calls();
        let (id, input) = calls.first().expect("one extract dispatch");
        assert_eq!(id, "emery:demo", "the package is gated without its version");
        assert_eq!(input.name, "demo", "the source name is the package name");
        drop(calls);
        provider.model.assert_exhausted();
    }

    #[tokio::test]
    async fn malformed_ref() {
        let cases: &[(&str, &str)] = &[
            ("emery:demo", "adapter `emery:demo` names no version"),
            ("demo@1.2.0", "adapter `demo@1.2.0` names no namespace"),
            ("demo", "`demo` names no configured `[[source]]`"),
            ("emery:demo@main", "adapter `emery:demo@main` has an invalid version `main`"),
            ("emery:@1.2.0", "adapter `emery:@1.2.0` is not `namespace:name@version`"),
            ("Emery:demo@1.2.0", "adapter `Emery:demo@1.2.0` is not `namespace:name@version`"),
            ("Demo", "adapter `Demo` names no version"),
            ("", "adapter reference is empty"),
            ("./demo.wasm", "adapter `./demo.wasm` names no version"),
            ("/tmp/demo.wasm", "adapter `/tmp/demo.wasm` names no version"),
            ("https://github.com/acme/api", "GitHub URLs are not supported"),
        ];
        for (reference, fragment) in cases {
            let provider = Provider::idle();
            let envelope =
                fail(&provider, &["emery", "change", reference], 1, "adapter-reference").await;
            assert_message(&envelope, fragment);
            assert_eq!(
                envelope["hint"],
                "an adapter is an exact package reference, `namespace:name@version`; a \
                 command-line source may instead be the `name` of a configured `[[source]]`",
                "{envelope}"
            );
            assert!(
                provider.source.calls().is_empty(),
                "a malformed reference extracts nothing: {reference}"
            );
        }
    }

    #[tokio::test]
    async fn registries_table() {
        let provider = Provider::idle();
        let config = provider.write_project(
            "emery.toml",
            "[[source]]\nname = \"ledger\"\nadapter = \"acme:ledger@2.1.0\"\n\n\
             [registries]\nacme = \"registry.acme.io\"\n",
        );

        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 1, "bad_request").await;

        assert_message(&envelope, "unknown field `registries`");
        assert!(provider.source.calls().is_empty(), "a file that does not parse extracts nothing");
    }

    #[tokio::test]
    async fn version_collision() {
        let provider = Provider::idle();
        save_change(&provider.storage, &order_request(TARGET)).await;
        let config = provider.write_project(
            "emery.toml",
            format!(
                "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\n\n\
                 [[source]]\nname = \"api\"\nadapter = \"emery:documentation@1.3.0\"\n\
                 {TARGET_TABLE}"
            ),
        );

        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 1, "bad_request").await;

        assert_message(
            &envelope,
            "adapters `emery:documentation@1.2.0` and `emery:documentation@1.3.0`",
        );
        assert_message(&envelope, "would both register as `emery:documentation`");
        assert!(provider.source.calls().is_empty(), "a colliding list extracts nothing");
        assert_eq!(saved_change(&provider.storage, 1).await["request"], order_request(TARGET));

        let envelope = fail(
            &provider,
            &["emery", "change", "emery:documentation@1.2.0", "emery:documentation@1.3.0"],
            1,
            "bad_request",
        )
        .await;
        assert_message(&envelope, "source `documentation` appears twice");
    }

    // The whole file must deserialize, but an unselected source's workspace
    // path is not resolved.
    #[tokio::test]
    async fn argv_with_bad_config() {
        let argv = ["emery", "change", "acme:ledger@2.1.0"];

        for (entry, refusal) in [
            (
                "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\nbranch = \
                 \"main\"\n",
                "unknown field `branch`",
            ),
            ("[[source]]\nname = \"local\"\nadapter = \"/tmp/source.wasm\"\n", "names no version"),
        ] {
            let provider = Provider::idle();
            provider.write_project("emery.toml", entry);
            for argv in [&["emery", "change"][..], &argv[..]] {
                let envelope = fail(&provider, argv, 1, "bad_request").await;
                assert_message(&envelope, refusal);
            }
        }

        for (entry, refusal) in [(
            "[[source]]\nname = \"docs\"\nadapter = \"emery:documentation@1.2.0\"\npath = \
             \"../../outside\"\n",
            "must be relative to the project root",
        )] {
            let provider = Provider::idle();
            provider.write_project("emery.toml", format!("{entry}{TARGET_TABLE}"));
            let envelope = fail(&provider, &["emery", "change"], 1, "bad_request").await;
            assert_message(&envelope, refusal);

            let provider = Provider::answering([GREETING_DRAFT]);
            provider.write_project("emery.toml", format!("{entry}{TARGET_TABLE}"));
            cli_ok(&provider, &argv).await;

            let calls = provider.source.calls();
            let (id, _) = calls.first().expect("one extract dispatch");
            assert_eq!(id, &guest("ledger"), "argv names the run's only source: {entry}");
            drop(calls);
            assert_eq!(
                citations(&provider, "REQ-001").await,
                ["ledger:greeting.behaviour"],
                "the file's `[[source]]` entries stay out of an argv run"
            );
            provider.model.assert_exhausted();
        }
    }
}

mod digest {
    use super::*;

    #[tokio::test]
    async fn conflict() {
        let provider = Provider::idle();
        save_change(&provider.storage, &order_request(TARGET)).await;
        let config = provider.write_project(
            "emery.toml",
            format!(
                "[[source]]\nname = \"docs\"\nadapter = \"{SOURCE}\"\ndigest = \"{}\"\n\n\
                 [[source]]\nname = \"api\"\nadapter = \"{SOURCE}\"\ndigest = \"{}\"\n\
                 {TARGET_TABLE}",
                digest("cd"),
                digest("ab")
            ),
        );

        let envelope =
            fail(&provider, &["emery", "change", "--config", &config], 1, "bad_request").await;

        assert_message(&envelope, &format!("adapter `{SOURCE}` is pinned to two digests"));
        assert!(provider.source.calls().is_empty(), "a conflicting pin extracts nothing");
        assert_eq!(saved_change(&provider.storage, 1).await["request"], order_request(TARGET));
    }
}
