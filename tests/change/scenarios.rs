use super::*;

// A commit beneath `HEAD` whose `spec/` the history read sees.
const ANCESTOR: &str = "c0ffee0000000000000000000000000000000000";

// An order export whose one requirement downloads CSV and JSON, with a CSV
// layout and a permission rule beside it.
const SHARED_SPEC: &str = r#"{"requirements": [
  {"id": "REQ-001", "subject": "orders.export",
   "statement": "An authorized operator can download their visible orders as CSV or JSON.",
   "scenarios": [
     {"id": "SCN-001", "name": "Download the CSV export", "given": ["an operator has export permission"],
      "when": "the operator downloads the CSV export", "then": ["they receive their visible orders as CSV"]},
     {"id": "SCN-002", "name": "Download the JSON export", "given": ["an operator has export permission"],
      "when": "the operator downloads the JSON export", "then": ["they receive their visible orders as JSON"]}]},
  {"id": "REQ-002", "subject": "orders.export-csv-layout",
   "statement": "The CSV export lists one order per row beneath a header row.",
   "scenarios": [
     {"id": "SCN-001", "name": "Lay out the CSV export", "given": ["two orders are visible"],
      "when": "the operator downloads the CSV export", "then": ["a header row precedes two order rows"]}]},
  {"id": "REQ-003", "subject": "orders.export-permission",
   "statement": "Only an operator with export permission may download an order export.",
   "scenarios": [
     {"id": "SCN-001", "name": "Deny an operator without permission",
      "given": ["an operator does not have export permission"],
      "when": "the operator requests an order export",
      "then": ["the request is denied without disclosing any orders"]}]}]}"#;
const SHARED_DESIGN: &str = r#"{"decisions": [
  {"id": "ADR-001", "title": "Order export routes", "context": "Operators download exports over HTTP.",
   "decision": "Serve GET /orders/export/csv and GET /orders/export/json.", "consequences": []},
  {"id": "ADR-002", "title": "JSON order export response",
   "context": "Clients consume the orders included in a single export.",
   "decision": "Return a JSON object with an orders array.", "consequences": []},
  {"id": "ADR-003", "title": "CSV layout", "context": "Spreadsheets open the export.",
   "decision": "Write RFC 4180 CSV with a header row.", "consequences": []}]}"#;

fn source(provider: &mut Provider, name: &str, claims: Vec<Claim>) {
    provider.source.evidence.insert(name.to_owned(), Ok(evidence(claims)));
}

// A scenario reference outside the address grammar, or beside another
// record or a withdrawal named only in words, refuses the run with no turn
// spent; none is read as the whole requirement.
#[tokio::test]
async fn scenario_address_malformed() {
    let held = repeated_download().to_string();
    for (statement, fragment) in [
        (
            "Withdraw SCN-002.",
            "names `SCN-002`, which is neither a record ID nor a scenario address",
        ),
        ("Withdraw REQ-002 / SCN-002.", "names `SCN-002`"),
        ("Withdraw SCN-002 of REQ-002.", "names `SCN-002`"),
        ("Withdraw the scenario REQ-002.", "mentions REQ-002 without identifying"),
        ("Withdraw req-002/scn-002.", "names `req-002/scn-002`"),
        ("Withdraw REQ-001/REQ-002.", "names `REQ-001/REQ-002`"),
        (
            "Withdraw REQ-002/SCN-001 per review and REQ-002/SCN-002.",
            "mentions REQ-002/SCN-002 without identifying",
        ),
        ("Withdraw REQ-002/SCN-001 to match ADR-001 or SCN-002.", "names `SCN-002`"),
        (
            "Withdraw REQ-002/SCN-001 per review and the scenario REQ-002/SCN-002.",
            "mentions REQ-002/SCN-002 without identifying",
        ),
        (
            "Withdraw REQ-002/SCN-001 per review and the requirement REQ-001.",
            "mentions REQ-001 without identifying",
        ),
        (
            "Withdraw REQ-002/SCN-001 per review and/or REQ-002/SCN-002.",
            "mentions REQ-002/SCN-002 without identifying",
        ),
        (
            "Withdraw REQ-002 per review and/or REQ-002/SCN-002.",
            "mentions REQ-002/SCN-002 without identifying",
        ),
        (
            "Withdraw REQ-002 per review and REQ-002/SCN-002.",
            "mentions REQ-002/SCN-002 without identifying",
        ),
        ("Withdraw REQ-002/SCN-001; see REQ-001/SCN-001 and SCN-002.", "names `SCN-002`"),
        ("Withdraw REQ-002/SCN-2.", "names `REQ-002/SCN-2`, which is not a scenario address"),
        ("Withdraw REQ-002/SCN-002 and REQ-001.", "one withdrawal names one record"),
        ("Withdraw REQ-002/SCN-002 and ADR-001.", "one withdrawal names one decision"),
        (
            "Retire the repeated download. Withdraw REQ-002/SCN-002.",
            "withdraws REQ-002/SCN-002 and, in another directive, something it names by no record",
        ),
        ("Do not withdraw REQ-002/SCN-002.", "mentions REQ-002/SCN-002 without identifying"),
        (
            "Withdraw the example in REQ-002/SCN-001.",
            "mentions REQ-002/SCN-001 without identifying",
        ),
        (
            "Withdraw REQ-002 but keep REQ-002/SCN-001.",
            "mentions REQ-002/SCN-001 without identifying",
        ),
        (
            "Withdraw REQ-002/SCN-002 and retire the repeated download.",
            "withdraws REQ-002/SCN-002 and, in another directive, something it names by no record",
        ),
        (
            "Withdraw REQ-002/SCN-002 or drop the repeated download.",
            "withdraws REQ-002/SCN-002 and, in another directive, something it names by no record",
        ),
        (
            "Retire the JSON export, see REQ-002/SCN-001.",
            "mentions REQ-002/SCN-001 without identifying",
        ),
    ] {
        // under the parent's own subject, so a fall-through would withdraw it
        let mut provider = holding(&[], held.as_bytes(), CURRENT_DESIGN);
        source(&mut provider, "intent", vec![retire("orders.export-json", statement)]);
        let envelope =
            fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
        assert_message(&envelope, fragment);
        assert_eq!(last_change(&provider.storage).await, 0, "{statement}: nothing is saved");
        provider.model.assert_exhausted();
    }

    // verbs sharing the address withdraw it once
    let mut provider = holding(&[], held.as_bytes(), CURRENT_DESIGN);
    let shared = retire("orders.export-json", "Withdraw and remove the scenario REQ-002/SCN-002.");
    source(&mut provider, "intent", vec![shared]);
    cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
    assert_eq!(
        reviewed(&provider).await[0]["scenarios"],
        json!({"added": [], "revised": [], "withdrawn": ["SCN-002"]})
    );
    provider.model.assert_exhausted();

    // two records refuse the run whatever the target holds
    let mut provider = Provider::idle();
    source(
        &mut provider,
        "source",
        vec![
            requirement("greeting.behaviour", "Greet visitors."),
            retire("greeting.farewell", "Withdraw REQ-002/SCN-002 and REQ-001."),
        ],
    );
    let argv = ["emery", "change", SOURCE, "--config", CREATED_CONFIG];
    let envelope = fail(&provider, &argv, 1, "proposal-unresolved").await;
    assert_message(&envelope, "one withdrawal names one record");
    provider.model.assert_exhausted();
}

// A reason after a requirement's withdrawal may cite a list of other
// scenarios, which withdraws none of them.
#[tokio::test]
async fn scenario_citation_lists() {
    let held = repeated_download().to_string();
    for statement in [
        "Withdraw REQ-001; see REQ-002/SCN-001 and REQ-002/SCN-002.",
        "Withdraw REQ-001, superseded by SCN-001 and/or SCN-002 in REQ-002.",
        "Withdraw REQ-001; see SCN-001 in REQ-002 and REQ-003/SCN-001.",
        "Withdraw REQ-001; see REQ-002/SCN-001 and SCN-001 in REQ-003.",
        "Withdraw REQ-001, superseded by REQ-002/SCN-001 per ADR-001 and REQ-002/SCN-002.",
        "Withdraw REQ-001; see REQ-002/SCN-001 and REQ-003/SCN-001 per ADR-001 and REQ-002/SCN-002.",
    ] {
        let mut provider = holding(&[], held.as_bytes(), CURRENT_DESIGN);
        source(&mut provider, "intent", vec![retire("orders.export-csv", statement)]);
        cli_ok(&provider, &argv(&over_current(&["intent"]))).await;
        assert_eq!(
            reviewed(&provider).await,
            json!([{"operation": "retire", "id": "REQ-001", "old": repeated_download()["requirements"][0]}]),
            "{statement}"
        );
        provider.model.assert_exhausted();
    }
}

// A reason's conjunction may continue a list of cited scenarios, but never
// hides a target: a scenario of the withdrawn requirement, however it is
// written; a scenario no earlier scenario citation lists; or a passive
// withdrawal.
#[tokio::test]
async fn scenario_joined_targets() {
    let held = repeated_download().to_string();
    let mut statements = Vec::new();
    for reason in ["review", "ADR-001", "REQ-001/SCN-001"] {
        for tail in ["REQ-002/SCN-002", "REQ-002 / SCN-002", "SCN-002 of REQ-002"] {
            statements.push((format!("Withdraw REQ-002 per {reason} and {tail}."), "SCN-002"));
        }
    }
    for (statement, fragment) in [
        ("Withdraw REQ-002; see REQ-001/SCN-001 and SCN-001 in REQ-002.", "SCN-001 in REQ-002"),
        ("Withdraw REQ-002; see SCN-001 in REQ-001 and REQ-002/SCN-002.", "REQ-002/SCN-002"),
        ("Withdraw ADR-001; see REQ-001 and SCN-002.", "names `SCN-002`"),
        ("Withdraw ADR-001; see REQ-001 per ADR-002 and REQ-002/SCN-002.", "REQ-002/SCN-002"),
        ("Withdraw REQ-002; see REQ-001/SCN-001 per ADR-001 and SCN-002 of REQ-002.", "SCN-002"),
        (
            "Withdraw ADR-001; see REQ-002/SCN-001 per review and REQ-003/SCN-001 is withdrawn.",
            "one withdrawal names one decision",
        ),
        (
            "Withdraw REQ-001 per review and REQ-002/SCN-002 is withdrawn.",
            "one withdrawal names one record",
        ),
        (
            "Withdraw ADR-001; see REQ-002/SCN-001 and REQ-003/SCN-001 is withdrawn.",
            "one withdrawal names one decision",
        ),
    ] {
        statements.push((statement.to_owned(), fragment));
    }
    for (statement, fragment) in statements {
        let mut provider = holding(&[], held.as_bytes(), CURRENT_DESIGN);
        source(&mut provider, "intent", vec![retire("orders.export-json", &statement)]);
        let envelope =
            fail(&provider, &argv(&over_current(&["intent"])), 1, "proposal-unresolved").await;
        assert_message(&envelope, fragment);
        assert_eq!(last_change(&provider.storage).await, 0, "{statement}: nothing is saved");
        provider.model.assert_exhausted();
    }
}

#[tokio::test]
async fn scenario_withdrawal_tied() {
    let held = repeated_download().to_string();
    let answer = restating("wiki");
    let mut provider = holding(&[&answer], held.as_bytes(), CURRENT_DESIGN);
    source(
        &mut provider,
        "docs",
        vec![retire("orders.export-json-repeat", "Withdraw REQ-002/SCN-002.")],
    );
    source(
        &mut provider,
        "wiki",
        vec![criterion("orders.export-json.repeat", "Downloading again returns the same orders.")],
    );
    let envelope =
        fail(&provider, &argv(&over_current(&["docs", "wiki"])), 1, "proposal-unresolved").await;
    for fragment in ["REQ-002/SCN-002 is in conflict", "docs (", "wiki (", "rank 2"] {
        assert_message(&envelope, fragment);
    }
    provider.model.assert_exhausted();

    let mut provider = holding(&[], held.as_bytes(), CURRENT_DESIGN);
    for name in ["docs", "wiki"] {
        source(
            &mut provider,
            name,
            vec![retire("orders.export-json-repeat", "Withdraw REQ-002/SCN-002.")],
        );
    }
    cli_ok(&provider, &argv(&over_current(&["docs", "wiki"]))).await;
    assert_eq!(
        citations(&provider, "REQ-002").await,
        ["docs:orders.export-json-repeat", "wiki:orders.export-json-repeat"]
    );
    provider.model.assert_exhausted();
}

#[tokio::test]
async fn scenario_withdrawal_with_addition() {
    let held = repeated_download().to_string();
    let answer = r#"{"requirements": [{"subject": "orders.export-json", "scenarios": [
        {"name": "Download with no visible orders",
         "given": ["an operator has export permission", "no orders are visible to them"],
         "when": "the operator downloads the JSON export", "then": ["they receive no orders"]}]}]}"#;
    let mut provider = holding(&[answer], held.as_bytes(), CURRENT_DESIGN);
    source(
        &mut provider,
        "intent",
        vec![retire("orders.export-json-repeat", "Withdraw REQ-002/SCN-002.")],
    );
    source(
        &mut provider,
        "docs",
        vec![criterion("orders.export-json.empty", "An empty export holds no orders.")],
    );
    cli_ok(&provider, &argv(&over_current(&["intent", "docs"]))).await;
    let spec = parsed(&proposal(&provider).await.1);
    let ids: Vec<&str> = spec["requirements"][1]["scenarios"]
        .as_array()
        .expect("scenarios")
        .iter()
        .map(|s| s["id"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(ids, ["SCN-001", "SCN-003"]);
    assert_eq!(
        reviewed(&provider).await[0]["scenarios"],
        json!({"added": ["SCN-003"], "revised": [], "withdrawn": ["SCN-002"]})
    );
    provider.model.assert_exhausted();
}

// A behaviour source read whole retires by its silence only what no claim
// touched, and a scenario withdrawal touches its requirement.
#[tokio::test]
async fn scenario_withdrawal_whole_scope() {
    let held = repeated_download().to_string();
    let mut provider = holding(&[], held.as_bytes(), CURRENT_DESIGN);
    source(
        &mut provider,
        "code",
        vec![requirement(
            "orders.export-csv",
            "An authorized operator can download their visible orders as CSV.",
        )],
    );
    source(
        &mut provider,
        "intent",
        vec![retire("orders.export-json-repeat", "Withdraw REQ-002/SCN-002.")],
    );
    let config = format!(
        "[[source]]\nname = \"code\"\nadapter = \"{}\"\nscope = \"whole\"\n\n[[source]]\nname = \
         \"intent\"\nadapter = \"{}\"\n\n[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n",
        reference("code"),
        reference("intent")
    );
    let path = provider.write_project("whole.toml", config);
    let resp = cli_ok(&provider, &["emery", "change", "--config", &path]).await;
    assert_changes(&resp.stdout, "2 changes: change REQ-002, retire REQ-003");
    let spec = parsed(&proposal(&provider).await.1);
    assert_eq!(spec["requirements"][1]["id"], "REQ-002", "{spec}");
    assert_eq!(spec["requirements"].as_array().map(Vec::len), Some(2), "{spec}");
    provider.model.assert_exhausted();
}

// One amendment withdraws a shared requirement's CSV scenario and restates
// it as JSON only, retires the CSV layout, keeps the permission rule, adds
// the count, supersedes the routes decision, withdraws the layout decision
// and clarifies the response: the proposal holds exactly those edits.
#[tokio::test]
async fn combined_amendment() {
    const GROUPING: &str = r#"{"groups": [{"claims": [0, 5], "classes": [[0], [5]]},
        {"claims": [1, 4], "classes": [[1], [4]]}, {"claims": [2, 6], "classes": [[2, 6]]},
        {"claims": [3], "classes": [[3]]}]}"#;
    const SCENARIOS: &str = r#"{"requirements": [
        {"subject": "orders.export", "scenarios": [
          {"replaces": {"scenario": "SCN-002", "source": "intent", "claim": "orders.export"},
           "name": "Download the JSON export", "given": ["an operator has export permission"],
           "when": "the operator downloads the JSON export",
           "then": ["they receive only their visible orders, as JSON"]}]},
        {"subject": "orders.export-count", "scenarios": [
          {"name": "Count the exported orders",
           "given": ["two orders are visible to an operator with export permission"],
           "when": "the operator downloads the JSON export",
           "then": ["the response reports that two orders were exported"]}]}]}"#;
    const DECISIONS: &str = r#"{"decisions": [
        {"claims": [0], "supersedes": "ADR-001", "title": "Order export route",
         "context": "Only the JSON export remains.",
         "decision": "Serve the order export at GET /orders/export/json alone."},
        {"claims": [1], "id": "ADR-002",
         "decision": "Return a JSON object with an orders array and an integer orderCount."}]}"#;
    let base = parsed(SHARED_SPEC.as_bytes());
    let mut provider = holding(
        &[GROUPING, SCENARIOS, DECISIONS],
        SHARED_SPEC.as_bytes(),
        SHARED_DESIGN.as_bytes(),
    );
    source(
        &mut provider,
        "intent",
        vec![
            retire("orders.export-csv", "Withdraw REQ-001/SCN-001."),
            retire("orders.export-csv-layout", "Withdraw REQ-002."),
            requirement(
                "orders.export",
                "An authorized operator can download their visible orders as JSON only.",
            ),
            kept("orders.export-permission", "Keep the existing authorization rules."),
            requirement("orders.export-count", "An export states how many orders it holds."),
            decision("Replace ADR-001: the only order export route is GET /orders/export/json."),
            retire("orders.export-csv-layout-decision", "Withdraw ADR-003."),
        ],
    );
    source(
        &mut provider,
        "design-note",
        vec![decision("In ADR-002 return orderCount as an integer beside orders.")],
    );

    cli_ok(&provider, &argv(&over_current(&["intent", "design-note"]))).await;

    let (document, spec, design) = proposal(&provider).await;
    let (spec, design) = (parsed(&spec), parsed(&design));
    let requirements = spec["requirements"].as_array().expect("requirements");
    assert_eq!(requirements.len(), 3, "{spec}");
    let json = &requirements[0];
    assert_eq!(json["id"], "REQ-001");
    assert_eq!(
        json["statement"],
        "An authorized operator can download their visible orders as JSON only."
    );
    assert_eq!(json["scenarios"].as_array().map(Vec::len), Some(1), "the CSV scenario is gone");
    assert_eq!(json["scenarios"][0]["id"], "SCN-002", "the JSON scenario keeps its id");
    assert_eq!(requirements[1], base["requirements"][2], "the permission rule is kept");
    assert_eq!(requirements[2]["id"], "REQ-004", "the count numbers above the layout");
    assert_eq!(requirements[2]["subject"], "orders.export-count");
    let decisions: Vec<(&str, &str)> = design["decisions"]
        .as_array()
        .expect("decisions")
        .iter()
        .map(|d| (d["id"].as_str().unwrap_or(""), d["decision"].as_str().unwrap_or("")))
        .collect();
    assert_eq!(
        decisions,
        [
            ("ADR-002", "Return a JSON object with an orders array and an integer orderCount."),
            ("ADR-004", "Serve the order export at GET /orders/export/json alone."),
        ],
        "{document}"
    );
    assert_eq!(
        document["changes"][0]["scenarios"],
        json!({"added": [], "revised": ["SCN-002"], "withdrawn": ["SCN-001"]})
    );
    assert_eq!(
        citations(&provider, "REQ-001").await,
        ["intent:orders.export", "intent:orders.export-csv"]
    );
    provider.model.assert_exhausted();
}

// A refinement adding a scenario to a requirement whose highest scenario
// the change already withdrew gives the addition the id above the
// withdrawn one, never the withdrawn id.
#[tokio::test]
async fn scenario_refinement_reserved() {
    let base = repeated_download();
    let original = base["requirements"][1].clone();
    let mut trimmed = original.clone();
    trimmed["scenarios"].as_array_mut().expect("scenarios").pop();
    let answer = r#"{"requirements": [{"subject": "orders.export-json", "scenarios": [
        {"name": "Download with no visible orders",
         "given": ["an operator has export permission", "no orders are visible to them"],
         "when": "the operator downloads the JSON export", "then": ["they receive no orders"]}]}]}"#;
    let mut provider = holding(&[answer], base.to_string().as_bytes(), CURRENT_DESIGN);
    let earlier = json!({
        "target": TARGET, "authored-at": HEAD, "title": "Trim", "intent": "Trim.", "notes": [],
        "base": {"requirements": [original], "decisions": [], "contracts": []},
        "proposed": {"requirements": [trimmed], "decisions": [], "contracts": []},
        "work-items": [{"id": "item-1", "title": "Trim", "description": "Trim.",
            "records": ["REQ-002"], "depends-on": []}],
        "citations": [],
    });
    save_change(&provider.storage, &earlier).await;
    source(
        &mut provider,
        "intent",
        vec![criterion("orders.export-json.empty", "An empty export holds no orders.")],
    );
    let words = "An empty export holds no orders.";
    let refine: Vec<String> =
        ["emery", "change", "1", "-d", &describing("intent", words), "--config", PROJECT_CONFIG]
            .into_iter()
            .map(str::to_owned)
            .collect();
    cli_ok(&provider, &argv(&refine)).await;
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    let scenarios = &request["proposed"]["requirements"][0]["scenarios"];
    assert_eq!(scenarios[1]["id"], "SCN-003", "{scenarios}");
    assert_eq!(
        reviewed(&provider).await[0]["scenarios"],
        json!({"added": ["SCN-003"], "revised": [], "withdrawn": ["SCN-002"]})
    );
    provider.model.assert_exhausted();
}

// A change whose scenario addition another delivery already made stands
// applied, even once a later commit leaves that addition in history.
#[tokio::test]
async fn scenario_addition_applied() {
    let current = repeated_download();
    let provider = holding(&[], current.to_string().as_bytes(), CURRENT_DESIGN);
    provider.vcs.commit_with_parents(".", &entry(HEAD, "an unrelated edit"), &[ANCESTOR]);
    provider.vcs.commit_with_parents(".", &entry(ANCESTOR, "the addition"), &[]);
    provider.files.holds_bytes(HISTORY, &format!("{SPECIFICATION}/spec.json"), &laid_out(&current));
    let mut original = current["requirements"][1].clone();
    original["scenarios"].as_array_mut().expect("scenarios").pop();
    let request = json!({
        "target": TARGET, "authored-at": HEAD, "title": "Again", "intent": "Again.", "notes": [],
        "base": {"requirements": [original], "decisions": [], "contracts": []},
        "proposed": {"requirements": [current["requirements"][1]], "decisions": [], "contracts": []},
        "work-items": [{"id": "item-1", "title": "Again", "description": "Again.",
            "records": ["REQ-002"], "depends-on": []}],
        "citations": [],
    });
    save_change(&provider.storage, &request).await;
    let document = review(&provider).await;
    assert_eq!(document["changes"], json!([]), "{document}");
    assert_eq!(document["already-applied"], json!([{"operation": "change", "id": "REQ-002"}]));
}

// Review renumbers an added requirement's scenarios, so a withdrawal of one
// would shift the rest under a retry: refused, every time, with nothing saved.
#[tokio::test]
async fn scenario_placeholder_withdrawal() {
    let example = |id: &str, name: &str| {
        json!({"id": id, "name": name, "given": [], "when": format!("{name} is asked"),
            "then": [format!("{name} answers")]})
    };
    let schedule = json!({"id": "REQ-NEW-1", "subject": "orders.export-schedule",
        "statement": "An operator can have their orders exported every day.",
        "scenarios": [example("SCN-001", "daily"), example("SCN-002", "weekly"), example("SCN-003", "monthly")]});
    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    let earlier = json!({
        "target": TARGET, "authored-at": HEAD, "title": "Schedule", "intent": "Schedule.", "notes": [],
        "base": {"requirements": [], "decisions": [], "contracts": []},
        "proposed": {"requirements": [schedule], "decisions": [], "contracts": []},
        "work-items": [{"id": "item-1", "title": "Schedule", "description": "Schedule.",
            "records": ["REQ-NEW-1"], "depends-on": []}],
        "citations": [],
    });
    save_change(&provider.storage, &earlier).await;
    let refine = |statement: &str| -> Vec<String> {
        ["emery", "change", "1", "-d", &describing("intent", statement), "--config", PROJECT_CONFIG]
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    for statement in [
        "Withdraw REQ-NEW-1/SCN-002.",
        "Withdraw REQ-NEW-1/SCN-002.",
        "Withdraw REQ-NEW-9/SCN-001.",
    ] {
        source(&mut provider, "intent", vec![retire("orders.export-schedule", statement)]);
        let envelope = fail(&provider, &argv(&refine(statement)), 1, "proposal-unresolved").await;
        assert_message(&envelope, "a scenario of a requirement the change adds");
        assert_eq!(saved_change(&provider.storage, 1).await["request"], earlier, "{statement}");
    }
    let reviewed = &review(&provider).await["spec"]["requirements"][3]["scenarios"];
    let names: Vec<&str> = reviewed
        .as_array()
        .expect("scenarios")
        .iter()
        .map(|s| s["name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(names, ["daily", "weekly", "monthly"]);
    provider.model.assert_exhausted();
}

// Refining a change numbers each scenario it adds to a standing requirement
// as its review does, above every one the requirement held in history, so
// a withdrawal addresses an addition by the number review showed. An
// addition already above them keeps its number, and repeating a withdrawal
// the change holds matches nothing.
#[tokio::test]
async fn scenario_refinement_numbers() {
    let scenario = |id: &str, name: &str| {
        json!({"id": id, "name": name, "given": ["an operator has export permission"],
            "when": "the operator downloads the JSON export", "then": [format!("they see {name}")]})
    };
    let original = parsed(CURRENT_SPEC)["requirements"][1].clone();
    let mut extended = original.clone();
    extended["scenarios"]
        .as_array_mut()
        .expect("scenarios")
        .extend([scenario("SCN-002", "the count"), scenario("SCN-003", "the total")]);
    let mut history = parsed(CURRENT_SPEC);
    history["requirements"][1]["scenarios"] =
        json!([original["scenarios"][0], scenario("SCN-003", "a withdrawn example")]);

    let mut provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    provider.vcs.commit_with_parents(".", &entry(HEAD, "the target"), &[ANCESTOR]);
    provider.vcs.commit_with_parents(".", &entry(ANCESTOR, "the withdrawn example"), &[]);
    provider.files.holds_bytes(HISTORY, &format!("{SPECIFICATION}/spec.json"), &laid_out(&history));
    let earlier = json!({
        "target": TARGET, "authored-at": HEAD, "title": "Count", "intent": "Count.", "notes": [],
        "base": {"requirements": [original], "decisions": [], "contracts": []},
        "proposed": {"requirements": [extended], "decisions": [], "contracts": []},
        "work-items": [{"id": "item-1", "title": "Count", "description": "Count.",
            "records": ["REQ-002"], "depends-on": []}],
        "citations": [],
    });
    save_change(&provider.storage, &earlier).await;
    let ids = |requirement: &Value| -> Vec<String> {
        requirement["scenarios"]
            .as_array()
            .expect("scenarios")
            .iter()
            .map(|s| s["id"].as_str().unwrap_or("").to_owned())
            .collect()
    };
    assert_eq!(
        ids(&review(&provider).await["spec"]["requirements"][1]),
        ["SCN-001", "SCN-004", "SCN-005"],
        "review numbers the additions above the withdrawn SCN-003"
    );

    let refine = |statement: &str| -> Vec<String> {
        ["emery", "change", "1", "-d", &describing("intent", statement), "--config", PROJECT_CONFIG]
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    source(
        &mut provider,
        "intent",
        vec![retire("orders.export-json-count", "Withdraw REQ-002/SCN-004.")],
    );
    cli_ok(&provider, &argv(&refine("Withdraw REQ-002/SCN-004."))).await;
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    assert_eq!(ids(&request["proposed"]["requirements"][0]), ["SCN-001", "SCN-005"]);
    assert_eq!(
        ids(&review(&provider).await["spec"]["requirements"][1]),
        ["SCN-001", "SCN-005"],
        "the addition kept the number review showed"
    );

    let envelope =
        fail(&provider, &argv(&refine("Withdraw REQ-002/SCN-004.")), 1, "retire-unmatched").await;
    assert_message(
        &envelope,
        "withdraws REQ-002/SCN-004, a scenario no standing requirement holds",
    );
    provider.model.assert_exhausted();
}
