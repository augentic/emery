//! The GitHub change store under the production runtime, over a strict scripted GitHub.
//!
//! Each run deploys the production manifest and host wiring. The change host
//! opens the real GitHub store over a [`Scripted`] transport and scratch
//! storage for its journal, and a build reads its target over a hermetic Git.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use emery_adapter::source::{Claim, ClaimKind, Evidence};
use emery_toolchain_host::WasiToolchain;
use omnia::{Connect as _, ExitStatus, HostCtx, ManifestSource, Provides, SourceSpec};
use omnia_filesystem::Client;
use omnia_test::host::{Backends, Deployment, Run, Scratch, scratch};
use omnia_wasi_blobstore::WasiBlobStore;
use omnia_wasi_keyvalue::WasiKeyValue;
use omnia_wasi_model::WasiModel;
use omnia_wasi_mounts::WasiMounts;
use omnia_wasi_otel::WasiOtel;
use omnia_wasi_vcs::WasiVcs;
use serde_json::{Value, json};
use test_programs::script::{CombinedScript, EvidenceScript, MOUNT, STATE};
use test_programs::{ADAPTER_SCRIPT_SOURCE, RUNTIME_STORE};

#[path = "support/envelope.rs"]
mod envelope;
#[path = "journey/fixtures.rs"]
mod fixtures;
#[path = "support/github.rs"]
mod github;
#[path = "support/guest.rs"]
mod guest;
#[path = "support/layout.rs"]
mod layout;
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
// The `[change]` table selecting the GitHub store over the scripted repository.
const GITHUB_STORE: &str = "[change]\nstore = \"github\"\nrepository = \"disposable/sandbox\"\n";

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

impl Provides<WasiMounts> for Bundle {
    fn borrow(&mut self) -> <WasiMounts as HostCtx>::Borrow<'_> {
        &WasiMounts
    }
}

impl Provides<WasiToolchain> for Bundle {
    fn borrow(&mut self) -> <WasiToolchain as HostCtx>::Borrow<'_> {
        &WasiToolchain
    }
}

// A git with the suite's own configuration alone: an identity, no hooks
// and no signing, whatever the machine configures.
struct Git {
    root: Scratch,
}

impl Git {
    fn new() -> Self {
        let root = scratch();
        root.write(
            "gitconfig",
            "[user]\n\tname = Emery Test\n\temail = test@emery.invalid\n\
             [init]\n\tdefaultBranch = main\n\
             [commit]\n\tgpgsign = false\n\
             [core]\n\thooksPath = /dev/null\n",
        );
        let wrapper = root.path().join("git");
        fs::write(
            &wrapper,
            "#!/bin/sh\nunset $(git rev-parse --local-env-vars)\n\
             export GIT_CONFIG_GLOBAL=\"${0%/*}/gitconfig\" GIT_CONFIG_NOSYSTEM=1\nexec git \"$@\"\n",
        )
        .unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
        Self { root }
    }

    fn binary(&self) -> PathBuf {
        self.root.path().join("git")
    }

    fn run(&self, at: &Path, args: &[&str]) -> String {
        let output = Command::new(self.binary()).arg("-C").arg(at).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }
}

// One project over one scripted repository, whose runs share the journal.
struct Harness {
    project: Scratch,
    store: Scratch,
    git: Git,
    bundle: Bundle,
}

impl Harness {
    // A project of the target `orders` keeping its changes in `github`.
    async fn new(github: &Scripted) -> Self {
        Self::configured(github, &project("orders", GITHUB_STORE)).await
    }

    // A project whose `emery.toml` is `file`.
    async fn configured(github: &Scripted, file: &str) -> Self {
        let project = scratch();
        project.write("emery.toml", file);
        let storage = Client::open(project.path().join(".emery/storage")).unwrap();
        let git = Git::new();
        let client = omnia_git::Client::connect_with(omnia_git::ConnectOptions {
            binary: git.binary().to_str().unwrap().to_owned(),
            unbounded: false,
            mirrors: None,
            timeout_secs: 60,
            max_output_bytes: 1 << 20,
        })
        .await
        .unwrap();
        let real = Backends::defaults().await.vcs(client);
        Self {
            project,
            store: scratch(),
            git,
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

    // The review `emery show change` prints of change `id`.
    async fn review(&self, id: u64) -> Value {
        let run = self.cli(&["emery", "--format", "json", "show", "change", &id.to_string()]).await;
        assert_eq!(
            run.status,
            ExitStatus::SUCCESS,
            "stdout: {}\nstderr: {}",
            run.stdout,
            run.stderr
        );
        let review: Value = serde_json::from_str(&run.stdout).unwrap();
        review["document"].clone()
    }

    // Where the engine keeps the repository of `target`.
    fn repository(&self, target: &str) -> PathBuf {
        self.project.path().join(".emery/vcs/repos").join(target)
    }

    // The version of change `id` the store reads now.
    async fn version(&self, github: &Scripted, id: u64) -> Value {
        github.expect_served(&["Resolve", "Issue"]);
        let read = self.store(json!([{"Read": id}])).await;
        read[0]["Ok"]["entry"]["version"].clone()
    }
}

// The project file of `target`, whose change store `change` selects, the
// local one when empty.
fn project(target: &str, change: &str) -> String {
    format!("[target]\nname = \"{target}\"\nadapter = \"acme:target@0.1.0\"\n\n{change}")
}

// A request adding one requirement to `target`.
fn request(target: &str, title: &str, intent: &str) -> Value {
    json!({
        "target": target,
        "authored-at": "0123456789abcdef0123456789abcdef01234567",
        "title": title,
        "intent": intent,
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
            "description": "Report the count.", "records": ["REQ-NEW-1"]}],
        "citations": [],
    })
}

// The entry a run answers for `request`, saved as change `id` at `version`.
fn saved(id: u64, version: &Value, request: &Value) -> Value {
    json!({"Ok": {"open": true, "entry": {
        "id": id, "version": version, "state": "Open", "request": request,
        "digest": digest(request), "milestone_of": null,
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
    let count = request(
        "orders",
        "Count exported orders",
        "Show how many orders a JSON export returns, including zero.",
    );
    let billing = request("billing", "Bill monthly", "Another target.");

    shipped(&harness).await;
    let later = request("orders", "Schedule exports", "Export every day.");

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
    assert_eq!(refined[8], json!({"Err": "Denied"}), "opened to edit, the store completes nothing");
    github.model(|model| {
        assert_eq!(model.issues[&3].title, "Schedule exports");
        assert!(!model.issues[&5].open, "an abandoned change's issue is closed");
    });

    limits(&harness, &github, version, &count).await;
    emery_change(&harness, &github).await;
}

// The shipped runtime refuses to write to GitHub, a completion included,
// before it asks GitHub anything.
async fn shipped(harness: &Harness) {
    for access in [
        Access::Edit(Some(CONFIRMATION.to_owned())),
        Access::Deliver(Some(CONFIRMATION.to_owned())),
    ] {
        let shipped = ChangeClient::open(
            &harness.bundle.storage,
            "github".to_owned(),
            Some(REPOSITORY.to_owned()),
            access,
        )
        .await;
        let Err(Failure::Invalid(reason)) = shipped else {
            panic!("the shipped runtime opened GitHub to write")
        };
        assert!(reason.contains("does not write them yet"), "{reason}");
    }
}

// The size GitHub accepts, a destination that changes after confirmation,
// and access GitHub refuses, each refusing the write.
async fn limits(harness: &Harness, github: &Scripted, version: &Value, count: &Value) {
    // the body GitHub accepts, in characters, at its limit and one over it
    let (exact, over) = sized(harness, github).await;
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    github.expect_served(&["Resolve", "Issue", "Update", "Issue", "Issue"]);
    let delivery = json!({"id": 7, "digest": digest(&exact), "proposal": "a".repeat(64),
        "commit": "b".repeat(64)});
    let limits = harness
        .store(json!([
            {"Open": CONFIRMATION}, {"Create": over}, {"Create": exact},
            {"Deliver": CONFIRMATION}, {"Complete": [delivery, "created/none"]}, {"Read": 7},
        ]))
        .await;
    github.assert_exhausted();
    assert_eq!(
        limits[1],
        json!({"Err": {"TooLarge": {"actual": 65_537, "maximum": 65_536, "unit": "Characters"}}})
    );
    assert_eq!(limits[2]["Ok"]["entry"]["id"], 7);
    assert_eq!(limits[4], json!({"Ok": null}));
    assert_eq!(limits[5]["Ok"]["entry"]["state"], json!({"Completed": delivery}));
    // the change's number is nine digits shorter than the longest GitHub gives
    github.model(|model| assert_eq!(model.issues[&7].body.chars().count(), 65_536 - 9));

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

    // a change file naming only sources writes to the project's repository
    harness.project.write("changes/count.toml", "[[source]]\nadapter = \"acme:source@0.1.0\"\n");
    github.expect([Exchange::new("Resolve").after(|_, variables| {
        assert_eq!(
            (&variables["owner"], &variables["name"]),
            (&json!("disposable"), &json!("sandbox"))
        );
    })]);
    let run = harness
        .cli(&["emery", "--format", "json", "change", "--config", "changes/count.toml"])
        .await;
    refused(&run, 1, "destination-unconfirmed");
    github.assert_exhausted();

    github.expect_served(&["Resolve"]);
    let run = harness.cli(&["emery", "--format", "json", "change", "3", "--abandon"]).await;
    let envelope = refused(&run, 1, "destination-unconfirmed");
    let message = envelope["message"].as_str().unwrap();
    assert!(message.contains("a private repository"), "{envelope}");
    assert!(message.contains(&format!("confirm it as `{CONFIRMATION}`")), "{envelope}");
    assert!(envelope["hint"].as_str().unwrap().contains("who can see"), "{envelope}");

    github.expect_served(&["Resolve"]);
    let wrong = harness
        .cli(&["emery", "--format", "json", "change", "3", "--abandon", "--confirm", "x"])
        .await;
    let envelope = refused(&wrong, 1, "destination-unconfirmed");
    assert!(
        envelope["message"].as_str().unwrap().contains("The confirmation `x` does not name it")
    );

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

// Two requests whose issue bodies, completed by the longest delivery, are
// exactly GitHub's limit and one over, padded with four-byte characters:
// each counts once in the summary and once in the request, and a quote
// counts once and then escaped twice.
async fn sized(harness: &Harness, github: &Scripted) -> (Value, Value) {
    let probe = request("orders", "Measure", "🌿");
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    let measured = harness.store(json!([{"Open": CONFIRMATION}, {"Create": probe}])).await;
    let id = measured[1]["Ok"]["entry"]["id"].as_u64().unwrap();
    let length = github.model(|model| model.issues[&id].body.chars().count());
    let padded = |total: usize| {
        let gap = total - length;
        let intent =
            format!("{}{}", "🌿".repeat(1 + (gap - 3 * (gap % 2)) / 2), "\"".repeat(gap % 2));
        request("orders", "Measure", &intent)
    };
    // completing a new change by the longest delivery adds 414 characters:
    // the delivery for `Open` in the payload, and its commit and proposal in
    // the summary
    (padded(65_122), padded(65_123))
}

// The first change of a mid-sized service, adding its whole specification,
// fits one issue as it would stand completed.
#[tokio::test]
async fn first_change_fits() {
    let github = Scripted::new(&[]);
    let harness = Harness::new(&github).await;
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    let created = harness.store(json!([{"Open": CONFIRMATION}, {"Create": first_change()}])).await;
    assert_eq!(created[1]["Ok"]["entry"]["id"], 1, "{}", created[1]);
    github.assert_exhausted();
}

// The summary names what a change touches and leaves each text the request
// holds at length to the request: a work item's description, a title that
// only repeats the intent, and each record's statement or definition.
#[tokio::test]
async fn summary_repeats_nothing() {
    let github = Scripted::new(&[]);
    let harness = Harness::new(&github).await;
    let intent = "Count exported orders, including an empty export.";
    let requirement = |statement: &str| {
        json!({"id": "REQ-001", "subject": "orders.export-count", "statement": statement,
            "scenarios": [{"id": "SCN-001", "name": "Count two orders",
                "given": ["two orders are visible"], "when": "the operator exports",
                "then": ["the export reports 2"]}]})
    };
    let csv = json!({"id": "CON-001", "name": "CSV export layout",
        "description": "The columns of a CSV export.", "requirements": [],
        "content": "| id | total |\n| --- | --- |\n"});
    let decision = json!({"id": "ADR-NEW-1", "title": "Count in the database",
        "context": "Exports can be large.", "decision": "Count with one query.",
        "consequences": []});
    let request = json!({
        "target": "orders",
        "authored-at": "0123456789abcdef0123456789abcdef01234567",
        "title": intent,
        "intent": intent,
        "base": {"requirements": [requirement("An operator sees an export.")],
            "decisions": [], "contracts": [csv]},
        "proposed": {"requirements": [requirement("An operator sees how many orders.")],
            "decisions": [decision], "contracts": []},
        "work-items": [
            {"id": "item-1", "title": intent, "description": "Report the count, even zero.",
                "records": ["REQ-001", "ADR-NEW-1"]},
            {"id": "item-2", "title": "Retire the CSV layout",
                "description": "JSON replaces it.", "records": ["CON-001"]},
        ],
        "citations": [],
    });
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    let created = harness.store(json!([{"Open": CONFIRMATION}, {"Create": request}])).await;
    assert_eq!(created[1]["Ok"]["entry"]["id"], 1, "{}", created[1]);
    github.assert_exhausted();

    let body = github.model(|model| model.issues[&1].body.clone());
    let (summary, _) = body.split_once("\n<!-- emery-change ").unwrap();
    assert_eq!(
        summary,
        "> [!NOTE]\n> Emery keeps a change request in this issue. Refine it with `emery change` \
         and this issue's number. Comments and edits to this text never change the request.\n\
         \n**Target:** `orders` · **State:** open\n\
         \n## Intent\n\nCount exported orders, including an empty export.\n\
         \n## Work items\n\n\
         - **item-1** Records: `REQ-001`, `ADR-NEW-1`.\n\
         - **item-2: Retire the CSV layout** Records: `CON-001`.\n\
         \n## Records\n\n\
         - `REQ-001` changed: orders.export-count\n\
         - `ADR-NEW-1` added: Count in the database\n\
         - `CON-001` retired: CSV export layout\n"
    );
}

// A new target's first change: 36 requirements and 8 decisions, one
// citation each, and one work item naming them all. Each field is as long
// as its average across the specification fixtures under
// `design/order-export/` and `tests/journey/delivery/spec/`, rounded up to
// ten, and each list holds at least the most they hold. Consequences, which
// none of them has, are as long as a decision.
fn first_change() -> Value {
    const REQUIREMENTS: usize = 36;
    const SCENARIOS: usize = 3;
    const DECISIONS: usize = 8;
    const SUBJECT: usize = 20;
    const STATEMENT: usize = 80;
    const NAME: usize = 30;
    const GIVEN: usize = 40;
    const WHEN: usize = 40;
    const THEN: usize = 60;
    const TITLE: usize = 30;
    const CONTEXT: usize = 60;
    const DECISION: usize = 80;
    // the author's words: a title line, then a paragraph
    const HEADLINE: usize = 80;
    const PARAGRAPH: usize = 240;

    let requirements: Vec<Value> = (1..=REQUIREMENTS)
        .map(|n| {
            let scenarios: Vec<Value> = (1..=SCENARIOS)
                .map(|s| {
                    let at = format!("REQ-NEW-{n} SCN-{s:03}");
                    json!({"id": format!("SCN-{s:03}"), "name": prose(&at, NAME),
                        "given": [prose(&at, GIVEN), prose(&at, GIVEN)],
                        "when": prose(&at, WHEN),
                        "then": [prose(&at, THEN), prose(&at, THEN)]})
                })
                .collect();
            let stem = "orders.behaviour-";
            let subject = format!("{stem}{n:0width$}", width = SUBJECT - stem.len());
            json!({"id": format!("REQ-NEW-{n}"), "subject": subject,
                "statement": prose(&format!("REQ-NEW-{n}"), STATEMENT), "scenarios": scenarios})
        })
        .collect();
    let decisions: Vec<Value> = (1..=DECISIONS)
        .map(|n| {
            let at = format!("ADR-NEW-{n}");
            json!({"id": at, "title": prose(&at, TITLE), "context": prose(&at, CONTEXT),
                "decision": prose(&at, DECISION),
                "consequences": [prose(&at, DECISION), prose(&at, DECISION)]})
        })
        .collect();
    let ids: Vec<Value> =
        requirements.iter().chain(&decisions).map(|record| record["id"].clone()).collect();
    let citations: Vec<Value> = (1..)
        .zip(&ids)
        .map(|(n, id)| {
            json!({"record-id": id, "source": "typescript", "claim": format!("claim-{n}"),
                "path": "src/services/orders.ts#L40-L60"})
        })
        .collect();
    let title = prose("Specify", HEADLINE);
    let intent = format!("{title}\n{}", prose("Cover", PARAGRAPH));
    json!({
        "target": "orders",
        "authored-at": "0123456789abcdef0123456789abcdef01234567",
        "title": title,
        "intent": intent,
        "base": {"requirements": [], "decisions": [], "contracts": []},
        "proposed": {"requirements": requirements, "decisions": decisions, "contracts": []},
        "work-items": [{"id": "item-1", "title": title, "description": intent,
            "records": ids}],
        "citations": citations,
    })
}

// `length` characters of plain prose opening with `label`.
fn prose(label: &str, length: usize) -> String {
    let filler = " an operator places an order and sees its total";
    label.chars().chain(filler.chars().cycle()).take(length).collect()
}

// A credential in the author's words is refused once the request is
// drafted, before the confirmed store is asked to write: GitHub resolves the
// repository when the store opens, and nothing else.
#[tokio::test]
async fn secret_never_written() {
    const AWS_KEY: &str = "AKIAABCDEFGHIJKLMNOP";
    let github = Scripted::new(&[]);
    let harness = Harness::new(&github).await;
    let contracts = layout::laid_out(&json!({"contracts": []}));
    seeded(&harness, "orders", [ORDERS_SPEC, ORDERS_DESIGN, &contracts]);

    // a scripted source withdrawing the CSV export, which no model turn drafts
    let retire = Claim::new(ClaimKind::Retire)
        .with_id("orders.export-csv")
        .with_extra("statement", "Retire CSV order export.");
    let mut script = CombinedScript::default();
    script
        .source
        .evidence
        .insert("intent".to_owned(), EvidenceScript::Ok(Evidence { claims: vec![retire] }));
    let state = format!("{MOUNT}/{STATE}");
    harness.project.write(&state, serde_json::to_vec(&script).unwrap());
    fs::copy(ADAPTER_SCRIPT_SOURCE, harness.store.path().join("acme_intent@1.0.0.wasm")).unwrap();

    github.expect_served(&["Resolve"]);
    let words = format!("acme:intent@1.0.0=Retire CSV export; deploy with {AWS_KEY}.");
    let run = harness
        .cli(&["emery", "--format", "json", "change", "-d", &words, "--confirm", CONFIRMATION])
        .await;

    let envelope = refused(&run, 1, "secret-detected");
    github.assert_exhausted();
    assert!(!envelope.to_string().contains(AWS_KEY), "{envelope}");
    github.model(|model| assert!(model.issues.is_empty(), "no issue is created"));
}

#[tokio::test]
async fn github_reconciliation_preflight() {
    let github = Scripted::new(&[]);
    let harness = Harness::new(&github).await;
    let change = request("orders", "Count exported orders", "A note.");
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    let created = harness.store(json!([{"Open": CONFIRMATION}, {"Create": change}])).await;
    let original = &created[1]["Ok"]["entry"];
    assert_eq!(original["request"], change);
    let body = github.model(|model| model.issues[&1].body.clone());

    github.expect_served(&["Resolve"]);
    let run = harness
        .cli(&[
            "emery",
            "--format",
            "json",
            "change",
            "1",
            "--reconcile",
            "acme:intent@1.0.0",
            "--confirm",
            CONFIRMATION,
        ])
        .await;
    let refusal = refused(&run, 1, "change-reconcile-unsupported");
    assert!(refusal["hint"].as_str().unwrap().contains("conditional updates"));
    github.assert_exhausted();
    github.model(|model| assert_eq!(model.issues[&1].body, body));
    github.expect_served(&["Resolve", "Issue"]);
    let read = harness.store(json!([{"Read": 1}])).await;
    assert_eq!(&read[0]["Ok"]["entry"], original);
    github.assert_exhausted();
}

// The GitHub store keeps no milestones yet, so `--milestone` is refused
// before any write, and the change it would divide stands as it was.
#[tokio::test]
async fn milestone_github() {
    let github = Scripted::new(&[]);
    let file = project("orders", &format!("{GITHUB_STORE}\n[plan]\nbudget = 1\n"));
    let harness = Harness::configured(&github, &file).await;
    let (_, base) = kept(&harness);
    let mut larger = authored(&base, "orders.export-count", "An operator sees the count.");
    let mut ready = larger["proposed"]["requirements"][0].clone();
    ready["id"] = json!("REQ-NEW-2");
    ready["subject"] = json!("health.ready");
    larger["proposed"]["requirements"].as_array_mut().unwrap().push(ready);
    larger["work-items"][0]["records"] = json!(["REQ-NEW-1", "REQ-NEW-2"]);
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    harness.store(json!([{"Open": CONFIRMATION}, {"Create": larger}])).await;
    github.assert_exhausted();
    let body = github.model(|model| model.issues[&1].body.clone());

    github.expect_served(&["Resolve", "Issue"]);
    let run = harness
        .cli(&[
            "emery",
            "--format",
            "json",
            "change",
            "1",
            "--milestone",
            "--confirm",
            CONFIRMATION,
        ])
        .await;
    let refusal = refused(&run, 1, "bad_request");
    let message = refusal["message"].as_str().unwrap();
    assert!(message.contains("cannot open a milestone of change 1"), "{refusal}");
    assert!(message.contains("keeps no milestones yet"), "{refusal}");
    github.assert_exhausted();
    github.model(|model| {
        assert_eq!(model.issues.len(), 1, "no issue is created");
        assert_eq!(model.issues[&1].body, body);
    });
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

// The target's repository the engine keeps under the project, and its result branch.
const TARGET_REPO: &str = ".emery/vcs/repos/orders";
const BRANCH: &str = "emery/orders";

// A build that published but did not complete its change completes it
// alone when run again, held to the version it built: lost replies,
// competing edits and refusals never rebuild, move the result branch, or
// complete a newer version.
#[tokio::test]
async fn github_change_completion() {
    let github = Scripted::new(&[]);
    let harness = Harness::new(&github).await;
    completion_rules(&harness, &github).await;
    completion_recovered(&harness, &github).await;
    completion_contested(&harness, &github).await;
    resumed_builds(&harness, &github).await;
}

// The store completes an open change at the version read, once, and
// repeating that completion writes nothing; anything else is refused.
async fn completion_rules(harness: &Harness, github: &Scripted) {
    let count = request("orders", "Count exported orders", "First note.");
    let other = request("orders", "Count exported orders", "Another note.");
    let created_at = json!("created/none");
    github.expect_served(&["Resolve", "Resolve"]);
    github.expect_served(&["Resolve", "Create", "Issue"].repeat(7));
    let mut seven = vec![json!({"Open": CONFIRMATION})];
    seven.extend(std::iter::repeat_n(json!({"Create": count}), 7));
    let created = harness.store(json!(seven)).await;
    github.assert_exhausted();
    assert_eq!(created[7]["Ok"]["entry"]["id"], 7);

    // writing needs the destination's confirmation, and opened to deliver,
    // the store completes alone
    let delivery = |id: u64, proposal: &str| {
        json!({"id": id, "digest": digest(&count), "proposal": proposal.repeat(64),
            "commit": "b".repeat(40)})
    };
    let mismatched = json!({"id": 1, "digest": digest(&other), "proposal": "a".repeat(64),
        "commit": "b".repeat(40)});
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Issue", "Issue"]);
    github.expect_served(&["Issue", "Update", "Issue", "Issue", "Issue", "Issue"]);
    let completed = harness
        .store(json!([
            {"Deliver": null}, {"Deliver": CONFIRMATION}, {"Create": count},
            {"Abandon": [1, created_at]}, {"Complete": [mismatched, created_at]},
            {"Complete": [delivery(1, "a"), "N_1/none"]}, {"Complete": [delivery(1, "a"), created_at]},
            {"Read": 1}, {"Complete": [delivery(1, "a"), created_at]},
            {"Complete": [delivery(1, "c"), created_at]},
        ]))
        .await;
    github.assert_exhausted();
    assert_eq!(completed[0]["Err"]["Unconfirmed"]["confirmation"], CONFIRMATION);
    assert_eq!(completed[1], json!({"Ok": null}));
    assert_eq!(completed[2], json!({"Err": "Denied"}));
    assert_eq!(completed[3], json!({"Err": "Denied"}));
    assert_eq!(completed[4], json!({"Err": "Conflict"}), "another request's digest");
    assert_eq!(completed[5], json!({"Err": "Conflict"}), "a version not read");
    assert_eq!(completed[6], json!({"Ok": null}));
    assert_eq!(completed[7]["Ok"]["entry"]["state"], json!({"Completed": delivery(1, "a")}));
    assert_eq!(completed[7]["Ok"]["open"], false);
    assert_eq!(completed[8], json!({"Ok": null}), "the version completion followed");
    assert_eq!(completed[9], json!({"Err": "Conflict"}), "another delivery");
    let (open, body) = github.model(|model| (model.issues[&1].open, model.issues[&1].body.clone()));
    assert!(!open, "a completed change's issue is closed");
    let line = format!(
        "**State:** completed by commit `{}`, proposal `{}`",
        "b".repeat(40),
        "a".repeat(64)
    );
    assert!(body.contains(&line), "{body}");

    // the version completion left writes nothing either
    let version = &completed[7]["Ok"]["entry"]["version"];
    github.expect_served(&["Resolve", "Resolve", "Issue"]);
    let again = harness
        .store(json!([{"Deliver": CONFIRMATION}, {"Complete": [delivery(1, "a"), version]}]))
        .await;
    github.assert_exhausted();
    assert_eq!(again[1], json!({"Ok": null}));

    // retitled by hand, then completed, which restores the request's title:
    // repeating it at either version still writes nothing
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    harness.store(json!([{"Open": CONFIRMATION}, {"Create": count}])).await;
    github.model(|model| model.rename(8, "alice", "Renamed by hand"));
    let retitled = harness.version(github, 8).await;
    github.expect_served(&["Resolve", "Resolve", "Issue", "Update", "Issue", "Issue"]);
    let renamed = harness
        .store(json!([{"Deliver": CONFIRMATION}, {"Complete": [delivery(8, "a"), retitled]},
            {"Read": 8}]))
        .await;
    let version = &renamed[2]["Ok"]["entry"]["version"];
    github.expect_served(&["Resolve", "Resolve", "Issue", "Issue"]);
    let repeated = harness
        .store(json!([{"Deliver": CONFIRMATION}, {"Complete": [delivery(8, "a"), retitled]},
            {"Complete": [delivery(8, "a"), version]}]))
        .await;
    github.assert_exhausted();
    assert_eq!(renamed[1], json!({"Ok": null}));
    assert_eq!((&repeated[1], &repeated[2]), (&json!({"Ok": null}), &json!({"Ok": null})));
    github.model(|model| assert_eq!(model.issues[&8].title, "Count exported orders"));
}

// A completion whose reply is lost is settled from the history: one that
// landed is never written again, one that did not is written once.
async fn completion_recovered(harness: &Harness, github: &Scripted) {
    let count = request("orders", "Count exported orders", "First note.");
    let delivery = |id: u64| {
        json!({"id": id, "digest": digest(&count), "proposal": "a".repeat(64),
            "commit": "b".repeat(40)})
    };
    let complete =
        |id: u64| json!([{"Deliver": CONFIRMATION}, {"Complete": [delivery(id), "created/none"]}]);

    // landed, its reply and read-back lost: the retry finds it and writes nothing
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Lost),
        Exchange::new("Issue").ending(Outcome::Unsent),
    ]);
    let lost = harness.store(complete(2)).await;
    github.assert_exhausted();
    assert_eq!(lost[1], json!({"Err": {"Uncertain": 2}}));
    github.expect_served(&["Resolve", "Resolve", "Issue", "Issue"]);
    let retried = harness.store(complete(2)).await;
    github.assert_exhausted();
    assert_eq!(retried[1], json!({"Ok": null}));

    // never sent: the retry finds nothing landed and writes once
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Unsent),
        Exchange::new("Issue"),
    ]);
    let unsent = harness.store(complete(3)).await;
    github.assert_exhausted();
    assert_eq!(unsent[1], json!({"Err": {"Uncertain": 3}}));
    github.expect_served(&["Resolve", "Resolve", "Issue", "Issue", "Update", "Issue"]);
    let written = harness.store(complete(3)).await;
    github.assert_exhausted();
    assert_eq!(written[1], json!({"Ok": null}));
    github.model(|model| assert!(!model.issues[&2].open && !model.issues[&3].open));
}

// Closing an issue by hand moves its version and never completes or
// withdraws its change; a close or withdrawal that comes between the
// store's read and its write is named; refused access leaves it open.
async fn completion_contested(harness: &Harness, github: &Scripted) {
    let count = request("orders", "Count exported orders", "First note.");
    let created_at = json!("created/none");
    let delivery = |id: u64| {
        json!({"id": id, "digest": digest(&count), "proposal": "a".repeat(64),
            "commit": "b".repeat(40)})
    };
    github.model(|model| model.close(4, "alice"));
    let closed = harness.version(github, 4).await;
    assert_ne!(closed, created_at);
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update"),
        Exchange::new("Issue"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(|model, _| model.close(5, "bob")),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Status(403)),
        Exchange::new("Issue"),
    ]);
    let contested = harness
        .store(json!([
            {"Open": CONFIRMATION}, {"Abandon": [6, created_at]}, {"Deliver": CONFIRMATION},
            {"Complete": [delivery(4), created_at]}, {"Complete": [delivery(4), closed]},
            {"Complete": [delivery(5), created_at]}, {"Complete": [delivery(6), created_at]},
            {"Complete": [delivery(7), created_at]}, {"Read": 4},
        ]))
        .await;
    github.assert_exhausted();
    assert_eq!(contested[1], json!({"Ok": null}));
    assert_eq!(contested[3], json!({"Err": "Conflict"}), "the hand close moved the version");
    assert_eq!(contested[4], json!({"Ok": null}));
    let over = &contested[5]["Err"]["Overwritten"];
    assert_eq!(
        (&over["change"], &over["event"], &over["actor"]),
        (&json!(5), &json!("Closed"), &json!("bob"))
    );
    assert_eq!(contested[6], json!({"Err": "Conflict"}), "a withdrawn change");
    assert_eq!(contested[7], json!({"Err": "Denied"}));
    assert_eq!(contested[8]["Ok"]["entry"]["state"], json!({"Completed": delivery(4)}));
    github.model(|model| {
        assert!(!model.issues[&4].open, "completing a hand-closed issue never reopens it");
        assert!(model.issues[&7].open, "a refused completion leaves the issue open");
    });
}

// A request adding the requirement `subject` to `orders`, first reconciled at `base`.
fn authored(base: &str, subject: &str, statement: &str) -> Value {
    let mut request = request("orders", "Count exported orders", "A note.");
    request["authored-at"] = json!(base);
    request["proposed"]["requirements"][0]["subject"] = json!(subject);
    request["proposed"]["requirements"][0]["statement"] = json!(statement);
    request
}

// The target's repository, holding an empty specification at one commit on
// `main`, and that commit.
fn kept(harness: &Harness) -> (PathBuf, String) {
    let documents =
        ["requirements", "decisions", "contracts"].map(|key| layout::laid_out(&json!({key: []})));
    let base = seeded(harness, "orders", documents.each_ref().map(Vec::as_slice));
    (harness.project.path().join(TARGET_REPO), base)
}

// The repository of `target`, holding `documents` as `spec.json`,
// `design.json` and `contracts.json` at one commit on `main`, and that
// commit.
fn seeded(harness: &Harness, target: &str, documents: [&[u8]; 3]) -> String {
    let repo = harness.repository(target);
    fs::create_dir_all(repo.join("spec")).unwrap();
    for (name, bytes) in ["spec.json", "design.json", "contracts.json"].into_iter().zip(documents) {
        fs::write(repo.join("spec").join(name), bytes).unwrap();
    }
    harness.git.run(&repo, &["init", "--quiet"]);
    harness.git.run(&repo, &["add", "--all"]);
    let message = format!("Start target {target}");
    harness.git.run(&repo, &["commit", "--quiet", "--message", &message]);
    harness.git.run(&repo, &["rev-parse", "HEAD"])
}

// Publishes what a build of change `id`, holding `request`, commits, as a
// build that stopped before completing the change leaves it: the proposal
// `emery show change` reviews over what is current, with the receipt of the
// version read, on the result branch. Answers the proposal and the commit.
async fn published(
    harness: &Harness, github: &Scripted, id: u64, request: &Value,
) -> (String, String) {
    github.expect_served(&["Resolve", "Issue"]);
    let document = harness.review(id).await;
    github.assert_exhausted();
    let commit = publish(harness, "github", id, request, &document);
    (document["proposal"].as_str().unwrap().to_owned(), commit)
}

// Commits the proposal `document` reviews as a build of change `id`,
// holding `request`, in the change store `store` would, and moves the
// result branch to it. Answers the commit.
fn publish(harness: &Harness, store: &str, id: u64, request: &Value, document: &Value) -> String {
    let proposal = document["proposal"].as_str().unwrap();
    let (git, repo) = (&harness.git, harness.project.path().join(TARGET_REPO));
    git.run(&repo, &["checkout", "--quiet", "--detach", document["base"].as_str().unwrap()]);
    for (name, key) in
        [("spec.json", "spec"), ("design.json", "design"), ("contracts.json", "contracts")]
    {
        fs::write(repo.join("spec").join(name), layout::laid_out(&document[key])).unwrap();
    }
    let message = format!(
        "Build proposal {proposal}\n\nEmery-Proposal: {proposal}\nEmery-Store: {store}\n\
         Emery-Change: {id}\nEmery-Request: {}",
        digest(request)
    );
    git.run(&repo, &["commit", "--quiet", "--all", "--message", &message]);
    let commit = git.run(&repo, &["rev-parse", "HEAD"]);
    git.run(&repo, &["branch", "--force", BRANCH, &commit]);
    git.run(&repo, &["checkout", "--quiet", "main"]);
    commit
}

// `emery build` of a change its result branch delivers completes it, and
// only it: no adapter loads, nothing is built, and neither the result
// branch nor the checkout moves.
async fn resumed_builds(harness: &Harness, github: &Scripted) {
    let (repo, base) = kept(harness);
    let standing = || {
        let git = &harness.git;
        [
            git.run(&repo, &["rev-parse", BRANCH]),
            git.run(&repo, &["rev-parse", "HEAD"]),
            git.run(&repo, &["status", "--porcelain"]),
        ]
    };
    let count =
        authored(&base, "orders.export-count", "An operator sees how many orders an export holds.");
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    let created = harness.store(json!([{"Open": CONFIRMATION}, {"Create": count}])).await;
    github.assert_exhausted();
    let id = created[1]["Ok"]["entry"]["id"].as_u64().unwrap();
    let number = id.to_string();
    let (proposal, commit) = published(harness, github, id, &count).await;
    let before = standing();
    let build =
        ["emery", "--format", "json", "build", "--change", &number, "--proposal", &proposal];
    let confirmed = [&build[..], &["--confirm", CONFIRMATION]].concat();

    // completing writes to GitHub, so it needs the destination's confirmation;
    // a confirmation approves no other proposal
    github.expect_served(&["Resolve"]);
    refused(&harness.cli(&build).await, 1, "destination-unconfirmed");
    github.expect_served(&["Resolve", "Issue"]);
    let other = "f".repeat(64);
    let stale = [&build[..6], &["--proposal", &other, "--confirm", CONFIRMATION]].concat();
    let envelope = refused(&harness.cli(&stale).await, 1, "proposal-stale");
    assert!(
        envelope["message"].as_str().unwrap().contains("was delivered as proposal"),
        "{envelope}"
    );
    github.assert_exhausted();

    // regrouped since it was built: the newer version stays open
    let mut regrouped = count.clone();
    regrouped["work-items"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "check", "title": "Check the count",
        "description": "Check it.", "records": ["REQ-NEW-1"]}));
    github.expect_served(&["Resolve", "Resolve", "Issue", "Update", "Issue"]);
    let edited = harness
        .store(json!([{"Open": CONFIRMATION}, {"Update": [id, "created/none", regrouped]}]))
        .await;
    github.expect_served(&["Resolve", "Issue"]);
    let envelope = refused(&harness.cli(&confirmed).await, 5, "change-moved");
    assert!(envelope["message"].as_str().unwrap().contains(&commit), "{envelope}");
    let version = &edited[1]["Ok"]["entry"]["version"];
    github.expect_served(&["Resolve", "Resolve", "Issue", "Update", "Issue"]);
    harness.store(json!([{"Open": CONFIRMATION}, {"Update": [id, version, count]}])).await;
    github.assert_exhausted();

    // GitHub refusing access, then a completion whose reply is lost: each
    // names the published commit and leaves the change to the next run
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Status(403)),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Lost),
        Exchange::new("Issue").ending(Outcome::Unsent),
    ]);
    let denied = refused(&harness.cli(&confirmed).await, 3, "server_error");
    let not_completed =
        format!("published `{commit}` to `{BRANCH}`, but change {id} was not completed");
    assert!(denied["message"].as_str().unwrap().contains(&not_completed), "{denied}");
    let uncertain = refused(&harness.cli(&confirmed).await, 3, "change-uncertain");
    let unknown = format!(
        "published `{commit}` to `{BRANCH}`, but whether change {id} was completed is unknown"
    );
    assert!(uncertain["message"].as_str().unwrap().contains(&unknown), "{uncertain}");
    assert!(uncertain["hint"].as_str().unwrap().contains("re-run the same `emery build`"));
    github.assert_exhausted();

    // the lost completion landed: the retry reports the delivery and writes nothing
    github.expect_served(&["Resolve", "Issue"]);
    let run = harness.cli(&confirmed).await;
    github.assert_exhausted();
    assert_eq!(run.status, ExitStatus::SUCCESS, "stdout: {}\nstderr: {}", run.stdout, run.stderr);
    let report: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(
        (&report["outcome"], &report["result"]),
        (&json!("already-published"), &json!(commit))
    );
    assert_eq!(standing(), before, "nothing built, and nothing moved");

    contested_builds(harness, github, &base).await;
    interrupted_builds(harness, github, &base).await;
    settled_build(harness, github, &base).await;
}

// A new change of the target with the requirement `subject`, published
// as a build that stopped before completing it leaves it. Answers its
// number, the commit published, and the build command that finishes it.
async fn delivered(
    harness: &Harness, github: &Scripted, base: &str, subject: &str, settling: bool,
) -> (u64, String, Vec<String>) {
    let request = authored(base, subject, &format!("An operator sees the {subject} of an export."));
    let settle: &[&str] = if settling { &["Issue"] } else { &[] };
    github.expect_served(
        &[&["Resolve", "Resolve"], settle, &["Resolve", "Create", "Issue"]].concat(),
    );
    let created = harness.store(json!([{"Open": CONFIRMATION}, {"Create": request}])).await;
    github.assert_exhausted();
    let id = created[1]["Ok"]["entry"]["id"].as_u64().unwrap();
    let (proposal, commit) = published(harness, github, id, &request).await;
    let build = ["emery", "--format", "json", "build", "--change", &id.to_string(), "--proposal"]
        .into_iter()
        .map(str::to_owned)
        .chain([proposal, "--confirm".to_owned(), CONFIRMATION.to_owned()])
        .collect();
    (id, commit, build)
}

// The result branch and the head of the target's repository.
fn standing(harness: &Harness) -> [String; 2] {
    let repo = harness.project.path().join(TARGET_REPO);
    let git = &harness.git;
    [git.run(&repo, &["rev-parse", BRANCH]), git.run(&repo, &["rev-parse", "HEAD"])]
}

// Asserts `run` reports the delivery in `commit`, already published.
fn succeeded(run: &Run, commit: &str) {
    assert_eq!(run.status, ExitStatus::SUCCESS, "stdout: {}\nstderr: {}", run.stdout, run.stderr);
    let report: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(
        (&report["outcome"], &report["result"]),
        (&json!("already-published"), &json!(commit))
    );
}

// Runs the `emery` command `args` names.
async fn building(harness: &Harness, args: &[String]) -> Run {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    harness.cli(&args).await
}

// The body of issue `number` with its request abandoned, as `emery change
// --abandon` would leave it.
fn abandoned(model: &github::Model, number: u64) -> String {
    model.issues[&number].body.replace("\"state\":\"Open\"", "\"state\":\"Abandoned\"")
}

// Builds of published changes that another hand withdraws, closes or moves
// as they complete, and completions that never land or cannot show it:
// each names the published commit and moves nothing, and a retry completes
// only what is still open.
async fn contested_builds(harness: &Harness, github: &Scripted, base: &str) {
    // abandoned through Emery: closed to builds, and nothing is written
    let (id, _, build) = delivered(harness, github, base, "export-owner", true).await;
    github.expect_served(&["Resolve", "Resolve", "Issue", "Update", "Issue"]);
    harness.store(json!([{"Open": CONFIRMATION}, {"Abandon": [id, "created/none"]}])).await;
    github.expect_served(&["Resolve", "Issue"]);
    refused(&building(harness, &build).await, 1, "change-closed");
    github.assert_exhausted();

    // abandoned through Emery before the completion's re-read: the
    // abandonment stands, and the change was not completed
    let (id, commit, build) = delivered(harness, github, base, "export-region", false).await;
    let before = standing(harness);
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue").after(move |model, _| {
            let body = abandoned(model, id);
            model.edit(id, "alice", &body);
        }),
    ]);
    let envelope = refused(&building(harness, &build).await, 5, "change-moved");
    let not_completed =
        format!("published `{commit}` to `{BRANCH}`, but change {id} was not completed");
    assert!(envelope["message"].as_str().unwrap().contains(&not_completed), "{envelope}");
    github.assert_exhausted();
    github.model(|model| assert!(model.issues[&id].body.contains("\"state\":\"Abandoned\"")));
    assert_eq!(standing(harness), before);

    // abandoned between that re-read and the write: the completion lands
    // over the abandonment, which is named
    let (id, commit, build) = delivered(harness, github, base, "export-currency", false).await;
    let before = standing(harness);
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(move |model, _| {
            let body = abandoned(model, id);
            model.edit(id, "alice", &body);
            model.close(id, "alice");
        }),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
    ]);
    let envelope = refused(&building(harness, &build).await, 5, "change-overwritten");
    let message = envelope["message"].as_str().unwrap();
    let landed = format!("published `{commit}` to `{BRANCH}` and completed change {id}, but");
    assert!(message.contains(&landed), "{envelope}");
    assert!(message.contains("saved over an edit by `alice`"), "{envelope}");
    assert!(envelope["hint"].as_str().unwrap().contains("the change was completed"), "{envelope}");
    github.assert_exhausted();
    assert_eq!(standing(harness), before);

    // the same race, and the read that would show whether the change was
    // completed is lost: the outcome is unknown, and the retry finds the
    // completion landed and writes nothing
    let (id, commit, build) = delivered(harness, github, base, "export-language", false).await;
    let before = standing(harness);
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(move |model, _| {
            let body = abandoned(model, id);
            model.edit(id, "alice", &body);
            model.close(id, "alice");
        }),
        Exchange::new("Issue"),
        Exchange::new("Issue").ending(Outcome::Unsent),
    ]);
    let envelope = refused(&building(harness, &build).await, 5, "change-overwritten");
    let unknown = format!(
        "published `{commit}` to `{BRANCH}`, but whether change {id} was completed is unknown"
    );
    assert!(envelope["message"].as_str().unwrap().contains(&unknown), "{envelope}");
    assert!(
        envelope["hint"].as_str().unwrap().contains("read it with `emery change"),
        "{envelope}"
    );
    github.expect_served(&["Resolve", "Issue"]);
    succeeded(&building(harness, &build).await, &commit);
    github.assert_exhausted();
    assert_eq!(standing(harness), before);
}

// Builds whose completion meets a hand close, a write never sent, or a
// repository made public during the build: each names the published commit,
// and a retry completes the change once, moving nothing.
async fn interrupted_builds(harness: &Harness, github: &Scripted, base: &str) {
    // closed by hand before the completion's re-read: the version moved;
    // the retry completes it and leaves the issue closed
    let (id, commit, build) = delivered(harness, github, base, "export-format", false).await;
    let before = standing(harness);
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue").after(move |model, _| model.close(id, "alice")),
    ]);
    refused(&building(harness, &build).await, 5, "change-moved");
    github.expect_served(&["Resolve", "Issue", "Issue", "Update", "Issue"]);
    succeeded(&building(harness, &build).await, &commit);
    github.assert_exhausted();
    github.model(|model| {
        assert!(!model.issues[&id].open, "never reopened");
        assert!(model.issues[&id].body.contains("**State:** completed"));
    });
    assert_eq!(standing(harness), before);

    // a completion never sent: uncertain; the retry settles it and writes once
    let (id, commit, build) = delivered(harness, github, base, "export-size", false).await;
    let before = standing(harness);
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Unsent),
        Exchange::new("Issue"),
    ]);
    refused(&building(harness, &build).await, 3, "change-uncertain");
    github.expect_served(&["Resolve", "Issue", "Issue", "Issue", "Update", "Issue"]);
    succeeded(&building(harness, &build).await, &commit);
    github.assert_exhausted();
    github.model(|model| assert!(!model.issues[&id].open));
    assert_eq!(standing(harness), before);

    // made public during the build: refused at the completion's re-read,
    // after publication; confirmed again, the retry completes it
    let (id, commit, build) = delivered(harness, github, base, "export-source", false).await;
    let before = standing(harness);
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue").after(|model, _| model.visibility = "PUBLIC"),
    ]);
    let envelope = refused(&building(harness, &build).await, 1, "destination-unconfirmed");
    let not_completed =
        format!("published `{commit}` to `{BRANCH}`, but change {id} was not completed");
    assert!(envelope["message"].as_str().unwrap().contains(&not_completed), "{envelope}");
    let public = "disposable/sandbox:public:R_1".to_owned();
    let reconfirmed: Vec<String> = build
        .iter()
        .map(|arg| if arg == CONFIRMATION { public.clone() } else { arg.clone() })
        .collect();
    github.expect_served(&["Resolve", "Issue", "Issue", "Update", "Issue"]);
    succeeded(&building(harness, &reconfirmed).await, &commit);
    github.assert_exhausted();
    github.model(|model| model.visibility = "PRIVATE");
    assert_eq!(standing(harness), before);
}

// A completion that first settles another change's earlier write, which
// landed over an edit: that overwrite is named, the change is not
// completed, and the retry completes it.
async fn settled_build(harness: &Harness, github: &Scripted, base: &str) {
    let (id, commit, build) = delivered(harness, github, base, "export-weight", false).await;
    let (other, _, _) = delivered(harness, github, base, "export-carrier", false).await;
    let before = standing(harness);
    let refined =
        authored(base, "export-carrier", "An operator sees which carrier ships an export.");
    github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").after(move |model, _| model.edit(other, "alice", "Alice's notes")),
        Exchange::new("Issue").ending(Outcome::Unsent),
    ]);
    let lost = harness
        .store(json!([{"Open": CONFIRMATION}, {"Update": [other, "created/none", refined]}]))
        .await;
    assert_eq!(lost[1], json!({"Err": {"Uncertain": other}}));

    github.expect_served(&["Resolve", "Issue", "Issue", "Issue"]);
    let envelope = refused(&building(harness, &build).await, 5, "change-overwritten");
    let message = envelope["message"].as_str().unwrap();
    let not_completed =
        format!("published `{commit}` to `{BRANCH}`, but change {id} was not completed");
    assert!(message.contains(&not_completed), "{envelope}");
    assert!(
        message.contains(&format!("change {other} in the `github` change store")),
        "{envelope}"
    );
    assert!(envelope["hint"].as_str().unwrap().contains("re-run the same `emery build`"));
    github.model(|model| assert!(model.issues[&id].open, "no completion was sent"));

    github.expect_served(&["Resolve", "Issue", "Issue", "Update", "Issue"]);
    succeeded(&building(harness, &build).await, &commit);
    github.assert_exhausted();
    assert_eq!(standing(harness), before);
}

// The order-export seed, and the requirements its counted export proposes.
const ORDERS_SPEC: &[u8] = include_bytes!("../design/order-export/current/spec/spec.json");
const ORDERS_DESIGN: &[u8] = include_bytes!("../design/order-export/current/spec/design.json");
const ORDERS_PROPOSED: &[u8] = include_bytes!("../design/order-export/proposed/spec.json");

// The same requests kept in the local store and in GitHub, under different
// numbers, read, reviewed and completed alike over one base commit: the
// order export's CSV retirement refined to JSON counts, and a tariff edit
// to one contract. GitHub's lost replies, an interrupted completion, hand
// edits and its size limit leave the local control's result standing.
#[tokio::test]
async fn change_store_parity() {
    orders_parity().await;
    tariff_parity().await;
}

// One target at one commit in two projects, one keeping its changes in the
// local store, the other in the scripted GitHub. Nothing is ever scripted
// for the local project's GitHub, so any request it made would fail.
struct Parity {
    local: Harness,
    remote: Harness,
    github: Scripted,
    base: String,
}

impl Parity {
    async fn new(github: &Scripted, target: &str, documents: [&[u8]; 3]) -> Self {
        let local = Harness::configured(&Scripted::new(&[]), &project(target, "")).await;
        let remote = Harness::configured(github, &project(target, GITHUB_STORE)).await;
        let base = seeded(&remote, target, documents);
        let (from, to) = (remote.repository(target), local.repository(target));
        let clone = ["clone", "--quiet", from.to_str().unwrap(), to.to_str().unwrap()];
        local.git.run(local.project.path(), &clone);
        local.git.run(&to, &["remote", "remove", "origin"]);
        assert_eq!(local.git.run(&to, &["rev-parse", "HEAD"]), base);
        Self {
            local,
            remote,
            github: github.clone(),
            base,
        }
    }

    // Opens a change holding `request` in each store, GitHub answering
    // `exchanges`. Answers each store's number for it.
    async fn create(&self, request: &Value, exchanges: Vec<Exchange>) -> (u64, u64) {
        let local = self.local.store(json!([{"Create": request}])).await;
        self.github.expect(exchanges);
        let remote = self.remote.store(json!([{"Open": CONFIRMATION}, {"Create": request}])).await;
        self.github.assert_exhausted();
        let id = |answer: &Value| {
            answer["Ok"]["entry"]["id"].as_u64().unwrap_or_else(|| panic!("{answer}"))
        };
        (id(&local[0]), id(&remote[1]))
    }

    // Saves `request` over each store's version of change `ids`, GitHub
    // answering `exchanges` for the write.
    async fn update(&self, ids: (u64, u64), request: &Value, exchanges: Vec<Exchange>) {
        let (local, remote) = self.read(ids).await;
        let saved = self.local.store(json!([{"Update": [ids.0, local["version"], request]}])).await;
        assert_eq!(saved[0]["Ok"]["entry"]["request"], *request, "{saved}");
        self.github.expect(exchanges);
        let saved = self
            .remote
            .store(json!([{"Open": CONFIRMATION}, {"Update": [ids.1, remote["version"], request]}]))
            .await;
        self.github.assert_exhausted();
        assert_eq!(saved[1]["Ok"]["entry"]["request"], *request, "{saved}");
    }

    // Each store's entry for change `ids`, holding the same typed request
    // under the same digest.
    async fn read(&self, ids: (u64, u64)) -> (Value, Value) {
        let local = self.local.store(json!([{"Read": ids.0}])).await;
        self.github.expect_served(&["Resolve", "Issue"]);
        let remote = self.remote.store(json!([{"Read": ids.1}])).await;
        self.github.assert_exhausted();
        let (local, remote) = (&local[0]["Ok"]["entry"], &remote[0]["Ok"]["entry"]);
        assert_eq!(local["digest"], digest(&local["request"]));
        assert_eq!((&local["request"], &local["digest"]), (&remote["request"], &remote["digest"]));
        (local.clone(), remote.clone())
    }

    // The review of change `ids`, the same from each store but for the
    // change's number.
    async fn reviewed(&self, ids: (u64, u64)) -> Value {
        self.read(ids).await;
        let mut local = self.local.review(ids.0).await;
        self.github.expect_served(&["Resolve", "Issue"]);
        let mut remote = self.remote.review(ids.1).await;
        self.github.assert_exhausted();
        assert_eq!((local["change"].take(), remote["change"].take()), (json!(ids.0), json!(ids.1)));
        assert_eq!(local, remote);
        local
    }

    // The numbers of the open changes `emery change --list` prints from each
    // store, whose titles are the same in the same order, GitHub answering
    // `exchanges`.
    async fn listed(&self, exchanges: &[&'static str]) -> (Vec<Value>, Vec<Value>) {
        let list = ["emery", "--format", "json", "change", "--list"];
        let listed = |run: Run| -> Vec<(Value, Value)> {
            assert_eq!(
                run.status,
                ExitStatus::SUCCESS,
                "stdout: {}\nstderr: {}",
                run.stdout,
                run.stderr
            );
            let listed: Value = serde_json::from_str(&run.stdout).unwrap();
            listed["changes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|change| (change["id"].clone(), change["title"].clone()))
                .collect()
        };
        let local = listed(self.local.cli(&list).await);
        self.github.expect_served(exchanges);
        let remote = listed(self.remote.cli(&list).await);
        self.github.assert_exhausted();
        let titles = |listed: &[(Value, Value)]| -> Vec<Value> {
            listed.iter().map(|(_, title)| title.clone()).collect()
        };
        assert_eq!(titles(&local), titles(&remote));
        let ids = |listed: Vec<(Value, Value)>| -> Vec<Value> {
            listed.into_iter().map(|(id, _)| id).collect()
        };
        (ids(local), ids(remote))
    }
}

// The order export's CSV retirement, refined to JSON counts and the counted
// response contract, regrouped, then published and completed.
async fn orders_parity() {
    // two issues filed by hand, so GitHub numbers the change 3 and the
    // local store 1
    let github =
        Scripted::new(&[("A question", "Is the export slow?"), ("Another", "Can it page?")]);
    let seed_contracts = fixtures::response(fixtures::RESPONSE);
    let parity =
        Parity::new(&github, "orders", [ORDERS_SPEC, ORDERS_DESIGN, &seed_contracts]).await;
    let base = &parity.base;
    let csv = record(ORDERS_SPEC, "REQ-001");
    let (exported, counted_export) =
        (record(ORDERS_SPEC, "REQ-002"), record(ORDERS_PROPOSED, "REQ-002"));
    let response = record(&seed_contracts, "CON-003");
    let counted_response = record(&fixtures::response(fixtures::COUNTED), "CON-003");
    let retire = edit(
        "orders",
        base,
        "Retire CSV order export",
        (side(&[&csv], &[]), side(&[], &[])),
        &[&["REQ-001"]],
    );
    let sides =
        (side(&[&csv, &exported], &[&response]), side(&[&counted_export], &[&counted_response]));
    let title = "Count exported orders";
    let counted =
        edit("orders", base, title, sides.clone(), &[&["REQ-001"], &["REQ-002", "CON-003"]]);
    let regrouped = edit("orders", base, title, sides, &[&["REQ-001", "REQ-002", "CON-003"]]);

    // the create's reply lost: the issue it filed is found, never filed twice
    let lost = [
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Create").ending(Outcome::Lost),
        Exchange::new("Recent"),
        Exchange::new("Issue"),
    ];
    let ids = parity.create(&retire, lost.into()).await;
    assert_eq!(ids, (1, 3));
    github.model(|model| assert_eq!(model.issues.len(), 3, "no issue filed twice"));

    // a summary edited by hand moves the issue's version, never its request
    github.model(|model| {
        let body = model.issues[&3].body.replace("## Intent", "## Why");
        model.edit(3, "alice", &body);
    });
    assert_eq!(operations(&parity.reviewed(ids).await), ["retire REQ-001"]);

    // refined, the edit's reply lost: the history shows it landed
    let lost = [
        Exchange::new("Resolve"),
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Lost),
        Exchange::new("Issue"),
    ];
    parity.update(ids, &counted, lost.into()).await;
    let review = parity.reviewed(ids).await;
    assert_eq!(operations(&review), ["retire REQ-001", "change REQ-002", "change CON-003"]);
    assert_eq!(review["affected"], json!(["REQ-002"]));
    assert_eq!(layout::laid_out(&review["spec"]), ORDERS_PROPOSED, "REQ-003 as the seed holds it");
    assert_eq!(layout::laid_out(&review["design"]), ORDERS_DESIGN, "ADR-001 as the seed holds it");
    assert_eq!(layout::laid_out(&review["contracts"]), fixtures::response(fixtures::COUNTED));

    // regrouped: another digest, the same proposal
    assert_ne!(digest(&regrouped), digest(&counted));
    parity
        .update(ids, &regrouped, served(&["Resolve", "Resolve", "Issue", "Update", "Issue"]))
        .await;
    let regrouped_review = parity.reviewed(ids).await;
    assert_eq!(regrouped_review["proposal"], review["proposal"]);
    assert_ne!(regrouped_review["work-items"], review["work-items"]);

    completed(&parity, ids, (&counted, &regrouped), &regrouped_review).await;
}

// The `regrouped` change, published in each project as a build that stopped
// before completing it leaves it, then completed by the same build command.
// A version edited since that build stays open in both stores, and GitHub's
// completion, never sent, is finished by a retry. No run builds, since
// neither project installs its target adapter, and none moves a ref.
async fn completed(
    parity: &Parity, ids: (u64, u64), (counted, regrouped): (&Value, &Value), review: &Value,
) {
    let proposal = review["proposal"].as_str().unwrap();
    let commits = (
        publish(&parity.local, "local", ids.0, regrouped, review),
        publish(&parity.remote, "github", ids.1, regrouped, review),
    );
    let before = (standing(&parity.local), standing(&parity.remote));
    let build = |id: u64| -> Vec<String> {
        ["emery", "--format", "json", "build", "--change", &id.to_string(), "--proposal", proposal]
            .map(str::to_owned)
            .to_vec()
    };
    let local_build = build(ids.0);
    let remote_build =
        [build(ids.1), vec!["--confirm".to_owned(), CONFIRMATION.to_owned()]].concat();
    let edited = || served(&["Resolve", "Resolve", "Issue", "Update", "Issue"]);

    // edited since its build: the newer version stays open in both stores
    parity.update(ids, counted, edited()).await;
    let envelope = refused(&building(&parity.local, &local_build).await, 5, "change-moved");
    assert!(envelope["message"].as_str().unwrap().contains(&commits.0), "{envelope}");
    parity.github.expect_served(&["Resolve", "Issue"]);
    let envelope = refused(&building(&parity.remote, &remote_build).await, 5, "change-moved");
    parity.github.assert_exhausted();
    assert!(envelope["message"].as_str().unwrap().contains(&commits.1), "{envelope}");
    let (local, remote) = parity.read(ids).await;
    assert_eq!((&local["state"], &remote["state"]), (&json!("Open"), &json!("Open")));
    assert_eq!(local["request"], *counted);

    // the delivered version again: the local store completes it, and
    // GitHub's completion, never sent, is uncertain until a retry writes it
    // once
    parity.update(ids, regrouped, edited()).await;
    succeeded(&building(&parity.local, &local_build).await, &commits.0);
    parity.github.expect([
        Exchange::new("Resolve"),
        Exchange::new("Issue"),
        Exchange::new("Issue"),
        Exchange::new("Update").ending(Outcome::Unsent),
        Exchange::new("Issue"),
    ]);
    refused(&building(&parity.remote, &remote_build).await, 3, "change-uncertain");
    parity.github.expect_served(&["Resolve", "Issue", "Issue", "Issue", "Update", "Issue"]);
    succeeded(&building(&parity.remote, &remote_build).await, &commits.1);
    parity.github.assert_exhausted();
    assert_eq!((standing(&parity.local), standing(&parity.remote)), before);

    // each store records the same proposal, delivered by its own commit
    let (local, remote) = parity.read(ids).await;
    for (entry, id, commit) in [(&local, ids.0, &commits.0), (&remote, ids.1, &commits.1)] {
        let delivery =
            json!({"id": id, "digest": digest(regrouped), "proposal": proposal, "commit": commit});
        assert_eq!(entry["state"], json!({"Completed": delivery}));
    }
    parity.github.model(|model| assert!(!model.issues[&ids.1].open));
    assert_eq!(parity.listed(&["Resolve", "Issues"]).await, (vec![], vec![]));
}

// A change to one tariff row, and the same request pricing that row
// differently. A payload holding part of its request, and a refinement
// GitHub cannot hold, are refused.
async fn tariff_parity() {
    let github = Scripted::new(&[("A question", "Is the export slow?")]);
    let seed = fixtures::DELIVERY_CONTRACTS.as_bytes();
    let parity = Parity::new(
        &github,
        "delivery",
        [fixtures::DELIVERY_SPEC, fixtures::DELIVERY_DESIGN, seed],
    )
    .await;
    let raised = fixtures::raised();
    let sides = (
        side(&[], &[&record(seed, "CON-001")]),
        side(&[], &[&record(raised.as_bytes(), "CON-001")]),
    );
    let raise = edit("delivery", &parity.base, "Raise the zone A tariff", sides, &[&["CON-001"]]);
    let mut reprice = raise.clone();
    let content = &mut reprice["proposed"]["contracts"][0]["content"];
    *content =
        json!(content.as_str().unwrap().replace(fixtures::RAISED_ROW, "| A | 2 | 530 | GBP |"));
    assert_ne!(reprice, raise);
    let created = || served(&["Resolve", "Resolve", "Resolve", "Create", "Issue"]);
    let raising = parity.create(&raise, created()).await;
    let repricing = parity.create(&reprice, created()).await;
    assert_eq!((raising, repricing), ((1, 2), (2, 3)));
    assert_eq!(
        parity.listed(&["Resolve", "Issues", "Issues"]).await,
        (vec![json!(1), json!(2)], vec![json!(2), json!(3)])
    );

    // one contract's content alone, reaching its three consumers
    let review = parity.reviewed(raising).await;
    assert_eq!(operations(&review), ["change CON-001"]);
    assert_eq!(review["affected"], json!(["REQ-001", "REQ-002", "REQ-003"]));
    assert_eq!(layout::laid_out(&review["spec"]), fixtures::DELIVERY_SPEC);
    assert_eq!(layout::laid_out(&review["design"]), fixtures::DELIVERY_DESIGN);
    assert_eq!(layout::laid_out(&review["contracts"]), fixtures::raised().as_bytes());

    // a request differing only in that content is another proposal, so the
    // comparison tells stores that disagree apart
    assert_ne!(parity.reviewed(repricing).await["proposal"], review["proposal"]);

    // a payload missing the replacement, under the whole request's digest,
    // cannot be read whole, and is never read as retiring the tariff
    let body = github.model(|model| model.issues[&raising.1].body.clone());
    let partial = changed_request(&body, |request| request["proposed"]["contracts"] = json!([]));
    github.model(|model| model.edit(raising.1, "alice", &partial));
    github.expect_served(&["Resolve", "Issue"]);
    let show = ["emery", "--format", "json", "show", "change", &raising.1.to_string()];
    let envelope = refused(&parity.remote.cli(&show).await, 3, "server_error");
    let message = envelope["message"].as_str().unwrap();
    assert!(message.contains("the change cannot be read whole"), "{envelope}");
    github.assert_exhausted();
    github.model(|model| model.edit(raising.1, "alice", &body));
    assert_eq!(parity.reviewed(raising).await, review);

    // a refinement over GitHub's limit is refused with its size, and
    // nothing is written
    let mut oversized = raise.clone();
    let content = &mut oversized["proposed"]["contracts"][0]["content"];
    *content =
        json!(format!("{}{}", content.as_str().unwrap(), "| B | 2 | 500 | GBP |\n".repeat(3_500)));
    let (_, remote) = parity.read(raising).await;
    let edits = github.model(|model| model.issues[&raising.1].edits.len());
    github.expect_served(&["Resolve", "Resolve", "Issue"]);
    let answer = parity
        .remote
        .store(
            json!([{"Open": CONFIRMATION}, {"Update": [raising.1, remote["version"], oversized]}]),
        )
        .await;
    github.assert_exhausted();
    let size = &answer[1]["Err"]["TooLarge"];
    assert_eq!(
        (&size["maximum"], &size["unit"]),
        (&json!(65_536), &json!("Characters")),
        "{answer}"
    );
    assert!(size["actual"].as_u64().unwrap() > 65_536, "{answer}");
    github.model(|model| assert_eq!(model.issues[&raising.1].edits.len(), edits));
    assert_eq!(parity.reviewed(raising).await, review);
}

// Reads `document` as a specification document, one list of records under
// its only field.
fn record(document: &[u8], id: &str) -> Value {
    let document: Value = serde_json::from_slice(document).unwrap();
    let (_, records) = document.as_object().unwrap().iter().next().unwrap();
    records.as_array().unwrap().iter().find(|record| record["id"] == id).unwrap().clone()
}

// One side of a request: `requirements` and `contracts`, and no decision.
fn side(requirements: &[&Value], contracts: &[&Value]) -> Value {
    json!({"requirements": requirements, "decisions": [], "contracts": contracts})
}

// A request to `target`, first reconciled at `base`, turning the records
// `from` holds into those `to` holds, with a work item for each group of
// record IDs in `work`.
fn edit(
    target: &str, base: &str, title: &str, (from, to): (Value, Value), work: &[&[&str]],
) -> Value {
    let items: Vec<Value> = (1..)
        .zip(work)
        .map(|(n, records)| {
            json!({"id": format!("item-{n}"), "title": format!("Work item {n}"),
                "description": "Edit the records it names.", "records": records})
        })
        .collect();
    json!({
        "target": target, "authored-at": base, "title": title, "intent": title,
        "base": from, "proposed": to, "work-items": items, "citations": [],
    })
}

// Each operation a review lists, beside the record it edits.
fn operations(review: &Value) -> Vec<String> {
    let changes = review["changes"].as_array().unwrap();
    changes
        .iter()
        .map(|change| {
            format!("{} {}", change["operation"].as_str().unwrap(), change["id"].as_str().unwrap())
        })
        .collect()
}

fn served(operations: &[&'static str]) -> Vec<Exchange> {
    operations.iter().map(|&operation| Exchange::new(operation)).collect()
}

// Edit only the stored request, leaving the digest and summary intact.
fn changed_request(body: &str, edit: impl FnOnce(&mut Value)) -> String {
    const MARKER: &str = "<!-- emery-change ";
    let start = body.rfind(MARKER).unwrap() + MARKER.len();
    let end = start + body[start..].find(" -->").unwrap();
    let mut payload: Value = serde_json::from_str(&body[start..end]).unwrap();
    edit(&mut payload["request"]);
    let payload = payload.to_string().replace('<', "\\u003c").replace('>', "\\u003e");
    format!("{}{payload}{}", &body[..start], &body[end..])
}

#[tokio::test]
async fn github_removed_request_fields() {
    let github = Scripted::new(&[]);
    let harness = Harness::new(&github).await;
    let request = edit(
        "orders",
        "0123456789abcdef0123456789abcdef01234567",
        "Retire the exports",
        (
            side(&[&record(ORDERS_SPEC, "REQ-001"), &record(ORDERS_SPEC, "REQ-002")], &[]),
            side(&[], &[]),
        ),
        &[&["REQ-001"], &["REQ-002"]],
    );
    github.expect_served(&["Resolve", "Resolve", "Resolve", "Create", "Issue", "Issue"]);
    let created =
        harness.store(json!([{"Open": CONFIRMATION}, {"Create": request}, {"Read": 1}])).await;
    assert_eq!(created[2], saved(1, &json!("created/none"), &request));
    github.assert_exhausted();
    let original = github.model(|model| model.issues[&1].body.clone());

    for (path, field, value) in [
        ("", "notes", json!([])),
        ("", "notes", json!(["Keep permissions."])),
        ("/work_items/1", "depends_on", json!([])),
        ("/work_items/1", "depends_on", json!(["item-1"])),
    ] {
        let body = changed_request(&original, |request| {
            request.pointer_mut(path).unwrap()[field] = value;
        });
        let version = github.model(|model| {
            model.edit(1, "alice", &body);
            model.issues[&1].edits.len()
        });
        github.expect_served(&["Resolve", "Issue"]);
        assert_eq!(
            harness.store(json!([{"Read":1}])).await,
            json!([{"Err":"Incomplete"}]),
            "{field}"
        );
        github.assert_exhausted();
        github.model(|model| {
            assert_eq!(model.issues[&1].body, body);
            assert_eq!(model.issues[&1].edits.len(), version);
        });
    }
}
