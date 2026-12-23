//! Tests `target::verify` verdict gating and its read-only lend.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use emery_sdk::spec::Contract;
use emery_sdk::target::{Command, Grant, Item, Operation, Status};
use omnia_test::host::{Lent, Scratch, ScriptedModel, scratch};
use omnia_test::{Seen, SeenFormat, SeenWorker};
use support::build_fixtures::{assignment, order_export};
use support::harness::{DriverRun, verify, verify_ran};
use support::toolchain::ECHOED;
use test_programs::protocol::{VERIFY_WORKSPACE, VerifyCheck, VerifyOutcome, VerifyScenario};

// One passing check per scenario `assignment()` adds.
const PASSED: &str = r#"{"checks":[
    {"name":"create","obligation":"REQ-001","scenario":"SCN-001","command":"cargo test create","status":"passed","output":"ok"},
    {"name":"list","obligation":"REQ-002","scenario":"SCN-001","command":"cargo test list","status":"passed","output":"ok"}]}"#;

// A check of a record outside `assignment()`, beside the passing ones.
const STRAY: &str = r#"{"checks":[
    {"name":"stray","obligation":"REQ-009","command":"cargo test","status":"passed","output":""}]}"#;

// The same checks, the second failed.
const FAILED: &str = r#"{"checks":[
    {"name":"create","obligation":"REQ-001","scenario":"SCN-001","command":"cargo test create","status":"passed","output":"ok"},
    {"name":"list","obligation":"REQ-002","scenario":"SCN-001","command":"cargo test list","status":"failed","output":"1 failed"}]}"#;

async fn ask(model: &ScriptedModel, project: &Scratch) -> DriverRun<VerifyOutcome> {
    verify(project, &VerifyScenario::new(assignment()), model.clone()).await
}

async fn ask_as(
    model: &ScriptedModel, project: &Scratch, grants: impl Into<Vec<Grant>>,
) -> DriverRun<VerifyOutcome> {
    verify(project, &VerifyScenario::new(assignment()).with_grants(grants), model.clone()).await
}

async fn ask_checked(
    model: &ScriptedModel, project: &Scratch, check: VerifyCheck,
) -> DriverRun<VerifyOutcome> {
    verify(project, &VerifyScenario::new(assignment()).with_check(check), model.clone()).await
}

// The turn carries the verify prompt as its system, lends the tree the build
// left with the shell, offers the reference tools alone, and is steered by
// the verdict schema; the brief names every record a check must judge.
#[tokio::test]
async fn request_shape() {
    let project = scratch();
    let model = ScriptedModel::answering([PASSED]);

    let verdict = ask(&model, &project).await.verdict();
    assert_eq!(verdict.checks.len(), 2);
    assert!(verdict.unmet(&assignment()).is_empty(), "the verdict passes");

    let seen = model.seen();
    assert_eq!(seen.len(), 1);
    let request = &seen[0];
    assert_eq!(request.system.as_deref(), Some("VERIFY"));
    assert_eq!(request.workspace.as_deref(), Some(""), "the tree is lent");
    assert_eq!(model.lent(), [Some(Lent::at(project.path(), true))], "the tree is lent");
    assert_eq!(request.worker, None, "no grants put no worker grant");
    assert_eq!(request.tools, ["list_docs", "read_doc"], "a verify turn carries no write tool");
    assert!(request.check, "acceptance is the check");
    let SeenFormat::Schema { name, schema } = &request.format else {
        panic!("the verdict is steered by schema");
    };
    assert_eq!(name, "verify");
    let schema: serde_json::Value = serde_json::from_str(schema).expect("schema parses");
    assert!(schema.pointer("/properties/checks").is_some(), "{schema}");
    assert!(schema.pointer("/properties/passed").is_none(), "no pass of its own: {schema}");

    let user = &request.messages[0];
    assert!(
        user.starts_with(
            "Verify proposal `5e1fproposal`, bound to adapter `target:probe`.\n\n`$WORKSPACE` is \
             a clean copy of the candidate commit, lent with the shell for the checks to run in."
        ),
        "{user}"
    );
    assert!(
        user.contains(
            "You cannot change it: this call has no tool that writes it, and the engine refuses \
             the verdict"
        ),
        "{user}"
    );
    assert!(
        user.contains(
            "Each of these needs at least one check: `REQ-001` scenario `SCN-001`, `REQ-002` \
             scenario `SCN-001`."
        ),
        "{user}"
    );
    assert!(user.contains("## Operations\n\n### Add `REQ-001`"), "{user}");
    assert!(!user.contains("listed against a contract"), "no contract, no conformance: {user}");
    assert!(
        user.contains(
            "`skipped` for a check you did not run; a check you did not run is never `passed`"
        ),
        "{user}"
    );
    let host_root = project.path().to_str().expect("UTF-8 scratch root");
    assert!(
        !user.contains(VERIFY_WORKSPACE) && !user.contains(host_root),
        "the lend carries the root, not the brief: {user}"
    );
    assert!(user.ends_with("Report what ran rather than what the tree should hold."), "{user}");
    model.assert_exhausted();
}

// A write the model attempts names a tool the request never declared, so
// the turn ends refused and the tree stands as it was.
#[tokio::test]
async fn write_refused() {
    let project = scratch();
    project.write("src/orders.rs", "pub struct Order\n");
    let model = ScriptedModel::answering([PASSED]).calling(
        0,
        [(
            "write_files",
            r#"{"files":[{"path":"src/orders.rs","content":"pub struct Order;\n"}]}"#,
        )],
    );

    let error = ask(&model, &project).await.error();

    assert!(error.description().contains("write_files"), "{error}");
    assert_eq!(
        std::fs::read_to_string(project.path().join("src/orders.rs")).expect("held"),
        "pub struct Order\n",
        "nothing the turn called wrote the tree"
    );
}

// A verdict whose checks failed, were skipped, or leave a record unjudged
// passes the gate as answered, since the gate holds a result's shape and
// never asks the model for a result it did not report; what it leaves unmet
// is the caller's to judge.
#[tokio::test]
async fn unmet_verdict() {
    let project = scratch();
    let model = ScriptedModel::answering([r#"{"checks":[
        {"name":"create","obligation":"REQ-001","scenario":"SCN-001","command":"cargo test create","status":"skipped","output":""}]}"#]);

    let verdict = ask(&model, &project).await.verdict();
    assert_eq!(
        verdict.unmet(&assignment()),
        [
            "- `REQ-001` scenario `SCN-001`: `create` was skipped",
            "- `REQ-002` scenario `SCN-001` has no check",
        ]
    );
    assert_eq!(model.exchanges().len(), 1, "no correction is put");
    model.assert_exhausted();
}

// Every malformed result is a finding, returned together for correction,
// and the corrected verdict is accepted: a record outside the assignment, a
// scenario the record does not hold, a scenario of a decision, and a check
// with no name or command.
#[tokio::test]
async fn gate_findings() {
    let project = scratch();
    let model = ScriptedModel::answering([
        r#"{"checks":[
            {"name":"stray","obligation":"REQ-009","command":"cargo test","status":"passed","output":""},
            {"name":"create","obligation":"REQ-001","scenario":"SCN-002","command":"cargo test","status":"passed","output":""},
            {"name":"","obligation":"REQ-002","scenario":"SCN-001","command":" ","status":"passed","output":""}]}"#,
        PASSED,
    ]);

    let verdict = ask(&model, &project).await.verdict();
    assert!(verdict.unmet(&assignment()).is_empty(), "the verdict passes");

    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the first verdict is refused");
    for finding in [
        "- check `stray` judges `REQ-009`, which is not one of the assignment's records; they \
         are REQ-001, REQ-002",
        "- check `create` names scenario `SCN-002`, which `REQ-001` does not hold; it holds \
         `SCN-001`",
        "- check 3 has no `name`",
        "- check 3 names no `command`",
    ] {
        assert!(correction.contains(finding), "{finding}: {correction}");
    }
    assert_eq!(exchanges[1].outcome, Ok(String::new()), "the corrected verdict is accepted");
    model.assert_exhausted();
}

// The order-export verdict is held to its retirement as a whole, the
// scenarios of the changed requirement, the changed decision, and the kept
// rule; a retired requirement's scenario is its old record's.
#[tokio::test]
async fn order_export_verdict() {
    let project = scratch();
    let model = ScriptedModel::answering([r#"{"checks":[
        {"name":"csv gone","obligation":"REQ-001","scenario":"SCN-001","command":"curl /orders/export/csv","status":"passed","output":"404"},
        {"name":"two","obligation":"REQ-002","scenario":"SCN-001","command":"npm test -- two","status":"passed","output":"ok"},
        {"name":"none","obligation":"REQ-002","scenario":"SCN-002","command":"npm test -- none","status":"passed","output":"ok"},
        {"name":"integer","obligation":"ADR-001","command":"npm test -- count","status":"passed","output":"ok"}]}"#]);
    let scenario = VerifyScenario::new(order_export());

    let verdict = verify(&project, &scenario, model.clone()).await.verdict();
    assert_eq!(verdict.unmet(&order_export()), ["- `REQ-003` (kept) has no check"]);
    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains(
            "Each of these needs at least one check: `REQ-001`, `REQ-002` scenario \
             `SCN-001`, `REQ-002` scenario `SCN-002`, `ADR-001`, `REQ-003`."
        ),
        "{user}"
    );
    model.assert_exhausted();
}

// The conformance rules reach the model only through this brief: the engine
// cannot tell an expectation taken from the definition from one read back
// from the code.
#[tokio::test]
async fn conformance_brief() {
    let project = scratch();
    let tariff = |pence: u32| Contract {
        id: "CON-001".to_owned(),
        name: "Listing fee".to_owned(),
        description: "The fee a listing costs.".to_owned(),
        requirements: vec!["REQ-002".to_owned()],
        content: format!("| Orders | Fee |\n| --- | --- |\n| any | {pence} |\n"),
    };
    let mut assignment = assignment();
    assignment.operations.push(Operation::Change {
        old: Item::Contract(tariff(500)),
    });
    assignment.specification.contracts.push(tariff(525));
    let model = ScriptedModel::answering([r#"{"checks":[
        {"name":"create","obligation":"REQ-001","scenario":"SCN-001","command":"cargo test create","status":"passed","output":"ok"},
        {"name":"list","obligation":"REQ-002","scenario":"SCN-001","contracts":["CON-001"],"command":"cargo test list","status":"passed","output":"expected 525, charged 525"},
        {"name":"fee table","obligation":"CON-001","command":"true","status":"unsupported","output":"tables are not parsed"}]}"#]);
    let scenario = VerifyScenario::new(assignment.clone());

    let verdict = verify(&project, &scenario, model.clone()).await.verdict();
    assert!(verdict.unmet(&assignment).is_empty(), "{:?}", verdict.unmet(&assignment));
    let user = &model.seen()[0].messages[0];
    for fragment in [
        "Each of these needs at least one check: `REQ-001` scenario `SCN-001`, `REQ-002` \
         scenario `SCN-001` against `CON-001`, `CON-001`.",
        "A scenario listed against a contract needs a check that names that contract in \
         `contracts`",
        "Take every expected value from the definition and the scenario, never from the code \
         under test",
        "Where a scenario contradicts a contract, report its check `failed`, naming both in its \
         `output`, and change neither.",
        "Where you cannot test a contract's definition itself, report that contract's check \
         `unsupported`, naming in its `output` what you cannot check",
    ] {
        assert!(user.contains(fragment), "{fragment}: {user}");
    }
    model.assert_exhausted();
}

// A recorded example the order-export proposal adds is replayed after its
// requirement's scenarios. The brief lists each replay with its binding
// rules; a check that binds a replay to anything else is a gate finding;
// and an `unsupported` replay leaves the verdict unmet.
#[tokio::test]
async fn replay_brief() {
    let project = scratch();
    let mut assignment = order_export();
    assignment.operations.push(Operation::Add {
        id: "CON-001".to_owned(),
    });
    assignment.specification.contracts.push(Contract {
        id: "CON-001".to_owned(),
        name: "Two orders exported".to_owned(),
        description: "Alice's export of her two visible orders.".to_owned(),
        requirements: vec!["REQ-002".to_owned()],
        content: "```emery-example/1\n{\"when\": {\"request\": {\"method\": \"GET\", \"path\": \"/orders/export/json\"}}, \"then\": {\"response\": {\"status\": 200, \"body\": {\"orderCount\": 2}}}}\n```\n".to_owned(),
    });
    let ordinary = r#"
        {"name":"csv gone","obligation":"REQ-001","command":"npm test","status":"passed","output":"404"},
        {"name":"two","obligation":"REQ-002","scenario":"SCN-001","command":"npm test","status":"passed","output":"ok"},
        {"name":"none","obligation":"REQ-002","scenario":"SCN-002","command":"npm test","status":"passed","output":"ok"},
        {"name":"integer","obligation":"ADR-001","command":"npm test","status":"passed","output":"ok"},
        {"name":"denied","obligation":"REQ-003","command":"npm test","status":"passed","output":"403"}"#;
    let misbound = format!(
        r#"{{"checks":[{ordinary},
        {{"name":"scenario","obligation":"REQ-002","scenario":"SCN-001","example":"CON-001","command":"curl","status":"passed","output":""}},
        {{"name":"cited","obligation":"REQ-002","contracts":["CON-001"],"example":"CON-001","command":"curl","status":"passed","output":""}},
        {{"name":"ordinary","obligation":"REQ-002","scenario":"SCN-002","contracts":["CON-001"],"command":"npm test","status":"passed","output":""}},
        {{"name":"record","obligation":"CON-001","command":"curl","status":"passed","output":""}},
        {{"name":"elsewhere","obligation":"REQ-003","example":"CON-001","command":"curl","status":"passed","output":""}},
        {{"name":"unheld","obligation":"REQ-002","example":"CON-009","command":"curl","status":"passed","output":""}}]}}"#
    );
    let unsupported = format!(
        r#"{{"checks":[{ordinary},
        {{"name":"replay","obligation":"REQ-002","example":"CON-001","command":"curl","status":"unsupported","output":"no server starts"}}]}}"#
    );
    let model = ScriptedModel::answering([misbound.as_str(), unsupported.as_str()]);
    let scenario = VerifyScenario::new(assignment.clone());

    let verdict = verify(&project, &scenario, model.clone()).await.verdict();

    assert_eq!(
        verdict.unmet(&assignment),
        ["- `REQ-002` example `CON-001`: `replay` is unsupported: no server starts"]
    );
    let user = &model.seen()[0].messages[0];
    for fragment in [
        "Each of these needs at least one check: `REQ-001`, `REQ-002` scenario `SCN-001`, \
         `REQ-002` scenario `SCN-002`, `REQ-002` example `CON-001`, `ADR-001`, `REQ-003`.",
        "Each of these replays a recorded example: `REQ-002` example `CON-001`.",
        "Take every expected value from the example, never from the code or the build's tests.",
        "A replay never stands for a scenario check, and a scenario check never stands for a \
         replay",
        "A recorded example of REQ-002, verbatim:",
    ] {
        assert!(user.contains(fragment), "{fragment}: {user}");
    }
    assert!(!user.contains("listed against a contract"), "an example is no definition: {user}");
    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the misbound verdict is refused");
    for finding in [
        "- check `scenario` replays `CON-001` and names scenario `SCN-001`; a replay names none",
        "- check `cited` replays `CON-001` and names `contracts`; a replay names none",
        "- check `ordinary` names recorded example `CON-001` in `contracts`; only its replay \
         names it, as `example`",
        "- check `record` judges recorded example `CON-001` as a record",
        "- check `elsewhere` replays `CON-001` against `REQ-003`, but that example is of \
         `REQ-002`",
        "- check `unheld` replays `CON-009`, which is not one of the proposal's recorded \
         examples",
    ] {
        assert!(correction.contains(finding), "{finding}: {correction}");
    }
    assert_eq!(exchanges[1].outcome, Ok(String::new()), "the corrected verdict is accepted");
    model.assert_exhausted();
}

// The verify turn offers the adapter's references alone through the
// reference tools: neither prompt is listed, a read still answers each, and
// the runtime references a source's turns import are neither listed nor
// read.
#[tokio::test]
async fn doc_refs() {
    let project = scratch();
    let model = ScriptedModel::answering([PASSED]).calling(
        0,
        [
            ("list_docs", "{}"),
            ("read_doc", r#"{"path":"verify.md"}"#),
            ("read_doc", r#"{"path":"claims.md"}"#),
        ],
    );

    ask(&model, &project).await.verdict();
    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 4, "three reference calls, then the check");
    assert_eq!(
        exchanges[0].outcome.as_deref(),
        Ok(r#"{"paths":["references/checks.md"]}"#),
        "`list_docs` lists the adapter's references alone"
    );
    assert_eq!(
        exchanges[1].outcome.as_deref(),
        Ok(r#"{"path":"verify.md","body":"VERIFY"}"#),
        "`read_doc` still answers an unlisted document"
    );
    assert_eq!(
        exchanges[2].outcome.as_ref().map(String::as_str).map_err(String::as_str),
        Err("no document `claims.md`"),
        "a source's runtime reference is no verify's to read"
    );
    assert_eq!(exchanges[3].tool, "check");
    model.assert_exhausted();
}

// The adapter's grants ride the verify turn as they ride a build's: the
// checks run the same toolchain over the candidate the build left.
#[tokio::test]
async fn worker_grant() {
    let grants =
        [Grant::new().egress(["registry.npmjs.org"]), Grant::new().read(["~/.nvm/versions/node"])];
    let project = scratch();
    let model = ScriptedModel::answering([PASSED]);

    ask_as(&model, &project, grants).await.verdict();

    let seen = model.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].workspace.as_deref(), Some(""));
    assert_eq!(model.lent(), [Some(Lent::at(project.path(), true))]);
    assert_eq!(
        seen[0].worker,
        Some(SeenWorker {
            egress: vec!["registry.npmjs.org".to_owned()],
            read: vec!["~/.nvm/versions/node".to_owned()],
            env: vec![],
        })
    );
    model.assert_exhausted();
}

// A corpus without `verify.md` is the adapter build's own defect, reported
// before a turn is spent.
#[tokio::test]
async fn missing_prompt() {
    let project = scratch();
    let model = ScriptedModel::default();
    let scenario = VerifyScenario {
        adapter_id: "target:mute".to_owned(),
        omit_verify_prompt: true,
        ..VerifyScenario::new(assignment())
    };

    let error = verify(&project, &scenario, model.clone()).await.error();
    assert_eq!(error.code(), "server_error");
    assert!(error.description().contains("`verify.md` is not embedded"), "{error}");
    assert_eq!(model.seen(), [] as [Seen; 0]);
}

// A grant that breaks the shape is the adapter build's own defect, every
// broken entry named and the call ended before a turn is spent, so a grant
// the host would refuse never reaches it.
#[tokio::test]
async fn invalid_worker_grant() {
    let grants = [
        Grant::new()
            .egress(["https://registry.npmjs.org", "registry.npmjs.org"])
            .read(["/opt/node", "~/", "~/a/../b", "~/.volta"])
            .env([("VOLTA-HOME", "~/.volta"), ("NODE_ENV", "test")]),
        Grant::new().env([("NODE_ENV", "production")]),
    ];
    let project = scratch();
    let model = ScriptedModel::default();

    let error = ask_as(&model, &project, grants).await.error();

    assert_eq!(error.code(), "server_error");
    let description = error.description();
    for finding in [
        "egress `https://registry.npmjs.org` is not a host name",
        "read root `/opt/node` is not `~/<path>`",
        "read root `~/` is not `~/<path>`",
        "read root `~/a/../b` is not `~/<path>`",
        "variable `VOLTA-HOME` is not a name",
        "variable `NODE_ENV` is set to `test` and to `production`",
    ] {
        assert!(description.contains(finding), "{description}");
    }
    assert!(!description.contains("`registry.npmjs.org` is not"), "{description}");
    assert!(!description.contains("`~/.volta` is not"), "{description}");
    assert_eq!(model.seen(), [] as [Seen; 0]);
}

// A grant of empty lists grants nothing, so a list of it puts no worker
// grant, as no grants put none.
#[tokio::test]
async fn empty_worker_grant() {
    let grants = [Grant::new()];
    let project = scratch();
    let model = ScriptedModel::answering([PASSED]);

    ask_as(&model, &project, grants).await.verdict();

    let seen = model.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].worker, None);
    model.assert_exhausted();
}

// The adapter's check reads the accepted verdict once, beside the tree: a
// tree that breaks the adapter's rule refuses the call naming the finding,
// which is never put to the model. The one correction is the gate's, for a
// malformed result alone.
#[tokio::test]
async fn check_refuses() {
    let project = scratch();
    project.write("Cargo.toml", "[workspace]\nmembers = []\n");
    let model = ScriptedModel::answering([STRAY, PASSED]);

    let error = ask_checked(&model, &project, VerifyCheck::MembersList).await.error();

    assert_eq!(error.code(), "bad_request", "{error}");
    assert!(
        error.description().contains(
            "the adapter's checks refuse the tree the verdict judged:\n- `Cargo.toml` lacks the \
             members list"
        ),
        "{error}"
    );
    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 2, "the gate's correction, then the accepted verdict");
    let correction = exchanges[0].outcome.as_ref().expect_err("the stray check is refused");
    assert!(correction.contains("judges `REQ-009`"), "{correction}");
    assert!(!correction.contains("Cargo.toml"), "the adapter's rule is no correction");
    assert_eq!(exchanges[1].outcome, Ok(String::new()), "the well-formed verdict is accepted");
    model.assert_exhausted();
}

// A tree the adapter's rule passes leaves the verdict as answered: a failed
// check stands for the caller to judge, the check reading it once.
#[tokio::test]
async fn check_passes() {
    let project = scratch();
    project.write("Cargo.toml", "[workspace]\nmembers = []\n");
    let model = ScriptedModel::answering([FAILED]);

    let outcome = ask_checked(&model, &project, VerifyCheck::MembersList).await.outcome();

    assert_eq!(outcome.verdict.checks[1].status, Status::Failed);
    assert_eq!(outcome.checks, 1, "the check reads the accepted verdict once");
    model.assert_exhausted();
}

// A check that fails ends the call with the adapter's error, one candidate
// accepted and no correction put.
#[tokio::test]
async fn check_error() {
    let project = scratch();
    let model = ScriptedModel::answering([PASSED]);

    let error = ask_checked(&model, &project, VerifyCheck::DirectoryAtManifest).await.error();

    assert_eq!(error.code(), "bad_request", "{error}");
    assert!(error.to_string().contains("a directory stands at"), "{error}");
    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 1, "one candidate, no correction: {exchanges:?}");
    assert_eq!(exchanges[0].outcome, Ok(String::new()), "the candidate ends the turn");
    model.assert_exhausted();
}

// A verification runs one program of its toolchain through the host in the
// copy it judges, with no model turn, under the union of the adapter's
// grants, and reads the exit code and output the host answered.
#[tokio::test]
async fn toolchain_run() {
    let project = scratch();
    let model = ScriptedModel::default();
    let grants = [Grant::new().egress(["registry.npmjs.org"]).read(["~/.nvm/versions/node"])];
    let scenario = VerifyScenario::new(assignment())
        .with_grants(grants)
        .with_commands([Command::new("npm").args(["test"])]);

    let exits = verify_ran(&project, &scenario, model.clone()).await.exits();

    model.assert_exhausted();
    assert!(model.seen().is_empty(), "no turn is put");
    let [exit] = exits.as_slice() else { panic!("one exit: {exits:?}") };
    assert_eq!(exit.code, Some(1));
    assert_eq!(exit.stderr, ECHOED);
    let sent: serde_json::Value = serde_json::from_str(&exit.stdout).expect("the echoed command");
    assert_eq!(
        sent,
        serde_json::json!({
            "program": "npm",
            "args": ["test"],
            "timeout-ms": 600_000,
            "grant": {
                "egress": ["registry.npmjs.org"],
                "read": ["~/.nvm/versions/node"],
                "env": [],
            },
        })
    );
}
