//! Exercises the production runtime's GitHub host over scripted and live transports.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use omnia::futures::future::BoxFuture;
use omnia::{ExitStatus, HostCtx, ManifestSource, Provides};
use omnia_test::host::{Deployment, Run, Scratch, ScriptedModel, precompiled, scratch};
use omnia_wasi_blobstore::WasiBlobStore;
use omnia_wasi_keyvalue::WasiKeyValue;
use omnia_wasi_model::WasiModel;
use omnia_wasi_otel::WasiOtel;
use omnia_wasi_vcs::WasiVcs;
use reqwest::header::HeaderValue;
use serde_json::{Value, json};

#[path = "../src/main.rs"]
#[expect(
    dead_code,
    reason = "the production manifest and host registration run over test backends"
)]
mod production;
#[path = "support/real.rs"]
#[expect(dead_code, reason = "this suite only needs real Git's backend from the shared harness")]
mod real;

use production::github::{Github, Transport, WasiGithub};
use test_programs::{ADAPTER_GITHUB, ADAPTER_GITHUB_ENVIRONMENT, RUNTIME_GITHUB};

const TOKEN: &str = "emery-probe-sentinel";
const ENV_SENTINEL: &str = "emery-env-sentinel";
const ISSUE_URL: &str = "https://github.com/disposable/sandbox/issues/12";

#[derive(Clone)]
struct Bundle {
    real: real::Bundle,
    github: Github,
}

impl Provides<WasiGithub> for Bundle {
    fn borrow(&mut self) -> <WasiGithub as HostCtx>::Borrow<'_> {
        &mut self.github
    }
}

macro_rules! forward {
    ($($host:ty),+ $(,)?) => {$(
        impl Provides<$host> for Bundle {
            fn borrow(&mut self) -> <$host as HostCtx>::Borrow<'_> {
                Provides::<$host>::borrow(&mut self.real)
            }
        }
    )+};
}

forward!(WasiBlobStore, WasiKeyValue, WasiModel, WasiOtel, WasiVcs);

struct Exchange {
    operation: &'static str,
    variables: Value,
    status: u16,
    response: Value,
}

#[derive(Clone)]
struct Script(Arc<Mutex<VecDeque<Exchange>>>);

impl Script {
    fn new(exchanges: impl IntoIterator<Item = Exchange>) -> Self {
        Self(Arc::new(Mutex::new(exchanges.into_iter().collect())))
    }

    fn assert_exhausted(&self) {
        assert!(self.0.lock().unwrap().is_empty(), "unused GitHub exchanges");
    }
}

impl Transport for Script {
    fn send(
        &self, authorization: HeaderValue, request: Value,
    ) -> BoxFuture<'_, Result<(u16, Value), production::github::Failure>> {
        assert!(authorization.is_sensitive());
        assert!(authorization == format!("Bearer {TOKEN}"));
        assert!(!request.to_string().contains(TOKEN));
        let exchange = self.0.lock().unwrap().pop_front().expect("unexpected GitHub request");
        let query = request["query"].as_str().expect("GraphQL query");
        assert_eq!(query.split([' ', '(']).nth(1), Some(exchange.operation));
        assert_eq!(request["variables"], exchange.variables);
        Box::pin(std::future::ready(Ok((exchange.status, exchange.response))))
    }
}

fn resolve() -> Exchange {
    Exchange {
        operation: "Resolve",
        variables: json!({"owner": "disposable", "repo": "sandbox", "org": "disposable", "number": 1}),
        status: 200,
        response: json!({"data": {
            "repository": { "id": "R_1", "nameWithOwner": "disposable/sandbox", "visibility": "PUBLIC" },
            "organization": { "login": "disposable", "projectV2": {
                "id": "P_1", "number": 1, "url": "https://github.com/orgs/disposable/projects/1", "public": false
            }}
        }}),
    }
}

fn create(status: u16) -> Exchange {
    Exchange {
        operation: "Create",
        variables: json!({
            "id": "R_1", "title": "Emery GitHub probe", "body": "Disposable issue for the native GitHub host test."
        }),
        status,
        response: if status == 200 {
            json!({"data": {"createIssue": {"issue": {"id": "I_12", "url": ISSUE_URL}}}})
        } else {
            Value::Null
        },
    }
}

fn membership(denied: bool) -> Exchange {
    let mut response = json!({"data": {"addProjectV2ItemById": {"item": {"id": "PVTI_12"}}}});
    if denied {
        response["errors"] = json!([{"type": "FORBIDDEN", "message": TOKEN}]);
    }
    Exchange {
        operation: "Membership",
        variables: json!({"project": "P_1", "issue": "I_12"}),
        status: 200,
        response,
    }
}

fn find(more: bool) -> Exchange {
    Exchange {
        operation: "Find",
        variables: json!({"query": "repo:disposable/sandbox is:issue in:body emery0probe"}),
        status: 200,
        response: json!({"data": {"search": {
            "pageInfo": {"hasNextPage": more},
            "nodes": [{
                "id": "I_12", "url": ISSUE_URL, "body": "marked emery0probe",
                "repository": {"id": "R_1"},
            }],
        }}}),
    }
}

// Issue `I_12`'s cards: one on another project, and `card` on `P_1`.
fn card(card: Option<bool>) -> Exchange {
    let mut nodes = vec![json!({"id": "PVTI_9", "isArchived": false, "project": {"id": "P_9"}})];
    if let Some(archived) = card {
        nodes.push(json!({"id": "PVTI_12", "isArchived": archived, "project": {"id": "P_1"}}));
    }
    Exchange {
        operation: "Card",
        variables: json!({"issue": "I_12"}),
        status: 200,
        response: json!({"data": {"node": {"projectItems": {
            "pageInfo": {"hasNextPage": false},
            "nodes": nodes,
        }}}}),
    }
}

// A read of issue `I_12` with its cards: one on another project, and
// `card` on `P_1`.
fn read_issue(card: Option<bool>) -> Exchange {
    let mut nodes = vec![json!({"id": "PVTI_9", "isArchived": false, "project": {"id": "P_9"}})];
    if let Some(archived) = card {
        nodes.push(json!({"id": "PVTI_12", "isArchived": archived, "project": {"id": "P_1"}}));
    }
    Exchange {
        operation: "Issue",
        variables: json!({"issue": "I_12"}),
        status: 200,
        response: json!({"data": {"node": {
            "id": "I_12", "url": ISSUE_URL, "title": "Emery probe", "body": "Probe body.",
            "repository": {"id": "R_1"},
            "projectItems": {"pageInfo": {"hasNextPage": false}, "nodes": nodes},
        }}}),
    }
}

// An update of issue `I_12`'s title and body, and of nothing else.
fn update_issue(status: u16) -> Exchange {
    Exchange {
        operation: "Update",
        variables: json!({"id": "I_12", "title": "Emery probe, updated", "body": "Updated body."}),
        status,
        response: if status == 200 {
            json!({"data": {"updateIssue": {"issue": {"id": "I_12", "url": ISSUE_URL}}}})
        } else {
            Value::Null
        },
    }
}

fn deployment(project: &Scratch, store: &Scratch, probe: bool) -> Deployment {
    let mut manifest = production::manifest().into_manifest().unwrap();
    if probe {
        manifest.guests[0].source = precompiled(RUNTIME_GITHUB).unwrap();
    }
    Deployment::from(ManifestSource::Inline(manifest))
        .mount(project.mount(true))
        .store(store.path())
}

async fn run(deployment: Deployment, github: Github, model: ScriptedModel) -> Run {
    let git = real::Git::new();
    let bundle = Bundle {
        real: git.backends().await.model(model),
        github,
    };
    let run = deployment
        .captured()
        .run(bundle, <production::Hooks as omnia::Wiring<Bundle>>::link)
        .await
        .unwrap();
    assert!(
        !run.stdout.contains(TOKEN) && !run.stderr.contains(TOKEN) && !run.logs.contains(TOKEN)
    );
    run
}

fn value(run: &Run) -> Value {
    let received = match run.status.code() {
        0 => &run.stdout,
        1 => &run.stderr,
        _ => panic!("unexpected probe exit {:?}: {}\n{}", run.status, run.stderr, run.logs),
    };
    let result: Value = serde_json::from_str(received)
        .unwrap_or_else(|error| panic!("invalid probe report: {error}: {received}\n{}", run.logs));
    assert_eq!(run.status == ExitStatus::SUCCESS, result.get("failure").is_none(), "{result}");
    result
}

async fn scripted(exchanges: impl IntoIterator<Item = Exchange>) -> Value {
    let script = Script::new(exchanges);
    let github = Github::new(script.clone(), Some(TOKEN)).unwrap();
    let result = probe(github, "disposable", "sandbox", "disposable", 1, false).await;
    script.assert_exhausted();
    result
}

// The probe's reads, a search and a card read, over exactly `exchanges`.
async fn scripted_reads(exchanges: impl IntoIterator<Item = Exchange>) -> Value {
    let script = Script::new(exchanges);
    let github = Github::new(script.clone(), Some(TOKEN)).unwrap();
    let scenario = json!({"owner": "disposable", "repo": "sandbox", "org": "disposable", "number": 1, "reads": true});
    let result = probe_with(github, scenario).await;
    script.assert_exhausted();
    result
}

// The probe's issue read and update, over exactly `exchanges`.
async fn scripted_update(exchanges: impl IntoIterator<Item = Exchange>) -> Value {
    let script = Script::new(exchanges);
    let github = Github::new(script.clone(), Some(TOKEN)).unwrap();
    let scenario = json!({"owner": "disposable", "repo": "sandbox", "org": "disposable", "number": 1, "update": true});
    let result = probe_with(github, scenario).await;
    script.assert_exhausted();
    result
}

async fn probe(
    github: Github, owner: &str, repo: &str, org: &str, number: u32, private: bool,
) -> Value {
    let scenario = json!({"owner": owner, "repo": repo, "org": org, "number": number, "private_only": private});
    probe_with(github, scenario).await
}

async fn probe_with(github: Github, scenario: Value) -> Value {
    let project = scratch();
    let store = scratch();
    let model = ScriptedModel::default();
    let run =
        run(deployment(&project, &store, true).args([scenario.to_string()]), github, model.clone())
            .await;
    model.assert_exhausted();
    value(&run)
}

#[tokio::test]
async fn publish_issue_to_project() {
    let result = scripted([resolve(), create(200), membership(false)]).await;
    assert_eq!(result["phase"], "done");
    assert_eq!(result["destination"]["repository"]["visibility"], "public");
    assert_eq!(result["destination"]["project"]["visibility"], "private");
    assert_eq!(result["issue"], ISSUE_URL);
    assert_eq!(result["item"], "PVTI_12");
}

// The search reads each match's repository and body, and the card read
// picks the configured project's card out of the issue's cards.
#[tokio::test]
async fn issue_search_and_card() {
    let result = scripted_reads([resolve(), find(false), card(Some(true))]).await;
    assert_eq!(result["phase"], "reads");
    assert_eq!(
        result["found"],
        json!([{"id": "I_12", "url": ISSUE_URL, "repository": "R_1", "body": "marked emery0probe"}])
    );
    assert_eq!(result["complete"], true);
    assert_eq!(result["card"], json!({"id": "PVTI_12", "archived": true}));

    let result = scripted_reads([resolve(), find(true), card(None)]).await;
    assert_eq!(result["complete"], false);
    assert_eq!(result["card"], Value::Null);
}

// A refused search, and a card read of an issue GitHub does not find,
// report the failure's class.
#[tokio::test]
async fn issue_read_failures() {
    let mut denied = find(false);
    (denied.status, denied.response) = (403, Value::Null);
    let result = scripted_reads([resolve(), denied]).await;
    assert_eq!(result, json!({"phase": "find", "failure": "denied"}));

    let mut missing = card(None);
    missing.response = json!({"data": {"node": null}});
    let result = scripted_reads([resolve(), find(false), missing]).await;
    assert_eq!(result["phase"], "card");
    assert_eq!(result["failure"], "not-found");
}

// The issue read gives the managed title and body, the repository, and
// the configured project's card; the update sends the title and body
// alone.
#[tokio::test]
async fn issue_read_and_update() {
    let result = scripted_update([resolve(), read_issue(Some(true)), update_issue(200)]).await;
    assert_eq!(result["phase"], "updated");
    assert_eq!(
        result["read"],
        json!({
            "id": "I_12", "url": ISSUE_URL, "repository": "R_1", "title": "Emery probe",
            "body": "Probe body.", "card": {"id": "PVTI_12", "archived": true},
        })
    );
    assert_eq!(result["issue"], ISSUE_URL);

    let result = scripted_update([resolve(), read_issue(None), update_issue(403)]).await;
    assert_eq!(result["read"]["card"], Value::Null);
    assert_eq!((&result["phase"], &result["failure"]), (&json!("update"), &json!("denied")));

    let mut missing = read_issue(None);
    missing.response = json!({"data": {"node": null}});
    let result = scripted_update([resolve(), missing]).await;
    assert_eq!(result, json!({"phase": "read", "failure": "not-found"}));
}

#[tokio::test]
async fn repository_permission() {
    let result = scripted([resolve(), create(403)]).await;
    assert_eq!(result["phase"], "create");
    assert_eq!(result["failure"], "denied");
    assert!(result.get("issue").is_none());
}

#[tokio::test]
async fn project_permission() {
    let result = scripted([resolve(), create(200), membership(true)]).await;
    assert_eq!(result["phase"], "membership");
    assert_eq!(result["failure"], "denied");
    assert_eq!(result["issue"], ISSUE_URL);
    assert!(result.get("item").is_none());
}

#[tokio::test]
async fn rate_limit() {
    let mut limited = resolve();
    limited.response =
        json!({"data": null, "errors": [{"type": "RATE_LIMITED", "message": TOKEN}]});
    let result = scripted([limited]).await;
    assert_eq!(result, json!({"phase": "resolve", "failure": "unavailable"}));
}

#[tokio::test]
async fn live_probe_refuses_public_repository() {
    let script = Script::new([resolve()]);
    let github = Github::new(script.clone(), Some(TOKEN)).unwrap();
    let result = probe(github, "disposable", "sandbox", "disposable", 1, true).await;
    assert_eq!(result["phase"], "destination");
    script.assert_exhausted();
}

#[tokio::test]
async fn github_operation_without_credential() {
    let script = Script::new([]);
    let github = Github::new(script.clone(), None).unwrap();
    let result = probe(github, "disposable", "sandbox", "disposable", 1, false).await;
    assert_eq!(result, json!({"phase": "resolve", "failure": "missing-credential"}));
    script.assert_exhausted();
}

// The runtime reads guest environments from the process, which this suite must not mutate.
// Each scenario reruns in a child process holding the environment it names.
fn in_child(test: &str, environment: &[(&str, &str)]) {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test, "--ignored"]);
    for (name, value) in environment {
        command.env(name, value);
    }
    let child = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&child.stderr)
    );
}

#[test]
fn adapter_and_model_boundaries() {
    in_child(
        "adapter_and_model_boundaries_with_environment",
        &[(Github::TOKEN_VAR, TOKEN), ("EMERY_PROBE_ENV", ENV_SENTINEL)],
    );
}

// The host takes the token from `GITHUB_TOKEN` and sends it to GitHub,
// while neither the engine guest, an adapter, nor the model sees it.
#[tokio::test]
#[ignore = "run by adapter_and_model_boundaries with the environment it sets"]
async fn adapter_and_model_boundaries_with_environment() {
    assert_eq!(std::env::var(Github::TOKEN_VAR).as_deref(), Ok(TOKEN));
    assert_eq!(std::env::var("EMERY_PROBE_ENV").as_deref(), Ok(ENV_SENTINEL));

    // the host's own credential reaches GitHub
    let script = Script::new([resolve(), create(200), membership(false)]);
    let github = Github::from_env(script.clone());
    let result = probe(github, "disposable", "sandbox", "disposable", 1, false).await;
    assert_eq!(result["phase"], "done");
    script.assert_exhausted();

    let project = scratch();
    let store = scratch();
    for (name, artifact) in [("env", ADAPTER_GITHUB_ENVIRONMENT), ("github", ADAPTER_GITHUB)] {
        std::fs::copy(artifact, store.path().join(format!("probe_{name}@0.1.0.wasm"))).unwrap();
    }
    let script = Script::new([]);
    let github = Github::from_env(script.clone());
    let model = ScriptedModel::answering(["checked"]);
    let run =
        run(deployment(&project, &store, true).args([r#""adapters""#]), github, model.clone())
            .await;
    let report = value(&run);
    let denial = report["denial"].as_str().unwrap();
    assert!(
        denial.contains("packages its grants do not reach") && denial.contains("`emery:github`"),
        "{denial}"
    );
    model.assert_exhausted();
    let seen = model.seen();
    assert_eq!(seen.len(), 1);
    let seen = format!("{seen:?}");
    assert!(!seen.contains(TOKEN) && !seen.contains(ENV_SENTINEL));
    script.assert_exhausted();
}

#[test]
fn blank_github_token() {
    in_child("blank_github_token_with_environment", &[(Github::TOKEN_VAR, "  ")]);
}

// A blank `GITHUB_TOKEN` is no credential: a GitHub operation fails as
// one with none, sending nothing.
#[tokio::test]
#[ignore = "run by blank_github_token with the environment it sets"]
async fn blank_github_token_with_environment() {
    let script = Script::new([]);
    let github = Github::from_env(script.clone());
    let result = probe(github, "disposable", "sandbox", "disposable", 1, false).await;
    assert_eq!(result, json!({"phase": "resolve", "failure": "missing-credential"}));
    script.assert_exhausted();
}

#[test]
fn malformed_github_token() {
    in_child("malformed_github_token_with_environment", &[(Github::TOKEN_VAR, "emery\nsentinel")]);
}

// A `GITHUB_TOKEN` no request can carry still lets the runtime start: a
// command that never calls GitHub runs, and a GitHub operation fails as
// unauthenticated, sending nothing.
#[tokio::test]
#[ignore = "run by malformed_github_token with the environment it sets"]
async fn malformed_github_token_with_environment() {
    let project = scratch();
    let store = scratch();
    let model = ScriptedModel::default();
    let script = Script::new([]);
    let github = Github::from_env(script.clone());
    let run = run(
        deployment(&project, &store, false).args(["completions", "bash"]),
        github,
        model.clone(),
    )
    .await;
    assert_eq!(run.status, ExitStatus::SUCCESS, "{}\n{}", run.stderr, run.logs);

    let github = Github::from_env(script.clone());
    let result = probe(github, "disposable", "sandbox", "disposable", 1, false).await;
    assert_eq!(result, json!({"phase": "resolve", "failure": "unauthenticated"}));
    script.assert_exhausted();
    model.assert_exhausted();
}

#[tokio::test]
async fn existing_command_without_github_credential() {
    let project = scratch();
    let store = scratch();
    let github = Github::https(None).unwrap();
    let model = ScriptedModel::default();
    let run = run(
        deployment(&project, &store, false).args(["completions", "bash"]),
        github,
        model.clone(),
    )
    .await;
    model.assert_exhausted();
    assert_eq!(run.status, ExitStatus::SUCCESS, "{}\n{}", run.stderr, run.logs);
    assert!(run.stdout.contains("complete"));
}

#[tokio::test]
#[ignore = "creates a real issue in an explicitly authorized disposable GitHub repository"]
async fn live_disposable_project() {
    let required = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let org = required("GITHUB_PROBE_ORG");
    let repo = required("GITHUB_PROBE_REPO");
    let number: u32 = required("GITHUB_PROBE_PROJECT").parse().expect("numeric project number");
    let expect = required("GITHUB_PROBE_EXPECT");
    assert!(matches!(expect.as_str(), "create" | "membership" | "done"));
    assert!(
        !org.eq_ignore_ascii_case("augentic")
            || (!matches!(number, 2 | 3)
                && !matches!(repo.to_ascii_lowercase().as_str(), "emery" | "omnia"))
    );

    let file = std::fs::canonicalize(required("GITHUB_PROBE_TOKEN_FILE"))
        .expect("resolve credential file");
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().unwrap();
    assert!(!file.starts_with(workspace), "keep the token file outside the Emery checkout");
    let github =
        Github::https(Some(&std::fs::read_to_string(file).expect("read credential file"))).unwrap();
    let result = probe(github, &org, &repo, &org, number, true).await;
    record_live_evidence(&result);
    assert_eq!(result["phase"], expect);
    if expect != "done" {
        assert_eq!(result["failure"], "denied");
    }
}

#[expect(
    clippy::print_stderr,
    reason = "the opt-in probe records sanitized evidence under --nocapture"
)]
fn record_live_evidence(result: &Value) {
    eprintln!("{result:#}");
}
