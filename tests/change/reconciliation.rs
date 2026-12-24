use super::*;

fn source(provider: &mut Provider, name: &str, claims: Vec<Claim>) {
    provider.source.evidence.insert(name.to_owned(), Ok(evidence(claims)));
}

async fn run(provider: &Provider, names: &[&str]) {
    cli_ok(provider, &argv(&over_current(names))).await;
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn retained_decision_in_withdrawal() {
    for text in [
        "Retire CSV export; retain the JSON decision ADR-001.",
        "Retire CSV export, not the JSON response decision ADR-001.",
        "Retire CSV export; don't withdraw ADR-001.",
    ] {
        let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
        source(&mut provider, "intent", vec![retire("orders.export-csv", text)]);
        run(&provider, &["intent"]).await;
        let (_, spec, design) = proposal(&provider).await;
        let requirements = parsed(CURRENT_SPEC)["requirements"].as_array().unwrap()[1..].to_vec();
        assert_eq!(
            (parsed(&spec)["requirements"].clone(), parsed(&design)),
            (json!(requirements), parsed(CURRENT_DESIGN))
        );
    }
}

#[tokio::test]
async fn decision_retained_by_higher_authority() {
    let mut provider = holding(
        &[
            r#"{"decisions":[{"id":"ADR-001","decision":"Return a JSON object with an orders array."}]}"#,
        ],
        CURRENT_SPEC,
        CURRENT_DESIGN,
    );
    source(&mut provider, "docs", vec![retire("orders.response", "Withdraw ADR-001.")]);
    source(
        &mut provider,
        "intent",
        vec![decision("Keep ADR-001: return a JSON object with an orders array.")],
    );
    run(&provider, &["docs", "intent"]).await;
    assert_eq!(last_change(&provider.storage).await, 0, "the standing decision was retained");
}

#[tokio::test]
async fn decision_edit_against_withdrawal() {
    for (withdrawer, editor, winner) in [
        ("intent", "docs", Some("intent:orders.response")),
        ("docs", "intent", Some("intent:-")),
        ("docs", "wiki", None),
    ] {
        let mut provider = holding(&[ORDER_DECISION], CURRENT_SPEC, CURRENT_DESIGN);
        source(
            &mut provider,
            withdrawer,
            vec![retire("orders.response", "Retire the JSON response decision ADR-001.")],
        );
        source(&mut provider, editor, vec![decision("In ADR-001 return the order count.")]);
        let names = [withdrawer, editor];
        if let Some(winner) = winner {
            run(&provider, &names).await;
            let (_, spec, design) = proposal(&provider).await;
            assert_eq!(spec, CURRENT_SPEC);
            assert_eq!(
                design,
                if editor == "intent" { PROPOSED_DESIGN } else { EMPTY_DESIGN.as_bytes() }
            );
            assert_eq!(citations(&provider, "ADR-001").await, [winner]);
        } else {
            let error =
                fail(&provider, &argv(&over_current(&names)), 1, "proposal-unresolved").await;
            for fragment in ["ADR-001", withdrawer, editor] {
                assert_message(&error, fragment);
            }
            provider.model.assert_exhausted();
        }
    }
}

#[tokio::test]
async fn incompatible_decision_peers() {
    let choices = r#"{"decisions":[{"claims":[0],"id":"ADR-001","decision":"Return an integer."},{"claims":[1],"id":"ADR-001","decision":"Return a string."}]}"#;
    for answer in [choices, r#"{"decisions":[]}"#] {
        let mut provider = holding(&[answer], CURRENT_SPEC, CURRENT_DESIGN);
        source(
            &mut provider,
            "docs",
            vec![decision("In ADR-001 return orderCount as an integer.")],
        );
        source(&mut provider, "wiki", vec![decision("In ADR-001 return orderCount as a string.")]);
        let envelope =
            fail(&provider, &argv(&over_current(&["docs", "wiki"])), 1, "proposal-unresolved")
                .await;
        for fragment in ["ADR-001", "docs", "wiki", "integer", "string", "rank 2"] {
            assert_message(&envelope, fragment);
        }
        provider.model.assert_exhausted();
    }
}

#[tokio::test]
async fn agreeing_decision_peers() {
    let agreed = ORDER_DECISION.replace("\"id\":", "\"claims\": [0, 1], \"id\":");
    let mut provider = holding(&[&agreed], CURRENT_SPEC, CURRENT_DESIGN);
    for name in ["docs", "wiki"] {
        source(&mut provider, name, vec![decision("In ADR-001 return orderCount as an integer.")]);
    }
    run(&provider, &["docs", "wiki"]).await;
    assert_eq!(proposal(&provider).await.2, PROPOSED_DESIGN);
    assert_eq!(citations(&provider, "ADR-001").await, ["docs:-", "wiki:-"]);
}

#[tokio::test]
async fn standing_scenario_outside_the_change() {
    let mut base = parsed(CURRENT_SPEC);
    let repeated = json!({"id":"SCN-002","name":"Download again","given":["the visible orders have not changed"],
        "when":"the operator downloads the export again","then":["the same orders arrive in the same order"]});
    base["requirements"][1]["scenarios"].as_array_mut().unwrap().push(repeated.clone());
    let mut provider = holding(&ORDER_ANSWERS, base.to_string().as_bytes(), CURRENT_DESIGN);
    order_sources(&mut provider);
    run(&provider, &["intent", "design-note"]).await;
    let spec = parsed(&proposal(&provider).await.1);
    let scenarios = spec["requirements"][0]["scenarios"].as_array().unwrap();
    assert!(scenarios.contains(&repeated), "{scenarios:?}");
    let example = |s: &Value| (s["given"].clone(), s["when"].clone(), s["then"].clone());
    let examples: Vec<_> = scenarios.iter().map(example).collect();
    for scenario in parsed(PROPOSED_SPEC)["requirements"][0]["scenarios"].as_array().unwrap() {
        assert!(examples.contains(&example(scenario)), "{scenarios:?}");
    }
    assert!(
        provider.model.seen()[1].messages[0].contains("the same orders arrive in the same order")
    );
}

#[tokio::test]
async fn empty_scenarios() {
    let empty = r#"{"requirements":[{"subject":"greeting.behaviour","scenarios":[]}]}"#;
    let provider = Provider::answering([empty; 4]);
    let envelope = fail(
        &provider,
        &["emery", "change", SOURCE, "--config", CREATED_CONFIG],
        1,
        "proposal-unresolved",
    )
    .await;
    for fragment in ["REQ-NEW-1", "greeting.behaviour", "evidence"] {
        assert_message(&envelope, fragment);
    }
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn selected_requirement_with_shared_subject() {
    let shared =
        String::from_utf8_lossy(CURRENT_SPEC).replace("orders.export-json", "orders.export-csv");
    let mut provider = holding(&[], shared.as_bytes(), CURRENT_DESIGN);
    source(
        &mut provider,
        "intent",
        vec![retire("orders.export-csv", "Withdraw REQ-001 only from the exports. Keep REQ-002.")],
    );
    run(&provider, &["intent"]).await;
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!(
        parsed(&spec)["requirements"],
        json!(parsed(shared.as_bytes())["requirements"].as_array().unwrap()[1..])
    );
    assert_eq!(design, CURRENT_DESIGN);
}

// A requirement id names a behaviour itself, so a clause withdrawing a
// behaviour by its words beside one is no mixed withdrawal.
#[tokio::test]
async fn requirement_named_beside_behaviour() {
    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    source(
        &mut provider,
        "intent",
        vec![retire("orders.export-csv", "Retire CSV order export. Withdraw REQ-001.")],
    );
    run(&provider, &["intent"]).await;
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!(
        parsed(&spec)["requirements"],
        json!(parsed(CURRENT_SPEC)["requirements"].as_array().unwrap()[1..])
    );
    assert_eq!(design, CURRENT_DESIGN);
}

#[tokio::test]
async fn equivalent_requirement_peers() {
    let answer = scenarios(&["orders.export-json"]);
    let grouping = r#"{"groups":[{"claims":[0,1,3],"classes":[[0,1],[3]]},{"claims":[2],"classes":[[2]]},{"claims":[4],"classes":[[4]]}]}"#;
    let mut provider = holding(&[grouping, &answer], CURRENT_SPEC, CURRENT_DESIGN);
    for (name, limit) in [("docs", "ten"), ("wiki", "10")] {
        source(
            &mut provider,
            name,
            vec![requirement(
                "orders.export-json",
                &format!("The export includes a maximum of {limit} orders."),
            )],
        );
    }
    run(&provider, &["docs", "wiki"]).await;
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!(
        parsed(&spec)["requirements"][1]["statement"],
        "The export includes a maximum of ten orders."
    );
    assert_eq!(
        citations(&provider, "REQ-002").await,
        ["docs:orders.export-json", "wiki:orders.export-json"]
    );
    assert_eq!(design, CURRENT_DESIGN);
}

#[tokio::test]
async fn withdrawal_during_bootstrap() {
    let mut provider = Provider::idle();
    source(
        &mut provider,
        "source",
        vec![
            requirement("greeting.behaviour", "Greet visitors."),
            retire("greeting.farewell", "Withdraw the farewell."),
        ],
    );
    let envelope = fail(
        &provider,
        &["emery", "change", SOURCE, "--config", CREATED_CONFIG],
        1,
        "retire-unmatched",
    )
    .await;
    assert_message(&envelope, "greeting.farewell");
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn decision_over_empty_specification() {
    let empty = br#"{"requirements":[]}"#;
    let draft = r#"{"decisions":[{"title":"Event encoding","context":"Messages cross services.","decision":"Encode events as UTF-8."}]}"#;
    let mut provider = holding(&[draft], empty, EMPTY_DESIGN.as_bytes());
    source(&mut provider, "docs", vec![decision("Encode events as UTF-8.")]);
    run(&provider, &["docs"]).await;
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!(parsed(&spec), parsed(empty));
    assert_eq!(parsed(&design)["decisions"][0]["decision"], "Encode events as UTF-8.");
    assert_eq!(citations(&provider, "ADR-001").await, ["docs:-"]);
}

fn two_decisions() -> Value {
    let mut design = parsed(CURRENT_DESIGN);
    design["decisions"].as_array_mut().unwrap().push(json!({"id":"ADR-002","title":"Event encoding",
        "context":"Messages cross services.","decision":"Encode events as ASCII.","consequences":[]}));
    design
}

#[tokio::test]
async fn unchanged_record_order() {
    let mut spec = parsed(CURRENT_SPEC);
    let mut design = two_decisions();
    spec["requirements"].as_array_mut().unwrap().reverse();
    design["decisions"].as_array_mut().unwrap().reverse();
    let mut provider = holding(&[], spec.to_string().as_bytes(), design.to_string().as_bytes());
    source(
        &mut provider,
        "docs",
        vec![requirement(
            "orders.export-json",
            "An authorized operator can download their visible orders as JSON.",
        )],
    );
    run(&provider, &["docs"]).await;
    assert_eq!(last_change(&provider.storage).await, 0, "no record changed");
}

#[tokio::test]
async fn separate_decision_citations() {
    let draft = r#"{"decisions":[{"claims":[0],"id":"ADR-001","decision":"Return orderCount."},{"claims":[1],"id":"ADR-002","decision":"Encode events as UTF-8."}]}"#;
    let mut provider = holding(&[draft], CURRENT_SPEC, two_decisions().to_string().as_bytes());
    source(&mut provider, "docs", vec![decision("Return orderCount.")]);
    source(&mut provider, "wiki", vec![decision("Encode events as UTF-8.")]);
    let resp = cli_ok(&provider, &argv(&over_current(&["docs", "wiki"]))).await;
    provider.model.assert_exhausted();
    assert_changes(&resp.stdout, "2 changes: change ADR-001, change ADR-002");
    let (_, spec, design) = proposal(&provider).await;
    assert_eq!(spec, CURRENT_SPEC);
    assert_eq!(parsed(&design)["decisions"][0]["decision"], "Return orderCount.");
    assert_eq!(parsed(&design)["decisions"][1]["decision"], "Encode events as UTF-8.");
    assert_eq!(citations(&provider, "ADR-001").await, ["docs:-"]);
    assert_eq!(citations(&provider, "ADR-002").await, ["wiki:-"]);
}

// Authoring reads no history; resolving the change does, to number above
// every ID the target ever held, and a past commit it cannot read refuses
// the review.
#[tokio::test]
async fn historical_document_read() {
    const ANCESTOR: &str = "c0ffee0000000000000000000000000000000000";
    for path in [None, Some("spec/spec.json"), Some("spec/design.json")] {
        let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
        provider.vcs.commit_with_parents(".", &entry(HEAD, "the specification"), &[ANCESTOR]);
        provider.vcs.commit_with_parents(".", &entry(ANCESTOR, "before the specification"), &[]);
        source(&mut provider, "docs", vec![retire("orders.export-csv", "Withdraw CSV export.")]);
        run(&provider, &["docs"]).await;
        assert!(
            !provider.vcs.calls().iter().any(|call| call.starts_with("read ")),
            "authoring reads no history"
        );
        let review = ["emery", "show", "change", "1", "--config", PROJECT_CONFIG];
        if let Some(path) = path {
            provider
                .vcs
                .reads
                .script(&format!("{ANCESTOR} {path}"), Ok(Some(omnia_wasi_vcs::Entry::Other)));
            let error = fail(&provider, &review, 3, "server_error").await;
            assert_message(&error, path);
            assert_message(&error, ANCESTOR);
        } else {
            cli_ok(&provider, &review).await;
        }
        provider.vcs.assert_exhausted();
        let last = path.unwrap_or("spec/contracts.json");
        provider.vcs.assert_subsequence(&[format!("read . {ANCESTOR} {last}")], "historical read");
    }
}
