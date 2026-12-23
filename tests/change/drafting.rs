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
