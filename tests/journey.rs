//! Order-export acceptance target, run by `make test` and the required CI test check.

#![cfg(not(target_arch = "wasm32"))]

#[path = "support/change_host.rs"]
mod change_host;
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
#[path = "journey/oracle.rs"]
mod oracle;
#[path = "journey/orders.rs"]
mod orders;
#[path = "journey/proposal.rs"]
mod proposal;
#[path = "support/real.rs"]
mod real;
#[path = "journey/stored.rs"]
mod stored;
#[path = "journey/tariff.rs"]
mod tariff;

use emery_adapter::source::SourceInput;
use emery_adapter::target::{Check, Failure, Status};
use omnia_test::host::{Run, ScriptedModel};
use serde_json::json;
use test_programs::script::ScriptCall::{TargetBuild, TargetInit, TargetVerify};
use test_programs::script::{CombinedScript, VerdictScript};

use crate::proposal::{DESIGN_DRAFT, Journey};

const RENAME: &str = "Rename the integer JSON export count from orderCount to exportedCount. Revise ADR-001; do not change the behaviour.";
const FIRST: &str = "orderCount";
const SECOND: &str = "exportedCount";
const BAD_RENAME: &str = "JSON still returns orderCount instead of exportedCount";
const CSV_STILL_LIVE: &str = "GET /orders/export/csv still answers 200 with text/csv";
const HANDLER: &str = include_str!("journey/build/exports.mjs");
const HANDLER_CSV_LIVE: &str = include_str!("journey/build/exports-csv-live.mjs");
const TESTS: &str = include_str!("journey/build/exports.test.mjs");

impl Journey {
    // Opens change 2 from the inline intent alone and reviews it; returns the
    // proposal the review shows.
    async fn rename_proposal(&self, first: &str) -> String {
        self.stage(&CombinedScript {
            source: serde_json::from_value(json!({"evidence": {"intent": {"claims": [
                {"kind":"decision", "decision": RENAME}
            ]}}}))
            .expect("inline evidence"),
            ..CombinedScript::default()
        });
        let model = ScriptedModel::answering([DESIGN_DRAFT.replace(FIRST, SECOND)]);
        // only the inline intent: the first proposal's sources are not replayed
        let sources = [("acme:intent".into(), SourceInput::value("intent", RENAME))];
        let intent = format!("intent={RENAME}");
        let run = self
            .propose("C1 inline rename", &["change", "-d", &intent], &model, &sources, first)
            .await;
        assert!(run.stdout.contains("ADR-001"), "C1: missing ADR-001 in summary: {}", run.stdout);
        assert!(run.stdout.starts_with("opened change 2 "), "C1: {}", run.stdout);
        self.approve("C1 review", "2").await.0
    }

    // A build of change `number` at the approved `proposal`, writing
    // `handler` and `tests`. A sound build is verified by the scripted
    // target's own passing checks; `failure` is the one failed check a broken
    // build's verification reports, its repair writing the same files and
    // failing the same check.
    async fn build(
        &self, step: &str, (number, proposal): (&str, &str), handler: String, tests: String,
        failure: Option<Check>,
    ) -> Run {
        let broken = failure.clone();
        let mut script = CombinedScript::default();
        script.target.writes =
            [("exports.mjs".to_owned(), handler), ("exports.test.mjs".to_owned(), tests)].into();
        if let Some(check) = failure {
            script.target.verdicts = vec![VerdictScript::FailCheck(check); 2];
        }
        self.stage(&script);
        let code = i32::from(broken.is_some());
        let argv = ["build", "--change", number, "--proposal", proposal];
        let run = self.invoke(step, &argv, &ScriptedModel::default(), code).await;
        let calls = self.calls();
        let tasks = match calls.as_slice() {
            [TargetInit { .. }, after @ ..] => after,
            all => all,
        };
        match (&broken, tasks) {
            (None, [TargetBuild { failures, .. }, TargetVerify { .. }]) => {
                assert!(failures.is_empty(), "{step}: a first build is handed no failures");
            }
            (
                Some(check),
                [
                    TargetBuild { failures: first, .. },
                    TargetVerify { .. },
                    TargetBuild { failures: repair, .. },
                    TargetVerify { .. },
                ],
            ) => {
                assert!(first.is_empty(), "{step}: a first build is handed no failures");
                assert_eq!(
                    repair.as_slice(),
                    [Failure::Check(check.clone())],
                    "{step}: the repair is handed the failed check"
                );
            }
            _ => panic!(
                "{step}: expected optional init, then one build and one verification, a failed \
                 one built and verified once more; got {calls:?}"
            ),
        }
        run
    }
}

// The one failed check a broken build's verification reports.
fn failed(name: &str, obligation: &str, output: &str) -> Check {
    Check {
        name: name.to_owned(),
        obligation: obligation.to_owned(),
        scenario: None,
        contracts: Vec::new(),
        command: "node --test".to_owned(),
        status: Status::Failed,
        output: output.to_owned(),
    }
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
    let first_change = ("1", approved.as_str());

    // the negative control: a candidate that leaves CSV live is refused
    let live = journey
        .build(
            "A3a CSV left live",
            first_change,
            HANDLER_CSV_LIVE.to_owned(),
            TESTS.to_owned(),
            Some(failed("csv retired", "REQ-001", CSV_STILL_LIVE)),
        )
        .await;
    assert!(
        live.stderr.contains("error[verify-failed]"),
        "A3a: must be the scripted verification failure: {}",
        live.stderr
    );
    let unmet: Vec<_> = live.stderr.lines().filter(|line| line.starts_with("- ")).collect();
    assert_eq!(
        unmet,
        [format!("- `REQ-001`: `csv retired` failed: {CSV_STILL_LIVE}")],
        "CSV must be the sole reason for the refusal"
    );
    let refused = repo.candidate(&live.stderr);
    repo.csv_live(&refused, FIRST);
    assert_eq!(repo.refs(), baseline, "a refused candidate publishes nothing");
    recorded("A3a CSV left live", &refused, &live.stderr);

    // the corrected candidate, probed before anything publishes it
    let run = journey
        .build("A3 first build", first_change, HANDLER.to_owned(), TESTS.to_owned(), None)
        .await;
    let candidate = repo.candidate(&run.stdout);
    repo.result(&repo.seed, &candidate, FIRST, false);
    recorded("A3 first build", &candidate, &run.stdout);
    let (name, first) = repo.published(&baseline, &repo.seed, None);
    assert_eq!(first, candidate, "the verified candidate is what is published");
    repo.receipt(&run.stdout, &name, &repo.seed, &first);
    repo.result(&repo.seed, &first, FIRST, false);

    let published = repo.refs();
    let approved = journey.rename_proposal(&first).await;
    let rename = ("2", approved.as_str());
    let broken = journey
        .build(
            "C2 broken rename",
            rename,
            HANDLER.to_owned(),
            TESTS.replace(FIRST, SECOND),
            Some(failed("rename", "ADR-001", BAD_RENAME)),
        )
        .await;
    assert!(
        broken.stderr.contains("error[verify-failed]") && broken.stderr.contains(BAD_RENAME),
        "C2: must be the scripted verification failure: {}",
        broken.stderr
    );
    assert_eq!(repo.refs(), published, "failed verification must not publish, even temporarily");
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
            None,
        )
        .await;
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
