use super::*;

// The usage exit clap gives a grammar it refuses, with no envelope.
const USAGE_EXIT: u8 = 64;

// Two orders exported, as an operator writes the example in a file: laid
// out over several lines, which the change keeps as written.
const EXPORTED: &str = r#"{
      "when": {"request": {"method": "GET", "path": "/orders/export/json"}},
      "then": {"response": {"status": 200, "body": {"orderCount": 2}}}
    }"#;
// A daily export, which the change's added requirement states.
const SCHEDULED: &str = r#"{"when": {"message": {"topic": "day.passed", "payload": {}}},
      "then": {"messages": [{"topic": "export.sent", "payload": {"orders": 2}}]}}"#;

// A requirement of the order-export specification, as Git holds it.
fn standing(index: usize) -> Value {
    parsed(CURRENT_SPEC)["requirements"][index].clone()
}

// An example file of one entry for `requirement`, its example `example`.
fn entry(requirement: &str, name: &str, example: &str) -> String {
    format!(
        r#"{{"requirement": "{requirement}", "name": "{name}",
    "description": "What {name} shows.", "example": {example}}}"#
    )
}

fn listing(entries: &[String]) -> String {
    format!("[\n  {}\n]\n", entries.join(",\n  "))
}

// The contract an entry is added as.
fn added(id: &str, requirement: &str, name: &str, example: &str) -> Value {
    json!({"id": id, "name": name, "description": format!("What {name} shows."),
        "requirements": [requirement],
        "content": format!("```emery-example/1\n{example}\n```\n")})
}

// An open change that rewords the CSV export, adds a daily schedule under
// `REQ-NEW-1`, and holds a definition under `CON-NEW-1`, with a citation.
// Its highest work item names no record, which a request may hold.
fn scheduling() -> Value {
    let mut reworded = standing(0);
    reworded["statement"] = json!("Operators can download their visible orders as CSV.");
    let schedule = json!({"id": "REQ-NEW-1", "subject": "orders.export-schedule",
        "statement": "An operator can have their orders exported every day.",
        "scenarios": [{"id": "SCN-001", "name": "Export daily", "given": [],
            "when": "a day passes", "then": ["the operator receives that day's export"]}]});
    let roles = json!({"id": "CON-NEW-1", "name": "Export roles",
        "description": "The roles that hold export permission.",
        "requirements": ["REQ-003"], "content": ROLES_TABLE});
    json!({
        "target": TARGET, "authored-at": HEAD, "title": "Schedule the export",
        "intent": "Schedule the export.",
        "base": {"requirements": [standing(0)], "decisions": [], "contracts": []},
        "proposed": {"requirements": [reworded, schedule], "decisions": [],
            "contracts": [roles]},
        "work-items": [{"id": "item-1", "title": "Schedule the export",
            "description": "Schedule the export.",
            "records": ["REQ-001", "REQ-NEW-1", "CON-NEW-1"]},
            {"id": "item-3", "title": "Agree the schedule",
            "description": "Agree the schedule with operations.", "records": []}],
        "citations": [{"record-id": "REQ-NEW-1", "source": "intent",
            "claim": "orders.export-schedule", "path": null}],
    })
}

// The argv adding `files` to change `id`.
fn adding(id: u64, files: &[&str]) -> Vec<String> {
    let mut argv = vec!["emery".to_owned(), "change".to_owned(), id.to_string()];
    for file in files {
        argv.extend(["--example".to_owned(), (*file).to_owned()]);
    }
    argv.extend(["--config".to_owned(), PROJECT_CONFIG.to_owned()]);
    argv
}

// An example for a requirement Git holds and one for a requirement the
// change adds, from two files, join the change as one refinement. Neither a
// source nor the model is asked, and every earlier edit stays as saved.
#[tokio::test]
async fn example_files() {
    let provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    let earlier = scheduling();
    save_change(&provider.storage, &earlier).await;
    let orders =
        provider.write_project("orders.json", listing(&[entry("REQ-002", "Two orders", EXPORTED)]));
    let daily = provider
        .write_project("daily.json", listing(&[entry("REQ-NEW-1", "A daily export", SCHEDULED)]));

    let resp = cli_ok(&provider, &argv(&adding(1, &[&orders, &daily]))).await;

    assert_changes(&resp.stdout, "2 changes: add CON-NEW-2, add CON-NEW-3");
    let saved = saved_change(&provider.storage, 1).await;
    let mut expected = earlier;
    expected["proposed"]["contracts"].as_array_mut().expect("contracts").extend([
        added("CON-NEW-2", "REQ-002", "Two orders", EXPORTED),
        added("CON-NEW-3", "REQ-NEW-1", "A daily export", SCHEDULED),
    ]);
    expected["work-items"].as_array_mut().expect("work items").push(json!({
        "id": "item-4", "title": "example: orders.json",
        "description": "example: orders.json\n\nexample: daily.json",
        "records": ["CON-NEW-2", "CON-NEW-3"]}));
    assert_eq!(saved["request"], expected);
    assert!(provider.source.calls().is_empty(), "no source runs");
    provider.model.assert_exhausted();
}

// One file of two entries, under a config whose `[[source]]` would run on an
// ordinary refinement: each entry is added, and the source never runs.
#[tokio::test]
async fn example_entries() {
    let provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    let earlier = scheduling();
    save_change(&provider.storage, &earlier).await;
    let config = provider.write_project(
        "sourced.toml",
        format!(
            "[target]\nadapter = \"acme:builder@2.1.0\"\nrepository = \".\"\n\n\
             [[source]]\nname = \"intent\"\nadapter = \"{}\"\n\
             description = \"Count the export.\"\n",
            reference("intent")
        ),
    );
    let denied = r#"{"when": {"request": {"method": "GET", "path": "/orders/export/json"}},
      "then": {"response": {"status": 403}}}"#;
    let orders = provider.write_project(
        "orders.json",
        listing(&[
            entry("REQ-002", "Two orders", EXPORTED),
            entry("REQ-003", "An export denied", denied),
        ]),
    );

    let argv = ["emery", "change", "1", "--example", &orders, "--config", &config];
    let resp = cli_ok(&provider, &argv).await;

    assert_changes(&resp.stdout, "2 changes: add CON-NEW-2, add CON-NEW-3");
    let saved = saved_change(&provider.storage, 1).await;
    let mut expected = earlier;
    expected["proposed"]["contracts"].as_array_mut().expect("contracts").extend([
        added("CON-NEW-2", "REQ-002", "Two orders", EXPORTED),
        added("CON-NEW-3", "REQ-003", "An export denied", denied),
    ]);
    expected["work-items"].as_array_mut().expect("work items").push(json!({
        "id": "item-4", "title": "example: orders.json",
        "description": "example: orders.json", "records": ["CON-NEW-2", "CON-NEW-3"]}));
    assert_eq!(saved["request"], expected);
    assert!(provider.source.calls().is_empty(), "the configured source never runs");
    provider.model.assert_exhausted();
}

// Every entry at fault is named in one refusal, which saves nothing: a
// requirement neither Git nor the change holds, one the change retires, an
// unknown field, a malformed example and a positional array, each beside the
// others in one file, then an empty list and a file that is no list. A
// change whose original Git no longer holds is refused as well.
#[tokio::test]
async fn example_faults() {
    let provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    let mut retiring = scheduling();
    retiring["proposed"]["requirements"].as_array_mut().expect("requirements").remove(0);
    save_change(&provider.storage, &retiring).await;
    let mixed = provider.write_project(
        "mixed.json",
        listing(&[
            entry("REQ-002", "Two orders", EXPORTED),
            entry("REQ-009", "An unknown export", EXPORTED),
            entry("REQ-001", "A CSV export", EXPORTED),
            entry("REQ-002", "A repeated export", EXPORTED).replacen('{', "{\"times\": 2, ", 1),
            entry("REQ-002", "A misspelt export", &EXPORTED.replace("\"then\"", "\"than\"")),
            format!(r#"["REQ-002", "Two orders", "What two orders show.", {EXPORTED}]"#),
        ]),
    );
    let empty = provider.write_project("empty.json", "[]");
    let single = provider.write_project("single.json", entry("REQ-002", "Two orders", EXPORTED));
    let files = [mixed.as_str(), &empty, &single];

    let refusal = fail(&provider, &argv(&adding(1, &files)), 1, "proposal-unresolved").await;

    for fragment in [
        "the example files leave the change unresolved, so nothing was saved",
        "`mixed.json` entry 2 names `REQ-009`, which neither the current specification nor the change holds",
        "`mixed.json` entry 3 names `REQ-001`, which the change retires",
        "`mixed.json` entry 4 is not an example entry: unknown field `times`",
        "`mixed.json` entry 5: `CON-NEW-3` is not a recorded example: unknown field `than`",
        "`mixed.json` entry 6 is not a JSON object",
        "`empty.json` lists no example",
        "`single.json` is not a JSON array of examples",
    ] {
        assert_message(&refusal, fragment);
    }
    assert!(!refusal.to_string().contains("entry 1"), "{refusal}");
    let hint = refusal["hint"].as_str().unwrap_or_default();
    assert!(hint.contains("correct each example file entry"), "{refusal}");
    provider.model.assert_exhausted();

    // an original Git no longer holds
    let mut moved = parsed(CURRENT_SPEC);
    moved["requirements"][0]["statement"] = json!("Operators export orders as CSV.");
    let provider = holding(&[], &laid_out(&moved), CURRENT_DESIGN);
    save_change(&provider.storage, &scheduling()).await;
    let orders =
        provider.write_project("orders.json", listing(&[entry("REQ-002", "Two orders", EXPORTED)]));
    let refusal = fail(&provider, &argv(&adding(1, &[&orders])), 1, "proposal-unresolved").await;
    assert_message(&refusal, "`REQ-001` changed in Git since the request was reconciled");
}

// A closed change takes no example, and a credential in an entry is refused
// before anything is saved, named by the contract it would be.
#[tokio::test]
async fn example_guarded() {
    let provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    for _ in 0..3 {
        save_change(&provider.storage, &scheduling()).await;
    }
    let orders =
        provider.write_project("orders.json", listing(&[entry("REQ-002", "Two orders", EXPORTED)]));
    cli_ok(&provider, &["emery", "change", "1", "--abandon", "--config", PROJECT_CONFIG]).await;
    staging::complete_change(&provider.storage, 2, &"a".repeat(64), &"b".repeat(40)).await;

    for id in [1, 2] {
        fail(&provider, &argv(&adding(id, &[&orders])), 1, "change-closed").await;
    }

    let leaking = provider.write_project(
        "leaking.json",
        listing(&[entry("REQ-002", "Two orders", EXPORTED)
            .replace("What Two orders shows.", &format!("Sent with {GITHUB_TOKEN}."))]),
    );
    let refusal = fail(&provider, &argv(&adding(3, &[&leaking])), 1, "secret-detected").await;
    assert_message(&refusal, "- proposed CON-NEW-2: a GitHub token");
    assert!(!refusal.to_string().contains(GITHUB_TOKEN), "{refusal}");
    let hint = refusal["hint"].as_str().unwrap_or_default();
    assert!(hint.contains("from the sources or example files"), "{refusal}");
}

// `--example` takes a change's number alone: the grammar refuses it beside
// a source, an inline source, or another action, before anything is read.
#[tokio::test]
async fn example_grammar() {
    let provider = holding(&[], CURRENT_SPEC, CURRENT_DESIGN);
    save_change(&provider.storage, &scheduling()).await;
    let orders =
        provider.write_project("orders.json", listing(&[entry("REQ-002", "Two orders", EXPORTED)]));
    let intent = describing("intent", "Count the export.");
    // a read of the change fails, so a refusal reached after one would differ
    provider.faults.fail_read("change.1");
    let with = |extra: &[&str]| -> Vec<String> {
        ["emery", "change"]
            .iter()
            .chain(extra)
            .chain(&["--example", orders.as_str(), "--config", PROJECT_CONFIG])
            .map(|&arg| arg.to_owned())
            .collect()
    };

    for extra in [
        &["1", "-d", &intent][..],
        &["1", "--reconcile", "intent"][..],
        &["--list"][..],
        &["1", "--abandon"][..],
    ] {
        assert_eq!(cli(&provider, &argv(&with(extra))).await.exit, USAGE_EXIT, "{extra:?}");
    }
    for extra in [&[][..], &["1", "intent"][..], &["intent"][..]] {
        let refusal = fail(&provider, &argv(&with(extra)), 1, "bad_request").await;
        assert_message(&refusal, "`--example` takes the change's number alone");
    }
    let missing = ["emery", "change", "1", "--example", "absent.json", "--config", PROJECT_CONFIG];
    let refusal = fail(&provider, &missing, 1, "bad_request").await;
    assert_message(&refusal, "reading example file `absent.json`");
    assert!(provider.vcs.calls().is_empty(), "no Git is read");
    assert!(provider.source.calls().is_empty(), "no source runs");
    let reached = cli(&provider, &argv(&adding(1, &[&orders]))).await;
    assert_ne!(reached.exit, 0, "a run that reads the change meets the failed read");
}
