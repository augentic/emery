//! The GitHub change store under the production runtime, over a strict scripted GitHub.
//!
//! Each run deploys the production manifest and host wiring. The change host
//! opens the real GitHub store over a [`Scripted`] transport and scratch
//! storage for its journal.

#![cfg(not(target_arch = "wasm32"))]

use omnia::{Connect as _, ExitStatus, HostCtx, ManifestSource, Provides, SourceSpec};
use omnia_filesystem::Client;
use omnia_test::host::{Backends, Deployment, Run, Scratch, scratch};
use omnia_wasi_blobstore::WasiBlobStore;
use omnia_wasi_keyvalue::WasiKeyValue;
use omnia_wasi_model::WasiModel;
use omnia_wasi_otel::WasiOtel;
use omnia_wasi_vcs::WasiVcs;
use serde_json::{Value, json};
use test_programs::RUNTIME_STORE;

#[path = "support/envelope.rs"]
mod envelope;
#[path = "support/github.rs"]
mod github;
#[path = "support/guest.rs"]
mod guest;
#[path = "../src/main.rs"]
#[expect(
    dead_code,
    reason = "the production manifest and host registration run over test backends"
)]
mod production;

use emery_change_host::Handle;
use emery_change_host::store::{Access, Failure};
use github::{Exchange, Outcome, REPOSITORY, REPOSITORY_ID, Scripted};
use omnia::futures::future::BoxFuture;
use production::change::{ChangeClient, WasiChange};

// The confirmation of the scripted repository as it stands: private.
const CONFIRMATION: &str = "disposable/sandbox:private:R_1";
const PROJECT: &str = "[target]\nname = \"orders\"\nadapter = \"acme:target@0.1.0\"\n\n\
    [change]\nstore = \"github\"\nrepository = \"disposable/sandbox\"\n";

// omnia-test's defaults with a Git backend, which the production wiring links.
type Base = <Backends as WithVcs<omnia_git::Client>>::Bundle;

trait WithVcs<N> {
    type Bundle;
}

impl<M, K, B, D, S, V, G, I, O, C, N> WithVcs<N> for Backends<M, K, B, D, S, V, G, I, O, C> {
    type Bundle = Backends<M, K, B, D, S, V, G, I, O, N>;
}

#[derive(Clone)]
struct Bundle {
    real: Base,
    storage: Client,
    github: Scripted,
}

macro_rules! forward {
    ($($host:ty),+ $(,)?) => {$(
        impl Provides<$host> for Bundle {
            fn borrow(&mut self) -> <$host as HostCtx>::Borrow<'_> {
                Provides::<$host>::borrow(&mut self.real)
            }
        }
    )+};
}

forward!(WasiBlobStore, WasiKeyValue, WasiModel, WasiOtel, WasiVcs);

impl ChangeClient for Bundle {
    fn open(
        &self, name: String, destination: Option<String>, access: Access,
    ) -> BoxFuture<'static, Result<Handle, Failure>> {
        let storage = self.storage.clone();
        let github = self.github.client();
        Box::pin(async move {
            production::change::open(&storage, storage.clone(), github, &name, destination, access)
                .await
        })
    }
}

impl Provides<WasiChange> for Bundle {
    fn borrow(&mut self) -> <WasiChange as HostCtx>::Borrow<'_> {
        self
    }
}

// One project over one scripted repository, whose runs share the journal.
struct Harness {
    project: Scratch,
    store: Scratch,
    bundle: Bundle,
}

impl Harness {
    async fn new(github: &Scripted) -> Self {
        let project = scratch();
        project.write("emery.toml", PROJECT);
        let storage = Client::open(project.path().join(".emery/storage")).unwrap();
        // no run here reaches Git, so its client needs no kernel boundary
        let git = omnia_git::Client::connect_with(omnia_git::ConnectOptions {
            binary: "git".to_owned(),
            unbounded: true,
            mirrors: None,
            timeout_secs: 60,
            max_output_bytes: 1 << 20,
        })
        .await
        .unwrap();
        let real = Backends::defaults().await.vcs(git);
        Self {
            project,
            store: scratch(),
            bundle: Bundle {
                real,
                storage,
                github: github.clone(),
            },
        }
    }

    async fn deploy(&self, guest: SourceSpec, args: &[String]) -> Run {
        let mut manifest = production::manifest().into_manifest().unwrap();
        manifest.guests[0].source = guest;
        Deployment::from(ManifestSource::Inline(manifest))
            .mount(self.project.mount(true))
            .store(self.store.path())
            .args(args.iter().cloned())
            .captured()
            .run(self.bundle.clone(), <production::Hooks as omnia::Wiring<_>>::link)
            .await
            .unwrap()
    }

    // Runs `operations` on the configured store through the engine's bindings.
    async fn store(&self, operations: Value) -> Value {
        let guest = omnia_test::host::precompiled(RUNTIME_STORE).unwrap();
        let run = self.deploy(guest, &[operations.to_string()]).await;
        assert_eq!(
            run.status,
            ExitStatus::SUCCESS,
            "stdout: {}\nstderr: {}",
            run.stdout,
            run.stderr
        );
        serde_json::from_str(&run.stdout).expect("probe response")
    }

    // Runs the `emery` command `args` names.
    async fn cli(&self, args: &[&str]) -> Run {
        // the runtime names the command itself
        let args: Vec<String> = args.iter().skip(1).map(|&arg| arg.to_owned()).collect();
        self.deploy(guest::engine_guest(), &args).await
    }

    // The version of change `id` the store reads now.
    async fn version(&self, github: &Scripted, id: u64) -> Value {
        github.expect_served(&["Resolve", "Issue"]);
        let read = self.store(json!([{"Read": id}])).await;
        read[0]["Ok"]["entry"]["version"].clone()
    }
}

// A request adding one requirement to `target`, with one note.
fn request(target: &str, title: &str, note: &str) -> Value {
    json!({
        "target": target,
        "authored-at": "0123456789abcdef0123456789abcdef01234567",
        "title": title,
        "intent": "Show how many orders a JSON export returns, including zero.",
        "notes": [note],
        "base": {"requirements": [], "decisions": [], "contracts": []},
        "proposed": {
            "requirements": [{
                "id": "REQ-NEW-1", "subject": "orders.export-count",
                "statement": "An operator sees how many orders an export holds.",
                "scenarios": [{"id": "SCN-001", "name": "Count two orders",
                    "given": ["two orders are visible"], "when": "the operator exports",
                    "then": ["the export reports 2"]}],
            }],
            "decisions": [], "contracts": [],
        },
        "work-items": [{"id": "count", "title": "Count exported orders",
            "description": "Report the count.", "records": ["REQ-NEW-1"], "depends-on": []}],
        "citations": [],
    })
}

// The entry a run answers for `request`, saved as change `id` at `version`.
fn saved(id: u64, version: &Value, request: &Value) -> Value {
    json!({"Ok": {"open": true, "entry": {
        "id": id, "version": version, "state": "Open", "request": request,
        "digest": digest(request),
    }}})
}

// A request's digest, as `wit/change/change.wit` states it.
fn digest(request: &Value) -> String {
    use sha2::{Digest as _, Sha256};

    let typed: emery_engine::change::Request = serde_json::from_value(request.clone()).unwrap();
    let json = serde_json::to_vec(&typed).unwrap();
    hex::encode(Sha256::new().chain_update(b"emery change\n").chain_update(json).finalize())
}

// The JSON envelope a refused run writes to stderr, with its exit and code asserted.
fn refused(run: &Run, exit: i32, code: &str) -> Value {
    assert_eq!(run.status.code(), exit, "{code}: stdout: {}\nstderr: {}", run.stdout, run.stderr);
    let envelope: Value =
        serde_json::from_slice(envelope::envelope_bytes(run.stderr.as_bytes())).unwrap();
    assert_eq!(envelope["error"], code, "{envelope}");
    envelope
}

// One change through its life in one issue: confirmed creation, reads,
// pages by target, refinement, abandonment, the GitHub size limit, a
// destination that changes, and `emery change` over the same store.
#[tokio::test]
async fn github_single_change() {
    let github = Scripted::new(&[
        ("A question", "Is the export slow?"),
        ("Old roadmap card", "<!-- emery:roadmap REQ-001 -->\nPublish the export."),
    ]);
    let harness = Harness::new(&github).await;
    let count = request("orders", "Count exported orders", "First note.");
    let billing = request("billing", "Bill monthly", "Another target.");

    // the shipped runtime refuses to write to GitHub, before it asks GitHub anything
    let shipped = ChangeClient::open(
        &harness.bundle.storage,
        "github".to_owned(),
        Some(REPOSITORY.to_owned()),
        Access::Edit(Some(CONFIRMATION.to_owned())),
    )
    .await;
    let Err(Failure::Invalid(reason)) = shipped else {
        panic!("the shipped runtime opened GitHub to write")
    };
    assert!(reason.contains("does not write them yet"), "{reason}");
    let later = request("orders", "Schedule exports", "Second note.");

    // reading needs no confirmation, writing the destination as resolved
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Resolve"]);
    github.expect_served(&["Resolve", "Create", "Issue"].repeat(3));
    github.expect_served(&["Issue", "Issue", "Issue", "Resolve", "Issues", "Issues", "Issues"]);
    let created = harness
        .store(json!([
            {"Create": count}, {"Open": null}, {"Open": "disposable/sandbox:private:R_2"},
            {"Open": CONFIRMATION}, {"Create": count}, {"Create": billing}, {"Create": later},
            {"Read": 3}, {"Read": 1}, {"Read": 9}, {"List": ["orders", null, 1]},
        ]))
        .await;
    github.assert_exhausted();
    let unconfirmed = json!({"Err": {"Unconfirmed": {
        "name": REPOSITORY, "visibility": "Private", "confirmation": CONFIRMATION,
    }}});
    let created_at = json!("created/none");
    assert_eq!(created[0], json!({"Err": "Denied"}));
    assert_eq!(created[1], unconfirmed);
    assert_eq!(created[2], unconfirmed);
    assert_eq!(created[3], json!({"Ok": null}));
    assert_eq!(created[4], saved(3, &created_at, &count));
    assert_eq!(created[5], saved(4, &created_at, &billing));
    assert_eq!(created[6], saved(5, &created_at, &later));
    assert_eq!(created[7], created[4]);
    assert_eq!(created[8], json!({"Err": "NotFound"}));
    assert_eq!(created[9], json!({"Err": "NotFound"}));
    assert_eq!(
        created[10],
        json!({"Ok": {"changes": [{"id": 3, "title": "Count exported orders",
            "version": created_at}], "next": "orders:3:p4"}})
    );

    // the issue reads as a summary, the request after it in a comment
    let (title, body) = github.model(|model| {
        let issue = &model.issues[&3];
        (issue.title.clone(), issue.body.clone())
    });
    assert_eq!(title, "Count exported orders");
    assert!(body.starts_with("> [!NOTE]\n> Emery keeps a change request in this issue."), "{body}");
    assert!(body.contains("## Intent\n\nShow how many orders"), "{body}");
    assert!(body.contains("- `REQ-NEW-1` added: An operator sees"), "{body}");
    assert!(body.trim_end().ends_with(" -->"), "{body}");

    // a hand edit of the summary changes the version, never the request
    github.model(|model| model.edit(3, "alice", &body.replace("## Intent", "## Why")));
    let summary_edited = harness.version(&github, 3).await;
    assert_ne!(summary_edited, created_at);

    // refine, refuse a stale version, abandon, and page on
    github.expect_served(&["Resolve", "Issues", "Resolve"]);
    github.expect_served(&["Issue", "Update", "Issue", "Issue", "Issue"]);
    github.expect_served(&["Issue", "Update", "Issue", "Issue", "Issues", "Issues"]);
    let delivery = json!({"id": 3, "digest": digest(&later), "proposal": "a".repeat(64), "commit": "b".repeat(40)});
    let refined = harness
        .store(json!([
            {"List": ["orders", "orders:3:p4", 1]}, {"Open": CONFIRMATION},
            {"Update": [3, summary_edited, later]}, {"Update": [3, summary_edited, count]},
            {"Read": 3}, {"Abandon": [5, created_at]}, {"Read": 5}, {"List": ["orders", null, 10]},
            {"Complete": [delivery, created_at]},
        ]))
        .await;
    github.assert_exhausted();
    assert_eq!(
        refined[0],
        json!({"Ok": {"changes": [{"id": 5, "title": "Schedule exports",
            "version": created_at}], "next": null}})
    );
    let version = &refined[2]["Ok"]["entry"]["version"];
    assert_eq!(refined[2], saved(3, version, &later));
    assert_ne!(version, &summary_edited);
    assert_eq!(refined[3], json!({"Err": "Conflict"}));
    assert_eq!(refined[4], refined[2]);
    assert_eq!(refined[5], json!({"Ok": null}));
    assert_eq!(refined[6]["Ok"]["entry"]["state"], "Abandoned");
    assert_eq!(refined[6]["Ok"]["open"], false);
    assert_eq!(
        refined[7],
        json!({"Ok": {"changes": [{"id": 3, "title": "Schedule exports",
            "version": version}], "next": null}})
    );
    assert!(refined[8]["Err"]["Invalid"].as_str().unwrap().contains("cannot record a delivery"));
    github.model(|model| {
        assert_eq!(model.issues[&3].title, "Schedule exports");
        assert!(!model.issues[&5].open, "an abandoned change's issue is closed");
    });

    limits(&harness, &github, version, &count).await;
    emery_change(&harness, &github).await;
}

// The size GitHub accepts, a destination that changes after confirmation,
// and access GitHub refuses, each refusing the write.
async fn limits(harness: &Harness, github: &Scripted, version: &Value, count: &Value) {
    // the body GitHub accepts, in characters, at its limit and one over it
    let (exact, over) = sized(harness, github).await;
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    github.expect_served(&["Issue", "Update", "Issue", "Issue"]);
    let limits = harness
        .store(json!([
            {"Open": CONFIRMATION}, {"Create": over}, {"Create": exact},
            {"Abandon": [7, "created/none"]}, {"Read": 7},
        ]))
        .await;
    github.assert_exhausted();
    assert_eq!(
        limits[1],
        json!({"Err": {"TooLarge": {"actual": 65_537, "maximum": 65_536, "unit": "Characters"}}})
    );
    assert_eq!(limits[2]["Ok"]["entry"]["id"], 7);
    assert_eq!(limits[3], json!({"Ok": null}));
    assert_eq!(limits[4]["Ok"]["entry"]["state"], "Abandoned");
    github.model(|model| assert_eq!(model.issues[&7].body.chars().count(), 65_536));

    // a repository made public or renamed since it was confirmed
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue").after(|model, _| model.visibility = "PUBLIC"),
        Exchange::new("Resolve"),
    ]);
    let public = harness
        .store(json!([{"Open": CONFIRMATION}, {"Update": [3, version, count]}, {"Open": CONFIRMATION}]))
        .await;
    github.assert_exhausted();
    let public_now = json!({"Err": {"Unconfirmed": {
        "name": REPOSITORY, "visibility": "Public", "confirmation": "disposable/sandbox:public:R_1",
    }}});
    assert_eq!(public[1], public_now);
    assert_eq!(public[2], public_now);
    github.model(|model| {
        model.visibility = "PRIVATE";
        model.name = "disposable/renamed".to_owned();
    });
    github.expect_served(&["Resolve", "Resolve"]);
    let renamed = harness.store(json!([{"Open": CONFIRMATION}])).await;
    github.assert_exhausted();
    assert_eq!(renamed[0]["Err"]["Unconfirmed"]["name"], "disposable/renamed");
    github.model(|model| model.name = REPOSITORY.to_owned());

    // a repository replaced under the same name and visibility
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue").after(|model, _| model.id = "R_2"),
    ]);
    let replaced =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [3, version, count]}])).await;
    github.assert_exhausted();
    assert_eq!(replaced[1]["Err"]["Unconfirmed"]["confirmation"], "disposable/sandbox:private:R_2");
    github.model(|model| model.id = REPOSITORY_ID);

    // GitHub refusing access refuses the write, and leaves nothing to settle
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Status(403)),
    ]);
    let denied =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [3, version, count]}])).await;
    github.assert_exhausted();
    assert_eq!(denied[1], json!({"Err": "Denied"}));
}

// `emery change` asks for the destination's confirmation before it writes,
// takes it as `--confirm`, and reads and lists without one.
async fn emery_change(harness: &Harness, github: &Scripted) {
    // a new change is refused before its source, absent from the store, loads
    github.expect_served(&["Resolve"]);
    let run = harness
        .cli(&["emery", "--format", "json", "change", "-d", "acme:source@0.1.0=Count."])
        .await;
    refused(&run, 1, "destination-unconfirmed");
    github.assert_exhausted();

    github.expect_served(&["Resolve"]);
    let run = harness.cli(&["emery", "--format", "json", "change", "3", "--abandon"]).await;
    let envelope = refused(&run, 1, "destination-unconfirmed");
    let message = envelope["message"].as_str().unwrap();
    assert!(message.contains("a private repository"), "{envelope}");
    assert!(message.contains(&format!("`--confirm {CONFIRMATION}`")), "{envelope}");
    assert!(envelope["hint"].as_str().unwrap().contains("who can see"), "{envelope}");

    github.expect_served(&["Resolve"]);
    let wrong = harness
        .cli(&["emery", "--format", "json", "change", "3", "--abandon", "--confirm", "x"])
        .await;
    let envelope = refused(&wrong, 1, "destination-unconfirmed");
    assert!(envelope["message"].as_str().unwrap().contains("`--confirm x` does not name it"));

    github.expect_served(&["Resolve", "Issue", "Issue", "Update", "Issue"]);
    let abandon =
        ["emery", "--format", "json", "change", "3", "--abandon", "--confirm", CONFIRMATION];
    let run = harness.cli(&abandon).await;
    assert_eq!(run.status, ExitStatus::SUCCESS, "stdout: {}\nstderr: {}", run.stdout, run.stderr);

    // an issue quoting a change body that does not parse lists nothing, and
    // the listing goes on
    let quoted = github.model(|model| model.file("Quoted change", "<!-- emery-change {\"x\": -->"));
    assert_eq!(quoted, 8);
    github.expect_served(&["Resolve", "Issues", "Issues", "Issues"]);
    let run = harness.cli(&["emery", "--format", "json", "change", "--list"]).await;
    assert_eq!(run.status, ExitStatus::SUCCESS, "stdout: {}\nstderr: {}", run.stdout, run.stderr);
    let listed: Value = serde_json::from_str(&run.stdout).unwrap();
    let ids: Vec<&Value> = listed["changes"].as_array().unwrap().iter().map(|c| &c["id"]).collect();
    assert_eq!(ids, [6], "abandoned changes leave the listing: {listed}");
    github.assert_exhausted();

    // an abandonment whose read-back is lost cannot show where it stands
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    let created = harness
        .store(json!([{"Open": CONFIRMATION}, {"Create": request("orders", "Bill", "Note.")}]))
        .await;
    assert_eq!(created[1]["Ok"]["entry"]["id"], 9);
    let abandon =
        ["emery", "--format", "json", "change", "6", "--abandon", "--confirm", CONFIRMATION];
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, _| model.edit(6, "alice", "Alice's notes")),
        Exchange::new("Issue").ending(Outcome::Unsent),
    ]);
    let envelope = refused(&harness.cli(&abandon).await, 3, "change-uncertain");
    assert!(envelope["message"].as_str().unwrap().contains("a write of change 6"), "{envelope}");
    assert!(envelope["hint"].as_str().unwrap().contains("never repeat the write blind"));

    // the next write, of another change, settles it first: it landed over Alice's edit
    github.expect_served(&["Resolve", "Issue", "Issue"]);
    let other =
        ["emery", "--format", "json", "change", "9", "--abandon", "--confirm", CONFIRMATION];
    let envelope = refused(&harness.cli(&other).await, 5, "change-overwritten");
    let message = envelope["message"].as_str().unwrap();
    assert!(
        message.contains("change 6 in the `github` change store was saved over an edit by `alice`"),
        "{envelope}"
    );
    assert!(message.contains("still holds what it replaced"), "{envelope}");
    github.assert_exhausted();
}

// Two requests whose issue bodies, abandoned, are exactly GitHub's limit and one over,
// padded with four-byte characters: each counts once in the summary and
// once in the request, and a quote counts once and then escaped twice.
async fn sized(harness: &Harness, github: &Scripted) -> (Value, Value) {
    let probe = request("orders", "Measure", "🌿");
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    let measured = harness.store(json!([{"Open": CONFIRMATION}, {"Create": probe}])).await;
    let id = measured[1]["Ok"]["entry"]["id"].as_u64().unwrap();
    let length = github.model(|model| model.issues[&id].body.chars().count());
    let padded = |total: usize| {
        let gap = total - length;
        let note =
            format!("{}{}", "🌿".repeat(1 + (gap - 3 * (gap % 2)) / 2), "\"".repeat(gap % 2));
        request("orders", "Measure", &note)
    };
    // abandoning a new change adds ten characters: `Abandoned` for `Open`,
    // in the payload and in the summary
    (padded(65_526), padded(65_527))
}

// Another edit or event lands between the store's last read and its write:
// the store finds it in the history and names it, and a history that
// leaves the write ambiguous is uncertain.
#[tokio::test]
async fn competing_issue_edit() {
    let github = Scripted::new(&[]);
    let harness = Harness::new(&github).await;
    let first = request("orders", "Count exported orders", "First note.");
    let second = request("orders", "Count exported orders", "Second note.");
    let third = request("orders", "Count exported orders", "Third note.");

    // an edit lands just before the write, which replaces it
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Create"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, _| model.edit(1, "alice", "Alice's notes")),
        Exchange::new("Issue"),
    ]);
    let over = harness
        .store(json!([
            {"Open": CONFIRMATION}, {"Create": first}, {"Update": [1, "created/none", second]},
        ]))
        .await;
    github.assert_exhausted();
    let alice_at = github.model(|model| model.issues[&1].edits[1].at.clone());
    assert_eq!(
        over[2],
        json!({"Err": {"Overwritten": {
            "change": 1, "event": "Edited", "actor": "alice", "at": alice_at, "kept": true,
        }}})
    );

    // the replaced edit's text deleted from the history
    let version = harness.version(&github, 1).await;
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, _| {
            model.edit(1, "bob", "Bob's notes");
            model.issues.get_mut(&1).unwrap().edits.last_mut().unwrap().text = None;
        }),
        Exchange::new("Issue"),
    ]);
    let gone =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [1, version, third]}])).await;
    github.assert_exhausted();
    assert_eq!(gone[1]["Err"]["Overwritten"]["actor"], "bob");
    assert_eq!(gone[1]["Err"]["Overwritten"]["kept"], false);

    // the issue closed just before the write
    let version = harness.version(&github, 1).await;
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, _| model.close(1, "carol")),
        Exchange::new("Issue"),
    ]);
    let closed =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [1, version, first]}])).await;
    github.assert_exhausted();
    assert_eq!(closed[1]["Err"]["Overwritten"]["event"], "Closed");
    assert_eq!(closed[1]["Err"]["Overwritten"]["actor"], "carol");

    attributed(&harness, &github, &first, &second).await;

    // the operator saves Emery's body by hand, then another edit lands: two
    // edits hold the body, so the write is uncertain, and so is the next
    // write's settling, once, without writing
    let version = harness.version(&github, 1).await;
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, variables| {
            model.edit(1, "emery", variables["body"].as_str().unwrap());
            model.edit(1, "dave", "Dave's notes");
        }),
        Exchange::new("Issue"),
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
    ]);
    let several =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [1, version, second]}])).await;
    let again =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [1, version, second]}])).await;
    github.assert_exhausted();
    assert_eq!(several[1], json!({"Err": {"Uncertain": 1}}));
    assert_eq!(again[1], json!({"Err": {"Uncertain": 1}}));

    // with nothing left to settle, a write from a fresh read lands
    let version = harness.version(&github, 1).await;
    github.expect_served(&["Resolve", "Resolve", "Issue", "Update", "Issue"]);
    let landed =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [1, version, third]}])).await;
    github.assert_exhausted();
    assert_eq!(landed[1]["Ok"]["entry"]["request"], third);
}

// Events a write makes itself told from ones another hand makes: a rename
// before the write's own, an edit on Emery's login in the write's second,
// another hand saving exactly the body Emery meant, and a close before an
// abandonment.
async fn attributed(harness: &Harness, github: &Scripted, first: &Value, second: &Value) {
    // the issue renamed just before a write that renames it too
    let version = harness.version(github, 1).await;
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, _| model.rename(1, "erin", "Erin's title")),
        Exchange::new("Issue"),
    ]);
    let retitled = request("orders", "Count every export", "First note.");
    let renamed =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [1, version, retitled]}])).await;
    github.assert_exhausted();
    assert_eq!(renamed[1]["Err"]["Overwritten"]["event"], "Renamed");
    assert_eq!(renamed[1]["Err"]["Overwritten"]["actor"], "erin");

    // the operator, on Emery's own login, edits in the same second as the
    // write: the version is the edit's ID, so the edit is still found
    let version = harness.version(github, 1).await;
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, _| {
            model.held = true;
            model.edit(1, "emery", "The operator's notes");
        }),
        Exchange::new("Issue"),
    ]);
    let same_second =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [1, version, second]}])).await;
    github.assert_exhausted();
    github.model(|model| model.held = false);
    let over = &same_second[1]["Err"]["Overwritten"];
    assert_eq!((&over["event"], &over["actor"]), (&json!("Edited"), &json!("emery")));
    github.model(|model| {
        let edits = &model.issues[&1].edits;
        assert_eq!(edits[edits.len() - 1].at, edits[edits.len() - 2].at, "one second");
    });

    // someone else saves exactly the body Emery meant, directly after the
    // version it read: the write is judged by its result, so it landed
    let version = harness.version(github, 1).await;
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, variables| {
            model.edit(1, "frank", variables["body"].as_str().unwrap());
        }),
        Exchange::new("Issue"),
    ]);
    let theirs =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [1, version, first]}])).await;
    github.assert_exhausted();
    assert_eq!(&theirs[1]["Ok"]["entry"]["request"], first);

    // another change's issue closed by hand just before it is abandoned
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Create"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, _| model.close(2, "gina")),
        Exchange::new("Issue"),
    ]);
    let abandoned = harness
        .store(json!([
            {"Open": CONFIRMATION}, {"Create": second}, {"Abandon": [2, "created/none"]},
        ]))
        .await;
    github.assert_exhausted();
    assert_eq!(abandoned[2]["Err"]["Overwritten"]["event"], "Closed");
    assert_eq!(abandoned[2]["Err"]["Overwritten"]["actor"], "gina");
}

// Replies lost after a create or an edit, landed or not, and a read-back
// that does not hold the body sent: the store settles each from GitHub
// before writing again, and never creates or writes twice.
#[tokio::test]
async fn interrupted_issue_writes() {
    let github = Scripted::new(&[("A question", "Is the export slow?")]);
    let harness = Harness::new(&github).await;
    let first = request("orders", "Count exported orders", "First note.");
    let second = request("orders", "Count exported orders", "Second note.");

    // a create whose reply is lost, landed: found among the newest issues
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Create").ending(Outcome::Lost),
        Exchange::new("Recent"),
        Exchange::new("Issue"),
    ]);
    let found = harness.store(json!([{"Open": CONFIRMATION}, {"Create": first}])).await;
    github.assert_exhausted();
    assert_eq!(found[1], saved(2, &json!("created/none"), &first));

    // a create whose reply is lost, unsent: uncertain; the retry settles it,
    // then creates once
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Create").ending(Outcome::Unsent),
        Exchange::new("Recent"),
    ]);
    let lost = harness.store(json!([{"Open": CONFIRMATION}, {"Create": second}])).await;
    github.assert_exhausted();
    assert_eq!(lost[1], json!({"Err": {"Uncertain": null}}));
    github.expect_served(&["Resolve", "Resolve", "Recent", "Resolve", "Create", "Issue"]);
    let retried = harness.store(json!([{"Open": CONFIRMATION}, {"Create": second}])).await;
    github.assert_exhausted();
    assert_eq!(retried[1], saved(3, &json!("created/none"), &second));

    // a create that landed while its reply was lost, retried: the issue is
    // the change, and nothing is created again
    let third = request("orders", "Count exported orders", "Third note.");
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Create").ending(Outcome::Lost),
        Exchange::new("Recent").ending(Outcome::Unsent),
    ]);
    let unknown = harness.store(json!([{"Open": CONFIRMATION}, {"Create": third}])).await;
    github.assert_exhausted();
    assert_eq!(unknown[1], json!({"Err": {"Uncertain": null}}));
    github.expect_served(&["Resolve", "Resolve", "Recent", "Issue"]);
    let settled = harness.store(json!([{"Open": CONFIRMATION}, {"Create": third}])).await;
    github.assert_exhausted();
    assert_eq!(settled[1], saved(4, &json!("created/none"), &third));
    github.model(|model| assert_eq!(model.issues.len(), 4, "no issue created twice"));

    refined_before_retry(&harness, &github, &first).await;

    // an edit whose reply is lost, landed: the history shows it
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Lost),
        Exchange::new("Issue"),
    ]);
    let edited = harness
        .store(json!([{"Open": CONFIRMATION}, {"Update": [2, "created/none", second]}]))
        .await;
    github.assert_exhausted();
    assert_eq!(edited[1]["Ok"]["entry"]["request"], second);

    // an edit whose reply is lost, unsent: uncertain; the next write finds
    // it never landed, then writes once from a fresh read
    let version = edited[1]["Ok"]["entry"]["version"].clone();
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Unsent),
        Exchange::new("Issue"),
    ]);
    let unsent =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [2, version, first]}])).await;
    github.assert_exhausted();
    assert_eq!(unsent[1], json!({"Err": {"Uncertain": 2}}));
    github.expect_served(&["Resolve", "Resolve", "Issue", "Issue", "Update", "Issue"]);
    let rewritten =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [2, version, first]}])).await;
    github.assert_exhausted();
    assert_eq!(rewritten[1]["Ok"]["entry"]["request"], first);

    // a read-back that does not hold the body sent: the write never landed,
    // and someone edited the summary before the store could read
    let version = rewritten[1]["Ok"]["entry"]["version"].clone();
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Unsent),
        Exchange::new("Issue").after(|model, _| {
            let body = model.issues[&2].body.replace("## Intent", "## Erin's intent");
            model.edit(2, "erin", &body);
        }),
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
    ]);
    let mismatch =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [2, version, second]}])).await;
    let stale =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [2, version, second]}])).await;
    github.assert_exhausted();
    assert_eq!(mismatch[1], json!({"Err": {"Uncertain": 2}}));
    assert_eq!(stale[1], json!({"Err": "Conflict"}));
}

// A creation whose reply and recovery read are lost, then refined by a
// teammate before the retry: the retry finds the issue by its created body.
async fn refined_before_retry(harness: &Harness, github: &Scripted, first: &Value) {
    // a create that landed while its reply was lost, then refined by a
    // teammate before the retry, whose write settles nothing of it: the
    // retry finds the issue by the body it was created with
    let fourth = request("orders", "Count exported orders", "Fourth note.");
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Create").ending(Outcome::Lost),
        Exchange::new("Recent").ending(Outcome::Unsent),
    ]);
    let unknown = harness.store(json!([{"Open": CONFIRMATION}, {"Create": fourth}])).await;
    github.assert_exhausted();
    assert_eq!(unknown[1], json!({"Err": {"Uncertain": null}}));
    let version = harness.version(github, 5).await;
    github.expect_served(&["Resolve", "Resolve", "Issue", "Update", "Issue"]);
    let refined =
        harness.store(json!([{"Open": CONFIRMATION}, {"Update": [5, version, first]}])).await;
    github.assert_exhausted();
    let refined = &refined[1]["Ok"]["entry"];
    assert_eq!(&refined["request"], first);
    github.expect_served(&["Resolve", "Resolve", "Recent", "Issue"]);
    let retried = harness.store(json!([{"Open": CONFIRMATION}, {"Create": fourth}])).await;
    github.assert_exhausted();
    assert_eq!(&retried[1]["Ok"]["entry"], refined);
    github.model(|model| assert_eq!(model.issues.len(), 5, "no issue created twice"));
}
