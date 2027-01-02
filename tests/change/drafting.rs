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

// Scenario drafts of `customers.create`, whose criterion states a default
// tier of `standard` for a customer created without one.
const SUPPLIED: &str = r#"{"name": "Create a standard customer",
    "when": "a customer is created with the tier standard",
    "then": ["the customer is stored with the tier standard"]}"#;
const INVALID: &str = r#"{"name": "Refuse an unknown tier",
    "when": "a customer is created with the tier bronze", "then": ["the customer is not created"]}"#;
const OMITTED: &str = r#"{"name": "Create a customer with no tier",
    "given": ["the tier is omitted"], "when": "a customer is created",
    "then": ["the customer is stored with the tier standard"]}"#;

fn customer_draft(scenarios: &[&str]) -> String {
    format!(
        r#"{{"requirements": [{{"subject": "customers.create", "scenarios": [{}]}}]}}"#,
        scenarios.join(",")
    )
}

// A required input, an optional one, a default with a literal and a
// default with none.
fn customer_fields() -> Claim {
    criterion(
        "customers.create.fields",
        "An email is required. A nickname is optional. The tier must be one of standard, gold \
         or platinum, defaulting to standard when omitted. The region defaults to the one the \
         deployment sets when omitted.",
    )
}

// Only the default with a literal is demanded.
#[tokio::test]
async fn request_defaults() {
    const UNRELATED: &str = r#"{"name": "Create a customer with no tier",
        "when": "a customer is created with no tier",
        "then": ["the customer is stored with the standard greeting"]}"#;
    const NEGATED: &str = r#"{"name": "Create a customer with no tier",
        "when": "a customer is created with no tier", "then": ["the stored tier is not standard"]}"#;
    const EMBEDDED: &str = r#"{"name": "Create a customer with no tier",
        "when": "a customer is created with no tier", "then": ["the stored tier is nonstandard"]}"#;
    const GRAMMATICAL: &str = r#"{"name": "Create a customer with no email",
        "when": "a customer with no email must be created", "then": ["the tier must be standard"]}"#;
    const PERMITTED: &str = r#"{"name": "Create a customer whose tier may be left out",
        "given": ["the tier may be omitted"], "when": "a customer is created with the tier standard",
        "then": ["the customer is stored with the tier standard"]}"#;
    const UNTIERED: &str = r#"{"name": "Create a customer with no tier",
        "when": "a customer is created and no customer tier is supplied",
        "then": ["the customer is stored with the tier standard"]}"#;
    let scripted = |answers: &[String]| {
        let mut provider = Provider::answering(answers.iter().cloned());
        provider.source.evidence.insert(
            "source".into(),
            Ok(evidence(vec![
                requirement("customers.create", "Operators create customers."),
                customer_fields(),
            ])),
        );
        provider
    };
    let created = ["emery", "change", SOURCE, "--config", CREATED_CONFIG];
    let demand = "`customers.create` (REQ-NEW-1): source:customers.create.fields states a \
                  default of `standard` for an input left out, and no scenario shows it";

    // a draft keeping the invalid value alone, or beside a supplied one, or
    // whose omission shows an unrelated, negated or other word, is refused
    for scenarios in [
        &[INVALID][..],
        &[SUPPLIED, INVALID],
        &[SUPPLIED, INVALID, UNRELATED],
        &[SUPPLIED, INVALID, NEGATED],
        &[SUPPLIED, INVALID, EMBEDDED],
        &[SUPPLIED, INVALID, GRAMMATICAL],
        &[SUPPLIED, INVALID, PERMITTED],
    ] {
        let provider = scripted(&[customer_draft(scenarios)]);
        let envelope = fail(&provider, &created, 1, "proposal-unresolved").await;
        assert_message(&envelope, demand);
        assert_eq!(corrections(&provider).matches("states a default").count(), 1);
        assert_eq!(last_change(&provider.storage).await, 0, "nothing is saved");
        provider.model.assert_exhausted();
    }

    // the correction is answered with the omission as a scenario of its own
    let provider = scripted(&[
        customer_draft(&[SUPPLIED, INVALID]),
        customer_draft(&[SUPPLIED, INVALID, UNTIERED]),
    ]);
    cli_ok(&provider, &created).await;

    assert!(corrections(&provider).contains(demand), "{}", corrections(&provider));
    let spec = parsed(&proposal(&provider).await.1);
    assert_eq!(
        spec["requirements"][0]["scenarios"],
        json!([
            {"id": "SCN-001", "name": "Create a standard customer", "given": [],
             "when": "a customer is created with the tier standard",
             "then": ["the customer is stored with the tier standard"]},
            {"id": "SCN-002", "name": "Refuse an unknown tier", "given": [],
             "when": "a customer is created with the tier bronze",
             "then": ["the customer is not created"]},
            {"id": "SCN-003", "name": "Create a customer with no tier", "given": [],
             "when": "a customer is created and no customer tier is supplied",
             "then": ["the customer is stored with the tier standard"]},
        ])
    );
    assert_eq!(
        citations(&provider, "REQ-001").await,
        ["source:customers.create", "source:customers.create.fields"]
    );
    provider.model.assert_exhausted();
}

// A standing scenario shows the default until a replacement supersedes it.
#[tokio::test]
async fn standing_default() {
    let omission = json!({"id": "SCN-001", "name": "Create a customer with no tier",
        "given": ["the tier is omitted"], "when": "a customer is created",
        "then": ["the customer is stored with the tier standard"]});
    let held = json!({"requirements": [{"id": "REQ-001", "subject": "customers.create",
        "statement": "Operators create customers.", "scenarios": [omission]}]})
    .to_string();
    let replacing = OMITTED.replace("the tier standard", "the tier gold").replace(
        r#""name""#,
        r#""replaces": {"scenario": "SCN-001", "source": "intent",
            "claim": "customers.create.fields"}, "name""#,
    );
    let over = over_current(&["intent"]);
    for scenarios in [&[INVALID][..], &[INVALID, &replacing]] {
        let answer = customer_draft(scenarios);
        let mut provider = holding(&[&answer], held.as_bytes(), CURRENT_DESIGN);
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![customer_fields()])));
        if scenarios.len() == 1 {
            cli_ok(&provider, &argv(&over)).await;
            let spec = parsed(&proposal(&provider).await.1);
            let scenarios = &spec["requirements"][0]["scenarios"];
            assert_eq!(scenarios[0], omission, "the standing scenario keeps its id");
            assert_eq!(scenarios[1]["id"], "SCN-002");
            assert_eq!(scenarios[1]["name"], "Refuse an unknown tier");
        } else {
            let envelope = fail(&provider, &argv(&over), 1, "proposal-unresolved").await;
            assert_message(&envelope, "(REQ-001): intent:customers.create.fields states a default");
        }
        provider.model.assert_exhausted();
    }

    // a withdrawal leaves no standing scenario to show it: a draft that relies
    // on the standing one is corrected, and a replacement that loses its rank
    // contest to the withdrawal is refused once the withdrawal applies
    let restating = OMITTED.replace(
        r#""name""#,
        r#""replaces": {"scenario": "SCN-001", "source": "docs",
            "claim": "customers.create.fields"}, "name""#,
    );
    let over = over_current(&["intent", "docs"]);

    // a drafted addition repeating the withdrawn scenario is returned to the
    // draft, and the restatement it is answered with loses to the withdrawal
    let restating_docs = OMITTED.replace(
        r#""name""#,
        r#""replaces": {"scenario": "SCN-001", "source": "docs",
            "claim": "customers.create.fields"}, "name""#,
    );
    let answers =
        [customer_draft(&[INVALID, OMITTED]), customer_draft(&[INVALID, &restating_docs])];
    let mut provider = holding(&[&answers[0], &answers[1]], held.as_bytes(), CURRENT_DESIGN);
    let withdrawal = retire("customers.create-untiered", "Withdraw REQ-001/SCN-001.");
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![withdrawal])));
    provider.source.evidence.insert("docs".to_owned(), Ok(evidence(vec![customer_fields()])));
    let envelope = fail(&provider, &argv(&over), 1, "proposal-unresolved").await;
    assert_message(&envelope, "(REQ-001): docs:customers.create.fields states a default");
    assert!(corrections(&provider).contains("an added scenario repeats `SCN-001`"));
    assert_eq!(last_change(&provider.storage).await, 0, "nothing is saved");
    provider.model.assert_exhausted();

    // beside a replacement that outranks the withdrawal, the same addition
    // repeats the replacement and adds nothing
    let outranking = OMITTED.replace(
        r#""name""#,
        r#""replaces": {"scenario": "SCN-001", "source": "intent",
            "claim": "customers.create.fields"}, "name""#,
    );
    let answer = customer_draft(&[INVALID, &outranking, OMITTED]);
    let mut provider = holding(&[&answer], held.as_bytes(), CURRENT_DESIGN);
    let withdrawal = retire("customers.create-untiered", "Withdraw REQ-001/SCN-001.");
    provider.source.evidence.insert("docs".to_owned(), Ok(evidence(vec![withdrawal])));
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![customer_fields()])));
    cli_ok(&provider, &argv(&over)).await;
    let spec = parsed(&proposal(&provider).await.1);
    let ids: Vec<&Value> =
        spec["requirements"][0]["scenarios"].as_array().unwrap().iter().map(|s| &s["id"]).collect();
    assert_eq!(ids, ["SCN-001", "SCN-002"]);
    provider.model.assert_exhausted();

    for (scenarios, corrected) in [(&[INVALID][..], true), (&[INVALID, &restating], false)] {
        let answer = customer_draft(scenarios);
        let mut provider = holding(&[&answer], held.as_bytes(), CURRENT_DESIGN);
        let withdrawal = retire("customers.create-untiered", "Withdraw REQ-001/SCN-001.");
        provider.source.evidence.insert("intent".to_owned(), Ok(evidence(vec![withdrawal])));
        provider.source.evidence.insert("docs".to_owned(), Ok(evidence(vec![customer_fields()])));
        let envelope = fail(&provider, &argv(&over), 1, "proposal-unresolved").await;
        assert_message(&envelope, "(REQ-001): docs:customers.create.fields states a default");
        assert_eq!(corrections(&provider).contains("states a default"), corrected);
        assert_eq!(last_change(&provider.storage).await, 0, "nothing is saved");
        provider.model.assert_exhausted();
    }
}

// Two inputs sharing a literal are two defaults, whichever way a scenario
// leaves its input out. A denied default is none, a default `if not
// supplied` is one, and a quoted value keeps its punctuation.
#[tokio::test]
async fn shared_defaults() {
    const BILLING: &str = r#"{"name": "Create a customer with no billing currency",
        "when": "a customer is created with no billing currency",
        "then": ["the billing currency is EUR"]}"#;
    const BILLING_OMITTED: &str = r#"{"name": "Create a customer with no billing currency",
        "given": ["the billing currency is omitted"], "when": "a customer is created",
        "then": ["the billing currency is EUR"]}"#;
    const SETTLEMENT: &str = r#"{"name": "Create a customer with no settlement currency",
        "when": "a customer is created with no settlement currency",
        "then": ["the settlement currency is EUR"]}"#;
    const PLAN: &str = r#"{"name": "Create a customer with no plan",
        "when": "a customer is created and no plan is supplied", "then": ["the plan is /basic/"]}"#;
    let scripted = |answers: &[String]| {
        let mut provider = Provider::answering(answers.iter().cloned());
        let currencies = criterion(
            "customers.create.currencies",
            "The tier does not default to standard when omitted. The billing currency defaults \
             to `EUR` when omitted. The settlement currency is optional and defaults to `EUR` \
             when omitted. The plan, if not supplied, defaults to \"/basic/\".",
        );
        provider.source.evidence.insert(
            "source".into(),
            Ok(evidence(vec![
                requirement("customers.create", "Operators create customers."),
                currencies,
            ])),
        );
        provider
    };
    let created = ["emery", "change", SOURCE, "--config", CREATED_CONFIG];

    let bare_plan = PLAN.replace("/basic/", "basic");
    let both = r#"{"name": "Create a customer with no currency",
        "when": "a customer is created with no billing currency and no settlement currency",
        "then": ["the billing currency is EUR"]}"#;
    let crossed = r#"{"name": "Create a customer with no settlement currency",
        "when": "a customer is created with no settlement currency",
        "then": ["the billing currency is EUR"]}"#;
    let vague = r#"{"name": "Create a customer with no currency",
        "when": "a customer is created with no currency", "then": ["the currency is EUR"]}"#;
    for (scenarios, value) in [
        (&[INVALID, both, PLAN][..], "EUR"),
        (&[INVALID, BILLING, vague, PLAN], "EUR"),
        (&[INVALID, BILLING, crossed, PLAN], "EUR"),
        (&[INVALID, BILLING, PLAN], "EUR"),
        (&[INVALID, BILLING_OMITTED, PLAN], "EUR"),
        (&[INVALID, BILLING, SETTLEMENT], "/basic/"),
        (&[INVALID, BILLING, SETTLEMENT, &bare_plan], "/basic/"),
    ] {
        let provider = scripted(&[customer_draft(scenarios)]);
        let envelope = fail(&provider, &created, 1, "proposal-unresolved").await;
        let demand = format!("default of `{value}`");
        assert_eq!(corrections(&provider).matches("states a default").count(), 1);
        assert!(corrections(&provider).contains(&demand), "{}", corrections(&provider));
        assert_message(&envelope, &demand);
        provider.model.assert_exhausted();
    }

    let provider = scripted(&[customer_draft(&[INVALID, BILLING_OMITTED, SETTLEMENT, PLAN])]);
    cli_ok(&provider, &created).await;
    let spec = parsed(&proposal(&provider).await.1);
    let names: Vec<&Value> = spec["requirements"][0]["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["name"])
        .collect();
    assert_eq!(
        names,
        [
            "Refuse an unknown tier",
            "Create a customer with no billing currency",
            "Create a customer with no settlement currency",
            "Create a customer with no plan"
        ]
    );
    provider.model.assert_exhausted();
}

// The winning claim's default is demanded exactly as spelled, and the
// losing claim's is not.
#[tokio::test]
async fn competing_defaults() {
    const GOLD: &str = r#"{"name": "Create a customer with no tier",
        "when": "a customer is created with no tier", "then": ["the customer has the tier gold"]}"#;
    let held = json!({"requirements": [{"id": "REQ-001", "subject": "customers.create",
        "statement": "Operators create customers.", "scenarios": [{"id": "SCN-001",
        "name": "Refuse an unknown tier", "given": [],
        "when": "a customer is created with the tier bronze", "then": ["the customer is not created"]}]}]})
    .to_string();
    let grouping = r#"{"groups":[{"claims":[0,1,2],"classes":[[0],[1],[2]]}]}"#;
    let over = over_current(&["intent", "docs"]);
    for (omission, refused) in
        [(OMITTED, true), (&*GOLD.replace("tier gold", "tier Gold"), true), (GOLD, false)]
    {
        let answer = customer_draft(&[omission]);
        let mut provider = holding(&[grouping, &answer], held.as_bytes(), CURRENT_DESIGN);
        for (source, tier) in [("intent", "gold"), ("docs", "standard")] {
            let statement =
                format!("Operators create customers, the tier defaulting to {tier} when omitted.");
            let mut claims = vec![requirement("customers.create", &statement)];
            // the winner restates its default in other words in a claim of its own
            if source == "intent" {
                claims
                    .push(criterion("customers.create.tier", "An omitted tier defaults to gold."));
            }
            provider.source.evidence.insert(source.to_owned(), Ok(evidence(claims)));
        }
        if refused {
            let envelope = fail(&provider, &argv(&over), 1, "proposal-unresolved").await;
            assert_message(
                &envelope,
                "(REQ-001): intent:customers.create states a default of `gold`",
            );
            assert!(!corrections(&provider).contains("`standard`"), "{}", corrections(&provider));
        } else {
            cli_ok(&provider, &argv(&over)).await;
            let spec = parsed(&proposal(&provider).await.1);
            let scenarios = &spec["requirements"][0]["scenarios"];
            assert_eq!(scenarios[0]["id"], "SCN-001");
            assert_eq!(scenarios[1]["id"], "SCN-002");
            assert_eq!(scenarios[1]["then"], json!(["the customer has the tier gold"]));
        }
        provider.model.assert_exhausted();
    }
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

// A customer change whose one source states `criteria` beside its
// requirement, answering the scenario turn with `answers`.
fn customer_run(criteria: &[Claim], answers: &[String]) -> Provider {
    let mut provider = Provider::answering(answers.iter().cloned());
    let mut claims = vec![requirement("customers.create", "Operators create customers.")];
    claims.extend_from_slice(criteria);
    provider.source.evidence.insert("source".into(), Ok(evidence(claims)));
    provider
}

// Defaults restated in other words, in one claim or two in either order, and
// defaults whose sentences open with an unrelated name, are told apart only
// by names of distinct inputs.
#[tokio::test]
async fn restated_defaults() {
    const GOLD: &str = r#"{"name": "Create a customer with no tier",
        "given": ["the tier is omitted"], "when": "a customer is created",
        "then": ["the customer is stored with the tier gold"]}"#;
    const REGION: &str = r#"{"name": "Create a customer with no region",
        "given": ["the region is omitted"], "when": "a customer is created",
        "then": ["the customer is stored with the region standard"]}"#;
    const VAGUE: &str = r#"{"name": "Create a customer with no currency",
        "when": "a customer is created with no currency", "then": ["the currency is EUR"]}"#;
    let created = ["emery", "change", SOURCE, "--config", CREATED_CONFIG];

    // the same default twice in one claim, and two inputs whose sentences
    // open with other names, each take the ordinary omission scenario
    for (text, scenarios) in [
        (
            "The tier defaults to gold when omitted. An omitted tier defaults to gold.",
            &[INVALID, GOLD][..],
        ),
        (
            "The billing address is required, and the tier defaults to standard when omitted. \
             The shipping address is required, and the region defaults to standard when omitted.",
            &[INVALID, OMITTED, REGION],
        ),
        // a default whose sentence names no input, or whose value is a
        // technology no scenario line may name, demands nothing
        ("The tier is optional. If omitted, it defaults to standard.", &[SUPPLIED, INVALID]),
        ("The tier is optional. If left out, it defaults to standard.", &[SUPPLIED, INVALID]),
        ("The notification channel defaults to slack when not set.", &[SUPPLIED, INVALID]),
    ] {
        let fields = criterion("customers.create.fields", text);
        let provider = customer_run(&[fields], &[customer_draft(scenarios)]);
        cli_ok(&provider, &created).await;
        let spec = parsed(&proposal(&provider).await.1);
        assert_eq!(spec["requirements"][0]["scenarios"].as_array().unwrap().len(), scenarios.len());
        provider.model.assert_exhausted();
    }

    // two criteria naming distinct currencies, in either order: a scenario
    // leaving out the shared noun alone shows neither
    let billing = criterion(
        "customers.create.billing",
        "The billing currency defaults to `EUR` when omitted.",
    );
    let both = criterion(
        "customers.create.currencies",
        "The billing currency defaults to `EUR` when omitted. The settlement currency defaults \
         to `EUR` when omitted.",
    );
    for criteria in [[billing.clone(), both.clone()], [both, billing]] {
        let provider = customer_run(&criteria, &[customer_draft(&[INVALID, VAGUE])]);
        fail(&provider, &created, 1, "proposal-unresolved").await;
        assert_eq!(corrections(&provider).matches("default of `EUR`").count(), 2);
        provider.model.assert_exhausted();
    }
}

// A default closing a list of allowed values, as extraction words it, is
// demanded and shown by the ordinary omission scenario.
#[tokio::test]
async fn enumerated_default() {
    let created = ["emery", "change", SOURCE, "--config", CREATED_CONFIG];
    for text in [
        "A customer needs a valid email and a name, and the tier is one of standard, trade, or \
         vip defaulting to standard when omitted.",
        "A customer needs a valid email and a name, and tier as one of standard, trade, or vip \
         defaulting to standard when omitted.",
    ] {
        let fields = criterion("customers.create.fields", text);
        let provider = customer_run(std::slice::from_ref(&fields), &[customer_draft(&[INVALID])]);
        let envelope = fail(&provider, &created, 1, "proposal-unresolved").await;
        assert_message(&envelope, "states a default of `standard`");
        provider.model.assert_exhausted();

        let answers =
            [customer_draft(&[SUPPLIED, INVALID]), customer_draft(&[SUPPLIED, INVALID, OMITTED])];
        let provider = customer_run(&[fields], &answers);
        cli_ok(&provider, &created).await;
        let spec = parsed(&proposal(&provider).await.1);
        let ids: Vec<&Value> = spec["requirements"][0]["scenarios"]
            .as_array()
            .unwrap()
            .iter()
            .map(|scenario| &scenario["id"])
            .collect();
        assert_eq!(ids, ["SCN-001", "SCN-002", "SCN-003"]);
        provider.model.assert_exhausted();
    }
}
