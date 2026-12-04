//! RFC 0001 acceptance target. Run explicitly until #425 makes it a release gate.

#![cfg(not(target_arch = "wasm32"))]

#[path = "journey/git.rs"]
mod git;
#[path = "journey/oracle.rs"]
mod oracle;
#[path = "support/real.rs"]
mod real;

use std::fs;

use emery_adapter::target::Verdict;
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
const BAD_RENAME: &str = "JSON still returns orderCount instead of exportedCount";
const HANDLER: &str = include_str!("journey/build/exports.mjs");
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

    #[expect(
        clippy::print_stderr,
        reason = "the acceptance target prints the last phase and invocation reached"
    )]
    async fn invoke(&self, step: &str, argv: &[&str], model: &ScriptedModel, exit: i32) -> Run {
        eprintln!("{step}: emery {}", argv.join(" "));
        self.repo.unchanged_checkout();
        let run = real::emery(
            real::deployment(&self.repo.project, &self.store, argv),
            &self.backends,
            model,
        )
        .await;
        self.repo.unchanged_checkout();
        assert_eq!(
            run.status.code(),
            exit,
            "{step}: emery {argv:?}\nstdout: {}\nstderr: {}",
            run.stdout,
            run.stderr
        );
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
            include_str!("journey/changes/design-turn.json"),
        ]);
        let run = self
            .invoke(
                "A1 propose",
                &["specify", "--config", ".scratch/changes/first.toml"],
                &model,
                0,
            )
            .await;
        assert_eq!(self.repo.refs(), before, "specify does not publish");
        let mut sources: Vec<_> = self
            .calls()
            .into_iter()
            .map(|call| match call {
                ScriptCall::SourceExtract { input, .. } => input.name,
                other => panic!("unexpected dispatch: {other:?}"),
            })
            .collect();
        sources.sort();
        assert_eq!(sources, ["design-note", "intent"]);
        assert!(
            run.stdout.contains(&self.repo.seed[..8]),
            "A1: specify must identify the current base commit, not stage a fresh specification.\nstdout: {}",
            run.stdout
        );
        for id in ["REQ-001", "REQ-002", "ADR-001"] {
            assert!(run.stdout.contains(id), "A1: missing {id} in summary: {}", run.stdout);
        }
        let review = self
            .invoke(
                "A2 review",
                &["show", "amendment", "--format", "json"],
                &ScriptedModel::default(),
                0,
            )
            .await;
        assert_eq!(self.repo.refs(), before);
        self.repo.review(&review.stdout);
    }

    async fn rename_proposal(&self, first: &str) {
        let before = self.repo.refs();
        self.stage(&CombinedScript {
            source: serde_json::from_value(json!({"evidence": {"intent": {"claims": [
                {"kind":"decision", "decision": RENAME}
            ]}}}))
            .expect("inline evidence"),
            ..CombinedScript::default()
        });
        let model = ScriptedModel::answering([
            r#"{"decisions":[{"id":"ADR-001","decision":"Return a JSON object with an orders array and an integer exportedCount alongside it. Set exportedCount to the number of entries in that array."}]}"#,
        ]);
        let run =
            self.invoke("C1 inline rename", &["specify", "--intent", RENAME], &model, 0).await;
        assert!(
            run.stdout.contains(&first[..8]) && run.stdout.contains("ADR-001"),
            "C1: amendment is against the first result: {}",
            run.stdout
        );
        assert_eq!(self.repo.refs(), before);
        assert!(
            matches!(self.calls().as_slice(), [ScriptCall::SourceExtract { .. }]),
            "inline intent is the only source"
        );
    }

    async fn build(&self, step: &str, handler_field: &str, test_field: &str) -> Run {
        let broken = handler_field != test_field;
        let mut script = CombinedScript::default();
        script.target.writes = [
            ("exports.mjs".to_owned(), HANDLER.replace(FIRST, handler_field)),
            ("exports.test.mjs".to_owned(), TESTS.replace(FIRST, test_field)),
        ]
        .into();
        let verdict = if broken { Verdict::failed([BAD_RENAME]) } else { Verdict::passed() };
        script.target.verdicts.push(VerdictScript::Ok(verdict));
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

// Check the CLI's directions against Git, not Git against the CLI's directions.
fn receipt(run: &Run, name: &str, base: &str, tip: &str) {
    let branch = name.strip_prefix("refs/heads/").expect("a local result branch");
    assert!(run.stdout.contains(branch), "missing {branch}: {}", run.stdout);
    let inspect = format!("diff {base} {tip}");
    assert!(
        run.stdout.lines().any(|line| line.contains("git ") && line.contains(&inspect)),
        "expected an inspection command from the actual base to the published commit: {}",
        run.stdout
    );
}

#[tokio::test]
async fn order_export() {
    let journey = Journey::new().await;
    let repo = &journey.repo;
    repo.unchanged_checkout();
    repo.service(&repo.seed, None);

    let baseline = repo.refs();
    journey.first_proposal().await;
    let run = journey.build("A3 first build", FIRST, FIRST).await;
    let (name, first) = repo.published(&baseline, &repo.seed, None);
    receipt(&run, &name, &repo.seed, &first);
    repo.result(&repo.seed, &first, FIRST, false);

    let published = repo.refs();
    journey.rename_proposal(&first).await;
    let failed = journey.build("C2 broken rename", FIRST, SECOND).await;
    assert!(
        failed.stderr.contains("error[verify-failed]") && failed.stderr.contains(BAD_RENAME),
        "C2: must be the scripted verification failure: {}",
        failed.stderr
    );
    assert_eq!(repo.refs(), published, "failed verification must not publish, even temporarily");
    let design = journey
        .invoke(
            "C2 current design",
            &["show", "design", "--format", "json"],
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

    let run = journey.build("C3 retry same proposal", SECOND, SECOND).await;
    let (_, second) = repo.published(&published, &first, Some(&name));
    receipt(&run, &name, &first, &second);
    repo.result(&first, &second, SECOND, true);

    let completed = repo.refs();
    journey.stage(&CombinedScript::default());
    journey.invoke("C6 completed rerun", &["build"], &ScriptedModel::default(), 0).await;
    assert!(journey.calls().is_empty(), "completed proposal dispatched work");
    assert_eq!(repo.refs(), completed, "completed proposal was published twice");
}
