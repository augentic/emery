//! Order-export acceptance target, run by `make test` and the required CI test check.

#![cfg(not(target_arch = "wasm32"))]

#[path = "support/change_host.rs"]
mod change_host;
#[path = "support/envelope.rs"]
mod envelope;
#[path = "support/faults.rs"]
#[expect(
    dead_code,
    reason = "the stored journeys interrupt one completion and inject nothing else"
)]
mod faults;
#[path = "journey/fixtures.rs"]
mod fixtures;
#[path = "journey/git.rs"]
mod git;
#[path = "support/layout.rs"]
mod layout;
#[path = "journey/milestones.rs"]
mod milestones;
#[path = "journey/oracle.rs"]
mod oracle;
#[path = "journey/orders.rs"]
mod orders;
#[path = "journey/proposal.rs"]
mod proposal;
#[path = "support/real.rs"]
#[expect(dead_code, reason = "the journeys run over the shipped toolchain host, not `real::emery`")]
mod real;
#[path = "support/shipped.rs"]
mod shipped;
#[path = "journey/stored.rs"]
mod stored;
#[path = "journey/tariff.rs"]
mod tariff;

use emery_adapter::source::SourceInput;
use emery_adapter::target::{Check, Failure};
use omnia_test::host::{Run, ScriptedModel};
use serde_json::{Value, json};
use test_programs::protocol::{DecidedSpec, Harness};
use test_programs::script::CombinedScript;
use test_programs::script::ScriptCall::{TargetBuild, TargetInit, TargetVerify};

use crate::git::Refs;
use crate::proposal::{DESIGN_DRAFT, FIRST_CONTRACTS, Journey};

const RENAME: &str = "Rename the integer JSON export count from orderCount to exportedCount. Revise ADR-001; do not change the behaviour.";
const FIRST: &str = "orderCount";
const SECOND: &str = "exportedCount";
const BAD_RENAME: &str = "JSON still returns orderCount instead of exportedCount";
const CSV_STILL_LIVE: &str = "GET /orders/export/csv still answers 200 with text/csv";
const HANDLER: &str = include_str!("journey/build/exports.mjs");
const HANDLER_CSV_LIVE: &str = include_str!("journey/build/exports-csv-live.mjs");
const HANDLER_WRONG_COUNT: &str = include_str!("journey/build/exports-wrong-count.mjs");
const HANDLER_DENIAL_OPEN: &str = include_str!("journey/build/exports-denial-open.mjs");
const TESTS: &str = include_str!("journey/build/exports.test.mjs");

// The harness each verification runs every replay through, over the
// candidate in its lend, and the command each replay's check names. The
// harness is embedded in the command's arguments, never written into the
// candidate, so the name abbreviates the two long arguments.
const REPLAY: &str = include_str!("journey/replay.mjs");
const REPLAYED: &str = "node --input-type=module --eval <embedded replay.mjs> <stimulus>";

// The ordinary obligations a build of change 1 is judged on, beside the
// replays of its three recorded examples: the retired and the kept
// requirement whole, each scenario of the changed one, and the decision.
const FIRST_ORDINARY: [(&str, Option<&str>); 6] = [
    ("REQ-001", None),
    ("REQ-002", Some("SCN-001")),
    ("REQ-002", Some("SCN-002")),
    ("REQ-002", Some("SCN-003")),
    ("ADR-001", None),
    ("REQ-003", None),
];
// The records change 1 keeps: the permission it leaves untouched.
const FIRST_KEPT: [&str; 1] = ["REQ-003"];
// The ordinary readings a build of change 2 is answered with, beside the
// replays of all three recorded examples. The assignment asks for the
// decision it revises and each requirement it keeps as a whole, since
// editing an example cites no scenario. This reading answers the JSON
// export scenario by scenario, which a whole obligation accepts, and the
// permission whole.
const RENAME_ORDINARY: [(&str, Option<&str>); 5] = [
    ("REQ-002", Some("SCN-001")),
    ("REQ-002", Some("SCN-002")),
    ("REQ-002", Some("SCN-003")),
    ("ADR-001", None),
    ("REQ-003", None),
];
// The records change 2 keeps: every requirement, neither named by an
// operation.
const RENAME_KEPT: [&str; 2] = ["REQ-002", "REQ-003"];

// A change's number, the proposal its review approved, and the records each
// build of it keeps.
type Approved<'a> = (&'a str, &'a str, &'a [&'a str]);

impl Journey {
    // Opens change 2 from the inline intent alone and reviews it; returns the
    // proposal the review shows. The intent revises the two count examples
    // with the decision, so the published specification never contradicts
    // its own decision.
    async fn rename_proposal(&self, first: &str) -> String {
        let examples = proposal::json(FIRST_CONTRACTS.as_bytes());
        let revised = |at: usize| {
            let old = &examples["contracts"][at];
            json!({"kind": "contract", "id": format!("orders.export-example-{at}"),
                "path": "intent", "synopsis": "The example under the renamed count",
                "content": old["content"].as_str().expect("content").replace(FIRST, SECOND),
                "requirements": ["orders.export-json"]})
        };
        self.stage(&CombinedScript {
            source: serde_json::from_value(json!({"evidence": {"intent": {"claims": [
                {"kind":"decision", "decision": RENAME}, revised(0), revised(1)
            ]}}}))
            .expect("inline evidence"),
            ..CombinedScript::default()
        });
        let placed = json!({"contracts": [
            {"claims": [{"claim": 0}], "id": "CON-001"},
            {"claims": [{"claim": 1}], "id": "CON-002"},
        ]});
        let model =
            ScriptedModel::answering([DESIGN_DRAFT.replace(FIRST, SECOND), placed.to_string()]);
        // only the inline intent: the first proposal's sources are not replayed
        let sources = [("acme:intent".into(), SourceInput::value("intent", RENAME))];
        let intent = format!("intent={RENAME}");
        let run = self
            .propose("C1 inline rename", &["change", "-d", &intent], &model, &sources, first)
            .await;
        assert!(run.stdout.contains("ADR-001"), "C1: missing ADR-001 in summary: {}", run.stdout);
        assert!(run.stdout.starts_with("opened change 2 "), "C1: {}", run.stdout);
        let (approved, review) = self.approve("C1 review", "2").await;
        let doc = &proposal::json(review.stdout.as_bytes())["document"];
        let listed: Vec<(&str, &str)> = doc["changes"]
            .as_array()
            .expect("the change list")
            .iter()
            .map(|change| {
                (change["operation"].as_str().unwrap_or(""), change["id"].as_str().unwrap_or(""))
            })
            .collect();
        assert_eq!(
            listed,
            [("change", "ADR-001"), ("change", "CON-001"), ("change", "CON-002")],
            "C1: the decision and the two count examples: {doc}"
        );
        assert_eq!(doc["affected"], json!(["REQ-002"]), "C1: {doc}");
        assert_eq!(
            doc["contracts"]["contracts"][2], examples["contracts"][2],
            "C1: the denial stands"
        );
        approved
    }

    // A3b: a candidate whose own tests pass but whose count is wrong is
    // refused by the replay of the two-order example alone, and publishes
    // nothing. The verification ran that replay over the candidate through
    // the confined toolchain host and observed the count of one; the zero
    // and denial replays observed as recorded. The ordinary obligations are
    // a model's scripted reading, which the verdict reports as such.
    async fn wrong_count(&self, change: Approved<'_>, baseline: &Refs) {
        let read = reading(&FIRST_ORDINARY, None);
        let wrong = self
            .build(
                "A3b wrong count",
                change,
                HANDLER_WRONG_COUNT.to_owned(),
                TESTS.to_owned(),
                &[read.clone(), read],
            )
            .await;
        let envelope = refusal(&wrong);
        let observed = r#"response body: expected {"orderCount":2,"orders":[{"id":"a"},{"id":"b"}]}, observed {"orderCount":1,"orders":[{"id":"a"},{"id":"b"}]}"#;
        assert_eq!(
            unmet(&envelope),
            [format!(
                "- `REQ-002` example `CON-001`: `Count two visible orders` failed: {observed}"
            )],
            "A3b: the observed replay must be the sole reason for the refusal"
        );
        assert_eq!(
            judged(&envelope),
            [
                ("REQ-002", Some("CON-001"), "failed", "code"),
                ("REQ-002", Some("CON-002"), "passed", "code"),
                ("REQ-003", Some("CON-003"), "passed", "code"),
                ("REQ-001", None, "passed", "model"),
                ("REQ-002", Some("SCN-001"), "passed", "model"),
                ("REQ-002", Some("SCN-002"), "passed", "model"),
                ("REQ-002", Some("SCN-003"), "passed", "model"),
                ("ADR-001", None, "passed", "model"),
                ("REQ-003", None, "passed", "model"),
            ],
            "A3b: each replay is the code's, each ordinary check the model's: {envelope}"
        );
        for check in replays(&envelope) {
            assert_eq!(check["command"], REPLAYED, "{check}");
            if check["status"] == "passed" {
                assert_eq!(check["output"], "observed as recorded", "{check}");
            }
        }
        let message = envelope["message"].as_str().expect("the refusal's message");
        let refused = self.repo.candidate(message);
        self.repo.wrong_count(&refused, FIRST);
        assert_eq!(&self.repo.refs(), baseline, "A3b: a refused candidate publishes nothing");
        recorded("A3b wrong count", &refused, message);
    }

    // C2: a candidate renaming the field in its tests alone is refused by
    // the model's scripted reading of the decision and by both revised
    // examples' replays, which observe the old field over the candidate.
    // The unchanged denial example of the kept permission is replayed too,
    // and observes as recorded.
    async fn broken_rename(&self, rename: Approved<'_>) {
        let read = reading(&RENAME_ORDINARY, Some(("ADR-001", "rename", BAD_RENAME)));
        let broken = self
            .build(
                "C2 broken rename",
                rename,
                HANDLER.to_owned(),
                TESTS.replace(FIRST, SECOND),
                &[read.clone(), read],
            )
            .await;
        let envelope = refusal(&broken);
        assert_eq!(envelope["error"], "verify-failed", "C2: {envelope}");
        assert_eq!(
            judged(&envelope),
            [
                ("REQ-002", Some("CON-001"), "failed", "code"),
                ("REQ-002", Some("CON-002"), "failed", "code"),
                ("REQ-003", Some("CON-003"), "passed", "code"),
                ("REQ-002", Some("SCN-001"), "passed", "model"),
                ("REQ-002", Some("SCN-002"), "passed", "model"),
                ("REQ-002", Some("SCN-003"), "passed", "model"),
                ("ADR-001", None, "failed", "model"),
                ("REQ-003", None, "passed", "model"),
            ],
            "C2: the model's reading of the decision, and both revised examples observed \
             under the old field: {envelope}"
        );
        let failure = format!("- `ADR-001`: `rename` failed: {BAD_RENAME}");
        assert!(unmet(&envelope).contains(&failure.as_str()), "C2: {envelope}");
        for check in replays(&envelope).filter(|check| check["obligation"] == "REQ-002") {
            let output = check["output"].as_str().unwrap_or_default();
            assert!(output.contains(&format!("observed {{\"{FIRST}\"")), "C2: {check}");
        }
    }

    // C2b: a candidate that renames the count correctly but answers a
    // caller with no permission is refused by the replay of the unchanged
    // denial example alone, decided by code, though every ordinary reading
    // passes. The change leaves the permission untouched; it is kept, so
    // its example is replayed. Nothing publishes.
    async fn denial_open(&self, rename: Approved<'_>, baseline: &Refs) {
        let read = reading(&RENAME_ORDINARY, None);
        let open = self
            .build(
                "C2b denial left open",
                rename,
                HANDLER_DENIAL_OPEN.replace(FIRST, SECOND),
                TESTS.replace(FIRST, SECOND),
                &[read.clone(), read],
            )
            .await;
        let envelope = refusal(&open);
        assert_eq!(envelope["error"], "verify-failed", "C2b: {envelope}");
        let unmet = unmet(&envelope);
        assert_eq!(unmet.len(), 1, "C2b: the denial replay is the sole reason: {envelope}");
        assert!(
            unmet[0].starts_with("- `REQ-003` example `CON-003` (kept): ")
                && unmet[0].ends_with("failed: response status: expected 403, observed 200"),
            "C2b: {envelope}"
        );
        assert_eq!(
            judged(&envelope),
            [
                ("REQ-002", Some("CON-001"), "passed", "code"),
                ("REQ-002", Some("CON-002"), "passed", "code"),
                ("REQ-003", Some("CON-003"), "failed", "code"),
                ("REQ-002", Some("SCN-001"), "passed", "model"),
                ("REQ-002", Some("SCN-002"), "passed", "model"),
                ("REQ-002", Some("SCN-003"), "passed", "model"),
                ("ADR-001", None, "passed", "model"),
                ("REQ-003", None, "passed", "model"),
            ],
            "C2b: the replay is the code's, not a model's reading: {envelope}"
        );
        let replay = &checks(&envelope)[2];
        assert_eq!(replay.get("scenario"), None, "C2b: {replay}");
        assert_eq!(replay.get("contracts"), None, "C2b: {replay}");
        assert_eq!(replay["command"], REPLAYED, "C2b: {replay}");
        let message = envelope["message"].as_str().expect("the refusal's message");
        let refused = self.repo.candidate(message);
        self.repo.denial_open(&refused, SECOND);
        assert_eq!(&self.repo.refs(), baseline, "C2b: a refused candidate publishes nothing");
        recorded("C2b denial left open", &refused, message);
    }

    // A build of change `number` at the approved `proposal`, writing
    // `handler` and `tests`, every build and verification dispatched
    // keeping `kept`, verified by the SDK-backed target: it runs
    // each replay over the candidate through the confined toolchain host,
    // and leaves the ordinary obligations to a model, which answers
    // `readings`, one per verification. A build read twice is refused, as
    // JSON, whose checks and failed indices are the last verdict's. Its
    // repair writes the same files, so the failures the repair dispatch was
    // handed, read back from the adapter's dispatch log, are exactly the
    // checks that refusal reports failed.
    async fn build(
        &self, step: &str, (number, proposal, kept): Approved<'_>, handler: String, tests: String,
        readings: &[String],
    ) -> Run {
        let refused = readings.len() > 1;
        let mut script = CombinedScript::default();
        script.target.writes =
            [("exports.mjs".to_owned(), handler), ("exports.test.mjs".to_owned(), tests)].into();
        script.target.decided = vec![replaying(); readings.len()];
        self.stage(&script);
        let mut argv = if refused { vec!["--format", "json"] } else { Vec::new() };
        argv.extend(["build", "--change", number, "--proposal", proposal]);
        let model = ScriptedModel::answering(readings.iter().map(String::as_str));
        let run = self.invoke(step, &argv, &model, i32::from(refused)).await;
        let calls = self.calls();
        let tasks = match calls.as_slice() {
            [TargetInit { .. }, after @ ..] => after,
            all => all,
        };
        for task in tasks {
            if let TargetBuild { assignment, .. } | TargetVerify { assignment, .. } = task {
                assert_eq!(assignment.keep, kept, "{step}: what each dispatch keeps");
            }
        }
        match (refused, tasks) {
            (false, [TargetBuild { failures, .. }, TargetVerify { .. }]) => {
                assert!(failures.is_empty(), "{step}: a first build is handed no failures");
            }
            (
                true,
                [
                    TargetBuild { failures: first, .. },
                    TargetVerify { .. },
                    TargetBuild { failures: repair, .. },
                    TargetVerify { .. },
                ],
            ) => {
                assert!(first.is_empty(), "{step}: a first build is handed no failures");
                let envelope = refusal(&run);
                let handed: Vec<Failure> =
                    failed(&envelope).into_iter().map(Failure::Check).collect();
                assert_eq!(
                    repair, &handed,
                    "{step}: the logged repair dispatch is handed the checks the last verdict \
                     failed: {envelope}"
                );
            }
            _ => panic!(
                "{step}: expected optional init, then one build and one verification, a failed \
                 one built and verified once more; got {calls:?}"
            ),
        }
        for turn in model.seen() {
            let brief = turn.messages.concat();
            let asked = brief
                .split_once("Each of these needs at least one check: ")
                .and_then(|(_, rest)| rest.split_once(". "))
                .map_or_else(
                    || panic!("{step}: the reading lists what it is asked: {brief}"),
                    |(listed, _)| listed,
                );
            assert!(
                !asked.contains("CON-"),
                "{step}: a model is never asked for a replay: {asked}"
            );
        }
        run
    }
}

// What the SDK-backed target's code decides at a verification: no ordinary
// obligation, and every replay run over the candidate through the harness.
fn replaying() -> DecidedSpec {
    DecidedSpec::replaying(Harness {
        program: "node".to_owned(),
        args: ["--input-type=module", "--eval", REPLAY].map(str::to_owned).into(),
    })
    .with_command(REPLAYED)
}

// A model's reading of each of `ordinary`, passing but for `failing`: the
// obligation it fails, the check's name, and its output.
fn reading(ordinary: &[(&str, Option<&str>)], failing: Option<(&str, &str, &str)>) -> String {
    let checks: Vec<Value> = ordinary
        .iter()
        .map(|&(obligation, scenario)| {
            let (name, status, output) = match failing {
                Some((failed, name, output)) if failed == obligation => (name, "failed", output),
                _ => ("read", "passed", "ok"),
            };
            let mut check = json!({"name": name, "obligation": obligation,
                "command": "node --test", "status": status, "output": output});
            if let Some(scenario) = scenario {
                check["scenario"] = scenario.into();
            }
            check
        })
        .collect();
    json!({ "checks": checks }).to_string()
}

// The JSON envelope a refused build writes.
fn refusal(run: &Run) -> Value {
    proposal::json(envelope::envelope_bytes(run.stderr.as_bytes()))
}

// Each unmet line of a refusal's message.
fn unmet(envelope: &Value) -> Vec<&str> {
    let message = envelope["message"].as_str().unwrap_or_default();
    message.lines().filter(|line| line.starts_with("- ")).collect()
}

fn checks(envelope: &Value) -> &[Value] {
    envelope["detail"]["checks"].as_array().map_or(&[], Vec::as_slice)
}

// Each check a refusal reports: the record it judges, its scenario or the
// example it replays, how it ended, and who decided it.
fn judged(envelope: &Value) -> Vec<(&str, Option<&str>, &str, &str)> {
    checks(envelope)
        .iter()
        .map(|check| {
            (
                check["obligation"].as_str().unwrap_or_default(),
                check["scenario"].as_str().or_else(|| check["example"].as_str()),
                check["status"].as_str().unwrap_or_default(),
                check["provenance"].as_str().unwrap_or_default(),
            )
        })
        .collect()
}

// The replays a refusal reports.
fn replays(envelope: &Value) -> impl Iterator<Item = &Value> {
    checks(envelope).iter().filter(|check| check.get("example").is_some())
}

// The checks a refusal reports failed.
fn failed(envelope: &Value) -> Vec<Check> {
    let indices = envelope["detail"]["failed"].as_array().expect("the failed checks");
    indices
        .iter()
        .map(|at| {
            let at = usize::try_from(at.as_u64().expect("an index")).expect("an index");
            serde_json::from_value(checks(envelope)[at].clone()).expect("a check")
        })
        .collect()
}

#[expect(clippy::print_stderr, reason = "the acceptance target records each candidate it judged")]
fn recorded(step: &str, candidate: &str, outcomes: &str) {
    eprintln!("{step}: candidate {candidate}\n{outcomes}");
}

#[tokio::test]
async fn order_export() {
    let journey = Journey::new("orders").await;
    let repo = &journey.repo;
    repo.unchanged_checkout();
    repo.service(&repo.seed, None);

    let baseline = repo.refs();
    let approved = journey.first_proposal().await;
    let first_change = ("1", approved.as_str(), FIRST_KEPT.as_slice());

    // the negative control: a candidate that leaves CSV live is refused by
    // the model's reading of the retirement alone
    let read = reading(&FIRST_ORDINARY, Some(("REQ-001", "csv retired", CSV_STILL_LIVE)));
    let live = journey
        .build(
            "A3a CSV left live",
            first_change,
            HANDLER_CSV_LIVE.to_owned(),
            TESTS.to_owned(),
            &[read.clone(), read],
        )
        .await;
    let envelope = refusal(&live);
    assert_eq!(envelope["error"], "verify-failed", "A3a: {envelope}");
    assert_eq!(
        unmet(&envelope),
        [format!("- `REQ-001`: `csv retired` failed: {CSV_STILL_LIVE}")],
        "CSV must be the sole reason for the refusal: every replay observed as recorded"
    );
    let message = envelope["message"].as_str().expect("the refusal's message");
    let refused = repo.candidate(message);
    repo.csv_live(&refused, FIRST);
    assert_eq!(repo.refs(), baseline, "a refused candidate publishes nothing");
    recorded("A3a CSV left live", &refused, message);

    journey.wrong_count(first_change, &baseline).await;

    // the positive control: the corrected candidate passes the same
    // verification, its replays observed over it as recorded, and is probed
    // before anything publishes it
    let run = journey
        .build(
            "A3 first build",
            first_change,
            HANDLER.to_owned(),
            TESTS.to_owned(),
            &[reading(&FIRST_ORDINARY, None)],
        )
        .await;
    assert!(run.stdout.contains("verified: 9 checks passed"), "A3: {}", run.stdout);
    let candidate = repo.candidate(&run.stdout);
    repo.result(&repo.seed, &candidate, FIRST, false);
    recorded("A3 first build", &candidate, &run.stdout);
    let (name, first) = repo.published(&baseline, &repo.seed, None);
    assert_eq!(first, candidate, "the verified candidate is what is published");
    repo.receipt(&run.stdout, &name, &repo.seed, &first);
    repo.result(&repo.seed, &first, FIRST, false);

    let published = repo.refs();
    let approved = journey.rename_proposal(&first).await;
    let rename = ("2", approved.as_str(), RENAME_KEPT.as_slice());
    journey.broken_rename(rename).await;
    assert_eq!(repo.refs(), published, "failed verification must not publish, even temporarily");
    journey.denial_open(rename, &published).await;
    let design = journey
        .invoke(
            "C2 current design",
            &["--format", "json", "show", "design"],
            &ScriptedModel::default(),
            0,
        )
        .await;
    assert_eq!(
        proposal::json(design.stdout.as_bytes())["document"],
        proposal::json(&repo.file(&first, "spec/design.json")),
        "current design after failed verification"
    );
    assert_eq!(repo.refs(), published);

    let run = journey
        .build(
            "C3 retry same proposal",
            rename,
            HANDLER.replace(FIRST, SECOND),
            TESTS.replace(FIRST, SECOND),
            &[reading(&RENAME_ORDINARY, None)],
        )
        .await;
    assert!(run.stdout.contains("verified: 8 checks passed"), "C3: {}", run.stdout);
    let (_, second) = repo.published(&published, &first, Some(&name));
    repo.receipt(&run.stdout, &name, &first, &second);
    repo.result(&first, &second, SECOND, true);

    // a completed change's rerun reports its delivery before any dispatch
    let completed = repo.refs();
    journey.stage(&CombinedScript::default());
    let argv = ["build", "--change", rename.0, "--proposal", rename.1];
    let rerun = journey.invoke("C6 completed rerun", &argv, &ScriptedModel::default(), 0).await;
    let opening = format!("already published change {} (proposal {})", rename.0, rename.1);
    assert!(rerun.stdout.starts_with(&opening), "C6: {}", rerun.stdout);
    assert!(rerun.stdout.contains(&second), "C6: names the delivered commit: {}", rerun.stdout);
    assert!(journey.calls().is_empty(), "completed change dispatched work");
    assert_eq!(repo.refs(), completed, "completed change was published twice");
}

// Two independent targets, each in its own repository over the local change
// store: order export, whose changes stand side by side, compete and recover
// from an interrupted completion; and a delivery tariff, whose one-row
// contract change needs every consumer checked against it.
#[tokio::test]
async fn stored_change_journey() {
    orders::journey().await;
    tariff::journey().await;
}

// One change too large to build at once, delivered in three milestones over
// the order-export seed: each opened once the one before it is published,
// each built by its own proposal, and every later build judging what the
// earlier ones delivered.
#[tokio::test]
async fn milestone_journey() {
    milestones::journey().await;
}
