//! The stored order-export journey: two changes opened side by side, one refined and built, the other reconciled after it lands, and an interrupted completion finished without a rebuild.

use emery_adapter::source::{Claim, SourceInput};
use omnia_test::host::ScriptedModel;
use serde_json::{Value, json};
use test_programs::script::CombinedScript;

use crate::git::{Repo, order_export};
use crate::layout::laid_out;
use crate::oracle::permission;
use crate::proposal::{FIRST_SPEC, Journey, json};
use crate::stored::{contract, placing, sourcing};

const TARGET: &str = "orders";
const BRANCH: &str = "emery/orders";
const RETIRE: &str = "Retire CSV order export.";
const COUNT: &str = "Show how many orders the JSON export returned, including zero.";
const COUNT_NOTE: &str = "Return an integer orderCount equal to the length of orders.";
const SORT_NOTE: &str = "Sort exported orders by id.";
const RESORT_NOTE: &str = "Sort exported orders by id, keeping the orderCount.";

// The response contract's definition: as the seed holds it, counted by
// change 1, sorted by change 2 over the seed, and sorted by change 3 over
// change 1's delivery.
const RESPONSE: &str = "A JSON object with an `orders` array.\n";
const COUNTED: &str =
    "A JSON object with an `orders` array and an integer `orderCount` equal to its length.\n";
const SORTED: &str = "A JSON object with an `orders` array sorted by `id`.\n";
const SORTED_COUNTED: &str = "A JSON object with an `orders` array sorted by `id` and an integer \
                              `orderCount` equal to its length.\n";

const HANDLER: &str = include_str!("build/exports.mjs");
const TESTS: &str = include_str!("build/exports.test.mjs");
const VISIBLE: &str = "const orders = visibleOrders(operator);";
const SORTING: &str =
    "const orders = [...visibleOrders(operator)].sort((a, b) => a.id.localeCompare(b.id));";

// `spec/contracts.json` holding the response contract `CON-003` over the
// JSON export, defined by `content`, laid out as Emery writes it.
fn response(content: &str) -> Vec<u8> {
    laid_out(&json!({"contracts": [{"id": "CON-003", "name": "Order export response",
        "description": "The JSON body clients require.", "requirements": ["REQ-002"],
        "content": content}]}))
}

// The response claim a design note states, defined by `content`.
fn response_claim(content: &str) -> Claim {
    contract("orders.export-response", content, &["orders.export-json"])
}

fn intent(text: &str) -> (String, SourceInput) {
    ("acme:intent".to_owned(), SourceInput::value("intent", text))
}

fn note(text: &str) -> (String, SourceInput) {
    ("acme:design-note".to_owned(), SourceInput::value("design-note", text))
}

fn listed(review: &Value) -> Vec<(&str, &str)> {
    review["changes"]
        .as_array()
        .expect("the change list")
        .iter()
        .map(|change| {
            (change["operation"].as_str().unwrap_or(""), change["id"].as_str().unwrap_or(""))
        })
        .collect()
}

// The order-export target seeded with its response contract, and what the
// seed holds.
struct Orders {
    journey: Journey,
    seed: String,
    seed_spec: Vec<u8>,
    seed_design: Vec<u8>,
}

// What change 1's review approved and what the build of it published.
struct Delivered {
    approved: String,
    name: String,
    first: String,
}

pub async fn journey() {
    let journey = Journey::over(Repo::seeded(
        TARGET,
        &order_export(&[("spec/contracts.json", response(RESPONSE))]),
    ))
    .await;
    let seed = journey.repo.seed.clone();
    let orders = Orders {
        seed_spec: journey.repo.file(&seed, "spec/spec.json"),
        seed_design: journey.repo.file(&seed, "spec/design.json"),
        seed,
        journey,
    };
    let (early, sorted) = orders.open_side_by_side().await;
    let approved = orders.refine(&early, &sorted).await;
    let delivered = orders.interrupted(approved).await;
    let second = orders.reconcile(&sorted, &delivered).await;
    orders.recover(&delivered, &second).await;
}

impl Orders {
    // Opens change 1, withdrawing CSV, and change 2, sorting the response,
    // side by side at the seed; returns the proposal each review shows.
    async fn open_side_by_side(&self) -> (String, String) {
        let journey = &self.journey;
        let retire = json!({"kind": "retire", "id": "orders.export-csv", "statement": RETIRE});
        let retire = serde_json::from_value(retire).expect("retire claim");
        journey.stage(&sourcing(&[("intent", vec![retire])]));
        let intent_arg = format!("intent={RETIRE}");
        let opened = journey
            .propose(
                "S1 open the CSV withdrawal",
                &["change", "-d", &intent_arg],
                &ScriptedModel::default(),
                &[intent(RETIRE)],
                &self.seed,
            )
            .await;
        assert!(opened.stdout.starts_with("opened change 1 "), "S1: {}", opened.stdout);
        assert!(opened.stdout.contains("retire REQ-001"), "S1: {}", opened.stdout);

        journey.stage(&sourcing(&[("design-note", vec![response_claim(SORTED)])]));
        let note_arg = format!("acme:design-note@0.1.0={SORT_NOTE}");
        let opened = journey
            .propose(
                "S2 open the competing sort",
                &["change", "-d", &note_arg],
                &ScriptedModel::answering([placing("CON-003")]),
                &[note(SORT_NOTE)],
                &self.seed,
            )
            .await;
        assert!(opened.stdout.starts_with("opened change 2 "), "S2: {}", opened.stdout);
        assert!(opened.stdout.contains("change CON-003"), "S2: {}", opened.stdout);
        let (early, _) = journey.approve("S3 review change 1 before refining", "1").await;
        let (sorted, _) = journey.approve("S3 review change 2", "2").await;
        (early, sorted)
    }

    // Refines change 1 with the JSON counts and the counted response, and
    // reviews it; the `early` approval builds nothing and change 2 keeps
    // its `sorted` proposal. Returns the proposal the review shows.
    async fn refine(&self, early: &str, sorted: &str) -> String {
        let journey = &self.journey;
        let counted = json!({"kind": "requirement", "id": "orders.export-json", "statement":
            "An authorized operator can download their visible orders as JSON and see how many \
             were included."});
        journey.stage(&sourcing(&[
            ("intent", vec![serde_json::from_value(counted).expect("requirement claim")]),
            ("design-note", vec![response_claim(COUNTED)]),
        ]));
        let (intent_arg, note_arg) =
            (format!("intent={COUNT}"), format!("acme:design-note@0.1.0={COUNT_NOTE}"));
        let refined = journey
            .propose(
                "S4 refine change 1",
                &["change", "1", "-d", &intent_arg, "-d", &note_arg],
                &ScriptedModel::answering([
                    include_str!("changes/spec-turn.json").to_owned(),
                    placing("CON-003"),
                ]),
                &[note(COUNT_NOTE), intent(COUNT)],
                &self.seed,
            )
            .await;
        assert!(refined.stdout.starts_with("refined change 1 "), "S4: {}", refined.stdout);

        // the review: CSV retired, the counts by scenario ID, the response
        // diffed, the permission and the design untouched
        let (approved, review) = journey.approve("S5 review change 1", "1").await;
        assert_ne!(approved, early, "S5: the refinement is another proposal");
        let doc = &json(review.stdout.as_bytes())["document"];
        assert_eq!((&doc["authored-at"], &doc["base"]), (&json!(self.seed), &json!(self.seed)));
        assert_eq!(
            listed(doc),
            [("retire", "REQ-001"), ("change", "REQ-002"), ("change", "CON-003")]
        );
        assert_eq!(
            doc["changes"][1]["scenarios"],
            json!({"added": ["SCN-002", "SCN-003"], "revised": [], "withdrawn": []})
        );
        assert_eq!(doc["changes"][2]["diff"], format!("-{RESPONSE}+{COUNTED}"));
        assert_eq!(doc["affected"], json!(["REQ-002"]));
        assert_eq!(doc["spec"], json(FIRST_SPEC), "S5: the counted export, the permission kept");
        assert_eq!(doc["design"], json(&self.seed_design), "S5: ADR-001 untouched");
        assert_eq!(doc["contracts"], json(&response(COUNTED)));
        let (unmoved, _) = journey.approve("S5 review change 2 again", "2").await;
        assert_eq!(unmoved, sorted, "S5: refining change 1 leaves change 2's proposal");

        // the approval taken before the refinement builds nothing
        let before = journey.repo.refs();
        let argv = ["build", "--change", "1", "--proposal", early];
        let stale = journey.idle("S6 build the earlier approval", &argv, 1).await;
        assert!(stale.stderr.contains("error[proposal-stale]"), "S6: {}", stale.stderr);
        assert!(stale.stderr.contains(&approved), "S6: names the resolved one: {}", stale.stderr);
        assert_eq!(journey.repo.refs(), before, "S6: nothing published");
        approved
    }

    // Builds change 1 at `approved`, its completion interrupted once the
    // result branch holds the verified commit, which carries the reviewed
    // documents and serves the counted export.
    async fn interrupted(&self, approved: String) -> Delivered {
        let (journey, repo, seed) = (&self.journey, &self.journey.repo, &self.seed);
        let baseline = repo.refs();
        let mut script = CombinedScript::default();
        script.target.writes = [
            ("exports.mjs".to_owned(), HANDLER.to_owned()),
            ("exports.test.mjs".to_owned(), TESTS.to_owned()),
        ]
        .into();
        journey.stage(&script);
        let argv = ["build", "--change", "1", "--proposal", &approved];
        let run = journey
            .interrupted("S7 build change 1", &argv, &ScriptedModel::default(), "change.1", 3)
            .await;
        journey.dispatched("S7 build change 1", &approved, 1);
        let (name, first) = repo.published(&baseline, seed, None);
        assert_eq!(name, format!("refs/heads/{BRANCH}"));
        let unfinished =
            format!("published `{first}` to `{BRANCH}`, but change 1 was not completed");
        assert!(run.stderr.contains(&unfinished), "S7: {}", run.stderr);
        assert_eq!(repo.file(&first, "spec/spec.json"), FIRST_SPEC, "S7: the reviewed spec");
        assert_eq!(repo.file(&first, "spec/design.json"), self.seed_design, "S7: design kept");
        assert_eq!(repo.file(&first, "spec/contracts.json"), response(COUNTED));
        assert_eq!(permission(&repo.file(&first, "spec/spec.json")), permission(&self.seed_spec));
        assert_eq!(
            repo.run(&["diff", "--name-only", seed, &first]),
            "exports.mjs\nexports.test.mjs\nspec/contracts.json\nspec/spec.json"
        );
        repo.service(&first, Some("orderCount"));
        let read = journey.read("S7 read change 1", &["change", "1"]).await;
        assert_eq!(read["state"], "open", "S7: completion was interrupted");
        Delivered {
            approved,
            name,
            first,
        }
    }

    // Change 2 no longer applies over the delivery: its `sorted` approval,
    // its review and its refinement are each refused. It is abandoned,
    // authored again as change 3 over the delivery, approved afresh and
    // built; returns the commit published.
    async fn reconcile(&self, sorted: &str, delivered: &Delivered) -> String {
        let (journey, repo) = (&self.journey, &self.journey.repo);
        let Delivered { name, first, .. } = delivered;
        let published = repo.refs();
        let argv = ["build", "--change", "2", "--proposal", sorted];
        let refused = journey.idle("S8 build change 2", &argv, 1).await;
        assert!(refused.stderr.contains("error[proposal-unresolved]"), "S8: {}", refused.stderr);
        assert!(refused.stderr.contains("`CON-003`"), "S8: {}", refused.stderr);
        let refused = journey.idle("S8 review change 2", &["show", "change", "2"], 1).await;
        assert!(refused.stderr.contains("error[proposal-unresolved]"), "S8: {}", refused.stderr);
        let note_arg = format!("acme:design-note@0.1.0={RESORT_NOTE}");
        let argv = ["change", "2", "-d", &note_arg];
        let refused = journey.idle("S8 refine change 2", &argv, 1).await;
        assert!(refused.stderr.contains("error[proposal-unresolved]"), "S8: {}", refused.stderr);
        assert!(refused.stderr.contains("abandon the request"), "S8: {}", refused.stderr);
        journey.idle("S8 abandon change 2", &["change", "2", "--abandon"], 0).await;
        assert_eq!(repo.refs(), published, "S8: nothing published");

        journey.stage(&sourcing(&[("design-note", vec![response_claim(SORTED_COUNTED)])]));
        let opened = journey
            .propose(
                "S9 author the sort again",
                &["change", "-d", &note_arg],
                &ScriptedModel::answering([placing("CON-003")]),
                &[note(RESORT_NOTE)],
                first,
            )
            .await;
        assert!(opened.stdout.starts_with("opened change 3 "), "S9: {}", opened.stdout);
        let (resorted, review) = journey.approve("S9 review change 3", "3").await;
        let doc = &json(review.stdout.as_bytes())["document"];
        assert_eq!(doc["base"], first.as_str(), "S9: reconciled over the delivery");
        assert_eq!(listed(doc), [("change", "CON-003")]);
        assert_eq!(doc["changes"][0]["diff"], format!("-{COUNTED}+{SORTED_COUNTED}"));
        assert_ne!(resorted, sorted);
        let argv = ["build", "--change", "3", "--proposal", sorted];
        let stale = journey.idle("S9 build change 3 at change 2's approval", &argv, 1).await;
        assert!(stale.stderr.contains("error[proposal-stale]"), "S9: {}", stale.stderr);
        assert!(stale.stderr.contains(&resorted), "S9: names the fresh one: {}", stale.stderr);
        assert!(HANDLER.contains(VISIBLE), "the handler reads the visible orders once");
        let sorting = HANDLER.replace(VISIBLE, SORTING);
        let writes = [("exports.mjs", sorting.as_str()), ("exports.test.mjs", TESTS)];
        let run = journey
            .dispatch("S9 build change 3", ("3", &resorted), &writes, Vec::new(), 1, 0)
            .await;
        let (_, second) = repo.published(&published, first, Some(name));
        repo.receipt(&run.stdout, name, first, &second);
        assert_eq!(repo.file(&second, "spec/contracts.json"), response(SORTED_COUNTED));
        assert_eq!(repo.file(&second, "spec/spec.json"), FIRST_SPEC);
        assert_eq!(repo.file(&second, "spec/design.json"), self.seed_design);
        assert_eq!(
            repo.run(&["diff", "--name-only", first, &second]),
            "exports.mjs\nspec/contracts.json"
        );
        repo.service(&second, Some("orderCount"));
        second
    }

    // Retries change 1's build after change 3's delivery at `second`: Git
    // proves the first delivery, so the change completes with no build and
    // no ref move, and the abandoned and completed changes stay as they were.
    async fn recover(&self, delivered: &Delivered, second: &str) {
        let (journey, repo) = (&self.journey, &self.journey.repo);
        let Delivered { approved, first, .. } = delivered;
        let refs = repo.refs();
        let abandoned = journey.read("S10 read change 2", &["change", "2"]).await;
        let completed = journey.read("S10 read change 3", &["change", "3"]).await;
        let argv = ["build", "--change", "1", "--proposal", approved];
        let retry = journey.idle("S10 retry change 1", &argv, 0).await;
        let opening =
            format!("already published change 1 (proposal {approved}) for target {TARGET}");
        assert!(retry.stdout.starts_with(&opening), "S10: {}", retry.stdout);
        assert!(retry.stdout.contains(first.as_str()), "S10: names its commit: {}", retry.stdout);
        assert_eq!(repo.refs(), refs, "S10: nothing published again");
        assert_eq!(repo.tip(BRANCH).as_deref(), Some(second));

        // each change's terminal state
        let read = journey.read("S11 read change 1", &["change", "1"]).await;
        assert_eq!(read["state"], "completed");
        assert_eq!(read["delivery"]["proposal"], approved.as_str());
        assert_eq!(read["delivery"]["commit"], first.as_str());
        assert_eq!(journey.read("S11 read change 2", &["change", "2"]).await, abandoned);
        assert_eq!(abandoned["state"], "abandoned");
        assert_eq!(journey.read("S11 read change 3", &["change", "3"]).await, completed);
        assert_eq!(completed["state"], "completed");
        assert_eq!(completed["delivery"]["commit"], second);
        let open = journey.read("S11 list open changes", &["change", "--list"]).await;
        assert_eq!(open["changes"], json!([]), "S11: no change is left open");
    }
}
