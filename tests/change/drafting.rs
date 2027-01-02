use super::*;

#[tokio::test]
async fn grouped_seams() {
    let incomplete = r#"{"groups":[{"claims":[0,1],"classes":[[0],[1]]}]}"#;
    let merged = r#"{"groups":[{"claims":[0,1,2],"classes":[[0,2],[1]]}]}"#;
    let draft = scenarios(&["start.persist", "start.recover"]);
    let mut provider = Provider::answering([incomplete, merged, &draft]);
    provider.source.evidence.insert(
        "source".into(),
        Ok(evidence(vec![
            requirement("start.persist", "Starting the service persists the queue."),
            requirement("start.recover", "Restarting the service restores the queue."),
            requirement("worker.persist", "The worker persists the queue on start."),
        ])),
    );

    cli_ok(&provider, &["emery", "change", SOURCE, "--config", CREATED_CONFIG]).await;

    let exchanges = provider.model.exchanges();
    let correction = exchanges[0].outcome.as_ref().unwrap_err();
    assert!(correction.contains("claim 2 is in no group"), "{correction}");
    let spec = parsed(&proposal(&provider).await.1);
    let records = spec["requirements"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0]["subject"], "start.persist");
    assert_eq!(records[1]["subject"], "start.recover");
    assert_eq!(
        citations(&provider, "REQ-001").await,
        ["source:start.persist", "source:worker.persist"]
    );
    assert_eq!(citations(&provider, "REQ-002").await, ["source:start.recover"]);
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn malformed_endpoint() {
    let mut provider = Provider::idle();
    let endpoint = Claim::new(ClaimKind::Endpoint).with_id("orders");
    provider.source.evidence.insert(
        "source".into(),
        Ok(evidence(vec![
            requirement("orders.list", "Operators can list orders."),
            endpoint
                .clone()
                .with_extra("route", "GET /orders")
                .with_extra("message", "orders.changed"),
            endpoint,
        ])),
    );
    let error = fail(
        &provider,
        &["emery", "change", SOURCE, "--config", CREATED_CONFIG],
        3,
        "server_error",
    )
    .await;
    assert_message(&error, "both `route` and `message`");
    assert_message(&error, "`endpoint` `orders` requires a `route` or a `message`");
    provider.model.assert_exhausted();
}

// One source and one stem avoid a grouping turn, so the scenario brief comes first.
#[tokio::test]
async fn stated_constraints() {
    const LIMIT: &str = r#"{"subject": "start.body-limit", "scenarios": [
        {"name": "Send a body beyond the limit", "when": "a caller sends a request body larger than 256 KB",
         "then": ["the body is not accepted"]}]}"#;
    const EXCLUSION: &str = r#"{"subject": "start.no-other-setting", "scenarios": [
        {"name": "Start with the operator header alone",
         "given": ["the operator header is supplied", "no other setting is supplied"],
         "when": "the service starts", "then": ["no further setting is demanded"]}]}"#;
    const HEALTH: &str = r#"{"subject": "start.health", "scenarios": [
        {"name": "Report a silent store", "when": "the store does not answer",
         "then": ["the health check reports the service unavailable"]}]}"#;
    let unknown_health =
        HEALTH.replace("the health check reports the service unavailable", "[unknown]");
    let draft = |drafts: &[&str]| format!(r#"{{"requirements": [{}]}}"#, drafts.join(","));
    let scripted = |answers: &[&str]| {
        let mut provider = Provider::answering(answers.iter().copied());
        provider.source.evidence.insert(
            "source".into(),
            Ok(evidence(vec![
                requirement("start.body-limit", "The service accepts request bodies up to 256 KB."),
                requirement(
                    "start.no-other-setting",
                    "The service needs no setting beyond the operator header.",
                ),
                requirement("start.health", "The health check reports whether the store answers."),
                criterion(
                    "start.health.down",
                    "When the store does not answer, the health check reports it unavailable.",
                ),
            ])),
        );
        provider
    };
    let created = ["emery", "change", SOURCE, "--config", CREATED_CONFIG];

    let provider = scripted(&[
        &draft(&[LIMIT, EXCLUSION, &unknown_health]),
        &draft(&[LIMIT, EXCLUSION, HEALTH]),
    ]);
    cli_ok(&provider, &created).await;

    let brief = &provider.model.seen()[0].messages[0];
    let line = |subject: &str| {
        brief
            .lines()
            .find(|line| line.contains(&format!("`{subject}` — Status:")))
            .unwrap_or_else(|| panic!("no requirement line for {subject}: {brief}"))
    };
    for subject in ["start.body-limit", "start.no-other-setting"] {
        let line = line(subject);
        assert!(line.contains("— Status: agreed —"), "{line}");
        assert!(line.contains("— Criteria: none"), "{line}");
    }
    let health = line("start.health");
    assert!(health.contains("— Status: agreed —"), "{health}");
    assert!(health.ends_with("— Criteria: source:start.health.down"), "{health}");
    assert!(
        corrections(&provider)
            .contains("`start.health` scenario `then` is `[unknown]` but a criterion covers"),
        "{}",
        corrections(&provider)
    );
    let spec = parsed(&proposal(&provider).await.1);
    let records = spec["requirements"].as_array().unwrap();
    assert_eq!(records.len(), 3);
    assert_eq!(
        records[0]["scenarios"],
        json!([{"id": "SCN-001", "name": "Send a body beyond the limit", "given": [],
                "when": "a caller sends a request body larger than 256 KB",
                "then": ["the body is not accepted"]}])
    );
    assert_eq!(
        records[1]["scenarios"],
        json!([{"id": "SCN-001", "name": "Start with the operator header alone",
                "given": ["the operator header is supplied", "no other setting is supplied"],
                "when": "the service starts", "then": ["no further setting is demanded"]}])
    );
    assert_eq!(citations(&provider, "REQ-001").await, ["source:start.body-limit"]);
    assert_eq!(citations(&provider, "REQ-002").await, ["source:start.no-other-setting"]);
    assert_eq!(
        citations(&provider, "REQ-003").await,
        ["source:start.health", "source:start.health.down"]
    );
    provider.model.assert_exhausted();

    // an unknown outcome no criterion covers is never corrected, only refused
    let partial = LIMIT
        .replace(r#""the body is not accepted"]"#, r#""the body is not accepted", "[unknown]"]"#);
    let provider = scripted(&[&draft(&[&partial, EXCLUSION, HEALTH])]);
    let envelope = fail(&provider, &created, 1, "proposal-unresolved").await;
    assert_message(
        &envelope,
        "`start.body-limit` (REQ-NEW-1): scenario `SCN-001` states no outcome a source evidences",
    );
    assert_eq!(last_change(&provider.storage).await, 0, "nothing is saved");
    provider.model.assert_exhausted();
}

// A store call at `path` whose synopsis spells `query`, as a code source saves one.
fn query(path: &str, query: &str) -> Claim {
    Claim::new(ClaimKind::Call)
        .at(path)
        .with_synopsis(query)
        .with_extra(Claim::CALLEE, "pg:Pool.query")
}

// A code source's store calls: four that name stored columns, one of
// them twice, then calls that name none code can be sure of.
fn store_calls() -> Vec<Claim> {
    let catalogue = query(
        "src/store/catalogue.ts#L12",
        "SELECT c.sku, c.unit_cents AS price FROM catalogue c WHERE c.sku = ANY($1) → price",
    );
    vec![
        catalogue.clone(),
        catalogue,
        query(
            "src/store/orders.ts#L30-L34",
            "INSERT INTO orders (id, sku, quantity, placed_at) VALUES ($1, $2, $3, now())",
        ),
        query(
            "src/store/orders.ts#L41",
            "SELECT o.id, o.quantity * c.unit_cents AS total, c.sku FROM orders o JOIN catalogue \
             c ON c.sku = o.sku",
        ),
        query(
            "src/store/shipments.ts#L20-L28",
            "INSERT INTO shipments (id, order_id, carrier) VALUES (...)",
        ),
        query("src/store/orders.ts#L50", "SELECT SUM(quantity) AS units FROM orders"),
        query("src/store/orders.ts#L51", "SELECT * FROM catalogue"),
        query(
            "src/store/orders.ts#L52",
            "SELECT id, sku FROM orders o JOIN catalogue c ON c.sku = o.sku",
        ),
        query("src/store/orders.ts#L53", "SELECT ${columns} FROM orders WHERE id = $1"),
        query("src/store/orders.ts#L54", "INSERT INTO orders VALUES ('ord-1', 'sku-9', 2)"),
        query("src/store/orders.ts#L55", "INSERT INTO orders (id, sku, …) VALUES (…)"),
        query(
            "src/store/orders.ts#L65",
            "INSERT INTO orders (id, customer_id, ... monetary columns ...) VALUES (...)",
        ),
        query("src/store/orders.ts#L56", "read an order by its id"),
        query("src/store/orders.ts#L57", "SELECT NOT active FROM orders"),
        query("src/store/orders.ts#L58", "SELECT CURRENT_USER AS owner FROM orders"),
        query("src/store/orders.ts#L59", "SELECT value FROM json_each(payload)"),
        query("src/store/orders.ts#L60", "SELECT code FROM orders AS o(code)"),
        query("src/store/orders.ts#L61", r#"SELECT "private-value" AS label FROM orders"#),
        query("src/store/orders.ts#L62", r#"SELECT id FROM "orders"#),
        query("src/store/orders.ts#L63", "SELECT id FROM orders_$suffix"),
        query("src/store/orders.ts#L64", "SELECT id note FROM orders"),
        // a sentence that reads like a query
        query("src/store/settings.ts#L5", "select region from settings"),
        Claim::new(ClaimKind::Call)
            .at("src/jobs.ts#L9")
            .with_synopsis("Insert into queue (job, priority) for the nightly run")
            .with_extra(Claim::CALLEE, "bullmq:Queue.add"),
        Claim::new(ClaimKind::Call)
            .at("src/rates.ts#L8")
            .with_synopsis("GET ${base}/rates?code=$code → rates[].amount")
            .with_extra(Claim::CALLEE, "fetch"),
    ]
}

// What the calls `store_calls` and a documentation source add name that
// no decision claim may carry.
const UNREAD: &[&str] = &[
    "`price`",
    "`total`",
    "`units`",
    "ord-1",
    "${",
    "rates",
    "…",
    "customer_id",
    "monetary",
    "`NOT`",
    "CURRENT_USER",
    "json_each",
    "(`code`",
    "private-value",
    "orders_",
    "`note`",
    "list_cents",
    "docs/",
    "settings",
    "queue",
];

// The stored-column decision a code source's queries support.
fn stored_names(catalogue: &str) -> String {
    format!(
        "Where the service reads or writes these tables it uses the stored names: {catalogue}, \
         `orders` (`id`, `sku`, `quantity`, `placed_at`), `shipments` (`id`, `order_id`, \
         `carrier`)."
    )
}

// Builds change `change` at the proposal its review shows, and returns the
// assignment the target was handed.
async fn assigned(provider: &Provider, change: &str) -> emery_adapter::target::Assignment {
    let show = ["emery", "--format", "json", "show", "change", change, "--config", PROJECT_CONFIG];
    let reviewed = parsed(&cli_ok(provider, &show).await.stdout);
    let proposal = reviewed["revision"].as_str().expect("a proposal");
    let tree = "./.emery/vcs/worktrees/builder.1";
    provider.vcs.commits.script(tree, Ok(Some(committed_as("Tables"))));
    let build =
        ["emery", "build", "--change", change, "--proposal", proposal, "--config", PROJECT_CONFIG];
    cli_ok(provider, &build).await;
    provider.target.calls().remove(0).1
}

// The stored columns a code source's queries name reach the decision turn
// as code read them, one entry per table, and a draft dropping one is
// corrected. The decision holding them is proposed beside an explicit
// decision and an untouched standing one, cited by each call's path, and
// the build is assigned it and judges it.
#[tokio::test]
async fn query_columns() {
    let money = "Keep every money amount in integer minor units.";
    let stored = stored_names;
    let draft = |catalogue: &str| {
        json!({"decisions": [
            {"claims": [0], "title": "Money in minor units",
             "context": "Amounts are exchanged in minor units.", "decision": money},
            {"claims": [1, 2, 3], "title": "Stored order tables",
             "context": "The service reads and writes orders and the catalogue.",
             "decision": stored(catalogue)}
        ]})
        .to_string()
    };
    let complete = "`catalogue` (`sku`, `unit_cents`)";
    let kept = json!({"decisions": [
        {"claims": [0], "id": "ADR-NEW-1", "decision": money},
        {"claims": [1, 2, 3], "id": "ADR-NEW-2", "decision": stored(complete)}]})
    .to_string();
    let answers = [draft("`catalogue` (`sku`)"), draft(complete), kept];
    let answers: Vec<&str> = answers.iter().map(String::as_str).collect();
    let mut provider = holding(&answers, CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![decision(money)])));
    provider.source.evidence.insert("code".to_owned(), Ok(evidence(store_calls())));
    // a documentation source's query is no code evidence
    let noted = query("docs/store.md#L3", "SELECT sku, list_cents FROM catalogue");
    provider.source.evidence.insert("docs".to_owned(), Ok(evidence(vec![noted])));
    let sources = ["intent", "code", "docs"];

    let resp = cli_ok(&provider, &argv(&over_current(&sources))).await;

    let brief = &provider.model.seen()[0].messages[0];
    let listed: Vec<&str> = brief.lines().filter(|line| line.starts_with("- ")).collect();
    assert_eq!(listed.len(), 4, "{brief}");
    assert!(listed[0].ends_with(money), "{brief}");
    let read = [
        ("1: `code` src/store/catalogue.ts#L12", "`catalogue` (`sku`, `unit_cents`)"),
        (
            "2: `code` src/store/orders.ts#L30-L34",
            "`orders` (`id`, `sku`, `quantity`, `placed_at`)",
        ),
        ("3: `code` src/store/shipments.ts#L20-L28", "`shipments` (`id`, `order_id`, `carrier`)"),
    ];
    for (line, (entry, relations)) in listed[1..].iter().zip(read) {
        assert!(line.starts_with(&format!("- {entry} — ")), "{line}");
        assert!(line.contains(&format!(": {relations}.")), "{line}");
    }
    for absent in UNREAD {
        assert!(!listed.join("\n").contains(absent), "{absent}: {brief}");
    }
    assert!(
        corrections(&provider).contains("`catalogue` (`unit_cents`)"),
        "{}",
        corrections(&provider)
    );
    assert_changes(&resp.stdout, "2 changes: add ADR-NEW-1, add ADR-NEW-2");
    let (document, spec, design) = proposal(&provider).await;
    assert_eq!(spec, CURRENT_SPEC, "the specification is the base's");
    let design = parsed(&design);
    let current = parsed(CURRENT_DESIGN);
    assert_eq!(design["decisions"][0], current["decisions"][0], "the standing decision stands");
    assert_eq!(design["decisions"][1]["decision"], money);
    let tables = design["decisions"][2]["decision"].as_str().expect("the tables decision");
    assert_eq!(tables, stored(complete), "{design}");
    let cited: Vec<String> = document["citations"]
        .as_array()
        .expect("citations")
        .iter()
        .filter(|cited| cited["record-id"] == "ADR-NEW-2")
        .map(|cited| format!("{}@{}", cited["source"], cited["path"]))
        .collect();
    assert_eq!(
        cited,
        [
            r#""code"@"src/store/catalogue.ts#L12""#,
            r#""code"@"src/store/orders.ts#L41""#,
            r#""code"@"src/store/orders.ts#L30-L34""#,
            r#""code"@"src/store/shipments.ts#L20-L28""#
        ]
    );

    // the same evidence again clarifies what the change holds, adding nothing
    let change = last_change(&provider.storage).await.to_string();
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    let mut refine = over_current(&sources);
    refine.insert(2, change.clone());
    let refine = argv(&refine);
    let resp = cli_ok(&provider, &refine).await;
    assert_unchanged(&resp.stdout);
    assert_eq!(saved_change(&provider.storage, 1).await["request"], request);
    provider.model.assert_exhausted();

    // the build is assigned the decision and judges it
    let assignment = assigned(&provider, &change).await;
    let assigned = &assignment.specification.decisions;
    assert_eq!(assigned.last().map(|d| d.decision.clone()), Some(stored(complete)));
    let judged: Vec<String> = assignment.judged().iter().map(ToString::to_string).collect();
    assert!(judged.contains(&format!("`{}`", assigned[2].id)), "{judged:?}");
}

// Many calls over few tables give one decision claim per table, cited by
// every call, so the turn grows with tables rather than calls.
#[tokio::test]
async fn query_columns_grouped() {
    let mut calls: Vec<Claim> = (1..=40)
        .map(|line| query(&format!("src/store/orders.ts#L{line}"), "SELECT id, sku FROM orders"))
        .collect();
    calls.push(query("src/store/catalogue.ts#L5", "SELECT sku FROM catalogue"));
    let answer = json!({"decisions": [{"claims": [0, 1], "title": "Stored tables",
        "context": "The service reads orders and the catalogue.",
        "decision": "It reads `orders` (`id`, `sku`) and `catalogue` (`sku`)."}]});
    let mut provider = holding(&[&answer.to_string()], CURRENT_SPEC, CURRENT_DESIGN);
    provider.source.evidence.insert("code".to_owned(), Ok(evidence(calls)));

    cli_ok(&provider, &argv(&over_current(&["code"]))).await;

    let brief = &provider.model.seen()[0].messages[0];
    let listed: Vec<&str> = brief.lines().filter(|line| line.starts_with("- ")).collect();
    assert_eq!(listed.len(), 2, "{brief}");
    assert!(listed[0].starts_with("- 0: `code` src/store/orders.ts#L1 — "), "{brief}");
    assert!(listed[1].starts_with("- 1: `code` src/store/catalogue.ts#L5 — "), "{brief}");
    let document = review(&provider).await;
    let paths = document["citations"]
        .as_array()
        .expect("citations")
        .iter()
        .filter(|cited| cited["record-id"] == "ADR-NEW-1")
        .count();
    assert_eq!(paths, 41, "every call is cited: {document}");
    provider.model.assert_exhausted();
}

// A query's stored columns compete by rank like any decision claim: an
// intent choosing otherwise for the same standing decision wins, cited
// alone, and no record is added.
#[tokio::test]
async fn query_columns_outranked() {
    const DESIGN: &str = r#"{"decisions": [{"id": "ADR-001", "title": "Stored orders",
        "context": "Orders are kept in one table.", "decision": "Keep orders in `orders` (`id`).",
        "consequences": []}]}"#;
    let chosen = "Keep orders in `purchases` (`ref`).";
    let observed = "Keep orders in `orders` (`id`, `sku`).";
    let answer = json!({"decisions": [
        {"claims": [0], "id": "ADR-001", "decision": chosen},
        {"claims": [1], "id": "ADR-001", "decision": observed}]})
    .to_string();
    let mut provider = holding(&[&answer], CURRENT_SPEC, DESIGN.as_bytes());
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![decision(chosen)])));
    let insert = query("src/store/orders.ts#L30", "INSERT INTO orders (id, sku) VALUES ($1, $2)");
    provider.source.evidence.insert("code".to_owned(), Ok(evidence(vec![insert])));

    let resp = cli_ok(&provider, &argv(&over_current(&["intent", "code"]))).await;

    assert_changes(&resp.stdout, "1 change: change ADR-001");
    let (_, _, design) = proposal(&provider).await;
    let design = parsed(&design);
    assert_eq!(design["decisions"].as_array().map(Vec::len), Some(1), "{design}");
    assert_eq!(design["decisions"][0]["decision"], chosen);
    assert_eq!(citations(&provider, "ADR-001").await, ["intent:-"]);
    provider.model.assert_exhausted();
}

// A query showing only some of a table's columns clarifies the standing
// decision that records them: a draft dropping a standing column, or
// adding one no query or standing decision names, is corrected. A computed
// item leaves the plain items beside it read, whatever case their
// qualifier takes.
#[tokio::test]
async fn query_columns_clarified() {
    const DESIGN: &str = r#"{"decisions": [{"id": "ADR-001", "title": "Stored orders",
        "context": "Orders are kept in one table.",
        "decision": "Keep orders in `orders` (`id`, `sku`).", "consequences": []}]}"#;
    let clarify = |columns: &str| {
        json!({"decisions": [{"id": "ADR-001",
            "decision": format!("Keep orders in `orders` ({columns}).")}]})
        .to_string()
    };
    let answers = [
        clarify("`status`"),
        clarify("`id`, `sku`, `status`, `n`"),
        clarify("`id`, `sku`, `status`"),
    ];
    let answers: Vec<&str> = answers.iter().map(String::as_str).collect();
    let mut provider = holding(&answers, CURRENT_SPEC, DESIGN.as_bytes());
    let counted = query(
        "src/store/orders.ts#L70",
        "SELECT O.status, COUNT(o.sku) AS n FROM orders o GROUP BY O.status",
    );
    provider.source.evidence.insert("code".to_owned(), Ok(evidence(vec![counted])));

    let resp = cli_ok(&provider, &argv(&over_current(&["code"]))).await;

    let brief = &provider.model.seen()[0].messages[0];
    assert!(brief.contains(": `orders` (`status`)."), "{brief}");
    let corrections = corrections(&provider);
    assert!(corrections.contains("leaves out stored columns"), "{corrections}");
    assert!(corrections.contains("`orders` (`id`, `sku`)"), "{corrections}");
    assert!(corrections.contains("names stored columns no claim's query"), "{corrections}");
    assert!(corrections.contains("`orders` (`n`)"), "{corrections}");
    assert_changes(&resp.stdout, "1 change: change ADR-001");
    let (_, _, design) = proposal(&provider).await;
    assert_eq!(
        parsed(&design)["decisions"][0]["decision"],
        "Keep orders in `orders` (`id`, `sku`, `status`)."
    );
    provider.model.assert_exhausted();
}

// A draft naming a table in backticks before its lists is read list by
// list, and a standing decision's columns in other wording stay allowed:
// the first draft stands with no correction.
#[tokio::test]
async fn query_columns_worded() {
    const DESIGN: &str = r#"{"decisions": [{"id": "ADR-001", "title": "Stored orders",
        "context": "Orders are kept in one table.",
        "decision": "Keep orders in the `orders` table (`id`, `sku`).", "consequences": []}]}"#;
    let worded = "Keep `orders` beside `catalogue`: `catalogue` (`sku`), `orders` (`id`, `sku`, \
                  `status`).";
    let answer = json!({"decisions": [{"claims": [0, 1], "id": "ADR-001", "decision": worded}]});
    let mut provider = holding(&[&answer.to_string()], CURRENT_SPEC, DESIGN.as_bytes());
    let calls = vec![
        query("src/store/orders.ts#L70", "SELECT status FROM orders"),
        query("src/store/catalogue.ts#L12", "SELECT sku FROM catalogue"),
    ];
    provider.source.evidence.insert("code".to_owned(), Ok(evidence(calls)));

    let resp = cli_ok(&provider, &argv(&over_current(&["code"]))).await;

    assert_changes(&resp.stdout, "1 change: change ADR-001");
    let (_, _, design) = proposal(&provider).await;
    assert_eq!(parsed(&design)["decisions"][0]["decision"], worded);
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn chunked_scenarios() {
    let cap = emery_engine::sources::SPEC_CHUNK;
    let mut subjects: Vec<_> = (0..cap).map(|i| format!("orders.item-{i}")).collect();
    subjects.insert(1, "billing.total".into());
    let orders: Vec<_> =
        subjects.iter().map(String::as_str).filter(|s| s.starts_with("orders.")).collect();
    let groups: Vec<_> =
        (0..subjects.len()).map(|i| json!({"claims":[i], "classes":[[i]]})).collect();
    let mut provider = Provider::answering([
        json!({"groups":groups}).to_string(),
        scenarios(&orders),
        scenarios(&["billing.total"]),
    ]);
    let claims =
        subjects.iter().map(|s| requirement(s, &format!("Display {s} on request."))).collect();
    provider.source.evidence.insert("source".into(), Ok(evidence(claims)));

    cli_ok(&provider, &["emery", "change", SOURCE, "--config", CREATED_CONFIG]).await;

    let spec = parsed(&proposal(&provider).await.1);
    let records = spec["requirements"].as_array().unwrap();
    assert_eq!(records.len(), subjects.len());
    for (i, (record, subject)) in records.iter().zip(subjects).enumerate() {
        assert_eq!(record["id"], format!("REQ-{:03}", i + 1));
        assert_eq!(record["subject"], subject);
        assert_eq!(record["scenarios"][0]["then"], json!([format!("{subject} is observed")]));
    }
    provider.model.assert_exhausted();
}
