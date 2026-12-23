//! What both stored-change journeys drive: numbered changes, their reads, and builds whose dispatch is held to its attempts.

use emery_adapter::source::{Claim, ClaimKind};
use emery_adapter::target::{Check, Provenance, Status};
use omnia_test::host::{Run, ScriptedModel};
use serde_json::{Value, json};
use test_programs::script::ScriptCall::{TargetBuild, TargetVerify};
use test_programs::script::{CombinedScript, VerdictScript};

use crate::faults::{Faults, FaultyKeyValue};
use crate::proposal::{Journey, json, outcome};
use crate::real;

// The script whose sources answer `evidence`, each source's name beside its claims.
pub fn sourcing(evidence: &[(&str, Vec<Claim>)]) -> CombinedScript {
    let evidence: serde_json::Map<String, Value> = evidence
        .iter()
        .map(|(source, claims)| ((*source).to_owned(), json!({ "claims": claims })))
        .collect();
    CombinedScript {
        source: serde_json::from_value(json!({ "evidence": evidence })).expect("source evidence"),
        ..CombinedScript::default()
    }
}

// A `contract` claim requiring `content` of the requirements the claim ids
// `covers` name.
pub fn contract(id: &str, content: &str, covers: &[&str]) -> Claim {
    Claim::new(ClaimKind::Contract)
        .with_id(id)
        .at("note.md#L1")
        .with_synopsis("The definition the client requires")
        .with_extra(Claim::CONTENT, content)
        .with_extra(Claim::REQUIREMENTS, json!(covers))
}

// The contract turn's answer: the one contract claim states the standing contract `id`.
pub fn placing(id: &str) -> String {
    json!({"contracts": [{"claims": [{"claim": 0}], "id": id}]}).to_string()
}

// A passing check of `obligation`, or of its `scenario`, naming `contracts`,
// as a model's reading of the tree.
pub fn passed(obligation: &str, scenario: Option<&str>, contracts: &[&str], output: &str) -> Check {
    Check {
        name: format!("check {obligation}"),
        obligation: obligation.to_owned(),
        scenario: scenario.map(ToOwned::to_owned),
        contracts: contracts.iter().map(|id| (*id).to_owned()).collect(),
        example: None,
        command: "node --test".to_owned(),
        status: Status::Passed,
        provenance: Provenance::Model,
        output: output.to_owned(),
    }
}

impl Journey {
    // `emery --format json <argv>` as JSON, which must exit 0 and dispatch nothing.
    pub async fn read(&self, step: &str, argv: &[&str]) -> Value {
        let mut all = vec!["--format", "json"];
        all.extend(argv);
        let run = self.idle(step, &all, 0).await;
        json(run.stdout.as_bytes())
    }

    // A run exiting `exit` that dispatches no adapter and moves no ref: no
    // source extracts and no target task runs.
    pub async fn idle(&self, step: &str, argv: &[&str], exit: i32) -> Run {
        self.stage(&CombinedScript::default());
        let refs = self.repo.refs();
        let run = self.invoke(step, argv, &ScriptedModel::default(), exit).await;
        assert!(self.calls().is_empty(), "{step}: dispatched {:?}", self.calls());
        assert_eq!(self.repo.refs(), refs, "{step}: no ref moves");
        run
    }

    // A build of change `number` at `proposal` whose target writes `writes`
    // and answers `verdicts`, one per attempt, exiting `exit`, held to
    // `dispatched`.
    pub async fn dispatch(
        &self, step: &str, (number, proposal): (&str, &str), writes: &[(&str, &str)],
        verdicts: Vec<VerdictScript>, attempts: usize, exit: i32,
    ) -> Run {
        let mut script = CombinedScript::default();
        script.target.writes =
            writes.iter().map(|(path, bytes)| ((*path).to_owned(), (*bytes).to_owned())).collect();
        script.target.verdicts = verdicts;
        self.stage(&script);
        let argv = ["build", "--change", number, "--proposal", proposal];
        let run = self.invoke(step, &argv, &ScriptedModel::default(), exit).await;
        self.dispatched(step, proposal, attempts);
        run
    }

    // The last run dispatched exactly `attempts` builds of `proposal`, each
    // verified once against what it built, the first handed no failures and
    // a repair the failures it repairs. Neither target here is new, so none
    // is initialised.
    pub fn dispatched(&self, step: &str, proposal: &str, attempts: usize) {
        let calls = self.calls();
        assert_eq!(calls.len(), attempts * 2, "{step}: {attempts} attempts: {calls:?}");
        for (attempt, pair) in calls.chunks(2).enumerate() {
            let [
                TargetBuild {
                    failures, assignment, ..
                },
                TargetVerify {
                    assignment: judged, ..
                },
            ] = pair
            else {
                panic!("{step}: a build, then its verification: {calls:?}");
            };
            assert_eq!(assignment.proposal, proposal, "{step}: the approved proposal is built");
            assert_eq!(assignment, judged, "{step}: verified against what was built");
            assert_eq!(
                failures.is_empty(),
                attempt == 0,
                "{step}: only a repair is handed failures"
            );
        }
    }

    // `argv`, run with the next conditional write of the store key `key`
    // interrupted before it reaches storage, exiting `exit`.
    #[expect(clippy::print_stderr, reason = "the acceptance target prints each invocation reached")]
    pub async fn interrupted(
        &self, step: &str, argv: &[&str], model: &ScriptedModel, key: &str, exit: i32,
    ) -> Run {
        eprintln!("{step}: emery {} (`{key}` interrupted)", argv.join(" "));
        let faults = Faults::default();
        faults.interrupt(key);
        let keyvalue = FaultyKeyValue::new(faults, self.backends.keyvalue.clone());
        self.repo.unchanged_checkout();
        let run = real::deployment(&self.repo.project, &self.store, argv)
            .captured()
            .run(self.backends.clone().keyvalue(keyvalue).model(model.clone()), real::link)
            .await
            .expect("the deployment assembles and the command runs");
        self.repo.unchanged_checkout();
        assert_eq!(run.status.code(), exit, "{step}: emery {argv:?}\n{}", outcome(&run));
        model.assert_exhausted();
        run
    }
}
