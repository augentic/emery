use super::*;
use crate::support::store::{complete_change, resave_change, save_milestone};

// The usage exit clap gives a grammar it refuses, with no envelope.
const USAGE_EXIT: u8 = 64;

// A requirement the change adds under `id`, with one scenario.
fn added(id: &str, subject: &str) -> Value {
    json!({"id": id, "subject": subject, "statement": format!("A caller can use {subject}."),
        "scenarios": [{"id": "SCN-001", "name": "Use it", "given": [],
            "when": format!("a caller uses {subject}"), "then": ["it answers"]}]})
}

fn tiers(requirements: &[&str]) -> Value {
    json!({"id": "CON-NEW-1", "name": "Tiers", "description": "Customer tiers.",
        "requirements": requirements, "content": "| gold | 10% |\n"})
}

fn zones() -> Value {
    json!({"id": "CON-NEW-2", "name": "Time zones", "description": "Stored times.",
        "requirements": [], "content": "- UTC\n"})
}

fn clock() -> Value {
    json!({"id": "ADR-NEW-1", "title": "Clock", "context": "Times are compared.",
        "decision": "Store UTC.", "consequences": []})
}

fn cited(record: &str) -> Value {
    json!({"record-id": record, "source": "intent", "claim": record, "path": null})
}

// A change over `HEAD` that `budget = 2` divides in three: two customer
// requirements, two order requirements and a health check, a decision, a
// definition naming requirements of the first and third milestones, and a
// system-wide contract.
fn grown() -> Value {
    json!({
        "target": TARGET, "authored-at": HEAD, "title": "Grow the service",
        "intent": "Add what the service lacks.",
        "base": {"requirements": [], "decisions": [], "contracts": []},
        "proposed": {
            "requirements": [
                added("REQ-NEW-1", "customers.create"),
                added("REQ-NEW-2", "customers.get"),
                added("REQ-NEW-3", "orders.create"),
                added("REQ-NEW-4", "orders.cancel"),
                added("REQ-NEW-5", "health.ready"),
            ],
            "decisions": [clock()],
            "contracts": [tiers(&["REQ-NEW-1", "REQ-NEW-5"]), zones()],
        },
        "work-items": [{"id": "grow", "title": "Grow", "description": "All of it.",
            "records": ["REQ-NEW-1", "REQ-NEW-2", "REQ-NEW-3", "REQ-NEW-4", "REQ-NEW-5",
                "ADR-NEW-1", "CON-NEW-1", "CON-NEW-2"]}],
        "citations": [cited("REQ-NEW-1"), cited("REQ-NEW-3")],
    })
}

// The request the first milestone of change 1 opens as.
fn first_milestone() -> Value {
    json!({
        "target": TARGET, "authored-at": HEAD, "title": "Grow the service: customers",
        "intent": "Add what the service lacks.",
        "base": {"requirements": [], "decisions": [], "contracts": []},
        "proposed": {
            "requirements": [
                added("REQ-NEW-1", "customers.create"),
                added("REQ-NEW-2", "customers.get"),
            ],
            "decisions": [clock()],
            "contracts": [tiers(&["REQ-NEW-1"]), zones()],
        },
        "work-items": [{"id": "item-1", "title": "Grow the service: customers",
            "description": "The first milestone of change 1.",
            "records": ["REQ-NEW-1", "REQ-NEW-2", "ADR-NEW-1", "CON-NEW-1", "CON-NEW-2"]}],
        "citations": [cited("REQ-NEW-1")],
    })
}

// The order-export target, and a project file naming it with the `[plan]`
// table `plan`.
fn planned(plan: &str) -> (Provider, String) {
    let provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    let config = plan_file(&provider, plan);
    (provider, config)
}

// A project file naming the project checkout's target and the `[plan]`
// table `plan`.
fn plan_file(provider: &Provider, plan: &str) -> String {
    provider.write_project(
        "plan.toml",
        format!("[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n\n[plan]\n{plan}"),
    )
}

// A project checkout whose `HEAD` holds `spec` and `contracts` over the
// commit `earlier()`, which holds `authored` and `authored_contracts`, each
// beside the order-export design.
fn delivered_over(
    authored: &Value, authored_contracts: &Value, spec: &Value, contracts: &Value,
) -> Provider {
    let provider = Provider::idle();
    let mut parent: Option<String> = None;
    for (commit, spec, contracts) in
        [(earlier(), authored, authored_contracts), (HEAD.to_owned(), spec, contracts)]
    {
        let documents = [laid_out(spec), laid_out(&parsed(CURRENT_DESIGN)), laid_out(contracts)];
        for (name, bytes) in
            ["spec.json", "design.json", "contracts.json"].into_iter().zip(documents)
        {
            provider.files.holds_bytes(REVISION, &format!("{SPECIFICATION}/{name}"), &bytes);
        }
        provider.files.commit(REVISION, &commit);
        let parents: Vec<&str> = parent.iter().map(String::as_str).collect();
        provider.vcs.commit_with_parents(".", &entry(&commit, "documents"), &parents);
        parent = Some(commit);
    }
    provider
}

// `emery change <id> --milestone` under `config`, as JSON.
async fn milestone(provider: &Provider, id: u64, config: &str) -> Value {
    let id = id.to_string();
    let argv = ["emery", "--format", "json", "change", &id, "--milestone", "--config", config];
    parsed(&cli_ok(provider, &argv).await.stdout)
}

// `emery change <id>` under `config`, as JSON, then as text.
async fn read(provider: &Provider, id: u64, config: &str) -> (Value, String) {
    let id = id.to_string();
    let json = ["emery", "--format", "json", "change", &id, "--config", config];
    let document = parsed(&cli_ok(provider, &json).await.stdout);
    let text = cli_ok(provider, &["emery", "change", &id, "--config", config]).await;
    (document, String::from_utf8(text.stdout).expect("UTF-8"))
}

// The first milestone opens as a new change holding exactly its records,
// under the larger change's placeholders, with no source or model turn, and
// the larger change stands as it was.
#[tokio::test]
async fn milestone_opened() {
    let (provider, config) = planned("budget = 2\n");
    let id = save_change(&provider.storage, &grown()).await;
    let before = saved_change(&provider.storage, id).await;

    let opened = milestone(&provider, id, &config).await;

    assert_eq!(
        opened,
        json!({"outcome": "opened", "change": 2, "milestone-of": 1,
            "version": opened["version"], "target": TARGET, "authored-at": HEAD,
            "changes": [{"operation": "add", "id": "REQ-NEW-1"},
                {"operation": "add", "id": "REQ-NEW-2"},
                {"operation": "add", "id": "ADR-NEW-1"},
                {"operation": "add", "id": "CON-NEW-1"},
                {"operation": "add", "id": "CON-NEW-2"}],
            "uncovered": []})
    );
    let saved = saved_change(&provider.storage, 2).await;
    assert_eq!(saved["request"], first_milestone());
    assert_eq!(saved["milestone_of"], 1, "{saved}");
    assert_eq!(saved["state"], "Open");
    assert_eq!(saved_change(&provider.storage, id).await, before, "the larger change stands");
    assert!(provider.source.calls().is_empty(), "no source runs");
    provider.model.assert_exhausted();
}

// A definition naming requirements of the first and third milestones is
// held naming only the first's, and the milestone resolves and reviews with
// its own build command.
#[tokio::test]
async fn milestone_contract_narrowed() {
    let (provider, config) = planned("budget = 2\n");
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;

    let json = ["emery", "--format", "json", "show", "change", "2", "--config", &config];
    let review = parsed(&cli_ok(&provider, &json).await.stdout);
    let text = cli_ok(&provider, &["emery", "show", "change", "2", "--config", &config]).await;

    let document = &review["document"];
    let tiers = &document["contracts"]["contracts"][0];
    assert_eq!(tiers["name"], "Tiers", "{document}");
    assert_eq!(tiers["requirements"], json!([document["numbered"]["REQ-NEW-1"]]));
    let text = String::from_utf8(text.stdout).expect("UTF-8");
    let proposal = review["revision"].as_str().expect("a proposal");
    assert!(
        text.ends_with(&format!(
            "\nBuild exactly this proposal with `emery build --change 2 --proposal {proposal} \
             --config {config}`.\n"
        )),
        "{text}"
    );
}

// While a milestone is open the run opens nothing and names it. Once it is
// abandoned the next run opens the same records again, and two open
// milestones are both named.
#[tokio::test]
async fn milestone_open_once() {
    let (provider, config) = planned("budget = 2\n");
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;

    // the open milestone is named, and nothing is saved
    let before = provider.storage.snapshot().await;
    let named = milestone(&provider, id, &config).await;
    assert_eq!(
        named,
        json!({"outcome": "milestone-open", "target": TARGET, "change": 1,
            "milestones": [{"change": 2, "state": "open"}]})
    );
    let text =
        cli_ok(&provider, &["emery", "change", "1", "--milestone", "--config", &config]).await;
    assert_eq!(
        String::from_utf8_lossy(&text.stdout),
        format!(
            "nothing saved for target {TARGET}: change 1 already has an open milestone, 2 \
             (open)\n  review it with `emery show change 2 --config {config}`\n"
        )
    );
    assert_eq!(provider.storage.snapshot().await, before);

    // abandoned, the same records open again under a new number
    cli_ok(&provider, &["emery", "change", "2", "--abandon", "--config", &config]).await;
    let reopened = milestone(&provider, id, &config).await;
    assert_eq!(reopened["change"], 3, "{reopened}");
    assert_eq!(saved_change(&provider.storage, 3).await["request"], first_milestone());

    // two open milestones of one change
    save_milestone(&provider.storage, &first_milestone(), id).await;
    let both = milestone(&provider, id, &config).await;
    assert_eq!(
        both["milestones"],
        json!([{"change": 3, "state": "open"}, {"change": 4, "state": "open"}])
    );
    assert_eq!(last_change(&provider.storage).await, 4);
    provider.model.assert_exhausted();
}

// A closed change has no milestone to open, and the grammar refuses
// `--milestone` beside another action or a source.
#[tokio::test]
async fn milestone_refused() {
    let argv = |id: u64, config: &str| {
        ["emery", "change", &id.to_string(), "--milestone", "--config", config]
            .map(str::to_owned)
            .to_vec()
    };

    // a completed or abandoned larger change
    let (provider, config) = planned("budget = 2\n");
    let completed = save_change(&provider.storage, &grown()).await;
    complete_change(&provider.storage, completed, &"a".repeat(64), HEAD).await;
    let abandoned = save_change(&provider.storage, &grown()).await;
    cli_ok(&provider, &["emery", "change", "2", "--abandon", "--config", &config]).await;
    for id in [completed, abandoned] {
        fail(&provider, &super::argv(&argv(id, &config)), 1, "change-closed").await;
    }

    // the grammar
    for argv in [
        &["emery", "change", "--milestone"][..],
        &["emery", "change", "--milestone", "--list"][..],
        &["emery", "change", "1", "--milestone", "--abandon"][..],
        &["emery", "change", "1", "--milestone", "--reconcile", "intent"][..],
        &["emery", "change", "1", "--milestone", "-d", "intent=x"][..],
        &["emery", "change", "1", "--milestone", "--example", "orders.json"][..],
    ] {
        assert_eq!(cli(&provider, argv).await.exit, USAGE_EXIT, "{argv:?}");
    }
    for argv in [
        &["emery", "change", "intent", "--milestone"][..],
        &["emery", "change", "1", "intent", "--milestone"][..],
    ] {
        let refusal = fail(&provider, argv, 1, "bad_request").await;
        assert_message(&refusal, "`--milestone` takes the change's number alone");
    }
}

// Reading a milestone names the change it was opened from, through a
// refinement, and reading that change names each milestone opened from it,
// an abandoned one included.
#[tokio::test]
async fn milestone_read() {
    let (provider, config) = planned("budget = 2\n");
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;
    cli_ok(&provider, &["emery", "change", "2", "--abandon", "--config", &config]).await;
    milestone(&provider, id, &config).await;
    let example = r#"{"when": {"request": {"method": "GET", "path": "/customers/1"}},
      "then": {"response": {"status": 200}}}"#;
    let file = provider.write_project(
        "customers.json",
        format!(
            r#"[{{"requirement": "REQ-NEW-2", "name": "A customer", "description": "One customer.",
    "example": {example}}}]"#
        ),
    );
    cli_ok(&provider, &["emery", "change", "3", "--example", &file, "--config", &config]).await;

    let (document, text) = read(&provider, 3, &config).await;
    assert_eq!(document["milestone-of"], 1, "{document}");
    assert!(document.get("milestones").is_none(), "{document}");
    assert!(
        text.starts_with(&format!(
            "change 3 (open) for target {TARGET}: Grow the service: customers\n  a milestone of \
         change 1\n"
        )),
        "{text}"
    );

    let (document, text) = read(&provider, id, &config).await;
    assert!(document.get("milestone-of").is_none(), "{document}");
    assert_eq!(
        document["milestones"],
        json!([{"change": 2, "state": "abandoned"}, {"change": 3, "state": "open"}])
    );
    assert!(text.contains("\n  milestones: 2 (abandoned), 3 (open)\n"), "{text}");
}

// A change the store cannot read whole, beside the one read, stops
// neither reading that change nor opening its milestone.
#[tokio::test]
async fn milestone_damaged_neighbour() {
    let (provider, config) = planned("budget = 2\n");
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;
    provider.storage.insert_state("change.9", b"not a digest").await;
    let unreadable = ["emery", "change", "9", "--config", &config];
    fail(&provider, &unreadable, 3, "server_error").await;

    let (document, _) = read(&provider, id, &config).await;
    assert_eq!(document["milestones"], json!([{"change": 2, "state": "open"}]));
    let named = milestone(&provider, id, &config).await;
    assert_eq!(named["outcome"], "milestone-open", "{named}");
}

// A change authored at the earlier commit that renames the CSV export
// under another stem and adds two health checks, which `budget = 1`
// divides in three: the renamed export first, as `order` names its stem.
fn renaming() -> Value {
    let original = parsed(CURRENT_SPEC)["requirements"][0].clone();
    let mut renamed = original.clone();
    renamed["subject"] = json!("exports.csv");
    json!({
        "target": TARGET, "authored-at": earlier(), "title": "Rework the service",
        "intent": "Rework the service.",
        "base": {"requirements": [original], "decisions": [], "contracts": []},
        "proposed": {"requirements": [added("REQ-NEW-1", "health.ready"),
            added("REQ-NEW-2", "health.live"), renamed], "decisions": [], "contracts": []},
        "work-items": [{"id": "rework", "title": "Rework", "description": "All of it.",
            "records": ["REQ-NEW-1", "REQ-NEW-2", "REQ-001"]}],
        "citations": [cited("REQ-001")],
    })
}

// The commit before `HEAD`, which the renaming change was authored at.
fn earlier() -> String {
    committed_as("Earlier")
}

// `HEAD` already holds the first milestone's edit, the renamed export,
// over the commit the larger change was authored at. The milestone still
// holds that edit as the larger change holds it, authored at `HEAD`, and
// its title names the stem the cut places it under, never the original
// subject's.
#[tokio::test]
async fn milestone_over_delivered_edit() {
    let larger = renaming();
    let mut delivered = parsed(CURRENT_SPEC);
    delivered["requirements"][0] = larger["proposed"]["requirements"][2].clone();
    let none = parsed(EMPTY_CONTRACTS);
    let provider = delivered_over(&parsed(CURRENT_SPEC), &none, &delivered, &none);
    let config = plan_file(&provider, "budget = 1\norder = [\"exports\"]\n");
    let id = save_change(&provider.storage, &larger).await;

    let opened = milestone(&provider, id, &config).await;

    assert_eq!(opened["authored-at"], HEAD, "{opened}");
    let saved = saved_change(&provider.storage, opened["change"].as_u64().expect("a number")).await;
    assert_eq!(
        saved["request"],
        json!({
            "target": TARGET, "authored-at": HEAD, "title": "Rework the service: exports",
            "intent": "Rework the service.",
            "base": larger["base"],
            "proposed": {"requirements": [larger["proposed"]["requirements"][2]],
                "decisions": [], "contracts": []},
            "work-items": [{"id": "item-1", "title": "Rework the service: exports",
                "description": "The first milestone of change 1.", "records": ["REQ-001"]}],
            "citations": [cited("REQ-001")],
        })
    );
}

// The export roles contract, naming `requirements`, with the definition
// `content`.
fn roles(requirements: &[&str], content: &str) -> Value {
    json!({"id": "CON-001", "name": "Export roles",
        "description": "The roles that hold export permission.",
        "requirements": requirements, "content": content})
}

// `HEAD` already holds the contract the larger change widens to both the
// CSV and the JSON export, whose rewordings fall in two milestones. The
// first milestone holds that contract whole, as Git holds it, not narrowed
// to the CSV export alone, so its review resolves.
#[tokio::test]
async fn milestone_over_delivered_contract() {
    let spec = parsed(CURRENT_SPEC);
    let reworded = |index: usize, statement: &str| {
        let mut requirement = spec["requirements"][index].clone();
        requirement["statement"] = json!(statement);
        requirement
    };
    let before = roles(&["REQ-001"], "| operator | csv |\n");
    let widened = roles(&["REQ-001", "REQ-002"], "| operator | csv, json |\n");
    let larger = json!({
        "target": TARGET, "authored-at": earlier(), "title": "Widen the roles",
        "intent": "Widen the roles.",
        "base": {"requirements": [spec["requirements"][0], spec["requirements"][1]],
            "decisions": [], "contracts": [before]},
        "proposed": {"requirements": [
                reworded(0, "Operators can download their visible orders as CSV."),
                reworded(1, "Operators can download their visible orders as JSON.")],
            "decisions": [], "contracts": [widened]},
        "work-items": [{"id": "widen", "title": "Widen", "description": "All of it.",
            "records": ["REQ-001", "REQ-002", "CON-001"]}],
        "citations": [],
    });
    let provider = delivered_over(
        &spec,
        &json!({"contracts": [before]}),
        &spec,
        &json!({"contracts": [widened]}),
    );
    let config = plan_file(&provider, "budget = 1\n");
    let id = save_change(&provider.storage, &larger).await;

    let opened = milestone(&provider, id, &config).await;

    let child = opened["change"].as_u64().expect("a number");
    let saved = saved_change(&provider.storage, child).await;
    assert_eq!(saved["request"]["base"]["contracts"], json!([before]), "{saved}");
    assert_eq!(saved["request"]["proposed"]["contracts"], json!([widened]), "{saved}");
    let child = child.to_string();
    cli_ok(&provider, &["emery", "show", "change", &child, "--config", &config]).await;
}

// A version the local store wrote before milestones, which holds no link,
// reads with none, and a refinement keeps none.
#[tokio::test]
async fn milestone_link_absent() {
    let (provider, config) = planned("budget = 2\n");
    let request = grown();
    let typed: emery_engine::change::Request =
        serde_json::from_value(request.clone()).expect("a change request");
    let mut host = json!({"id": 1, "previous": null, "state": "Open",
        "request": request, "digest": typed.digest().expect("a digest")});
    host["request"] = crate::support::store::host_spelled(&host["request"]);
    crate::support::store::seed_version(&provider.storage, 1, &host).await;

    let (document, _) = read(&provider, 1, &config).await;
    assert_eq!(document["request"], grown());
    assert!(document.get("milestone-of").is_none(), "{document}");

    let example = r#"{"when": {"request": {"method": "POST", "path": "/orders"}},
      "then": {"response": {"status": 201}}}"#;
    let file = provider.write_project(
        "orders.json",
        format!(
            r#"[{{"requirement": "REQ-NEW-3", "name": "An order", "description": "One order.",
    "example": {example}}}]"#
        ),
    );
    cli_ok(&provider, &["emery", "change", "1", "--example", &file, "--config", &config]).await;
    let refined = saved_change(&provider.storage, 1).await;
    assert!(refined["milestone_of"].is_null(), "{refined}");
    let (document, _) = read(&provider, 1, &config).await;
    assert!(document.get("milestone-of").is_none(), "{document}");
}

// --- carrying a change forward ---

// The tree a build of the project checkout's target claims.
const TREE: &str = "./.emery/vcs/worktrees/builder.1";

// The review of change `id` under `config`, as JSON.
async fn review(provider: &Provider, id: u64, config: &str) -> Value {
    let id = id.to_string();
    let argv = ["emery", "--format", "json", "show", "change", &id, "--config", config];
    parsed(&cli_ok(provider, &argv).await.stdout)
}

// Builds change `id` at the proposal its review shows, its candidate
// committed as `commit`; returns that review.
async fn built(provider: &Provider, id: u64, config: &str, commit: &str) -> Value {
    let reviewed = review(provider, id, config).await;
    let proposal = reviewed["revision"].as_str().expect("a proposal");
    provider.vcs.commits.script(TREE, Ok(Some(commit.to_owned())));
    let id = id.to_string();
    let argv = ["emery", "build", "--change", &id, "--proposal", proposal, "--config", config];
    cli_ok(provider, &argv).await;
    reviewed
}

// The export tiers once the first milestone delivers them, naming `named`.
fn tiers_held(content: &str, named: &[&str]) -> Value {
    json!({"id": "CON-001", "name": "Tiers", "description": "Customer tiers.",
        "requirements": named, "content": content})
}

// Once the result branch delivers the first milestone, the next run carries
// the larger change forward past it before it opens the second.
#[tokio::test]
async fn milestone_carried() {
    let (provider, config) = planned("budget = 2\n");
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;
    let first = committed_as("First");
    let delivered = built(&provider, 2, &config, &first).await;
    assert_eq!(
        delivered["document"]["numbered"],
        json!({"ADR-NEW-1": "ADR-002", "CON-NEW-1": "CON-001", "CON-NEW-2": "CON-002",
            "REQ-NEW-1": "REQ-004", "REQ-NEW-2": "REQ-005"})
    );

    let opened = milestone(&provider, id, &config).await;

    assert_eq!((&opened["change"], &opened["carried"]), (&json!(3), &json!([2])), "{opened}");
    let mut carried = grown();
    carried["authored-at"] = json!(first);
    carried["base"]["contracts"] = json!([tiers_held("| gold | 10% |\n", &["REQ-004"])]);
    carried["proposed"] = json!({
        "requirements": [added("REQ-NEW-3", "orders.create"), added("REQ-NEW-4", "orders.cancel"),
            added("REQ-NEW-5", "health.ready")],
        "decisions": [],
        "contracts": [tiers_held("| gold | 10% |\n", &["REQ-004", "REQ-NEW-5"])],
    });
    carried["work-items"][0]["records"] = json!(["REQ-NEW-3", "REQ-NEW-4", "REQ-NEW-5", "CON-001"]);
    carried["citations"] = json!([cited("REQ-NEW-3")]);
    assert_eq!(saved_change(&provider.storage, id).await["request"], carried);

    let next = saved_change(&provider.storage, 3).await["request"].clone();
    assert_eq!(next["authored-at"], first.as_str(), "{next}");
    assert_eq!(
        next["proposed"]["requirements"],
        json!([added("REQ-NEW-3", "orders.create"), added("REQ-NEW-4", "orders.cancel")])
    );
    for placeholder in ["REQ-NEW-1", "REQ-NEW-2", "ADR-NEW-1", "CON-NEW-1", "CON-NEW-2"] {
        assert!(!next.to_string().contains(placeholder), "{placeholder}: {next}");
    }
    review(&provider, id, &config).await;
    assert!(provider.source.calls().is_empty(), "no source runs");
    provider.model.assert_exhausted();
}

// A recorded example of `requirement` under `id`: a denied request.
fn denied(id: &str, requirement: &str) -> Value {
    let body = json!({"when": {"request": {"method": "GET", "path": "/customers/1"}},
        "then": {"response": {"status": 403}}});
    json!({"id": id, "name": format!("Example of {requirement}"),
        "description": "As the service answered it.", "requirements": [requirement],
        "content": format!("```emery-example/1\n{body}\n```\n")})
}

// A first milestone refined before its build is carried forward as it was
// delivered. Its reworded requirement and contract leave the larger change,
// the contract widened over the wording Git holds; the requirement it
// dropped stays. Its example took a placeholder the larger change holds for
// another example, which stays.
#[tokio::test]
async fn milestone_carried_refined() {
    let (provider, config) = planned("budget = 2\n");
    let mut larger = grown();
    let later = denied("CON-NEW-3", "REQ-NEW-3");
    larger["proposed"]["contracts"].as_array_mut().expect("contracts").push(later.clone());
    larger["work-items"][0]["records"].as_array_mut().expect("records").push(json!("CON-NEW-3"));
    let id = save_change(&provider.storage, &larger).await;
    milestone(&provider, id, &config).await;

    let mut refined = first_milestone();
    refined["proposed"]["requirements"][0]["scenarios"][0]["then"] = json!(["it answers at once"]);
    refined["proposed"]["requirements"].as_array_mut().expect("requirements").remove(1);
    refined["proposed"]["contracts"][0]["content"] = json!("| gold | 12% |\n");
    refined["proposed"]["contracts"]
        .as_array_mut()
        .expect("contracts")
        .push(denied("CON-NEW-3", "REQ-NEW-1"));
    refined["work-items"][0]["records"] =
        json!(["REQ-NEW-1", "ADR-NEW-1", "CON-NEW-1", "CON-NEW-2", "CON-NEW-3"]);
    resave_change(&provider.storage, 2, &refined).await;
    built(&provider, 2, &config, &committed_as("First")).await;

    let opened = milestone(&provider, id, &config).await;

    assert_eq!(opened["carried"], json!([2]), "{opened}");
    let carried = saved_change(&provider.storage, id).await["request"].clone();
    assert_eq!(
        carried["proposed"]["requirements"],
        json!([
            added("REQ-NEW-2", "customers.get"),
            added("REQ-NEW-3", "orders.create"),
            added("REQ-NEW-4", "orders.cancel"),
            added("REQ-NEW-5", "health.ready")
        ])
    );
    assert_eq!(carried["base"]["contracts"], json!([tiers_held("| gold | 12% |\n", &["REQ-004"])]));
    assert_eq!(
        carried["proposed"]["contracts"],
        json!([later, tiers_held("| gold | 12% |\n", &["REQ-004", "REQ-NEW-5"])])
    );

    // a standing edit leaves by its original, an addition the milestone
    // renamed stays, and the renamed addition's example leaves with it
    let (provider, config) = planned("budget = 2\n");
    let original = parsed(CURRENT_SPEC)["requirements"][0].clone();
    let mut reworded = original.clone();
    reworded["statement"] = json!("Operators can download their visible orders as CSV.");
    let archive = added("REQ-NEW-1", "orders.archive");
    let example = denied("CON-NEW-1", "REQ-NEW-1");
    let larger = json!({
        "target": TARGET, "authored-at": HEAD, "title": "Rework orders",
        "intent": "Rework orders and add health checks.",
        "base": {"requirements": [original], "decisions": [], "contracts": []},
        "proposed": {"requirements": [reworded, archive,
                added("REQ-NEW-2", "health.ready"), added("REQ-NEW-3", "health.live")],
            "decisions": [], "contracts": [example]},
        "work-items": [{"id": "rework", "title": "Rework", "description": "All of it.",
            "records": ["REQ-001", "REQ-NEW-1", "REQ-NEW-2", "REQ-NEW-3", "CON-NEW-1"]}],
        "citations": [],
    });
    let id = save_change(&provider.storage, &larger).await;
    milestone(&provider, id, &config).await;
    let mut refined = saved_change(&provider.storage, 2).await["request"].clone();
    for requirement in refined["proposed"]["requirements"].as_array_mut().expect("requirements") {
        if requirement["id"] == "REQ-NEW-1" {
            requirement["subject"] = json!("orders.archived");
        }
    }
    resave_change(&provider.storage, 2, &refined).await;
    built(&provider, 2, &config, &committed_as("First")).await;

    let opened = milestone(&provider, id, &config).await;

    assert_eq!(opened["carried"], json!([2]), "{opened}");
    let carried = saved_change(&provider.storage, id).await["request"].clone();
    assert_eq!(carried["base"], json!({"requirements": [], "decisions": [], "contracts": []}));
    assert_eq!(
        carried["proposed"],
        json!({"requirements": [archive, added("REQ-NEW-2", "health.ready"),
                added("REQ-NEW-3", "health.live")],
            "decisions": [], "contracts": []})
    );
    let next = saved_change(&provider.storage, 3).await["request"].clone();
    assert_eq!(next["proposed"]["requirements"], json!([archive]));

    // a definition the milestone delivered as a recorded example leaves,
    // never widened, as an example names one requirement
    let (provider, config) = planned("budget = 2\n");
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;
    let mut refined = first_milestone();
    let mut as_example = denied("CON-NEW-1", "REQ-NEW-1");
    as_example["name"] = json!("Tiers");
    refined["proposed"]["contracts"][0] = as_example;
    resave_change(&provider.storage, 2, &refined).await;
    built(&provider, 2, &config, &committed_as("First")).await;

    let opened = milestone(&provider, id, &config).await;

    assert_eq!(opened["carried"], json!([2]), "{opened}");
    let carried = saved_change(&provider.storage, id).await["request"].clone();
    assert_eq!(carried["base"]["contracts"], json!([]), "{carried}");
    assert_eq!(carried["proposed"]["contracts"], json!([]), "{carried}");
}

// A milestone divided in turn under a smaller budget, whose own first
// milestone is delivered, carries the larger change forward past that
// milestone once it is abandoned.
#[tokio::test]
async fn milestone_carried_nested() {
    let (provider, config) = planned("budget = 2\n");
    let smaller = provider.write_project(
        "smaller.toml",
        "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n\n[plan]\nbudget = 1\n",
    );
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;
    let nested = milestone(&provider, 2, &smaller).await;
    assert_eq!((&nested["change"], &nested["milestone-of"]), (&json!(3), &json!(2)));
    built(&provider, 3, &smaller, &committed_as("First")).await;
    cli_ok(&provider, &["emery", "change", "2", "--abandon", "--config", &config]).await;

    let opened = milestone(&provider, id, &config).await;

    assert_eq!((&opened["change"], &opened["carried"]), (&json!(4), &json!([3])), "{opened}");
    let carried = saved_change(&provider.storage, id).await["request"].clone();
    let ids: Vec<&Value> = carried["proposed"]["requirements"]
        .as_array()
        .expect("requirements")
        .iter()
        .map(|r| &r["id"])
        .collect();
    assert_eq!(ids, ["REQ-NEW-2", "REQ-NEW-3", "REQ-NEW-4", "REQ-NEW-5"], "{carried}");
    assert_eq!(carried["proposed"]["decisions"], json!([]), "{carried}");
    let next = saved_change(&provider.storage, 4).await["request"].clone();
    assert_eq!(next["proposed"]["requirements"], json!([added("REQ-NEW-2", "customers.get")]));

    // two milestones of an abandoned milestone, the second widening the
    // definition the first delivered, are both carried: the definition then
    // names each requirement once and stands as Git holds it
    let (provider, config) = planned("budget = 3\n");
    let smaller = provider.write_project(
        "smaller.toml",
        "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n\n[plan]\nbudget = 1\n",
    );
    let larger = json!({
        "target": TARGET, "authored-at": HEAD, "title": "Grow customers",
        "intent": "Add customers and a health check.",
        "base": {"requirements": [], "decisions": [], "contracts": []},
        "proposed": {
            "requirements": [added("REQ-NEW-1", "customers.create"),
                added("REQ-NEW-2", "customers.get"), added("REQ-NEW-3", "customers.list"),
                added("REQ-NEW-4", "health.ready")],
            "decisions": [], "contracts": [tiers(&["REQ-NEW-1", "REQ-NEW-2"])],
        },
        "work-items": [{"id": "grow", "title": "Grow", "description": "All of it.",
            "records": ["REQ-NEW-1", "REQ-NEW-2", "REQ-NEW-3", "REQ-NEW-4", "CON-NEW-1"]}],
        "citations": [],
    });
    let id = save_change(&provider.storage, &larger).await;
    milestone(&provider, id, &config).await;
    milestone(&provider, 2, &smaller).await;
    built(&provider, 3, &smaller, &committed_as("First")).await;
    let widening = milestone(&provider, 2, &smaller).await;
    assert_eq!((&widening["change"], &widening["carried"]), (&json!(4), &json!([3])));
    built(&provider, 4, &smaller, &committed_as("Second")).await;
    cli_ok(&provider, &["emery", "change", "2", "--abandon", "--config", &config]).await;

    let last = milestone(&provider, id, &config).await;

    assert_eq!(
        last,
        json!({"outcome": "milestone-last", "target": TARGET, "change": 1, "carried": [3, 4]})
    );
    let carried = saved_change(&provider.storage, id).await["request"].clone();
    assert_eq!(
        carried["proposed"],
        json!({"requirements": [added("REQ-NEW-3", "customers.list"),
                added("REQ-NEW-4", "health.ready")],
            "decisions": [], "contracts": []})
    );
    assert_eq!(carried["base"]["contracts"], json!([]), "{carried}");
}

// A completed milestone whose delivery Git cannot prove stops the run, naming
// the milestone and its commit, and nothing is saved or opened: a commit the
// result branch does not reach, and one whose receipt does not resolve to
// the proposal it names.
#[tokio::test]
async fn milestone_unproven_delivery() {
    let argv = |config: &str| {
        ["emery", "change", "1", "--milestone", "--config", config].map(str::to_owned).to_vec()
    };

    // no result branch reaches it
    let (provider, config) = planned("budget = 2\n");
    save_change(&provider.storage, &grown()).await;
    milestone(&provider, 1, &config).await;
    let proposal =
        review(&provider, 2, &config).await["revision"].as_str().expect("a proposal").to_owned();
    let lost = "e".repeat(40);
    complete_change(&provider.storage, 2, &proposal, &lost).await;
    let refusal = fail(&provider, &super::argv(&argv(&config)), 2, "revision-not-found").await;
    assert_message(
        &refusal,
        &format!("change 2 was completed as proposal `{proposal}` by commit `{lost}`"),
    );
    assert_eq!(last_change(&provider.storage).await, 2, "nothing is opened");

    // a receipt over documents that resolve to another proposal
    let (provider, config) = planned("budget = 2\n");
    save_change(&provider.storage, &grown()).await;
    milestone(&provider, 1, &config).await;
    let proposal =
        review(&provider, 2, &config).await["revision"].as_str().expect("a proposal").to_owned();
    let digest =
        saved_change(&provider.storage, 2).await["digest"].as_str().expect("a digest").to_owned();
    let forged = committed_as("Forged");
    let receipt = format!(
        "Build proposal {proposal}\n\nEmery-Proposal: {proposal}\nEmery-Store: local\n\
         Emery-Change: 2\nEmery-Request: {digest}"
    );
    provider.files.commit(REVISION, &forged);
    provider.vcs.commit_with_parents(".", &entry(&forged, &receipt), &[HEAD]);
    provider.vcs.labelleds.script(".", Ok(forged.clone()));
    complete_change(&provider.storage, 2, &proposal, &forged).await;
    let refusal = fail(&provider, &super::argv(&argv(&config)), 1, "bad_request").await;
    assert_message(&refusal, &format!("change 2 is completed by commit `{forged}`, but"));
    assert_eq!(last_change(&provider.storage).await, 2, "nothing is opened");
}

// A larger change another run writes after this run reads it is not
// overwritten, and no milestone is opened.
#[tokio::test]
async fn milestone_carried_moved() {
    let (provider, config) = planned("budget = 2\n");
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;
    built(&provider, 2, &config, &committed_as("First")).await;
    let mut winner = grown();
    winner["title"] = json!("A competing edit");
    support::written_after_read(&provider, id, &winner).await;

    let argv = ["emery", "change", "1", "--milestone", "--config", &config];
    refuse(&provider, &argv, 5, "change-moved").await;

    assert_eq!(saved_change(&provider.storage, id).await["request"], winner);
    assert_eq!(last_change(&provider.storage).await, 2, "nothing is opened");
}

// A change the plan does not divide, under no `[plan]` table or once what
// is left fits the budget, is its own last milestone: the run opens nothing
// and names its review, which ends with its build command, and its build
// completes it. A change each of whose records a milestone delivered is
// refused.
#[tokio::test]
async fn milestone_last() {
    // never divided
    let (provider, config) = planned("budget = 5\n");
    save_change(&provider.storage, &grown()).await;
    let before = provider.storage.snapshot().await;
    for config in [PROJECT_CONFIG, config.as_str()] {
        let last = milestone(&provider, 1, config).await;
        assert_eq!(
            last,
            json!({"outcome": "milestone-last", "target": TARGET, "change": 1, "carried": []})
        );
    }
    assert_eq!(provider.storage.snapshot().await, before, "nothing is saved");

    // what is left fits, once the first milestone is delivered
    let (provider, config) = planned("budget = 3\n");
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;
    built(&provider, 2, &config, &committed_as("First")).await;
    let last = milestone(&provider, id, &config).await;
    assert_eq!(
        last,
        json!({"outcome": "milestone-last", "target": TARGET, "change": 1, "carried": [2]})
    );
    let text =
        cli_ok(&provider, &["emery", "change", "1", "--milestone", "--config", &config]).await;
    assert_eq!(
        String::from_utf8_lossy(&text.stdout),
        format!(
            "nothing opened for target {TARGET}: the `[plan]` table does not divide change 1, so \
             it is its own last milestone\n  review it with `emery show change 1 --config \
             {config}`\n"
        )
    );
    let shown = cli_ok(&provider, &["emery", "show", "change", "1", "--config", &config]).await;
    let shown = String::from_utf8(shown.stdout).expect("UTF-8");
    assert!(
        shown.contains("\nBuild exactly this proposal with `emery build --change 1"),
        "{shown}"
    );
    built(&provider, id, &config, &committed_as("Last")).await;
    let completed = saved_change(&provider.storage, id).await;
    assert_eq!(completed["state"]["Completed"]["commit"], committed_as("Last"), "{completed}");

    // records a milestone left, which no work item names once it is delivered
    let (provider, config) = planned("budget = 2\n");
    let mut uncovered = grown();
    uncovered["work-items"][0]["records"] = json!(["REQ-NEW-1", "REQ-NEW-2"]);
    save_change(&provider.storage, &uncovered).await;
    milestone(&provider, 1, &config).await;
    built(&provider, 2, &config, &committed_as("First")).await;
    let argv = ["emery", "change", "1", "--milestone", "--config", &config];
    let refusal = fail(&provider, &argv, 1, "bad_request").await;
    assert_message(&refusal, "no work item of change 1 names what it still holds");
    assert_message(&refusal, "`emery change 1 --abandon`");
    assert_eq!(last_change(&provider.storage).await, 2, "nothing is opened");

    // a milestone refined to deliver every record
    let (provider, config) = planned("budget = 2\n");
    save_change(&provider.storage, &grown()).await;
    milestone(&provider, 1, &config).await;
    resave_change(&provider.storage, 2, &grown()).await;
    built(&provider, 2, &config, &committed_as("First")).await;
    let argv = ["emery", "change", "1", "--milestone", "--config", &config];
    let refusal = fail(&provider, &argv, 1, "bad_request").await;
    assert_message(&refusal, "`emery change 1 --abandon`");
    assert_eq!(last_change(&provider.storage).await, 2, "nothing is opened");
}

// Another change delivers a requirement after the first milestone. The carry
// moves the larger change's `authored-at` past it, so the run lists it
// beside the change's own additions, as reconciliation does, and leaves out
// what the milestone delivered. An addition the milestone renamed before
// its build stays in the larger change, so its delivery is listed too.
#[tokio::test]
async fn milestone_carried_beside() {
    let (provider, config) = planned("budget = 2\n");
    let id = save_change(&provider.storage, &grown()).await;
    milestone(&provider, id, &config).await;
    let mut renamed = first_milestone();
    renamed["proposed"]["requirements"][1] = added("REQ-NEW-2", "customers.find");
    resave_change(&provider.storage, 2, &renamed).await;
    let first = committed_as("First");
    built(&provider, 2, &config, &first).await;

    // the other change's delivery, over the first milestone's, once `HEAD`
    // keeps the documents it holds
    provider.files.commit(REVISION, HEAD);
    let later = committed_as("Later");
    let held = |name: &str| {
        let path = format!("{SPECIFICATION}/{name}");
        provider.files.committed_file(&first, &path).expect("the delivered document")
    };
    let mut spec = parsed(&held("spec.json"));
    spec["requirements"].as_array_mut().expect("requirements").push(added("REQ-006", "audit.log"));
    provider.files.holds_bytes(REVISION, &format!("{SPECIFICATION}/spec.json"), &laid_out(&spec));
    for name in ["design.json", "contracts.json"] {
        provider.files.holds_bytes(REVISION, &format!("{SPECIFICATION}/{name}"), &held(name));
    }
    provider.files.commit(REVISION, &later);
    provider.vcs.commit_with_parents(".", &entry(&later, "another change"), &[&first]);
    provider.vcs.labelleds.script(".", Ok(later.clone()));

    let opened = milestone(&provider, id, &config).await;

    assert_eq!(opened["carried"], json!([2]), "{opened}");
    assert_eq!(
        opened["added-in-git"],
        json!({"REQ-005": "customers.find", "REQ-006": "audit.log"}),
        "{opened}"
    );
    assert_eq!(
        opened["added-by-change"],
        json!({"REQ-NEW-2": "customers.get", "REQ-NEW-3": "orders.create",
            "REQ-NEW-4": "orders.cancel", "REQ-NEW-5": "health.ready"}),
        "{opened}"
    );
    assert_eq!(saved_change(&provider.storage, id).await["request"]["authored-at"], later);
}
