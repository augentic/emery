//! The milestone journey: one change too large to build at once, delivered in three milestones, each opened only once the one before it is published.

use std::collections::BTreeMap;

use omnia_test::host::{ScriptedModel, scratch};
use serde_json::{Value, json};
use test_programs::script::CombinedScript;
use test_programs::script::ScriptCall::{TargetBuild, TargetVerify};

use crate::git::Repo;
use crate::oracle::node;
use crate::proposal::{Journey, json};
use crate::{refusal, replaying, unmet};

const TARGET: &str = "milestones";
const BRANCH: &str = "emery/milestones";
// The project file every run names: the project's target, and a plan of one
// requirement a milestone.
const PLAN: &str = ".scratch/plan.toml";
const COUNTED: &str = include_str!("milestones/exports-counted.mjs");
const LATEST: &str = include_str!("milestones/exports-latest.mjs");
const TOTAL: &str = include_str!("milestones/exports-total.mjs");
const SERVE: &str = include_str!("milestones/serve.mjs");
const COUNTED_TESTS: &str = include_str!("milestones/counted.test.mjs");
const LATEST_TESTS: &str = include_str!("milestones/latest.test.mjs");
const TOTAL_TESTS: &str = include_str!("milestones/total.test.mjs");
// The count the second milestone's broken candidate leaves out.
const COUNT: &str = ", orderCount: orders.length";
// The placeholders of what the first milestone delivers, then the second.
const FIRST_PLACEHOLDERS: [&str; 3] = ["REQ-NEW-1", "CON-NEW-1", "CON-NEW-2"];
const SECOND_PLACEHOLDERS: [&str; 1] = ["REQ-NEW-2"];

// One ordinary obligation a model's reading answers: the record, its
// scenario, and the contracts its check shows honoured.
type Obligation<'a> = (&'a str, Option<&'a str>, &'a [&'a str]);

// One check a verdict reports: the record, its scenario or the example it
// replays, the contracts it names, how it ended and who decided it.
type Judged = (String, Option<String>, Vec<String>, String, String);

// The first milestone, the export's count: its scenario against the count
// definition it adds, that definition, and, on the target's first build,
// each seed requirement by scenario and its decision.
const FIRST_ORDINARY: [Obligation<'static>; 6] = [
    ("REQ-004", Some("SCN-001"), &["CON-001"]),
    ("CON-001", None, &[]),
    ("REQ-001", Some("SCN-001"), &[]),
    ("REQ-002", Some("SCN-001"), &[]),
    ("REQ-003", Some("SCN-001"), &[]),
    ("ADR-001", None, &[]),
];
const FIRST_KEPT: [&str; 4] = ["REQ-001", "REQ-002", "REQ-003", "ADR-001"];
// The second, the latest order: its scenario, and every requirement it
// keeps as a whole, the first milestone's count among them.
const SECOND_ORDINARY: [Obligation<'static>; 5] = [
    ("REQ-005", Some("SCN-001"), &[]),
    ("REQ-001", None, &[]),
    ("REQ-002", None, &[]),
    ("REQ-003", None, &[]),
    ("REQ-004", None, &[]),
];
const SECOND_KEPT: [&str; 4] = ["REQ-001", "REQ-002", "REQ-003", "REQ-004"];
// The third, the total, which widens the count definition: its scenario
// against the definition, the definition, and, since a definition changed,
// every kept requirement by scenario, the first milestone's count against
// the definition, and the decision.
const THIRD_ORDINARY: [Obligation<'static>; 8] = [
    ("REQ-006", Some("SCN-001"), &["CON-001"]),
    ("CON-001", None, &[]),
    ("REQ-001", Some("SCN-001"), &[]),
    ("REQ-002", Some("SCN-001"), &[]),
    ("REQ-003", Some("SCN-001"), &[]),
    ("REQ-004", Some("SCN-001"), &["CON-001"]),
    ("REQ-005", Some("SCN-001"), &[]),
    ("ADR-001", None, &[]),
];
const THIRD_KEPT: [&str; 6] = ["REQ-001", "REQ-002", "REQ-003", "REQ-004", "REQ-005", "ADR-001"];

// A requirement the larger change adds under `id`, with one scenario.
fn added(id: &str, subject: &str, statement: &str, when: &str, then: &str) -> Value {
    json!({"id": id, "subject": subject, "statement": statement, "scenarios": [
        {"id": "SCN-001", "name": "Answer the operator",
            "given": ["an operator has export permission and two visible orders"],
            "when": when, "then": [then]}]})
}

// The change seeded over the order-export seed `seed`: the JSON export's
// count, the latest order and the total, each under its own stem; a count
// definition for the first and the third; and a recorded example of the
// first.
fn larger(seed: &str) -> Value {
    let example = json!({
        "given": {"records": [{"store": "orders", "key": "owner",
            "value": [{"id": "a"}, {"id": "b"}]}]},
        "when": {"request": {"method": "GET", "path": "/orders/export/json",
            "headers": {"x-test-operator": "owner"}}},
        "then": {"response": {"status": 200, "headers": {"content-type": "application/json"},
            "body": {"orders": [{"id": "a"}, {"id": "b"}], "orderCount": 2}}},
    });
    json!({
        "target": TARGET, "authored-at": seed, "title": "Report on exported orders",
        "intent": "Count what an export holds, and answer the latest order and the total.",
        "base": {"requirements": [], "decisions": [], "contracts": []},
        "proposed": {
            "requirements": [
                added("REQ-NEW-1", "count.export-json",
                    "An authorized operator's JSON export reports how many orders it holds.",
                    "the operator downloads the JSON export", "the export reports a count of 2"),
                added("REQ-NEW-2", "latest.export",
                    "An authorized operator can fetch their most recent visible order.",
                    "the operator fetches the latest order", "they receive the second order"),
                added("REQ-NEW-3", "total.export",
                    "An authorized operator can fetch how many orders they can see.",
                    "the operator fetches the total", "they receive a count of 2"),
            ],
            "decisions": [],
            "contracts": [
                {"id": "CON-NEW-1", "name": "Order count",
                    "description": "How a count of orders is written.",
                    "requirements": ["REQ-NEW-1", "REQ-NEW-3"],
                    "content": "`orderCount` is a JSON integer of zero or more.\n"},
                {"id": "CON-NEW-2", "name": "Count two visible orders",
                    "description": "An owner with two visible orders exports both and their count.",
                    "requirements": ["REQ-NEW-1"],
                    "content": format!("```emery-example/1\n{example}\n```\n")},
            ],
        },
        "work-items": [{"id": "report", "title": "Report on exported orders",
            "description": "Every record.",
            "records": ["REQ-NEW-1", "REQ-NEW-2", "REQ-NEW-3", "CON-NEW-1", "CON-NEW-2"]}],
        "citations": [],
    })
}

// `value` with each field name's hyphens as underscores, as the change host
// spells a request.
fn host_spelled(value: &Value) -> Value {
    match value {
        Value::Object(fields) => fields
            .iter()
            .map(|(name, field)| (name.replace('-', "_"), host_spelled(field)))
            .collect(),
        Value::Array(items) => items.iter().map(host_spelled).collect(),
        other => other.clone(),
    }
}

// A model's reading of each of `ordinary`, every check passing.
fn reading(ordinary: &[Obligation<'_>]) -> String {
    let checks: Vec<Value> = ordinary
        .iter()
        .map(|&(obligation, scenario, contracts)| {
            let mut check = json!({"name": "read", "obligation": obligation,
                "command": "node --test", "status": "passed", "output": "ok"});
            if let Some(scenario) = scenario {
                check["scenario"] = scenario.into();
            }
            if !contracts.is_empty() {
                check["contracts"] = json!(contracts);
            }
            check
        })
        .collect();
    json!({ "checks": checks }).to_string()
}

// Each check a verdict reports, sorted.
fn judged(checks: &Value) -> Vec<Judged> {
    let mut judged: Vec<_> = checks
        .as_array()
        .expect("the checks")
        .iter()
        .map(|check| {
            let text = |field: &str| check[field].as_str().unwrap_or_default().to_owned();
            let at = check["scenario"].as_str().or_else(|| check["example"].as_str());
            let contracts = check["contracts"].as_array().map_or_else(Vec::new, |named| {
                named.iter().filter_map(Value::as_str).map(str::to_owned).collect()
            });
            (
                text("obligation"),
                at.map(str::to_owned),
                contracts,
                text("status"),
                text("provenance"),
            )
        })
        .collect();
    judged.sort();
    judged
}

// What a passing verdict holds: each of `ordinary` read by a model, and the
// first milestone's recorded example replayed by code, sorted.
fn passing(ordinary: &[Obligation<'_>]) -> Vec<Judged> {
    let mut expected: Vec<_> = ordinary
        .iter()
        .map(|&(obligation, scenario, contracts)| {
            let contracts = contracts.iter().map(|id| (*id).to_owned()).collect();
            let scenario = scenario.map(str::to_owned);
            (obligation.to_owned(), scenario, contracts, "passed".to_owned(), "model".to_owned())
        })
        .collect();
    expected.push((
        "REQ-004".to_owned(),
        Some("CON-002".to_owned()),
        Vec::new(),
        "passed".to_owned(),
        "code".to_owned(),
    ));
    expected.sort();
    expected
}

// The documents `spec`, `design` and `contracts` hold, without their IDs: a
// requirement by its subject, a decision by its title, a contract by its
// name, naming the subjects of its requirements.
fn without_ids(spec: &Value, design: &Value, contracts: &Value) -> Value {
    let subjects: BTreeMap<&str, &str> = spec["requirements"]
        .as_array()
        .expect("requirements")
        .iter()
        .map(|r| (r["id"].as_str().expect("an id"), r["subject"].as_str().expect("a subject")))
        .collect();
    let keyed = |records: &Value, key: &str| -> BTreeMap<String, Value> {
        records
            .as_array()
            .expect("records")
            .iter()
            .map(|record| {
                let mut record = record.clone();
                record.as_object_mut().expect("a record").remove("id");
                if let Some(named) = record.get_mut("requirements") {
                    *named = named
                        .as_array()
                        .expect("requirements")
                        .iter()
                        .map(|id| json!(subjects[id.as_str().expect("an id")]))
                        .collect();
                }
                (record[key].as_str().expect("a key").to_owned(), record)
            })
            .collect()
    };
    json!({
        "requirements": keyed(&spec["requirements"], "subject"),
        "decisions": keyed(&design["decisions"], "title"),
        "contracts": keyed(&contracts["contracts"], "name"),
    })
}

impl Repo {
    // The committed tests of `commit` pass.
    fn tests_pass(&self, commit: &str) {
        let snapshot = scratch();
        for file in ["exports.mjs", "exports.test.mjs", "serve.mjs"] {
            snapshot.write(file, self.file(commit, file));
        }
        node(snapshot.path(), &["--test", "exports.test.mjs"]);
    }

    // The specification the result branch holds at `commit`, without IDs.
    fn specified(&self, commit: &str) -> Value {
        let document = |name: &str| json(&self.file(commit, &format!("spec/{name}.json")));
        without_ids(&document("spec"), &document("design"), &document("contracts"))
    }
}

impl Journey {
    // Saves `request` in the project's local change store, as a mined change
    // is saved; returns its number.
    async fn seed_change(&self, request: &Value) -> u64 {
        let typed: emery_engine::change::Request =
            serde_json::from_value(request.clone()).expect("a change request");
        typed.check().expect("a valid change request");
        let store = emery_change_local::Store::open(
            &self.backends.keyvalue,
            self.backends.blobstore.clone(),
        )
        .await
        .expect("the local change store opens");
        let saved = store
            .create(
                serde_json::from_value(host_spelled(request)).expect("a host request"),
                typed.digest().expect("a digest"),
                None,
            )
            .await
            .expect("the change is saved");
        saved.id
    }

    // `emery change <number> --milestone`, which must exit 0 and dispatch
    // nothing, as JSON.
    async fn milestone(&self, step: &str, number: &str) -> Value {
        self.read(step, &["change", number, "--milestone", "--config", PLAN]).await
    }

    // The review of change `number`, as JSON.
    async fn reviewed(&self, step: &str, number: &str) -> Value {
        self.read(step, &["show", "change", number, "--config", PLAN]).await
    }

    // The proposal the review of change `number` shows, which its build names.
    async fn approved(&self, step: &str, number: &str) -> String {
        let review = self.reviewed(step, number).await;
        review["revision"].as_str().expect("a proposal").to_owned()
    }

    // A build of change `number` at `proposal` writing `handler` and `tests`,
    // every build and verification keeping `kept`. The SDK-backed target
    // replays each recorded example over the candidate in code, and a model
    // answers `readings`, one per verification. A build read twice is
    // refused. Returns its output as JSON, or the refusal's envelope.
    async fn milestone_build(
        &self, step: &str, (number, proposal): (&str, &str), kept: &[&str], handler: &str,
        tests: &str, readings: &[String],
    ) -> Value {
        let refused = readings.len() > 1;
        let mut script = CombinedScript::default();
        script.target.writes = [
            ("exports.mjs".to_owned(), handler.to_owned()),
            ("exports.test.mjs".to_owned(), tests.to_owned()),
            ("serve.mjs".to_owned(), SERVE.to_owned()),
        ]
        .into();
        script.target.decided = vec![replaying(); readings.len()];
        self.stage(&script);
        let argv = [
            "--format",
            "json",
            "build",
            "--change",
            number,
            "--proposal",
            proposal,
            "--config",
            PLAN,
        ];
        let model = ScriptedModel::answering(readings.iter().map(String::as_str));
        let run = self.invoke(step, &argv, &model, i32::from(refused)).await;
        let calls = self.calls();
        assert_eq!(calls.len(), readings.len() * 2, "{step}: a build and a verification each");
        for call in &calls {
            if let TargetBuild { assignment, .. } | TargetVerify { assignment, .. } = call {
                assert_eq!(assignment.proposal, proposal, "{step}: the approved proposal");
                assert_eq!(assignment.keep, kept, "{step}: what each dispatch keeps");
            }
        }
        if refused { refusal(&run) } else { json(run.stdout.as_bytes()) }
    }
}

// The request of change `number`, read whole.
async fn request(journey: &Journey, step: &str, number: &str) -> Value {
    journey.read(step, &["change", number, "--config", PLAN]).await["request"].clone()
}

// No placeholder of `delivered` is named anywhere in `request`.
fn names_none_delivered(step: &str, request: &Value, delivered: &[&str]) {
    for placeholder in delivered {
        assert!(!request.to_string().contains(placeholder), "{step}: {placeholder}: {request}");
    }
}

pub async fn journey() {
    let journey = Journey::new(TARGET).await;
    let repo = &journey.repo;
    let seed = repo.seed.clone();
    repo.project.write(
        PLAN,
        format!(
            "[target]\nname = \"{TARGET}\"\nadapter = \"acme:builder@0.1.0\"\nrepository = \
             \".\"\n\n[plan]\nbudget = 1\n"
        ),
    );
    let id = journey.seed_change(&larger(&seed)).await;
    assert_eq!(id, 1);

    // U: the undivided change lists three milestones, and resolves to the
    // specification the last one must deliver
    let undivided = journey.reviewed("U review the larger change", "1").await;
    let document = &undivided["document"];
    assert_eq!(document["milestones"].as_array().map(Vec::len), Some(3), "U: {document}");
    let whole = without_ids(&document["spec"], &document["design"], &document["contracts"]);

    let (first, first_proposal) = first_milestone(&journey).await;
    let second = second_milestone(&journey, &first, &first_proposal).await;
    last_milestone(&journey, &second, &whole).await;
}

// M1: the first milestone opens once, and is built by its own proposal;
// returns the commit that published it and that proposal.
async fn first_milestone(journey: &Journey) -> (String, String) {
    let (repo, seed) = (&journey.repo, &journey.repo.seed);
    let opened = journey.milestone("M1 open the first milestone", "1").await;
    assert_eq!((&opened["change"], &opened["authored-at"]), (&json!(2), &json!(seed)), "M1");
    let again = journey.milestone("M1 open it again", "1").await;
    assert_eq!(again["outcome"], "milestone-open", "M1: {again}");
    let first_proposal = journey.approved("M1 review", "2").await;
    let before = repo.refs();
    let built = journey
        .milestone_build(
            "M1 build the first milestone",
            ("2", &first_proposal),
            &FIRST_KEPT,
            COUNTED,
            COUNTED_TESTS,
            &[reading(&FIRST_ORDINARY)],
        )
        .await;
    assert_eq!(judged(&built["checks"]), passing(&FIRST_ORDINARY), "M1: {built}");
    let (_, first) = repo.published(&before, seed, None);
    assert_eq!(built["result"], first.as_str(), "M1: {built}");
    repo.tests_pass(&first);
    (first, first_proposal)
}

// M2: an interrupted carry saves nothing and opens nothing; the same
// command then carries the larger change forward once and opens one. The
// first milestone's approval `first_proposal` is refused for it, and a
// candidate that drops the first's count is refused. Returns the commit
// that published it.
async fn second_milestone(journey: &Journey, first: &str, first_proposal: &str) -> String {
    let repo = &journey.repo;
    let read = journey.read("M2 read the larger change", &["change", "1", "--config", PLAN]).await;
    let argv = ["change", "1", "--milestone", "--config", PLAN];
    let model = ScriptedModel::default();
    journey.interrupted("M2 interrupted carry", &argv, &model, "change.1", 3).await;
    let after = journey.read("M2 read it again", &["change", "1", "--config", PLAN]).await;
    assert_eq!(after["version"], read["version"], "M2: the interrupted carry saved nothing");
    journey.idle("M2 no milestone opened", &["change", "3", "--config", PLAN], 2).await;
    assert_eq!(repo.tip(BRANCH).as_deref(), Some(first), "M2: the first is published");
    let opened = journey.milestone("M2 open the second milestone", "1").await;
    assert_eq!(
        (&opened["change"], &opened["carried"], &opened["authored-at"]),
        (&json!(3), &json!([2]), &json!(first)),
        "M2: {opened}"
    );
    let carried =
        journey.read("M2 read the carried change", &["change", "1", "--config", PLAN]).await;
    assert_ne!(carried["version"], read["version"], "M2: carried forward");
    names_none_delivered("M2 larger", &carried["request"], &FIRST_PLACEHOLDERS);
    let opened_second = request(journey, "M2 read the second", "3").await;
    names_none_delivered("M2 second", &opened_second, &FIRST_PLACEHOLDERS);

    // M2: the first milestone's approval is another proposal
    let argv = ["build", "--change", "3", "--proposal", first_proposal, "--config", PLAN];
    let stale = journey.idle("M2 another milestone's approval", &argv, 1).await;
    assert!(stale.stderr.contains("error[proposal-stale]"), "M2: {}", stale.stderr);

    // M2: a candidate whose own tests pass but which drops the first
    // milestone's count is refused by the replay of its example, kept
    let second_proposal = journey.approved("M2 review", "3").await;
    let before = repo.refs();
    let read_second = reading(&SECOND_ORDINARY);
    let refused = journey
        .milestone_build(
            "M2 build without the count",
            ("3", &second_proposal),
            &SECOND_KEPT,
            &LATEST.replace(COUNT, ""),
            LATEST_TESTS,
            &[read_second.clone(), read_second.clone()],
        )
        .await;
    assert_eq!(refused["error"], "verify-failed", "M2: {refused}");
    let unmet = unmet(&refused);
    assert_eq!(unmet.len(), 1, "M2: the kept count's replay alone: {refused}");
    assert!(unmet[0].starts_with("- `REQ-004` example `CON-002` (kept): "), "M2: {refused}");
    assert_eq!(repo.refs(), before, "M2: a refused candidate publishes nothing");
    let candidate = repo.candidate(refused["message"].as_str().expect("a message"));
    repo.tests_pass(&candidate);

    // M2: the candidate that keeps the count is published
    let built = journey
        .milestone_build(
            "M2 build the second milestone",
            ("3", &second_proposal),
            &SECOND_KEPT,
            LATEST,
            LATEST_TESTS,
            &[read_second],
        )
        .await;
    assert_eq!(judged(&built["checks"]), passing(&SECOND_ORDINARY), "M2: {built}");
    let (_, second) = repo.published(&before, first, Some(&format!("refs/heads/{BRANCH}")));
    repo.tests_pass(&second);
    second
}

// M3: what is left fits one milestone, so the larger change is its own
// last, built under its own number over `second`, widening the first's
// definition. The result branch then holds `whole`, what the undivided
// change resolved to.
async fn last_milestone(journey: &Journey, second: &str, whole: &Value) {
    let repo = &journey.repo;
    let last = journey.milestone("M3 carry the larger change forward", "1").await;
    assert_eq!(
        last,
        json!({"outcome": "milestone-last", "target": TARGET, "change": 1, "carried": [3]})
    );
    let remaining = request(journey, "M3 read the larger change", "1").await;
    names_none_delivered(
        "M3",
        &remaining,
        &[FIRST_PLACEHOLDERS.as_slice(), &SECOND_PLACEHOLDERS].concat(),
    );
    assert_eq!(remaining["base"]["contracts"][0]["requirements"], json!(["REQ-004"]), "M3");
    assert_eq!(
        remaining["proposed"]["contracts"][0]["requirements"],
        json!(["REQ-004", "REQ-NEW-3"]),
        "M3"
    );
    let third_proposal = journey.approved("M3 review", "1").await;
    let before = repo.refs();
    let built = journey
        .milestone_build(
            "M3 build the larger change",
            ("1", &third_proposal),
            &THIRD_KEPT,
            TOTAL,
            TOTAL_TESTS,
            &[reading(&THIRD_ORDINARY)],
        )
        .await;
    assert_eq!(judged(&built["checks"]), passing(&THIRD_ORDINARY), "M3: {built}");
    let (_, third) = repo.published(&before, second, Some(&format!("refs/heads/{BRANCH}")));
    repo.tests_pass(&third);
    let completed =
        journey.read("M3 read the larger change", &["change", "1", "--config", PLAN]).await;
    assert_eq!(completed["state"], "completed", "M3: {completed}");

    // what the result branch holds is what the undivided change resolved to
    assert_eq!(repo.specified(&third), *whole, "the milestones deliver the whole change");
}
