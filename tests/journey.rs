//! Order-export acceptance target, run by `make test` and the required CI test check.

#![cfg(not(target_arch = "wasm32"))]

#[path = "journey/git.rs"]
mod git;
#[path = "journey/oracle.rs"]
mod oracle;
#[path = "support/real.rs"]
mod real;

use std::fs;

use emery_adapter::source::SourceInput;
use emery_adapter::target::{Check, Status};
use omnia_test::host::{Run, Scratch, ScriptedModel, scratch};
use serde_json::json;
use test_programs::script::ScriptCall::{TargetBuild, TargetInit, TargetVerify};
use test_programs::script::{
    CALLS_DIR, CombinedScript, FAILURES_DIR, MOUNT, STATE, ScriptCall, VERIFIES_DIR, VerdictScript,
};

use crate::git::Repo;
use crate::real::Bundle;

const RENAME: &str = "Rename the integer JSON export count from orderCount to exportedCount. Revise ADR-001; do not change the behaviour.";
const FIRST: &str = "orderCount";
const SECOND: &str = "exportedCount";
const DESIGN_DRAFT: &str = include_str!("journey/changes/design-turn.json");
const BAD_RENAME: &str = "JSON still returns orderCount instead of exportedCount";
const CSV_STILL_LIVE: &str = "GET /orders/export/csv still answers 200 with text/csv";
const HANDLER: &str = include_str!("journey/build/exports.mjs");
const HANDLER_CSV_LIVE: &str = include_str!("journey/build/exports-csv-live.mjs");
const TESTS: &str = include_str!("journey/build/exports.test.mjs");

struct Journey {
    repo: Repo,
    store: Scratch,
    backends: Bundle,
}

impl Journey {
    async fn new() -> Self {
        let repo = Repo::new();
        let backends = repo.git.backends().await;
        let store = scratch();
        for (reference, component) in [
            ("acme:intent@0.1.0", test_programs::ADAPTER_SCRIPT_SOURCE),
            ("acme:design-note@0.1.0", test_programs::ADAPTER_SCRIPT_SOURCE),
            ("acme:builder@0.1.0", test_programs::ADAPTER_SCRIPT_TARGET),
        ] {
            fs::copy(component, store.path().join(real::stored_name(reference)))
                .expect("local adapter");
        }
        Self {
            repo,
            store,
            backends,
        }
    }

    // Reset only the test doubles between invocations; staging and Git persist.
    fn stage(&self, script: &CombinedScript) {
        let root = self.repo.project.path().join(MOUNT);
        for subdir in [CALLS_DIR, FAILURES_DIR, VERIFIES_DIR] {
            let path = root.join(subdir);
            if path.exists() {
                fs::remove_dir_all(&path).expect("clear dispatch log");
            }
            fs::create_dir_all(path).expect("prepare dispatch log");
        }
        fs::write(root.join(STATE), serde_json::to_vec(script).expect("adapter script"))
            .expect("stage script");
    }

    fn calls(&self) -> Vec<ScriptCall> {
        let dir = self.repo.project.path().join(MOUNT).join(CALLS_DIR);
        let mut files = fs::read_dir(dir)
            .expect("dispatch log")
            .map(|entry| entry.expect("entry").path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
            .collect::<Vec<_>>();
        files.sort();
        files
            .iter()
            .map(|p| serde_json::from_slice(&fs::read(p).expect("dispatch")).expect("logged call"))
            .collect()
    }

    fn sources(&self) -> Vec<(String, SourceInput)> {
        let mut sources = self
            .calls()
            .into_iter()
            .map(|call| match call {
                ScriptCall::SourceExtract { id, input } => (id, input),
                other => panic!("unexpected dispatch: {other:?}"),
            })
            .collect::<Vec<_>>();
        sources.sort_by(|a, b| a.0.cmp(&b.0));
        sources
    }

    #[expect(
        clippy::print_stderr,
        reason = "the acceptance target prints the last phase and invocation reached"
    )]
    async fn attempt(&self, step: &str, argv: &[&str], model: &ScriptedModel) -> Run {
        eprintln!("{step}: emery {}", argv.join(" "));
        self.repo.unchanged_checkout();
        let run = real::emery(
            real::deployment(&self.repo.project, &self.store, argv),
            &self.backends,
            model,
        )
        .await;
        self.repo.unchanged_checkout();
        run
    }

    async fn invoke(&self, step: &str, argv: &[&str], model: &ScriptedModel, exit: i32) -> Run {
        let run = self.attempt(step, argv, model).await;
        assert_eq!(run.status.code(), exit, "{step}: emery {argv:?}\n{}", outcome(&run));
        model.assert_exhausted();
        run
    }

    // Check the sources read and the base proposed against before the exit
    // status, so a run that proposes against the wrong base reports it, not
    // a script overrun.
    async fn propose(
        &self, step: &str, argv: &[&str], model: &ScriptedModel, sources: &[(String, SourceInput)],
        base: &str,
    ) -> Run {
        let before = self.repo.refs();
        let run = self.attempt(step, argv, model).await;
        assert_eq!(self.repo.refs(), before, "{step}: specify does not publish");
        assert_eq!(
            self.sources(),
            sources,
            "{step}: each configured adapter receives the operator's selected input\n{}",
            outcome(&run)
        );
        assert!(
            self.repo.shows_commit(&run.stdout, base),
            "{step}: specify must propose against {base}, not stage a fresh specification.\n{}",
            outcome(&run)
        );
        assert_eq!(run.status.code(), 0, "{step}: emery {argv:?}\n{}", outcome(&run));
        model.assert_exhausted();
        run
    }

    async fn first_proposal(&self) {
        let before = self.repo.refs();
        self.stage(&CombinedScript {
            source: serde_json::from_str(include_str!("journey/changes/evidence.json"))
                .expect("two-source evidence"),
            ..CombinedScript::default()
        });
        let model = ScriptedModel::answering([
            include_str!("journey/changes/spec-turn.json"),
            DESIGN_DRAFT,
        ]);
        let sources = [
            (
                "acme:design-note".into(),
                SourceInput::workspace("design-note", "./.scratch/changes/note.md"),
            ),
            (
                "acme:intent".into(),
                SourceInput::value(
                    "intent",
                    "Retire CSV order export. Keep JSON export and its authorization. Show how \
                     many orders were exported.",
                ),
            ),
        ];
        let run = self
            .propose(
                "A1 propose",
                &["specify", "--config", ".scratch/changes/first.toml"],
                &model,
                &sources,
                &self.repo.seed,
            )
            .await;
        assert!(
            run.stdout.contains("\n  3 changes: retire REQ-001, change REQ-002, change ADR-001\n"),
            "A1: the summary names each operation by id: {}",
            run.stdout
        );
        let review = self
            .invoke(
                "A2 review",
                &["--format", "json", "show", "amendment"],
                &ScriptedModel::default(),
                0,
            )
            .await;
        assert_eq!(self.repo.refs(), before);
        self.repo.review(&review.stdout);
    }

    async fn rename_proposal(&self, first: &str) {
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
            .propose("C1 inline rename", &["specify", "-d", &intent], &model, &sources, first)
            .await;
        assert!(run.stdout.contains("ADR-001"), "C1: missing ADR-001 in summary: {}", run.stdout);
    }

    // A build writing `handler` and `tests`. A sound build is verified by the
    // scripted target's own passing checks; `failure` is the one failed
    // check a broken build's verification reports.
    async fn build(
        &self, step: &str, handler: String, tests: String, failure: Option<Check>,
    ) -> Run {
        let broken = failure.is_some();
        let mut script = CombinedScript::default();
        script.target.writes =
            [("exports.mjs".to_owned(), handler), ("exports.test.mjs".to_owned(), tests)].into();
        if let Some(check) = failure {
            script.target.verdicts.push(VerdictScript::FailCheck(check));
        }
        self.stage(&script);
        let run = self.invoke(step, &["build"], &ScriptedModel::default(), i32::from(broken)).await;
        let calls = self.calls();
        assert!(
            matches!(
                calls.as_slice(),
                [TargetBuild { .. }, TargetVerify { .. }]
                    | [TargetInit { .. }, TargetBuild { .. }, TargetVerify { .. }]
            ),
            "{step}: expected optional init, one build, then one verification; got {calls:?}"
        );
        run
    }
}

// The one failed check a broken build's verification reports.
fn failed(name: &str, obligation: &str, output: &str) -> Check {
    Check {
        name: name.to_owned(),
        obligation: obligation.to_owned(),
        scenario: None,
        command: "node --test".to_owned(),
        status: Status::Failed,
        output: output.to_owned(),
    }
}

#[expect(clippy::print_stderr, reason = "the acceptance target records each candidate it judged")]
fn recorded(step: &str, candidate: &str, outcomes: &str) {
    eprintln!("{step}: candidate {candidate}\n{outcomes}");
}

fn outcome(run: &Run) -> String {
    format!("exit: {:?}\nstdout: {}\nstderr: {}", run.status.code(), run.stdout, run.stderr)
}

#[tokio::test]
async fn order_export() {
    let journey = Journey::new().await;
    let repo = &journey.repo;
    repo.unchanged_checkout();
    repo.service(&repo.seed, None);

    let baseline = repo.refs();
    journey.first_proposal().await;

    // the negative control: a candidate that leaves CSV live is refused
    let live = journey
        .build(
            "A3a CSV left live",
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
    let run = journey.build("A3 first build", HANDLER.to_owned(), TESTS.to_owned(), None).await;
    let candidate = repo.candidate(&run.stdout);
    repo.result(&repo.seed, &candidate, FIRST, false);
    recorded("A3 first build", &candidate, &run.stdout);
    let (name, first) = repo.published(&baseline, &repo.seed, None);
    assert_eq!(first, candidate, "the verified candidate is what is published");
    repo.receipt(&run.stdout, &name, &repo.seed, &first);
    repo.result(&repo.seed, &first, FIRST, false);

    let published = repo.refs();
    journey.rename_proposal(&first).await;
    let broken = journey
        .build(
            "C2 broken rename",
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
        oracle::json(design.stdout.as_bytes())["document"],
        oracle::json(&repo.file(&first, "spec/design.json")),
        "current design after failed verification"
    );
    assert_eq!(repo.refs(), published);

    let run = journey
        .build(
            "C3 retry same proposal",
            HANDLER.replace(FIRST, SECOND),
            TESTS.replace(FIRST, SECOND),
            None,
        )
        .await;
    let (_, second) = repo.published(&published, &first, Some(&name));
    repo.receipt(&run.stdout, &name, &first, &second);
    repo.result(&first, &second, SECOND, true);

    let completed = repo.refs();
    journey.stage(&CombinedScript::default());
    journey.invoke("C6 completed rerun", &["build"], &ScriptedModel::default(), 0).await;
    assert!(journey.calls().is_empty(), "completed proposal dispatched work");
    assert_eq!(repo.refs(), completed, "completed proposal was published twice");
}
