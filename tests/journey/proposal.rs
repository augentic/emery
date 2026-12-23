//! The order-export journey's project, adapter store and first change.

use std::fs;

use emery_adapter::source::SourceInput;
use emery_toolchain_host::WasiToolchain;
use omnia_test::host::{Run, Scratch, ScriptedModel, scratch};
use serde_json::{Value, json};
use test_programs::script::{
    CALLS_DIR, CombinedScript, FAILURES_DIR, MOUNT, STATE, ScriptCall, VERIFIES_DIR,
};

use crate::git::Repo;
use crate::real::{self, Bundle};
use crate::shipped::Shipped;

// The proposed specification the first proposal must stage; an oracle, never input.
pub const FIRST_SPEC: &[u8] = include_bytes!("../../design/order-export/proposed/spec.json");
pub const FIRST_DESIGN: &str = include_str!("../../design/order-export/proposed/design.json");
pub const FIRST_CONTRACTS: &str = include_str!("../../design/order-export/proposed/contracts.json");

pub const DESIGN_DRAFT: &str = include_str!("changes/design-turn.json");
const GROUPING: &str = include_str!("changes/grouping-turn.json");

pub struct Journey {
    pub repo: Repo,
    pub store: Scratch,
    pub backends: Bundle,
}

impl Journey {
    // The journey over a project whose target is named `target`, built by
    // the SDK-backed target, whose verification runs each replay over the
    // candidate through the confined toolchain host.
    pub async fn new(target: &str) -> Self {
        Self::with_builder(Repo::new(target), test_programs::ADAPTER_SDK_TARGET).await
    }

    // The journey over the seeded project `repo`, built by the scripted
    // target.
    pub async fn over(repo: Repo) -> Self {
        Self::with_builder(repo, test_programs::ADAPTER_SCRIPT_TARGET).await
    }

    // The journey over `repo` whose `acme:builder` is the component `builder`.
    async fn with_builder(repo: Repo, builder: &str) -> Self {
        let backends = repo.git.backends().await;
        let store = scratch();
        for (reference, component) in [
            ("acme:intent@0.1.0", test_programs::ADAPTER_SCRIPT_SOURCE),
            ("acme:design-note@0.1.0", test_programs::ADAPTER_SCRIPT_SOURCE),
            ("acme:builder@0.1.0", builder),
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
    pub fn stage(&self, script: &CombinedScript) {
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

    pub fn calls(&self) -> Vec<ScriptCall> {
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

    pub fn sources(&self) -> Vec<(String, SourceInput)> {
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
    pub async fn attempt(&self, step: &str, argv: &[&str], model: &ScriptedModel) -> Run {
        eprintln!("{step}: emery {}", argv.join(" "));
        self.repo.unchanged_checkout();
        let run = real::deployment(&self.repo.project, &self.store, argv)
            .captured()
            .run(Shipped(self.backends.clone().model(model.clone())), confined)
            .await
            .expect("the deployment assembles and the command runs");
        self.repo.unchanged_checkout();
        run
    }

    pub async fn invoke(&self, step: &str, argv: &[&str], model: &ScriptedModel, exit: i32) -> Run {
        let run = self.attempt(step, argv, model).await;
        assert_eq!(run.status.code(), exit, "{step}: emery {argv:?}\n{}", outcome(&run));
        model.assert_exhausted();
        run
    }

    // Check the sources read and the base proposed against before the exit
    // status, so a run that proposes against the wrong base reports it, not
    // a script overrun.
    pub async fn propose(
        &self, step: &str, argv: &[&str], model: &ScriptedModel, sources: &[(String, SourceInput)],
        base: &str,
    ) -> Run {
        let before = self.repo.refs();
        let run = self.attempt(step, argv, model).await;
        assert_eq!(self.repo.refs(), before, "{step}: change does not publish");
        assert_eq!(
            self.sources(),
            sources,
            "{step}: each configured adapter receives the operator's selected input\n{}",
            outcome(&run)
        );
        assert!(
            self.repo.shows_commit(&run.stdout, base),
            "{step}: change must author against {base}, not a fresh specification.\n{}",
            outcome(&run)
        );
        assert_eq!(run.status.code(), 0, "{step}: emery {argv:?}\n{}", outcome(&run));
        model.assert_exhausted();
        run
    }

    // The proposal the review of change `number` shows, which a build names
    // as approved, with the review's JSON output.
    pub async fn approve(&self, step: &str, number: &str) -> (String, Run) {
        let argv = ["--format", "json", "show", "change", number];
        let refs = self.repo.refs();
        let review = self.invoke(step, &argv, &ScriptedModel::default(), 0).await;
        assert_eq!(self.repo.refs(), refs, "{step}: a review moves no ref");
        let proposal = json(review.stdout.as_bytes())["revision"]
            .as_str()
            .unwrap_or_else(|| panic!("{step}: no proposal in the review: {}", review.stdout))
            .to_owned();
        (proposal, review)
    }

    // Opens change 1 from the two configured sources and reviews it; returns
    // the proposal the review shows.
    pub async fn first_proposal(&self) -> String {
        let before = self.repo.refs();
        // the design note states the recorded examples beside its decision
        let mut evidence = json(include_bytes!("changes/evidence.json"));
        let examples = json(include_bytes!("changes/examples.json"));
        evidence["evidence"]["design-note"]["claims"]
            .as_array_mut()
            .expect("the design note's claims")
            .extend(examples["claims"].as_array().expect("the examples").iter().cloned());
        self.stage(&CombinedScript {
            source: serde_json::from_value(evidence).expect("two-source evidence"),
            ..CombinedScript::default()
        });
        let model = ScriptedModel::answering([
            GROUPING,
            include_str!("changes/spec-turn.json"),
            DESIGN_DRAFT,
            include_str!("changes/contract-turn.json"),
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
                &["change", "--config", ".scratch/changes/first.toml"],
                &model,
                &sources,
                &self.repo.seed,
            )
            .await;
        assert!(
            run.stdout.contains(
                "\n  6 changes: retire REQ-001, change REQ-002, change ADR-001, add CON-NEW-1, add \
                 CON-NEW-2, add CON-NEW-3\n"
            ),
            "A1: the summary names each operation by id: {}",
            run.stdout
        );
        assert!(run.stdout.starts_with("opened change 1 "), "A1: {}", run.stdout);
        let (proposal, review) = self.approve("A2 review", "1").await;
        assert_eq!(self.repo.refs(), before);
        self.repo.review(&review.stdout);
        proposal
    }
}

// The hosts `real::link` links, and the shipped toolchain host, which runs
// a target adapter's programs in its lend inside the kernel sandbox.
fn confined(deployment: &mut omnia::Deployment<Shipped<Bundle>>) -> anyhow::Result<()> {
    real::link(deployment)?;
    deployment.host::<WasiToolchain>()?;
    Ok(())
}

pub fn outcome(run: &Run) -> String {
    format!("exit: {:?}\nstdout: {}\nstderr: {}", run.status.code(), run.stdout, run.stderr)
}

pub fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("valid JSON")
}

fn by_id<'a>(records: &'a Value, id: &str) -> Option<&'a Value> {
    records.as_array().expect("document records").iter().find(|record| record["id"] == id)
}

impl Repo {
    // The review lists exactly what the first proposal changes in the seed,
    // each record whole as each side holds it, and carries the complete
    // proposed specification. The fixture's proposed documents are the
    // oracle, never input.
    pub fn review(&self, output: &str) {
        let doc = &json(output.as_bytes())["document"];
        assert_eq!(doc["base"], self.seed.as_str(), "review of the seed commit");
        let seed_spec = json(&self.file(&self.seed, "spec/spec.json"));
        let seed_design = json(&self.file(&self.seed, "spec/design.json"));
        let (spec, design) = (json(FIRST_SPEC), json(FIRST_DESIGN.as_bytes()));
        let contracts = json(FIRST_CONTRACTS.as_bytes());
        let record = |document: &Value, key: &str, id: &str| {
            by_id(&document[key], id).cloned().unwrap_or_else(|| panic!("no {id} in {document}"))
        };

        let changes = doc["changes"].as_array().expect("the change list");
        let listed: Vec<(&str, &str)> = changes
            .iter()
            .map(|change| {
                (change["operation"].as_str().unwrap_or(""), change["id"].as_str().unwrap_or(""))
            })
            .collect();
        assert_eq!(
            listed,
            [
                ("retire", "REQ-001"),
                ("change", "REQ-002"),
                ("change", "ADR-001"),
                ("add", "CON-001"),
                ("add", "CON-002"),
                ("add", "CON-003"),
            ],
            "the three edits, then the three recorded examples; REQ-003 among none: {doc}"
        );

        // the retired download, which the proposal no longer states
        let csv = &changes[0];
        assert_eq!(csv["old"], record(&seed_spec, "requirements", "REQ-001"));
        assert!(csv.get("new").is_none(), "{csv}");
        assert_eq!(
            csv["old"]["scenarios"][0]["then"],
            json!(["they receive their visible orders as CSV"])
        );

        // the JSON behaviour before and after, its count for two orders and for none
        let export = &changes[1];
        assert_eq!(export["old"], record(&seed_spec, "requirements", "REQ-002"));
        assert_eq!(export["new"], record(&spec, "requirements", "REQ-002"));
        let outcomes: Vec<&str> = export["new"]["scenarios"]
            .as_array()
            .expect("scenarios")
            .iter()
            .flat_map(|s| s["then"].as_array().expect("outcomes"))
            .filter_map(Value::as_str)
            .collect();
        for count in ["reports a count of 2", "reports a count of 0"] {
            assert!(outcomes.iter().any(|then| then.contains(count)), "{outcomes:?}");
        }

        // the response decision, its integer count named
        let response = &changes[2];
        assert_eq!(response["old"], record(&seed_design, "decisions", "ADR-001"));
        assert_eq!(response["new"], record(&design, "decisions", "ADR-001"));
        assert!(
            response["new"]["decision"]
                .as_str()
                .is_some_and(|text| text.contains("integer orderCount")),
            "{response}"
        );

        assert_eq!(
            record(&doc["spec"], "requirements", "REQ-003"),
            record(&seed_spec, "requirements", "REQ-003"),
            "the permission rule stands in the proposed specification, unchanged"
        );
        assert_eq!(doc["spec"], spec, "the complete proposed specification");
        assert_eq!(
            doc["design"], design,
            "the complete proposed design: ADR-001 revised, nothing added"
        );

        // the recorded examples, byte for byte, each of one requirement
        for (at, change) in changes[3..].iter().enumerate() {
            assert_eq!(change["new"], contracts["contracts"][at], "{change}");
        }
        assert_eq!(doc["contracts"], contracts, "the complete proposed contracts");
        assert_eq!(doc["affected"], json!(["REQ-002", "REQ-003"]), "{doc}");
    }
}
