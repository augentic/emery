//! Verifies `emery build` over scripted target, file, and version-control capabilities.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use std::collections::BTreeMap;

use emery_adapter::target::{
    Action, Assignment, Check, Failure, Item, Provenance, Status, Verdict,
};
use emery_sdk::target::Judgement;
use omnia_sdk::{bad_gateway, bad_request};
use omnia_test::host::ScriptedModel;
use omnia_wasi_vcs::{Change, ChangeKind};
use serde_json::{Value, json};
use support::files::REVISION;
use support::layout::laid_out;
use support::provider::Provider;
use support::store::{
    EMPTY_CONTRACTS, EMPTY_DESIGN, EMPTY_SPEC, complete_change, proposal_contracts,
    request_between, resave_change, save_change, saved_change,
};
use support::vcs::{HEAD, entry};
use support::{
    cli, cli_ok, completed_after_read, fail, refuse, written_after_nth_read, written_after_read,
};
use test_programs::protocol::{DecidedSpec, ReplaySpec};

// The config building `acme:builder@2.1.0` over the project checkout,
// `repository = "."`, under the adapter's name, `builder`.
const PROJECT_CONFIG: &str = "tests/build/project.toml";
// A target naming no repository: the one the engine keeps under its name.
const CREATED_CONFIG: &str = "tests/build/created.toml";
const CREATED_REPO: &str = "./.emery/vcs/repos/builder";
const TARGET: &str = "builder";
const BRANCH: &str = "emery/builder";

// The tree a build claims for the target `builder`, a working copy over a
// commit, and the one it claims beside a tree an earlier run left.
const TREE: &str = "./.emery/vcs/worktrees/builder.1";
const NEXT_TREE: &str = "./.emery/vcs/worktrees/builder.2";
// The names a target adapter sees the working copy lent to its call under:
// a build's or a verification's, and an init's.
const LEND: &str = "workspace";
const INIT_LEND: &str = "init";

// A commit the checkout does not stand at, for a change authored elsewhere.
const ELSEWHERE: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";
// The tip of a result branch an operator published.
const PUBLISHED: &str = "e1f2a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4";
// The candidate commit a build makes of what it left and the proposed specification.
const CANDIDATE: &str = "c4add1da7e123456789abcdef0123456789abcde";
// The candidate a repair commits after `CANDIDATE` fails its verification.
const REPAIRED: &str = "3ea1ed0123456789abcdef0123456789abcdef01";
// The candidate a later build of the same change commits.
const REBUILT: &str = "4eb1170123456789abcdef0123456789abcdef02";
// Another line of history over the base, and a merge of it with `CANDIDATE`
// as its second parent.
const OTHER_LINE: &str = "0de4111e0123456789abcdef0123456789abcdef";
const MERGED: &str = "6e46ed0123456789abcdef0123456789abcdef03";

// The order-export specification, and the amendment it is proposed into.
const CURRENT_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const CURRENT_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
const PROPOSED_SPEC: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");
const PROPOSED_DESIGN: &[u8] = include_bytes!("../design/order-export/proposed/design.json");

// A contracts document whose one contract applies to the JSON export.
const TARIFF: &str = r#"{
  "contracts": [
    {
      "id": "CON-001",
      "name": "Export counts",
      "description": "The count field the client reads.",
      "requirements": [
        "REQ-002"
      ],
      "content": "| Field | Type |\n| --- | --- |\n| orderCount | integer |\n"
    }
  ]
}
"#;

const KEY: &str =
    "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\n";

// A provider over the project checkout, whose head holds `spec`, `design`,
// and no contract under `spec/`.
fn holding(spec: &[u8], design: &[u8]) -> Provider {
    let provider = Provider::idle();
    provider.files.holds_bytes(REVISION, "spec/spec.json", spec);
    provider.files.holds_bytes(REVISION, "spec/design.json", design);
    provider.files.holds_bytes(REVISION, "spec/contracts.json", EMPTY_CONTRACTS);
    provider
}

// The number of the change each scenario saves first.
const CHANGE: &str = "1";

// Saves change 1, which turns the documents `current` that `repo` holds at
// `commit` into `proposed`, and records `commit` in `repo`'s history; returns
// the ID of the proposal its review shows, which a build names as approved.
async fn approved(
    provider: &Provider, repo: &str, commit: &str, current: [&[u8]; 3], proposed: [&[u8]; 3],
) -> String {
    provider.vcs.commit_with_parents(repo, &entry(commit, "the target"), &[]);
    save_change(&provider.storage, &request_between(TARGET, commit, current, proposed)).await;
    proposal_contracts(TARGET, commit, proposed)
}

// `emery build` of change 1 at the approved `proposal`, through `config`.
fn building<'a>(proposal: &'a str, config: &'a str) -> [&'a str; 8] {
    ["emery", "build", "--change", CHANGE, "--proposal", proposal, "--config", config]
}

// `building`, its receipt as JSON.
fn building_json<'a>(proposal: &'a str, config: &'a str) -> [&'a str; 10] {
    let [emery, rest @ ..] = building(proposal, config);
    let [verb, change, number, flag, id, at, path] = rest;
    [emery, "--format", "json", verb, change, number, flag, id, at, path]
}

// The order-export specification at the checkout's head with no result
// branch, and change 1 approved over that head; returns the proposal's id.
async fn order_export() -> (Provider, String) {
    let provider = holding(CURRENT_SPEC, CURRENT_DESIGN);
    let id = approved(
        &provider,
        ".",
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
    .await;
    (provider, id)
}

// The message of a candidate of `proposal` built from the version of change
// 1 in the `local` store whose digest is `digest`: the delivery's receipt.
fn receipt(proposal: &str, digest: &Value) -> String {
    let digest = digest.as_str().expect("a digest");
    format!(
        "Build proposal {proposal}\n\nEmery-Proposal: {proposal}\nEmery-Store: local\nEmery-Change: \
         1\nEmery-Request: {digest}"
    )
}

// Asserts change 1 was completed by `proposal`, delivered in `commit`.
async fn delivered(provider: &Provider, proposal: &str, commit: &str) {
    let change = saved_change(&provider.storage, 1).await;
    assert_eq!(
        change["state"],
        json!({"Completed": {"id": 1, "digest": change["digest"], "proposal": proposal,
            "commit": commit}}),
        "{change}"
    );
}

// The result branch an operator published at `PUBLISHED`, the checkout
// standing behind its tip, holding `spec` and `design`.
fn over_result(spec: &[u8], design: &[u8]) -> Provider {
    let provider = holding(spec, design);
    provider.vcs.labelleds.script(".", Ok(PUBLISHED.to_owned()));
    provider.vcs.descends.script(".", Ok(true));
    provider
}

// `document` with the records under `key` that `keep` refuses removed, laid
// out as Emery writes it.
fn without(document: &[u8], key: &str, keep: impl Fn(&Value) -> bool) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(document).expect("a fixture document");
    value[key].as_array_mut().expect("records").retain(keep);
    laid_out(&value)
}

// Has the commit a build makes in the tree at `at` answer `CANDIDATE`.
fn committing(provider: &Provider, at: &str) {
    committing_as(provider, at, CANDIDATE);
}

// Has the commit a build makes in the tree at `at` answer `commit`.
fn committing_as(provider: &Provider, at: &str, commit: &str) {
    provider.vcs.commits.script(at, Ok(Some(commit.to_owned())));
}

fn change(path: &str, kind: ChangeKind) -> Change {
    Change {
        path: path.to_owned(),
        kind,
    }
}

// Scripts what the tree holds pending after the build, then after the
// verification.
fn pending(provider: &Provider, at: &str, built: &[Change], verified: &[Change]) {
    provider.vcs.pending.script(at, Ok(built.to_vec()));
    provider.vcs.pending.script(at, Ok(verified.to_vec()));
}

fn files(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries.iter().map(|(path, content)| ((*path).to_owned(), (*content).to_owned())).collect()
}

// A check of `obligation`, or of its `scenario`, as a model's reading.
fn check(obligation: &str, scenario: Option<&str>, status: Status, output: &str) -> Check {
    Check {
        name: "count".to_owned(),
        obligation: obligation.to_owned(),
        scenario: scenario.map(ToOwned::to_owned),
        contracts: Vec::new(),
        example: None,
        command: "npm test".to_owned(),
        status,
        provenance: Provenance::Model,
        output: output.to_owned(),
    }
}

// Each operation of `assignment` as `(action, id, whether it carries the old record)`.
fn operations(assignment: &Assignment) -> Vec<(Action, &str, bool)> {
    assignment
        .operations
        .iter()
        .map(|operation| (operation.action(), operation.id(), operation.old().is_some()))
        .collect()
}

// `request` with the records of its first work item regrouped into one item
// each, which changes its digest but not its proposal.
fn regrouped(request: &Value) -> Value {
    let mut regrouped = request.clone();
    let records = regrouped["work-items"][0]["records"].as_array().expect("records").clone();
    let items: Vec<Value> = records
        .iter()
        .enumerate()
        .map(|(at, record)| {
            let id = format!("item-{}", at + 1);
            json!({"id": id, "title": id, "description": id, "records": [record]})
        })
        .collect();
    regrouped["work-items"] = json!(items);
    regrouped
}

fn calls_with(provider: &Provider, prefix: &str) -> Vec<String> {
    provider.vcs.calls().into_iter().filter(|call| call.starts_with(prefix)).collect()
}

fn assert_text(envelope: &Value, key: &str, fragment: &str) {
    let text = envelope[key].as_str().unwrap_or("");
    assert!(text.contains(fragment), "expected `{fragment}` in `{key}`: {envelope}");
}

// --- the build ---

// The first build of the order-export specification builds change 1 in a
// working copy cut at the proposal's base, commits it as a candidate, and
// verifies a clean copy of that commit against the same assignment. The
// assignment carries each retirement and change with the record as the
// base held it, the record no operation names kept so the first
// verification judges it, and the proposed specification whole. The change
// is then completed, and a rerun reports it without loading an adapter.
#[tokio::test]
async fn published() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);

    let resp = cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;

    let calls = provider.target.calls();
    assert_eq!(calls.len(), 1, "one build: {calls:?}");
    let (guest, assignment, tree) = &calls[0];
    assert_eq!(guest, "acme:builder");
    assert_eq!(tree, LEND, "the build is lent its working copy");
    assert_eq!(assignment.proposal, id);
    assert_eq!(assignment.base, HEAD);
    assert_eq!(
        operations(assignment),
        [
            (Action::Retire, "REQ-001", true),
            (Action::Change, "REQ-002", true),
            (Action::Change, "ADR-001", true),
        ]
    );
    let Some(Item::Requirement(retired)) = assignment.operations[0].old() else {
        panic!("a retirement carries the old requirement: {assignment:?}");
    };
    assert_eq!(retired.subject, "orders.export-csv");
    let Some(Item::Decision(old)) = assignment.operations[2].old() else {
        panic!("a decision's change carries the old decision: {assignment:?}");
    };
    assert_eq!(old.decision, "Return a JSON object with an orders array.");
    assert_eq!(assignment.keep, ["REQ-003"], "the first build judges the untouched rule");
    let specification = &assignment.specification;
    let ids: Vec<&str> = specification.requirements.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["REQ-002", "REQ-003"], "the proposed specification whole");
    let scenarios: Vec<&str> =
        specification.requirements[0].scenarios.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(scenarios, ["SCN-001", "SCN-002", "SCN-003"]);
    assert_eq!(specification.decisions.len(), 1);
    assert_eq!(specification.contracts, [], "the order export holds no contract");
    assert_eq!(
        provider.target.inits(),
        [] as [String; 0],
        "an existing specification is never initialised"
    );
    assert_eq!(provider.target.verifies(), [(assignment.clone(), tree.clone())]);

    provider.vcs.assert_subsequence(
        &[
            "head .".to_owned(),
            format!("labelled . {BRANCH}"),
            format!("add . {REVISION} {HEAD}"),
            format!("remove {REVISION}"),
            "pending .".to_owned(),
            format!("add . {TREE} {HEAD}"),
            format!("pending {TREE}"),
            format!("commit {TREE} Build proposal {id}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {CANDIDATE}"),
            format!("pending {TREE}"),
            format!("remove {TREE}"),
        ],
        "the build cuts a tree at the base, commits the candidate, and verifies a copy of it",
    );
    assert_eq!(calls_with(&provider, "commit ").len(), 1, "one candidate is committed");
    let label = format!("label {TREE} {BRANCH} {CANDIDATE} absent");
    assert_eq!(calls_with(&provider, "label "), std::slice::from_ref(&label));
    let calls = provider.vcs.calls();
    assert!(
        calls.ends_with(&[label, format!("head {TREE}"), format!("remove {TREE}")]),
        "{calls:#?}"
    );
    delivered(&provider, &id, CANDIDATE).await;

    let stdout = String::from_utf8_lossy(&resp.stdout);
    assert_eq!(
        stdout,
        format!(
            "published change 1 (proposal {id}) for target {TARGET}\n  base {}\n  repository .\n  \
             3 changes: retire REQ-001, change REQ-002, change ADR-001\n  kept: REQ-003\n  \
             unproven: REQ-002, REQ-003\n  covered 4/4, written 0 files\n  verified: 6 checks passed\n  result branch \
             {BRANCH} at {CANDIDATE}\n  change 1 completed\n  git -C . diff {HEAD} {CANDIDATE}\n  \
             the checkout did not move\n",
            &HEAD[..8],
        )
    );

    rerun(&provider, &id).await;
}

#[tokio::test]
async fn publish_conflict() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    provider.vcs.labels.script(TREE, Ok(Some(ELSEWHERE.to_owned())));
    let refusal = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "proposal-stale").await;
    for expected in [BRANCH, ELSEWHERE, CANDIDATE, "unpublished"] {
        assert_text(&refusal, "message", expected);
    }
    assert_eq!(
        refusal["detail"],
        json!({"branch": BRANCH, "tip": ELSEWHERE, "candidate": CANDIDATE, "repository": ".",
            "tree": TREE})
    );
    assert_eq!(calls_with(&provider, "label ").len(), 1);
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(ELSEWHERE));

    // the result branch disappears before the repair is published
    let (provider, id) = order_export().await;
    provider.vcs.labelleds.script(".", Ok(HEAD.to_owned()));
    committing(&provider, TREE);
    committing_as(&provider, TREE, REPAIRED);
    provider.target.verdict(Ok(Verdict { checks: vec![] }));
    provider.vcs.labels.script(TREE, Ok(None));
    let refusal = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "proposal-stale").await;
    assert_text(&refusal, "message", "is now absent");
    assert_eq!(
        refusal["detail"],
        json!({"branch": BRANCH, "tip": null, "candidate": REPAIRED, "repaired": CANDIDATE,
            "repository": ".", "tree": TREE})
    );
    assert_eq!(
        calls_with(&provider, "label "),
        [format!("label {TREE} {BRANCH} {REPAIRED} matches({HEAD})")]
    );
    assert_eq!(provider.vcs.branch(".", BRANCH), None);
}

#[tokio::test]
async fn publish_unsupported() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    provider
        .vcs
        .labels
        .script(TREE, Err(omnia_wasi_vcs::Error::Unsupported("conditional bookmarks".into())));
    let refusal = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;
    assert_text(&refusal, "message", CANDIDATE);
    assert_text(&refusal, "message", "conditional bookmarks");
    assert_eq!(calls_with(&provider, "label ").len(), 1);
    assert_eq!(provider.vcs.branch(".", BRANCH), None);
}

// The project's target through an adapter the store lacks, so a refusal
// that comes after any adapter load would fail on the load instead.
fn unloadable(provider: &Provider) -> String {
    provider.write_project(
        "unloadable.toml",
        "[target]\nname = \"builder\"\nrepository = \".\"\nadapter = \"absent:builder@1.0.0\"\n",
    )
}

// A build opens the GitHub store before any adapter loads, even one the
// store lacks: without a credential it is denied, and the run never falls
// back to the local store that holds a change of that number.
#[tokio::test]
async fn github_store() {
    let (provider, id) = order_export().await;
    let config = provider.write_project(
        "github.toml",
        "[target]\nname = \"builder\"\nrepository = \".\"\nadapter = \"absent:builder@1.0.0\"\n\n\
         [change]\nstore = \"github\"\nrepository = \"disposable/sandbox\"\n",
    );
    let refusal = fail(&provider, &building(&id, &config), 3, "server_error").await;
    assert_text(&refusal, "message", "the `github` change store cannot be opened");
    assert_text(&refusal, "message", "access is denied");
    assert_eq!(provider.vcs.branch(".", BRANCH), None);
}

// Building a completed change again at its proposal reports the delivery
// Git proves, before any adapter loads, even one the store lacks: nothing
// is built, moved or written.
async fn rerun(provider: &Provider, proposal: &str) {
    let config = unloadable(provider);
    let before = provider.storage.snapshot().await;
    let resp = cli_ok(provider, &building(proposal, &config)).await;
    assert_eq!(
        String::from_utf8_lossy(&resp.stdout),
        format!(
            "already published change 1 (proposal {proposal}) for target {TARGET}\n  base {}\n  \
             repository .\n  result branch {BRANCH} holds {CANDIDATE}\n  change 1 completed\n  \
             git -C . diff {HEAD} {CANDIDATE}\n  nothing was built, and the checkout did not move\n",
            &HEAD[..8],
        )
    );
    assert_eq!(provider.storage.snapshot().await, before);
    assert_eq!(calls_with(provider, "label ").len(), 1);
    assert_eq!(calls_with(provider, "commit ").len(), 1);
    assert_eq!(calls_with(provider, &format!("add . {TREE}")).len(), 2, "no tree is claimed");
    assert_eq!(provider.target.calls().len(), 1);
    assert_eq!(provider.target.verifies().len(), 1);
}

#[tokio::test]
async fn published_copy_removal_fails() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    provider.vcs.removes.script(TREE, Ok(()));
    provider
        .vcs
        .removes
        .script(TREE, Err(omnia_wasi_vcs::Error::Other("cannot remove copy".into())));
    let refusal = refuse(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;
    assert_text(
        &refusal,
        "message",
        &format!("published `{CANDIDATE}` to `{BRANCH}`, but cleanup"),
    );
    assert_text(&refusal, "message", &format!("left for inspection at `{TREE}`"));
    assert_text(&refusal, "message", &format!("candidate `{CANDIDATE}` in repository `.`"));
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(CANDIDATE));
    delivered(&provider, &id, CANDIDATE).await;
    rerun(&provider, &id).await;
}

// A change edited while it is built stops the build before the result
// branch moves: the verified candidate is named and left unpublished, and
// the edited change stays open. The candidate's receipt, committed before
// publication, names the version the run built, not the edit.
#[tokio::test]
async fn pending_delivery() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    let saved = saved_change(&provider.storage, 1).await;
    let (built, mut newer) = (saved["digest"].clone(), saved["request"].clone());
    newer["intent"] = json!("Edited during the build.");
    written_after_read(&provider, 1, &newer).await;

    let envelope = refuse(&provider, &building(&id, PROJECT_CONFIG), 5, "change-moved").await;

    let calls = provider.target.calls();
    assert_eq!(calls.len(), 1, "one build: {calls:?}");
    assert_eq!(calls[0].1.proposal, id, "the proposal the build read");
    assert_eq!(provider.vcs.messages(), [receipt(&id, &built)]);
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "nothing is published");
    assert_eq!(provider.vcs.branch(".", BRANCH), None);
    assert_text(&envelope, "message", "change 1 moved while it was built");
    assert_text(&envelope, "message", &format!("candidate `{CANDIDATE}` in repository `.`"));
    assert_text(&envelope, "hint", "another run wrote the change");
    let change = saved_change(&provider.storage, 1).await;
    assert_eq!((&change["request"], &change["state"]), (&newer, &json!("Open")));

    // the unpublished candidate's receipt is no delivery: a retry builds
    // the edited change, whose documents resolve to the same proposal
    committing_as(&provider, NEXT_TREE, REBUILT);
    cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;
    assert_eq!(provider.target.calls().len(), 2, "the retry builds");
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(REBUILT));
    delivered(&provider, &id, REBUILT).await;
}

// A change edited after the build checked it, as the result branch moves,
// is published as built but never completed over the later edit: the run
// says the branch moved, and the edited change stays open. A cleanup that
// fails as well is named beside it, with the copy it leaves.
#[tokio::test]
async fn edited_while_publishing() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    provider.vcs.removes.script(TREE, Ok(()));
    provider
        .vcs
        .removes
        .script(TREE, Err(omnia_wasi_vcs::Error::Other("cannot remove copy".into())));
    let mut newer = saved_change(&provider.storage, 1).await["request"].clone();
    newer["intent"] = json!("Edited during the build.");
    written_after_nth_read(&provider, 1, 2, &newer).await;

    let envelope = refuse(&provider, &building(&id, PROJECT_CONFIG), 5, "change-moved").await;

    let calls = provider.target.calls();
    assert_eq!(calls.len(), 1, "one build: {calls:?}");
    assert_eq!(calls[0].1.proposal, id, "the proposal the build read");
    assert_eq!(calls_with(&provider, "commit "), [format!("commit {TREE} Build proposal {id}")]);
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(CANDIDATE));
    assert_text(
        &envelope,
        "message",
        &format!("published `{CANDIDATE}` to `{BRANCH}`, but change 1 was not completed"),
    );
    assert_text(&envelope, "message", "cleanup failed too");
    assert_text(&envelope, "message", &format!("left for inspection at `{TREE}`"));
    assert_text(&envelope, "message", &format!("candidate `{CANDIDATE}` in repository `.`"));
    assert_text(&envelope, "hint", "the result branch moved");
    let change = saved_change(&provider.storage, 1).await;
    assert_eq!((&change["request"], &change["state"]), (&newer, &json!("Open")));

    // a retry of the approval the published version had never completes
    // the edit
    let absent = unloadable(&provider);
    let envelope = fail(&provider, &building(&id, &absent), 5, "change-moved").await;
    assert_text(&envelope, "message", "change 1 was edited after that version was built");
    assert_text(&envelope, "message", &format!("published `{CANDIDATE}` to `{BRANCH}`"));
    assert_eq!(provider.target.calls().len(), 1, "the retry builds nothing");

    // the edit's own approval takes the ordinary path, which finds its
    // edits current already
    let edited =
        proposal_contracts(TARGET, CANDIDATE, [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS]);
    let envelope = fail(&provider, &building(&edited, &absent), 1, "bad_request").await;
    assert_text(&envelope, "message", &format!("changes nothing at `{CANDIDATE}`"));
}

// The completion of a published change that fails is finished by a retry
// of the same approval, which builds nothing and loads no adapter. A retry
// whose completion fails too still names the published commit.
#[tokio::test]
async fn completion_retried() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    let published =
        format!("published `{CANDIDATE}` to `{BRANCH}`, but change 1 was not completed");
    provider.faults.interrupt("change.1");
    let envelope = refuse(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;
    assert_text(&envelope, "message", &published);
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(CANDIDATE));

    let absent = unloadable(&provider);
    provider.faults.interrupt("change.1");
    let envelope = refuse(&provider, &building(&id, &absent), 3, "server_error").await;
    assert_text(&envelope, "message", &published);
    assert_text(&envelope, "message", &format!("candidate `{CANDIDATE}` in repository `.`"));
    assert_eq!(saved_change(&provider.storage, 1).await["state"], json!("Open"));

    // another approval claims nothing
    let other = "f".repeat(64);
    let envelope = fail(&provider, &building(&other, &absent), 1, "proposal-stale").await;
    for named in ["change 1 was delivered as proposal", &id, &other, CANDIDATE] {
        assert_text(&envelope, "message", named);
    }
    assert_eq!(
        envelope["detail"],
        json!({"proposal": other, "delivered": id, "commit": CANDIDATE})
    );

    // the delivery is found through a merge's second parent
    provider.vcs.commit_with_parents(".", &entry(OTHER_LINE, "another line"), &[HEAD]);
    provider.vcs.commit_with_parents(".", &entry(MERGED, "merge"), &[OTHER_LINE, CANDIDATE]);
    provider.vcs.labelleds.script(".", Ok(MERGED.to_owned()));
    let resp = cli_ok(&provider, &building_json(&id, &absent)).await;
    let receipt: Value = serde_json::from_slice(&resp.stdout).expect("one JSON receipt");
    assert_eq!(
        receipt,
        json!({"change": 1, "proposal": id, "target": TARGET, "repository": ".",
            "branch": BRANCH, "base": HEAD, "result": CANDIDATE, "outcome": "already-published"})
    );
    delivered(&provider, &id, CANDIDATE).await;
    assert_eq!(calls_with(&provider, "commit ").len(), 1, "nothing is committed again");
    assert_eq!(calls_with(&provider, "label ").len(), 1, "the branch moves once");
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(MERGED));
    assert_eq!(provider.target.calls().len(), 1, "nothing is built again");
}

// Another run completing the change with another delivery just after a
// retry reads it wins: the retry's completion is refused, naming the
// published commit. The other delivery's commit, which the result branch
// does not hold, confirms nothing to a later retry.
#[tokio::test]
async fn completed_while_resuming() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    provider.faults.interrupt("change.1");
    refuse(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;

    completed_after_read(&provider, 1, &id, ELSEWHERE).await;
    let absent = unloadable(&provider);
    let envelope = refuse(&provider, &building(&id, &absent), 5, "change-moved").await;
    assert_text(
        &envelope,
        "message",
        &format!("published `{CANDIDATE}` to `{BRANCH}`, but change 1 was not completed"),
    );
    delivered(&provider, &id, ELSEWHERE).await;

    let envelope = fail(&provider, &building(&id, &absent), 1, "change-closed").await;
    for named in [ELSEWHERE, "does not hold it", "cannot be confirmed"] {
        assert_text(&envelope, "message", named);
    }
    assert_eq!(provider.target.calls().len(), 1, "nothing is built again");
}

// A change regrouped just after a retry reads it keeps the regrouping: the
// retry's completion over the version it read is refused, naming the
// published commit. Once abandoned, the change stays closed whatever the
// result branch holds.
#[tokio::test]
async fn regrouped_while_resuming() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    provider.faults.interrupt("change.1");
    refuse(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;

    let regrouped = regrouped(&saved_change(&provider.storage, 1).await["request"]);
    written_after_read(&provider, 1, &regrouped).await;
    let absent = unloadable(&provider);
    let envelope = refuse(&provider, &building(&id, &absent), 5, "change-moved").await;
    assert_text(
        &envelope,
        "message",
        &format!("published `{CANDIDATE}` to `{BRANCH}`, but change 1 was not completed"),
    );
    assert_text(&envelope, "hint", "the result branch moved");
    let change = saved_change(&provider.storage, 1).await;
    assert_eq!((&change["request"], &change["state"]), (&regrouped, &json!("Open")));

    cli_ok(&provider, &["emery", "change", CHANGE, "--abandon", "--config", PROJECT_CONFIG]).await;
    let envelope = fail(&provider, &building(&id, &absent), 1, "change-closed").await;
    assert_text(&envelope, "message", "change 1 is abandoned");
    assert_eq!(provider.target.calls().len(), 1, "nothing is built again");
}

// A commit on the result branch carrying the change's receipt, but whose
// parent and `spec/` resolve to another proposal, as after a rebase, proves
// nothing: the run stops, naming the commit and both proposals, before any
// adapter loads.
#[tokio::test]
async fn rebased_receipt() {
    let provider = over_result(CURRENT_SPEC, CURRENT_DESIGN);
    let current = [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS];
    let id = approved(
        &provider,
        ".",
        PUBLISHED,
        current,
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
    .await;
    let digest = saved_change(&provider.storage, 1).await["digest"].clone();
    provider.vcs.commit_with_parents(".", &entry(HEAD, "the seed"), &[]);
    provider.vcs.commit_with_parents(".", &entry(PUBLISHED, &receipt(&id, &digest)), &[HEAD]);
    let absent = unloadable(&provider);

    let envelope = fail(&provider, &building(&id, &absent), 1, "bad_request").await;

    let resolved = proposal_contracts(TARGET, HEAD, current);
    for named in [PUBLISHED, id.as_str(), resolved.as_str(), "cannot be established"] {
        assert_text(&envelope, "message", named);
    }
    assert_eq!(provider.target.calls().len(), 0, "nothing is built");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);

    // recorded as the change's delivery, it confirms nothing either
    complete_change(&provider.storage, 1, &id, PUBLISHED).await;
    let envelope = fail(&provider, &building(&id, &absent), 1, "change-closed").await;
    for named in [PUBLISHED, resolved.as_str(), "cannot be confirmed"] {
        assert_text(&envelope, "message", named);
    }
}

// Receipt lines quoted in a commit's body, outside its trailer block or
// beside prose in its last paragraph, are no receipt: the build goes the
// ordinary way. Recorded as the change's delivery, that commit confirms
// nothing.
#[tokio::test]
async fn quoted_receipt() {
    let quotes: [fn(&str) -> String; 2] = [
        |trailers| format!("An operator's commit\n\n{trailers}\n\nFollow-up edits."),
        |trailers| {
            format!("An operator's commit\n\nQuoted from the build:\n{trailers}\nFollow-up edits.")
        },
    ];
    for quote in quotes {
        let provider = over_result(CURRENT_SPEC, CURRENT_DESIGN);
        let id = quoting(&provider, quote).await;
        committing(&provider, TREE);
        cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;
        assert_eq!(provider.target.calls().len(), 1, "the build runs");
        delivered(&provider, &id, CANDIDATE).await;
    }

    let provider = over_result(CURRENT_SPEC, CURRENT_DESIGN);
    let id = quoting(&provider, quotes[0]).await;
    complete_change(&provider.storage, 1, &id, PUBLISHED).await;
    let envelope =
        fail(&provider, &building(&id, &unloadable(&provider)), 1, "change-closed").await;
    for named in [PUBLISHED, "carries no receipt of that delivery"] {
        assert_text(&envelope, "message", named);
    }
}

// Change 1 approved over `PUBLISHED`, an operator's commit over `HEAD` whose
// message `quote` makes of the change's receipt trailers; returns the
// proposal's id.
async fn quoting(provider: &Provider, quote: fn(&str) -> String) -> String {
    let id = approved(
        provider,
        ".",
        PUBLISHED,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
    .await;
    let digest = saved_change(&provider.storage, 1).await["digest"].clone();
    let message = receipt(&id, &digest);
    let (_, trailers) = message.split_once("\n\n").expect("a receipt's trailer block");
    let quoted = quote(trailers);
    provider.vcs.commit_with_parents(".", &entry(HEAD, "the seed"), &[]);
    provider.vcs.commit_with_parents(".", &entry(PUBLISHED, &quoted), &[HEAD]);
    id
}

// A retirement over an existing result, with no contract edited, keeps the
// untouched requirement and no decision: the retirement is judged as a
// whole, by a check of its old record, the kept requirement as a whole, and
// the JSON receipt names where the result branch now stands.
#[tokio::test]
async fn published_over_result() {
    let provider = over_result(PROPOSED_SPEC, PROPOSED_DESIGN);
    let spec = without(PROPOSED_SPEC, "requirements", |record| record["id"] != "REQ-003");
    let id = approved(
        &provider,
        ".",
        PUBLISHED,
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
        [&spec, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
    .await;
    committing(&provider, TREE);

    let resp = cli_ok(&provider, &building_json(&id, PROJECT_CONFIG)).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    assert_eq!(operations(assignment), [(Action::Retire, "REQ-003", true)]);
    assert_eq!(assignment.keep, ["REQ-002"], "a later build keeps each untouched requirement");
    assert_eq!(assignment.base, PUBLISHED);
    provider.vcs.assert_subsequence(
        &[format!("add . {TREE} {PUBLISHED}"), format!("remove {TREE}")],
        "the tree is cut at the published tip",
    );

    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["proposal"], id.as_str(), "{envelope}");
    assert_eq!(envelope["base"], PUBLISHED, "{envelope}");
    assert_eq!(envelope["result"], CANDIDATE);
    assert_eq!(envelope["change"], 1, "{envelope}");
    assert_eq!(envelope["outcome"], "published", "{envelope}");
    assert_eq!(envelope["changes"], json!([{"operation": "retire", "id": "REQ-003"}]));
    assert_eq!(envelope["keep"], json!(["REQ-002"]), "{envelope}");
    assert_eq!(envelope["unproven"], json!(["REQ-002"]), "the retired one is not: {envelope}");
    assert_eq!(envelope["covered"], json!(["REQ-003", "REQ-002"]), "{envelope}");
    let checks = envelope["checks"].as_array().expect("checks");
    assert_eq!(checks.len(), 2, "{envelope}");
    assert_eq!(checks[0]["obligation"], "REQ-003");
    assert!(checks[0].get("scenario").is_none(), "a retirement is judged whole: {envelope}");
    assert_eq!(checks[1]["obligation"], "REQ-002");
    assert!(checks[1].get("scenario").is_none(), "a kept requirement is judged whole: {envelope}");
    assert_eq!(
        calls_with(&provider, "label "),
        [format!("label {TREE} {BRANCH} {CANDIDATE} matches({PUBLISHED})")]
    );
}

// A proposal that changes one decision alone assigns that change, keeps
// every requirement, and the verification judges the decision, then each
// kept requirement as a whole.
#[tokio::test]
async fn decision_only() {
    let provider = over_result(CURRENT_SPEC, CURRENT_DESIGN);
    let id = approved(
        &provider,
        ".",
        PUBLISHED,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [CURRENT_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
    .await;

    cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    assert_eq!(operations(assignment), [(Action::Change, "ADR-001", true)]);
    assert_eq!(assignment.specification.requirements.len(), 3, "the proposed specification whole");
    assert_eq!(assignment.keep, ["REQ-001", "REQ-002", "REQ-003"], "no decision is kept");
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert_eq!(
        judged,
        ["`ADR-001`", "`REQ-001`", "`REQ-002`", "`REQ-003`"],
        "the decision, then each kept requirement whole"
    );
}

// A new target is built like any other, in a working copy of its repository
// cut at the first commit `change` gave it, which the adapter first
// initialises and the engine gives an ignore file of its own directory. The
// candidate is a commit over that first one, verified in a clean copy cut
// at it once the build's tree is gone. No second repository is made.
#[tokio::test]
async fn bootstrap() {
    let provider = Provider::idle();
    provider.started(TARGET);
    // a new target's additions are numbered from the first
    let spec = String::from_utf8_lossy(PROPOSED_SPEC)
        .replace("REQ-002", "REQ-001")
        .replace("REQ-003", "REQ-002");
    let id = approved(
        &provider,
        CREATED_REPO,
        HEAD,
        [EMPTY_SPEC, EMPTY_DESIGN, EMPTY_CONTRACTS],
        [spec.as_bytes(), PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
    .await;
    committing(&provider, TREE);

    let resp = cli_ok(&provider, &building_json(&id, CREATED_CONFIG)).await;

    let inits = provider.target.inits();
    assert_eq!(inits, [INIT_LEND], "the init is lent its working copy");
    let (_, assignment, tree) = &provider.target.calls()[0];
    assert_eq!(tree, LEND, "the build is lent its working copy");
    assert_eq!(assignment.base, HEAD);
    assert!(assignment.keep.is_empty(), "an empty specification keeps nothing: {assignment:?}");
    let verifies = provider.target.verifies();
    assert_eq!(verifies[0].1, LEND, "the verification is lent its own copy");
    assert_eq!(
        operations(assignment),
        [
            (Action::Add, "REQ-001", false),
            (Action::Add, "REQ-002", false),
            (Action::Add, "ADR-001", false)
        ]
    );
    provider.vcs.assert_subsequence(
        &[
            format!("add {CREATED_REPO} {TREE} {HEAD}"),
            format!("pending {TREE}"),
            format!("pending {TREE}"),
            format!("commit {TREE} Build proposal {id}"),
            format!("remove {TREE}"),
            format!("add {CREATED_REPO} {TREE} {CANDIDATE}"),
            format!("pending {TREE}"),
            format!("remove {TREE}"),
        ],
        "a working copy is cut at the first commit, initialised, built, committed, and verified \
         in a copy of the candidate",
    );
    assert_eq!(calls_with(&provider, "commit "), [format!("commit {TREE} Build proposal {id}")]);
    assert_eq!(calls_with(&provider, "init "), [] as [String; 0], "no repository is made");
    assert_eq!(
        calls_with(&provider, "label "),
        [format!("label {TREE} {BRANCH} {CANDIDATE} absent")]
    );
    assert!(!provider.files.stands(TREE), "both trees are removed");

    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["proposal"], id.as_str(), "{envelope}");
    assert_eq!(envelope["base"], HEAD, "{envelope}");
    assert_eq!(envelope["initialised"], json!([".gitignore"]), "{envelope}");
    assert_eq!(envelope["result"], CANDIDATE, "{envelope}");
}

// A milestone opened from a larger change is built by its own proposal ID
// through the unchanged build, and its receipt names the milestone. The
// larger change's proposal ID is refused for it.
#[tokio::test]
async fn milestone_built() {
    let provider = Provider::idle();
    provider.started(TARGET);
    provider.vcs.commit_with_parents(CREATED_REPO, &entry(HEAD, "the target"), &[]);
    let config = provider.write_project(
        "planned.toml",
        "[target]\nadapter = \"acme:builder@2.1.0\"\n\n[plan]\nbudget = 1\n",
    );
    let added = |id: &str, subject: &str| {
        json!({"id": id, "subject": subject, "statement": format!("A caller can {subject}."),
            "scenarios": [{"id": "SCN-001", "name": "Use it", "given": [],
                "when": format!("a caller uses {subject}"), "then": ["it answers"]}]})
    };
    let larger = json!({
        "target": TARGET, "authored-at": HEAD, "title": "Greet", "intent": "Greet callers.",
        "base": {"requirements": [], "decisions": [], "contracts": []},
        "proposed": {"requirements": [added("REQ-NEW-1", "greeting.hello"),
            added("REQ-NEW-2", "farewell.bye")], "decisions": [], "contracts": []},
        "work-items": [{"id": "greet", "title": "Greet", "description": "Greet.",
            "records": ["REQ-NEW-1", "REQ-NEW-2"]}],
        "citations": [],
    });
    save_change(&provider.storage, &larger).await;
    cli_ok(&provider, &["emery", "change", "1", "--milestone", "--config", &config]).await;
    let proposal = |id: &'static str| {
        let (provider, config) = (&provider, &config);
        async move {
            let argv = ["emery", "--format", "json", "show", "change", id, "--config", config];
            let review: Value =
                serde_json::from_slice(&cli_ok(provider, &argv).await.stdout).expect("JSON");
            review["revision"].as_str().expect("a proposal").to_owned()
        }
    };
    let (whole, own) = (proposal("1").await, proposal("2").await);
    let building = |proposal: &str| {
        ["emery", "build", "--change", "2", "--proposal", proposal, "--config", &config]
            .map(str::to_owned)
    };

    // the larger change's approval is another proposal
    let argv = building(&whole);
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    fail(&provider, &argv, 1, "proposal-stale").await;
    assert!(provider.target.calls().is_empty(), "no adapter runs");

    committing(&provider, TREE);
    let argv = building(&own);
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    cli_ok(&provider, &argv).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    assert_eq!(operations(assignment), [(Action::Add, "REQ-001", false)]);
    let milestone = saved_change(&provider.storage, 2).await;
    let digest = milestone["digest"].as_str().expect("a digest");
    assert_eq!(
        provider.vcs.messages(),
        [format!(
            "Build proposal {own}\n\nEmery-Proposal: {own}\nEmery-Store: local\nEmery-Change: \
             2\nEmery-Request: {digest}"
        )]
    );
    assert_eq!(milestone["state"]["Completed"]["commit"], CANDIDATE, "{milestone}");
    assert_eq!(saved_change(&provider.storage, 1).await["state"], "Open");
}

// A repository the engine keeps that already holds a specification, with no
// result branch, is a first build over an existing one, not a new target: the
// records the change list leaves alone are kept, and nothing is
// initialised over the code that stands there.
#[tokio::test]
async fn first_build_created() {
    let provider = holding(CURRENT_SPEC, CURRENT_DESIGN);
    provider.vcs.mark_ready(CREATED_REPO);
    let id = approved(
        &provider,
        CREATED_REPO,
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
    .await;
    committing(&provider, TREE);

    let resp = cli_ok(&provider, &building_json(&id, CREATED_CONFIG)).await;

    assert_eq!(
        provider.target.inits(),
        [] as [String; 0],
        "an existing specification is not scaffolded"
    );
    let (_, assignment, tree) = &provider.target.calls()[0];
    assert_eq!(tree, LEND, "the build is lent its working copy");
    assert_eq!(assignment.base, HEAD);
    assert_eq!(assignment.keep, ["REQ-003"], "the untouched record is kept");
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert!(envelope.get("initialised").is_none(), "{envelope}");
    assert_eq!(calls_with(&provider, "init "), [] as [String; 0], "no repository is made");
}

// A build that fails upstream is put once more, in a fresh tree: the first
// removed, and the same name claimed again.
#[tokio::test]
async fn build_retried() {
    let (provider, id) = order_export().await;
    provider.target.fails(bad_gateway!("the model's upstream refused"));

    cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;

    assert_eq!(provider.target.calls().len(), 2);
    assert_eq!(provider.target.verifies().len(), 1);
    provider.vcs.assert_subsequence(
        &[
            format!("add . {TREE} {HEAD}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {HEAD}"),
            format!("remove {TREE}"),
        ],
        "the failed attempt's tree is removed before a fresh one is cut",
    );
}

// A tree an earlier or a concurrent run holds is never removed or reused:
// the build claims the next name beside it, and leaves it as it stood.
#[tokio::test]
async fn tree_beside_left() {
    let (provider, id) = order_export().await;
    provider.files.holds(TREE, "notes.md", "an earlier run's tree\n");

    cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;

    let (_, _, tree) = &provider.target.calls()[0];
    assert_eq!(tree, LEND, "the build is lent the tree it claimed");
    provider.vcs.assert_subsequence(
        &[format!("add . {NEXT_TREE} {HEAD}"), format!("remove {NEXT_TREE}")],
        "the build claims the next name",
    );
    assert_eq!(calls_with(&provider, &format!("remove {TREE}")), [] as [String; 0]);
    assert_eq!(provider.files.read_at(TREE, "notes.md"), b"an earlier run's tree\n");
}

// A build that moved the tree's head, as a commit its shell made would, is
// refused before its changes are read against another commit than the
// base: both commits named, nothing verified, and the tree left.
#[tokio::test]
async fn head_moved() {
    let (provider, id) = order_export().await;
    let moved = "feedface0123456789abcdef0123456789abcdef";
    // the host's `open` of the tree reads its head before the engine does
    for _ in 0..2 {
        provider.vcs.heads.script(TREE, Ok(moved.to_owned()));
    }

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;

    assert_text(
        &envelope,
        "message",
        &format!(
            "after the build, the tree's head is `{moved}`, where it was cut at `{HEAD}`: \
             `acme:builder` made or moved commits of its own"
        ),
    );
    assert_text(&envelope, "message", &format!("the tree is left for inspection at `{TREE}`"));
    assert!(provider.target.verifies().is_empty(), "nothing is verified");
    assert_eq!(calls_with(&provider, &format!("pending {TREE}")), [] as [String; 0]);
    assert_eq!(calls_with(&provider, &format!("remove {TREE}")), [] as [String; 0]);
}

// A verification may write its checks' own output, a file the build's tree
// did not hold, which is discarded with the tree.
#[tokio::test]
async fn verify_output() {
    let (mut provider, id) = order_export().await;
    provider.target.writes = files(&[("src/exports.mjs", "export const count = 2;\n")]);
    let built = [change("src/exports.mjs", ChangeKind::Added)];
    let verified = [change("coverage/report.txt", ChangeKind::Added)];
    pending(&provider, TREE, &built, &verified);

    let resp = cli_ok(&provider, &building_json(&id, PROJECT_CONFIG)).await;

    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["written"], json!(["src/exports.mjs"]), "{envelope}");
}

// The candidate is committed once the build's changes pass the gates, under
// a message naming the proposal, and the verification is lent a working
// copy cut at that commit, not the tree the build wrote in.
#[tokio::test]
async fn candidate_committed() {
    let (mut provider, id) = order_export().await;
    committing(&provider, TREE);
    provider.target.writes = files(&[("src/exports.mjs", "export const count = 2;\n")]);
    provider.vcs.pending.script(TREE, Ok(vec![change("src/exports.mjs", ChangeKind::Added)]));

    let resp = cli_ok(&provider, &building_json(&id, PROJECT_CONFIG)).await;

    let digest = &saved_change(&provider.storage, 1).await["digest"];
    assert_eq!(
        provider.vcs.messages(),
        [receipt(&id, digest)],
        "the candidate names its proposal and the change it delivers"
    );
    provider.vcs.assert_subsequence(
        &[
            format!("add . {TREE} {HEAD}"),
            format!("pending {TREE}"),
            format!("commit {TREE} Build proposal {id}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {CANDIDATE}"),
            format!("head {TREE}"),
            format!("pending {TREE}"),
            format!("remove {TREE}"),
        ],
        "the verification's copy is cut at the candidate and held there",
    );
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(CANDIDATE));
    delivered(&provider, &id, CANDIDATE).await;

    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["result"], CANDIDATE, "{envelope}");
    assert_eq!(
        envelope["written"],
        json!(["src/exports.mjs"]),
        "the specification is not written: {envelope}"
    );
}

#[tokio::test]
async fn build_copy_removal_fails_after_commit() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    provider
        .vcs
        .removes
        .script(TREE, Err(omnia_wasi_vcs::Error::Other("cannot remove copy".into())));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;
    assert_text(&envelope, "message", "cannot remove copy");
    assert_text(&envelope, "message", &format!("candidate `{CANDIDATE}` in repository `.`"));
    assert_text(&envelope, "message", &format!("left for inspection at `{TREE}`"));
    assert!(provider.files.stands(TREE));
    assert_eq!(provider.target.verifies(), []);
}

#[tokio::test]
async fn verification_copy_claim_fails_after_commit() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    provider.vcs.adds.script(TREE, Ok(()));
    provider.vcs.adds.script(TREE, Err(omnia_wasi_vcs::Error::Other("cannot claim copy".into())));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;
    assert_text(&envelope, "message", "cannot claim copy");
    assert_text(&envelope, "message", &format!("candidate `{CANDIDATE}` in repository `.`"));
    assert!(!envelope["message"].as_str().expect("message").contains("left for inspection"));
    assert!(!provider.files.stands(TREE));
    assert_eq!(provider.target.verifies(), []);
}

// On a target's first build, the kept permission rule is judged on the
// candidate like any change: a broken one fails the verdict even when every
// change passes, the line naming it kept, and no result branch is created.
#[tokio::test]
async fn first_build_kept_broken() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    let broken = Verdict {
        checks: vec![
            check("REQ-001", None, Status::Passed, "csv answers 404"),
            check("REQ-002", Some("SCN-001"), Status::Passed, "ok"),
            check("REQ-002", Some("SCN-002"), Status::Passed, "count of 2"),
            check("REQ-002", Some("SCN-003"), Status::Passed, "count of 0"),
            check("ADR-001", None, Status::Passed, "integer orderCount"),
            check("REQ-003", None, Status::Failed, "a denied operator received orders"),
        ],
    };
    // the repair breaks the rule too
    provider.target.verdict(Ok(broken.clone()));
    provider.target.verdict(Ok(broken));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "verify-failed").await;

    assert_text(
        &envelope,
        "message",
        &format!(
            "the verification of proposal `{id}` did not pass:\n- `REQ-003` (kept): `count` \
             failed: a denied operator received orders"
        ),
    );
    let detail = &envelope["detail"];
    assert_eq!(detail["checks"][5]["status"], "failed", "{detail}");
    assert_eq!(detail["checks"].as_array().map(Vec::len), Some(6), "every check: {detail}");
    assert_eq!(detail["unjudged"], json!([]), "{detail}");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "no result branch is created");
}

// The JSON export changed alone over a published result, with the same
// design and the contracts `examples` on both sides: the permission is
// untouched, and no definition is edited. Returns the proposal's id.
async fn export_changed(examples: &[Value]) -> (Provider, String) {
    let published = without(CURRENT_SPEC, "requirements", |record| record["id"] != "REQ-001");
    exported([&published, CURRENT_DESIGN], examples, [PROPOSED_SPEC, CURRENT_DESIGN], examples)
        .await
}

// A passing check of each scenario of the changed JSON export.
fn export_checks() -> Vec<Check> {
    ["SCN-001", "SCN-002", "SCN-003"]
        .map(|scenario| check("REQ-002", Some(scenario), Status::Passed, "ok"))
        .into()
}

// Over a result, the permission the change leaves untouched is kept and
// judged as a whole: a broken one fails the verdict though every check of
// the change passes, in the build and its repair, the line naming it kept,
// and nothing publishes or completes.
#[tokio::test]
async fn later_build_kept_broken() {
    let (provider, id) = export_changed(&[]).await;
    let broken = check("REQ-003", None, Status::Failed, "a denied operator received orders");
    let mut checks = export_checks();
    checks.push(broken.clone());

    let (envelope, handed) = refused_twice(&provider, &id, checks).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    assert_eq!(operations(assignment), [(Action::Change, "REQ-002", true)]);
    assert_eq!(assignment.keep, ["REQ-003"], "the untouched requirement, no decision");
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert_eq!(
        judged,
        [
            "`REQ-002` scenario `SCN-001`",
            "`REQ-002` scenario `SCN-002`",
            "`REQ-002` scenario `SCN-003`",
            "`REQ-003`",
        ]
    );
    assert_text(
        &envelope,
        "message",
        "- `REQ-003` (kept): `count` failed: a denied operator received orders",
    );
    assert_eq!(handed, [Failure::Check(broken)], "the repair is handed the kept failure");
    let detail = &envelope["detail"];
    assert_eq!(detail["failed"], json!([3]), "{detail}");
    assert_eq!(detail["checks"][3]["obligation"], "REQ-003", "{detail}");
    assert_eq!(detail["unjudged"], json!([]), "{detail}");
    assert_eq!(saved_change(&provider.storage, 1).await["state"], json!("Open"));
}

// Over a result, a verdict with no check of the untouched permission fails
// naming it as having none, though every check of the change passes.
#[tokio::test]
async fn later_build_kept_unjudged() {
    let (provider, id) = export_changed(&[]).await;

    let (envelope, handed) = refused_twice(&provider, &id, export_checks()).await;

    assert_text(&envelope, "message", "- `REQ-003` (kept) has no check");
    assert_eq!(
        handed,
        [Failure::Unjudged {
            obligation: "REQ-003".to_owned(),
            scenario: None,
            contract: None,
            example: None,
        }]
    );
    assert_eq!(envelope["detail"]["unjudged"], json!([{"obligation": "REQ-003"}]));
    assert_eq!(envelope["detail"]["failed"], json!([]), "{envelope}");
    assert_eq!(saved_change(&provider.storage, 1).await["state"], json!("Open"));
}

// Over a result, the permission's recorded example, unchanged on both
// sides, is replayed through the kept requirement, read from the proposed
// specification; its contract is not kept, and no ordinary check cites it.
// With every ordinary check passing, a failed or missing replay fails the
// run, and nothing publishes.
#[tokio::test]
async fn later_build_kept_replay() {
    let (provider, id) = export_changed(&[denied()]).await;
    let mut checks = export_checks();
    checks.push(check("REQ-003", None, Status::Passed, "403, no orders"));
    let failed = replay("REQ-003", "CON-001", Status::Failed, "expected 403, got 200");
    let mut replayed = checks.clone();
    replayed.push(failed.clone());

    let (envelope, handed) = refused_twice(&provider, &id, replayed).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    assert_eq!(assignment.keep, ["REQ-003"], "the example's contract is not kept");
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert_eq!(
        judged,
        [
            "`REQ-002` scenario `SCN-001`",
            "`REQ-002` scenario `SCN-002`",
            "`REQ-002` scenario `SCN-003`",
            "`REQ-003`",
            "`REQ-003` example `CON-001`",
        ],
        "no contract citation is asked"
    );
    assert_text(
        &envelope,
        "message",
        "- `REQ-003` example `CON-001` (kept): `two orders` failed: expected 403, got 200",
    );
    assert_eq!(handed, [Failure::Check(failed)], "the repair is handed the replay");
    assert_eq!(envelope["detail"]["failed"], json!([4]), "the replay alone failed");

    // no replay at all
    let (provider, id) = export_changed(&[denied()]).await;

    let (envelope, handed) = refused_twice(&provider, &id, checks).await;

    assert_text(&envelope, "message", "- `REQ-003` example `CON-001` (kept) has no check");
    assert_eq!(
        handed,
        [Failure::Unjudged {
            obligation: "REQ-003".to_owned(),
            scenario: None,
            contract: None,
            example: Some("CON-001".to_owned()),
        }]
    );
    assert_eq!(
        envelope["detail"]["unjudged"],
        json!([{"obligation": "REQ-003", "example": "CON-001"}])
    );
}

// --- refusals ---

// A verification that changed a file the candidate tracks, the build's or
// the base's, is refused whatever it answered, each path named; the tree is
// left for inspection on the candidate, and nothing moves.
#[tokio::test]
async fn verify_wrote() {
    let (mut provider, id) = order_export().await;
    committing(&provider, TREE);
    provider.target.writes = files(&[("src/exports.mjs", "export const count = 2;\n")]);
    provider.target.verify_writes = files(&[("src/exports.mjs", "export const count = 0;\n")]);
    let built = [change("src/exports.mjs", ChangeKind::Added)];
    let verified = [
        change("README.md", ChangeKind::Modified),
        change("src/exports.mjs", ChangeKind::Modified),
    ];
    pending(&provider, TREE, &built, &verified);

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "verify-failed").await;

    assert_text(
        &envelope,
        "message",
        &format!(
            "the verification of proposal `{id}` changed the tree it judged, so its verdict is \
             refused:\n- README.md\n- src/exports.mjs"
        ),
    );
    assert_text(
        &envelope,
        "message",
        &format!(
            "the tree is left for inspection at `{TREE}`\n\ncandidate `{CANDIDATE}` in repository `.`"
        ),
    );
    assert_text(&envelope, "hint", ".emery/vcs/worktrees/");
    assert_eq!(
        envelope["detail"],
        json!({"proposal": id, "base": HEAD, "candidate": CANDIDATE, "repository": ".",
            "tree": TREE, "rewritten": ["README.md", "src/exports.mjs"]})
    );
    // the build's tree, once committed, and never the candidate's copy
    assert_eq!(calls_with(&provider, &format!("remove {TREE}")).len(), 1);
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "no branch moves");
}

// A verdict that does not pass is repaired once: a second build in a fresh
// tree at the base, holding what the first wrote and handed the verdict's
// failures, committed as a second candidate. Only that candidate is
// verified again and published.
#[tokio::test]
async fn verify_repaired() {
    let (mut provider, id) = order_export().await;
    // a file of the base, laid in every tree cut at it
    provider.files.holds(TREE, "src/old.mjs", "export const legacy = true;\n");
    provider.files.purge(TREE);
    provider.target.writes = files(&[("src/exports.mjs", "export const count = 2;\n")]);
    let built =
        [change("src/exports.mjs", ChangeKind::Added), change("src/old.mjs", ChangeKind::Deleted)];
    pending(&provider, TREE, &built, &[]);
    pending(&provider, TREE, &built, &[]);
    committing(&provider, TREE);
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    let failed = Verdict {
        checks: vec![check(
            "REQ-002",
            Some("SCN-002"),
            Status::Failed,
            "expected count 2, got undefined",
        )],
    };
    provider.target.verdict(Ok(failed.clone()));

    let resp = cli_ok(&provider, &building_json(&id, PROJECT_CONFIG)).await;

    // two builds, the repair handed the first verdict's failures
    let calls = provider.target.calls();
    assert_eq!(calls.len(), 2, "a build and its repair");
    assert_eq!(provider.target.verifies().len(), 2, "each candidate is verified");
    let assignment = &calls[0].1;
    let handed = provider.target.handed();
    assert_eq!(handed[0].0, [] as [Failure; 0], "a first build is handed no failures");
    let failures = failed.failures(assignment);
    assert_eq!(failures[0], Failure::Check(failed.checks[0].clone()));
    assert_eq!(handed[1].0, failures, "the repair is handed why the verdict did not pass");

    // the repair's tree is cut at the base and holds what the first build left
    let (first, repair) = (&handed[0].1, &handed[1].1);
    assert!(first.contains(&"src/old.mjs".to_owned()), "{first:?}");
    assert!(!first.contains(&"src/exports.mjs".to_owned()), "{first:?}");
    assert!(repair.contains(&"src/exports.mjs".to_owned()), "the written file: {repair:?}");
    assert!(!repair.contains(&"src/old.mjs".to_owned()), "the deleted file: {repair:?}");
    provider.vcs.assert_subsequence(
        &[
            format!("add . {TREE} {HEAD}"),
            format!("commit {TREE} Build proposal {id}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {CANDIDATE}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {HEAD}"),
            format!("commit {TREE} Build proposal {id}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {REPAIRED}"),
            format!("label {TREE} {BRANCH} {REPAIRED} absent"),
            format!("remove {TREE}"),
        ],
        "the failed candidate's tree and copy go before the repair's tree is cut at the base",
    );
    let first = receipt(&id, &saved_change(&provider.storage, 1).await["digest"]);
    assert_eq!(provider.vcs.messages(), [first.clone(), format!("{first}\nEmery-Attempt: 2")]);

    // only the repair is published
    assert_eq!(calls_with(&provider, "label ").len(), 1, "one publication");
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(REPAIRED));
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["result"], REPAIRED, "{envelope}");
    delivered(&provider, &id, REPAIRED).await;
    let checks = envelope["checks"].as_array().expect("the checks");
    assert_eq!(checks.len(), assignment.judged().len(), "the repair's passing checks: {envelope}");
    assert!(checks.iter().all(|check| check["status"] == "passed"), "{envelope}");
    assert_eq!(envelope["written"], json!(["src/exports.mjs", "src/old.mjs"]), "{envelope}");
}

// An upstream failure in the repair's build is retried within the repair: a
// fresh tree at the base is given what the failed candidate carried again,
// and the build is handed the same failures. The retry is no second repair.
#[tokio::test]
async fn repair_retried() {
    let (mut provider, id) = order_export().await;
    provider.files.holds(TREE, "src/old.mjs", "export const legacy = true;\n");
    provider.files.purge(TREE);
    provider.target.writes = files(&[("src/exports.mjs", "export const count = 2;\n")]);
    let built =
        [change("src/exports.mjs", ChangeKind::Added), change("src/old.mjs", ChangeKind::Deleted)];
    pending(&provider, TREE, &built, &[]);
    pending(&provider, TREE, &built, &[]);
    committing(&provider, TREE);
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    let failed = Verdict {
        checks: vec![check(
            "REQ-002",
            Some("SCN-002"),
            Status::Failed,
            "expected count 2, got undefined",
        )],
    };
    provider.target.verdict(Ok(failed.clone()));
    provider.target.reports();
    provider.target.fails(bad_gateway!("the model's upstream refused"));

    cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;

    let handed = provider.target.handed();
    assert_eq!(handed.len(), 3, "a build, then the repair and its retry");
    assert_eq!(provider.target.verifies().len(), 2, "each candidate is verified");
    let failures = failed.failures(&provider.target.calls()[0].1);
    assert_eq!(failures[0], Failure::Check(failed.checks[0].clone()));
    for (failed, held) in &handed[1..] {
        assert_eq!(failed, &failures, "each repair attempt is handed the same failures");
        assert!(held.contains(&"src/exports.mjs".to_owned()), "the written file: {held:?}");
        assert!(!held.contains(&"src/old.mjs".to_owned()), "the deleted file: {held:?}");
    }
    provider.vcs.assert_subsequence(
        &[
            format!("commit {TREE} Build proposal {id}"),
            format!("add . {TREE} {CANDIDATE}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {HEAD}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {HEAD}"),
            format!("commit {TREE} Build proposal {id}"),
            format!("add . {TREE} {REPAIRED}"),
            format!("label {TREE} {BRANCH} {REPAIRED} absent"),
        ],
        "the repair's failed tree goes before a fresh one is cut at the base",
    );
    assert_eq!(calls_with(&provider, "commit ").len(), 2, "two candidates");
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(REPAIRED));
}

// A repair that ends on another error says why the candidate it repaired
// did not pass, since that candidate's copy is gone.
#[tokio::test]
async fn repair_refused() {
    let (provider, id) = order_export().await;
    committing(&provider, TREE);
    provider.target.verdict(Ok(Verdict {
        checks: vec![check(
            "REQ-002",
            Some("SCN-002"),
            Status::Failed,
            "expected count 2, got undefined",
        )],
    }));
    provider.target.reports();
    provider.target.fails(bad_request!("the layout cannot hold the repair"));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "bad_request").await;

    assert_text(&envelope, "message", "the layout cannot hold the repair");
    assert_text(
        &envelope,
        "message",
        &format!(
            "the repair of candidate `{CANDIDATE}` in repository `.`\n\nthe verification of \
             candidate `{CANDIDATE}` did not pass:\n- `REQ-002` scenario `SCN-002`: `count` \
             failed: expected count 2, got undefined"
        ),
    );
    assert_eq!(provider.target.calls().len(), 2, "a build and its refused repair");
    assert_eq!(provider.target.verifies().len(), 1, "the repair is not verified");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "no branch moves");
}

// A proposal that changes a contract assigns the change with the contract
// as the base held it, the proposed definition verbatim beside it, and the
// verification must judge the contract as it judges a decision. Over a
// result, every requirement is kept, though no operation names it, and
// judged scenario by scenario, against the contract only where it applies;
// the standing decision is kept and judged too.
#[tokio::test]
async fn changed_contract() {
    let provider = over_result(CURRENT_SPEC, CURRENT_DESIGN);
    provider.files.holds_bytes(REVISION, "spec/contracts.json", TARIFF.as_bytes());
    let changed = TARIFF.replace("| integer |", "| integer, never null |");
    let id = approved(
        &provider,
        ".",
        PUBLISHED,
        [CURRENT_SPEC, CURRENT_DESIGN, TARIFF.as_bytes()],
        [CURRENT_SPEC, CURRENT_DESIGN, changed.as_bytes()],
    )
    .await;
    committing(&provider, TREE);

    cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;

    let calls = provider.target.calls();
    let (_, assignment, _) = &calls[0];
    assert_eq!(operations(assignment), [(Action::Change, "CON-001", true)]);
    let Some(Item::Contract(old)) = assignment.operations[0].old() else {
        panic!("a contract's change carries the old contract: {assignment:?}");
    };
    assert_eq!(old.content, "| Field | Type |\n| --- | --- |\n| orderCount | integer |\n");
    assert_eq!(
        assignment.specification.contracts[0].content,
        "| Field | Type |\n| --- | --- |\n| orderCount | integer, never null |\n"
    );
    assert_eq!(
        assignment.keep,
        ["REQ-001", "REQ-002", "REQ-003", "ADR-001"],
        "every requirement and the decision are kept"
    );
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert_eq!(
        judged,
        [
            "`CON-001`",
            "`REQ-001` scenario `SCN-001`",
            "`REQ-002` scenario `SCN-001` against `CON-001`",
            "`REQ-003` scenario `SCN-001`",
            "`ADR-001`",
        ]
    );
}

// The delivery outcome every scenario but the standard quote states.
const PRICED: &str = "the price is the tariff's zone A price for up to 2 kg";

fn scenario(id: &str, name: &str, when: &str, then: &str) -> Value {
    json!({"id": id, "name": name, "given": ["a 2 kg parcel to zone A"], "when": when,
        "then": [then]})
}

fn requirement(id: &str, subject: &str, statement: &str, scenarios: &[Value]) -> Value {
    json!({"id": id, "subject": subject, "statement": statement, "scenarios": scenarios})
}

// Quotation, its standard quote stating `standard`, then charge and refund,
// each priced by the tariff.
fn delivery_spec(standard: &str) -> Vec<u8> {
    laid_out(&json!({"requirements": [
        requirement("REQ-001", "delivery.quote", "A customer is quoted a parcel's delivery price.", &[
            scenario("SCN-001", "Quote a parcel", "the customer asks for a quote", PRICED),
            scenario("SCN-002", "Quote the standard parcel", "the customer asks for the standard quote",
                standard),
        ]),
        requirement("REQ-002", "delivery.charge", "A customer is charged the delivery price.", &[
            scenario("SCN-001", "Charge a shipped parcel", "the parcel ships", PRICED),
        ]),
        requirement("REQ-003", "delivery.refund", "A customer is refunded the delivery price.", &[
            scenario("SCN-001", "Refund a cancelled parcel", "the shipment is cancelled", PRICED),
        ]),
    ]}))
}

fn delivery_design() -> Vec<u8> {
    laid_out(&json!({"decisions": [{"id": "ADR-001", "title": "Prices in pence",
        "context": "Every price is stored and compared.",
        "decision": "Hold every price as an integer number of pence.", "consequences": []}]}))
}

// The tariff, `CON-001`, pricing a 2 kg zone A parcel at `pence`.
fn tariff(pence: u32, requirements: &[&str]) -> Value {
    json!({"id": "CON-001", "name": "Delivery tariff",
        "description": "The price of a parcel by zone and weight, in pence.",
        "requirements": requirements,
        "content": format!("| Zone | Up to 2 kg |\n| --- | --- |\n| A | {pence} |\n")})
}

// The rounding rule, `CON-002`, applying to quotation alone.
fn rounding(rule: &str) -> Value {
    json!({"id": "CON-002", "name": "Price rounding", "description": "How a quote rounds.",
        "requirements": ["REQ-001"], "content": rule})
}

fn contracts(records: &[Value]) -> Vec<u8> {
    laid_out(&json!({ "contracts": records }))
}

// The delivery specification `spec` published with the contracts `base`,
// the checkout behind its tip, and change 1 approved turning them into
// `proposed`; returns the proposal's id.
async fn delivery(spec: &[u8], base: &[Value], proposed: &[Value]) -> (Provider, String) {
    let (design, base, proposed) = (delivery_design(), contracts(base), contracts(proposed));
    let provider = over_result(spec, &design);
    provider.files.holds_bytes(REVISION, "spec/contracts.json", &base);
    let id =
        approved(&provider, ".", PUBLISHED, [spec, &design, &base], [spec, &design, &proposed])
            .await;
    committing(&provider, TREE);
    (provider, id)
}

// The tariff raised from 500 to 525 pence over quotation, charge and refund,
// the rounding rule untouched beside it.
async fn tariff_raised(spec: &[u8]) -> (Provider, String) {
    let all = ["REQ-001", "REQ-002", "REQ-003"];
    let rule = rounding("Round half up to the penny.\n");
    delivery(spec, &[tariff(500, &all), rule.clone()], &[tariff(525, &all), rule]).await
}

fn cited(
    obligation: &str, scenario: Option<&str>, contracts: &[&str], status: Status, output: &str,
) -> Check {
    Check {
        name: "price".to_owned(),
        contracts: contracts.iter().map(|&id| id.to_owned()).collect(),
        ..check(obligation, scenario, status, output)
    }
}

// A passing check of each record the raised tariff is judged on, each
// consumer scenario's naming the tariff and expecting its 525 pence.
fn conforming() -> Vec<Check> {
    let passed = Status::Passed;
    vec![
        cited("CON-001", None, &[], passed, "the tariff's zone A row reads 525"),
        cited("REQ-001", Some("SCN-001"), &["CON-001"], passed, "expected 525, quoted 525"),
        cited("REQ-001", Some("SCN-002"), &["CON-001"], passed, "expected 525, quoted 525"),
        cited("REQ-002", Some("SCN-001"), &["CON-001"], passed, "expected 525, charged 525"),
        cited("REQ-003", Some("SCN-001"), &["CON-001"], passed, "expected 525, refunded 525"),
        cited("ADR-001", None, &[], passed, "every price is an integer"),
    ]
}

// `checks`, each decided by the adapter's code, so only a missing replay
// leaves a requirement unproven.
fn in_code(checks: Vec<Check>) -> Vec<Check> {
    checks
        .into_iter()
        .map(|check| Check {
            provenance: Provenance::Code,
            ..check
        })
        .collect()
}

// Builds the raised tariff over `spec`, its build and its repair each
// verified as `checks`; asserts the run ends `verify-failed`, and the repair
// is handed failures, naming each of `lines`, with the documents as proposed
// and no branch moved. Returns the failures the repair was handed.
async fn unconforming(spec: &[u8], checks: Vec<Check>, lines: &[&str]) -> Vec<Failure> {
    let (provider, id) = tariff_raised(spec).await;
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    let reported = serde_json::to_value(&checks).expect("the checks serialise");
    let verdict = Verdict { checks };
    provider.target.verdict(Ok(verdict.clone()));
    provider.target.verdict(Ok(verdict));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "verify-failed").await;

    let (_, assignment, _) = &provider.target.calls()[0];
    let handed = provider.target.handed().pop().expect("the repair").0;
    let described: Vec<String> =
        handed.iter().map(|failure| format!("- {}", failure.describe(assignment))).collect();
    for line in lines {
        assert_text(&envelope, "message", line);
        assert!(described.iter().any(|handed| handed == line), "{line}: {described:#?}");
    }
    // the detail reports every check and each record handed as unjudged
    let unjudged: Vec<Value> = handed
        .iter()
        .filter(|failure| matches!(failure, Failure::Unjudged { .. }))
        .map(|failure| {
            serde_json::to_value(failure).expect("a failure serialises")["unjudged"].take()
        })
        .collect();
    assert_eq!(envelope["detail"]["checks"], reported);
    assert_eq!(envelope["detail"]["unjudged"], json!(unjudged));
    assert_eq!(provider.files.read_at(TREE, "spec/spec.json"), spec, "the scenarios stand");
    assert_eq!(provider.files.read_at(TREE, "spec/design.json"), delivery_design());
    let all = ["REQ-001", "REQ-002", "REQ-003"];
    let proposed = contracts(&[tariff(525, &all), rounding("Round half up to the penny.\n")]);
    assert_eq!(provider.files.read_at(TREE, "spec/contracts.json"), proposed);
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "no branch moves");
    handed
}

// Raising a tariff leaves the text of quotation, charge and refund as it
// was, yet changes what each must charge, so their unchanged scenarios are
// judged against the tariff.
#[tokio::test]
async fn tariff_conformance() {
    let spec = delivery_spec(PRICED);

    // the assignment, and the conforming verdict published
    let (provider, id) = tariff_raised(&spec).await;
    provider.target.verdict(Ok(Verdict {
        checks: in_code(conforming()),
    }));

    let resp = cli_ok(&provider, &building_json(&id, PROJECT_CONFIG)).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    assert_eq!(operations(assignment), [(Action::Change, "CON-001", true)]);
    assert_eq!(assignment.keep, ["REQ-001", "REQ-002", "REQ-003", "ADR-001"]);
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert_eq!(
        judged,
        [
            "`CON-001`",
            "`REQ-001` scenario `SCN-001` against `CON-001`",
            "`REQ-001` scenario `SCN-002` against `CON-001`",
            "`REQ-002` scenario `SCN-001` against `CON-001`",
            "`REQ-003` scenario `SCN-001` against `CON-001`",
            "`ADR-001`",
        ]
    );
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["checks"][3]["contracts"], json!(["CON-001"]), "{envelope}");
    let consumers = json!(["REQ-001", "REQ-002", "REQ-003"]);
    assert_eq!(envelope["unproven"], consumers, "a definition is no replay: {envelope}");
    delivered(&provider, &id, CANDIDATE).await;

    // each piece of evidence missing or not passing
    let mut missing = conforming();
    missing.remove(3);
    let ending = |at: usize, status: Status, output: &str| {
        let mut checks = conforming();
        checks[at].status = status;
        checks[at].output = output.to_owned();
        checks
    };
    let handed = unconforming(
        &spec,
        missing,
        &["- `REQ-002` scenario `SCN-001` against `CON-001` (kept) has no check"],
    )
    .await;
    assert_eq!(
        handed,
        [Failure::Unjudged {
            obligation: "REQ-002".to_owned(),
            scenario: Some("SCN-001".to_owned()),
            contract: Some("CON-001".to_owned()),
            example: None,
        }],
        "the repair is handed the obligation by requirement, scenario and contract"
    );
    let mut unnamed = conforming();
    unnamed[3].contracts.clear();
    let mut alone = conforming();
    alone.retain(|check| check.obligation == "CON-001");
    let mut unproven = ending(0, Status::Unsupported, "tariff tables are not parsed");
    unproven[4].contracts.clear();
    let against = "against `CON-001` (kept)";
    let unjudged = format!("{against} has no check");
    for (checks, lines) in [
        (
            ending(4, Status::Skipped, ""),
            vec![format!("- `REQ-003` scenario `SCN-001` {against}: `price` was skipped")],
        ),
        (
            ending(1, Status::Unsupported, "no quote endpoint"),
            vec![format!(
                "- `REQ-001` scenario `SCN-001` {against}: `price` is unsupported: no quote \
                         endpoint"
            )],
        ),
        (
            ending(2, Status::Failed, "expected 525, quoted 500"),
            vec![format!(
                "- `REQ-001` scenario `SCN-002` {against}: `price` failed: expected 525, \
                         quoted 500"
            )],
        ),
        (unnamed, vec![format!("- `REQ-002` scenario `SCN-001` {unjudged}")]),
        (
            alone,
            vec![
                format!("- `REQ-001` scenario `SCN-001` {unjudged}"),
                format!("- `REQ-001` scenario `SCN-002` {unjudged}"),
                format!("- `REQ-002` scenario `SCN-001` {unjudged}"),
                format!("- `REQ-003` scenario `SCN-001` {unjudged}"),
                "- `ADR-001` (kept) has no check".to_owned(),
            ],
        ),
        (
            unproven,
            vec![
                "- `CON-001`: `price` is unsupported: tariff tables are not parsed".to_owned(),
                format!("- `REQ-003` scenario `SCN-001` {unjudged}"),
            ],
        ),
    ] {
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        unconforming(&spec, checks, &lines).await;
    }
}

// A scenario that still promises the old price of £5.00 contradicts the
// raised tariff: its check fails naming both, the build ends unpublished,
// and the scenario stands as proposed, never rewritten to fit.
#[tokio::test]
async fn tariff_conflict() {
    let mut checks = conforming();
    checks[2].status = Status::Failed;
    checks[2].output = "conflict: `SCN-002` promises £5.00, `CON-001` states 525".to_owned();

    unconforming(
        &delivery_spec("the standard quote is £5.00"),
        checks,
        &["- `REQ-001` scenario `SCN-002` against `CON-001` (kept): `price` failed: conflict: \
         `SCN-002` promises £5.00, `CON-001` states 525"],
    )
    .await;
}

// A tariff the adapter cannot check itself, reported `unsupported`, publishes
// on its consumers' passing checks naming it, and one check naming two
// edited contracts satisfies both.
#[tokio::test]
async fn tariff_unsupported() {
    let spec = delivery_spec(PRICED);
    let all = ["REQ-001", "REQ-002", "REQ-003"];
    let (provider, id) = delivery(
        &spec,
        &[tariff(500, &all), rounding("Round half up to the penny.\n")],
        &[tariff(525, &all), rounding("Round half down to the penny.\n")],
    )
    .await;
    let both = ["CON-001", "CON-002"];
    let passed = Status::Passed;
    provider.target.verdict(Ok(Verdict {
        checks: vec![
            cited("CON-001", None, &[], Status::Unsupported, "tariff tables are not parsed"),
            cited("CON-002", None, &[], passed, "2.505 rounds to 2.50"),
            cited("REQ-001", Some("SCN-001"), &both, passed, "expected 525, quoted 525"),
            cited("REQ-001", Some("SCN-002"), &both, passed, "expected 525, quoted 525"),
            cited("REQ-002", Some("SCN-001"), &["CON-001"], passed, "expected 525, charged 525"),
            cited("REQ-003", Some("SCN-001"), &["CON-001"], passed, "expected 525, refunded 525"),
            cited("ADR-001", None, &[], passed, "every price is an integer"),
        ],
    }));

    cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    let judged = assignment.judged();
    let quoted: Vec<String> =
        judged.iter().filter(|j| j.id == "REQ-001").map(ToString::to_string).collect();
    assert_eq!(
        quoted,
        [
            "`REQ-001` scenario `SCN-001` against `CON-001`",
            "`REQ-001` scenario `SCN-001` against `CON-002`",
            "`REQ-001` scenario `SCN-002` against `CON-001`",
            "`REQ-001` scenario `SCN-002` against `CON-002`",
        ]
    );
    delivered(&provider, &id, CANDIDATE).await;

    // the consumers prove the tariff, but the decision fails
    let (provider, id) = tariff_raised(&spec).await;
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    let mut checks = conforming();
    checks[0] = cited("CON-001", None, &[], Status::Unsupported, "tariff tables are not parsed");
    checks[5] = cited("ADR-001", None, &[], Status::Failed, "a price is fractional");
    let verdict = Verdict { checks };
    provider.target.verdict(Ok(verdict.clone()));
    provider.target.verdict(Ok(verdict));

    let refusal = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "verify-failed").await;
    assert_eq!(refusal["detail"]["checks"][0]["status"], "unsupported");
    assert_eq!(refusal["detail"]["failed"], json!([5]));
    assert_text(&refusal, "message", "`ADR-001` (kept): `price` failed: a price is fractional");
    assert!(!refusal["message"].as_str().expect("message").contains("unsupported"));
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);
}

// An `unsupported` tariff check that names nothing it cannot check fails,
// though every consumer's check naming the tariff passes, and the repair is
// handed it.
#[tokio::test]
async fn tariff_unsupported_unexplained() {
    let mut checks = conforming();
    checks[0].status = Status::Unsupported;
    checks[0].output = " \n".to_owned();
    let blank = checks[0].clone();

    let handed = unconforming(
        &delivery_spec(PRICED),
        checks,
        &["- `CON-001`: `price` is unsupported and names nothing it cannot check"],
    )
    .await;

    assert_eq!(handed, [Failure::Check(blank)], "the repair is handed the unexplained check");
}

// A check naming a contract the proposal does not hold, or one that does not
// apply to the requirement it judges, breaks the verdict gate.
#[tokio::test]
async fn contract_misnamed() {
    let spec = delivery_spec(PRICED);
    let (provider, id) = tariff_raised(&spec).await;
    let mut stray = conforming();
    stray[1].contracts.push("CON-009".to_owned());
    stray[3].contracts.push("CON-002".to_owned());
    provider.target.verdict(Ok(Verdict { checks: stray }));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;

    assert_text(&envelope, "message", "returned an invalid verdict");
    assert_text(&envelope, "message", "names contract `CON-009`, which the proposal does not hold");
    assert_text(
        &envelope,
        "message",
        "names contract `CON-002`, which does not apply to `REQ-002`",
    );
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);
}

// Whatever a contract edit does to its scope, every requirement is kept and
// judged scenario by scenario: one in the edited contract's proposed scope
// against it, and any other, in its old scope, under a retired contract or
// in neither, alone, against the specification the proposal makes current.
// The standing decision is kept and judged on each.
#[tokio::test]
async fn contract_scope() {
    // a case: its name, the contracts before and after, and what is judged
    type Case = (&'static str, Vec<Value>, Vec<Value>, Vec<String>);

    let spec = delivery_spec(PRICED);
    let quote = |against: &str| {
        ["SCN-001", "SCN-002"].map(|scenario| format!("`REQ-001` scenario `{scenario}`{against}"))
    };
    let (charge, refund) = ("`REQ-002` scenario `SCN-001`", "`REQ-003` scenario `SCN-001`");
    let against = " against `CON-001`";
    let cases: [Case; 6] = [
        ("added", vec![], vec![tariff(525, &["REQ-001"])], {
            let mut judged = vec!["`CON-001`".to_owned()];
            judged.extend(quote(against));
            judged.extend([charge.to_owned(), refund.to_owned()]);
            judged
        }),
        ("moved", vec![tariff(500, &["REQ-001"])], vec![tariff(500, &["REQ-002"])], {
            let mut judged = vec!["`CON-001`".to_owned()];
            judged.extend(quote(""));
            judged.extend([format!("{charge}{against}"), refund.to_owned()]);
            judged
        }),
        (
            "narrowed",
            vec![tariff(500, &["REQ-001", "REQ-002"])],
            vec![tariff(500, &["REQ-001"])],
            {
                let mut judged = vec!["`CON-001`".to_owned()];
                judged.extend(quote(against));
                judged.extend([charge.to_owned(), refund.to_owned()]);
                judged
            },
        ),
        ("widened", vec![tariff(500, &["REQ-001"])], vec![tariff(500, &["REQ-001", "REQ-003"])], {
            let mut judged = vec!["`CON-001`".to_owned()];
            judged.extend(quote(against));
            judged.extend([charge.to_owned(), format!("{refund}{against}")]);
            judged
        }),
        ("system-wide", vec![tariff(500, &[])], vec![tariff(525, &[])], {
            let mut judged = vec!["`CON-001`".to_owned()];
            judged.extend(quote(against));
            judged.extend([format!("{charge}{against}"), format!("{refund}{against}")]);
            judged
        }),
        ("retired", vec![tariff(500, &["REQ-001", "REQ-003"])], vec![], {
            let mut judged: Vec<String> = quote("").into();
            judged.extend([charge.to_owned(), refund.to_owned()]);
            judged
        }),
    ];
    for (case, base, proposed, mut expected) in cases {
        let (provider, id) = delivery(&spec, &base, &proposed).await;

        cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;

        let (_, assignment, _) = &provider.target.calls()[0];
        expected.push("`ADR-001`".to_owned());
        let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
        assert_eq!(judged, expected, "{case}");
        assert_eq!(assignment.keep, ["REQ-001", "REQ-002", "REQ-003", "ADR-001"], "{case}");
        delivered(&provider, &id, CANDIDATE).await;
    }
}

// A repair whose verdict does not pass either is `verify-failed`, naming
// each failed or skipped check and each record no check judged of the last
// verdict, the last candidate and the one it repaired; that candidate's copy
// is left, and no branch moves. The first verdict's failures are not named.
#[tokio::test]
async fn verify_failed() {
    let spec = PROPOSED_SPEC;
    let contracts = TARIFF.as_bytes();
    let (provider, id, first) = failing_twice().await;

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "verify-failed").await;

    for line in [
        format!("the verification of proposal `{id}` did not pass:"),
        "- `REQ-002` scenario `SCN-002`: `count` failed: expected count 2, got undefined"
            .to_owned(),
        "- `REQ-003` (kept): `count` was skipped".to_owned(),
        "- `REQ-001` has no check".to_owned(),
        "- `REQ-002` scenario `SCN-001` against `CON-001` has no check".to_owned(),
        "- `REQ-002` scenario `SCN-003` against `CON-001` has no check".to_owned(),
        "- `ADR-001` has no check".to_owned(),
        "- `CON-001` has no check".to_owned(),
        "- `REQ-003` scenario `SCN-001` (kept) has no check".to_owned(),
        format!(
            "the tree is left for inspection at `{TREE}`\n\ncandidate `{REPAIRED}` in repository \
             `.`, which repaired candidate `{CANDIDATE}`"
        ),
    ] {
        assert_text(&envelope, "message", &line);
    }
    let message = envelope["message"].as_str().expect("the message");
    assert!(!message.contains("the first candidate's own failure"), "{message}");
    let against = |scenario: &str| json!({"obligation": "REQ-002", "scenario": scenario, "contract": "CON-001"});
    assert_eq!(
        envelope["detail"],
        json!({
            "proposal": id,
            "base": HEAD,
            "candidate": REPAIRED,
            "repaired": CANDIDATE,
            "repository": ".",
            "tree": TREE,
            "checks": [
                {"name": "count", "obligation": "REQ-002", "scenario": "SCN-002",
                    "command": "npm test", "status": "failed", "provenance": "model",
                    "output": "expected count 2, got undefined"},
                {"name": "count", "obligation": "REQ-003", "command": "npm test",
                    "status": "skipped", "provenance": "model", "output": ""},
            ],
            "failed": [0, 1],
            "unjudged": [
                {"obligation": "REQ-001"},
                against("SCN-001"),
                against("SCN-002"),
                against("SCN-003"),
                {"obligation": "ADR-001"},
                {"obligation": "CON-001"},
                {"obligation": "REQ-003", "scenario": "SCN-001"},
            ],
        })
    );
    let handed = provider.target.handed();
    assert!(handed[1].0.contains(&Failure::Check(first)), "the repair is handed the first verdict");
    assert_eq!(provider.target.calls().len(), 2, "a build and its repair");
    assert_eq!(provider.target.verifies().len(), 2, "two verifications");
    let first = receipt(&id, &saved_change(&provider.storage, 1).await["digest"]);
    assert_eq!(
        provider.vcs.messages(),
        [first.clone(), format!("{first}\nEmery-Attempt: 2")],
        "two candidates, each carrying the receipt"
    );
    assert_eq!(provider.files.read_at(TREE, "spec/spec.json"), spec);
    assert_eq!(provider.files.read_at(TREE, "spec/design.json"), PROPOSED_DESIGN);
    assert_eq!(provider.files.read_at(TREE, "spec/contracts.json"), contracts);
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "no branch moves");
    // each build's tree goes once committed, and the first candidate's copy
    // before the repair; the repair's copy stays
    provider.vcs.assert_subsequence(
        &[
            format!("remove {TREE}"),
            format!("add . {TREE} {CANDIDATE}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {HEAD}"),
            format!("remove {TREE}"),
            format!("add . {TREE} {REPAIRED}"),
        ],
        "each copy is cut after its build's tree is removed",
    );
    assert_eq!(calls_with(&provider, &format!("remove {TREE}")).len(), 3);
    assert!(provider.vcs.calls().ends_with(&[format!("pending {TREE}")]), "the copy stays");

    // the same failure in text is the JSON message and hint, byte for byte
    let (provider, id, _) = failing_twice().await;
    let text = cli(&provider, &building(&id, PROJECT_CONFIG)).await;
    assert_eq!(text.exit, 1);
    let hint = envelope["hint"].as_str().expect("the hint");
    let rendered = format!("error[verify-failed]: {message}\nhint: {hint}\n");
    let stderr = String::from_utf8_lossy(&text.stderr);
    assert!(stderr.ends_with(&rendered), "{stderr}");
}

// The order-export change with a tariff, approved over the project's head,
// whose build and repair both fail verification: the first verdict on its
// own failed check, returned, and the repair's on a failed check, a skipped
// one and the records no check judges.
async fn failing_twice() -> (Provider, String, Check) {
    let provider = holding(CURRENT_SPEC, CURRENT_DESIGN);
    let id = approved(
        &provider,
        ".",
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, TARIFF.as_bytes()],
    )
    .await;
    committing(&provider, TREE);
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    let first = check("REQ-001", None, Status::Failed, "the first candidate's own failure");
    provider.target.verdict(Ok(Verdict {
        checks: vec![first.clone()],
    }));
    provider.target.verdict(Ok(Verdict {
        checks: vec![
            check("REQ-002", Some("SCN-002"), Status::Failed, "expected count 2, got undefined"),
            check("REQ-003", None, Status::Skipped, ""),
        ],
    }));
    (provider, id, first)
}

// The order-export change approved over a published result holding a
// contract, with the export's scenarios reversed and the permission rule,
// which holds an `SCN-001` too, reworded.
async fn reordered() -> (Provider, String) {
    let mut proposed: Value = serde_json::from_slice(PROPOSED_SPEC).expect("the proposed spec");
    proposed["requirements"][0]["scenarios"]
        .as_array_mut()
        .expect("the export's scenarios")
        .reverse();
    proposed["requirements"][1]["statement"] =
        json!("Only an operator with export permission may download any order export.");
    let spec = laid_out(&proposed);

    let provider = over_result(CURRENT_SPEC, CURRENT_DESIGN);
    provider.files.holds_bytes(REVISION, "spec/contracts.json", TARIFF.as_bytes());
    let documents = [spec.as_slice(), PROPOSED_DESIGN, TARIFF.as_bytes()];
    let current = [CURRENT_SPEC, CURRENT_DESIGN, TARIFF.as_bytes()];
    let id = approved(&provider, ".", PUBLISHED, current, documents).await;
    committing(&provider, TREE);
    (provider, id)
}

// A proposal that reorders a changed requirement's scenarios and changes a
// second requirement holding the same `SCN-001` names each scenario by its
// requirement and id, never its position: the assignment carries both
// documents' records whole, a check of one requirement's `SCN-001` never
// judges the other's, the repair is handed the failures by id, and the
// published checks name them. A check naming a scenario its requirement
// does not hold breaks the verdict gate.
#[tokio::test]
async fn scenario_identity() {
    // the repaired build publishes
    let (provider, id) = reordered().await;
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    let failed = check("REQ-002", Some("SCN-003"), Status::Failed, "expected count 0, got 1");
    provider.target.verdict(Ok(Verdict {
        checks: vec![
            check("REQ-001", None, Status::Passed, "csv answers 404"),
            failed.clone(),
            check("REQ-002", Some("SCN-002"), Status::Passed, "count of 2"),
            check("REQ-003", Some("SCN-001"), Status::Passed, "denied"),
            check("ADR-001", None, Status::Passed, "integer orderCount"),
        ],
    }));

    let resp = cli_ok(&provider, &building_json(&id, PROJECT_CONFIG)).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    assert_eq!(
        operations(assignment),
        [
            (Action::Retire, "REQ-001", true),
            (Action::Change, "REQ-002", true),
            (Action::Change, "REQ-003", true),
            (Action::Change, "ADR-001", true),
        ]
    );
    let contracts: Vec<&str> =
        assignment.specification.contracts.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(contracts, ["CON-001"], "the untouched contract is carried whole");
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert_eq!(
        judged,
        [
            "`REQ-001`",
            "`REQ-002` scenario `SCN-003`",
            "`REQ-002` scenario `SCN-002`",
            "`REQ-002` scenario `SCN-001`",
            "`REQ-003` scenario `SCN-001`",
            "`ADR-001`",
        ]
    );
    let handed = provider.target.handed();
    assert_eq!(
        handed[1].0,
        [
            Failure::Check(failed),
            Failure::Unjudged {
                obligation: "REQ-002".to_owned(),
                scenario: Some("SCN-001".to_owned()),
                contract: None,
                example: None,
            },
        ],
        "`REQ-003`'s `SCN-001` never judges `REQ-002`'s"
    );
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["result"], REPAIRED, "{envelope}");
    let named: Vec<(&str, Option<&str>)> = envelope["checks"]
        .as_array()
        .expect("the checks")
        .iter()
        .map(|check| (check["obligation"].as_str().unwrap_or(""), check["scenario"].as_str()))
        .collect();
    for scenario in ["SCN-003", "SCN-002", "SCN-001"] {
        assert!(named.contains(&("REQ-002", Some(scenario))), "{scenario}: {envelope}");
    }
    assert!(named.contains(&("REQ-003", Some("SCN-001"))), "{envelope}");

    // a scenario another requirement holds is unknown to this one
    let (provider, id) = reordered().await;
    provider.target.verdict(Ok(Verdict {
        checks: vec![check("REQ-003", Some("SCN-002"), Status::Passed, "ok")],
    }));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;

    assert_text(&envelope, "message", "returned an invalid verdict");
    assert_text(
        &envelope,
        "message",
        "names scenario `SCN-002`, which `REQ-003` does not hold; it holds `SCN-001`",
    );
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);
}

// A verdict whose check judges a record outside the assignment breaks the
// verdict gate: the adapter's defect, a server error.
#[tokio::test]
async fn invalid_verdict() {
    let (provider, id) = order_export().await;
    provider.target.verdict(Ok(Verdict {
        checks: vec![check("REQ-009", None, Status::Passed, "ok")],
    }));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;

    assert_text(&envelope, "message", "returned an invalid verdict");
    assert_text(&envelope, "message", "judges `REQ-009`");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);
}

// What the build wrote under `spec/` is refused before any verification.
#[tokio::test]
async fn spec_rewritten() {
    let (provider, id) = order_export().await;
    provider.vcs.pending.script(TREE, Ok(vec![change("spec/spec.json", ChangeKind::Modified)]));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "spec-rewritten").await;

    assert_text(&envelope, "message", "- spec/spec.json");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);
    assert!(provider.target.verifies().is_empty(), "nothing is verified");
}

// A credential the build wrote is refused before any verification.
#[tokio::test]
async fn secret_detected() {
    let (mut provider, id) = order_export().await;
    provider.target.writes = files(&[("config/key.pem", KEY)]);
    provider.vcs.pending.script(TREE, Ok(vec![change("config/key.pem", ChangeKind::Added)]));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "secret-detected").await;

    assert_text(&envelope, "message", "carries a credential, so none of it is committed");
    assert_text(&envelope, "message", "config/key.pem");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);
    assert!(provider.target.verifies().is_empty(), "nothing is verified");
    assert_eq!(calls_with(&provider, "commit "), [] as [String; 0], "nothing is committed");
}

// Source text reaches the proposed specification, so the documents the engine writes
// beside the build are held to the secret gate too. No build can change
// them, so a credential in one is refused before any adapter task or tree,
// and the hint sends the operator back to the sources and the change.
#[tokio::test]
async fn secret_in_proposal() {
    let provider = holding(CURRENT_SPEC, CURRENT_DESIGN);
    let mut spec: Value = serde_json::from_slice(PROPOSED_SPEC).expect("the proposed spec");
    spec["requirements"][0]["statement"] =
        json!("An authorized operator exports orders with key AKIAABCDEFGHIJKLMNOP.");
    let spec = laid_out(&spec);
    let id = approved(
        &provider,
        ".",
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [&spec, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
    .await;

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "secret-detected").await;

    assert_text(
        &envelope,
        "message",
        &format!(
            "proposal `{id}` as proposed carries a credential, so nothing was built:\n- \
             spec/spec.json: an AWS access key id"
        ),
    );
    assert_text(&envelope, "hint", "`emery change`");
    assert!(provider.target.calls().is_empty(), "no build is dispatched");
    assert_eq!(calls_with(&provider, &format!("add . {TREE}")), [] as [String; 0], "no tree");
    assert_eq!(calls_with(&provider, "commit "), [] as [String; 0], "nothing is committed");
}

// A change the store does not hold is nothing to build.
#[tokio::test]
async fn change_missing() {
    let (provider, id) = order_export().await;
    let argv = ["emery", "build", "--change", "2", "--proposal", &id, "--config", PROJECT_CONFIG];

    let envelope = fail(&provider, &argv, 2, "not_found").await;

    assert_eq!(
        envelope,
        json!({"error": "not_found", "message": "the `local` change store holds no change 2",
            "exit-code": 2}),
        "a failure with no detail carries none"
    );
    assert!(provider.target.calls().is_empty(), "nothing is built");
}

#[tokio::test]
async fn malformed_adapter_reference() {
    let provider = Provider::idle();
    let argv = ["emery", "build", "acme:rust", "--change", "1", "--proposal", "p"];
    let envelope = fail(&provider, &argv, 1, "adapter-reference").await;
    assert_eq!(envelope["message"], "adapter `acme:rust` names no version");
    assert_eq!(
        envelope["hint"],
        "an adapter is an exact package reference, `namespace:name@version`"
    );
}

// A change file naming no target or store builds the project's change, the
// one `change` saved and `show change` reviewed for it, from the project's
// store: its own `[change]` table alone keeps it elsewhere.
#[tokio::test]
async fn change_file_inherited() {
    let (provider, id) = order_export().await;
    provider.write_project(
        "emery.toml",
        format!(
            "{}\n[change]\nstore = \"github\"\nrepository = \"disposable/sandbox\"\n",
            include_str!("build/project.toml")
        ),
    );
    let sources = "[[source]]\nadapter = \"acme:intent@1.0.0\"\n";
    let inherited = provider.write_project("changes/inherited.toml", sources);
    let change = provider
        .write_project("changes/export.toml", format!("{sources}[change]\nstore = \"local\"\n"));

    // the project's store, which the suite's offline GitHub client denies,
    // never the local change of that number
    let refusal = fail(&provider, &building(&id, &inherited), 3, "server_error").await;
    assert_text(&refusal, "message", "the `github` change store cannot be opened");
    assert!(provider.target.calls().is_empty(), "nothing is built");

    committing(&provider, TREE);
    cli_ok(&provider, &building(&id, &change)).await;

    assert_eq!(provider.target.calls()[0].1.proposal, id);
    delivered(&provider, &id, CANDIDATE).await;
}

// Every refusal to build a change that is not the one approved comes before
// any adapter loads or tree is claimed, and writes nothing: an edit after
// approval, in text and JSON, a completed change named by another approval,
// another target's change, and an original that conflicts with what is
// current. Each runs through an
// adapter the store lacks, so a load would fail first. Regrouping the
// change's work items keeps the approval, and the freshly approved proposal
// builds. `moved_base` and `authored_elsewhere` refuse the same way.
#[tokio::test]
async fn stored_approval() {
    let (provider, approved_id) = order_export().await;
    committing(&provider, TREE);
    let current = [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS];
    let absent = unloadable(&provider);
    // what a refusal must leave as it was: builds, claimed trees, publications
    let traces = |provider: &Provider| {
        let trees = calls_with(provider, &format!("add . {TREE}")).len();
        (provider.target.calls().len(), trees, calls_with(provider, "label ").len())
    };

    // an edit after approval resolves to another proposal
    let mut spec: Value = serde_json::from_slice(PROPOSED_SPEC).expect("the proposed spec");
    spec["requirements"][0]["statement"] =
        json!("An authorized operator can download their visible orders as JSON with a count.");
    let spec = laid_out(&spec);
    let edited = [spec.as_slice(), PROPOSED_DESIGN, EMPTY_CONTRACTS];
    let edit = request_between(TARGET, HEAD, current, edited);
    resave_change(&provider.storage, 1, &edit).await;
    let resolved = proposal_contracts(TARGET, HEAD, edited);
    let before = traces(&provider);
    let envelope = fail(&provider, &building(&approved_id, &absent), 1, "proposal-stale").await;
    for named in [approved_id.as_str(), resolved.as_str(), HEAD] {
        assert_text(&envelope, "message", named);
    }
    // the approval's base is unproven: the change's own commit and these
    // documents do not give the approved ID
    assert_eq!(
        envelope["detail"],
        json!({"proposal": approved_id, "resolved": resolved, "base": HEAD})
    );
    assert_text(&envelope, "hint", "`emery show change <number>`");
    assert!(!envelope["hint"].as_str().unwrap_or_default().contains("specify"), "{envelope}");
    let text = cli(&provider, &building(&approved_id, &absent)).await;
    assert_eq!(text.exit, 1);
    let stderr = String::from_utf8_lossy(&text.stderr);
    for named in ["proposal-stale", "emery show change", &approved_id, &resolved] {
        assert!(stderr.contains(named), "`{named}` in: {stderr}");
    }
    assert!(!stderr.contains("specify"), "{stderr}");
    assert_eq!(traces(&provider), before, "the stale approval builds nothing");

    // regrouping the edit's work items keeps its approval, which builds
    let regrouped = regrouped(&edit);
    resave_change(&provider.storage, 1, &regrouped).await;
    cli_ok(&provider, &building(&resolved, PROJECT_CONFIG)).await;
    assert_eq!(provider.target.calls()[0].1.proposal, resolved);
    let change = saved_change(&provider.storage, 1).await;
    assert_eq!(change["request"]["work-items"], regrouped["work-items"]);
    delivered(&provider, &resolved, CANDIDATE).await;

    // the completed change's delivery is claimed by its own approval alone
    let before = traces(&provider);
    let envelope = fail(&provider, &building(&approved_id, &absent), 1, "proposal-stale").await;
    for named in ["change 1 was delivered as proposal", &resolved, CANDIDATE, &approved_id] {
        assert_text(&envelope, "message", named);
    }
    assert_eq!(
        envelope["detail"],
        json!({"proposal": approved_id, "delivered": resolved, "commit": CANDIDATE})
    );
    assert_text(&envelope, "hint", "only that proposal ID can check");
    assert_eq!(traces(&provider), before, "the completed change builds nothing");

    // another target's change is no change of this one
    save_change(
        &provider.storage,
        &request_between("other", HEAD, current, [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS]),
    )
    .await;
    let argv = ["emery", "build", "--change", "2", "--proposal", &resolved, "--config", &absent];
    let envelope = fail(&provider, &argv, 1, "bad_request").await;
    assert_text(&envelope, "message", "the change request is for target `other`, not `builder`");
    assert_eq!(traces(&provider), before, "another target's change builds nothing");

    // an original that is not what the target holds cannot be resolved
    let mut held: Value = serde_json::from_slice(CURRENT_SPEC).expect("the current spec");
    held["requirements"][0]["statement"] = json!("An operator once exported orders another way.");
    let held = laid_out(&held);
    let conflicting = request_between(
        TARGET,
        HEAD,
        [held.as_slice(), CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    );
    save_change(&provider.storage, &conflicting).await;
    let argv = ["emery", "build", "--change", "3", "--proposal", &resolved, "--config", &absent];
    fail(&provider, &argv, 1, "proposal-unresolved").await;
    assert_eq!(traces(&provider), before, "the conflicting change builds nothing");
    assert_eq!(provider.target.calls().len(), 1, "only the approved build ran");
}

// A change authored at a commit the target has since moved past resolves to a
// new proposal even when every operation reapplies, so its approval at the
// old base is refused for fresh review.
#[tokio::test]
async fn moved_base() {
    let provider = holding(CURRENT_SPEC, CURRENT_DESIGN);
    provider.files.commit(REVISION, ELSEWHERE);
    provider.files.commit(REVISION, HEAD);
    provider.vcs.commit_with_parents(".", &entry(ELSEWHERE, "authored"), &[]);
    provider.vcs.commit_with_parents(".", &entry(HEAD, "a later delivery"), &[ELSEWHERE]);
    let (current, proposed) = (
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    );
    save_change(&provider.storage, &request_between(TARGET, ELSEWHERE, current, proposed)).await;
    let authored = proposal_contracts(TARGET, ELSEWHERE, proposed);
    let absent = unloadable(&provider);

    let envelope = fail(&provider, &building(&authored, &absent), 1, "proposal-stale").await;

    let resolved = proposal_contracts(TARGET, HEAD, proposed);
    for named in [authored.as_str(), resolved.as_str(), HEAD] {
        assert_text(&envelope, "message", named);
    }
    assert_eq!(
        envelope["detail"],
        json!({"proposal": authored, "resolved": resolved, "base": HEAD,
            "approved-base": ELSEWHERE})
    );
    assert!(provider.target.calls().is_empty(), "no adapter is loaded");
    assert_eq!(calls_with(&provider, &format!("add . {TREE}")), [] as [String; 0]);
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "nothing is published");
}

// A change authored at a commit the repository does not hold cannot be
// resolved, and is refused before any adapter loads.
#[tokio::test]
async fn authored_elsewhere() {
    let provider = holding(CURRENT_SPEC, CURRENT_DESIGN);
    let (current, proposed) = (
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    );
    save_change(&provider.storage, &request_between(TARGET, ELSEWHERE, current, proposed)).await;
    let id = proposal_contracts(TARGET, ELSEWHERE, proposed);
    let absent = unloadable(&provider);

    let envelope = fail(&provider, &building(&id, &absent), 2, "revision-not-found").await;

    assert_text(&envelope, "message", &format!("`{ELSEWHERE}`"));
    assert_text(&envelope, "hint", "author it again");
    assert!(provider.target.calls().is_empty(), "nothing is built");
    assert_eq!(calls_with(&provider, &format!("add . {TREE}")), [] as [String; 0]);
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "nothing is published");
}

// A build never creates the target's repository: one that is gone holds no
// specification to build over, whatever change is saved for it.
#[tokio::test]
async fn repository_gone() {
    let provider = Provider::idle();
    let id = approved(
        &provider,
        CREATED_REPO,
        HEAD,
        [CURRENT_SPEC, CURRENT_DESIGN, EMPTY_CONTRACTS],
        [PROPOSED_SPEC, PROPOSED_DESIGN, EMPTY_CONTRACTS],
    )
    .await;

    let envelope = fail(&provider, &building(&id, CREATED_CONFIG), 2, "spec-not-generated").await;

    assert_text(&envelope, "message", "has no commit");
    assert_text(&envelope, "hint", "emery change");
    assert!(provider.target.calls().is_empty(), "nothing is built");
    assert_eq!(calls_with(&provider, "init "), [] as [String; 0], "no repository is made");
}

// Code with no specification has nothing to build from, and is refused
// before any proposal is read.
#[tokio::test]
async fn unbuildable_targets() {
    let provider = Provider::idle();
    provider.files.holds(REVISION, "src/lib.rs", "pub fn orders() {}\n");
    fail(&provider, &building("p", PROJECT_CONFIG), 1, "target-unmanaged").await;
}

// A checkout holding pending changes is no base to build from.
#[tokio::test]
async fn dirty_checkout() {
    let (provider, id) = order_export().await;
    provider.vcs.pending.script(".", Ok(vec![change("src/lib.rs", ChangeKind::Modified)]));

    fail(&provider, &building(&id, PROJECT_CONFIG), 1, "checkout-uncommitted").await;
    assert!(provider.target.calls().is_empty(), "nothing is built");
}

// A target adapter's own refusal of the build is the run's.
#[tokio::test]
async fn build_refused() {
    let (mut provider, id) = order_export().await;
    provider.target.report = Some(Err(bad_request!("the layout cannot hold the export")));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "bad_request").await;
    assert_text(&envelope, "message", "the layout cannot hold the export");
    assert_eq!(provider.target.calls().len(), 1, "a refusal is not put again");
    assert!(provider.target.verifies().is_empty(), "nothing is verified");
}

// --- recorded examples ---

// A recorded example of `requirement`: `operator`'s JSON export while alice
// holds two orders, answered with `status`.
fn example(id: &str, name: &str, requirement: &str, operator: &str, status: u16) -> Value {
    let body = json!({
        "given": {"records": [{"store": "orders", "key": "alice",
            "value": [{"id": "A-1"}, {"id": "A-2"}]}]},
        "when": {"request": {"method": "GET", "path": "/orders/export/json",
            "headers": {"x-operator": operator}}},
        "then": {"response": {"status": status}},
    });
    json!({"id": id, "name": name, "description": format!("{name}, as the service answered it."),
        "requirements": [requirement], "content": format!("```emery-example/1\n{body}\n```\n")})
}

// Alice's export of her two visible orders, a recorded example of the JSON
// export that holds before and after the count is added.
fn two_orders() -> Value {
    example("CON-001", "Two orders exported", "REQ-002", "alice", 200)
}

// Mallory's refused export, a recorded example of the export permission.
fn denied() -> Value {
    example("CON-001", "Denied export", "REQ-003", "mallory", 403)
}

// The order-export specification `spec` and `design` published with the
// contracts `base`, the checkout behind its tip, and change 1 approved turning
// them into `proposed` with the contracts `edited`; returns the proposal's id.
async fn exported(
    current: [&[u8]; 2], base: &[Value], proposed: [&[u8]; 2], edited: &[Value],
) -> (Provider, String) {
    let (base, edited) = (contracts(base), contracts(edited));
    let provider = over_result(current[0], current[1]);
    provider.files.holds_bytes(REVISION, "spec/contracts.json", &base);
    let id = approved(
        &provider,
        ".",
        PUBLISHED,
        [current[0], current[1], &base],
        [proposed[0], proposed[1], &edited],
    )
    .await;
    committing(&provider, TREE);
    (provider, id)
}

// The order-export amendment over a published JSON export that carries an
// unchanged recorded example of two orders.
async fn amended_with_example() -> (Provider, String) {
    exported(
        [CURRENT_SPEC, CURRENT_DESIGN],
        &[two_orders()],
        [PROPOSED_SPEC, PROPOSED_DESIGN],
        &[two_orders()],
    )
    .await
}

// The published amendment with a recorded example of the permission added.
async fn denial_recorded(base: &[Value], proposed: &[Value]) -> (Provider, String) {
    exported([PROPOSED_SPEC, PROPOSED_DESIGN], base, [PROPOSED_SPEC, PROPOSED_DESIGN], proposed)
        .await
}

// A replay of `example`, as the adapter's code decided it.
fn replay(obligation: &str, example: &str, status: Status, output: &str) -> Check {
    Check {
        name: "two orders".to_owned(),
        example: Some(example.to_owned()),
        provenance: Provenance::Code,
        ..check(obligation, None, status, output)
    }
}

// A passing ordinary check of each record and scenario the amendment with
// its unchanged example is judged on, the kept permission last.
fn amended_checks() -> Vec<Check> {
    let passed = Status::Passed;
    vec![
        check("REQ-001", None, passed, "no CSV route"),
        check("REQ-002", Some("SCN-001"), passed, "ok"),
        check("REQ-002", Some("SCN-002"), passed, "ok"),
        check("REQ-002", Some("SCN-003"), passed, "ok"),
        check("ADR-001", None, passed, "an integer `orderCount`"),
        check("REQ-003", None, passed, "403, no orders"),
    ]
}

// Asserts that every build and verification the run dispatched keeps
// exactly `kept`.
fn keeps(provider: &Provider, kept: &[&str]) {
    let builds = provider.target.calls();
    assert!(!builds.is_empty(), "a build was dispatched");
    let verifies = provider.target.verifies();
    let assignments = builds.iter().map(|(_, assignment, _)| assignment);
    for assignment in assignments.chain(verifies.iter().map(|(assignment, _)| assignment)) {
        assert_eq!(assignment.keep, kept, "what each dispatch keeps");
    }
}

// Builds and repairs a proposal, each verified as `checks`, and returns the
// refusal and the failures the repair was handed.
async fn refused_twice(provider: &Provider, id: &str, checks: Vec<Check>) -> (Value, Vec<Failure>) {
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    let verdict = Verdict { checks };
    provider.target.verdict(Ok(verdict.clone()));
    provider.target.verdict(Ok(verdict));
    let envelope = fail(provider, &building(id, PROJECT_CONFIG), 1, "verify-failed").await;
    assert_eq!(calls_with(provider, "label "), [] as [String; 0], "no branch moves");
    let handed = provider.target.handed().pop().expect("the repair").0;
    (envelope, handed)
}

// A recorded example of the JSON export stands unchanged while the proposal
// changes that export, so the verification replays it beside every scenario
// check. Its replay failing fails the run, though every scenario check the
// build's own tests answer passes.
#[tokio::test]
async fn example_failed() {
    let (provider, id) = amended_with_example().await;
    let failed = replay("REQ-002", "CON-001", Status::Failed, "expected 200, got 500");
    let mut checks = amended_checks();
    checks.push(failed.clone());

    let (envelope, handed) = refused_twice(&provider, &id, checks).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert_eq!(
        judged,
        [
            "`REQ-001`",
            "`REQ-002` scenario `SCN-001`",
            "`REQ-002` scenario `SCN-002`",
            "`REQ-002` scenario `SCN-003`",
            "`REQ-002` example `CON-001`",
            "`ADR-001`",
            "`REQ-003`",
        ]
    );
    let line = "- `REQ-002` example `CON-001`: `two orders` failed: expected 200, got 500";
    assert_text(&envelope, "message", line);
    assert_eq!(handed, [Failure::Check(failed)], "the repair is handed the replay");
    let reported = envelope["detail"]["checks"].as_array().expect("the checks");
    assert_eq!(reported[6]["example"], "CON-001", "{envelope}");
    assert_eq!(reported[6].get("scenario"), None, "{envelope}");
    assert_eq!(envelope["detail"]["failed"], json!([6]), "the replay alone failed");
    keeps(&provider, &["REQ-003"]);
}

// A verdict with no replay of the example fails though every ordinary check
// passes. An ordinary check citing the example as a contract is no replay:
// the gate refuses that verdict, and nothing is published.
#[tokio::test]
async fn example_unreplayed() {
    let (provider, id) = amended_with_example().await;

    let (envelope, handed) = refused_twice(&provider, &id, amended_checks()).await;

    assert_text(&envelope, "message", "- `REQ-002` example `CON-001` has no check");
    assert_eq!(
        handed,
        [Failure::Unjudged {
            obligation: "REQ-002".to_owned(),
            scenario: None,
            contract: None,
            example: Some("CON-001".to_owned()),
        }]
    );
    assert_eq!(
        envelope["detail"]["unjudged"],
        json!([{"obligation": "REQ-002", "example": "CON-001"}])
    );
    keeps(&provider, &["REQ-003"]);

    // an ordinary check citing the example
    let (provider, id) = amended_with_example().await;
    let mut cited = amended_checks();
    cited[1].contracts = vec!["CON-001".to_owned()];
    provider.target.verdict(Ok(Verdict { checks: cited }));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;

    assert_text(&envelope, "message", "returned an invalid verdict");
    assert_text(&envelope, "message", "names recorded example `CON-001` in `contracts`");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);
    keeps(&provider, &["REQ-003"]);
}

// Adding a recorded example of the untouched permission keeps every
// requirement and no decision: each is judged whole, the permission by one
// replay too, and the replay is reported beside the build's checks.
#[tokio::test]
async fn example_added() {
    let (reviewing, _) = denial_recorded(&[], &[denied()]).await;
    let review =
        ["emery", "--format", "json", "show", "change", CHANGE, "--config", PROJECT_CONFIG];
    let review: Value = serde_json::from_slice(&cli_ok(&reviewing, &review).await.stdout)
        .expect("one JSON envelope");
    let (provider, id) = denial_recorded(&[], &[denied()]).await;
    assert_eq!(review["revision"], id, "the same proposal");

    let resp = cli_ok(&provider, &building_json(&id, PROJECT_CONFIG)).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    assert_eq!(operations(assignment), [(Action::Add, "CON-001", false)]);
    assert_eq!(assignment.keep, ["REQ-002", "REQ-003"], "every requirement, no decision");
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert_eq!(judged, ["`REQ-002`", "`REQ-003`", "`REQ-003` example `CON-001`"]);
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["result"], CANDIDATE, "{envelope}");
    let replays: Vec<&Value> = envelope["checks"]
        .as_array()
        .expect("the checks")
        .iter()
        .filter(|check| check.get("example").is_some())
        .collect();
    assert_eq!(replays.len(), 1, "{envelope}");
    assert_eq!(replays[0]["obligation"], "REQ-003");
    assert_eq!(replays[0]["example"], "CON-001");
    assert_eq!(envelope["unproven"], json!(["REQ-002"]), "{envelope}");
    assert_eq!(review["document"]["unproven"], envelope["unproven"], "{review}");

    let (provider, id) = denial_recorded(&[], &[denied()]).await;
    let resp = cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;
    let stdout = String::from_utf8_lossy(&resp.stdout);
    assert!(stdout.contains("  kept: REQ-002, REQ-003\n  unproven: REQ-002\n"), "{stdout}");
}

#[tokio::test]
async fn example_each_requirement() {
    let counted = example("CON-002", "Two orders counted", "REQ-002", "alice", 200);
    let (provider, id) = denial_recorded(&[], &[denied(), counted]).await;

    let resp = cli_ok(&provider, &building_json(&id, PROJECT_CONFIG)).await;

    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["outcome"], "published", "{envelope}");
    assert!(envelope.get("unproven").is_none(), "{envelope}");

    let counted = example("CON-002", "Two orders counted", "REQ-002", "alice", 200);
    let (provider, id) = denial_recorded(&[], &[denied(), counted]).await;
    let resp = cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;
    let stdout = String::from_utf8_lossy(&resp.stdout);
    assert!(stdout.contains("  kept: REQ-002, REQ-003\n"), "{stdout}");
    assert!(!stdout.contains("unproven"), "{stdout}");
}

// A kept requirement's passing replay does not stand for its own check.
#[tokio::test]
async fn example_alone() {
    let (provider, id) = denial_recorded(&[], &[denied()]).await;
    let alone = vec![
        check("REQ-002", None, Status::Passed, "two orders, counted"),
        Check {
            name: "denied".to_owned(),
            ..replay("REQ-003", "CON-001", Status::Passed, "403, no orders")
        },
    ];

    let (envelope, handed) = refused_twice(&provider, &id, alone).await;

    assert_text(&envelope, "message", "- `REQ-003` (kept) has no check");
    assert_eq!(handed.len(), 1, "{handed:?}");
    keeps(&provider, &["REQ-002", "REQ-003"]);
}

// A retired example is not replayed; its requirement is judged as a whole,
// as every kept requirement is.
#[tokio::test]
async fn example_retired() {
    let (provider, id) = denial_recorded(&[denied()], &[]).await;

    cli_ok(&provider, &building(&id, PROJECT_CONFIG)).await;

    let (_, assignment, _) = &provider.target.calls()[0];
    assert_eq!(operations(assignment), [(Action::Retire, "CON-001", true)]);
    assert_eq!(assignment.keep, ["REQ-002", "REQ-003"]);
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert_eq!(judged, ["`REQ-002`", "`REQ-003`"]);
    assert_eq!(provider.vcs.branch(".", BRANCH).as_deref(), Some(CANDIDATE));

    let (provider, id) = denial_recorded(&[denied()], &[]).await;
    provider.target.verdict(Ok(Verdict {
        checks: vec![
            check("REQ-002", None, Status::Passed, "two orders"),
            check("REQ-003", None, Status::Passed, "403"),
            check("CON-001", None, Status::Passed, "retired"),
        ],
    }));
    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;
    assert_text(&envelope, "message", "judges recorded example `CON-001` as a record");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);
}

#[tokio::test]
async fn example_order() {
    let examples = [
        example("CON-1000", "Count two", "REQ-002", "alice", 200),
        example("CON-999", "Permission", "REQ-002", "bob", 403),
    ];
    let (provider, id) = exported(
        [CURRENT_SPEC, CURRENT_DESIGN],
        &examples,
        [PROPOSED_SPEC, PROPOSED_DESIGN],
        &examples,
    )
    .await;
    let response = cli_ok(&provider, &building_json(&id, PROJECT_CONFIG)).await;
    let envelope: Value = serde_json::from_slice(&response.stdout).expect("one JSON envelope");
    let replays: Vec<_> = envelope["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .filter_map(|check| check["example"].as_str())
        .collect();
    assert_eq!(replays, ["CON-999", "CON-1000"]);
    keeps(&provider, &["REQ-003"]);
}

// A build that rewrites a recorded example under `spec/` is refused before
// any verification.
#[tokio::test]
async fn example_altered() {
    let (provider, id) = amended_with_example().await;
    provider
        .vcs
        .pending
        .script(TREE, Ok(vec![change("spec/contracts.json", ChangeKind::Modified)]));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 1, "spec-rewritten").await;

    assert_text(&envelope, "message", "- spec/contracts.json");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0]);
    assert!(provider.target.verifies().is_empty(), "nothing is verified");
    keeps(&provider, &["REQ-003"]);
}

// An `unsupported` replay fails the verdict: a replay is never a definition
// whose consumers could prove it.
#[tokio::test]
async fn example_unsupported() {
    let (provider, id) = amended_with_example().await;
    let unsupported = replay("REQ-002", "CON-001", Status::Unsupported, "no server starts");
    let mut checks = amended_checks();
    checks.push(unsupported.clone());

    let (envelope, handed) = refused_twice(&provider, &id, checks).await;

    let line = "- `REQ-002` example `CON-001`: `two orders` is unsupported: no server starts";
    assert_text(&envelope, "message", line);
    assert_eq!(handed, [Failure::Check(unsupported)]);
    assert_eq!(envelope["detail"]["failed"], json!([6]), "{envelope}");
    keeps(&provider, &["REQ-003"]);
}

// A check that binds a replay to anything but its example and the
// requirement it is of breaks the verdict gate, each binding named: a
// scenario, contracts, another requirement, and an example the proposal
// does not hold. Nothing is published.
#[tokio::test]
async fn replay_misbound() {
    let (provider, id) = amended_with_example().await;
    let bound = |name: &str, obligation: &str, example: &str| Check {
        name: name.to_owned(),
        ..replay(obligation, example, Status::Passed, "200")
    };
    let mut checks = amended_checks();
    checks.extend([
        Check {
            scenario: Some("SCN-001".to_owned()),
            ..bound("scenario", "REQ-002", "CON-001")
        },
        Check {
            contracts: vec!["CON-001".to_owned()],
            ..bound("cited", "REQ-002", "CON-001")
        },
        bound("elsewhere", "REQ-001", "CON-001"),
        bound("unheld", "REQ-002", "CON-009"),
    ]);
    provider.target.verdict(Ok(Verdict { checks }));

    let envelope = fail(&provider, &building(&id, PROJECT_CONFIG), 3, "server_error").await;

    assert_text(&envelope, "message", "returned an invalid verdict");
    for finding in [
        "- check `scenario` replays `CON-001` and names scenario `SCN-001`; a replay names none",
        "- check `cited` replays `CON-001` and names `contracts`; a replay names none",
        "- check `elsewhere` replays `CON-001` against `REQ-001`, but that example is of `REQ-002`",
        "- check `unheld` replays `CON-009`, which is not one of the proposal's recorded examples",
    ] {
        assert_text(&envelope, "message", finding);
    }
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "no branch moves");
    keeps(&provider, &["REQ-003"]);
}

// A passing replay a model reported is no replay at all: the verdict fails
// naming it a model's reading, whatever its status, and the repair is
// handed it as it was answered.
#[tokio::test]
async fn example_read() {
    let (provider, id) = amended_with_example().await;
    let read = Check {
        provenance: Provenance::Model,
        ..replay("REQ-002", "CON-001", Status::Passed, "200, two orders")
    };
    let mut checks = amended_checks();
    checks.push(read.clone());

    let (envelope, handed) = refused_twice(&provider, &id, checks).await;

    let line = "- `REQ-002` example `CON-001`: `two orders` is a model's reading, not a replay \
                code observed";
    assert_text(&envelope, "message", line);
    assert_eq!(handed, [Failure::Check(read)], "the repair is handed the reading");
    assert_eq!(envelope["detail"]["failed"], json!([6]), "{envelope}");
    assert_eq!(envelope["detail"]["checks"][6]["provenance"], "model", "{envelope}");
    keeps(&provider, &["REQ-003"]);
}

// --- verification in code ---

// The SDK-backed target's config, whose verification runs `emery_sdk`'s.
const VERIFIED_CONFIG: &str = "tests/build/verified.toml";

// What code decides of each ordinary obligation the amendment with its
// unchanged example is judged on, the kept permission last, the `SCN-002`
// check ending `scn_002`.
fn decided(scn_002: Status, replay: Option<ReplaySpec>) -> DecidedSpec {
    let judgement = |obligation: &str, scenario: Option<&str>, status: Status| Judgement {
        name: format!("{obligation} by rule"),
        obligation: obligation.to_owned(),
        scenario: scenario.map(ToOwned::to_owned),
        contracts: Vec::new(),
        command: "npm test".to_owned(),
        status,
        output: if status == Status::Passed { "ok" } else { "expected 2, got 1" }.to_owned(),
    };
    let checks = DecidedSpec::checks([
        judgement("REQ-001", None, Status::Passed),
        judgement("REQ-002", Some("SCN-001"), Status::Passed),
        judgement("REQ-002", Some("SCN-002"), scn_002),
        judgement("REQ-002", Some("SCN-003"), Status::Passed),
        judgement("ADR-001", None, Status::Passed),
        judgement("REQ-003", None, Status::Passed),
    ]);
    match replay {
        Some(replay) => checks.replay("CON-001", replay),
        None => checks,
    }
}

// What a replay of the two-order export observed: a response of `status`.
fn responded(status: u16) -> ReplaySpec {
    ReplaySpec::Observed(
        serde_json::from_value(json!({"response": {"status": status}})).expect("an observation"),
    )
}

// Code decides every ordinary obligation and observes the replay as
// recorded, so the build publishes with no model request, and every check
// it reports is the adapter code's.
#[tokio::test]
async fn decided_match() {
    let (mut provider, id) = amended_with_example().await;
    provider.target.decided = vec![decided(Status::Passed, Some(responded(200)))];

    let resp = cli_ok(&provider, &building_json(&id, VERIFIED_CONFIG)).await;

    assert!(provider.model.seen().is_empty(), "no model request is made");
    assert_eq!(provider.target.verifies().len(), 1, "the SDK-backed target verified once");
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    assert_eq!(envelope["result"], CANDIDATE, "{envelope}");
    let checks = envelope["checks"].as_array().expect("the checks");
    assert_eq!(checks.len(), 7, "{envelope}");
    assert!(checks.iter().all(|check| check["provenance"] == "code"), "{envelope}");
    assert_eq!(
        checks[6],
        json!({"name": "Two orders exported", "obligation": "REQ-002", "example": "CON-001",
            "command": "scripted replay", "status": "passed", "provenance": "code",
            "output": "observed as recorded"})
    );
    delivered(&provider, &id, CANDIDATE).await;
    keeps(&provider, &["REQ-003"]);
}

// A fully decided verdict that fails is refused and repaired with no model
// request: the failed check and the replay whose status departs from the
// example are each code's, carried with their provenance into the failure
// and the repair, and the second verdict ends the run.
#[tokio::test]
async fn decided_mismatch() {
    let (mut provider, id) = amended_with_example().await;
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    let failing = decided(Status::Failed, Some(responded(500)));
    provider.target.decided = vec![failing.clone(), failing];

    let envelope = fail(&provider, &building(&id, VERIFIED_CONFIG), 1, "verify-failed").await;

    assert!(provider.model.seen().is_empty(), "no model request is made");
    for line in [
        "- `REQ-002` scenario `SCN-002`: `REQ-002 by rule` failed: expected 2, got 1",
        "- `REQ-002` example `CON-001`: `Two orders exported` failed: response status: expected \
         200, observed 500",
    ] {
        assert_text(&envelope, "message", line);
    }
    assert_eq!(envelope["detail"]["failed"], json!([2, 6]), "{envelope}");
    let checks = envelope["detail"]["checks"].as_array().expect("the checks");
    assert!(checks.iter().all(|check| check["provenance"] == "code"), "{envelope}");
    let handed = provider.target.handed().pop().expect("the repair").0;
    assert_eq!(handed.len(), 2, "{handed:?}");
    assert!(
        handed.iter().all(|failure| matches!(failure,
            Failure::Check(check) if check.provenance == Provenance::Code)),
        "{handed:?}"
    );
    assert_eq!(provider.target.verifies().len(), 2, "both candidates verified");
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "no branch moves");
    keeps(&provider, &["REQ-003"]);
}

// A replay the SDK-backed target's code did not observe is a skipped check
// of the code's, never a guessed pass, so the run fails with every ordinary
// obligation passing and no model request.
#[tokio::test]
async fn decided_unreplayed() {
    let (mut provider, id) = amended_with_example().await;
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    provider.target.decided = vec![decided(Status::Passed, None), decided(Status::Passed, None)];

    let envelope = fail(&provider, &building(&id, VERIFIED_CONFIG), 1, "verify-failed").await;

    assert!(provider.model.seen().is_empty(), "no model request is made");
    assert_text(
        &envelope,
        "message",
        "- `REQ-002` example `CON-001`: `Two orders exported` was skipped: the adapter's code \
         observed no replay of `CON-001`",
    );
    assert_eq!(
        envelope["detail"]["checks"][6]["output"],
        "the adapter's code observed no replay of `CON-001`",
        "{envelope}"
    );
    keeps(&provider, &["REQ-003"]);
}

#[tokio::test]
async fn decided_skipped() {
    let (mut provider, id) = amended_with_example().await;
    provider.vcs.commits.script(TREE, Ok(Some(REPAIRED.to_owned())));
    let reason = "the guest read the setting `ORDERS_SERVICE_URL`, which a replay cannot supply";
    let skipped = decided(Status::Passed, Some(ReplaySpec::Skipped(reason.to_owned())));
    provider.target.decided = vec![skipped.clone(), skipped];

    let envelope = fail(&provider, &building(&id, VERIFIED_CONFIG), 1, "verify-failed").await;

    let line =
        format!("- `REQ-002` example `CON-001`: `Two orders exported` was skipped: {reason}");
    assert_text(&envelope, "message", &line);
    assert_eq!(envelope["detail"]["failed"], json!([6]), "the replay alone failed: {envelope}");
    let handed = provider.target.handed().pop().expect("the repair").0;
    assert!(
        matches!(handed.as_slice(), [Failure::Check(check)]
            if check.status == Status::Skipped && check.output == reason),
        "the repair is handed the reason: {handed:?}"
    );
    assert_eq!(calls_with(&provider, "label "), [] as [String; 0], "no branch moves");
}

// A kept requirement whose example code replays still needs its own check:
// beside the other kept requirement, which code decides, the replay leaves
// it to a model's reading, the one request made, whose brief lists it alone
// and whose check is reported as the model's.
#[tokio::test]
async fn residual_read() {
    let (mut provider, id) = denial_recorded(&[], &[denied()]).await;
    provider.model = ScriptedModel::answering([r#"{"checks": [{"name": "denied",
        "obligation": "REQ-003", "command": "npm test", "status": "passed", "output": "403"}]}"#]);
    let counted = Judgement {
        name: "counted".to_owned(),
        obligation: "REQ-002".to_owned(),
        scenario: None,
        contracts: Vec::new(),
        command: "npm test".to_owned(),
        status: Status::Passed,
        output: "ok".to_owned(),
    };
    provider.target.decided =
        vec![DecidedSpec::checks([counted]).replay("CON-001", responded(403))];

    let resp = cli_ok(&provider, &building_json(&id, VERIFIED_CONFIG)).await;

    let seen = provider.model.seen();
    assert_eq!(seen.len(), 1, "one reading: {seen:?}");
    let user = &seen[0].messages[0];
    assert!(user.contains("Each of these needs at least one check: `REQ-003`."), "{user}");
    let envelope: Value = serde_json::from_slice(&resp.stdout).expect("one JSON envelope");
    let who: Vec<(&str, &str)> = envelope["checks"]
        .as_array()
        .expect("the checks")
        .iter()
        .map(|check| {
            (check["name"].as_str().unwrap_or(""), check["provenance"].as_str().unwrap_or(""))
        })
        .collect();
    assert_eq!(
        who,
        [("counted", "code"), ("Denied export", "code"), ("denied", "model")],
        "{envelope}"
    );
    provider.model.assert_exhausted();
    keeps(&provider, &["REQ-002", "REQ-003"]);
}
