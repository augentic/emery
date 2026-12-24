use super::*;

// The commit a change was authored at, before a later commit moved the
// checkout to `HEAD`.
const AUTHORED: &str = "1a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d";

const COUNT: &str = "Show how many orders the JSON export returned, including zero.";
const COUNTED: &str = "An authorized operator can download their visible orders as JSON and see how many were included.";
// The zero count drafted before the count of two, which takes the next id.
const SCENARIOS_COUNT: &str = r#"{"requirements": [{"subject": "orders.export-json", "scenarios": [
    {"name": "Count no visible orders",
     "given": ["an operator has export permission", "no orders are visible to them"],
     "when": "the operator downloads the JSON export",
     "then": ["it contains no orders", "it reports a count of 0"]},
    {"name": "Count two visible orders",
     "given": ["an operator has export permission", "two orders are visible to them"],
     "when": "the operator downloads the JSON export",
     "then": ["it contains those two orders", "it reports a count of 2"]}]}]}"#;
const DECIDE: &str = "Return JSON exports as one object with an orders array.";
const DECISION_DECIDE: &str = r#"{"decisions": [{"title": "JSON export response",
    "context": "Clients read one body per export.",
    "decision": "Return a JSON object with an orders array."}]}"#;
const AUDIT: &str = "Record each refused export.";
const SCENARIOS_AUDIT: &str = r#"{"requirements": [{"subject": "orders.export-permission", "scenarios": [
    {"name": "Record a refused export", "given": ["an operator does not have export permission"],
     "when": "the operator requests an order export", "then": ["the refusal is recorded"]}]}]}"#;

// The argv of a run refining change `id` over `words`, which the `intent`
// source binds.
fn refining(id: u64, words: &str) -> Vec<String> {
    ["emery", "change", &id.to_string(), "-d", &describing("intent", words)]
        .into_iter()
        .map(str::to_owned)
        .chain(["--config".to_owned(), PROJECT_CONFIG.to_owned()])
        .collect()
}

// A requirement of the order-export specification, as Git holds it.
fn order_requirement(index: usize) -> Value {
    parsed(CURRENT_SPEC)["requirements"][index].clone()
}

// The daily schedule a change adds under `id`.
fn schedule(id: &str) -> Value {
    json!({"id": id, "subject": "orders.export-schedule",
        "statement": "An operator can have their orders exported every day.",
        "scenarios": [{"id": "SCN-001", "name": "Export daily", "given": [],
            "when": "a day passes", "then": ["the operator receives that day's export"]}]})
}

// A change for the target authored at `authored_at`, holding `base` and
// `proposed` as its requirements, one work item naming `records`.
fn change(authored_at: &str, base: &[Value], proposed: &[Value], records: &[&str]) -> Value {
    json!({
        "target": TARGET, "authored-at": authored_at, "title": "Edit the export",
        "intent": "Edit the export.",
        "base": {"requirements": base, "decisions": [], "contracts": []},
        "proposed": {"requirements": proposed, "decisions": [], "contracts": []},
        "work-items": [{"id": "item-1", "title": "Edit the export",
            "description": "Edit the export.", "records": records}],
        "citations": [],
    })
}

// A grouping answer holding each of `count` claims in a group of its own.
fn alone(count: usize) -> String {
    let groups: Vec<Value> =
        (0..count).map(|at| json!({"claims": [at], "classes": [[at]]})).collect();
    json!({ "groups": groups }).to_string()
}

fn cited(record: &str, claim: &str) -> Value {
    json!({"record-id": record, "source": "intent", "claim": claim, "path": null})
}

fn says(provider: &mut Provider, claims: Vec<Claim>) {
    provider.source.evidence.insert("intent".to_owned(), Ok(evidence(claims)));
}

fn after_delivery(answers: &[&str], delivered: &[u8]) -> Provider {
    let provider = holding(answers, delivered, CURRENT_DESIGN);
    provider.files.checkout_files(
        AUTHORED,
        vec![
            ("spec/spec.json".to_owned(), laid_out(&parsed(CURRENT_SPEC))),
            ("spec/design.json".to_owned(), laid_out(&parsed(CURRENT_DESIGN))),
            ("spec/contracts.json".to_owned(), laid_out(&parsed(EMPTY_CONTRACTS))),
        ],
    );
    provider.vcs.commit_with_parents(".", &entry(AUTHORED, "the target"), &[]);
    provider.vcs.commit_with_parents(".", &entry(HEAD, "deliver change 2"), &[AUTHORED]);
    provider
}

#[tokio::test]
async fn reconciled_after_delivery() {
    let csv = order_requirement(0);
    let export = order_requirement(1);
    let mut earlier = csv.clone();
    earlier["statement"] = json!("Operators can download their visible orders as CSV.");
    let mut counted = export.clone();
    counted["statement"] = json!(COUNTED);
    let mut request =
        change(AUTHORED, &[csv, export], &[earlier.clone(), counted], &["REQ-001", "REQ-002"]);
    let citation = cited("REQ-001", "orders.export-csv");
    request["citations"] = json!([citation, cited("REQ-002", "orders.export-json")]);
    let mut delivered = parsed(CURRENT_SPEC);
    delivered["requirements"][1]["statement"] = json!("An operator downloads orders as JSON.");
    let mut permission = order_requirement(2);
    permission["statement"] = json!("Exporting orders requires permission.");
    delivered["requirements"][2] = permission.clone();
    let delivered = laid_out(&delivered);
    let setup = |answers: &[&str]| after_delivery(answers, &delivered);
    let ordinary = refining(1, COUNT);
    let mut reconcile = argv(&ordinary);
    reconcile.push("--reconcile");

    // only the new claim and the conflicting original need judgment
    let grouping = r#"{"groups":[{"claims":[0,1],"classes":[[0],[1]]}]}"#;
    let mut provider = setup(&[grouping, SCENARIOS_COUNT]);
    let mut applied = request.clone();
    applied["base"]["requirements"].as_array_mut().unwrap().push(order_requirement(2));
    applied["proposed"]["requirements"].as_array_mut().unwrap().push(permission);
    applied["work-items"][0]["records"] = json!(["REQ-001", "REQ-002", "REQ-003"]);
    save_change(&provider.storage, &applied).await;
    let refusal = fail(&provider, &argv(&ordinary), 1, "proposal-unresolved").await;
    assert_message(&refusal, "REQ-002");
    assert!(refusal["hint"].as_str().unwrap().contains("--reconcile"));
    assert!(provider.source.calls().is_empty(), "ordinary refinement stops before extraction");
    says(&mut provider, vec![requirement("orders.export-json", COUNTED)]);
    let response = cli_ok(&provider, &reconcile).await;
    assert_changes(&response.stdout, "1 change: change REQ-002");
    let saved = saved_change(&provider.storage, 1).await;
    assert_eq!(saved["request"]["authored-at"], HEAD);
    assert_eq!(saved["request"]["base"]["requirements"][1], parsed(&delivered)["requirements"][1]);
    assert_eq!(saved["request"]["proposed"]["requirements"][0], earlier);
    assert_eq!(saved["request"]["proposed"]["requirements"][1]["statement"], COUNTED);
    assert_eq!(saved["request"]["work-items"][0]["records"], json!(["REQ-001", "REQ-002"]));
    assert_eq!(last_change(&provider.storage).await, 1);
    provider.model.assert_exhausted();
    for turn in provider.model.seen() {
        let prompt = turn.messages.join("\n");
        assert!(!prompt.contains("orders.export-csv"), "{prompt}");
        assert!(!prompt.contains("orders.export-permission"), "{prompt}");
    }

    // omission alone changes the request
    let mut provider = setup(&[]);
    save_change(&provider.storage, &request).await;
    says(&mut provider, vec![]);
    let mut json_args = vec!["emery", "--format", "json"];
    json_args.extend_from_slice(&reconcile[1..]);
    let result = parsed(&cli_ok(&provider, &json_args).await.stdout);
    assert_eq!(result["dropped"], json!(["REQ-002"]));
    assert_eq!(result["authored-at"], HEAD);
    let saved = saved_change(&provider.storage, 1).await;
    assert_eq!(saved["request"]["proposed"]["requirements"], json!([earlier]));
    assert_eq!(saved["request"]["base"]["requirements"], json!([order_requirement(0)]));
    assert_eq!(saved["request"]["citations"], json!([citation]));
    assert_eq!(saved["request"]["work-items"][0]["records"], json!(["REQ-001"]));
    provider.model.assert_exhausted();

    // the last edit cannot be dropped
    let mut provider = setup(&[]);
    let only = change(AUTHORED, &[order_requirement(1)], &[], &["REQ-002"]);
    save_change(&provider.storage, &only).await;
    says(&mut provider, vec![]);
    let empty = fail(&provider, &reconcile, 1, "bad_request").await;
    assert_message(&empty, "abandon");

    // ambiguous and unrelated edits never change the request
    let mut provider = setup(&[]);
    save_change(&provider.storage, &request).await;
    says(&mut provider, vec![retire("orders.export", "Withdraw REQ-002 and REQ-002/SCN-001.")]);
    let ambiguous = fail(&provider, &reconcile, 1, "proposal-unresolved").await;
    assert_message(&ambiguous, "REQ-002");
    says(&mut provider, vec![retire("orders.export-csv", "Withdraw REQ-001.")]);
    let other = fail(&provider, &reconcile, 1, "proposal-unresolved").await;
    assert_message(&other, "REQ-001");
    assert!(other["hint"].as_str().unwrap().contains("ordinary refinement"));
    assert!(provider.model.seen().is_empty(), "no judgment of unrelated edits");

    // a competing author wins the conditional update
    let mut provider = setup(&[]);
    save_change(&provider.storage, &request).await;
    says(&mut provider, vec![]);
    let mut winner = request;
    winner["work-items"][0]["title"] = json!("A competing edit");
    support::written_after_read(&provider, 1, &winner).await;
    refuse(&provider, &reconcile, 5, "change-moved").await;
    assert_eq!(saved_change(&provider.storage, 1).await["request"], winner);
    provider.model.assert_exhausted();
}

// Refining change 1, which retires CSV export: the count extends `REQ-002`
// beside the withdrawal, which stands, and `REQ-003` stays out of it. The
// run's work item and citations join the change's, and what names the
// change is kept. A retirement the change already makes matches nothing.
#[tokio::test]
async fn refine_kept() {
    // the count apart from the JSON export it extends, then the withdrawal
    // apart from the two requirements the change leaves standing
    let counted = r#"{"groups": [{"claims": [0, 1], "classes": [[0], [1]]},
        {"claims": [2], "classes": [[2]]}]}"#;
    let grouping = alone(3);
    let mut provider =
        holding(&[counted, SCENARIOS_COUNT, &grouping], CURRENT_SPEC, CURRENT_DESIGN);
    let earlier = change(HEAD, &[order_requirement(0)], &[], &["REQ-001"]);
    save_change(&provider.storage, &earlier).await;
    says(
        &mut provider,
        vec![
            requirement("orders.export-json", COUNTED),
            criterion(
                "orders.export-json.count",
                "The export reports how many orders it contains, including zero.",
            ),
        ],
    );

    let resp = cli_ok(&provider, &argv(&refining(1, COUNT))).await;

    assert_changes(&resp.stdout, "1 change: change REQ-002");
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    assert_eq!(
        request["base"]["requirements"],
        json!([order_requirement(0), order_requirement(1)])
    );
    let mut counted = order_requirement(1);
    counted["statement"] = json!(COUNTED);
    let scenario = |id: &str, name: &str, visible: &str, then: [&str; 2]| {
        json!({"id": id, "name": name, "given": ["an operator has export permission", visible],
            "when": "the operator downloads the JSON export", "then": then})
    };
    counted["scenarios"] = json!([
        order_requirement(1)["scenarios"][0],
        scenario(
            "SCN-002",
            "Count no visible orders",
            "no orders are visible to them",
            ["it contains no orders", "it reports a count of 0"]
        ),
        scenario(
            "SCN-003",
            "Count two visible orders",
            "two orders are visible to them",
            ["it contains those two orders", "it reports a count of 2"]
        ),
    ]);
    assert_eq!(
        request["proposed"],
        json!({"requirements": [counted], "decisions": [], "contracts": []})
    );
    for field in ["target", "authored-at", "title", "intent"] {
        assert_eq!(request[field], earlier[field], "{field}");
    }
    assert_eq!(
        request["work-items"],
        json!([earlier["work-items"][0],
            {"id": "item-2", "title": COUNT, "description": COUNT, "records": ["REQ-002"]}])
    );
    assert_eq!(
        request["citations"],
        json!([
            cited("REQ-002", "orders.export-json"),
            cited("REQ-002", "orders.export-json.count")
        ])
    );

    // the change already withdraws CSV
    says(&mut provider, vec![retire("orders.export-csv", "Retire CSV export.")]);
    let envelope =
        fail(&provider, &argv(&refining(1, "Retire CSV export.")), 1, "retire-unmatched").await;
    assert_message(
        &envelope,
        "`orders.export-csv` from `intent` withdraws a behaviour no requirement of the current \
         specification states",
    );
    provider.model.assert_exhausted();
}

// Refining a change whose records are all additions: undoing its one
// addition is refused, a decision and a requirement take the next
// placeholders, a criterion revises the earlier addition under its own, and
// a withdrawal naming a placeholder drops that addition, its citations and
// its place in the work items, with no turn spent, as one naming its
// subject does. A work item numbered at the largest the store allows leaves
// the run's item the first free number, naming a decision above the
// change's own.
#[tokio::test]
async fn refine_additions() {
    const XML: &str = "Add XML export, and export weekly too.";
    const ENCODE: &str = "Encode exports as UTF-8.";
    let encoded = r#"{"decisions": [{"title": "Export encoding",
        "context": "Clients decode every export the same way.", "decision": "Encode exports as UTF-8."}]}"#;
    // each claim apart from the order export's three standing requirements
    let grouping = alone(5);
    let draft = r#"{"requirements": [
        {"subject": "orders.export-schedule", "scenarios": [{"name": "Export weekly",
         "given": [], "when": "a week passes", "then": ["the operator receives that week's export"]}]},
        {"subject": "orders.export-xml", "scenarios": [{"name": "Download the XML export",
         "given": ["an operator has export permission"], "when": "the operator downloads the XML export",
         "then": ["they receive their visible orders as XML"]}]}]}"#;
    let mut provider =
        holding(&[DECISION_DECIDE, &grouping, draft, encoded], CURRENT_SPEC, CURRENT_DESIGN);
    let earlier = change(HEAD, &[], &[schedule("REQ-NEW-1")], &["REQ-NEW-1"]);
    save_change(&provider.storage, &earlier).await;

    // withdrawing the one addition undoes the change
    says(&mut provider, vec![retire("orders.export-addition", "Withdraw REQ-NEW-1.")]);
    let envelope =
        fail(&provider, &argv(&refining(1, "Withdraw REQ-NEW-1.")), 1, "bad_request").await;
    assert_message(&envelope, "the sources undo every edit the request holds");

    // a decision takes the first decision placeholder
    says(&mut provider, vec![decision(DECIDE)]);
    let resp = cli_ok(&provider, &argv(&refining(1, DECIDE))).await;
    assert_changes(&resp.stdout, "1 change: add ADR-NEW-1");
    let decided = json!({"id": "ADR-NEW-1", "title": "JSON export response",
        "context": "Clients read one body per export.",
        "decision": "Return a JSON object with an orders array.", "consequences": []});
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    assert_eq!(request["proposed"]["decisions"], json!([decided]));

    // a requirement takes the placeholder above the change's, and a
    // criterion revises the earlier addition under its own
    says(
        &mut provider,
        vec![
            requirement(
                "orders.export-xml",
                "An authorized operator can download their visible orders as XML.",
            ),
            criterion("orders.export-schedule.weekly", "The export also runs every week."),
        ],
    );
    let resp = cli_ok(&provider, &argv(&refining(1, XML))).await;
    assert_changes(&resp.stdout, "2 changes: change REQ-NEW-1, add REQ-NEW-2");
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    let requirements = &request["proposed"]["requirements"];
    assert_eq!(requirements[0]["id"], "REQ-NEW-1");
    assert_eq!(requirements[0]["scenarios"][1]["id"], "SCN-002");
    assert_eq!(requirements[1]["id"], "REQ-NEW-2");
    assert_eq!(requirements[1]["scenarios"][0]["id"], "SCN-001");
    assert_eq!(request["work-items"][2]["records"], json!(["REQ-NEW-1", "REQ-NEW-2"]));
    let revised = requirements[0].clone();

    // the change as it stands now, saved again for the subject's withdrawal,
    // and with its first work item numbered at the largest the store allows
    let by_subject = save_change(&provider.storage, &request).await;
    let mut highest = request.clone();
    highest["work-items"][0]["id"] = json!("item-18446744073709551615");
    let highest = save_change(&provider.storage, &highest).await;

    // withdrawing the XML addition drops it, its citations and its place in
    // the work items; the schedule and the decision stand
    says(&mut provider, vec![retire("orders.export-addition", "Withdraw REQ-NEW-2.")]);
    let resp = cli_ok(&provider, &argv(&refining(1, "Withdraw REQ-NEW-2."))).await;
    assert_changes(&resp.stdout, "1 change: retire REQ-NEW-2");
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    assert_eq!(
        request["proposed"],
        json!({"requirements": [revised], "decisions": [decided], "contracts": []})
    );
    let item = |id: &str, words: &str, records: Value| json!({"id": id, "title": words, "description": words, "records": records});
    assert_eq!(
        request["work-items"],
        json!([
            earlier["work-items"][0],
            item("item-2", DECIDE, json!(["ADR-NEW-1"])),
            item("item-3", XML, json!(["REQ-NEW-1"])),
        ])
    );
    assert_eq!(
        request["citations"],
        json!([
            {"record-id": "ADR-NEW-1", "source": "intent", "claim": "-", "path": "note.md#L1"},
            cited("REQ-NEW-1", "orders.export-schedule.weekly"),
        ])
    );

    // and the decision, by its placeholder
    says(&mut provider, vec![retire("orders.export-body", "Withdraw ADR-NEW-1.")]);
    let resp = cli_ok(&provider, &argv(&refining(1, "Withdraw ADR-NEW-1."))).await;
    assert_changes(&resp.stdout, "1 change: retire ADR-NEW-1");
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    assert_eq!(request["proposed"]["decisions"], json!([]));

    // withdrawing the XML addition by its subject drops it the same way
    says(&mut provider, vec![retire("orders.export-xml", "Retire XML export.")]);
    let resp = cli_ok(&provider, &argv(&refining(by_subject, "Retire XML export."))).await;
    assert_changes(&resp.stdout, "1 change: retire REQ-NEW-2");
    let request = saved_change(&provider.storage, by_subject).await["request"].clone();
    assert_eq!(
        request["proposed"],
        json!({"requirements": [revised], "decisions": [decided], "contracts": []})
    );

    // the run's item takes the first free number when the next would
    // overflow, and its decision the placeholder above the change's
    says(&mut provider, vec![decision(ENCODE)]);
    let resp = cli_ok(&provider, &argv(&refining(highest, ENCODE))).await;
    assert_changes(&resp.stdout, "1 change: add ADR-NEW-2");
    let request = saved_change(&provider.storage, highest).await["request"].clone();
    assert_eq!(request["work-items"][3], item("item-1", ENCODE, json!(["ADR-NEW-2"])));
    provider.model.assert_exhausted();
}

// A change whose one work item names only its addition, so its retirement
// of CSV export is named by none. Withdrawing the addition would leave no
// item naming any edit, so it is refused; a refinement that keeps it reports
// the operation no item names.
#[tokio::test]
async fn refine_uncovered() {
    let mut provider = holding(&[DECISION_DECIDE], CURRENT_SPEC, CURRENT_DESIGN);
    let earlier = change(HEAD, &[order_requirement(0)], &[schedule("REQ-NEW-1")], &["REQ-NEW-1"]);
    save_change(&provider.storage, &earlier).await;

    says(&mut provider, vec![retire("orders.export-addition", "Withdraw REQ-NEW-1.")]);
    let envelope =
        fail(&provider, &argv(&refining(1, "Withdraw REQ-NEW-1.")), 1, "bad_request").await;
    assert_message(
        &envelope,
        "the sources leave no work item naming `REQ-001`, so nothing was saved",
    );

    says(&mut provider, vec![decision(DECIDE)]);
    let resp = cli_ok(&provider, &argv(&refining(1, DECIDE))).await;
    assert_changes(&resp.stdout, "1 change: add ADR-NEW-1");
    assert_changes(&resp.stdout, "no work item names: 1 change: retire REQ-001");
    provider.model.assert_exhausted();
}

// Git moved since the changes were authored: `HEAD` rewords the permission
// and the JSON export. A record a refinement newly brings into a change is
// read as Git holds it now, with `authored-at` kept; an original the change
// already holds that Git has since changed refuses the run, as does an
// `authored-at` the repository lacks or the current commit does not descend
// from. A refused run saves nothing.
#[tokio::test]
async fn refine_stale() {
    const UNRELATED: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c";
    let permission = "Only an operator with export permission may download any order export.";
    let mut moved = parsed(CURRENT_SPEC);
    moved["requirements"][1]["statement"] = json!("An operator can download orders as JSON.");
    moved["requirements"][2]["statement"] = json!(permission);
    let moved = laid_out(&moved);
    let mut provider = holding(&[SCENARIOS_AUDIT], &moved, CURRENT_DESIGN);
    provider.vcs.commit_with_parents(".", &entry(AUTHORED, "the target"), &[]);
    provider.vcs.commit_with_parents(".", &entry(HEAD, "reword the exports"), &[AUTHORED]);
    provider.vcs.commit_with_parents(".", &entry(UNRELATED, "elsewhere"), &[]);
    let retiring = change(AUTHORED, &[order_requirement(0)], &[], &["REQ-001"]);
    save_change(&provider.storage, &retiring).await;

    // the permission joins the change as Git holds it now
    says(
        &mut provider,
        vec![criterion("orders.export-permission.audit", "A refused export is recorded.")],
    );
    let resp = cli_ok(&provider, &argv(&refining(1, AUDIT))).await;
    assert_changes(&resp.stdout, "1 change: change REQ-003");
    let request = saved_change(&provider.storage, 1).await["request"].clone();
    assert_eq!(request["authored-at"], AUTHORED);
    assert_eq!(request["base"]["requirements"][1]["statement"], permission, "{request}");
    assert_eq!(request["proposed"]["requirements"][0]["statement"], permission);
    provider.model.assert_exhausted();

    // authored at a commit the repository lacks, or one the current commit
    // does not descend from
    for (authored, why) in
        [("0".repeat(40), "no longer holds"), (UNRELATED.to_owned(), "does not descend from")]
    {
        let id = save_change(
            &provider.storage,
            &change(&authored, &[order_requirement(0)], &[], &["REQ-001"]),
        )
        .await;
        let envelope = fail(&provider, &argv(&refining(id, AUDIT)), 2, "revision-not-found").await;
        assert_message(&envelope, why);
        assert_message(&envelope, "abandon the request and author it again");
        let args = refining(id, AUDIT);
        let mut reconcile = argv(&args);
        reconcile.push("--reconcile");
        let refused = fail(&provider, &reconcile, 2, "revision-not-found").await;
        assert_eq!(refused, envelope);
    }

    // an original Git has since changed
    let mut counted = order_requirement(1);
    counted["statement"] = json!(COUNTED);
    let id = save_change(
        &provider.storage,
        &change(AUTHORED, &[order_requirement(1)], &[counted], &["REQ-002"]),
    )
    .await;
    let envelope = fail(&provider, &argv(&refining(id, AUDIT)), 1, "proposal-unresolved").await;
    assert_message(&envelope, "`REQ-002` changed in Git since the request was reconciled");
    provider.model.assert_exhausted();
}
