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

    cli_ok(&provider, &["emery", "specify", SOURCE, "--config", CREATED_CONFIG]).await;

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
async fn registered_triggers() {
    let subjects = ["orders.list.visible", "orders.notify", "orders.total"];
    let mut provider = Provider::answering([scenarios(&subjects)]);
    let mut registered =
        claim(ClaimKind::Contract, "events.received", ("message", " orders.changed "));
    registered.path = Some("src/handlers.ts#L2-L8".into());
    let mut list = requirement(subjects[0], "Operators can list their orders.");
    list.path = Some("src/handlers.ts#L3".into());
    let mut notify = requirement(subjects[1], "Subscribers receive order updates.");
    notify.path = Some("src/handlers.ts#L5".into());
    let mut total = requirement(subjects[2], "Operators can count their orders.");
    total.path = Some("src/handlers.ts#L9".into());
    provider.source.evidence.insert(
        "source".into(),
        Ok(evidence(vec![
            list,
            notify,
            total,
            registered,
            claim(ClaimKind::Contract, "orders.list", ("route", "get /orders/")),
        ])),
    );

    cli_ok(&provider, &["emery", "specify", SOURCE, "--config", CREATED_CONFIG]).await;

    let spec = parsed(&proposal(&provider).await.1);
    let records = &spec["requirements"];
    assert_eq!(records[0]["trigger"], json!({"http": {"method": "GET", "path": "/orders"}}));
    assert_eq!(records[1]["trigger"], json!({"message": "orders.changed"}));
    assert!(records[2].get("trigger").is_none(), "{records}");
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn malformed_contract() {
    let mut provider = Provider::idle();
    let mut contract = claim(ClaimKind::Contract, "orders", ("route", "GET /orders"));
    contract.extras.insert("message".into(), json!("orders.changed"));
    provider.source.evidence.insert(
        "source".into(),
        Ok(evidence(vec![requirement("orders.list", "Operators can list orders."), contract])),
    );
    let error = fail_claimed(
        &provider,
        &["emery", "specify", SOURCE, "--config", CREATED_CONFIG],
        3,
        "server_error",
        TARGET,
    )
    .await;
    assert_message(&error, "both `route` and `message`");
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn chunked_scenarios() {
    let cap = emery_engine::specify::SPEC_CHUNK;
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

    cli_ok(&provider, &["emery", "specify", SOURCE, "--config", CREATED_CONFIG]).await;

    let spec = parsed(&proposal(&provider).await.1);
    let records = spec["requirements"].as_array().unwrap();
    assert_eq!(records.len(), subjects.len());
    for (i, (record, subject)) in records.iter().zip(subjects).enumerate() {
        assert_eq!(record["id"], format!("REQ-{:03}", i + 1));
        assert_eq!(record["subject"], subject);
        assert_eq!(record["scenarios"][0]["then"], format!("{subject} is observed"));
    }
    provider.model.assert_exhausted();
}
