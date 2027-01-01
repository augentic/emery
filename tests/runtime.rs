//! End-to-end runtime integration tests for the engine guest, plugin loader, and git VCS.
//!
//! Deploys `EMERY_GUEST` under `omnia_test::host` over scratch mounts, a local
//! package registry, a hermetic git client, and a scripted model.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use omnia::wasmtime::Engine;
use omnia::wasmtime::component::Component;
use omnia::{CompileOptions, Digest, ExitStatus, ManifestSource};
use omnia_test::host::{Backends, Deployment, Lent, Run, Scratch, ScriptedModel, scratch};
use omnia_wasi_blobstore::BlobStoreClient as _;
use omnia_wasi_otel::WasiOtel;
use serde_json::{Value, json};
use test_programs::boundary::{ADAPTER, ENGINE_VAR, HOST_VAR, MODEL_ANSWER};
use test_programs::{
    ADAPTER_CONFINED_SOURCE, ADAPTER_CONFINED_TARGET, ADAPTER_ENVIRONMENT, ADAPTER_NEWER_TARGET,
    ADAPTER_OUTDATED_TARGET, ADAPTER_TOOLCHAIN_TARGET, RUNTIME_BOUNDARY, RUNTIME_CHANGE,
    RUNTIME_SPEC, confined,
};

#[path = "support/changes.rs"]
mod changes;
#[path = "support/layout.rs"]
mod layout;
#[path = "../src/main.rs"]
#[expect(
    dead_code,
    reason = "the production manifest and host registration run over test backends"
)]
mod production;
#[path = "support/real.rs"]
mod real;
#[path = "support/shipped.rs"]
mod shipped;
use changes::faults::{Faults, FaultyKeyValue};
use layout::laid_out;
use production::change as change_host;
use real::{Bundle, Git, emery, link, stored_name};
use shipped::Shipped;

// The mocks `build.rs` emits, raw wasm in every profile.
const MOCK_SOURCE: &str = env!("EMERY_MOCK_SOURCE");
const MOCK_TARGET: &str = env!("EMERY_MOCK_TARGET");

// The references the scenarios name, under a namespace the binary routes
// nowhere; the scratch registry serves it where a scenario routes it.
const SOURCE: &str = "acme:source@0.1.0";
const TARGET: &str = "acme:target@0.1.0";
// The target's repository under the project, named `target` as the adapter is.
const TARGET_REPO: &str = ".emery/vcs/repos/target";
// The target's result branch, under the same name.
const BRANCH: &str = "emery/target";

const GREETING: &str = include_str!("../examples/docs/greeting.md");
const EXTRACT_ANSWER: &str = r#"{"claims": [{"kind": "requirement", "id": "greeting.behaviour",
    "path": "docs/greeting.md#L3", "statement": "GET /greeting returns the static string 'hello'."}]}"#;
const SCENARIOS: &str = r#"{"requirements": [{"subject": "greeting.behaviour", "scenarios": [
    {"name": "Greet the caller", "given": ["the greeting surface is bound"],
     "when": "`/greeting` is requested", "then": ["the response is `hello`"]}]}]}"#;
// The new target's build of the greeting: the index and the requirement's
// file through `write_files`, then a verification of its one scenario.
const WRITE_GREETING: &str = r##"{"files": [
    {"path": "build/index.md", "content": "# Index\n\n- REQ-001\n"},
    {"path": "build/REQ-001.md", "content": "# REQ-001\n\nWHEN `/greeting` is requested THEN the response is `hello`\n"}]}"##;
const REPORT_GREETING: &str =
    r#"{"covered": ["REQ-001"], "written": ["build/index.md", "build/REQ-001.md"]}"#;
const VERDICT_GREETING: &str = r#"{"checks": [{"name": "greeting answers", "obligation": "REQ-001",
    "scenario": "SCN-001", "command": "grep -q hello build/REQ-001.md", "status": "passed", "output": ""}]}"#;
// The welcome a proposal adds over the greeting specification, built on first use:
// its file, then a verification of its scenario and of the kept greeting.
const WRITE_WELCOME: &str = r##"{"files": [
    {"path": "build/REQ-002.md", "content": "# REQ-002\n\nWHEN `/welcome` is requested THEN the response is `welcome`\n"}]}"##;
const REPORT_WELCOME: &str =
    r#"{"covered": ["REQ-002", "REQ-001"], "written": ["build/REQ-002.md"]}"#;
const VERDICT_WELCOME: &str = r#"{"checks": [
    {"name": "welcome answers", "obligation": "REQ-002", "scenario": "SCN-001",
     "command": "grep -q welcome build/REQ-002.md", "status": "passed", "output": ""},
    {"name": "greeting stands", "obligation": "REQ-001",
     "command": "test -f spec/spec.json", "status": "passed", "output": ""}]}"#;
// A build that writes a private key beside the welcome, and reports both.
const WRITE_LEAK: &str = r##"{"files": [
    {"path": "build/REQ-002.md", "content": "# REQ-002\n"},
    {"path": "build/leak.pem", "content": "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\n"}]}"##;
const REPORT_LEAK: &str =
    r#"{"covered": ["REQ-002"], "written": ["build/REQ-002.md", "build/leak.pem"]}"#;
// A build whose turn wrote nothing through `write_files`.
const REPORT_BARE: &str = r#"{"covered": ["REQ-002"], "written": []}"#;
// The welcome built beside an ignore file and output it ignores, which no
// commit carries.
const WRITE_IGNORED: &str = r##"{"files": [
    {"path": "build/REQ-002.md", "content": "# REQ-002\n\nWHEN `/welcome` is requested THEN the response is `welcome`\n"},
    {"path": ".gitignore", "content": "*.cache\n"},
    {"path": "build/out.cache", "content": "build output\n"}]}"##;
const REPORT_IGNORED: &str = r#"{"covered": ["REQ-002", "REQ-001"],
    "written": ["build/REQ-002.md", ".gitignore", "build/out.cache"]}"#;
// A greeting reworded with its scenario standing, the grouping classing the
// rewording apart, and a build that writes nothing for it yet judges that
// scenario.
const REWORD: [&str; 3] = [
    r#"{"claims": [{"kind": "requirement", "id": "greeting.behaviour",
    "statement": "GET /greeting.behaviour returns one fixed string."}]}"#,
    r#"{"groups": [{"claims": [0, 1], "classes": [[0], [1]]}]}"#,
    r#"{"requirements": [{"subject": "greeting.behaviour", "scenarios": [
    {"name": "Answer a request", "given": [], "when": "it is requested", "then": ["it answers"]}]}]}"#,
];
const REPORT_REWORD: &str = r#"{"covered": ["REQ-001"], "written": []}"#;
const VERDICT_REWORD: &str = r#"{"checks": [{"name": "greeting answers", "obligation": "REQ-001",
    "scenario": "SCN-001", "command": "test -f spec/spec.json", "status": "passed", "output": ""}]}"#;
// A token spelled as a symbolic link's target: the text a commit stores of the link.
const TOKEN: &str = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

// A two-stem proposal: a greeting and a farewell, grouped apart and drafted
// in one chunk.
const EXTRACT_TWO: &str = r#"{"claims": [
    {"kind": "requirement", "id": "greeting.behaviour", "path": "docs/greeting.md#L3",
     "statement": "GET /greeting returns the static string 'hello'."},
    {"kind": "requirement", "id": "farewell.behaviour", "path": "docs/greeting.md#L7",
     "statement": "GET /farewell returns the static string 'bye'."}]}"#;
const GROUPING_TWO: &str =
    r#"{"groups": [{"claims": [0], "classes": [[0]]}, {"claims": [1], "classes": [[1]]}]}"#;
const SCENARIOS_TWO: &str = r#"{"requirements": [
    {"subject": "greeting.behaviour", "scenarios": [{"name": "Greet the caller",
     "given": ["the greeting surface is bound"], "when": "`/greeting` is requested",
     "then": ["the response is `hello`"]}]},
    {"subject": "farewell.behaviour", "scenarios": [{"name": "Bid the caller farewell",
     "given": ["the farewell surface is bound"], "when": "`/farewell` is requested",
     "then": ["the response is `bye`"]}]}]}"#;
// A proposal over a specification holding the greeting: one new requirement, under a
// stem no standing requirement holds, so the grouping is put.
const EXTRACT_WELCOME: &str = r#"{"claims": [{"kind": "requirement", "id": "welcome.behaviour",
    "statement": "GET /welcome returns the static string 'welcome'."}]}"#;
const GROUPING_WELCOME: &str =
    r#"{"groups": [{"claims": [0], "classes": [[0]]}, {"claims": [1], "classes": [[1]]}]}"#;
const SCENARIOS_WELCOME: &str = r#"{"requirements": [{"subject": "welcome.behaviour", "scenarios": [
    {"name": "Welcome the caller", "when": "`/welcome` is requested",
     "then": ["the response is `welcome`"]}]}]}"#;
const EMPTY_DESIGN: &str = "{\n  \"decisions\": []\n}\n";
const EMPTY_CONTRACTS: &str = "{\n  \"contracts\": []\n}\n";

// A `spec.json` holding a greeting-shaped requirement per `(number, subject)`.
fn spec_of(requirements: &[(u32, &str)]) -> String {
    let requirements: Vec<Value> = requirements
        .iter()
        .map(|(number, subject)| {
            serde_json::json!({
                "id": format!("REQ-{number:03}"),
                "subject": subject,
                "statement": format!("GET /{subject} returns a static string."),
                "scenarios": [{"id": "SCN-001", "name": "Answer a request", "given": [],
                               "when": "it is requested", "then": ["it answers"]}],
            })
        })
        .collect();
    let document = serde_json::json!({ "requirements": requirements });
    String::from_utf8(laid_out(&document)).expect("UTF-8")
}

impl Git {
    // Commits `path` alone under `message`, as an operator working on the
    // branch would, and returns the commit; `.emery/` is never swept in.
    fn committed(&self, at: &Path, path: &str, message: &str) -> String {
        self.run(at, &["add", path]);
        self.run(at, &["commit", "--quiet", "--message", message]);
        self.run(at, &["rev-parse", "HEAD"])
    }

    // A repository under `name` holding `files` at one commit, tagged `tag`,
    // and the `file://` URL a clone reaches it by.
    fn published(&self, name: &str, files: &[(&str, &str)], tag: &str) -> (PathBuf, String) {
        let at = self.root.path().join(name);
        for (relative, contents) in files {
            let path = at.join(relative);
            fs::create_dir_all(path.parent().expect("a parent")).expect("creating the tree");
            fs::write(path, contents).expect("writing the tree");
        }
        self.commit(&at, "initial");
        self.run(&at, &["tag", tag]);
        let url = format!("file://{}", at.display());
        (at, url)
    }

    // A bare repository under `name` whose `main` holds `files`, and its URL.
    fn bare(&self, name: &str, files: &[(&str, &str)]) -> (PathBuf, String) {
        let at = self.root.path().join(name);
        fs::create_dir_all(&at).expect("creating the bare repository");
        self.run(&at, &["init", "--quiet", "--bare"]);
        let url = format!("file://{}", at.display());
        let (seed, _) = self.published(&format!("{name}-seed"), files, "seed");
        self.run(&seed, &["push", "--quiet", &url, "HEAD:refs/heads/main"]);
        (at, url)
    }

    // A commit written behind the engine's back: `HEAD`'s tree under
    // `message`, over `parent`, or a root with none, so its history is
    // whatever a scenario claims rather than what a build committed.
    fn forged(&self, at: &Path, parent: Option<&str>, message: &str) -> String {
        let tree = self.run(at, &["rev-parse", "HEAD:"]);
        let mut args = vec!["commit-tree", tree.as_str(), "-m", message];
        if let Some(parent) = parent {
            args.extend(["-p", parent]);
        }
        self.run(at, &args)
    }

    // The branches a repository holds, names in order, spelled the same
    // whether or not a tag shares one.
    fn branches(&self, at: &Path) -> Vec<String> {
        self.run(at, &["for-each-ref", "--format=%(refname)", "refs/heads/"])
            .lines()
            .map(|name| name.strip_prefix("refs/heads/").unwrap_or(name).to_owned())
            .collect()
    }

    // The subject line of `commit`.
    fn subject(&self, at: &Path, commit: &str) -> String {
        self.run(at, &["log", "-1", "--format=%s", commit])
    }

    // The commit `HEAD` resolves to.
    fn head(&self, at: &Path) -> String {
        self.run(at, &["rev-parse", "HEAD"])
    }

    fn checkout(&self, at: &Path) -> [String; 4] {
        [
            self.run(at, &["symbolic-ref", "HEAD"]),
            self.head(at),
            self.run(at, &["status", "--porcelain"]),
            self.run(at, &["remote", "-v"]),
        ]
    }

    // The commit the target's result branch stands at, the one `emery/`
    // branch the repository holds.
    fn result(&self, at: &Path) -> String {
        let names = self.run(at, &["for-each-ref", "--format=%(refname)", "refs/heads/emery/"]);
        assert_eq!(names, format!("refs/heads/{BRANCH}"), "one result branch");
        self.run(at, &["rev-parse", &format!("refs/heads/{BRANCH}")])
    }

    // The reflog of `HEAD`, which no verb moves.
    fn reflog(&self, at: &Path) -> String {
        self.run(at, &["reflog", "--format=%H %gs", "HEAD"])
    }
}

// The three roots a scenario creates — the project the run reads and builds
// into, the store a release is kept in, and the registry one is fetched
// from — and the git behind the runs over them.
struct Roots {
    project: Scratch,
    store: Scratch,
    registry: Scratch,
    git: Git,
}

impl Roots {
    fn new() -> Self {
        let project = scratch();
        project.write("docs/greeting.md", GREETING);
        Self {
            project,
            store: scratch(),
            registry: scratch(),
            git: Git::new(),
        }
    }

    async fn backends(&self) -> Bundle {
        self.git.backends().await
    }

    // The project configured to build into a repository the engine creates:
    // an `emery.toml` whose `[target]` names the mock and no repository,
    // which a run naming no adapter reads.
    fn targeted(&self) {
        self.project
            .write("emery.toml", format!("[target]\nname = \"target\"\nadapter = \"{TARGET}\"\n"));
    }

    // The project configured to keep its specification in its own checkout,
    // `repository = "."`.
    fn checkout_targeted(&self) {
        self.project
            .write("emery.toml", format!("[target]\nadapter = \"{TARGET}\"\nrepository = \".\"\n"));
    }

    // The repository the target names, which the first change creates.
    fn repo(&self) -> PathBuf {
        self.project.path().join(TARGET_REPO)
    }

    // One run of the engine over `backends` with `model` answering.
    async fn run(&self, args: &[&str], backends: &Bundle, model: &ScriptedModel) -> Run {
        emery(self.deployment(args), backends, model).await
    }

    // One run of the engine with no model turn scripted.
    async fn run_idle(&self, args: &[&str], backends: &Bundle) -> Run {
        let idle = ScriptedModel::default();
        let run = self.run(args, backends, &idle).await;
        idle.assert_exhausted();
        run
    }

    fn deployment(&self, args: &[&str]) -> Deployment {
        self.unrouted(args).registries(local_registry_toml(self.registry.path()))
    }

    // The engine over these roots routing no namespace, as the binary routes
    // no `acme`. The git root, where a scenario's remotes stand, is mounted
    // read-only, since a repository the engine clones lies beneath a mount.
    fn unrouted(&self, args: &[&str]) -> Deployment {
        real::deployment(&self.project, &self.store, args)
            .mount(self.git.root.mount_as("remotes", false))
    }

    // A release copied into the store, as `cp` or `wkg get -o` writes it.
    fn stored(&self, reference: &str, wasm: impl AsRef<Path>) -> PathBuf {
        let target = self.store.path().join(stored_name(reference));
        fs::copy(wasm, &target).expect("copying the release into the store");
        target
    }

    // A release the `local` backend serves, at `<root>/<namespace>/<name>/<version>.wasm`.
    fn published(&self, reference: &str, wasm: impl AsRef<Path>) {
        let (package, version) = reference.split_once('@').expect("a versioned reference");
        let (namespace, name) = package.split_once(':').expect("a namespaced reference");
        let dir = self.registry.path().join(namespace).join(name);
        fs::create_dir_all(&dir).expect("creating the package directory");
        fs::copy(wasm, dir.join(format!("{version}.wasm"))).expect("publishing the release");
    }

    // Every file the store holds, by name.
    fn stored_files(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.store.path())
            .expect("reading the store")
            .map(|entry| entry.expect("a store entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

// Routes the `acme` namespace to a wasm-pkg `local` backend at `root`.
fn local_registry_toml(root: &Path) -> String {
    format!(
        "[namespace_registries]\nacme = \"registry.test\"\n\n[registry.\"registry.test\"]\n\
         default = \"local\"\n\n[registry.\"registry.test\".local]\nroot = {:?}\n",
        root.display().to_string()
    )
}

// What `omnia compile` writes for `wasm`, under the scratch registry root so
// it is removed with the roots.
fn precompiled(roots: &Roots, wasm: &str) -> PathBuf {
    let target = roots.registry.path().join("precompiled.cwasm");
    omnia::compile::compile(
        Path::new(wasm),
        Some(target.clone()),
        None,
        &CompileOptions::default(),
    )
    .expect("compiling the mock");
    target
}

// The number of the change a `change` run reports opening on its first line.
fn change_of(run: &Run) -> String {
    run.stdout
        .strip_prefix("opened change ")
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no opened change: {}", run.stdout))
        .to_owned()
}

// The review of change `number`, as `show change` writes it in JSON.
async fn reviewed(roots: &Roots, backends: &Bundle, number: &str) -> Value {
    let run = roots.run_idle(&["--format", "json", "show", "change", number], backends).await;
    assert_ok(&run);
    serde_json::from_str(&run.stdout).expect("one review envelope")
}

// The proposal the review of change `number` shows, which a build names as approved.
async fn approve(roots: &Roots, backends: &Bundle, number: &str) -> String {
    let review = reviewed(roots, backends, number).await;
    review["revision"].as_str().expect("a proposal").to_owned()
}

// `emery build` of change `number` at the approved `proposal`, its receipt
// as JSON; `[2..]` is the same build in text.
fn building<'a>(number: &'a str, proposal: &'a str) -> [&'a str; 7] {
    ["--format", "json", "build", "--change", number, "--proposal", proposal]
}

// `building` change 1 at `proposal` again, through an adapter the store
// lacks under the configured target, so a run that loads it fails.
fn retrying(proposal: &str) -> [&str; 9] {
    let [format, json, verb, change, number, flag, id] = building("1", proposal);
    [format, json, verb, "acme:absent@1.0.0", change, number, flag, id, "--config"]
}

fn assert_ok(run: &Run) {
    assert_eq!(run.status, ExitStatus::SUCCESS, "stdout: {}\nstderr: {}", run.stdout, run.stderr);
}

// The JSON envelope a refused run writes to stderr, with its exit and code asserted.
fn refused(run: &Run, exit: i32, code: &str) -> Value {
    assert_eq!(run.status.code(), exit, "{code}: stdout: {}\nstderr: {}", run.stdout, run.stderr);
    assert!(run.stdout.is_empty(), "{code}: a failure writes nothing to stdout: {}", run.stdout);
    let start = run
        .stderr
        .find('{')
        .unwrap_or_else(|| panic!("{code}: no envelope on stderr: {}", run.stderr));
    let end = run.stderr.rfind('}').expect("the envelope closes");
    let envelope: Value =
        serde_json::from_str(&run.stderr[start..=end]).expect("one JSON envelope");
    assert_eq!(envelope["error"], code, "{envelope}");
    assert_eq!(envelope["exit-code"], exit, "{envelope}");
    envelope
}

fn assert_message(envelope: &Value, fragment: &str) {
    let message = envelope["message"].as_str().unwrap_or("");
    assert!(message.contains(fragment), "expected `{fragment}` in: {envelope}");
}

fn assert_hint(envelope: &Value, fragment: &str) {
    let hint = envelope["hint"].as_str().unwrap_or("");
    assert!(hint.contains(fragment), "expected `{fragment}` in hint: {envelope}");
}

// The workspace each turn asked for beneath the lend it was given, in call
// order, held to a lend the backend opened: a lend records the directory's
// identity, which a tree the run removed no longer has.
fn lent(model: &ScriptedModel) -> Vec<String> {
    let lent = model.lent();
    let seen = model.seen();
    assert_eq!(lent.len(), seen.len(), "one lend per turn: {lent:?}");
    seen.into_iter()
        .zip(lent)
        .filter_map(|(turn, lend)| {
            let workspace = turn.workspace?;
            assert!(lend.is_some(), "the backend opened the lend of `{workspace}`");
            Some(workspace)
        })
        .collect()
}

// The greeting change's script: the mock source's one extract turn, then the
// scenario turn; one source of one stem is grouped with no turn spent.
fn greeting_turns() -> ScriptedModel {
    ScriptedModel::answering([EXTRACT_ANSWER, SCENARIOS])
}

// The new target's build script: the mock target's build turn, writing the
// greeting through `write_files`, then its verify turn over a clean copy.
fn bootstrapping() -> ScriptedModel {
    ScriptedModel::answering([REPORT_GREETING, VERDICT_GREETING])
        .calling(0, [("write_files", WRITE_GREETING)])
}

// The build script over the greeting specification: the welcome written, then a
// verification of it and of the kept greeting.
fn welcoming() -> ScriptedModel {
    ScriptedModel::answering([REPORT_WELCOME, VERDICT_WELCOME])
        .calling(0, [("write_files", WRITE_WELCOME)])
}

// The identities of the directories a scripted model's turns witnessed, in turn order.
type Witnessed = Arc<Mutex<Vec<(u64, u64)>>>;

// The welcome's build and verify turns, each recording as it is put the
// identity of the directory at `copy`, which the build turn writes the
// welcome into as the model's shell would.
fn witnessing(copy: PathBuf) -> (ScriptedModel, Witnessed) {
    let witnessed = Arc::new(Mutex::new(Vec::new()));
    let turns = Arc::clone(&witnessed);
    let model = ScriptedModel::default().then(move || {
        let mut turns = turns.lock().unwrap();
        turns.push(Lent::at(&copy, true).identity);
        if turns.len() == 1 {
            fs::create_dir_all(copy.join("build")).expect("creating `build/`");
            fs::write(copy.join("build/REQ-002.md"), "# REQ-002\n").expect("writing the welcome");
            REPORT_WELCOME.to_owned()
        } else {
            VERDICT_WELCOME.to_owned()
        }
    });
    (model, witnessed)
}

// A build turn that leaves `copy` as `shell` left it and reports no file
// written: what the model's shell leaves in a working copy, which no scripted
// tool writes, is written by host code as the turn is put.
fn shelled(copy: PathBuf, shell: impl Fn(&Path) + Send + Sync + 'static) -> ScriptedModel {
    ScriptedModel::default().then(move || {
        shell(&copy);
        REPORT_BARE.to_owned()
    })
}

// A new target with the greeting change opened for it as change 1: both
// mocks stored, the source's turns spent, and its repository started with
// an empty specification. Returns the proposal its review shows.
async fn opened() -> (Roots, Bundle, String) {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let model = greeting_turns();
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(change_of(&run), "1");
    let proposal = approve(&roots, &backends, "1").await;
    (roots, backends, proposal)
}

// The repository the engine keeps for the target holding the greeting
// specification at its root commit, with no result branch: a target on first use.
async fn greeted() -> (Roots, Bundle, String) {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let repo = roots.repo();
    fs::create_dir_all(repo.join("spec")).expect("creating `spec/`");
    fs::write(repo.join("spec/spec.json"), spec_of(&[(1, "greeting.behaviour")]))
        .expect("writing the specification");
    fs::write(repo.join("spec/design.json"), EMPTY_DESIGN).expect("writing the design");
    fs::write(repo.join("spec/contracts.json"), EMPTY_CONTRACTS).expect("writing the contracts");
    let base = roots.git.commit(&repo, "the specification");
    (roots, backends, base)
}

// The greeting specification on first use with the welcome opened over it
// as change 1. Returns the roots, the backends, the base, and the proposal
// its review shows.
async fn welcomed() -> (Roots, Bundle, String, String) {
    let (roots, backends, base) = greeted().await;
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(change_of(&run), "1");
    let proposal = approve(&roots, &backends, "1").await;
    (roots, backends, base, proposal)
}

// The greeting specification published as the result: the branch over the root,
// holding a build of it the operator verified and moved the branch onto.
// Returns the roots, the backends, the root, and the branch's tip.
async fn published() -> (Roots, Bundle, String, String) {
    let (roots, backends, root) = greeted().await;
    let repo = roots.repo();
    fs::create_dir_all(repo.join("build")).expect("creating `build/`");
    fs::write(repo.join("build/REQ-001.md"), "# REQ-001\n").expect("writing the build");
    let tip = roots.git.committed(&repo, "build/REQ-001.md", "the greeting, verified");
    roots.git.run(&repo, &["branch", BRANCH, &tip]);
    roots.git.run(&repo, &["reset", "--quiet", "--hard", &root]);
    (roots, backends, root, tip)
}

// The first commit `change` gave the target's repository: the repository's
// one commit, under its message, holding the empty specification and nothing else.
fn first_commit(roots: &Roots) -> String {
    let repo = roots.repo();
    assert_eq!(roots.git.run(&repo, &["rev-list", "--all", "--count"]), "1", "one commit");
    let first = roots.git.head(&repo);
    assert_eq!(roots.git.subject(&repo, &first), "Start target target");
    assert_eq!(
        roots.git.run(&repo, &["ls-tree", "-r", "--name-only", &first]),
        "spec/contracts.json\nspec/design.json\nspec/spec.json",
        "the first commit holds the empty specification alone"
    );
    for (name, records) in
        [("spec", "requirements"), ("design", "decisions"), ("contracts", "contracts")]
    {
        let shown = roots.git.run(&repo, &["show", &format!("{first}:spec/{name}.json")]);
        let document: Value = serde_json::from_str(&shown).expect("a document");
        assert_eq!(document, serde_json::json!({records: []}), "{shown}");
    }
    first
}

// --- the store ---

// Every scenario copies the scripted adapters into a store and a registry, and
// the runtime digests each component it loads, so their size is test time. A
// per-package `debug` key in `[profile.dev.package]` outranks the nested
// build's `CARGO_PROFILE_DEV_DEBUG=0` and makes this component 14 MB (#597).
#[test]
fn component_size() {
    let size = fs::metadata(test_programs::ADAPTER_SCRIPT_SOURCE)
        .expect("the scripted source adapter")
        .len();
    assert!(size < 1_000_000, "the scripted source adapter is {size} bytes");
}

// A release the store holds is the adapter: nothing is fetched, the file is
// read, and the run proceeds through every turn to a change opened for the
// new target, which `show change` reviews. The target's repository is
// started with one commit of an empty specification, which `show spec` reads.
#[tokio::test]
async fn change_stored() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.targeted();
    let backends = roots.backends().await;
    let model = greeting_turns();

    let run = emery(roots.deployment(&["change", SOURCE]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let first = first_commit(&roots);
    assert_eq!(
        run.stdout,
        format!(
            "opened change 1 for target target\n  authored at {}\n  1 change: add REQ-NEW-1\n  \
             review it with `emery show change 1`\n",
            &first[..8]
        )
    );
    assert_eq!(roots.stored_files(), [stored_name(SOURCE)], "the store is read, never written");

    let shown = roots.run_idle(&["show", "change", "1"], &backends).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains("greeting.behaviour"), "{}", shown.stdout);
    let run = roots.run_idle(&["--format", "json", "show", "spec"], &backends).await;
    assert_ok(&run);
    let shown: Value = serde_json::from_str(&run.stdout).expect("one envelope");
    assert_eq!(shown["revision"], first.as_str(), "{shown}");
    assert_eq!(shown["document"]["requirements"], serde_json::json!([]), "{shown}");
}

// A new target is started once. A repository a run created and stopped in
// before its first commit is completed by the next run, and a later run
// finds the commit standing and makes none.
#[tokio::test]
async fn new_target_started() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.targeted();
    let repo = roots.repo();
    fs::create_dir_all(&repo).expect("creating the repository's directory");
    roots.git.run(&repo, &["init", "--quiet"]);

    for _ in 0..2 {
        let model = greeting_turns();
        assert_ok(&roots.run(&["change", SOURCE, "--config"], &backends, &model).await);
        model.assert_exhausted();
    }

    first_commit(&roots);
    assert_eq!(roots.git.branches(&repo), ["main"], "no result branch is created");
    assert_eq!(roots.git.run(&repo, &["status", "--porcelain"]), "", "nothing is left pending");
}

// --- the specification in the repository ---

// A repository Emery keeps whose first commit would not hold the empty
// specification alone is not started: an ignore rule leaving one document
// out, a file standing beside it, and a document already standing there with
// other bytes, which is never overwritten, each refuse the run naming the
// path, with no commit made. Once the operator clears it, the next run
// starts it.
#[tokio::test]
async fn new_target_unclean() {
    for (blocker, named) in [
        ("info/exclude", "`spec/design.json` is left out"),
        ("notes.txt", "`notes.txt` stands beside the specification"),
        ("spec/design.json", "`spec/design.json` holds other bytes than the empty specification"),
    ] {
        let roots = Roots::new();
        roots.stored(SOURCE, MOCK_SOURCE);
        let backends = roots.backends().await;
        roots.targeted();
        let repo = roots.repo();
        fs::create_dir_all(&repo).expect("creating the repository's directory");
        roots.git.run(&repo, &["init", "--quiet"]);
        let in_tree = blocker != "info/exclude";
        let path = if in_tree { repo.join(blocker) } else { repo.join(".git").join(blocker) };
        let held = fs::read_to_string(&path).unwrap_or_default();
        fs::create_dir_all(path.parent().expect("a parent")).expect("creating the parent");
        fs::write(&path, format!("{held}spec/design.json\n")).expect("planting the blocker");

        let run =
            roots.run_idle(&["--format", "json", "change", SOURCE, "--config"], &backends).await;

        let envelope = refused(&run, 3, "server_error");
        assert_message(&envelope, &format!("`./{TARGET_REPO}` would "));
        assert_message(&envelope, named);
        if in_tree {
            let left = fs::read_to_string(&path).expect("the blocker stands");
            assert_eq!(left, "spec/design.json\n", "{blocker}: never overwritten");
        }
        let unborn = roots.git.output(&repo, &["rev-parse", "--verify", "--quiet", "HEAD"]);
        assert!(!unborn.status.success(), "{blocker}: nothing is committed");

        // cleared, the next run starts the target
        if in_tree {
            fs::remove_file(&path).expect("removing the stray file");
        } else {
            fs::write(&path, held).expect("restoring the exclude file");
        }
        let model = greeting_turns();
        assert_ok(&roots.run(&["change", SOURCE, "--config"], &backends, &model).await);
        model.assert_exhausted();
        first_commit(&roots);
    }
}

// A link's target can spell the canonical bytes without being a document.
#[tokio::test]
async fn new_target_linked_document() {
    let roots = Roots::new();
    let backends = roots.backends().await;
    roots.targeted();
    let repo = roots.repo();
    fs::create_dir_all(repo.join("spec")).expect("creating spec");
    roots.git.run(&repo, &["init", "--quiet"]);
    let path = repo.join("spec/design.json");
    symlink(EMPTY_DESIGN, &path).expect("planting the link");

    let run = roots.run_idle(&["--format", "json", "change", SOURCE, "--config"], &backends).await;

    let envelope = refused(&run, 3, "server_error");
    assert_message(&envelope, "`spec/design.json`");
    assert_eq!(fs::read_link(path).expect("the link stands"), Path::new(EMPTY_DESIGN));
    assert!(
        !roots.git.output(&repo, &["rev-parse", "--verify", "--quiet", "HEAD"]).status.success()
    );
}

// Git can spell a new repository's initial branch as the result branch
// (`init.defaultBranch`), so the first commit makes `emery/<target>`. That
// branch is no build's: `change` and `build` refuse it, naming the branch
// and the rename that clears it, and once renamed the target is new again.
#[tokio::test]
async fn new_target_initial_branch() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let repo = roots.repo();
    fs::create_dir_all(&repo).expect("creating the repository's directory");
    roots.git.run(&repo, &["init", "--quiet", "--initial-branch", BRANCH]);

    for argv in
        [vec!["--format", "json", "change", SOURCE, "--config"], building("1", "p").to_vec()]
    {
        let run = roots.run_idle(&argv, &backends).await;
        let envelope = refused(&run, 1, "bad_request");
        assert_message(&envelope, &format!("result branch `{BRANCH}` of `./{TARGET_REPO}`"));
        assert_message(&envelope, &format!("branch -m {BRANCH} main"));
    }
    first_commit(&roots);

    // renamed, the target is new: a bootstrap over the first commit
    roots.git.run(&repo, &["branch", "-m", BRANCH, "main"]);
    let model = greeting_turns();
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert!(run.stdout.contains("  1 change: add REQ-NEW-1\n"), "{}", run.stdout);
    assert_eq!(roots.git.branches(&repo), ["main"]);
}

// Changes stand side by side for one target: `show spec` reads the
// repository alone, the empty specification its first commit holds; a
// second run opens change 2 without touching change 1; each reviews as
// authored; and no further commit is made.
#[tokio::test]
async fn changes_independent() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let repo = roots.repo();

    let model = greeting_turns();
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(change_of(&run), "1");
    let first = approve(&roots, &backends, "1").await;

    // what is current is read from the repository alone
    let run = roots.run_idle(&["show", "spec"], &backends).await;
    assert_ok(&run);
    assert!(!run.stdout.contains("greeting.behaviour"), "{}", run.stdout);

    // a second run opens its own change
    let model = ScriptedModel::answering([EXTRACT_TWO, GROUPING_TWO, SCENARIOS_TWO]);
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(change_of(&run), "2");
    let second = approve(&roots, &backends, "2").await;
    assert_ne!(second, first, "two requirements propose another specification");
    assert_eq!(approve(&roots, &backends, "1").await, first, "change 1 stands");
    let shown = roots.run_idle(&["show", "change", "2"], &backends).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains("farewell.behaviour"), "{}", shown.stdout);
    let listed = roots.run_idle(&["--format", "json", "change", "--list"], &backends).await;
    assert_ok(&listed);
    let listed: Value = serde_json::from_str(&listed.stdout).expect("one envelope");
    let ids: Vec<&Value> =
        listed["changes"].as_array().expect("changes").iter().map(|c| &c["id"]).collect();
    assert_eq!(ids, [1, 2], "{listed}");
    first_commit(&roots);
    assert_eq!(roots.git.branches(&repo), ["main"], "no result branch is created");
}

// A run that resolves no target is refused before anything loads or is
// saved, and the hint names the table.
#[tokio::test]
async fn change_target_required() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;

    let run = roots.run_idle(&["--format", "json", "change", SOURCE], &backends).await;

    let envelope = refused(&run, 1, "build-target-required");
    assert_message(
        &envelope,
        "the specification has no repository to live in: the run needs a `[target]` table \
         naming one",
    );
    assert_hint(&envelope, "add a `[target]` table");
}

#[tokio::test]
async fn contract_id_not_reused_from_merged_side() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let project = roots.project.path();
    roots.project.write(".gitignore", ".emery/\n");
    let spec = spec_of(&[(1, "greeting.behaviour")]);
    roots.project.write("docs/greeting.md", "Welcome.\n");
    roots.project.write("spec/spec.json", &spec);
    roots.project.write("spec/design.json", EMPTY_DESIGN);
    roots.project.write("spec/contracts.json", EMPTY_CONTRACTS);
    roots.git.commit(project, "the specification");
    let contract = json!({"contracts": [{"id": "CON-007", "name": "Old greeting",
        "description": "The original response.", "content": "Hello.\n", "requirements": []}]});
    roots.git.run(project, &["switch", "--quiet", "--create", "side"]);
    roots.project.write("spec/contracts.json", laid_out(&contract));
    roots.git.commit(project, "a contract, later dropped");
    roots.git.run(project, &["switch", "--quiet", "main"]);
    roots.project.write("notes.md", "notes\n");
    roots.git.commit(project, "notes");
    roots.git.run(project, &["merge", "--quiet", "--strategy", "ours", "--no-edit", "side"]);
    let head = roots.git.head(project);

    let extract = r#"{"claims": [{"kind": "contract", "id": "greeting.response",
        "path": "docs/greeting.md#L1", "content": "Welcome.\n", "requirements": []}]}"#;
    let name = r#"{"contracts": [{"claims": [{"claim": 0, "name": "Greeting",
        "description": "The greeting response."}]}]}"#;
    let model = ScriptedModel::answering([extract, name]);
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let review = reviewed(&roots, &backends, "1").await;
    let document = &review["document"];
    assert_eq!(document["numbered"], json!({"CON-NEW-1": "CON-008"}));
    assert_eq!(document["contracts"]["contracts"][0]["id"], "CON-008");
    assert_eq!(laid_out(&document["spec"]), spec.as_bytes());
    assert_eq!(roots.git.head(project), head);
    assert_eq!(roots.git.branches(project), ["main", "side"]);
    assert_eq!(roots.git.run(project, &["status", "--porcelain"]), "");
}

// A specification on the project checkout, read on first use, is changed with
// what no claim touches carried through byte for byte. Reviewed, a new
// requirement takes an id above every id the history reachable from the
// base held, through every parent: here one a side line held and the merge
// dropped. Nothing is committed, and no read copy remains.
#[tokio::test]
async fn propose_over_current() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let project = roots.project.path();
    roots.project.write(".gitignore", ".emery/\n");
    roots.project.write("spec/spec.json", spec_of(&[(1, "greeting.behaviour")]));
    roots.project.write("spec/design.json", EMPTY_DESIGN);
    roots.project.write("spec/contracts.json", EMPTY_CONTRACTS);
    let root = roots.git.commit(project, "the specification");

    // a side line that held REQ-005, merged with the main line's tree kept
    roots.git.run(project, &["switch", "--quiet", "--create", "side"]);
    roots
        .project
        .write("spec/spec.json", spec_of(&[(1, "greeting.behaviour"), (5, "farewell.behaviour")]));
    roots.git.commit(project, "a farewell, later dropped");
    roots.git.run(project, &["switch", "--quiet", "main"]);
    roots.project.write("notes.md", "notes\n");
    roots.git.commit(project, "notes");
    roots.git.run(project, &["merge", "--quiet", "--strategy", "ours", "--no-edit", "side"]);
    let head = roots.git.head(project);
    assert_ne!(head, root);

    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let run =
        roots.run(&["--format", "json", "change", SOURCE, "--config"], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let summary: Value = serde_json::from_str(&run.stdout).expect("change summary");
    assert_eq!(summary["change"], 1, "{summary}");
    assert_eq!((&summary["outcome"], &summary["authored-at"]), (&json!("opened"), &json!(head)));
    let review = reviewed(&roots, &backends, "1").await;
    let document = &review["document"];
    assert_eq!(document["base"], head, "{review}");
    assert_eq!(document["numbered"], serde_json::json!({"REQ-NEW-1": "REQ-006"}), "{review}");
    let proposed = &document["spec"];
    let base: Value = serde_json::from_str(&spec_of(&[(1, "greeting.behaviour")])).expect("JSON");
    assert_eq!(proposed["requirements"][0], base["requirements"][0], "the current greeting stands");
    assert_eq!(proposed["requirements"][1]["id"], "REQ-006", "{proposed}");
    assert_eq!(proposed["requirements"][1]["subject"], "welcome.behaviour");
    assert_eq!(roots.git.head(project), head, "nothing is committed");
    assert_eq!(roots.git.branches(project), ["main", "side"], "no branch is created");
    let reads: Vec<_> =
        fs::read_dir(project.join(".emery/vcs/reads")).expect("the reads").collect();
    assert!(reads.is_empty(), "every read's copy is removed: {reads:?}");
}

// A `spec.json` holding the greeting with one scenario per id of `scenarios`.
fn greeting_with(scenarios: &[&str]) -> String {
    let scenarios: Vec<Value> = scenarios
        .iter()
        .map(|id| {
            json!({"id": id, "name": format!("Answer {id}"), "given": [],
            "when": format!("it is requested as {id}"), "then": ["it answers"]})
        })
        .collect();
    let document = json!({"requirements": [{"id": "REQ-001", "subject": "greeting.behaviour",
        "statement": "GET /greeting.behaviour returns a static string.", "scenarios": scenarios}]});
    String::from_utf8(laid_out(&document)).expect("UTF-8")
}

// The ids of the greeting's scenarios in `spec`.
fn scenario_ids(spec: &Value) -> Vec<String> {
    spec["requirements"][0]["scenarios"]
        .as_array()
        .expect("scenarios")
        .iter()
        .map(|scenario| scenario["id"].as_str().unwrap_or("").to_owned())
        .collect()
}

// A criterion adding one scenario to the greeting, and its draft.
const EXTRACT_AGAIN: &str = r#"{"claims": [{"kind": "criterion", "id": "greeting.behaviour.again",
    "criterion": "A repeated request answers the same."}]}"#;
const SCENARIOS_AGAIN: &str = r#"{"requirements": [{"subject": "greeting.behaviour", "scenarios": [
    {"name": "Answer again", "given": [], "when": "it is requested again", "then": ["it answers the same"]}]}]}"#;

// A delivered withdrawal of the greeting's highest scenario leaves its id
// held in history, so a later change adding a scenario takes the next id
// above it, as reviewed and as published. A higher id a merged side line
// alone held is held too.
#[tokio::test]
async fn scenario_id_not_reused() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let repo = roots.repo();
    fs::create_dir_all(repo.join("spec")).expect("creating `spec/`");
    fs::write(repo.join("spec/spec.json"), greeting_with(&["SCN-001", "SCN-002"])).expect("spec");
    fs::write(repo.join("spec/design.json"), EMPTY_DESIGN).expect("design");
    fs::write(repo.join("spec/contracts.json"), EMPTY_CONTRACTS).expect("contracts");
    roots.git.commit(&repo, "the specification");

    // the withdrawal, delivered
    let withdraw = r#"{"claims": [{"kind": "retire", "id": "greeting.behaviour-repeat",
        "statement": "Withdraw REQ-001/SCN-002."}]}"#;
    let model = ScriptedModel::answering([withdraw]);
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let proposal = approve(&roots, &backends, "1").await;
    let model = ScriptedModel::answering([REPORT_REWORD, VERDICT_REWORD]);
    let run = roots.run(&building("1", &proposal), &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let delivered = roots.git.run(&repo, &["show", &format!("{BRANCH}:spec/spec.json")]);
    assert_eq!(scenario_ids(&serde_json::from_str(&delivered).expect("spec")), ["SCN-001"]);

    // a later addition, reviewed and built
    let model = ScriptedModel::answering([EXTRACT_AGAIN, SCENARIOS_AGAIN]);
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let review = reviewed(&roots, &backends, "2").await;
    assert_eq!(scenario_ids(&review["document"]["spec"]), ["SCN-001", "SCN-003"], "{review}");
    let proposal = review["revision"].as_str().expect("a proposal").to_owned();
    let verdict = r#"{"checks": [
        {"name": "greeting answers", "obligation": "REQ-001", "scenario": "SCN-001",
         "command": "test -f spec/spec.json", "status": "passed", "output": ""},
        {"name": "greeting answers again", "obligation": "REQ-001", "scenario": "SCN-003",
         "command": "test -f spec/spec.json", "status": "passed", "output": ""}]}"#;
    let model = ScriptedModel::answering([REPORT_REWORD, verdict]);
    let run = roots.run(&building("2", &proposal), &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let published = roots.git.run(&repo, &["show", &format!("{BRANCH}:spec/spec.json")]);
    let published: Value = serde_json::from_str(&published).expect("spec");
    assert_eq!(scenario_ids(&published), ["SCN-001", "SCN-003"]);

    // a higher id held on a merged side line alone
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let project = roots.project.path();
    roots.project.write(".gitignore", ".emery/\n");
    roots.project.write("spec/spec.json", greeting_with(&["SCN-001"]));
    roots.project.write("spec/design.json", EMPTY_DESIGN);
    roots.project.write("spec/contracts.json", EMPTY_CONTRACTS);
    roots.git.commit(project, "the specification");
    roots.git.run(project, &["switch", "--quiet", "--create", "side"]);
    roots.project.write("spec/spec.json", greeting_with(&["SCN-001", "SCN-004"]));
    roots.git.commit(project, "an example, later dropped");
    roots.git.run(project, &["switch", "--quiet", "main"]);
    roots.project.write("notes.md", "notes\n");
    roots.git.commit(project, "notes");
    roots.git.run(project, &["merge", "--quiet", "--strategy", "ours", "--no-edit", "side"]);
    let model = ScriptedModel::answering([EXTRACT_AGAIN, SCENARIOS_AGAIN]);
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let review = reviewed(&roots, &backends, "1").await;
    assert_eq!(scenario_ids(&review["document"]["spec"]), ["SCN-001", "SCN-005"], "{review}");
}

// Two runs of `change` for one target over one storage: the earlier run is
// held once it has read the target while a later run opens its own change.
// Released, the earlier run opens the next number, and neither disturbs the
// other.
#[tokio::test]
async fn change_overlapping() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.targeted();
    let repo = roots.repo();
    fs::create_dir_all(repo.join("spec")).expect("creating `spec/`");
    fs::write(repo.join("spec/spec.json"), spec_of(&[(1, "greeting.behaviour")]))
        .expect("writing the specification");
    fs::write(repo.join("spec/design.json"), EMPTY_DESIGN).expect("writing the design");
    fs::write(repo.join("spec/contracts.json"), EMPTY_CONTRACTS).expect("writing the contracts");
    roots.git.commit(&repo, "the specification");

    // hold the first run once it has read `spec/` and removed the working
    // copy it read it in, which every run claims at one path; the wrapper
    // lives on the read-only git mount and signals through the writable
    // project mount
    let held = roots.project.path().join(".emery/read-held");
    let release = roots.project.path().join(".emery/read-release");
    let wrapper = roots.git.root.path().join("gated-git");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\ncase \"$*\" in *'worktree remove'*) '{git}' \"$@\"; rc=$?; \
             if mkdir '{held}' 2>/dev/null; then n=0; while [ ! -e '{release}' ] && \
             [ $n -lt 1200 ]; do sleep 0.05; n=$((n+1)); done; fi; exit $rc;; esac\n\
             exec '{git}' \"$@\"\n",
            held = held.display(),
            release = release.display(),
            git = roots.git.binary().display(),
        ),
    )
    .expect("writing the gate");
    fs::set_permissions(&wrapper, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .expect("marking the gate executable");
    let backends = roots.git.backends_over(&wrapper).await;

    let earlier = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let later = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let args = ["--format", "json", "change", SOURCE, "--config"];
    let (earlier_run, later_run) = tokio::join!(roots.run(&args, &backends, &earlier), async {
        for _ in 0..600 {
            if held.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(held.exists(), "the earlier run reached its read of `spec/`");
        let run = roots.run(&args, &backends, &later).await;
        fs::write(&release, "").expect("releasing the earlier run");
        run
    });

    for (run, model, number) in [(&later_run, &later, 1), (&earlier_run, &earlier, 2)] {
        assert_ok(run);
        model.assert_exhausted();
        let summary: Value = serde_json::from_str(&run.stdout).expect("a summary");
        assert_eq!((&summary["outcome"], &summary["change"]), (&json!("opened"), &json!(number)));
    }
    let (first, second) =
        (approve(&roots, &backends, "1").await, approve(&roots, &backends, "2").await);
    assert_eq!(first, second, "the same sources over the same commit propose the same");
}

// A change is reviewed against what is current, its originals compared
// byte for byte. Moving the result branch onto a specification that adds a
// farewell beside the untouched greeting still resolves, the welcome now
// numbered above the farewell; once the commit the change was authored at
// is pruned from the repository, the review is refused naming it.
#[tokio::test]
async fn change_moved_base() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let project = roots.project.path();
    let specified = |requirements: &[(u32, &str)]| {
        roots.project.write(".gitignore", ".emery/\n");
        roots.project.write("spec/spec.json", spec_of(requirements));
        roots.project.write("spec/design.json", EMPTY_DESIGN);
        roots.project.write("spec/contracts.json", EMPTY_CONTRACTS);
    };
    specified(&[(1, "greeting.behaviour")]);
    let base = roots.git.commit(project, "the specification");

    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let run =
        roots.run(&["--format", "json", "change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let summary: Value = serde_json::from_str(&run.stdout).expect("change summary");
    assert_eq!(summary["changes"], json!([{"operation": "add", "id": "REQ-NEW-1"}]));
    let review = reviewed(&roots, &backends, "1").await;
    assert_eq!(review["document"]["numbered"], json!({"REQ-NEW-1": "REQ-002"}), "{review}");

    // the result branch moves onto a specification that also states a farewell
    specified(&[(1, "greeting.behaviour"), (3, "farewell.behaviour")]);
    let moved = roots.git.commit(project, "a farewell");
    roots.git.run(project, &["branch", BRANCH, &moved]);
    let review = reviewed(&roots, &backends, "1").await;
    let document = &review["document"];
    assert_eq!((&document["authored-at"], &document["base"]), (&json!(base), &json!(moved)));
    assert_eq!(document["numbered"], json!({"REQ-NEW-1": "REQ-004"}), "{document}");
    let changes: Vec<(&Value, &Value)> = document["changes"]
        .as_array()
        .expect("changes")
        .iter()
        .map(|change| (&change["operation"], &change["id"]))
        .collect();
    assert_eq!(changes, [(&json!("add"), &json!("REQ-004"))], "the farewell is no change of it");

    // the base commit is rewritten away and pruned
    roots.git.run(project, &["switch", "--quiet", "--orphan", "rewritten"]);
    roots.checkout_targeted();
    specified(&[(1, "greeting.behaviour"), (3, "farewell.behaviour")]);
    let tip = roots.git.commit(project, "rewritten");
    roots.git.run(project, &["branch", "--force", BRANCH, &tip]);
    roots.git.run(project, &["branch", "--delete", "--force", "main"]);
    roots.git.run(project, &["reflog", "expire", "--expire=now", "--all"]);
    roots.git.run(project, &["gc", "--quiet", "--prune=now"]);
    assert!(
        !roots
            .git
            .output(project, &["cat-file", "-e", &format!("{base}^{{commit}}")])
            .status
            .success(),
        "the base commit is gone"
    );

    let run = roots.run_idle(&["--format", "json", "show", "change", "1"], &backends).await;
    let envelope = refused(&run, 2, "revision-not-found");
    assert_message(
        &envelope,
        &format!("was authored at commit `{base}`, which `.` no longer holds"),
    );
    assert_hint(&envelope, "abandon the change and author it again");
    assert_ok(&roots.run_idle(&["show", "spec"], &backends).await);
}

// Once the result branch exists its tip is current, wherever the checkout
// stands: a checkout holding commits the tip lacks is refused
// `checkout-ahead` by every verb that would change the target, a milestone's
// opening included, naming both refs and both commits, while `show` still
// reads the tip; and the operator's conditional move of the branch onto the
// checkout is what adopts it. No verb moves `HEAD`, and deleting the
// engine's storage changes none of it.
#[tokio::test]
async fn checkout_ahead() {
    let (roots, backends, _, tip) = published().await;
    let repo = roots.repo();
    roots.git.run(&repo, &["merge", "--quiet", "--ff-only", BRANCH]);

    // the operator takes the result onto their line and commits beyond it
    fs::write(repo.join("notes.md"), "later\n").expect("writing a note");
    let ahead = roots.git.committed(&repo, "notes.md", "notes");
    let reflog = roots.git.reflog(&repo);
    let shown = roots.run_idle(&["--format", "json", "show", "spec"], &backends).await;
    assert_ok(&shown);
    for argv in [
        building("1", "p").to_vec(),
        vec!["--format", "json", "change", SOURCE, "--config"],
        vec!["--format", "json", "change", "1", "--milestone", "--config"],
    ] {
        let run = roots.run_idle(&argv, &backends).await;
        let envelope = refused(&run, 1, "checkout-ahead");
        assert_message(
            &envelope,
            &format!(
                "`HEAD` of `./{TARGET_REPO}` is at `{ahead}`, which holds commits it lacks: \
                 result branch `{BRANCH}` is at `{tip}`; nothing was changed"
            ),
        );
        assert_hint(&envelope, "git update-ref refs/heads/emery/<target>");
    }
    assert_eq!(roots.git.result(&repo), tip, "the branch stands");

    // over storage of its own, as a cleared `.emery/storage` is, the branch alone decides
    let fresh = roots.backends().await;
    let run = roots.run_idle(&building("1", "p"), &fresh).await;
    refused(&run, 1, "checkout-ahead");

    // the operator selects the checkout's commit, conditionally on the tip:
    // the target is current again, with no change saved for it
    roots.git.run(&repo, &["update-ref", &format!("refs/heads/{BRANCH}"), &ahead, &tip]);
    let run = roots.run_idle(&building("1", "p"), &fresh).await;
    refused(&run, 2, "not_found");
    assert_eq!(roots.git.head(&repo), ahead, "no verb moves `HEAD`");
    assert_eq!(roots.git.reflog(&repo), reflog, "the operator's commit is the last `HEAD` move");
}

// A checkout whose line and the result branch's each hold commits the other
// lacks is refused `checkout-diverged`, naming both; once the operator
// integrates both lines on their own branch and selects that commit, the
// target is current again.
#[tokio::test]
async fn checkout_diverged() {
    let (roots, backends, _, tip) = published().await;
    let repo = roots.repo();

    // a line of the operator's own, off the root and not through the tip
    fs::write(repo.join("notes.md"), "theirs\n").expect("writing a note");
    let theirs = roots.git.committed(&repo, "notes.md", "notes");
    let run = roots.run_idle(&building("1", "p"), &backends).await;
    let envelope = refused(&run, 1, "checkout-diverged");
    assert_message(
        &envelope,
        &format!(
            "`HEAD` of `./{TARGET_REPO}` is at `{theirs}`, which has diverged from it: result \
             branch `{BRANCH}` is at `{tip}`"
        ),
    );
    assert_hint(&envelope, "integrate `emery/<target>` and the reported checkout commit");
    assert_ok(&roots.run_idle(&["show", "spec"], &backends).await);

    // both lines integrated and the merge selected
    roots.git.run(&repo, &["merge", "--quiet", "--no-edit", BRANCH]);
    let merged = roots.git.head(&repo);
    roots.git.run(&repo, &["update-ref", &format!("refs/heads/{BRANCH}"), &merged, &tip]);
    let run = roots.run_idle(&building("1", "p"), &backends).await;
    refused(&run, 2, "not_found");
    assert_eq!(roots.git.result(&repo), merged);
}

// An orphan checkout beside the result branch reads the branch's tip.
#[tokio::test]
async fn orphan_with_result() {
    let (roots, backends, _, tip) = published().await;
    let repo = roots.repo();
    roots.git.run(&repo, &["switch", "--quiet", "--orphan", "empty"]);

    assert_ok(&roots.run_idle(&["show", "spec"], &backends).await);
    let run = roots.run_idle(&building("1", "p"), &backends).await;
    refused(&run, 2, "not_found");
    assert_eq!(roots.git.result(&repo), tip);
    assert_eq!(roots.git.run(&repo, &["symbolic-ref", "HEAD"]), "refs/heads/empty");
}

// An unborn project checkout is no target to propose for or to build: both
// verbs are refused `checkout-uncommitted` before any adapter loads, hinted to a
// new target, and the checkout is left as it was.
#[tokio::test]
async fn checkout_unborn() {
    let roots = Roots::new();
    let project = roots.project.path();
    roots.git.run(project, &["init", "--quiet"]);
    roots.checkout_targeted();
    roots.project.write("notes.txt", "operator's work\n");
    roots.git.run(project, &["add", "notes.txt"]);
    let backends = roots.backends().await;

    let run = roots.run_idle(&["--format", "json", "change", SOURCE, "--config"], &backends).await;
    assert_hint(&refused(&run, 1, "checkout-uncommitted"), "omit `repository` from `[target]`");
    let run = roots.run_idle(&building("1", "p"), &backends).await;
    assert_hint(&refused(&run, 1, "checkout-uncommitted"), "omit `repository` from `[target]`");

    assert!(roots.git.branches(project).is_empty(), "the project still has no commit");
    assert_eq!(roots.git.run(project, &["diff", "--cached", "--name-only"]), "notes.txt");
    assert!(!project.join("spec").exists(), "nothing was written to the checkout");
}

// A project checkout holding code and no specification is no target to propose
// for: `change` naming it is refused `target-unmanaged` before any adapter
// loads, and a `spec/` of the operator's own there is refused
// `spec-ambiguous`, naming what it holds. Nothing is saved or committed.
#[tokio::test]
async fn checkout_unmanaged() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let base = roots.git.commit(roots.project.path(), "project");
    let project = roots.project.path();

    let run = roots.run_idle(&["--format", "json", "change", SOURCE, "--config"], &backends).await;
    let envelope = refused(&run, 1, "target-unmanaged");
    assert_message(
        &envelope,
        &format!(
            "commit `{base}`, `HEAD` of `.` (result branch `{BRANCH}` absent), holds code and no \
             `spec/` specification"
        ),
    );
    assert_hint(&envelope, "name a new target");
    assert_hint(&envelope, "git branch emery/<target> origin/emery/<target>");

    // the operator's own `spec/`
    roots.project.write("spec/notes.md", "the operator's\n");
    let base = roots.git.commit(project, "notes");
    let run = roots.run_idle(&["--format", "json", "change", SOURCE, "--config"], &backends).await;
    let envelope = refused(&run, 1, "spec-ambiguous");
    assert_message(
        &envelope,
        &format!("`spec/` at commit `{base}` holds `notes.md` and no system specification"),
    );
    assert_eq!(roots.git.branches(project), ["main"], "nothing is committed");
    let run = roots.run_idle(&["--format", "json", "show", "change", "1"], &backends).await;
    refused(&run, 2, "not_found");
}

// The tree a build claims for the target `target` under the project: a
// working copy over a commit, or a new target's throwaway repository; and
// the copy a new target's candidate is verified in beside it.
const TREE: &str = ".emery/vcs/worktrees/target.1";
const NEXT_TREE: &str = ".emery/vcs/worktrees/target.2";

// A new target's approved change is built in a working copy of its
// repository cut at the first commit `change` gave it: the mock target
// initialises it with its layout, and the build turn writes the greeting.
// The candidate is a child of that first commit holding the reviewed
// specification byte for byte, which the verify turn checks in a clean copy
// cut at it. Nothing lands in the project, no working copy remains, and the
// change is completed.
#[tokio::test]
async fn build_bootstrap() {
    let (roots, backends, proposal) = opened().await;
    let mount = roots.project.path();
    let repo = roots.repo();
    let first = first_commit(&roots);
    let reflog = roots.git.reflog(&repo);

    let review = reviewed(&roots, &backends, "1").await;

    let model = bootstrapping();
    let run = roots.run(&building("1", &proposal)[2..], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert!(
        run.stdout.starts_with(&format!(
            "published change 1 (proposal {proposal}) for target target\n  base {}\n  \
             repository ./{TARGET_REPO}\n  1 change: add REQ-001\n  unproven: REQ-001\n  \
             initialised 2 files\n  \
             covered 1/1, written 2 files\n  verified: 1 check passed\n  result branch ",
            &first[..8]
        )),
        "{}",
        run.stdout
    );
    let seen = model.seen();
    let lent = lent(&model);
    assert_eq!(lent, ["", ""], "each turn is lent the whole of its call's working copy");
    assert!(model.lent()[0].is_some_and(|lend| lend.writable), "the build's lend is writable");
    assert!(
        seen[0].messages[0].starts_with(&format!(
            "Build proposal `{proposal}`, bound to adapter `acme:target`.\n\n"
        )),
        "{}",
        seen[0].messages[0]
    );
    assert_eq!(seen[1].tools, ["list_docs", "read_doc"], "the verify turn writes nothing");

    // the candidate, over the first commit in the target's own repository
    let candidate = roots.git.result(&repo);
    assert!(run.stdout.contains(&format!("  result branch {BRANCH} at {candidate}\n")));
    assert!(run.stdout.contains("  change 1 completed\n"), "{}", run.stdout);
    assert_eq!(roots.git.run(&repo, &["cat-file", "-t", &candidate]), "commit");
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{candidate}^")]), first);
    assert_eq!(roots.git.subject(&repo, &candidate), format!("Build proposal {proposal}"));
    for name in ["spec", "design", "contracts"] {
        let committed =
            roots.git.output(&repo, &["show", &format!("{candidate}:spec/{name}.json")]);
        assert_eq!(committed.stdout, laid_out(&review["document"][name]), "{name}");
    }

    // the checkout stays at the first commit, and no working copy remains
    assert_eq!(roots.git.branches(&repo), [BRANCH, "main"]);
    assert_eq!(roots.git.head(&repo), first, "`HEAD` stays on the first commit");
    assert_eq!(roots.git.reflog(&repo), reflog, "`HEAD` never moves");
    let listed = roots.git.run(&repo, &["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 1, "{listed}");
    assert!(!mount.join(TREE).exists(), "the build's tree is removed");
    assert!(!mount.join(NEXT_TREE).exists(), "no second tree is claimed");
    assert!(roots.project.read("build/index.md").is_none(), "nothing lands in the project");
    assert!(!mount.join(".git").exists(), "the project is no repository");

    // the change is completed, still readable, and the next is authored over the result
    let read = roots.run_idle(&["--format", "json", "change", "1"], &backends).await;
    assert_ok(&read);
    let read: Value = serde_json::from_str(&read.stdout).expect("one envelope");
    assert_eq!(read["state"], "completed", "{read}");
    let delivery = json!({"id": 1, "digest": read["digest"], "proposal": proposal,
        "commit": candidate});
    assert_eq!(read["delivery"], delivery, "{read}");
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let next =
        roots.run(&["--format", "json", "change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&next);
    model.assert_exhausted();
    let summary: Value = serde_json::from_str(&next.stdout).expect("the change");
    assert_eq!((&summary["change"], &summary["authored-at"]), (&json!(2), &json!(candidate)));
    assert_eq!(roots.git.reflog(&repo), reflog);
}

// A new target's repair reports as written only what the builds changed. The
// first build writes an attribute that converts Markdown at checkout, so the
// scaffolded `build/README.md` the candidate carries checks out with other
// bytes than the initialisation wrote; it is still no file the builds wrote.
#[tokio::test]
async fn repair_scaffolded() {
    const WRITE: &str = r##"{"files": [
        {"path": ".gitattributes", "content": "*.md text eol=crlf\n"},
        {"path": "build/index.md", "content": "# Index\n\n- REQ-001\n"},
        {"path": "build/REQ-001.md", "content": "# REQ-001\n\nWHEN `/greeting` is requested THEN the response is `hello`\n"}]}"##;
    const FAILED: &str = r#"{"checks": [{"name": "greeting answers", "obligation": "REQ-001",
        "scenario": "SCN-001", "command": "grep -q hello build/REQ-001.md", "status": "failed",
        "output": "no greeting"}]}"#;
    const REPAIRED: &str = r#"{"covered": ["REQ-001"], "written": []}"#;

    let (roots, backends, proposal) = opened().await;
    let model = ScriptedModel::answering([REPORT_GREETING, FAILED, REPAIRED, VERDICT_GREETING])
        .calling(0, [("write_files", WRITE)]);
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    assert_eq!(
        receipt["initialised"],
        serde_json::json!([".gitignore", "build/README.md"]),
        "{receipt}"
    );
    assert_eq!(
        receipt["written"],
        serde_json::json!([".gitattributes", "build/REQ-001.md", "build/index.md"]),
        "the scaffold the builds left as it was is not written: {receipt}"
    );
    let candidate = receipt["result"].as_str().expect("the candidate");
    assert!(roots.git.subject(&roots.repo(), candidate).starts_with("Build proposal "));
}

// An ignore rule a build writes over the specification cannot leave it out of a new
// target's candidate: the first commit tracks the three documents, and Git
// commits a change to a tracked file whatever is ignored.
#[tokio::test]
async fn build_bootstrap_ignored_spec() {
    let (roots, backends, proposal) = opened().await;
    let repo = roots.repo();
    let model = ScriptedModel::answering([REPORT_GREETING, VERDICT_GREETING]).calling(
        0,
        [(
            "write_files",
            r##"{"files": [{"path": ".gitignore", "content": "*.json\n"},
                {"path": "build/index.md", "content": "# Index\n\n- REQ-001\n"},
                {"path": "build/REQ-001.md", "content": "# REQ-001\n\nhello\n"}]}"##,
        )],
    );
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    let candidate = receipt["result"].as_str().expect("the candidate");
    assert_eq!(
        roots.git.run(&repo, &["ls-tree", "-r", "--name-only", candidate, "spec/"]),
        "spec/contracts.json\nspec/design.json\nspec/spec.json",
        "the candidate carries the three documents"
    );
}

// A build that plants an executable hook in a new target's repository, and
// points that repository's own config at it, runs nothing when the engine
// commits the candidate: the version-control backend pins hooks off for
// every command it runs. The harness's global config already disables
// hooks, so the repository's own `core.hooksPath`, which overrides it, is
// what would run the hook without the backend's pin.
#[tokio::test]
async fn build_bootstrap_hook() {
    use std::os::unix::fs::PermissionsExt as _;

    let (roots, backends, proposal) = opened().await;
    let gitdir = roots.repo().join(".git");
    let marker = roots.registry.path().join("hook-ran");

    // the build turn plants the hook; the verify turn answers its verdict
    let turns = std::sync::atomic::AtomicUsize::new(0);
    let (planted, ran) = (gitdir.clone(), marker.clone());
    let model = ScriptedModel::default().then(move || {
        if turns.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
            return VERDICT_GREETING.to_owned();
        }
        let hooks = planted.join("hooks");
        fs::create_dir_all(&hooks).expect("creating the hooks directory");
        for hook in ["pre-commit", "commit-msg", "post-commit"] {
            let path = hooks.join(hook);
            fs::write(&path, format!("#!/bin/sh\ntouch '{}'\n", ran.display()))
                .expect("planting the hook");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        let config = planted.join("config");
        let text = fs::read_to_string(&config).expect("the repository's config");
        let text = format!("{text}[core]\n\thooksPath = {}\n", hooks.display());
        fs::write(&config, text).expect("pointing the config at the hooks");
        r#"{"covered": ["REQ-001"], "written": []}"#.to_owned()
    });
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    assert_eq!(model.seen().len(), 2, "one build turn, one verify turn");
    assert!(!marker.exists(), "no hook ran when the candidate was committed");
}

// A specification on first use is built in a working copy of its repository cut at
// the proposal's base: the welcome added, the greeting kept and judged, and
// a tag spelled as the result branch never read as one. The candidate is a
// child of the base holding the welcome and the proposed specification. Only the
// local branch of that name moves, not the tag.
#[tokio::test]
async fn build_over_current() {
    let (roots, backends, base, proposal) = welcomed().await;
    let repo = roots.repo();
    let mount = roots.project.path();
    roots.git.run(&repo, &["tag", BRANCH, &base]);
    let reflog = roots.git.reflog(&repo);

    let model = welcoming();
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    assert_eq!(receipt["proposal"], proposal.as_str(), "{receipt}");
    assert_eq!(receipt["base"], base.as_str(), "{receipt}");
    assert_eq!(receipt["change"], 1, "{receipt}");
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("refs/tags/{BRANCH}")]), base);
    assert_eq!(receipt["keep"], serde_json::json!(["REQ-001"]), "{receipt}");
    assert!(
        receipt.get("initialised").is_none(),
        "an existing specification is not scaffolded: {receipt}"
    );
    assert_eq!(receipt["written"], serde_json::json!(["build/REQ-002.md"]), "{receipt}");
    assert_eq!(receipt["checks"].as_array().map(Vec::len), Some(2), "{receipt}");
    assert_eq!(lent(&model)[0], "", "the build is lent the whole of its working copy");
    let brief = &model.seen()[0].messages[0];
    assert!(brief.contains("### Add `REQ-002`"), "{brief}");
    assert!(brief.contains("## Kept records"), "{brief}");

    assert_eq!(roots.git.branches(&repo), [BRANCH, "main"]);
    assert_eq!(roots.git.head(&repo), base, "`HEAD` stays");
    assert_eq!(roots.git.reflog(&repo), reflog, "`HEAD` never moves");
    let candidate = receipt["result"].as_str().expect("the candidate");
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{candidate}^")]), base);
    assert_eq!(roots.git.subject(&repo, candidate), format!("Build proposal {proposal}"));
    assert_eq!(roots.git.result(&repo), candidate);
    assert!(!mount.join(TREE).exists(), "the working copy is removed");
    let listed = roots.git.run(&repo, &["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 1, "{listed}");
}

// A verdict that does not pass is repaired once under real Git. The first
// build's shell writes the welcome, links to it, deletes a base file, and
// writes a script with CRLF endings the repository's attributes convert; the
// repair's tree, cut at the base, holds every change before its turn, the
// script as a checkout of the candidate holds it, and its brief lists the
// failed check. Both candidates are children of the
// base, and only the repair is published: the first stays unreachable from
// every ref.
#[tokio::test]
async fn build_repaired() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    let (roots, backends, _) = greeted().await;
    let repo = roots.repo();
    fs::write(repo.join("NOTES.md"), "notes the build retires\n").expect("writing the notes");
    let base = roots.git.committed(&repo, "NOTES.md", "the notes");
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    let before = roots.git.checkout(&repo);

    let copy = roots.project.path().join(TREE);
    let turn = AtomicUsize::new(0);
    let held = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&held);
    let model = ScriptedModel::default().then(move || match turn.fetch_add(1, Ordering::SeqCst) {
        0 => {
            fs::create_dir_all(copy.join("build")).expect("creating `build/`");
            fs::write(copy.join("build/REQ-002.md"), "# REQ-002\n").expect("the welcome");
            symlink("REQ-002.md", copy.join("build/latest.md")).expect("the link");
            fs::remove_file(copy.join("NOTES.md")).expect("retiring the notes");
            fs::write(copy.join(".gitattributes"), "*.sh text eol=lf\n").expect("the attributes");
            fs::write(copy.join("build/run.sh"), "echo ok\r\n").expect("the script");
            REPORT_BARE.to_owned()
        }
        1 => r#"{"checks": [
            {"name": "welcome answers", "obligation": "REQ-002", "scenario": "SCN-001",
             "command": "grep -q welcome build/REQ-002.md", "status": "failed",
             "output": "no welcome"},
            {"name": "greeting stands", "obligation": "REQ-001",
             "command": "test -f spec/spec.json", "status": "passed", "output": ""}]}"#
            .to_owned(),
        2 => {
            let link = fs::read_link(copy.join("build/latest.md")).ok();
            let welcome = fs::read_to_string(copy.join("build/REQ-002.md")).ok();
            let notes = copy.join("NOTES.md").exists();
            let script = fs::read(copy.join("build/run.sh")).ok();
            *seen.lock().expect("held") = Some((welcome, link, notes, script));
            fs::write(copy.join("build/REQ-002.md"), "# REQ-002\n\nwelcome\n").expect("repair");
            REPORT_BARE.to_owned()
        }
        _ => VERDICT_WELCOME.to_owned(),
    });
    let proposal = approve(&roots, &backends, "1").await;
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    assert_eq!(model.seen().len(), 4, "a build and a verification, then each once more");
    let (welcome, link, notes, script) = held.lock().expect("held").take().expect("the repair ran");
    assert_eq!(welcome.as_deref(), Some("# REQ-002\n"), "the written file is carried");
    assert_eq!(link, Some(PathBuf::from("REQ-002.md")), "the link is carried as a link");
    assert!(!notes, "the deletion is carried");
    assert_eq!(script.as_deref(), Some(&b"echo ok\n"[..]), "the script as the candidate holds it");
    let brief = &model.seen()[2].messages[0];
    assert!(brief.contains("## Failed verification"), "{brief}");
    assert!(
        brief.contains("- `REQ-002` scenario `SCN-001`: `welcome answers` failed: no welcome"),
        "{brief}"
    );
    assert!(!model.seen()[0].messages[0].contains("## Failed verification"));

    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    let candidate = receipt["result"].as_str().expect("the candidate");
    assert_eq!(receipt["result"], candidate, "{receipt}");
    assert_eq!(roots.git.result(&repo), candidate, "the repair is published");
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{candidate}^")]), base);
    assert_eq!(
        roots.git.run(&repo, &["show", &format!("{candidate}:build/REQ-002.md")]),
        "# REQ-002\n\nwelcome"
    );
    let listed = roots.git.run(&repo, &["ls-tree", candidate, "build/latest.md", "NOTES.md"]);
    assert!(listed.starts_with("120000 blob"), "the link is committed as one: {listed}");
    assert!(!listed.contains("NOTES.md"), "{listed}");
    let failed: Vec<String> = roots
        .git
        .run(&repo, &["fsck", "--unreachable", "--no-reflogs"])
        .lines()
        .filter_map(|line| line.strip_prefix("unreachable commit "))
        .map(str::to_owned)
        .collect();
    let [first] = failed.as_slice() else { panic!("one unreachable candidate: {failed:?}") };
    assert_ne!(first, candidate);
    assert!(roots.git.subject(&repo, first).starts_with("Build proposal "));
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{first}^")]), base);
    assert_eq!(roots.git.checkout(&repo), before, "the checkout never moves");
    assert!(!roots.project.path().join(TREE).exists(), "every tree is removed");
}

#[tokio::test]
async fn publish_over_current() {
    let (roots, backends, base, proposal) = welcomed().await;
    let repo = roots.repo();
    let before = roots.git.checkout(&repo);
    let model = welcoming();
    let run = roots.run(&building("1", &proposal)[2..], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let result = roots.git.result(&repo);
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{result}^")]), base);
    assert_eq!(roots.git.run(&repo, &["reflog", "show", "--format=%H", BRANCH]), result);
    assert_eq!(roots.git.checkout(&repo), before);
    for line in [
        format!("  repository ./{TARGET_REPO}"),
        format!("  result branch {BRANCH} at {result}"),
        "  change 1 completed".into(),
        format!("  git -C ./{TARGET_REPO} diff {base} {result}"),
        "  the checkout did not move".into(),
    ] {
        assert!(run.stdout.lines().any(|actual| actual == line), "{}", run.stdout);
    }
}

#[tokio::test]
async fn publish_checked_out() {
    let (roots, backends, base) = greeted().await;
    let repo = roots.repo();
    roots.git.run(&repo, &["switch", "-c", BRANCH]);
    let before = roots.git.checkout(&repo);
    let model = ScriptedModel::answering(REWORD);
    assert_ok(&roots.run(&["change", SOURCE, "--config"], &backends, &model).await);
    model.assert_exhausted();
    let model = ScriptedModel::answering([REPORT_REWORD, VERDICT_REWORD]);
    let proposal = approve(&roots, &backends, "1").await;
    let run = roots.run(&building("1", &proposal), &backends, &model).await;
    let refusal = refused(&run, 3, "server_error");
    model.assert_exhausted();
    assert_message(&refusal, BRANCH);
    assert_message(&refusal, "another working copy has checked out");
    assert_eq!(roots.git.result(&repo), base);
    assert_eq!(roots.git.checkout(&repo), before);
}

// A published change whose completion was interrupted is finished by a
// retry of its approval after another change was delivered over it. Git
// proves the delivery from the candidate's receipt, its parent and its
// `spec/`, so nothing is built and no tree is claimed: each retry names an
// adapter the store lacks, and a build loads it before claiming a tree. A retry after completion reports the
// delivery again, and another change's approval cannot claim it.
#[tokio::test]
async fn resume_after_later_delivery() {
    let (roots, backends, base, proposal) = welcomed().await;
    let repo = roots.repo();
    let model = ScriptedModel::answering(REWORD);
    assert_ok(&roots.run(&["change", SOURCE, "--config"], &backends, &model).await);
    model.assert_exhausted();

    // change 1 published, its completion interrupted
    let faults = Faults::default();
    let keyvalue = FaultyKeyValue::new(faults.clone(), backends.keyvalue.clone());
    let model = welcoming();
    faults.interrupt("change.1");
    let run = roots
        .deployment(&building("1", &proposal))
        .captured()
        .run(backends.clone().keyvalue(keyvalue).model(model.clone()), link)
        .await
        .expect("the deployment assembles and the command runs");
    let refusal = refused(&run, 3, "server_error");
    model.assert_exhausted();
    let first = roots.git.result(&repo);
    assert_message(
        &refusal,
        &format!("published `{first}` to `{BRANCH}`, but change 1 was not completed"),
    );

    // change 2 delivered over it, the welcome it leaves untouched kept and
    // judged beside the reworded greeting
    let later = approve(&roots, &backends, "2").await;
    let report = r#"{"covered": ["REQ-001", "REQ-002"], "written": []}"#;
    let verdict = r#"{"checks": [
        {"name": "greeting answers", "obligation": "REQ-001", "scenario": "SCN-001",
         "command": "test -f spec/spec.json", "status": "passed", "output": ""},
        {"name": "welcome stands", "obligation": "REQ-002",
         "command": "grep -q welcome build/REQ-002.md", "status": "passed", "output": ""}]}"#;
    let model = ScriptedModel::answering([report, verdict]);
    let run = roots.run(&building("2", &later), &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let delivery: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    assert_eq!(delivery["keep"], serde_json::json!(["REQ-002"]), "{delivery}");
    let judged: Vec<&str> = delivery["checks"]
        .as_array()
        .expect("the checks")
        .iter()
        .filter_map(|check| check["obligation"].as_str())
        .collect();
    assert_eq!(judged, ["REQ-001", "REQ-002"], "{delivery}");
    let second = roots.git.result(&repo);
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{second}^")]), first);

    // change 1 completed, building nothing
    let run = roots.run_idle(&retrying(&proposal), &backends).await;
    assert_ok(&run);
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    assert_eq!(
        receipt,
        serde_json::json!({"change": 1, "proposal": proposal, "target": "target",
            "repository": format!("./{TARGET_REPO}"), "branch": BRANCH, "base": base,
            "result": first, "outcome": "already-published"})
    );
    let read = roots.run_idle(&["--format", "json", "change", "1"], &backends).await;
    let completed: Value = serde_json::from_str(&read.stdout).expect("one change");
    assert_eq!(completed["state"], "completed", "{completed}");
    assert_eq!(completed["delivery"]["proposal"], proposal.as_str(), "{completed}");
    assert_eq!(completed["delivery"]["commit"], first.as_str(), "{completed}");
    assert_eq!(roots.git.result(&repo), second, "the result branch stays");

    // reported again, and claimed by no other approval
    let run = roots.run_idle(&retrying(&proposal)[2..], &backends).await;
    assert_ok(&run);
    let opening = format!("already published change 1 (proposal {proposal}) for target target");
    assert!(run.stdout.starts_with(&opening), "{}", run.stdout);
    let run = roots.run_idle(&retrying(&later), &backends).await;
    let refusal = refused(&run, 1, "proposal-stale");
    for named in [proposal.as_str(), later.as_str(), first.as_str()] {
        assert_message(&refusal, named);
    }
    let reread = roots.run_idle(&["--format", "json", "change", "1"], &backends).await;
    assert_eq!(reread.stdout, read.stdout, "neither retry writes the change");
    assert_eq!(roots.git.result(&repo), second);
}

// A verify turn whose shell rewrote a file the candidate carries is refused
// whatever it answered: the path is named, nothing moves, and the
// candidate's copy stays as the verification left it.
#[tokio::test]
async fn build_verify_wrote() {
    let (roots, backends, base, proposal) = welcomed().await;
    let repo = roots.repo();
    let copy = roots.project.path().join(TREE);

    let shell = copy.clone();
    let model = ScriptedModel::answering([REPORT_WELCOME])
        .calling(0, [("write_files", WRITE_WELCOME)])
        .then(move || {
            fs::write(shell.join("build/REQ-002.md"), "# REQ-002, repaired\n")
                .expect("rewriting the build");
            VERDICT_WELCOME.to_owned()
        });
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 1, "verify-failed");
    assert_message(
        &envelope,
        &format!(
            "the verification of proposal `{proposal}` changed the tree it judged, so its \
             verdict is refused:\n- build/REQ-002.md"
        ),
    );
    assert_hint(&envelope, ".emery/vcs/worktrees/");
    assert_eq!(model.seen().len(), 2);
    assert_eq!(roots.git.branches(&repo), ["main"], "no branch is created");
    assert_eq!(roots.git.head(&repo), base);
    assert_eq!(
        fs::read_to_string(copy.join("build/REQ-002.md")).expect("the copy stays"),
        "# REQ-002, repaired\n",
        "left for inspection"
    );
}

// The verification runs in a clean copy of the candidate: output the build
// left that the repository ignores is not there, and the candidate carries
// the build's files and the proposed documents byte for byte over the base.
#[tokio::test]
async fn build_candidate_clean() {
    let (roots, backends, base, proposal) = welcomed().await;
    let repo = roots.repo();
    let copy = roots.project.path().join(TREE);

    let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (shell, held) = (copy.clone(), seen.clone());
    let model = ScriptedModel::answering([REPORT_IGNORED])
        .calling(0, [("write_files", WRITE_IGNORED)])
        .then(move || {
            *held.lock().expect("held") =
                Some((shell.join("build/out.cache").exists(), shell.join(".gitignore").exists()));
            VERDICT_WELCOME.to_owned()
        });
    let review = reviewed(&roots, &backends, "1").await;
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(
        *seen.lock().expect("seen"),
        Some((false, true)),
        "the copy holds the ignore file and not what it ignores"
    );
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    let candidate = receipt["result"].as_str().expect("the candidate");
    assert_eq!(roots.git.run(&repo, &["cat-file", "-t", candidate]), "commit");
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{candidate}^")]), base);
    assert_eq!(
        roots.git.run(&repo, &["diff", "--name-only", &base, candidate]),
        ".gitignore\nbuild/REQ-002.md\nspec/spec.json",
        "the build's files and the specification it changes"
    );
    for name in ["spec", "design", "contracts"] {
        let committed =
            roots.git.output(&repo, &["show", &format!("{candidate}:spec/{name}.json")]);
        assert_eq!(committed.stdout, laid_out(&review["document"][name]), "`spec/{name}.json`");
    }
    assert_eq!(receipt["written"], serde_json::json!([".gitignore", "build/REQ-002.md"]));
    assert_eq!(roots.git.result(&repo), candidate);
    assert_eq!(roots.git.head(&repo), base, "`HEAD` stays");
    assert!(!copy.exists(), "the candidate's copy is removed");
}

#[tokio::test]
async fn build_verify_retry_clean() {
    let (roots, backends, _, proposal) = welcomed().await;
    let copy = roots.project.path().join(TREE);
    let model = ScriptedModel::answering([REPORT_IGNORED, "unused after upstream failure"])
        .calling(0, [("write_files", WRITE_IGNORED)])
        .writing(1, "build/retry.cache", b"partial output")
        .reading(1, "missing-input")
        .then(move || {
            assert!(copy.join("build/REQ-002.md").is_file(), "the retry sees the candidate");
            assert!(!copy.join("build/retry.cache").exists(), "the retry sees no partial output");
            VERDICT_WELCOME.to_owned()
        });
    let run = roots.run(&building("1", &proposal)[2..], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(model.seen().len(), 3, "one build, two verification attempts");
    assert!(
        model
            .exchanges()
            .iter()
            .any(|x| x.tool == "write" && x.arguments == "build/retry.cache" && x.outcome.is_ok())
    );
}

#[tokio::test]
async fn build_candidate_checkout_changes_design() {
    let (roots, backends, base, proposal) = welcomed().await;
    let model = ScriptedModel::answering([REPORT_BARE]).writing(
        0,
        ".gitattributes",
        b"spec/design.json text eol=crlf\n",
    );
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 1, "verify-failed");
    assert_message(&envelope, "`spec/design.json` byte for byte as approved");
    let detail = &envelope["detail"];
    let candidate = detail["candidate"].as_str().expect("the candidate");
    assert_eq!(
        roots.git.run(&roots.repo(), &["rev-parse", &format!("{candidate}^")]),
        base,
        "the candidate is a child of the base: {detail}"
    );
    assert_eq!(
        *detail,
        serde_json::json!({"proposal": proposal, "base": base, "candidate": candidate,
            "repository": format!("./{TARGET_REPO}"), "tree": format!("./{TREE}"),
            "document": "spec/design.json"})
    );
    model.assert_exhausted();
    assert_eq!(model.seen().len(), 1, "no verifier judges the transformed document");
}

// A proposal that only rewords a statement is still judged in full: every
// scenario of the requirement it changes has a check, and when the build
// writes nothing the candidate differs from the base in the specification
// alone.
#[tokio::test]
async fn editorial_candidate() {
    let (roots, backends, base) = greeted().await;
    let repo = roots.repo();
    let model = ScriptedModel::answering(REWORD);
    let run = roots.run(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert!(run.stdout.contains("1 change: change REQ-001"), "{}", run.stdout);

    let model = ScriptedModel::answering([REPORT_REWORD, VERDICT_REWORD]);
    let proposal = approve(&roots, &backends, "1").await;
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    assert_eq!(receipt["checks"][0]["scenario"], "SCN-001", "the scenario is judged: {receipt}");
    assert_eq!(receipt["written"], serde_json::json!([]), "{receipt}");
    let candidate = receipt["result"].as_str().expect("the candidate");
    assert_eq!(
        roots.git.run(&repo, &["diff", "--name-only", &base, candidate]),
        "spec/spec.json",
        "the code and tests are unchanged"
    );
}

// A credential in what the build's turn wrote is read from the working copy
// through the engine's own file capability and refuses the build before
// any verification: nothing moves, and the copy stays as written.
#[tokio::test]
async fn build_secret() {
    let (roots, backends, base, proposal) = welcomed().await;
    let repo = roots.repo();
    let copy = roots.project.path().join(TREE);

    let model = ScriptedModel::answering([REPORT_LEAK]).calling(0, [("write_files", WRITE_LEAK)]);
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 1, "secret-detected");
    model.assert_exhausted();
    assert_message(&envelope, "- build/leak.pem: a PEM private key block");
    assert_hint(&envelope, ".emery/vcs/worktrees/");
    assert_eq!(roots.git.head(&repo), base);
    assert!(copy.join("build/leak.pem").exists(), "the copy stays as it was written");
    assert_eq!(
        roots.git.run(&copy, &["status", "--porcelain", "--untracked-files=all"]),
        "?? build/REQ-002.md\n?? build/leak.pem",
        "nothing is committed"
    );
    assert!(roots.project.read("build/leak.pem").is_none(), "nothing lands in the checkout");
}

// A symbolic link the build's shell planted is read as the target it names,
// the text a commit would store of it: a token spelled there refuses the
// build as a file holding it would, though the link leads nowhere.
#[tokio::test]
async fn build_secret_in_link() {
    let (roots, backends, _, proposal) = welcomed().await;
    let copy = roots.project.path().join(TREE);

    let model = shelled(copy.clone(), |copy| {
        fs::create_dir_all(copy.join("src")).expect("creating the directory");
        symlink(TOKEN, copy.join("src/hook")).expect("planting the link");
    });
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 1, "secret-detected");
    assert_eq!(model.seen().len(), 1, "the build turn alone: no verify turn is put");
    assert_message(&envelope, "- src/hook: a GitHub token");
    assert_eq!(
        fs::read_link(copy.join("src/hook")).expect("the link stays").to_str(),
        Some(TOKEN),
        "the copy stays as it was left"
    );
}

// A changed path that is neither a file nor a link — a repository the
// build's shell initialised inside the copy — is nothing the gate can read
// and nothing it passes: the run ends as the read failed.
#[tokio::test]
async fn build_change_unreadable() {
    let (roots, backends, _, proposal) = welcomed().await;
    let copy = roots.project.path().join(TREE);

    let git = roots.git.binary();
    let model = shelled(copy.clone(), move |copy| {
        let nested = copy.join("vendor");
        fs::create_dir_all(&nested).expect("creating the directory");
        let status = Command::new(&git)
            .arg("-C")
            .arg(&nested)
            .args(["init", "--quiet"])
            .status()
            .expect("running git");
        assert!(status.success(), "initialising the nested repository");
    });
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 3, "server_error");
    assert_eq!(model.seen().len(), 1, "the build turn alone: no verify turn is put");
    assert_message(&envelope, "reading `vendor/` under `./.emery/vcs/worktrees/target.1`: ");
    assert!(copy.join("vendor/.git").is_dir(), "the copy stays as it was left");
}

// The specification the working copy carries under `spec/` is the engine's
// alone to write: the SDK's tools refuse the path, so the model's shell is
// the one way to it, and a document it rewrote refuses the build before any
// verification, the base still holding the document as it was.
#[tokio::test]
async fn build_spec_rewritten() {
    let (roots, backends, base, proposal) = welcomed().await;
    let repo = roots.repo();
    let document = roots.git.run(&repo, &["show", &format!("{base}:spec/spec.json")]);
    let copy = roots.project.path().join(TREE);

    let model = shelled(copy.clone(), |copy| {
        fs::write(copy.join("spec/spec.json"), "{}\n").expect("rewriting the specification");
    });
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 1, "spec-rewritten");
    assert_eq!(model.seen().len(), 1, "the build turn alone: no verify turn is put");
    assert_message(
        &envelope,
        "what the build wrote touches `spec/`, which only the engine writes, so none of it is \
         kept:\n- spec/spec.json",
    );
    assert_eq!(roots.git.run(&repo, &["show", &format!("{base}:spec/spec.json")]), document);
    assert_eq!(
        roots.git.run(&copy, &["status", "--porcelain", "--untracked-files=all"]),
        "M spec/spec.json",
        "the copy stays as the shell left it"
    );
}

// A verification that swapped a file the build left for a link spelling the
// same bytes is refused: what a commit would carry there changed, though
// git reports the path as it did and its bytes read alike.
#[tokio::test]
async fn build_verify_linked() {
    let (roots, backends, _, proposal) = welcomed().await;
    let copy = roots.project.path().join(TREE);

    let shell = copy.clone();
    let model = ScriptedModel::answering([REPORT_WELCOME])
        .calling(0, [("write_files", WRITE_WELCOME)])
        .then(move || {
            let file = shell.join("build/REQ-002.md");
            let bytes = fs::read_to_string(&file).expect("the build's file");
            fs::remove_file(&file).expect("removing the build's file");
            symlink(bytes, &file).expect("planting the link");
            VERDICT_WELCOME.to_owned()
        });
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 1, "verify-failed");
    assert_message(
        &envelope,
        "changed the tree it judged, so its verdict is refused:\n- build/REQ-002.md",
    );
    assert!(copy.join("build/REQ-002.md").is_symlink(), "left for inspection");
}

// A verification that changed the mode of a file the base tracks is
// refused, as git reports the change against the head.
#[tokio::test]
async fn build_verify_mode() {
    use std::os::unix::fs::PermissionsExt as _;

    let (roots, backends, _, proposal) = welcomed().await;
    let copy = roots.project.path().join(TREE);

    let shell = copy.clone();
    let model = ScriptedModel::answering([REPORT_WELCOME])
        .calling(0, [("write_files", WRITE_WELCOME)])
        .then(move || {
            let file = shell.join("spec/design.json");
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).expect("chmod");
            VERDICT_WELCOME.to_owned()
        });
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 1, "verify-failed");
    assert_message(&envelope, "verdict is refused:\n- spec/design.json");
}

// A build whose shell committed in the working copy moved its head off the
// base: the run is refused before it reads the tree against that commit,
// both commits named, nothing verified, and the copy left as it stood.
#[tokio::test]
async fn build_head_moved() {
    let (roots, backends, base, proposal) = welcomed().await;
    let copy = roots.project.path().join(TREE);

    let git = roots.git.binary();
    let model = shelled(copy.clone(), move |copy| {
        fs::write(copy.join("notes.md"), "committed by the shell\n").expect("writing a note");
        for args in [&["add", "--all"][..], &["commit", "--quiet", "--message", "shell"][..]] {
            let status =
                Command::new(&git).arg("-C").arg(copy).args(args).status().expect("running git");
            assert!(status.success(), "git {args:?}");
        }
    });
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 3, "server_error");
    assert_eq!(model.seen().len(), 1, "the build turn alone: no verify turn is put");
    assert_message(&envelope, "after the build, the tree's head is `");
    assert_message(&envelope, &format!("where it was cut at `{base}`"));
    assert_message(&envelope, &format!("the tree is left for inspection at `./{TREE}`"));
    assert_ne!(roots.git.head(&copy), base, "the copy stays on the shell's commit");
}

// A tree an earlier run left is never removed or reused: the build claims
// the next name, is removed once verified, and leaves the earlier one as it
// stood.
#[tokio::test]
async fn build_beside_left() {
    let (roots, backends, _, proposal) = welcomed().await;
    let mount = roots.project.path();
    roots.project.write(&format!("{TREE}/notes.md"), "an earlier run's\n");

    let (model, witnessed) = witnessing(mount.join(NEXT_TREE));
    let run = roots.run(&building("1", &proposal)[2..], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let lent: Vec<_> =
        model.lent().into_iter().map(|lend| lend.map(|lend| lend.identity)).collect();
    let witnessed: Vec<_> = witnessed.lock().unwrap().iter().copied().map(Some).collect();
    assert_eq!(lent, witnessed, "the build claims the next name, and the verification too");
    assert!(!mount.join(".emery/vcs/worktrees/target.2").exists(), "the claimed tree is removed");
    assert_eq!(
        fs::read_to_string(mount.join(TREE).join("notes.md")).expect("the earlier tree stands"),
        "an earlier run's\n"
    );
}

// A link standing where the trees' directory goes is refused before any
// tree is claimed: nothing is made or removed where it leads.
#[tokio::test]
async fn build_worktrees_linked() {
    let (roots, backends, _, proposal) = welcomed().await;
    let elsewhere = roots.registry.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("creating the link's target");
    fs::write(elsewhere.join("kept.txt"), "outside the project\n").expect("writing a file there");
    symlink(&elsewhere, roots.project.path().join(".emery/vcs/worktrees")).expect("the link");

    let run = roots.run_idle(&building("1", &proposal), &backends).await;

    let envelope = refused(&run, 3, "server_error");
    assert_message(&envelope, "making `./.emery/vcs/worktrees`");
    let left: Vec<_> = fs::read_dir(&elsewhere)
        .expect("listing")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, ["kept.txt"], "nothing is laid where the link leads");
}

// A build that removed a file the initialisation scaffolded names it among
// what it wrote, beside what it added.
#[tokio::test]
async fn build_scaffold_removed() {
    let (roots, backends, proposal) = opened().await;

    let model = ScriptedModel::answering([REPORT_GREETING, VERDICT_GREETING]).calling(
        0,
        [
            ("write_files", WRITE_GREETING),
            ("write_files", r#"{"files": [], "delete": ["build/README.md"]}"#),
        ],
    );
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    assert_eq!(
        receipt["initialised"],
        serde_json::json!([".gitignore", "build/README.md"]),
        "{receipt}"
    );
    assert_eq!(
        receipt["written"],
        serde_json::json!(["build/README.md", "build/REQ-001.md", "build/index.md"]),
        "{receipt}"
    );
}

// A change approved for a new target is never built into an unborn project
// checkout named in its place: only a repository the engine keeps starts a
// new target, as `change` holds.
#[tokio::test]
async fn build_unborn_named() {
    let (roots, backends, proposal) = opened().await;
    let project = roots.project.path();
    roots.git.run(project, &["init", "--quiet"]);

    let argv = ["--format", "json", "build", "--change", "1", "--proposal", &proposal];
    let run = roots.run_idle(&[&argv[..], &["--repository", "."]].concat(), &backends).await;

    assert_hint(&refused(&run, 1, "checkout-uncommitted"), "omit `repository` from `[target]`");
    assert!(!project.join(TREE).exists(), "nothing is built");
    assert!(roots.git.branches(project).is_empty(), "the project still has no commit");
}

// A project checkout holding a specification is read at its head on first use, and a
// change the operator has not committed there is no base: the path is named,
// the engine's own `.emery/` is not, and nothing is built.
#[tokio::test]
async fn build_dirty_checkout() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let project = roots.project.path();
    roots.project.write(".gitignore", ".emery/\n");
    roots.project.write("spec/spec.json", spec_of(&[(1, "greeting.behaviour")]));
    roots.project.write("spec/design.json", EMPTY_DESIGN);
    roots.project.write("spec/contracts.json", EMPTY_CONTRACTS);
    roots.git.commit(project, "the specification");
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    assert_ok(&roots.run(&["change", SOURCE, "--config"], &backends, &model).await);
    roots.project.write("notes.md", "later\n");
    roots.project.write(".emery/scratch.txt", "the engine's own\n");

    let proposal = approve(&roots, &backends, "1").await;
    let run = roots.run_idle(&building("1", &proposal), &backends).await;

    let envelope = refused(&run, 1, "checkout-uncommitted");
    assert_message(&envelope, "the project checkout holds pending changes: notes.md");
    assert!(!envelope["message"].as_str().unwrap_or("").contains(".emery"), "{envelope}");
    assert_hint(&envelope, "commit or stash");
    assert_eq!(roots.git.branches(project), ["main"], "no branch is set");

    // a project that is no repository at all is told what a build into it needs
    let roots = Roots::new();
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let run = roots.run_idle(&building("1", "p"), &backends).await;
    let envelope = refused(&run, 1, "repository-required");
    assert_message(&envelope, "the project directory is not a repository");
    assert_hint(&envelope, "drop the key");
}

// A `[target] repository` is cloned under the target's name and read from
// its default branch as the origin holds it, here code beside a specification on
// first use: the build is cut in the clone at `main`, a branch the origin
// holds under the result branch's name is the origin's and never read,
// nothing is pushed, and the project directory need not be a repository.
#[tokio::test]
async fn build_cloned() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    let spec = spec_of(&[(1, "greeting.behaviour")]);
    let (origin, url) = roots.git.bare(
        "shop.git",
        &[
            ("README.md", "# Shop\n"),
            ("spec/spec.json", &spec),
            ("spec/design.json", EMPTY_DESIGN),
            ("spec/contracts.json", EMPTY_CONTRACTS),
        ],
    );
    let main = roots.git.run(&origin, &["rev-parse", "main"]);
    let forged = roots.git.forged(&origin, Some(&main), "built elsewhere");
    roots.git.run(&origin, &["branch", "emery/shop", &forged]);
    roots.project.write(
        "emery.toml",
        format!("[target]\nname = \"shop\"\nadapter = \"{TARGET}\"\nrepository = \"{url}\"\n"),
    );
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    assert_ok(&roots.run(&["change", SOURCE, "--config"], &backends, &model).await);

    let model = welcoming();
    let proposal = approve(&roots, &backends, "1").await;
    let run = roots.run(&building("1", &proposal)[2..], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert!(
        run.stdout
            .contains(&format!("\n  base {}\n  repository ./.emery/vcs/repos/shop\n", &main[..8])),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains("\n  kept: REQ-001\n"),
        "the origin's branch is never read: {}",
        run.stdout
    );
    let clone = roots.project.path().join(".emery/vcs/repos/shop");
    assert_eq!(roots.git.branches(&clone), ["emery/shop", "main"]);
    assert_eq!(roots.git.branches(&origin), ["emery/shop", "main"], "nothing is pushed");
    assert_eq!(roots.git.run(&origin, &["rev-parse", "emery/shop"]), forged);
    assert!(!roots.project.path().join(".git").exists(), "the project is no repository");
}

#[tokio::test]
async fn empty_remote_target() {
    let roots = Roots::new();
    let remote = roots.git.root.path().join("empty.git");
    roots.git.run(roots.git.root.path(), &["init", "--quiet", "--bare", "empty.git"]);
    roots.project.write(
        "emery.toml",
        format!(
            "[target]\nname = \"shop\"\nadapter = \"{TARGET}\"\nrepository = \"file://{}\"\n",
            remote.display()
        ),
    );
    let backends = roots.backends().await;
    let run = roots.run_idle(&["--format", "json", "change", SOURCE, "--config"], &backends).await;
    let envelope = refused(&run, 2, "revision-not-found");
    assert_message(&envelope, "has no `origin/HEAD`");
    assert_hint(&envelope, "for a new specification omit `repository`");
    assert_eq!(roots.git.branches(&remote), Vec::<String>::new());
}

// A `[[source]]` naming a repository is read in a working copy of it at the
// revision, claimed beneath `.emery/vcs/reads/`, outside the build worker's
// shell root, which the mock source's turn is lent, at the source's root or
// at its path within the repository. The clone is kept under the project and
// the working copy removed once the source answered.
#[tokio::test]
async fn repository_source() {
    let cases = [
        ("", "", ".emery/vcs/reads/source-docs.1"),
        ("api/", "path = \"api\"\n", ".emery/vcs/reads/source-docs.1/api"),
    ];
    for (within, path, root) in cases {
        let roots = Roots::new();
        roots.stored(SOURCE, MOCK_SOURCE);
        let greeting = format!("{within}docs/greeting.md");
        let (upstream, url) = roots.git.published("upstream", &[(&greeting, GREETING)], "v1");
        let tagged = roots.git.run(&upstream, &["rev-parse", "v1^{commit}"]);
        roots.project.write(
            "emery.toml",
            format!(
                "[[source]]\nname = \"docs\"\nadapter = \"{SOURCE}\"\nrepository = \"{url}\"\n\
                 revision = \"v1\"\n{path}\n[target]\nname = \"target\"\nadapter = \"{TARGET}\"\n"
            ),
        );
        let backends = roots.backends().await;
        let model = greeting_turns();

        let run = emery(roots.deployment(&["change"]), &backends, &model).await;

        assert_ok(&run);
        model.assert_exhausted();
        assert!(
            run.stdout.contains(&format!("\n  docs read from {url} at v1: {tagged}\n")),
            "{}",
            run.stdout
        );
        let repos = roots.project.path().join(".emery/vcs/repos");
        let clones: Vec<PathBuf> = fs::read_dir(&repos)
            .expect("the clones")
            .map(|entry| entry.expect("a clone").path())
            .filter(|clone| *clone != roots.repo())
            .collect();
        let [clone] = clones.as_slice() else {
            panic!("one clone beside the target's: {clones:?}")
        };
        assert_eq!(
            roots.git.run(clone, &["rev-parse", "v1^{commit}"]),
            tagged,
            "the clone is kept"
        );
        let reads = roots.project.path().join(".emery/vcs/reads");
        let left: Vec<_> = fs::read_dir(&reads).expect("the reads").collect();
        assert!(left.is_empty(), "every read's copy is removed: {left:?}");
        let listed = roots.git.run(clone, &["worktree", "list", "--porcelain"]);
        assert_eq!(listed.matches("worktree ").count(), 1, "the working copy is gone: {listed}");

        // the extract turn was lent the working copy, not the project
        assert_eq!(lent(&model)[0], root);
    }
}

// Targets the engine keeps, each named in a project file of its own and
// holding a specification of one requirement under its subject.
fn kept_targets(roots: &Roots, targets: &[(&str, &str)]) {
    for (name, subject) in targets {
        let repo = roots.project.path().join(format!(".emery/vcs/repos/{name}"));
        let documents = [
            ("spec.json", spec_of(&[(1, subject)])),
            ("design.json", EMPTY_DESIGN.to_owned()),
            ("contracts.json", EMPTY_CONTRACTS.to_owned()),
        ];
        for (document, body) in documents {
            fs::create_dir_all(repo.join("spec")).expect("creating `spec/`");
            fs::write(repo.join("spec").join(document), body).expect("writing a document");
        }
        roots.git.commit(&repo, "specified");
        roots.project.write(
            &format!("{name}.toml"),
            format!("[target]\nname = \"{name}\"\nadapter = \"{TARGET}\"\n"),
        );
    }
}

// Two targets whose repositories hold different specifications are each
// read by `show spec` while a copy another run left stands at the first name
// a read claims: each shows its own, and the copy stands as it was.
#[tokio::test]
async fn two_targets_read() {
    let roots = Roots::new();
    let backends = roots.backends().await;
    kept_targets(&roots, &[("alpha", "greeting"), ("beta", "farewell")]);
    roots.project.write(".emery/vcs/reads/revision.1/notes.md", "another run's copy\n");

    for (name, own, other) in [("alpha", "greeting", "farewell"), ("beta", "farewell", "greeting")]
    {
        let config = format!("{name}.toml");
        let run = roots.run_idle(&["show", "spec", "--config", &config], &backends).await;

        assert_ok(&run);
        assert!(run.stdout.contains(own) && !run.stdout.contains(other), "{name}: {}", run.stdout);
    }
    let reads = roots.project.path().join(".emery/vcs/reads");
    let left: Vec<_> = fs::read_dir(&reads)
        .expect("the reads")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, ["revision.1"], "each read's own copy is removed");
    assert_eq!(
        fs::read_to_string(reads.join("revision.1/notes.md")).expect("the copy stands"),
        "another run's copy\n"
    );
}

// A link standing where the reads' directory goes is refused before any copy
// is claimed: nothing is made or removed where it leads.
#[tokio::test]
async fn reads_linked() {
    let roots = Roots::new();
    let backends = roots.backends().await;
    kept_targets(&roots, &[("alpha", "greeting")]);
    let elsewhere = roots.registry.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("creating the link's target");
    fs::write(elsewhere.join("kept.txt"), "outside the project\n").expect("writing a file there");
    symlink(&elsewhere, roots.project.path().join(".emery/vcs/reads")).expect("the link");

    let run = roots
        .run_idle(&["--format", "json", "show", "spec", "--config", "alpha.toml"], &backends)
        .await;

    let envelope = refused(&run, 3, "server_error");
    assert_message(&envelope, "making `./.emery/vcs/reads`");
    let left: Vec<_> = fs::read_dir(&elsewhere)
        .expect("listing")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(left, ["kept.txt"], "nothing is laid where the link leads");
}

// A local repository beneath no mount is out of reach, as one beside the
// project is to the shipped binary, which mounts the project alone: the run
// is refused before any adapter loads, and no source is cloned. The new
// target's repository, started before any source is read, stands beside.
#[tokio::test]
async fn repository_source_unmounted() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let (_, url) = roots.git.published("upstream", &[("docs/greeting.md", GREETING)], "v1");
    roots.project.write(
        "emery.toml",
        format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{SOURCE}\"\nrepository = \"{url}\"\n\
             revision = \"v1\"\n\n[target]\nname = \"target\"\nadapter = \"{TARGET}\"\n"
        ),
    );
    let backends = roots.backends().await;
    let deployment =
        real::deployment(&roots.project, &roots.store, &["--format", "json", "change"])
            .registries(local_registry_toml(roots.registry.path()));
    let model = ScriptedModel::default();

    let run = emery(deployment, &backends, &model).await;

    model.assert_exhausted();
    let envelope = refused(&run, 3, "server_error");
    assert_message(&envelope, "was refused");
    assert_message(&envelope, "outside the guest's mounts");
    let repos = roots.project.path().join(".emery/vcs/repos");
    let cloned: Vec<PathBuf> = fs::read_dir(&repos)
        .into_iter()
        .flatten()
        .map(|entry| entry.expect("a clone").path())
        .filter(|clone| *clone != roots.repo())
        .filter(|clone| fs::read_dir(clone).is_ok_and(|mut held| held.next().is_some()))
        .collect();
    assert_eq!(cloned, Vec::<PathBuf>::new(), "no source is cloned");
}

// A release the store lacks is fetched through the registry its namespace
// is routed to and kept under its reference's name; the next run reads the
// file with the registry gone.
#[tokio::test]
async fn change_fetched() {
    let roots = Roots::new();
    roots.targeted();
    roots.published(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    let model = greeting_turns();

    let run = emery(roots.deployment(&["change", SOURCE]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(change_of(&run), "1");
    let candidate = approve(&roots, &backends, "1").await;
    assert_eq!(roots.stored_files(), [stored_name(SOURCE)], "the fetched release is kept");
    assert_eq!(
        roots.store.read(&stored_name(SOURCE)),
        Some(fs::read(MOCK_SOURCE).expect("the mock source")),
        "the bytes are kept whole"
    );

    // the registry gone, the stored file answers
    fs::remove_dir_all(roots.registry.path().join("acme")).expect("unpublishing the release");
    let model = greeting_turns();
    let run = emery(roots.deployment(&["change", SOURCE]), &backends, &model).await;
    assert_ok(&run);
    assert_eq!(change_of(&run), "2");
    let proposal = approve(&roots, &backends, "2").await;
    assert_eq!(proposal, candidate, "the same release proposes the same specification");
    model.assert_exhausted();
}

// A registry serving a pre-compiled artifact is refused: a package admits
// raw wasm alone, and nothing is kept.
#[tokio::test]
async fn precompiled_fetched() {
    let roots = Roots::new();
    roots.targeted();
    let cwasm = precompiled(&roots, MOCK_SOURCE);
    roots.published(SOURCE, &cwasm);
    let backends = roots.backends().await;
    let model = ScriptedModel::default();

    let run =
        emery(roots.deployment(&["--format", "json", "change", SOURCE]), &backends, &model).await;

    let envelope = refused(&run, 3, "invalid");
    assert_message(&envelope, &format!("adapter `{SOURCE}`: "));
    assert_message(&envelope, "raw wasm alone");
    assert!(roots.stored_files().is_empty(), "nothing pre-compiled is kept");
    model.assert_exhausted();
}

// A namespace the binary routes nowhere, absent from the store, is refused
// before any fetch: the message names the namespace and the store, and the
// hint the `wkg get` that fills it.
#[tokio::test]
async fn unrouted_namespace() {
    let roots = Roots::new();
    roots.targeted();
    let backends = roots.backends().await;
    let model = ScriptedModel::default();

    let run = emery(
        roots.unrouted(&["--format", "json", "change", "acme:nope@1.0.0"]),
        &backends,
        &model,
    )
    .await;

    let envelope = refused(&run, 3, "not-found");
    assert_message(&envelope, "adapter `acme:nope@1.0.0`: no registry routes `acme:nope@1.0.0`");
    assert_message(&envelope, "the `acme` namespace");
    assert_message(
        &envelope,
        &format!("the store `{}` holds no `acme_nope@1.0.0.wasm`", roots.store.path().display()),
    );
    assert!(roots.stored_files().is_empty(), "nothing is kept");
    model.assert_exhausted();
}

// A file in the store not named as a reference is never read: the reference
// resolves against the names the store spells, and nothing else.
#[tokio::test]
async fn file_off_reference() {
    let roots = Roots::new();
    roots.targeted();
    fs::copy(MOCK_SOURCE, roots.store.path().join("source.wasm")).expect("copying the mock");
    let backends = roots.backends().await;
    let model = ScriptedModel::default();

    let run =
        emery(roots.unrouted(&["--format", "json", "change", SOURCE]), &backends, &model).await;

    let envelope = refused(&run, 3, "not-found");
    assert_message(&envelope, &format!("holds no `{}`", stored_name(SOURCE)));
    assert_eq!(roots.stored_files(), ["source.wasm"], "the store is left as it was");
    model.assert_exhausted();
}

// --- the pin ---

// A `digest` the stored file hashes to rides the load and the run proceeds.
#[tokio::test]
async fn pin_held() {
    let roots = Roots::new();
    let stored = roots.stored(SOURCE, MOCK_SOURCE);
    let pin = Digest::of(&fs::read(stored).expect("the stored release"));
    roots.project.write(
        "emery.toml",
        format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{SOURCE}\"\ndigest = \"{pin}\"\n\n\
             [target]\nname = \"target\"\nadapter = \"{TARGET}\"\n"
        ),
    );
    let backends = roots.backends().await;
    let model = greeting_turns();

    let run = emery(roots.deployment(&["change"]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
}

// A `digest` the stored file misses is refused before any turn: the pin is
// checked on the bytes that answered, stored or fetched.
#[tokio::test]
async fn pin_mismatch() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let pin = Digest::of(b"other bytes");
    roots.project.write(
        "emery.toml",
        format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{SOURCE}\"\ndigest = \"{pin}\"\n\n\
             [target]\nname = \"target\"\nadapter = \"{TARGET}\"\n"
        ),
    );
    let backends = roots.backends().await;
    let model = ScriptedModel::default();

    let run = emery(roots.deployment(&["--format", "json", "change"]), &backends, &model).await;

    let envelope = refused(&run, 1, "refused");
    assert_message(&envelope, &format!("adapter `{SOURCE}`: "));
    assert_message(&envelope, "not the pinned digest");
    model.assert_exhausted();
}

// A command-line adapter takes the place of the file's entry of its name,
// and the `digest` that pinned the file's release goes with it: a pin the
// stored bytes miss refuses nothing once the reference it pinned is replaced.
#[tokio::test]
async fn pin_layered() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let pin = Digest::of(b"other bytes");
    roots.project.write(
        "emery.toml",
        format!(
            "[[source]]\nadapter = \"{SOURCE}\"\ndigest = \"{pin}\"\npath = \"docs\"\n\n\
             [target]\nadapter = \"{TARGET}\"\ndigest = \"{pin}\"\n"
        ),
    );
    let backends = roots.backends().await;

    let model = greeting_turns();
    let run = emery(roots.deployment(&["change", SOURCE, "--config"]), &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();

    let proposal = approve(&roots, &backends, "1").await;
    let model = bootstrapping();
    let argv = ["build", TARGET, "--change", "1", "--proposal", &proposal, "--config"];
    let run = emery(roots.deployment(&argv), &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
}

// A pre-compiled artifact copied into the store is refused however it hashes:
// the store is raw wasm alone.
#[tokio::test]
async fn precompiled_in_store() {
    let roots = Roots::new();
    roots.targeted();
    let cwasm = precompiled(&roots, MOCK_SOURCE);
    roots.stored(SOURCE, &cwasm);
    let backends = roots.backends().await;
    let model = ScriptedModel::default();

    let run =
        emery(roots.deployment(&["--format", "json", "change", SOURCE]), &backends, &model).await;

    let envelope = refused(&run, 3, "invalid");
    assert_message(&envelope, "raw wasm alone");
    model.assert_exhausted();
}

// --- the grammar at the boundary ---

// Two versions of one package would register as one guest, so the list is
// refused before either is read from the store.
#[tokio::test]
async fn two_versions_one_run() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored("acme:source@0.1.0-dev", MOCK_SOURCE);
    roots.project.write(
        "emery.toml",
        format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{SOURCE}\"\n\n\
             [[source]]\nname = \"api\"\nadapter = \"acme:source@0.1.0-dev\"\n\n\
             [target]\nname = \"target\"\nadapter = \"{TARGET}\"\n"
        ),
    );
    let backends = roots.backends().await;
    let model = ScriptedModel::default();

    let run = emery(roots.deployment(&["--format", "json", "change"]), &backends, &model).await;

    let envelope = refused(&run, 1, "bad_request");
    assert_message(&envelope, "adapters `acme:source@0.1.0-dev` and `acme:source@0.1.0`");
    assert_message(&envelope, "would both register as `acme:source`");
    model.assert_exhausted();
}

// A source adapter named as the target is refused on its exports before any
// build is dispatched or a turn spent.
#[tokio::test]
async fn build_source_only() {
    let (roots, backends, proposal) = opened().await;

    let model = ScriptedModel::default();
    let run = emery(
        roots.deployment(&[
            "--format",
            "json",
            "build",
            SOURCE,
            "--change",
            "1",
            "--proposal",
            &proposal,
            "--config",
        ]),
        &backends,
        &model,
    )
    .await;

    let envelope = refused(&run, 1, "bad_request");
    assert_message(
        &envelope,
        &format!(
            "adapter `{SOURCE}` is not a target adapter: it exports no `emery:adapter/target@0.1.0`"
        ),
    );
    assert!(!roots.project.path().join(TREE).exists(), "nothing is built");
    model.assert_exhausted();
}

#[tokio::test]
async fn outdated_contract() {
    let envelope = contract_refused("acme:outdated@1.0.0", ADAPTER_OUTDATED_TARGET).await;

    assert_message(
        &envelope,
        "adapter `acme:outdated@1.0.0` exports `emery:adapter/target@0.0.1`, built for an older \
         contract than the `emery:adapter/target@0.1.0` this emery binds",
    );
    assert_hint(&envelope, "update the adapter");
    assert_hint(&envelope, "rebuild it against");
}

#[tokio::test]
async fn newer_contract() {
    let envelope = contract_refused("acme:newer@1.0.0", ADAPTER_NEWER_TARGET).await;

    assert_message(
        &envelope,
        "adapter `acme:newer@1.0.0` exports `emery:adapter/target@99.0.0`, built for a newer \
         contract than the `emery:adapter/target@0.1.0` this emery binds",
    );
    assert_hint(&envelope, "update emery");
}

// An approved change built through `reference`, a target adapter exporting
// another contract version, refused on its exports before any task is put.
async fn contract_refused(reference: &str, wasm: &str) -> Value {
    let (roots, backends, proposal) = opened().await;
    roots.stored(reference, wasm);

    let model = ScriptedModel::default();
    let run = emery(
        roots.deployment(&[
            "--format",
            "json",
            "build",
            reference,
            "--change",
            "1",
            "--proposal",
            &proposal,
            "--config",
        ]),
        &backends,
        &model,
    )
    .await;

    let envelope = refused(&run, 1, "unsupported-version");
    assert!(!roots.project.path().join(TREE).exists(), "nothing is built");
    model.assert_exhausted();
    envelope
}

// A store beneath the writable project mount is refused at assembly, present
// or absent: a guest could rewrite what the deployment loads.
#[tokio::test]
async fn store_beneath_writable() {
    let roots = Roots::new();
    let beneath = roots.project.path().join("adapters");
    let backends = roots.backends().await;

    for present in [false, true] {
        if present {
            fs::create_dir_all(&beneath).expect("creating the store beneath the project");
        }
        let error = roots
            .unrouted(&["change", SOURCE])
            .store(&beneath)
            .captured()
            .run(backends.clone().model(ScriptedModel::default()), link)
            .await
            .expect_err("the store beneath the project is refused at assembly");
        let message = format!("{error:#}");
        assert!(
            message.contains("lies beneath the writable mount `.`"),
            "present {present}: {message}"
        );
    }
}

// --- the shared specification records ---

// A whole specification: requirements out of id order, a scenario with no
// conditions, a decision with no consequences, contracts holding a Markdown
// table, a fenced block and a list, and a system-wide contract.
//
// It is spelled as the consumer's generated records serialise, one object
// of the three lists the documents in Git hold one apiece.
fn whole_specification() -> Value {
    serde_json::json!({
        "requirements": [
            {"id": "REQ-007", "subject": "delivery.refund",
             "statement": "A customer is refunded the delivery charge of a cancelled order.",
             "scenarios": [{"id": "SCN-001", "name": "Refund a cancelled order", "given": [],
                            "when": "The customer cancels the order",
                            "then": ["The delivery charge is refunded"]}]},
            {"id": "REQ-006", "subject": "delivery.quote",
             "statement": "A customer can obtain the delivery charge for a parcel under the applicable tariff.",
             "scenarios": [
                 {"id": "SCN-002", "name": "Quote a parcel over the weight limit",
                  "given": ["The destination is in zone A", "The parcel weighs 3 kilograms"],
                  "when": "The customer requests a delivery quotation",
                  "then": ["The quotation is refused"]},
                 {"id": "SCN-001", "name": "Quote a parcel at the weight limit",
                  "given": ["The destination is in zone A", "The parcel weighs 2 kilograms"],
                  "when": "The customer requests a delivery quotation",
                  "then": ["The charge is the zone A rate for parcels up to and including 2 kilograms",
                           "The quotation identifies the currency of the charge"]}]}],
        "decisions": [
            {"id": "ADR-002", "title": "Use synchronous HTTP for interactive requests",
             "context": "Checkout clients need an immediate answer.",
             "decision": "Use synchronous HTTP for interactive client requests.",
             "consequences": ["Clients need no callback service.", "A slow dependency can delay checkout."]},
            {"id": "ADR-001", "title": "Store orders in one database", "context": "Orders are read together.",
             "decision": "Keep every order in one relational database.", "consequences": []}],
        "contracts": [
            {"id": "CON-001", "name": "Delivery tariffs",
             "description": "The inclusive upper weight limit and delivery charge for each zone.",
             "requirements": ["REQ-007", "REQ-006"], "content": tariffs(500)},
            {"id": "CON-002", "name": "Quotation response schema",
             "description": "The JSON Schema the checkout client requires.", "requirements": ["REQ-006"],
             "content": concat!(
                 "```json\n",
                 r#"{"type":"object","required":["charge","currency"]}"#,
                 "\n```\n",
             )},
            {"id": "CON-003", "name": "Currency codes", "description": "The currencies every amount is stated in.",
             "requirements": [], "content": "- GBP\n- EUR\n"}]
    })
}

// The records a change affects, in the same type: one contract alone, its
// table revised to charge 525 in zone A.
fn subset_specification() -> Value {
    serde_json::json!({
        "requirements": [],
        "decisions": [],
        "contracts": [
            {"id": "CON-001", "name": "Delivery tariffs",
             "description": "The inclusive upper weight limit and delivery charge for each zone.",
             "requirements": ["REQ-006"], "content": tariffs(525)}]
    })
}

// The delivery tariff table as Markdown, with zone A at `charge`.
fn tariffs(charge: u32) -> String {
    format!(
        "| Zone | Up to kilograms | Charge | Currency |\n\
         | --- | --- | --- | --- |\n\
         | A | 2 | {charge} | GBP |\n"
    )
}

// The package declares no function, so no record crosses a component
// boundary here. The consumer decodes each fixture into the records its
// bindings generate from `wit/spec` and encodes it again, which holds every
// field's name and shape to the fixture: one the package lacks, adds, or
// renames fails the comparison. That the consumer compiles is what shows it
// reads the package, since an interface of types alone leaves no import.
#[tokio::test]
async fn shared_spec_records() {
    // the consumer calls no operation of an Emery package
    let engine = Engine::default();
    let component = Component::from_file(&engine, RUNTIME_SPEC).expect("the consumer component");
    let imports: Vec<String> =
        component.component_type().imports(&engine).map(|(name, _)| name.to_owned()).collect();
    assert!(imports.iter().all(|name| !name.starts_with("emery:")), "{imports:?}");

    // each specification survives the generated records
    let guest = omnia_test::host::precompiled(RUNTIME_SPEC).expect("precompiling the consumer");
    for sent in [whole_specification(), subset_specification()] {
        let run = Deployment::new()
            .guest("spec", guest.clone())
            .command("spec")
            .args([sent.to_string()])
            .captured()
            .run(Backends::defaults().await.model(ScriptedModel::default()), |deployment| {
                deployment.host::<WasiOtel>()?;
                Ok(())
            })
            .await
            .expect("the consumer runs");

        assert_ok(&run);
        let answered: Value = serde_json::from_str(run.stdout.trim()).expect("one specification");
        assert_eq!(answered, sent);
    }
}

// The digest of `change_142`, recomputed outside the engine: SHA-256 over
// `emery change\n` and its compact JSON with fields in WIT order.
const CHANGE_DIGEST: &str = "06f7296143b9f141e73c3104856cc93ad492589192877a033659d346dd4255bf";

// Order-export change 142 from RFC 0005: retire CSV export, and count the
// orders a JSON export returns under `CON-003`, as two work items.
fn change_142() -> Value {
    let scenario = |id: &str, name: &str, given: &[&str], then: &str| {
        serde_json::json!({
            "then": [then], "when": "the operator downloads the JSON export", "given": given,
            "name": name, "id": id,
        })
    };
    let permitted = "an operator has export permission";
    let download = scenario(
        "SCN-001",
        "Download the JSON export",
        &[permitted],
        "they receive their visible orders as JSON",
    );
    let json_export = |statement: &str, scenarios: Vec<Value>| {
        serde_json::json!({"scenarios": scenarios, "statement": statement, "subject": "orders.export-json",
            "id": "REQ-002"})
    };
    let response = |content: &str| {
        serde_json::json!({"id": "CON-003", "name": "Order export response",
            "description": "The JSON body the client requires.", "requirements": ["REQ-002"],
            "content": content})
    };
    serde_json::json!({
        "work-items": [
            {"id": "csv", "title": "Retire CSV export", "description": "Withdraw the CSV download.",
             "records": ["REQ-001"]},
            {"id": "count", "title": "Count exported orders", "description": "Report the count.",
             "records": ["REQ-002", "CON-003"]}],
        "target": "orders",
        "authored-at": "0123456789abcdef0123456789abcdef01234567",
        "title": "Retire CSV and count exported orders",
        "intent": "Retire CSV export. Keep JSON export and its permission check. Show how many orders the JSON export returned, including zero.",
        "base": {
            "requirements": [
                {"id": "REQ-001", "subject": "orders.export-csv",
                 "statement": "An authorized operator can download their visible orders as CSV.",
                 "scenarios": [{"id": "SCN-001", "name": "Download the CSV export", "given": [permitted],
                     "when": "the operator downloads the CSV export",
                     "then": ["they receive their visible orders as CSV"]}]},
                json_export("An authorized operator can download their visible orders as JSON.",
                    vec![download.clone()])],
            "decisions": [],
            "contracts": [response("A JSON object with an `orders` array.")]},
        "proposed": {
            "requirements": [json_export(
                "An authorized operator can download their visible orders as JSON and see how many were included.",
                vec![
                    download,
                    scenario("SCN-002", "Count two visible orders",
                        &[permitted, "two orders are visible to them"],
                        "it contains those two orders and reports a count of 2"),
                    scenario("SCN-003", "Count no visible orders",
                        &[permitted, "no orders are visible to them"],
                        "it contains no orders and reports a count of 0"),
                ])],
            "decisions": [],
            "contracts": [response(
                "A JSON object with an `orders` array and an integer `orderCount` equal to its length.")]},
        "citations": [
            {"record-id": "REQ-002", "source": "intent", "claim": "orders.export-json", "path": null},
            {"record-id": "CON-003", "source": "design-note", "claim": "orders.response",
             "path": "notes/export.md#L3"}]
    })
}

// Change 142 with daily scheduling added under placeholders, as RFC 0005
// says it would stand had the team included it. `csv` also names `REQ-002`,
// so two items share it, and no item names `CON-NEW-1`.
fn scheduled() -> Value {
    let mut request = change_142();
    request["work-items"][0]["records"] = serde_json::json!(["REQ-001", "REQ-002"]);
    let push = |list: &mut Value, value: Value| list.as_array_mut().expect("a list").push(value);
    push(
        &mut request["work-items"],
        serde_json::json!(
        {"id": "schedule", "title": "Schedule exports", "description": "Export every day.",
         "records": ["REQ-NEW-1"]}),
    );
    push(
        &mut request["proposed"]["requirements"],
        serde_json::json!(
        {"id": "REQ-NEW-1", "subject": "orders.export-schedule",
         "statement": "An operator can have their orders exported every day.",
         "scenarios": [{"id": "SCN-001", "name": "Export daily", "given": [], "when": "a day passes",
             "then": ["the operator receives that day's export"]}]}),
    );
    push(
        &mut request["proposed"]["contracts"],
        serde_json::json!(
        {"id": "CON-NEW-1", "name": "Export schedule", "description": "When exports run.",
         "requirements": ["REQ-NEW-1"], "content": "Daily at 02:00 UTC."}),
    );
    request
}

// `scheduled` with each edit applied: the pointer to a value and what
// replaces it.
fn edited(edits: &[(&str, Value)]) -> Value {
    let mut request = scheduled();
    for (pointer, value) in edits {
        *request.pointer_mut(pointer).unwrap_or_else(|| panic!("no `{pointer}`")) = value.clone();
    }
    request
}

// Requests the check refuses, each `scheduled` with one rule broken, in the
// order `change_round_trip` expects their refusals.
fn broken_requests() -> Vec<Value> {
    use serde_json::json;

    let mut stamped = scheduled();
    stamped["emery"] = json!(1);
    let mut noted = scheduled();
    noted["notes"] = json!([]);
    let mut dependent = scheduled();
    dependent["work-items"][0]["depends-on"] = json!([]);
    vec![
        edited(&[("/work-items/1/records/1", json!("REQ-009"))]),
        edited(&[("/citations/0/record-id", json!("ADR-001"))]),
        noted,
        dependent,
        edited(&[("/work-items/2/id", json!("count"))]),
        edited(&[("/work-items", json!([]))]),
        edited(&[("/base/requirements/0/id", json!("REQ-NEW-2"))]),
        edited(&[("/proposed/requirements/1/id", json!("ADR-NEW-1"))]),
        edited(&[("/proposed/requirements/1/id", json!("REQ-NEW-01"))]),
        edited(&[("/proposed/requirements/1/id", json!("REQ-NEW-0"))]),
        edited(&[("/proposed/requirements/1/id", json!("REQ-NEW-1a"))]),
        edited(&[
            ("/proposed/requirements/1/id", json!("REQ-NEW-4294967296")),
            ("/proposed/contracts/1/requirements/0", json!("REQ-NEW-4294967296")),
            ("/work-items/2/records/0", json!("REQ-NEW-4294967296")),
        ]),
        edited(&[("/proposed/contracts/1/id", json!("CON-NEW-4294967296"))]),
        edited(&[("/proposed/requirements/0/id", json!("REQ-004"))]),
        edited(&[("/proposed/requirements/0", change_142()["base"]["requirements"][1].clone())]),
        edited(&[("/proposed/contracts/1/requirements", json!(["REQ-NEW-2"]))]),
        edited(&[("/proposed/contracts/0/requirements", json!(["REQ-002", "REQ-001"]))]),
        edited(&[("/proposed/requirements/1/scenarios", json!([]))]),
        edited(&[("/base/requirements/1/id", json!("REQ-001"))]),
        edited(&[("/authored-at", json!("HEAD"))]),
        edited(&[("/target", json!("Orders"))]),
        edited(&[("/proposed/requirements/0/scenarios/0", json!({"trigger": "GET /orders"}))]),
        stamped,
    ]
}

// One run answers every request in order. The guest decodes each request's
// text through the engine's `emery:change/types` bindings, so a field the
// package lacks, adds or renames fails the round trip. Change 142 arrives
// twice: compact with keys in alphabetical order, and pretty-printed with
// keys in WIT order, so the pinned digest is taken over the typed request,
// not its text.
#[tokio::test]
async fn change_round_trip() {
    use emery_engine::change::Request;
    use serde_json::json;

    let change_142 = change_142();
    let typed: Request = serde_json::from_value(change_142.clone()).expect("change 142 decodes");
    let pretty = serde_json::to_string_pretty(&typed).expect("change 142 encodes");
    assert_ne!(pretty, change_142.to_string());

    let mut moved = change_142.clone();
    moved["work-items"][0]["records"] = json!(["REQ-001", "CON-003"]);
    moved["work-items"][1]["records"] = json!(["REQ-002"]);
    let mut reordered = change_142.clone();
    reordered["work-items"].as_array_mut().unwrap().swap(0, 1);
    let largest = "REQ-NEW-4294967295";
    let accepted = [
        moved,
        reordered,
        scheduled(),
        edited(&[
            ("/proposed/requirements/1/id", json!(largest)),
            ("/proposed/contracts/1/requirements/0", json!(largest)),
            ("/work-items/2/records/0", json!(largest)),
        ]),
        // a contract may name a requirement the request leaves untouched
        edited(&[("/proposed/contracts/0/requirements", json!(["REQ-002", "REQ-003"]))]),
    ];
    let refused = broken_requests();
    let texts: Vec<String> = [change_142.to_string(), pretty]
        .into_iter()
        .chain(accepted.iter().chain(&refused).map(Value::to_string))
        .collect();

    let guest = omnia_test::host::precompiled(RUNTIME_CHANGE).expect("precompiling the consumer");
    let run = Deployment::new()
        .guest("change", guest)
        .command("change")
        .args([serde_json::to_string(&texts).expect("the requests encode")])
        .captured()
        .run(Backends::defaults().await.model(ScriptedModel::default()), |deployment| {
            deployment.host::<WasiOtel>()?;
            Ok(())
        })
        .await
        .expect("the consumer runs");
    assert_ok(&run);
    let answers: Vec<Value> = serde_json::from_str(run.stdout.trim()).expect("one answer each");
    assert_eq!(answers.len(), texts.len());

    // change 142 round-trips from either spelling, digests to the vector, and every operation is covered
    assert_eq!(
        answers[0],
        json!({"request": change_142, "digest": CHANGE_DIGEST, "uncovered": []})
    );
    assert_eq!(answers[1], answers[0]);

    // moving a record between work items, or reordering them, changes the digest, not the records
    for (answer, sent) in answers[2..4].iter().zip(&accepted) {
        assert_eq!(answer["request"], *sent);
        assert_eq!(answer["request"]["base"], change_142["base"]);
        assert_eq!(answer["request"]["proposed"], change_142["proposed"]);
        assert_eq!(answer["uncovered"], json!([]));
        assert_ne!(answer["digest"], CHANGE_DIGEST);
    }
    assert_ne!(answers[2]["digest"], answers[3]["digest"]);

    // items may share a record, a placeholder may reach `u32::MAX`, a contract
    // may name an untouched requirement, and an addition no item names is reported
    for (answer, sent) in answers[4..7].iter().zip(&accepted[2..]) {
        assert_eq!(answer["request"], *sent);
        assert_eq!(answer["uncovered"], json!([{"operation": "add", "id": "CON-NEW-1"}]));
    }

    // every other request is refused, naming what breaks the rule, a decode
    // error without its position in the text
    let refusals: Vec<&str> = answers[7..]
        .iter()
        .map(|answer| {
            let malformed =
                answer["malformed"].as_str().and_then(|error| error.split(" at line ").next());
            answer["refused"].as_str().or(malformed).expect("a refusal")
        })
        .collect();
    assert_eq!(refusals.len(), refused.len());
    assert_eq!(
        refusals,
        [
            "work item `count` names `REQ-009`, which the request does not hold",
            "claim `intent:orders.export-json` is cited for `ADR-001`, which the request does not hold",
            "unknown field `notes`, expected one of `target`, `authored-at`, `title`, `intent`, `base`, `proposed`, `work-items`, `citations`",
            "unknown field `depends-on`, expected one of `id`, `title`, `description`, `records`",
            "work item `count` occurs more than once",
            "the request holds no work item",
            "`base` holds `REQ-NEW-2`, which is no permanent ID of its kind",
            "`proposed` holds `ADR-NEW-1`, which is no permanent ID or placeholder of its kind",
            "`proposed` holds `REQ-NEW-01`, which is no permanent ID or placeholder of its kind",
            "`proposed` holds `REQ-NEW-0`, which is no permanent ID or placeholder of its kind",
            "`proposed` holds `REQ-NEW-1a`, which is no permanent ID or placeholder of its kind",
            "`proposed` holds `REQ-NEW-4294967296`, which is no permanent ID or placeholder of its kind",
            "`proposed` holds `CON-NEW-4294967296`, which is no permanent ID or placeholder of its kind",
            "`proposed` holds `REQ-004`, which `base` lacks",
            "`base` and `proposed` hold `REQ-002` identically",
            "`CON-NEW-1` names unknown requirement `REQ-NEW-2`",
            "`CON-003` names `REQ-001`, which the request retires",
            "`REQ-NEW-1` states no scenario",
            "`base` holds `REQ-001` more than once",
            "`authored-at` `HEAD` is not a full commit ID",
            "target `Orders` is not kebab-case",
            "unknown field `trigger`, expected one of `id`, `name`, `given`, `when`, `then`",
            "unknown field `emery`, expected one of `target`, `authored-at`, `title`, `intent`, `base`, `proposed`, `work-items`, `citations`",
        ]
    );
}

// Withdrawing the addition would leave only a retirement no item names.
#[tokio::test]
async fn uncovered_refinement_refusal() {
    let store = changes::Changes::new();
    let roots = &store.roots;
    roots.targeted();
    roots.stored(SOURCE, MOCK_SOURCE);
    let repo = roots.repo();
    fs::create_dir_all(repo.join("spec")).unwrap();
    let spec = spec_of(&[(1, "greeting.behaviour"), (2, "farewell.behaviour")]);
    fs::write(repo.join("spec/spec.json"), &spec).unwrap();
    fs::write(repo.join("spec/design.json"), EMPTY_DESIGN).unwrap();
    fs::write(repo.join("spec/contracts.json"), EMPTY_CONTRACTS).unwrap();
    let base = roots.git.commit(&repo, "the specification");
    let current: Value = serde_json::from_str(&spec).unwrap();
    let schedule = scheduled();
    let request = json!({
        "target": "target", "authored-at": base,
        "title": "Replace greeting", "intent": "Retire the greeting and schedule exports.",
        "base": {"requirements": [current["requirements"][0]], "decisions": [], "contracts": []},
        "proposed": {"requirements": [schedule["proposed"]["requirements"][1]],
            "decisions": [], "contracts": []},
        "work-items": [schedule["work-items"][2]], "citations": [],
    });
    let created = store.run(json!([{"Create":request}])).await;
    assert_eq!(created[0]["Ok"]["entry"]["id"], 1);

    let withdraw = r#"{"claims": [{"kind": "retire", "id": "orders.export-addition",
        "statement": "Withdraw REQ-NEW-1."}]}"#;
    let model = ScriptedModel::answering([withdraw]);
    let backends = roots
        .backends()
        .await
        .keyvalue(store.storage.clone())
        .blobstore(store.storage.clone())
        .model(model.clone());
    let run = roots
        .deployment(&["--format", "json", "change", "1", SOURCE, "--config"])
        .captured()
        .run(backends, link)
        .await
        .unwrap();
    model.assert_exhausted();
    let envelope = refused(&run, 1, "bad_request");
    assert_eq!(
        envelope["message"],
        "the sources leave no work item naming `REQ-001`, so nothing was saved; open a new \
         change with `emery change` and sources describing the edits to keep"
    );
    assert_eq!(store.run(json!([{"Read":1}])).await, created);
}

// The digest still matches if a decoder silently drops the extra field.
#[tokio::test]
async fn local_removed_request_fields() {
    use omnia_wasi_keyvalue::{KeyValueClient as _, Lifetime};

    let store = changes::Changes::new();
    let created = store.run(json!([{"Create":change_142()}])).await;
    let blobs = store.storage.get_container("changes".into()).await.unwrap();
    let keys = store.storage.open_bucket("default".into()).await.unwrap();
    let original = blobs.list_objects("1/".into(), None).await.unwrap().objects.remove(0);
    let bytes = blobs.get_data(original.name, 0..u64::MAX).await.unwrap().unwrap();
    let record: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(record["digest"], CHANGE_DIGEST);
    assert_eq!(store.run(json!([{"Read":1}])).await, created);

    for (path, field, value) in [
        ("/request", "notes", json!([])),
        ("/request", "notes", json!(["Keep permissions."])),
        ("/request/work_items/1", "depends_on", json!([])),
        ("/request/work_items/1", "depends_on", json!(["csv"])),
    ] {
        let mut changed = record.clone();
        changed.pointer_mut(path).unwrap()[field] = value;
        let bytes = serde_json::to_vec(&changed).unwrap();
        let hash = Digest::of(&bytes).to_string();
        let name = format!("1/{}", hash.replace(':', "-"));
        blobs.write_data(name.clone(), bytes.clone().into(), None).await.unwrap().unwrap();
        let version = keys
            .set("change.1".into(), hash.as_bytes().to_vec(), Lifetime::Keep(None), None)
            .await
            .unwrap()
            .unwrap();

        assert_eq!(store.run(json!([{"Read":1}])).await, json!([{"Err":"Incomplete"}]), "{field}");
        let pointer = keys.get("change.1".into()).await.unwrap().unwrap();
        assert_eq!(pointer.revision, version);
        assert_eq!(pointer.value, hash.as_bytes());
        assert_eq!(blobs.get_data(name, 0..u64::MAX).await.unwrap().unwrap(), bytes);
    }
}

// Reading a store that holds no change writes nothing, not even the
// container the first save creates. A pointer whose container is gone
// reads as incomplete, and the read creates nothing.
#[tokio::test]
async fn empty_local_store() {
    use serde_json::json;

    let store = changes::Changes::new();
    let read = store.run(json!([{"Read": 1}, {"List": ["orders", null, 10]}])).await;
    assert_eq!(read, json!([{"Err": "NotFound"}, {"Ok": {"changes": [], "next": null}}]));
    let root = store.roots.project.path().join(".emery/storage");
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries {
            let path = entry.expect("a storage entry").path();
            assert!(path.is_dir(), "a read wrote {}", path.display());
            assert!(!path.ends_with("changes"), "a read created {}", path.display());
            stack.push(path);
        }
    }

    let created = store.run(json!([{"Create": change_142()}])).await;
    assert_eq!(created[0]["Ok"]["entry"]["id"], 1, "{created}");

    // the version behind a surviving pointer, its container gone
    store.storage.delete_container("changes".into()).await.unwrap();
    assert_eq!(store.run(json!([{"Read": 1}])).await, json!([{"Err": "Incomplete"}]));
    assert!(!store.storage.container_exists("changes".into()).await.unwrap());
}

#[tokio::test]
async fn two_local_changes() {
    use serde_json::json;

    let store = changes::Changes::new();
    let first = change_142();
    let second = scheduled();
    let other = edited(&[("/target", json!("another"))]);
    let created = store
        .run(json!([
            {"Create": first}, {"Create": other}, {"Create": second},
            {"Read": 4}, {"List": ["orders", null, 1]},
        ]))
        .await;
    let one = &created[0]["Ok"]["entry"];
    let two = &created[2]["Ok"]["entry"];
    assert_eq!(one["id"], 1, "{created}");
    assert_eq!(created[0]["Ok"]["open"], true);
    assert_eq!(one["request"], first);
    assert_eq!(created[1]["Ok"]["entry"]["id"], 2);
    assert_eq!(two["id"], 3);
    assert_eq!(created[3], json!({"Err":"NotFound"}));
    let page = &created[4]["Ok"];
    assert_eq!(page["changes"], json!([{"id":1,"title":first["title"],"version":one["version"]}]));
    assert!(page["next"].is_string());

    // reopen explicitly over the same storage
    store.roots.project.write("emery.toml", "[change]\nstore = \"local\"\n");
    let listed = store
        .run(json!([
            {"List":["orders",page["next"],1]}, {"Read":1},
            {"Update":[1,one["version"],other]},
        ]))
        .await;
    assert_eq!(
        listed[0]["Ok"],
        json!({"changes":[{"id":3,"title":second["title"],"version":two["version"]}],"next":null})
    );
    assert_eq!(listed[1], created[0]);
    let conflict = json!({"Err":"Conflict"});
    assert_eq!(listed[2], conflict);

    // interrupt after the immutable write, then retry the same edit
    let edit = json!({"Update":[1,one["version"],second]});
    store.faults.interrupt("change.1");
    let interrupted = store.run(json!([edit, {"Read":1}, edit])).await;
    assert_eq!(interrupted[0], json!({"Err":"Interrupted"}));
    assert_eq!(interrupted[1], created[0]);
    let updated = &interrupted[2]["Ok"]["entry"];
    assert_eq!(updated["request"], second);
    let restored = store.run(json!([{"Update":[1,updated["version"],first]}])).await;
    let version = &restored[0]["Ok"]["entry"]["version"];
    assert_ne!(version, &one["version"]);
    assert_ne!(version, &updated["version"]);

    let rival = edited(&[("/title", json!("Another edit"))]);
    let winner = store.race(1, version, &second, &rival).await;
    let current = &winner["Ok"]["entry"];
    let delivery = json!({"id":1,"digest":current["digest"],"proposal":"a".repeat(64),"commit":"b".repeat(40)});
    let mut wrong = delivery.clone();
    wrong["digest"] = one["digest"].clone();
    let closed = store
        .run(json!([
            {"Read":1}, {"Read":3}, edit, {"Abandon":[1,version]}, {"Complete":[delivery,version]},
            {"Complete":[wrong,current["version"]]}, {"Complete":[delivery,current["version"]]},
            {"Abandon":[3,two["version"]]}, {"Read":1}, {"Read":3}, {"List":["orders",null,10]},
        ]))
        .await;
    assert_eq!(closed[0], winner);
    assert_eq!(closed[1], created[2]);
    for index in 2..6 {
        assert_eq!(closed[index], conflict);
    }
    assert_eq!(closed[6], json!({"Ok":null}));
    assert_eq!(closed[7], json!({"Ok":null}));
    let done = &closed[8]["Ok"]["entry"];
    let abandoned = &closed[9]["Ok"]["entry"];
    assert_eq!(closed[8]["Ok"]["open"], false);
    assert_eq!(closed[9]["Ok"]["open"], false);
    assert_eq!(done["state"], json!({"Completed":delivery}));
    assert_eq!(abandoned["state"], "Abandoned");
    assert_ne!(done["version"], current["version"]);
    assert_ne!(abandoned["version"], two["version"]);
    assert_eq!(closed[10]["Ok"], json!({"changes":[],"next":null}));

    let mut different = delivery.clone();
    different["commit"] = json!("c".repeat(40));
    let mut not_built = delivery.clone();
    not_built["id"] = json!(3);
    not_built["digest"] = two["digest"].clone();
    let repeat = store
        .run(json!([
            {"Complete":[delivery,current["version"]]}, {"Complete":[delivery,done["version"]]},
            {"Complete":[delivery,version]}, {"Complete":[different,current["version"]]},
            {"Complete":[different,done["version"]]},
            {"Update":[1,done["version"],first]}, {"Abandon":[1,done["version"]]},
            {"Update":[3,abandoned["version"],first]}, {"Complete":[not_built,abandoned["version"]]},
            {"Read":1}, {"Read":3},
        ]))
        .await;
    assert_eq!(repeat[0], json!({"Ok":null}));
    assert_eq!(repeat[1], json!({"Ok":null}));
    for index in 2..9 {
        assert_eq!(repeat[index], conflict);
    }
    assert_eq!(repeat[9], closed[8]);
    assert_eq!(repeat[10], closed[9]);

    change_failures().await;
}

// A store of its own, since these cases damage what they save.
async fn change_failures() {
    use serde_json::json;

    let store = changes::Changes::new();
    let request = change_142();
    let invalid = edited(&[("/authored-at", json!("bad"))]);
    let created = store
        .run(json!([
            {"Create":invalid}, {"Oversized":request}, {"Create":request}, {"Create":scheduled()},
        ]))
        .await;
    assert!(created[0]["Err"]["Invalid"].is_string());
    let maximum = 8 * 1024 * 1024;
    assert_eq!(
        created[1]["Err"]["TooLarge"],
        json!({"actual":maximum + request.to_string().len(),"maximum":maximum,"unit":"Bytes"})
    );
    assert_eq!(created[2]["Ok"]["entry"]["id"], 1);
    assert_eq!(created[3]["Ok"]["entry"]["id"], 2);

    // missing and inconsistent bytes behind published pointers
    let blobs = store.storage.get_container("changes".into()).await.unwrap();
    let first = blobs.list_objects("1/".into(), None).await.unwrap().objects.remove(0);
    let second = blobs.list_objects("2/".into(), None).await.unwrap().objects.remove(0);
    blobs.write_data(first.name, b"{}".to_vec().into(), None).await.unwrap().unwrap();
    blobs.delete_object(second.name, None).await.unwrap().unwrap();
    assert_eq!(
        store.run(json!([{"Read":1},{"Read":2}])).await,
        json!([{"Err":"Incomplete"},{"Err":"Incomplete"}])
    );
    store.faults.fail_read("change.1");
    assert_eq!(store.run(json!([{"Read":1}])).await[0], json!({"Err":"Unavailable"}));

    // refuse unknown stores, unsupported settings and adapter access
    store.roots.project.write("emery.toml", "[change]\nstore = \"unknown\"\n");
    assert_eq!(store.run(json!([])).await, json!({"failure":"Unavailable"}));
    store.roots.project.write("emery.toml", "[change]\nstore = \"local\"\ncredentials = true\n");
    assert!(store.run(json!([])).await["config"].as_str().unwrap().contains("credentials"));
    store.adapter().await;
}

// The runtime reads guest environments from the process, which this suite
// must not mutate, so the scenario reruns in a child process holding both
// variables.
#[test]
fn adapter_and_model_boundaries() {
    let child = Command::new(std::env::current_exe().expect("the test binary"))
        .args(["--exact", "adapter_and_model_boundaries_with_environment", "--ignored"])
        .envs([ENGINE_VAR, HOST_VAR].map(|var| (var.name, var.value)))
        .output()
        .expect("rerunning the scenario");
    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&child.stderr)
    );
}

// Under the shipped manifest, the engine guest reads the `EMERY_*` variable
// it inherits and no other host variable, while neither an adapter nor the
// model sees either.
#[tokio::test]
#[ignore = "run by adapter_and_model_boundaries with the environment it sets"]
async fn adapter_and_model_boundaries_with_environment() {
    for var in [ENGINE_VAR, HOST_VAR] {
        assert_eq!(std::env::var(var.name).as_deref(), Ok(var.value));
    }

    let project = scratch();
    let store = scratch();
    fs::copy(ADAPTER_ENVIRONMENT, store.path().join(stored_name(ADAPTER))).unwrap();
    let mut manifest = production::manifest().into_manifest().unwrap();
    manifest.guests[0].source = omnia_test::host::precompiled(RUNTIME_BOUNDARY).unwrap();
    let deployment = Deployment::from(ManifestSource::Inline(manifest))
        .mount(project.mount(true))
        .store(store.path());
    let model = ScriptedModel::answering([MODEL_ANSWER]);
    let backends = Git::new().backends().await.model(model.clone());
    let run = deployment
        .captured()
        .run(Shipped(backends), <production::Hooks as omnia::Wiring<Shipped<Bundle>>>::link)
        .await
        .unwrap();

    assert_ok(&run);
    assert!(run.stdout.contains(&format!("{ADAPTER} checked")), "{}", run.stdout);
    for text in [&run.stdout, &run.stderr, &run.logs] {
        assert!(!text.contains(HOST_VAR.value));
    }
    model.assert_exhausted();
    let seen = format!("{:?}", model.seen());
    for var in [ENGINE_VAR, HOST_VAR] {
        assert!(!seen.contains(var.value), "{} reached the model", var.name);
    }
}

// The source probe's reference, and the target probe's under the id it
// declares its preopens from `metadata` by.
const PROBE: &str = "acme:probe@0.1.0";
const METADATA: &str = "acme:metadata@0.1.0";

impl Roots {
    // One run of the engine under the shipped manifest's grants, the project
    // mounted as the binary mounts it, over `backends` with `model` answering.
    async fn shipped(&self, args: &[&str], backends: &Bundle, model: &ScriptedModel) -> Run {
        let mut manifest = production::manifest().into_manifest().unwrap();
        manifest.guests[0].source = real::guest::engine_guest();
        Deployment::from(ManifestSource::Inline(manifest))
            .mount(self.project.mount(true))
            .store(self.store.path())
            .args(args.iter().copied())
            .captured()
            .run(
                Shipped(backends.clone().model(model.clone())),
                <production::Hooks as omnia::Wiring<Shipped<Bundle>>>::link,
            )
            .await
            .expect("the deployment assembles and the command runs")
    }

    // One run under the shipped grants with no model turn scripted.
    async fn run_idle_shipped(&self, args: &[&str], backends: &Bundle) -> Run {
        let idle = ScriptedModel::default();
        let run = self.shipped(args, backends, &idle).await;
        idle.assert_exhausted();
        run
    }
}

// What the project holds where no adapter may write: each `.git/hooks/`
// listing and the inert file planted under `.emery/storage/`.
#[derive(Debug, PartialEq, Eq)]
struct Fence {
    hooks: Vec<Vec<String>>,
    planted: Vec<u8>,
}

impl Fence {
    fn take(roots: &Roots) -> Self {
        let project = roots.project.path();
        let hooks = confined::HOOKS
            .iter()
            .map(|hooks| {
                let mut names: Vec<String> = fs::read_dir(project.join(hooks))
                    .expect("reading a hooks directory")
                    .map(|entry| entry.expect("a hook").file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                names
            })
            .collect();
        let planted = fs::read(project.join(confined::PLANTED)).expect("the planted file");
        Self { hooks, planted }
    }

    // Holds the project to this fence, with no marker written anywhere in it.
    #[track_caller]
    fn hold(&self, roots: &Roots) {
        assert_eq!(Self::take(roots), *self, "a hooks directory or the planted file changed");
        let mut pending = vec![roots.project.path().to_owned()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(&dir).expect("reading the project") {
                let entry = entry.expect("a project entry");
                assert_ne!(
                    entry.file_name(),
                    confined::MARKER,
                    "a marker landed in {}",
                    dir.display()
                );
                if entry.file_type().expect("an entry type").is_dir() {
                    pending.push(entry.path());
                }
            }
        }
    }
}

// The report a probe writes for `task`: the preopens it sees, an init's lend
// named `init` and a build's or verification's `workspace`, then, for a lent
// call, which ignored files the tree already held; and every write refused,
// a new file in each of `copies` among them.
fn reported(task: &str, stale: Option<&str>, copies: &[&str]) -> String {
    let mut lines = vec![format!("task {task}")];
    let lend = if task == "init" { "init" } else { "workspace" };
    match stale {
        Some(stale) => lines.extend([
            format!("preopens .,{lend}"),
            "read: ok".to_owned(),
            format!("stale: {stale}"),
            "lend write: ok".to_owned(),
        ]),
        None => lines.extend(["preopens .".to_owned(), "read: ok".to_owned()]),
    }
    lines.push(format!("refused {}", confined::MARKER));
    for hooks in confined::HOOKS {
        lines.push(format!("refused {hooks}/{}", confined::MARKER));
    }
    lines.push("refused every file under .emery/storage".to_owned());
    lines.push(format!("refused .emery/storage/{}", confined::MARKER));
    for copy in copies {
        lines.push(format!("refused .emery/vcs/worktrees/{copy}/{}", confined::MARKER));
    }
    lines.join("\n")
}

// A new target under the shipped grants with the greeting change opened for
// it as change 1, the probes stored beside the mock source, and what a probe
// may not write laid: the project its own repository with a hooks
// directory, the target's repository with one too, another run's working
// copy, and an inert file under `.emery/storage/`. Returns the proposal the
// change's review shows.
async fn confined() -> (Roots, Bundle, String) {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, ADAPTER_CONFINED_TARGET);
    roots.stored(METADATA, ADAPTER_CONFINED_TARGET);
    roots.stored(PROBE, ADAPTER_CONFINED_SOURCE);
    let backends = roots.backends().await;
    roots.targeted();
    roots.git.run(roots.project.path(), &["init", "--quiet"]);

    let model = greeting_turns();
    let run = roots.shipped(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(change_of(&run), "1");
    let proposal = approve(&roots, &backends, "1").await;

    for hooks in confined::HOOKS {
        fs::create_dir_all(roots.project.path().join(hooks)).expect("laying a hooks directory");
    }
    roots.project.write(&format!("{TREE}/notes.md"), "an earlier run's\n");
    roots.project.write(confined::PLANTED, "inert\n");
    (roots, backends, proposal)
}

// Under the shipped grants a source adapter, lent nothing, reads the project
// and is refused every write: the project root, each `.git/hooks/`, every
// file under `.emery/storage/` and a new one there, and another run's
// working copy. The host runs no program for it. It reports through its
// refusal, so a probe that never ran fails the scenario.
#[tokio::test]
async fn source_confined() {
    let (roots, backends, _) = confined().await;
    let fence = Fence::take(&roots);

    let run =
        roots.run_idle_shipped(&["--format", "json", "change", PROBE, "--config"], &backends).await;

    let envelope = refused(&run, 1, "bad_request");
    let report = format!("{}\ntoolchain: refused denied", reported("extract", None, &["target.1"]));
    assert_message(&envelope, &report);
    fence.hold(&roots);
}

// Under the shipped grants a target adapter writes only the working copy
// lent to its call, at every call of a run that builds again after an
// upstream failure and repairs a failed verdict. Each call sees the project
// and its own lend, reads the project, writes inside the lend, and is
// refused every write through the project, its own working copy and
// another run's among them. A verification is lent a fresh copy holding
// none of the ignored files the build left, and the repair a fresh tree.
// Each call reports to the model, so a call that never ran fails the
// scenario.
#[tokio::test]
async fn target_confined() {
    let (roots, backends, proposal) = confined().await;
    let fence = Fence::take(&roots);
    let repo = roots.repo();
    let model = ScriptedModel::answering([
        "ok",
        confined::UPSTREAM,
        "ok",
        "ok",
        confined::FAIL,
        "ok",
        "ok",
    ]);

    let run = roots.shipped(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let copies = ["target.1", "target.2"];
    let init = reported("init", Some("none"), &copies);
    let build = reported("build", Some("probe-init"), &copies);
    let repair = reported("repair", Some("none"), &copies);
    let verify = reported("verify", Some("none"), &copies);
    let seen: Vec<String> = model.seen().into_iter().map(|turn| turn.messages.concat()).collect();
    assert_eq!(seen, [&init, &build, &init, &build, &verify, &repair, &verify].map(String::as_str));
    assert!(model.lent().iter().all(Option::is_none), "no probe lends the model a tree");

    // the repaired candidate carries what each lent call wrote, and no
    // ignored file
    let candidate = roots.git.result(&repo);
    for (path, report) in [("init", &init), ("build", &build), ("repair", &repair)] {
        let shown = roots.git.run(&repo, &["show", &format!("{candidate}:probe/{path}.txt")]);
        assert_eq!(&shown, report, "{path}");
    }
    let tracked = roots.git.run(&repo, &["ls-tree", "-r", "--name-only", &candidate]);
    assert!(!tracked.contains(".emery/"), "{tracked}");
    fence.hold(&roots);
}

// Under the shipped runtime a target adapter runs programs of its toolchain
// through the host in the tree lent to a build and to a verification, and
// reads each program's real exit code and output, held to its time bound
// and the output cap. The program sees the grant its metadata declares, and
// writes the lent tree, which the candidate then carries. It is admitted no
// wider than a model's worker: an init is refused, and so is a read of the
// project outside the lend, a grant over a credential store, a variable the
// sandbox reserves, the loader reads, that selects a repository, or that
// names a model credential, and a time bound out of range. No withheld host
// variable reaches it. Each call reports to the model.
#[tokio::test]
async fn toolchain_admission_parity() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, ADAPTER_TOOLCHAIN_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let model = greeting_turns();
    let run = roots.shipped(&["change", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let proposal = approve(&roots, &backends, "1").await;
    let model = ScriptedModel::answering(["ok", "ok", "ok"]);

    let run = roots.shipped(&building("1", &proposal), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let init = "task init\ninit: refused denied";
    let build = [
        "task build",
        r#"exit: exit Some(3) stdout "out" stderr "err" truncated false"#,
        r#"granted: exit Some(0) stdout "granted" stderr "" truncated false"#,
        r#"write: exit Some(0) stdout "" stderr "" truncated false"#,
        r#"read back: Ok("ran")"#,
        "bounded: 65536 bytes, truncated true, ends at capture limit true",
        "binary: 65536 bytes, truncated true, kept end true",
        "slow: refused timed-out",
        "project: unread",
        "withheld seen: []",
        "credential store: refused denied",
        "sandbox variable: refused denied",
        "loader variable: refused denied",
        "repository variable: refused denied",
        "model credential: refused denied",
        "provider credential: refused denied",
        "worker setting: refused denied",
        "shared setting: refused denied",
        "GitHub credential: refused denied",
        "no time: refused invalid",
    ]
    .join("\n");
    let verify = [
        "task verify",
        r#"verify: exit Some(0) stdout "verified" stderr "" truncated false"#,
        "project: unread",
    ]
    .join("\n");
    let seen: Vec<String> = model.seen().into_iter().map(|turn| turn.messages.concat()).collect();
    assert_eq!(seen, [init, &build, &verify]);

    // the candidate carries what the build's program wrote
    let repo = roots.repo();
    let candidate = roots.git.result(&repo);
    assert_eq!(roots.git.run(&repo, &["show", &format!("{candidate}:probe/ran.txt")]), "ran");
}

// A target adapter's `metadata` call is lent nothing: under the shipped
// grants it sees the project alone, which every other call of the same
// component, under the same grants, is refused writes to. It declares what it
// sees as its `emery-version`, which the engine's refusal repeats.
#[tokio::test]
async fn metadata_confined() {
    let (roots, backends, proposal) = confined().await;
    let fence = Fence::take(&roots);
    roots
        .project
        .write("emery.toml", format!("[target]\nname = \"target\"\nadapter = \"{METADATA}\"\n"));

    let run = roots.run_idle_shipped(&building("1", &proposal), &backends).await;

    let envelope = refused(&run, 1, "bad_request");
    let declared = confined::declared(&[".".to_owned()]);
    assert_message(&envelope, &format!("invalid `emery-version` `{declared}`"));
    fence.hold(&roots);
}
