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
    let error = fail_claimed(
        &provider,
        &["emery", "specify", SOURCE, "--config", CREATED_CONFIG],
        3,
        "server_error",
        TARGET,
    )
    .await;
    assert_message(&error, "both `route` and `message`");
    assert_message(&error, "`endpoint` `orders` requires a `route` or a `message`");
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
        assert_eq!(record["scenarios"][0]["then"], json!([format!("{subject} is observed")]));
    }
    provider.model.assert_exhausted();
}
