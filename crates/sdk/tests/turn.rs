//! Tests single-seam extraction turns, tool calls, and claim validation.

#![cfg(not(target_arch = "wasm32"))]

mod support;

use emery_sdk::{Claim, Evidence, Lexicon, words};
use omnia_sdk::ErrorKind;
use omnia_test::SeenFormat;
use omnia_test::host::{Lent, ScriptedModel, scratch};
use omnia_wasi_model::ModelClient;
use support::by_file::{FailKind, ScriptFailures};
use support::harness::{DriverRun, extract, extract_in};
use test_programs::protocol::{ExtractScenario, InputSpec, SeamSpec, WorkspaceInput};

const VALID: &str = r#"{"claims":[
    {"kind":"requirement","id":"password-reset.request","statement":"Users reset by email."},
    {"kind":"decision"}
]}"#;

fn workspace(name: &str) -> InputSpec {
    InputSpec::Workspace(WorkspaceInput {
        name: name.to_owned(),
        subpath: None,
        files: Vec::new(),
    })
}

fn subpath_workspace(name: &str, subpath: &str) -> InputSpec {
    InputSpec::Workspace(WorkspaceInput {
        name: name.to_owned(),
        subpath: Some(subpath.to_owned()),
        files: Vec::new(),
    })
}

fn value(name: &str, text: &str) -> InputSpec {
    InputSpec::Value {
        name: name.to_owned(),
        text: text.to_owned(),
    }
}

fn stemmed<const N: usize>(text: &str, stems: [&str; N]) -> SeamSpec {
    SeamSpec::Custom {
        text: text.to_owned(),
        files: Vec::new(),
        stems: stems.into_iter().map(str::to_owned).collect(),
        anchors: Vec::new(),
        packages: Vec::new(),
    }
}

fn files_seam<const N: usize>(files: [&str; N]) -> SeamSpec {
    SeamSpec::Files {
        files: files.into_iter().map(str::to_owned).collect(),
    }
}

fn scenario(input: InputSpec, seam: SeamSpec) -> ExtractScenario {
    ExtractScenario {
        adapter_id: "source:probe".to_owned(),
        input,
        seams: vec![seam],
        omit_extract_prompt: false,
    }
}

async fn ask<M: ModelClient + Clone + 'static>(
    model: M, input: InputSpec, seam: SeamSpec,
) -> DriverRun<Evidence> {
    extract(&scenario(input, seam), model).await
}

#[tokio::test]
async fn request_shape() {
    let project = scratch();
    let model = ScriptedModel::answering([VALID]);

    let accepted = extract_in(
        &project,
        &scenario(subpath_workspace("docs", "docs"), SeamSpec::Whole),
        model.clone(),
    )
    .await
    .evidence();
    assert_eq!(accepted.claims.len(), 2);

    let seen = model.seen();
    assert_eq!(seen.len(), 1);
    let request = &seen[0];
    let claims = emery_sdk::body(emery_sdk::RUNTIME, "claims.md").expect("embedded");
    let system = format!("SYSTEM\n\n---\n\n{claims}");
    assert_eq!(request.system.as_deref(), Some(system.as_str()));
    let host_root = project.path().to_str().expect("UTF-8 scratch root");
    assert!(
        !request.messages[0].contains("./docs") && !request.messages[0].contains(host_root),
        "the lend carries the root, not the brief: {}",
        request.messages[0]
    );
    assert_eq!(
        request.messages,
        [concat!(
            "Extract the claim set of the source `docs` bound to adapter `source:probe`.\n\n",
            "`$SOURCE_DIR` is the bound source tree, lent read-only: the root of every file you ",
            "can read, and the root every `path` is relative to. Walk it as the prompt ",
            "describes.\n\n",
            "Anchor every `path` relative to `$SOURCE_DIR`. Nothing outside it is reachable; ",
            "extract mines only this source.\n\n",
            "The claim rules (`claims.md`) are already in the system prompt; the prompt's ",
            "further references are available through this call's `read_doc` tool (`list_docs` ",
            "enumerates them); load referenced bodies on demand.\n\n",
            "Answer with one JSON object matching the gated claims schema. The caller persists ",
            "the document; do not write it yourself."
        )]
    );
    assert!(request.check, "acceptance is the check, not the reply text");
    assert_eq!(request.tools, ["list_docs", "read_doc"], "the corpus is offered through tools");
    assert_eq!(request.workspace.as_deref(), Some("docs"), "the lend follows the input");
    assert_eq!(
        model.lent(),
        [Some(Lent::at(project.path().join("docs"), false))],
        "the subpath is lent"
    );

    let SeenFormat::Schema { name, schema } = &request.format else {
        panic!("evidence is steered by schema");
    };
    assert_eq!(name, "evidence-docs-0", "the question is labelled by source and seam");
    let schema: serde_json::Value = serde_json::from_str(schema).expect("generated schema parses");
    assert!(schema.pointer("/properties/kind").is_none(), "the answer is claims alone: {schema}");
    let claim = schema.pointer("/$defs/Claim").expect("Claim definition");
    assert_eq!(
        claim.pointer("/properties/id/pattern").and_then(serde_json::Value::as_str),
        Some("^[a-z0-9]+(-[a-z0-9]+)*(\\.[a-z0-9]+(-[a-z0-9]+)*)*$")
    );
    assert!(claim.pointer("/properties/synopsis").is_some(), "schema tracks the DTO");
    assert_ne!(
        claim.get("additionalProperties"),
        Some(&serde_json::Value::Bool(false)),
        "open claim extras stay admitted"
    );
    model.assert_exhausted();
}

// A corpus without `extract.md` is the adapter build's own defect.
#[tokio::test]
async fn missing_prompt() {
    let model = ScriptedModel::default();
    let scenario = ExtractScenario {
        adapter_id: "source:mute".to_owned(),
        input: workspace("docs"),
        seams: vec![SeamSpec::Whole],
        omit_extract_prompt: true,
    };

    let error = extract(&scenario, model.clone()).await.error();

    assert_eq!(error.code(), "server_error");
    assert!(error.description().contains("`extract.md` is not embedded"), "{error}");
    assert!(model.seen().is_empty(), "nothing was asked");
}

#[tokio::test]
async fn inline_value() {
    let model = ScriptedModel::answering([VALID]);

    ask(model.clone(), value("brief", "Ship it."), SeamSpec::Whole).await.evidence();
    let request = &model.seen()[0];
    assert!(request.workspace.is_none(), "no lend for an inline value");
    assert_eq!(model.lent(), [None], "no directory lent for an inline value");
    let user = &request.messages[0];
    assert!(user.contains("the source `brief` bound to"), "{user}");
    assert!(user.contains("no `$SOURCE_DIR` is lent:\n\nShip it.\n\n"), "{user}");
    model.assert_exhausted();
}

// A seam's text leads the turn and the input follows it; with no stems,
// nothing is appended between the input and the closing rule.
#[tokio::test]
async fn prepared_turn() {
    let model = ScriptedModel::answering([VALID]);

    ask(
        model.clone(),
        value("brief", "Ship it."),
        SeamSpec::Note {
            text: "THE NOTE".to_owned(),
        },
    )
    .await
    .evidence();
    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains(
            "bound to adapter `source:probe`.\n\nTHE NOTE\n\nThe bound seam is this inline \
             value; no `$SOURCE_DIR` is lent:\n\nShip it.\n\nNothing else is reachable; extract \
             mines only this source.\n\nThe claim rules"
        ),
        "{user}"
    );
    model.assert_exhausted();
}

// The files are listed in the seam's order, once each, `.` segments dropped,
// so every anchor the model answers is already root-relative; with no files at
// the root there is nothing to lay out, so they are listed.
#[tokio::test]
async fn files_turn() {
    let project = scratch();
    let model = ScriptedModel::answering([VALID]);
    let seam = files_seam(["guide/setup.md", "./guide/intro.md", "guide/intro.md", "api.md"]);

    extract_in(&project, &scenario(subpath_workspace("docs", "docs"), seam), model.clone())
        .await
        .evidence();

    let request = &model.seen()[0];
    assert_eq!(request.workspace.as_deref(), Some("docs"), "the root is lent");
    let user = &request.messages[0];
    assert!(
        user.contains(
            "`$SOURCE_DIR` is the bound source tree, lent read-only: the root of every file you \
             can read. Mine these files beneath it and nothing else:\n\n\
             - `guide/setup.md`\n- `guide/intro.md`\n- `api.md`\n\n\
             Anchor every `path` relative to `$SOURCE_DIR`, within these files."
        ),
        "{user}"
    );
    let host_root = project.path().to_str().expect("UTF-8 scratch root");
    assert!(
        !user.contains("./docs") && !user.contains(host_root),
        "the lend carries the root, not the brief: {user}"
    );
    model.assert_exhausted();
}

// Files that fit within INLINE_BYTES together ride the turn whole, numbered
// from 1, in a fence no run of backticks inside can close.
#[tokio::test]
async fn files_laid() {
    let model = ScriptedModel::answering([VALID]);
    let project = scratch();
    project.write("api.md", "# API\n\n```ts\nexport const x = 1;\n```\n");
    project.write("guide/intro.md", "# Intro\nOne line, no trailing newline");

    extract_in(
        &project,
        &scenario(workspace("docs"), files_seam(["api.md", "guide/intro.md"])),
        model.clone(),
    )
    .await
    .evidence();

    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains(
            "Mine these files beneath it and nothing else. Each is laid out here whole, every \
             line led by its number, so cite `#L<n>` from the numbers shown rather than reading \
             it again:\n\n\
             ### `api.md` (5 lines)\n\n````\n1|# API\n2|\n3|```ts\n4|export const x = 1;\n5|```\n````\n\n\
             ### `guide/intro.md` (2 lines)\n\n```\n1|# Intro\n2|One line, no trailing newline\n```\n\n\
             Anchor every `path` relative to `$SOURCE_DIR`, within these files."
        ),
        "{user}"
    );
    model.assert_exhausted();
}

// The leading files are inlined for as long as they fit within INLINE_BYTES
// together; the first past it, or one that is not text, and every file after
// it are listed. A first file that does not fit leaves every file listed.
#[tokio::test]
async fn files_listed() {
    let budget = usize::try_from(emery_sdk::INLINE_BYTES).expect("fits");
    let project = scratch();
    project.write("a.md", "x".repeat(budget));
    project.write("b.md", "one byte over");
    project.write("c.md", "after");

    let model = ScriptedModel::answering([VALID]);
    extract_in(
        &project,
        &scenario(workspace("docs"), files_seam(["a.md", "b.md", "c.md"])),
        model.clone(),
    )
    .await
    .evidence();
    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains(
            "Mine these files beneath it and nothing else. The first is laid out here whole, \
             every line led by its number, so cite `#L<n>` from the numbers shown rather than \
             reading it again; the rest are listed after it, to read from `$SOURCE_DIR` as the \
             seam reaches them:\n\n### `a.md` (1 line)"
        ),
        "{user}"
    );
    assert!(
        user.contains(
            "```\n\nThe rest of this seam's files:\n\n- `b.md`\n- `c.md`\n\nAnchor every"
        ),
        "{user}"
    );
    model.assert_exhausted();

    let model = ScriptedModel::answering([VALID]);
    extract_in(
        &project,
        &scenario(workspace("docs"), files_seam(["b.md", "a.md", "c.md"])),
        model.clone(),
    )
    .await
    .evidence();
    let user = &model.seen()[0].messages[0];
    assert!(user.contains("The first is laid out"), "{user}");
    assert!(user.contains("### `b.md` (1 line)"), "{user}");
    assert!(user.contains("The rest of this seam's files:\n\n- `a.md`\n- `c.md`\n\n"), "{user}");
    model.assert_exhausted();

    let binary = scratch();
    binary.write("blob.bin", [0xff, 0xfe, 0x00]);
    binary.write("a.md", "text");
    let model = ScriptedModel::answering([VALID]);
    extract_in(
        &binary,
        &scenario(workspace("docs"), files_seam(["blob.bin", "a.md"])),
        model.clone(),
    )
    .await
    .evidence();
    let user = &model.seen()[0].messages[0];
    assert!(user.contains("nothing else:\n\n- `blob.bin`\n- `a.md`\n\n"), "{user}");
    assert!(!user.contains("laid out"), "{user}");
    model.assert_exhausted();
}

// The turn reads text, lend, stems, anchor rule: one stem appends the stem
// rule after the lend; several are offered as a set, sorted and deduplicated.
#[tokio::test]
async fn note_stems() {
    let model = ScriptedModel::answering([VALID, VALID]);
    let one = stemmed(
        "Surface `POST /orders` — entry `src/routes.ts` — stem `orders`.",
        ["password-reset"],
    );
    let several = stemmed("Mine the tree.", ["reset", "password-reset", "reset"]);

    ask(model.clone(), workspace("code"), one).await.evidence();
    ask(model.clone(), workspace("code"), several).await.evidence();

    let seen = model.seen();
    assert!(
        seen[0].messages[0].contains(
            "— stem `orders`.\n\n`$SOURCE_DIR` is the bound source tree, lent read-only: the \
             root of every file you can read, and the root every `path` is relative to. Walk it \
             as the prompt describes.\n\nLead every `requirement`, `criterion`, and `retire` id \
             with the stem `password-reset` as its first dotted segment; an id under another \
             stem is refused.\n\nAnchor every `path` relative to `$SOURCE_DIR`. Nothing outside \
             it is reachable; extract mines only this source.\n\nThe claim rules"
        ),
        "{}",
        seen[0].messages[0]
    );
    assert!(
        seen[1].messages[0].contains(
            "as the prompt describes.\n\nLead every `requirement`, `criterion`, and `retire` id \
             with one of the stems `password-reset`, `reset` as its first dotted segment"
        ),
        "{}",
        seen[1].messages[0]
    );
    model.assert_exhausted();
}

// Files and stems together: the stem rule sits between the inlined files and
// the anchor rule, so the model reads what to mine before what to call it.
#[tokio::test]
async fn files_stems() {
    let model = ScriptedModel::answering([VALID]);
    let project = scratch();
    project.write("src/routes.ts", "export const x = 1;\n");
    let seam = SeamSpec::Custom {
        text: "Surface `POST /password-reset` — entry `src/routes.ts`.".to_owned(),
        files: vec!["src/routes.ts".to_owned()],
        stems: vec!["password-reset".to_owned()],
        anchors: Vec::new(),
        packages: Vec::new(),
    };

    extract_in(&project, &scenario(workspace("code"), seam), model.clone()).await.evidence();

    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains(
            "bound to adapter `source:probe`.\n\nSurface `POST /password-reset` — entry \
             `src/routes.ts`.\n\n`$SOURCE_DIR` is the bound source tree, lent read-only: the \
             root every `path` is relative to. Mine these files beneath it and nothing else. \
             Each is laid out here whole, every line led by its number, so cite `#L<n>` from the \
             numbers shown rather than reading it again:\n\n### `src/routes.ts` (1 \
             line)\n\n```\n1|export const x = 1;\n```\n\nLead every `requirement`, `criterion`, \
             and `retire` id with the stem `password-reset` as its first dotted segment; an id \
             under another stem is refused.\n\nAnchor every `path` relative to `$SOURCE_DIR`, \
             within these files. Nothing outside it is reachable; extract mines only this \
             source.\n\nThe claim rules"
        ),
        "{user}"
    );
    model.assert_exhausted();
}

// A stem outside the grammar is the adapter's own defect, refused before a
// turn is spent.
#[tokio::test]
async fn note_defects() {
    let model = ScriptedModel::default();
    let error =
        ask(model.clone(), value("brief", "Ship it."), stemmed("Mine.", ["Orders"])).await.error();
    assert_eq!(error.code(), "server_error");
    assert!(error.description().contains("stem `Orders` is not lowercase kebab-case"), "{error}");
    assert!(model.seen().is_empty(), "no turn was spent");
}

// A `requirement` or `criterion` id under another stem is a finding; other
// kinds and the stemless are not held.
#[tokio::test]
async fn stem_findings() {
    let model = ScriptedModel::answering([
        r#"{"claims":[
            {"kind":"requirement","id":"orders.create","statement":"Creates."},
            {"kind":"criterion","id":"order.created","criterion":"201."},
            {"kind":"excerpt","id":"users.create"},
            {"kind":"requirement","statement":"Unnamed."}
        ]}"#,
        r#"{"claims":[{"kind":"requirement","id":"orders.create","statement":"Creates."}]}"#,
    ]);
    let seam = stemmed("Mine.", ["orders", "invoices"]);

    let accepted = ask(model.clone(), value("brief", "Ship it."), seam).await.evidence();
    assert_eq!(accepted.claims.len(), 1);

    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the stray stem is refused");
    assert!(
        correction.contains(
            "claim 1: id `order.created` leads with `order`, not a stem of this seam \
             (`invoices`, `orders`)"
        ),
        "{correction}"
    );
    let findings = correction.split("## Findings").nth(1).expect("a findings section");
    assert!(!findings.contains("claim 2:"), "an excerpt is not held: {findings}");
    assert!(findings.contains("claims require an id"), "the gate's findings ride too");
    model.assert_exhausted();
}

// A `requirement` or `criterion` naming a technology in its id or its body
// is a finding, over the fixed names and the seam's packages alike, each
// name listed; a `call` or `excerpt` carries the technology and is not held,
// and a statement by role passes however many packages the seam imports.
#[tokio::test]
async fn technology_findings() {
    assert_eq!(
        Lexicon::from_packages([
            "@azure/keyvault-secrets/subpath",
            "@aws-sdk/client-s3",
            "@/empty",
            "@",
            "socket.io/client",
            "pymongo",
            "py",
            "bullmq",
            "mq",
            "sqlalchemy",
            "requests",
            "boto3",
            "boto3",
        ]),
        Lexicon::with([
            "azure",
            "keyvaultsecrets",
            "awssdk",
            "clients3",
            "socketio",
            "pymongo",
            "bullmq",
            "sqlalchemy",
            "boto3",
        ])
    );

    let lexicon = Lexicon::from_packages(["@azure/keyvault-secrets"]);
    assert_eq!(
        lexicon.names("Event Hubs and Key Vault Secrets and Event Hub and Key Vault"),
        ["eventhubs", "keyvaultsecrets", "eventhub", "keyvault"]
    );
    assert_eq!(lexicon.names("ek s"), Vec::<String>::new());

    assert_eq!(words("IORedis2Client"), ["io", "redis2", "client"]);
    assert_eq!(words("v2Beta"), ["v2", "beta"]);

    let model = ScriptedModel::answering([
        r#"{"claims":[
            {"kind":"requirement","id":"start.credentials","statement":"useConfluentKafkaConfig reads the credentials from Key Vault before the Kafka clients are constructed."},
            {"kind":"requirement","id":"key-vault.refuse-empty","statement":"Refuses to start when the secret is empty."},
            {"kind":"criterion","id":"start.credentials.host","criterion":"KEYVAULT_HOST names the vault the credentials are read from."},
            {"kind":"criterion","id":"start.credentials.client","criterion":"The keyvault-secrets client is constructed once."},
            {"kind":"call","callee":"kafkajs:Kafka","synopsis":"Constructs the Kafka client."},
            {"kind":"excerpt","synopsis":"KAFKA_HOSTS, the broker list."},
            {"kind":"requirement","id":"start.ready","statement":"Each converted event is published to the outbound stream."}
        ]}"#,
        r#"{"claims":[
            {"kind":"requirement","id":"start.credentials","statement":"Credentials are obtained before the message clients are constructed."},
            {"kind":"requirement","id":"secrets.refuse-empty","statement":"Refuses to start when the secret is empty."}
        ]}"#,
    ]);
    let seam = SeamSpec::Custom {
        text: "Mine.".to_owned(),
        files: Vec::new(),
        stems: Vec::new(),
        anchors: Vec::new(),
        packages: vec!["@azure/keyvault-secrets".to_owned()],
    };

    let accepted = ask(model.clone(), value("brief", "Ship it."), seam).await.evidence();
    assert_eq!(accepted.claims.len(), 2);

    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the technology is refused");
    for finding in [
        "- claim 0: `statement` names the technology `confluent`, `kafka`, `keyvault`; state what \
         the system does by the role the technology plays, and carry the technology in a `call` \
         or `excerpt`",
        "- claim 1: id `key-vault.refuse-empty` names the technology `keyvault`; name the surface \
         and the behaviour for the role they play, and carry the technology in a `call` or \
         `excerpt`",
        "- claim 2: `criterion` names the technology `keyvault`;",
        "- claim 3: `criterion` names the technology `keyvaultsecrets`;",
    ] {
        assert!(correction.contains(finding), "{finding}: {correction}");
    }
    for held in ["claim 4:", "claim 5:", "claim 6:"] {
        assert!(!correction.contains(held), "{held} is no finding: {correction}");
    }
    assert_eq!(exchanges[1].outcome, Ok(String::new()), "the corrected answer is accepted");
    model.assert_exhausted();
}

// A `retire` is held to the seam's stems and lexicon as a `requirement` is:
// an off-stem id and a statement naming a technology each come back as a
// finding, and the brief's stem sentence names the kind.
#[tokio::test]
async fn retire_findings() {
    let laden: Evidence = serde_json::from_str(
        r#"{"claims":[
            {"kind":"retire","id":"orders.export","statement":"Withdrawn.","criterion":"No export link."},
            {"kind":"retire","id":"orders.notify","statement":"Withdrawn.","callee":"mailer:send","signature":"fn notify()"},
            {"kind":"retire","id":"orders.create","statement":"Withdrawn.","route":"POST /orders","message":"orders.created"}
        ]}"#,
    )
    .expect("evidence parses");
    let findings = laden.findings();
    assert_eq!(findings.len(), 5, "one finding per refused extra: {findings:?}");
    for (finding, expected) in findings.iter().zip([
        "claim 0: `retire` `orders.export` carries extra `criterion`, which belongs to another \
         kind",
        "claim 1: `retire` `orders.notify` carries extra `callee`",
        "claim 1: `retire` `orders.notify` carries extra `signature`",
        "claim 2: `retire` `orders.create` carries extra `route`",
        "claim 2: `retire` `orders.create` carries extra `message`",
    ]) {
        assert!(finding.contains(expected), "{expected}: {findings:?}");
    }

    let model = ScriptedModel::answering([
        r#"{"claims":[
            {"kind":"requirement","id":"orders.create","statement":"Creates."},
            {"kind":"retire","id":"exports.csv","statement":"The export is withdrawn."},
            {"kind":"retire","id":"orders.notify","statement":"Events are no longer sent to the Kafka producer."}
        ]}"#,
        r#"{"claims":[
            {"kind":"requirement","id":"orders.create","statement":"Creates."},
            {"kind":"retire","id":"orders.export","statement":"The export is withdrawn."},
            {"kind":"retire","id":"orders.notify","statement":"Events are no longer published to the outbound stream."}
        ]}"#,
    ]);
    let seam = stemmed("Mine.", ["orders"]);

    let accepted = ask(model.clone(), value("brief", "Ship it."), seam).await.evidence();
    assert_eq!(accepted.claims.len(), 3);

    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains(
            "Lead every `requirement`, `criterion`, and `retire` id with the stem `orders`"
        ),
        "{user}"
    );
    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the retires are refused");
    for finding in [
        "- claim 1: id `exports.csv` leads with `exports`, not a stem of this seam (`orders`)",
        "- claim 2: `statement` names the technology `kafka`;",
    ] {
        assert!(correction.contains(finding), "{finding}: {correction}");
    }
    assert!(!correction.contains("claim 0:"), "{correction}");
    assert_eq!(exchanges[1].outcome, Ok(String::new()), "the corrected answer is accepted");
    model.assert_exhausted();
}

// A `retire` naming a design decision withdraws that decision, so its
// statement may name what the decision chose; the id still leads with the
// seam's stem, and one withdrawing a behaviour is still held to its role.
// The first claim is the one the engine matches in `tests/change.rs`.
#[tokio::test]
async fn decision_withdrawn() {
    let model = ScriptedModel::answering([
        r#"{"claims":[
            {"kind":"retire","id":"orders.export-response","statement":"Withdraw ADR-001, the JSON order export response decision."},
            {"kind":"retire","id":"orders.notify-store","statement":"Withdraw ADR-002, which kept the notifications in Kafka."},
            {"kind":"retire","id":"exports.response","statement":"Withdraw ADR-003."},
            {"kind":"retire","id":"orders.notify","statement":"Retire the Kafka notification; keep the delivery decision ADR-002."}
        ]}"#,
        r#"{"claims":[
            {"kind":"retire","id":"orders.export-response","statement":"Withdraw ADR-001, the JSON order export response decision."},
            {"kind":"retire","id":"orders.notify-store","statement":"Withdraw ADR-002, which kept the notifications in Kafka."}
        ]}"#,
    ]);
    let seam = stemmed("Mine.", ["orders"]);

    let accepted = ask(model.clone(), value("brief", "Ship it."), seam).await.evidence();

    let withdrawn: Vec<Vec<String>> =
        accepted.claims.iter().map(Claim::withdrawn_decisions).collect();
    assert_eq!(withdrawn, [vec!["ADR-001".to_owned()], vec!["ADR-002".to_owned()]]);
    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("two claims are refused");
    for finding in [
        "- claim 2: id `exports.response` leads with `exports`, not a stem of this seam",
        "- claim 3: `statement` names the technology `kafka`;",
    ] {
        assert!(correction.contains(finding), "{finding}: {correction}");
    }
    assert!(
        !correction.contains("claim 1:"),
        "a decision's withdrawal names its choice: {correction}"
    );
    model.assert_exhausted();
}

// A `path` is held to the lend: the file exists, is within the seam's files,
// and holds the cited lines.
#[tokio::test]
async fn path_findings() {
    let project = scratch();
    project.write("api.md", "one\ntwo\nthree\n");
    project.write("guide/intro.md", "intro");
    project.write("notes/todo.md", "todo");
    std::fs::create_dir_all(project.path().join("dir.md")).expect("a directory named like a file");
    let model = ScriptedModel::answering([
        r#"{"claims":[
            {"kind":"requirement","id":"a.one","statement":"x","path":"api.md#L1-L3"},
            {"kind":"requirement","id":"a.two","statement":"x","path":"./api.md#L4"},
            {"kind":"requirement","id":"a.three","statement":"x","path":"notes/todo.md"},
            {"kind":"requirement","id":"a.four","statement":"x","path":"guide/missing.md"},
            {"kind":"requirement","id":"a.five","statement":"x","path":"dir.md"},
            {"kind":"requirement","id":"a.six","statement":"x","path":"guide/intro.md#L1"},
            {"kind":"requirement","id":"a.seven","statement":"x","path":"../x.md"}
        ]}"#,
        r#"{"claims":[{"kind":"requirement","id":"a.one","statement":"x","path":"api.md#L3"}]}"#,
    ]);
    let seam = files_seam(["api.md", "guide/intro.md", "guide/missing.md", "dir.md"]);

    let accepted =
        extract_in(&project, &scenario(workspace("docs"), seam), model.clone()).await.evidence();
    assert_eq!(accepted.claims[0].path.as_deref(), Some("api.md#L3"));

    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the anchors are refused");
    for finding in [
        "claim 1: path `./api.md#L4` cites line 4, but `api.md` has 3 lines",
        "claim 2: path `notes/todo.md` is outside this seam; anchor within the files it mines",
        "claim 3: path `guide/missing.md` names no regular file under the lent tree",
        "claim 4: path `dir.md` names no regular file under the lent tree",
        "claim 6: path `../x.md` escapes the root",
    ] {
        assert!(correction.contains(finding), "{finding}: {correction}");
    }
    assert!(!correction.contains("claim 0:"), "a sound anchor is no finding: {correction}");
    assert!(!correction.contains("claim 5:"), "the last line is within the file: {correction}");
    assert_eq!(
        correction.matches("claim 6:").count(),
        1,
        "a malformed anchor is the gate's finding alone: {correction}"
    );
    model.assert_exhausted();
}

// A seam naming no file holds a `path` to the tree alone. A `path` on an
// inline value cites nothing.
#[tokio::test]
async fn path_whole() {
    let project = scratch();
    project.write("api.md", "one\n");
    let model = ScriptedModel::answering([
        r#"{"claims":[
            {"kind":"requirement","id":"a.one","statement":"x","path":"api.md#L1"},
            {"kind":"requirement","id":"a.two","statement":"x","path":"nope.md"}
        ]}"#,
        r#"{"claims":[{"kind":"requirement","id":"a.one","statement":"x","path":"api.md"}]}"#,
    ]);
    extract_in(&project, &scenario(workspace("docs"), SeamSpec::Whole), model.clone())
        .await
        .evidence();
    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the ghost is refused");
    assert!(correction.contains("claim 1: path `nope.md` names no regular file"), "{correction}");
    assert!(!correction.contains("claim 0:"), "{correction}");
    model.assert_exhausted();

    let model = ScriptedModel::answering([
        r#"{"claims":[{"kind":"requirement","id":"a.one","statement":"x","path":"brief.md"}]}"#,
        VALID,
    ]);
    ask(model.clone(), value("brief", "Ship it."), SeamSpec::Whole).await.evidence();
    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("a path on a value");
    assert!(
        correction.contains(
            "claim 0: path `brief.md` cites a file, but the source is an inline value with no \
             tree lent"
        ),
        "{correction}"
    );
    model.assert_exhausted();
}

// A `requirement` is held to the seam's anchors: one sharing a line with a
// listed span is accepted, one at any other line — or citing a whole file
// against listed lines — is a finding naming the anchors in its file, the
// nearest sixteen of many; one in a file the seam anchors nothing in says so;
// a whole-file anchor listed covers its file; a `criterion` and the rest are
// not held. The brief says so.
#[tokio::test]
async fn anchor_findings() {
    let project = scratch();
    project.write("src/orders.ts", "one\ntwo\nthree\nfour\nfive\nsix\n");
    project.write("src/config.ts", "export const LIMIT = 3;\n");
    project.write("src/lib/util.ts", "one\ntwo\n");
    project.write("src/long.ts", "line\n".repeat(60));
    let model = ScriptedModel::answering([
        r#"{"claims":[
            {"kind":"requirement","id":"orders.create","statement":"x","path":"src/orders.ts#L3-L5"},
            {"kind":"requirement","id":"orders.wire","statement":"x","path":"src/orders.ts#L1"},
            {"kind":"requirement","id":"orders.whole","statement":"x","path":"src/orders.ts"},
            {"kind":"criterion","id":"orders.limit","criterion":"3","path":"src/orders.ts#L6"},
            {"kind":"requirement","id":"orders.config","statement":"x","path":"./src/config.ts"},
            {"kind":"requirement","id":"orders.past","statement":"x","path":"src/orders.ts#L9"},
            {"kind":"requirement","id":"orders.util","statement":"x","path":"src/lib/util.ts#L2"},
            {"kind":"requirement","id":"orders.long","statement":"x","path":"src/long.ts#L41"}
        ]}"#,
        r#"{"claims":[{"kind":"requirement","id":"orders.create","statement":"x","path":"src/orders.ts#L3"}]}"#,
    ]);
    let mut anchors = vec![
        "src/orders.ts#L5-L6".to_owned(),
        "src/orders.ts#L2-L3".to_owned(),
        "./src/config.ts".to_owned(),
    ];
    anchors.extend((1..=60).step_by(3).map(|line| format!("src/long.ts#L{line}")));
    let seam = SeamSpec::Custom {
        text: String::new(),
        files: vec![
            "src/orders.ts".to_owned(),
            "src/config.ts".to_owned(),
            "src/lib/util.ts".to_owned(),
            "src/long.ts".to_owned(),
        ],
        stems: Vec::new(),
        anchors,
        packages: Vec::new(),
    };

    let accepted =
        extract_in(&project, &scenario(workspace("code"), seam), model.clone()).await.evidence();
    assert_eq!(accepted.claims[0].path.as_deref(), Some("src/orders.ts#L3"));

    let user = &model.seen()[0].messages[0];
    assert!(
        user.contains(
            "A `requirement` anchors at one of the lines the text above lists — where its \
             behaviour starts; one anchored at any other line is refused.\n\nAnchor every `path`"
        ),
        "{user}"
    );
    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the stray anchors are refused");
    for finding in [
        "claim 1: path `src/orders.ts#L1` is at none of the lines this seam names for a \
         `requirement`; in `src/orders.ts` it names L2-L3, L5-L6; anchor it at the one where its \
         behaviour starts, or leave it out",
        "claim 2: path `src/orders.ts` is at none of the lines this seam names for a \
         `requirement`; in `src/orders.ts` it names L2-L3, L5-L6;",
        "claim 5: path `src/orders.ts#L9` cites line 9, but `src/orders.ts` has 6 lines",
        "claim 6: path `src/lib/util.ts#L2` is at none of the lines this seam names for a \
         `requirement`, and it names none in `src/lib/util.ts`; anchor it in a file where its \
         behaviour starts, or leave it out",
        "claim 7: path `src/long.ts#L41` is at none of the lines this seam names for a \
         `requirement`; in `src/long.ts` it names L13, L16, L19, L22, L25, L28, L31, L34, L37, \
         L40, L43, L46, L49, L52, L55, L58; anchor it",
    ] {
        assert!(correction.contains(finding), "{finding}: {correction}");
    }
    assert!(!correction.contains("claim 0:"), "an overlapping span is no finding: {correction}");
    assert!(!correction.contains("claim 3:"), "a criterion is not held: {correction}");
    assert!(!correction.contains("claim 4:"), "a whole-file anchor covers its file: {correction}");
    assert!(!correction.contains("L10, L13"), "the farthest anchors are left out: {correction}");
    assert_eq!(
        correction.matches("claim 5:").count(),
        1,
        "a line past the file is that finding alone: {correction}"
    );
    model.assert_exhausted();
}

// An anchor outside the grammar, or any anchor over an inline value, is the
// adapter's own defect, refused before a turn is spent.
#[tokio::test]
async fn anchor_defects() {
    let model = ScriptedModel::default();
    let seam = SeamSpec::Custom {
        text: String::new(),
        files: vec!["src/orders.ts".to_owned()],
        stems: Vec::new(),
        anchors: vec!["src/orders.ts#4".to_owned()],
        packages: Vec::new(),
    };
    let error = ask(model.clone(), workspace("code"), seam).await.error();
    assert_eq!(error.code(), "server_error");
    assert!(
        error.description().contains(
            "a seam's anchor `src/orders.ts#4` is not `<path>`, `<path>#L<n>`, or \
             `<path>#L<n>-L<n>`"
        ),
        "{error}"
    );

    let seam = SeamSpec::Custom {
        text: String::new(),
        files: Vec::new(),
        stems: Vec::new(),
        anchors: vec!["brief.md#L1".to_owned()],
        packages: Vec::new(),
    };
    let error = ask(model.clone(), value("brief", "Ship it."), seam).await.error();
    assert_eq!(error.code(), "server_error");
    assert!(
        error.description().contains("a seam names anchors, but the source is an inline value"),
        "{error}"
    );
    assert!(model.seen().is_empty(), "no turn was spent");
}

// Answered from the adapter's corpus, then from the SDK's runtime references,
// which the adapter never lists. No system document is offered, since the
// prompt and the claim rules ride this turn's system already. A read still
// answers each.
#[tokio::test]
async fn doc_refs() {
    let model = ScriptedModel::answering([VALID]).calling(
        0,
        [
            ("list_docs", "{}"),
            ("read_doc", r#"{"path":"references/greeting.md"}"#),
            ("read_doc", r#"{"path":"claims.md"}"#),
            ("read_doc", r#"{"path":"extract.md"}"#),
        ],
    );

    ask(model.clone(), value("brief", "Ship it."), SeamSpec::Whole).await.evidence();
    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 5, "four reference calls, then the check");
    assert_eq!(
        exchanges[0].outcome.as_deref(),
        Ok(r#"{"paths":["references/greeting.md","reconciliation.md"]}"#),
        "`list_docs` lists no system document"
    );
    assert_eq!(
        exchanges[1].outcome.as_deref(),
        Ok(r#"{"path":"references/greeting.md","body":"Greet warmly."}"#)
    );
    let runtime: serde_json::Value =
        serde_json::from_str(exchanges[2].outcome.as_deref().expect("the runtime table answers"))
            .expect("a JSON answer");
    assert_eq!(runtime["path"], "claims.md");
    assert_eq!(
        runtime["body"],
        emery_sdk::body(emery_sdk::RUNTIME, "claims.md").expect("embedded")
    );
    assert_eq!(
        exchanges[3].outcome.as_deref(),
        Ok(r#"{"path":"extract.md","body":"SYSTEM"}"#),
        "`read_doc` still answers an unlisted document"
    );
    assert_eq!(exchanges[4].tool, "check");
    assert_eq!(exchanges[4].outcome, Ok(String::new()));
    model.assert_exhausted();
}

// The engine never sees the claim it would otherwise refuse.
#[tokio::test]
async fn gate_findings() {
    let open: Evidence = serde_json::from_str(
        r#"{"claims":[
            {"kind":"excerpt","synopsis":{"headline":"structured"}},
            {"kind":"decision","synopsis":"kept"}
        ]}"#,
    )
    .expect("evidence parses");
    let odd = &open.claims[0];
    assert!(odd.synopsis.is_none(), "non-string synopsis is dropped");
    let clean = &open.claims[1];
    assert_eq!(clean.synopsis.as_deref(), Some("kept"), "modeled shapes still parse");

    let model = ScriptedModel::answering([r#"{"claims":[{"kind":"requirement"}]}"#, VALID]);

    let accepted = ask(model.clone(), value("brief", "Ship it."), SeamSpec::Whole).await.evidence();
    assert_eq!(accepted.claims.len(), 2);

    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 2, "one rejection, one acceptance");
    assert_eq!(exchanges[0].tool, "check");
    let correction = exchanges[0].outcome.as_ref().expect_err("the first candidate is rejected");
    assert!(correction.contains("## Previous answer (rejected)"), "{correction}");
    assert!(correction.contains("## Findings"), "{correction}");
    assert!(correction.contains("`requirement` claims require an id"), "{correction}");
    assert!(correction.contains("missing extra `statement`"), "{correction}");
    assert_eq!(exchanges[1].outcome, Ok(String::new()));
    assert_eq!(model.seen().len(), 2, "one scripted answer per attempt");
    model.assert_exhausted();
}

// A kind outside the closed taxonomy fails the answer's shape, so the model
// is told the kind and answers again.
#[tokio::test]
async fn removed_kind() {
    let model = ScriptedModel::answering([
        r#"{"claims":[{"kind":"diagram","synopsis":"Reset flow."}]}"#,
        VALID,
    ]);

    let accepted = ask(model.clone(), value("brief", "Ship it."), SeamSpec::Whole).await.evidence();
    assert_eq!(accepted.claims.len(), 2);

    let exchanges = model.exchanges();
    assert_eq!(exchanges.len(), 2, "one rejection, one acceptance");
    let correction = exchanges[0].outcome.as_ref().expect_err("the removed kind is rejected");
    assert!(correction.contains("unknown variant `diagram`"), "{correction}");
    assert_eq!(exchanges[1].outcome, Ok(String::new()));
    model.assert_exhausted();
}

// The last findings surface, so the host's own error is never the adapter's answer.
#[tokio::test]
async fn rounds_exhausted() {
    let model = ScriptedModel::answering([
        r#"{"claims":[{"kind":"criterion","id":"Not.Valid","criterion":"x"}]}"#,
    ]);

    let error = ask(model.clone(), value("brief", "Ship it."), SeamSpec::Whole).await.error();
    assert_eq!(error.kind(), ErrorKind::BadRequest, "spent rounds are a bad request: {error}");
    assert_eq!(error.code(), "exhausted");
    assert!(error.description().contains("budget is exhausted"), "{error}");
    assert!(error.description().contains("id `Not.Valid` does not match"), "{error}");
    assert_eq!(model.exchanges().len(), 1, "one check, rejected");
    model.assert_exhausted();
}

#[tokio::test]
async fn invalid_request() {
    let model = ScriptFailures::new([Err(FailKind::Invalid("no such model".to_owned()))]);

    let error = ask(model.clone(), value("brief", "Ship it."), SeamSpec::Whole).await.error();
    assert_eq!(error.kind(), ErrorKind::ServerError);
    assert_eq!(error.code(), "invalid");
    assert_eq!(error.description(), "no such model");
    assert_eq!(model.seen(), 1);
    model.assert_exhausted();
}

// The kind of source is the adapter's metadata, never the model's to state.
#[tokio::test]
async fn stray_kind() {
    let model =
        ScriptedModel::answering([r#"{"kind":"intent","claims":[{"kind":"decision"}]}"#, VALID]);

    let accepted = ask(model.clone(), value("brief", "Ship it."), SeamSpec::Whole).await.evidence();
    assert_eq!(accepted.claims.len(), 2);

    let exchanges = model.exchanges();
    let correction = exchanges[0].outcome.as_ref().expect_err("the stray key is refused");
    assert!(
        correction.contains("schema") || correction.contains("unknown field"),
        "a stray kind key is a schema miss: {correction}"
    );
    model.assert_exhausted();
}
