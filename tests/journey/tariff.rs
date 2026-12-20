//! The stored tariff journey: one contract's row raised, quotation, charge and refund each judged against it, and a build missing a refund check refused.

use emery_adapter::source::SourceInput;
use emery_adapter::target::{Failure, Verdict};
use omnia_test::host::{ScriptedModel, scratch};
use serde_json::json;
use test_programs::script::ScriptCall::TargetBuild;
use test_programs::script::VerdictScript;

use crate::git::Repo;
use crate::oracle::node;
use crate::proposal::{Journey, json};
use crate::stored::{contract, passed, placing, sourcing};

const TARGET: &str = "delivery";
const BRANCH: &str = "emery/delivery";
const RAISE: &str = "Raise the zone A tariff for a parcel up to 2 kg from 500 to 525.";
const SPEC: &[u8] = include_bytes!("delivery/spec/spec.json");
const DESIGN: &[u8] = include_bytes!("delivery/spec/design.json");
const CONTRACTS: &str = include_str!("delivery/spec/contracts.json");
const ROW: &str = "| A | 2 | 500 | GBP |";
const RAISED_ROW: &str = "| A | 2 | 525 | GBP |";

// The tariff table as the seed's `CON-001` holds it, its zone A row at `row`.
fn table(row: &str) -> String {
    format!(
        "| Zone | Up to and including (kg) | Charge (minor units) | Currency |\n| --- | --- | --- \
         | --- |\n{row}\n"
    )
}

// The checks a verification of the raised tariff runs: the tariff itself,
// each consumer scenario against it, and the standing decision. `refund`
// leaves out the refund scenario's when false.
fn verdict(refund: bool) -> Verdict {
    let mut checks = vec![
        passed("CON-001", None, &[], "the zone A row reads 525"),
        passed("REQ-001", Some("SCN-001"), &["CON-001"], "expected 525, quoted 525"),
        passed("REQ-002", Some("SCN-001"), &["CON-001"], "expected 525, charged 525"),
    ];
    if refund {
        checks.push(passed("REQ-003", Some("SCN-001"), &["CON-001"], "expected 525, refunded 525"));
    }
    checks.push(passed("ADR-001", None, &[], "every charge is an integer"));
    Verdict { checks }
}

impl Repo {
    // What the delivery module `commit` holds charges a 2 kg zone A parcel
    // to quote, charge and refund, served alone from a snapshot.
    fn charges(&self, commit: &str) -> serde_json::Value {
        let snapshot = scratch();
        snapshot.write("delivery.mjs", self.file(commit, "delivery.mjs"));
        let probe = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/journey/tariff-probe.mjs");
        json(&node(snapshot.path(), &[probe]))
    }

    // The committed tests of `commit` pass.
    fn tested(&self, commit: &str) {
        let snapshot = scratch();
        for file in ["delivery.mjs", "delivery.test.mjs"] {
            snapshot.write(file, self.file(commit, file));
        }
        node(snapshot.path(), &["--test", "delivery.test.mjs"]);
    }
}

// `CON-001` raised from the seed's 500 to 525 minor units in zone A.
fn raised() -> String {
    CONTRACTS.replace(ROW, RAISED_ROW)
}

pub async fn journey() {
    let journey = Journey::over(Repo::seeded(
        TARGET,
        &[
            ("delivery.mjs", include_bytes!("delivery/delivery.mjs").to_vec()),
            ("delivery.test.mjs", include_bytes!("delivery/delivery.test.mjs").to_vec()),
            ("spec/spec.json", SPEC.to_vec()),
            ("spec/design.json", DESIGN.to_vec()),
            ("spec/contracts.json", CONTRACTS.as_bytes().to_vec()),
        ],
    ))
    .await;
    let repo = &journey.repo;
    repo.tested(&repo.seed);
    assert_eq!(
        repo.charges(&repo.seed),
        json!({"quote": {"charge": 500, "currency": "GBP"}, "charge": 500, "refund": 500})
    );
    let approved = open(&journey).await;
    unchecked(&journey, &approved).await;
    checked(&journey, &approved).await;
}

// Opens a change to one row of one contract and reviews it: the row
// diffed, its three consumers listed, and every requirement and decision as
// the seed holds it. Returns the proposal the review shows.
async fn open(journey: &Journey) -> String {
    assert!(CONTRACTS.contains(&serde_json::to_string(&table(ROW)).expect("JSON string")));
    let covers = ["delivery.quote", "delivery.charge", "delivery.refund"];
    let claim = contract("delivery.tariffs", &table(RAISED_ROW), &covers);
    journey.stage(&sourcing(&[("intent", vec![claim])]));
    let intent_arg = format!("intent={RAISE}");
    let opened = journey
        .propose(
            "T1 open the tariff change",
            &["change", "-d", &intent_arg],
            &ScriptedModel::answering([placing("CON-001")]),
            &[("acme:intent".to_owned(), SourceInput::value("intent", RAISE))],
            &journey.repo.seed,
        )
        .await;
    assert!(opened.stdout.starts_with("opened change 1 "), "T1: {}", opened.stdout);
    assert!(opened.stdout.contains("change CON-001"), "T1: {}", opened.stdout);

    let (approved, review) = journey.approve("T2 review the tariff change", "1").await;
    let doc = &json(review.stdout.as_bytes())["document"];
    let standing = &json(CONTRACTS.as_bytes())["contracts"][0];
    let mut revised = standing.clone();
    revised["content"] = json!(table(RAISED_ROW));
    let header = "| Zone | Up to and including (kg) | Charge (minor units) | Currency |";
    let diff = format!(" {header}\n | --- | --- | --- | --- |\n-{ROW}\n+{RAISED_ROW}\n");
    assert_eq!(
        doc["changes"],
        json!([{"operation": "change", "id": "CON-001", "old": standing, "new": revised,
            "diff": diff}])
    );
    assert_eq!(doc["affected"], json!(["REQ-001", "REQ-002", "REQ-003"]));
    assert_eq!(doc["spec"], json(SPEC), "T2: no requirement is reworded");
    assert_eq!(doc["design"], json(DESIGN), "T2: no decision is reworded");
    assert_eq!(doc["contracts"], json(raised().as_bytes()));
    approved
}

// A build whose refunds keep the old row, its verdict and its repair's each
// missing the refund check, is refused: nothing publishes, the change stays
// open, and the refused candidate refunds 500.
async fn unchecked(journey: &Journey, approved: &str) {
    let repo = &journey.repo;
    let baseline = repo.refs();
    let writes = [
        ("delivery.mjs", include_str!("build/delivery-refund-stale.mjs")),
        ("delivery.test.mjs", include_str!("build/delivery-refund-stale.test.mjs")),
    ];
    let missing = VerdictScript::Ok(verdict(false));
    let step = "T3 build without a refund check";
    let verdicts = vec![missing.clone(), missing];
    let refused = journey.dispatch(step, ("1", approved), &writes, verdicts, 2, 1).await;
    assert!(refused.stderr.contains("error[verify-failed]"), "T3: {}", refused.stderr);
    let unmet: Vec<_> = refused.stderr.lines().filter(|line| line.starts_with("- ")).collect();
    assert_eq!(unmet, ["- `REQ-003` scenario `SCN-001` against `CON-001` (kept) has no check"]);
    let repair = journey.calls().into_iter().filter_map(|call| match call {
        TargetBuild { failures, .. } if !failures.is_empty() => Some(failures),
        _ => None,
    });
    assert_eq!(
        repair.collect::<Vec<_>>(),
        [[Failure::Unjudged {
            obligation: "REQ-003".to_owned(),
            scenario: Some("SCN-001".to_owned()),
            contract: Some("CON-001".to_owned()),
        }]],
        "T3: the repair is handed the missing evidence"
    );
    assert_eq!(repo.refs(), baseline, "T3: a refused candidate publishes nothing");
    assert_eq!(repo.tip(BRANCH), None);
    let candidate = repo.candidate(&refused.stderr);
    assert_eq!(repo.file(&candidate, "spec/spec.json"), SPEC, "T3: the approved documents");
    assert_eq!(repo.file(&candidate, "spec/design.json"), DESIGN);
    assert_eq!(repo.file(&candidate, "spec/contracts.json"), raised().as_bytes());
    repo.tested(&candidate);
    assert_eq!(repo.charges(&candidate)["refund"], 500, "T3: the unchecked refund is wrong");
    let read = journey.read("T3 read the change", &["change", "1"]).await;
    assert_eq!(read["state"], "open", "T3: a refused build completes nothing");
}

// The build with each consumer checked against the tariff publishes the
// raised contract beside untouched requirements and decisions, and its
// quotation, charge and refund each charge 525.
async fn checked(journey: &Journey, approved: &str) {
    let (repo, seed) = (&journey.repo, &journey.repo.seed);
    let baseline = repo.refs();
    let writes = [
        ("delivery.mjs", include_str!("build/delivery.mjs")),
        ("delivery.test.mjs", include_str!("build/delivery.test.mjs")),
    ];
    let verdicts = vec![VerdictScript::Ok(verdict(true))];
    let step = "T4 build with every check";
    let run = journey.dispatch(step, ("1", approved), &writes, verdicts, 1, 0).await;
    let (name, result) = repo.published(&baseline, seed, None);
    assert_eq!(name, format!("refs/heads/{BRANCH}"));
    repo.receipt(&run.stdout, &name, seed, &result);
    assert_eq!(repo.file(&result, "spec/spec.json"), SPEC, "T4: requirements byte for byte");
    assert_eq!(repo.file(&result, "spec/design.json"), DESIGN, "T4: decisions byte for byte");
    assert_eq!(repo.file(&result, "spec/contracts.json"), raised().as_bytes());
    assert_eq!(
        repo.run(&["diff", "--name-only", seed, &result]),
        "delivery.mjs\ndelivery.test.mjs\nspec/contracts.json"
    );
    repo.tested(&result);
    assert_eq!(
        repo.charges(&result),
        json!({"quote": {"charge": 525, "currency": "GBP"}, "charge": 525, "refund": 525}),
        "T4: quotation, charge and refund each at the raised row"
    );
    let read = journey.read("T4 read the change", &["change", "1"]).await;
    assert_eq!(read["state"], "completed");
    assert_eq!(read["delivery"]["proposal"], approved);
    assert_eq!(read["delivery"]["commit"], result.as_str());
}
