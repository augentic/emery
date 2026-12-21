//! End-to-end runtime integration tests for the engine guest, plugin loader, and git VCS.
//!
//! Deploys `EMERY_GUEST` under `omnia_test::host` over scratch mounts, a local
//! package registry, a hermetic git client, and a scripted model.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use omnia::wasmtime::Engine;
use omnia::wasmtime::component::Component;
use omnia::{CompileOptions, Digest, ExitStatus, ManifestSource};
use omnia_test::host::{Backends, Deployment, Run, Scratch, ScriptedModel, scratch};
use omnia_wasi_blobstore::BlobStoreClient as _;
use omnia_wasi_otel::WasiOtel;
use serde_json::{Value, json};
use test_programs::boundary::{ADAPTER, ENGINE_VAR, HOST_VAR, MODEL_ANSWER};
use test_programs::{
    ADAPTER_ENVIRONMENT, RUNTIME_BOUNDARY, RUNTIME_CHANGE, RUNTIME_RESOLVE, RUNTIME_SPEC,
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
use changes::faults::{Faults, FaultyKeyValue};
use layout::laid_out;
use production::change as change_host;
use real::{Bundle, Git, emery, link, stored_name};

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
// A greeting reworded with its scenario standing, and a build that writes
// nothing for it yet judges that scenario.
const EXTRACT_REWORD: &str = r#"{"claims": [{"kind": "requirement", "id": "greeting.behaviour",
    "statement": "GET /greeting.behaviour returns one fixed string."}]}"#;
const SCENARIOS_REWORD: &str = r#"{"requirements": [{"subject": "greeting.behaviour", "scenarios": [
    {"name": "Answer a request", "given": [], "when": "it is requested", "then": ["it answers"]}]}]}"#;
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
        self.seal(&at, "initial");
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
    // whatever a scenario claims rather than what a build sealed.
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

    // The project configured to seal into a repository the engine creates:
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

    // The repository the target names, which the first seal creates.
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

// The workspace each turn asked for, in call order, held to a lend the
// backend opened: a lend records the directory's identity, which a tree the
// run removed no longer has.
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

// The specify script: the mock source's one extract turn, then the
// scenario turn; one source of one stem is grouped with no turn spent.
fn specifying() -> ScriptedModel {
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
async fn staged() -> (Roots, Bundle, String) {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let model = specifying();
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
    let base = roots.git.seal(&repo, "the specification");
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

// The first commit `specify` gave the target's repository: the repository's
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
    let model = specifying();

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
        let model = specifying();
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
        let model = specifying();
        assert_ok(&roots.run(&["change", SOURCE, "--config"], &backends, &model).await);
        model.assert_exhausted();
        first_commit(&roots);
    }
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
    let model = specifying();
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

    let model = specifying();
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
        "the specification has no repository to live in: `emery change` needs a `[target]` \
         table naming one",
    );
    assert_hint(&envelope, "add a `[target]` table");
}

// A specification on the project checkout, read on first use, is changed with
// what no claim touches carried through byte for byte. Reviewed, a new
// requirement takes an id above every id the history reachable from the
// base held, through every parent: here one a side line held and the merge
// dropped. Nothing is committed, and the working copies the history was
// read in are gone.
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
    let root = roots.git.seal(project, "the specification");

    // a side line that held REQ-005, merged with the main line's tree kept
    roots.git.run(project, &["switch", "--quiet", "--create", "side"]);
    roots
        .project
        .write("spec/spec.json", spec_of(&[(1, "greeting.behaviour"), (5, "farewell.behaviour")]));
    roots.git.seal(project, "a farewell, later dropped");
    roots.git.run(project, &["switch", "--quiet", "main"]);
    roots.project.write("notes.md", "notes\n");
    roots.git.seal(project, "notes");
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
    assert!(!project.join(".emery/vcs/history").exists(), "the history's copy is removed");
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
    roots.git.seal(&repo, "the specification");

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
    let base = roots.git.seal(project, "the specification");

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
    let moved = roots.git.seal(project, "a farewell");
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
    let tip = roots.git.seal(project, "rewritten");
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
// `checkout-ahead` by every verb that would change the target, naming both
// refs and both commits, while `show` still reads the tip; and the
// operator's conditional move of the branch onto the checkout is what
// adopts it. No verb moves `HEAD`, and deleting the engine's storage changes
// none of it.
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
    for argv in
        [building("1", "p").to_vec(), vec!["--format", "json", "change", SOURCE, "--config"]]
    {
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
// verbs are refused `base-not-sealed` before any adapter loads, hinted to a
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
    assert_hint(&refused(&run, 1, "base-not-sealed"), "omit `repository` from `[target]`");
    let run = roots.run_idle(&building("1", "p"), &backends).await;
    assert_hint(&refused(&run, 1, "base-not-sealed"), "omit `repository` from `[target]`");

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
    let base = roots.git.seal(roots.project.path(), "project");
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
    let base = roots.git.seal(project, "notes");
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
    let (roots, backends, proposal) = staged().await;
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
             repository ./{TARGET_REPO}\n  1 change: add REQ-001\n  initialised 2 files\n  \
             covered 1/1, written 2 files\n  verified: 1 check passed\n  result branch ",
            &first[..8]
        )),
        "{}",
        run.stdout
    );
    let seen = model.seen();
    let lent = lent(&model);
    assert_eq!(
        lent,
        [TREE, TREE],
        "the build runs in a working copy, and the verification in a clean copy cut in its place"
    );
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

    let (roots, backends, proposal) = staged().await;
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
    let (roots, backends, proposal) = staged().await;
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

    let (roots, backends, proposal) = staged().await;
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
    assert_eq!(lent(&model)[0], TREE, "the build runs in a working copy");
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
    let model = ScriptedModel::answering([EXTRACT_REWORD, SCENARIOS_REWORD]);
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
    let model = ScriptedModel::answering([EXTRACT_REWORD, SCENARIOS_REWORD]);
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

    // change 2 delivered over it
    let later = approve(&roots, &backends, "2").await;
    let model = ScriptedModel::answering([REPORT_REWORD, VERDICT_REWORD]);
    assert_ok(&roots.run(&building("2", &later), &backends, &model).await);
    model.assert_exhausted();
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
// the build's files and the staged documents byte for byte over the base.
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
    let (roots, backends, _, proposal) = welcomed().await;
    let model = ScriptedModel::answering([REPORT_BARE]).writing(
        0,
        ".gitattributes",
        b"spec/design.json text eol=crlf\n",
    );
    let run = roots.run(&building("1", &proposal), &backends, &model).await;

    let envelope = refused(&run, 1, "verify-failed");
    assert_message(&envelope, "`spec/design.json` byte for byte as approved");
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
    let model = ScriptedModel::answering([EXTRACT_REWORD, SCENARIOS_REWORD]);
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

    let model = welcoming();
    let run = roots.run(&building("1", &proposal)[2..], &backends, &model).await;

    assert_ok(&run);
    assert_eq!(lent(&model)[0], NEXT_TREE, "the build claims the next name");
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
    let (roots, backends, proposal) = staged().await;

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
    let (roots, backends, proposal) = staged().await;
    let project = roots.project.path();
    roots.git.run(project, &["init", "--quiet"]);

    let argv = ["--format", "json", "build", "--change", "1", "--proposal", &proposal];
    let run = roots.run_idle(&[&argv[..], &["--repository", "."]].concat(), &backends).await;

    assert_hint(&refused(&run, 1, "base-not-sealed"), "omit `repository` from `[target]`");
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
    roots.git.seal(project, "the specification");
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    assert_ok(&roots.run(&["change", SOURCE, "--config"], &backends, &model).await);
    roots.project.write("notes.md", "later\n");
    roots.project.write(".emery/scratch.txt", "the engine's own\n");

    let proposal = approve(&roots, &backends, "1").await;
    let run = roots.run_idle(&building("1", &proposal), &backends).await;

    let envelope = refused(&run, 1, "base-not-sealed");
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
// revision, which the mock source's turn is lent; the clone is kept under
// the project and the working copy removed once the source answered.
#[tokio::test]
async fn specify_repository() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let (upstream, url) = roots.git.published("upstream", &[("docs/greeting.md", GREETING)], "v1");
    let tagged = roots.git.run(&upstream, &["rev-parse", "v1^{commit}"]);
    roots.project.write(
        "emery.toml",
        format!(
            "[[source]]\nname = \"docs\"\nadapter = \"{SOURCE}\"\nrepository = \"{url}\"\n\
             revision = \"v1\"\n\n[target]\nname = \"target\"\nadapter = \"{TARGET}\"\n"
        ),
    );
    let backends = roots.backends().await;
    let model = specifying();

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
    let [clone] = clones.as_slice() else { panic!("one clone beside the target's: {clones:?}") };
    assert_eq!(roots.git.run(clone, &["rev-parse", "v1^{commit}"]), tagged, "the clone is kept");
    assert!(!roots.project.path().join(".emery/vcs/sources").join("docs").exists());
    let listed = roots.git.run(clone, &["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 1, "the working copy is gone: {listed}");

    // the extract turn was lent the working copy, not the project
    assert_eq!(lent(&model)[0], ".emery/vcs/sources/docs");
}

// A local repository beneath no mount is out of reach, as one beside the
// project is to the shipped binary, which mounts the project alone: the run
// is refused before any adapter loads, and no source is cloned. The new
// target's repository, started before any source is read, stands beside.
#[tokio::test]
async fn specify_repository_unmounted() {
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
    let model = specifying();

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
    let model = specifying();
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
async fn specify_unrouted() {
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
    let model = specifying();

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

    let model = specifying();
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
    let (roots, backends, proposal) = staged().await;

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
const CHANGE_DIGEST: &str = "be0250047d2e9cb074dc8001d13b24d98212e3a30c2e9db55158dd71d62cd9cf";

// How many work items `chained` links into one cycle: enough to exhaust the
// guest's stack were the dependency search recursive.
const CHAIN: usize = 20_000;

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
             "records": ["REQ-001"], "depends-on": []},
            {"id": "count", "title": "Count exported orders", "description": "Report the count.",
             "records": ["REQ-002", "CON-003"], "depends-on": []}],
        "target": "orders",
        "authored-at": "0123456789abcdef0123456789abcdef01234567",
        "title": "Retire CSV and count exported orders",
        "intent": "Retire CSV export. Keep JSON export and its permission check. Show how many orders the JSON export returned, including zero.",
        "notes": ["Permissions stay as they are."],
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
         "records": ["REQ-NEW-1"], "depends-on": ["count"]}),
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

// `scheduled` with `CHAIN` more work items, each depending on the next and
// the last on the first.
fn chained() -> Value {
    let mut request = scheduled();
    let items = request["work-items"].as_array_mut().expect("work items");
    for link in 0..CHAIN {
        items.push(serde_json::json!(
            {"id": format!("link-{link:05}"), "title": "Link", "description": "One link of a chain.",
             "records": ["REQ-001"], "depends-on": [format!("link-{:05}", (link + 1) % CHAIN)]}));
    }
    request
}

// Requests the check refuses, each `scheduled` with one rule broken, in the
// order `change_round_trip` expects their refusals.
fn broken_requests() -> Vec<Value> {
    use serde_json::json;

    let mut stamped = scheduled();
    stamped["emery"] = json!(1);
    vec![
        edited(&[("/work-items/1/records/1", json!("REQ-009"))]),
        edited(&[("/citations/0/record-id", json!("ADR-001"))]),
        edited(&[("/work-items/2/depends-on", json!(["later"]))]),
        edited(&[("/work-items/2/depends-on", json!(["schedule"]))]),
        edited(&[
            ("/work-items/0/depends-on", json!(["schedule"])),
            ("/work-items/1/depends-on", json!(["csv"])),
        ]),
        chained(),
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
            "work item `schedule` depends on unknown work item `later`",
            "work item `schedule` depends on itself",
            "work item `count` depends on itself",
            "work item `link-00000` depends on itself",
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
            "unknown field `emery`, expected one of `target`, `authored-at`, `title`, `intent`, `notes`, `base`, `proposed`, `work-items`, `citations`",
        ]
    );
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

// The permission requirement change 142 leaves untouched, its denial
// outcome as given.
fn permission(denied: &str) -> Value {
    serde_json::json!({"id": "REQ-003", "subject": "orders.export-permission",
        "statement": "Only an operator with export permission can export orders.",
        "scenarios": [
            {"id": "SCN-001", "name": "Refuse without permission", "given": [],
             "when": "an operator without export permission requests an export", "then": [denied]},
            {"id": "SCN-002", "name": "Allow with permission", "given": [],
             "when": "an operator with export permission requests an export",
             "then": ["the export proceeds"]}]})
}

// The order export's standing records, which each commit of its history
// holds a selection of beside its one decision.
struct OrderExport {
    csv: Value,
    export: Value,
    response: Value,
    decision: Value,
}

impl OrderExport {
    fn new() -> Self {
        let base = change_142()["base"].clone();
        Self {
            csv: base["requirements"][0].clone(),
            export: base["requirements"][1].clone(),
            response: base["contracts"][0].clone(),
            decision: serde_json::json!({"id": "ADR-001", "title": "JSON exports",
                "context": "Clients read JSON.", "decision": "Export orders as JSON.",
                "consequences": []}),
        }
    }

    // Writes the three documents under `spec/` of `at`, holding
    // `requirements`, the decision and `contracts`, and commits them alone.
    fn commit(
        &self, git: &Git, at: &Path, requirements: &[Value], contracts: &[Value], message: &str,
    ) -> String {
        let documents = [
            ("spec", "requirements", requirements),
            ("design", "decisions", std::slice::from_ref(&self.decision)),
            ("contracts", "contracts", contracts),
        ];
        fs::create_dir_all(at.join("spec")).expect("creating `spec/`");
        for (name, key, list) in documents {
            let text = laid_out(&serde_json::json!({ key: list }));
            fs::write(at.join(format!("spec/{name}.json")), text).expect("writing a document");
        }
        if !at.join(".git").exists() {
            git.run(at, &["init", "--quiet"]);
        }
        git.committed(at, "spec", message)
    }

    // Printing, and the contract naming it, added and then retired, so
    // `REQ-004` and `CON-004` stand in history alone. Returns the commit
    // that retires them.
    fn authored(&self, git: &Git, at: &Path) -> String {
        let print = serde_json::json!({"id": "REQ-004", "subject": "orders.print",
            "statement": "An operator can print their orders.",
            "scenarios": [{"id": "SCN-001", "name": "Print", "given": [],
                "when": "the operator prints", "then": ["their orders are printed"]}]});
        let layout = serde_json::json!({"id": "CON-004", "name": "Print layout",
            "description": "The page layout.", "requirements": ["REQ-004"],
            "content": "A4, portrait."});
        let standing = [self.csv.clone(), self.export.clone(), permission(REFUSED)];
        let printed = [standing.as_slice(), &[print]].concat();
        let response = std::slice::from_ref(&self.response);
        self.commit(git, at, &printed, &[self.response.clone(), layout], "printing");
        self.commit(git, at, &standing, response, "retire printing")
    }

    // A delivery that lands a daily export, `REQ-005`, and logs a denied
    // export. Returns its commit.
    fn delivered(&self, git: &Git, at: &Path) -> String {
        let daily = serde_json::json!({"id": "REQ-005", "subject": "orders.export-daily",
            "statement": "An operator receives a daily export of their orders.",
            "scenarios": [{"id": "SCN-001", "name": "Receive the daily export", "given": [],
                "when": "a day ends", "then": ["the operator receives that day's orders"]}]});
        let requirements = [self.csv.clone(), self.export.clone(), permission(LOGGED), daily];
        let response = std::slice::from_ref(&self.response);
        self.commit(git, at, &requirements, response, "daily exports")
    }
}

// The permission's denial outcome before the delivery, and after it.
const REFUSED: &str = "the export is refused";
const LOGGED: &str = "the export is refused and logged";

// `request` narrowed to one work item over `records`, holding `base` and
// `proposed` as its requirements, with no decision, contract or citation.
fn narrowed(request: &Value, records: &[&str], base: &[Value], proposed: &[Value]) -> Value {
    let mut request = request.clone();
    request["base"] = serde_json::json!({"requirements": base, "decisions": [], "contracts": []});
    request["proposed"] =
        serde_json::json!({"requirements": proposed, "decisions": [], "contracts": []});
    request["work-items"] = serde_json::json!([{"id": "one", "title": "One",
        "description": "One edit.", "records": records, "depends-on": []}]);
    request["citations"] = serde_json::json!([]);
    request
}

// One run of the resolving guest over the project's own checkout, the
// target `orders`, with an answer per request.
async fn resolved(roots: &Roots, backends: &Bundle, requests: &[Value]) -> Vec<Value> {
    let scenario = serde_json::json!({
        "target": {"name": "orders", "repository": "."},
        "requests": requests,
    });
    let guest = omnia_test::host::precompiled(RUNTIME_RESOLVE).expect("precompiling the resolver");
    let run = Deployment::new()
        .guest("resolve", guest)
        .command("resolve")
        .mount(roots.project.mount(true))
        .args([scenario.to_string()])
        .captured()
        .run(backends.clone(), link)
        .await
        .expect("the resolver runs");
    assert_ok(&run);
    let answers: Vec<Value> = serde_json::from_str(run.stdout.trim()).expect("one answer each");
    assert_eq!(answers.len(), requests.len());
    answers
}

// Change 142, with daily scheduling, is authored over the order export.
// Another delivery then lands a daily export and logs denied exports.
// Each resolution reads Git alone: no model turn is scripted.
#[tokio::test]
async fn intervening_delivery() {
    use serde_json::json;

    let roots = Roots::new();
    let backends = roots.backends().await;
    let (git, at) = (&roots.git, roots.project.path());
    let orders = OrderExport::new();
    let authored = orders.authored(git, at);

    // change 142 with its schedule, the scenario numbered as a draft left it
    let mut request = scheduled();
    request["authored-at"] = json!(authored);
    request["proposed"]["requirements"][1]["scenarios"][0]["id"] = json!("SCN-004");

    // resolved over the commit it was authored at
    let answers = resolved(&roots, &backends, std::slice::from_ref(&request)).await;
    let first = &answers[0]["resolution"];
    assert_eq!(first["base"], json!(authored), "{}", answers[0]);
    assert_eq!(first["numbered"], json!({"CON-NEW-1": "CON-005", "REQ-NEW-1": "REQ-005"}));
    assert_eq!(first["intervening"], json!([]));

    // the same request over the delivery: regrouped, with another price,
    // editing the other scenario of the permission, authored at a commit the
    // repository lacks or one unrelated to the current commit, already
    // delivered, and retiring what an untouched contract names
    let delivered = orders.delivered(git, at);
    let (refused, logged) = (permission(REFUSED), permission(LOGGED));
    let mut regrouped = request.clone();
    regrouped["work-items"].as_array_mut().expect("work items").swap(0, 1);
    let mut repriced = request.clone();
    repriced["proposed"]["contracts"][0]["content"] = json!("A JSON object with a `count`.");
    let mut competing = request.clone();
    let mut audited = refused.clone();
    audited["scenarios"][1]["then"] = json!(["the export proceeds and is audited"]);
    competing["base"]["requirements"].as_array_mut().expect("originals").push(refused.clone());
    competing["proposed"]["requirements"].as_array_mut().expect("replacements").push(audited);
    let mut unknown = request.clone();
    unknown["authored-at"] = json!("f".repeat(40));
    let mut unrelated = request.clone();
    unrelated["authored-at"] = json!(git.forged(at, None, "unrelated"));
    let landed = narrowed(&request, &["REQ-003"], &[refused], std::slice::from_ref(&logged));
    let orphaning = narrowed(&request, &["REQ-002"], std::slice::from_ref(&orders.export), &[]);
    let answers = resolved(
        &roots,
        &backends,
        &[request, regrouped, repriced, competing, unknown, unrelated, landed, orphaning],
    )
    .await;

    // resolved over the delivery: the change list stands, its additions
    // numbered above it, and the approval is new
    let moved = &answers[0]["resolution"];
    assert_eq!(moved["base"], json!(delivered), "{}", answers[0]);
    assert_ne!(moved["proposal"], first["proposal"]);
    assert_eq!(moved["numbered"], json!({"CON-NEW-1": "CON-005", "REQ-NEW-1": "REQ-006"}));
    assert_eq!(
        moved["changes"],
        json!([
            {"operation": "retire", "id": "REQ-001"},
            {"operation": "change", "id": "REQ-002"},
            {"operation": "add", "id": "REQ-006"},
            {"operation": "change", "id": "CON-003"},
            {"operation": "add", "id": "CON-005"},
        ])
    );
    assert_eq!(moved["affected"], json!(["REQ-002", "REQ-006"]));
    assert_eq!(moved["intervening"], json!(["REQ-005"]));

    // the delivery's records stand untouched, the schedule's scenario starts
    // at one, and its contract names its number
    let specification = &moved["specification"];
    let ids: Vec<&Value> = specification["requirements"]
        .as_array()
        .expect("requirements")
        .iter()
        .map(|r| &r["id"])
        .collect();
    assert_eq!(ids, ["REQ-002", "REQ-003", "REQ-005", "REQ-006"]);
    assert_eq!(specification["requirements"][1], logged);
    assert_eq!(specification["requirements"][3]["scenarios"][0]["id"], "SCN-001");
    assert_eq!(specification["decisions"], json!([orders.decision]));
    assert_eq!(specification["contracts"][1]["id"], "CON-005");
    assert_eq!(specification["contracts"][1]["requirements"], json!(["REQ-006"]));

    // regrouping the work keeps the approval, a new price does not
    assert_eq!(answers[1]["resolution"], *moved);
    let repriced = &answers[2]["resolution"];
    assert_eq!(repriced["changes"], moved["changes"]);
    assert_ne!(repriced["proposal"], moved["proposal"]);

    // an edit to another scenario of a requirement the delivery changed
    // conflicts
    let conflict = &answers[3]["refused"];
    assert_eq!(conflict["code"], "proposal-unresolved", "{}", answers[3]);
    let message = conflict["message"].as_str().expect("a message");
    assert!(message.contains(&format!("`REQ-003` at commit `{delivered}` differs")), "{message}");

    // authoring history the repository lacks, or that the current commit
    // does not descend from, asks for the request to be authored again
    for (answer, why) in [(&answers[4], "no longer holds"), (&answers[5], "does not descend from")]
    {
        let refused = &answer["refused"];
        assert_eq!(refused["code"], "revision-not-found", "{answer}");
        assert_eq!(refused["exit-code"], 2);
        let message = refused["message"].as_str().expect("a message");
        assert!(message.contains(why) && message.contains("author it again"), "{message}");
    }

    // an edit the delivery already made changes nothing
    let landed = &answers[6]["resolution"];
    assert_eq!(landed["changes"], json!([]), "{}", answers[6]);
    assert_eq!(landed["specification"]["requirements"][2], logged);

    // retiring a requirement an untouched contract names breaks the link
    let orphaned = &answers[7]["refused"];
    assert_eq!(orphaned["code"], "proposal-unresolved", "{}", answers[7]);
    assert!(
        orphaned["message"]
            .as_str()
            .expect("a message")
            .contains("`CON-003` names unknown requirement `REQ-002`"),
        "{orphaned}"
    );
}

// A request authored over a commit whose documents are compact is refused
// while that commit is current, and resolves once a later commit lays them
// out as Emery writes them: only what is current is held to the layout.
#[tokio::test]
async fn compact_authored() {
    use serde_json::json;

    let roots = Roots::new();
    let backends = roots.backends().await;
    let (git, at) = (&roots.git, roots.project.path());
    let orders = OrderExport::new();
    orders.authored(git, at);
    for name in ["spec", "design", "contracts"] {
        let path = at.join(format!("spec/{name}.json"));
        let document: Value =
            serde_json::from_slice(&fs::read(&path).expect("a document")).expect("JSON");
        fs::write(&path, document.to_string()).expect("compacting a document");
    }
    let compact = git.committed(at, "spec", "compact");
    let mut request = scheduled();
    request["authored-at"] = json!(compact);
    request["proposed"]["requirements"][1]["scenarios"][0]["id"] = json!("SCN-004");

    let answers = resolved(&roots, &backends, std::slice::from_ref(&request)).await;
    let refused = &answers[0]["refused"];
    assert_eq!(refused["code"], "spec-malformed", "{}", answers[0]);
    let message = refused["message"].as_str().expect("a message");
    assert!(message.contains(&format!("`spec/` at commit `{compact}`")), "{message}");
    assert!(message.contains("not laid out as Emery writes it"), "{message}");

    let standing = [orders.csv.clone(), orders.export.clone(), permission(REFUSED)];
    let response = std::slice::from_ref(&orders.response);
    let restored = orders.commit(git, at, &standing, response, "restore the layout");
    let answers = resolved(&roots, &backends, &[request]).await;
    assert_eq!(answers[0]["resolution"]["base"], json!(restored), "{}", answers[0]);
}

const ORDER_SPEC: &str = include_str!("../design/order-export/current/spec/spec.json");
const ORDER_DESIGN: &str = include_str!("../design/order-export/current/spec/design.json");
const ORDER_CONTRACTS: &str = include_str!("../design/order-export/current/spec/contracts.json");

// The words of each authoring run, and what the mock source extracts from them.
const RETIRE_CSV: &str = "Retire CSV export. Keep JSON export and its permission check.";
const EXTRACT_RETIRE_CSV: &str = r#"{"claims": [
    {"kind": "retire", "id": "orders.export-csv", "statement": "Retire CSV export."},
    {"kind": "requirement", "id": "orders.export-json",
     "statement": "An authorized operator can download their visible orders as JSON."},
    {"kind": "requirement", "id": "orders.export-permission",
     "statement": "Only an operator with export permission may download an order export."}]}"#;
const COUNT: &str = "Show how many orders the JSON export returned, including zero.";
const EXTRACT_COUNT: &str = r#"{"claims": [
    {"kind": "requirement", "id": "orders.export-json",
     "statement": "An authorized operator can download their visible orders as JSON and see how many were included."},
    {"kind": "criterion", "id": "orders.export-json.count",
     "criterion": "The export reports how many orders it contains, including zero."}]}"#;
// The zero count drafted before the count of two, which takes the next id.
const SCENARIOS_COUNT: &str = r#"{"requirements": [{"subject": "orders.export-json", "scenarios": [
    {"name": "Count no visible orders",
     "given": ["an operator has export permission", "no orders are visible to them"],
     "when": "the operator downloads the JSON export",
     "then": ["it contains no orders", "it reports a count of 0"]},
    {"name": "Count two visible orders",
     "given": ["an operator has export permission", "two orders are visible to them"],
     "when": "the operator downloads the JSON export",
     "then": ["it contains those two orders", "it reports a count of 2"]}]}]}"#;
const EMPTY: &str = "Say so when an export finds no orders.";
const EXTRACT_EMPTY: &str = r#"{"claims": [{"kind": "criterion", "id": "orders.export-json.empty",
    "criterion": "An export with no visible orders says that no orders were found."}]}"#;
// An addition listed before the replacement of `SCN-002`, which keeps its id.
const SCENARIOS_EMPTY: &str = r#"{"requirements": [{"subject": "orders.export-json", "scenarios": [
    {"name": "Count one visible order",
     "given": ["an operator has export permission", "one order is visible to them"],
     "when": "the operator downloads the JSON export",
     "then": ["it contains that order", "it reports a count of 1"]},
    {"replaces": {"scenario": "SCN-002", "source": "intent", "claim": "orders.export-json.empty"},
     "name": "Report an empty export",
     "given": ["an operator has export permission", "no orders are visible to them"],
     "when": "the operator downloads the JSON export",
     "then": ["it contains no orders", "it reports a count of 0", "it says that no orders were found"]}]}]}"#;
const SCHEDULE: &str = "Schedule recurring exports every day.";
const EXTRACT_SCHEDULE: &str = r#"{"claims": [{"kind": "requirement", "id": "orders.export-schedule",
    "statement": "An operator can have the order export run every day."}]}"#;
// The claim apart from both standing requirements the request leaves.
const GROUPING_ALONE: &str = r#"{"groups": [{"claims": [0], "classes": [[0]]},
    {"claims": [1], "classes": [[1]]}, {"claims": [2], "classes": [[2]]}]}"#;
// No source says whether every operator or only those who opt in get the export.
const SCENARIOS_SCHEDULE: &str = r#"{"requirements": [{"subject": "orders.export-schedule", "scenarios": [
    {"name": "Run the daily export", "given": ["an operator has export permission"],
     "when": "a day passes", "then": ["[unknown]"]}]}]}"#;
const EXTRACT_CSV_AGAIN: &str = r#"{"claims": [{"kind": "retire", "id": "orders.export-csv", "statement": "Retire CSV export."}]}"#;
const EXTRACT_PERMISSION: &str = r#"{"claims": [
    {"kind": "requirement", "id": "orders.export-permission",
     "statement": "Only an operator with export permission may download an order export."},
    {"kind": "requirement", "id": "orders.export-permission",
     "statement": "Any operator may download an order export."}]}"#;
// Both claims beside `REQ-003`, in classes of their own.
const GROUPING_PERMISSION: &str = r#"{"groups": [{"claims": [0, 1, 3], "classes": [[0, 3], [1]]},
    {"claims": [2], "classes": [[2]]}]}"#;
const EXTRACT_FRESH: &str = r#"{"claims": [{"kind": "requirement", "id": "orders.export-json",
    "statement": "An authorized operator can download their visible orders as JSON."}]}"#;
const SCENARIOS_FRESH: &str = r#"{"requirements": [{"subject": "orders.export-json", "scenarios": [
    {"name": "Download the JSON export", "given": ["an operator has export permission"],
     "when": "the operator downloads the JSON export",
     "then": ["they receive their visible orders as JSON"]}]}]}"#;

const DROP_JSON: &str = "Drop JSON export.";
const EXTRACT_DROP_JSON: &str = r#"{"claims": [
    {"kind": "retire", "id": "orders.export-json", "statement": "Drop JSON export."}]}"#;
const DECIDE: &str = "Return JSON exports as one object with an orders array.";
const EXTRACT_DECIDE: &str = r#"{"claims": [{"kind": "decision", "id": "orders.export-response",
    "decision": "Return JSON exports as one object with an orders array."}]}"#;
const DECISION_DECIDE: &str = r#"{"decisions": [{"title": "JSON export response",
    "context": "Clients read one body per export.",
    "decision": "Return a JSON object with an orders array."}]}"#;
const CSV_COUNT: &str = "Add CSV export, and count the JSON export's orders.";
const EXTRACT_CSV_COUNT: &str = r#"{"claims": [
    {"kind": "requirement", "id": "orders.export-csv",
     "statement": "An authorized operator can download their visible orders as CSV."},
    {"kind": "criterion", "id": "orders.export-json.count",
     "criterion": "The export reports how many orders it contains."}]}"#;
// The CSV claim apart from the JSON export the request adds.
const GROUPING_CSV: &str =
    r#"{"groups": [{"claims": [0], "classes": [[0]]}, {"claims": [1], "classes": [[1]]}]}"#;
const SCENARIOS_CSV_COUNT: &str = r#"{"requirements": [
    {"subject": "orders.export-json", "scenarios": [{"name": "Count two visible orders",
     "given": ["an operator has export permission", "two orders are visible to them"],
     "when": "the operator downloads the JSON export", "then": ["it reports a count of 2"]}]},
    {"subject": "orders.export-csv", "scenarios": [{"name": "Download the CSV export",
     "given": ["an operator has export permission"], "when": "the operator downloads the CSV export",
     "then": ["they receive their visible orders as CSV"]}]}]}"#;
// Withdrawals naming the additions `refine_named` refines.
const WITHDRAW_CSV: &str = "Withdraw REQ-NEW-2.";
const EXTRACT_WITHDRAW_CSV: &str = r#"{"claims": [
    {"kind": "retire", "id": "orders.export-addition", "statement": "Withdraw REQ-NEW-2."}]}"#;
const WITHDRAW_DECISION: &str = "Withdraw ADR-NEW-1.";
const EXTRACT_WITHDRAW_DECISION: &str = r#"{"claims": [
    {"kind": "retire", "id": "orders.export-body", "statement": "Withdraw ADR-NEW-1."}]}"#;
const ENCODE: &str = "Encode exports as UTF-8.";
const EXTRACT_ENCODE: &str = r#"{"claims": [{"kind": "decision", "id": "orders.export-encoding",
    "decision": "Encode exports as UTF-8."}]}"#;
const DECISION_ENCODE: &str = r#"{"decisions": [{"title": "Export encoding",
    "context": "Clients decode every export the same way.", "decision": "Encode exports as UTF-8."}]}"#;
const AUDIT: &str = "Record each refused export.";
const EXTRACT_AUDIT: &str = r#"{"claims": [{"kind": "criterion", "id": "orders.export-permission.audit",
    "criterion": "A refused export is recorded."}]}"#;
const SCENARIOS_AUDIT: &str = r#"{"requirements": [{"subject": "orders.export-permission", "scenarios": [
    {"name": "Record a refused export", "given": ["an operator does not have export permission"],
     "when": "the operator requests an order export", "then": ["the refusal is recorded"]}]}]}"#;

// One authoring run of the `intent` source over `words`, refining `change`
// where it names one.
fn authoring(words: &str, target: &str, change: Option<u64>) -> Value {
    serde_json::json!({"Author": {
        "input": {
            "sources": [{"name": "intent", "adapter": SOURCE, "content": {"value": words}}],
            "target": {"name": target, "repository": null},
        },
        "change": change,
    }})
}

// `authoring` over a request given whole rather than read from the store.
fn refining(words: &str, request: &Value) -> Value {
    let target = request["target"].as_str().expect("the request's target");
    let mut run = authoring(words, target, None);
    run["Author"]["input"]["request"] = request.clone();
    run
}

// A requirement of the order-export specification, as Git holds it.
fn order_requirement(index: usize) -> Value {
    let spec: Value = serde_json::from_str(ORDER_SPEC).expect("the order-export specification");
    spec["requirements"][index].clone()
}

// The order-export conditions of a scenario: export permission, then `condition`.
fn permitted(condition: &str) -> Value {
    serde_json::json!(["an operator has export permission", condition])
}

// Asserts the authoring `answer` is a refusal with `code` whose message holds `fragment`.
fn declined(answer: &Value, code: &str, fragment: &str) {
    assert_eq!(answer["code"], code, "{answer}");
    let message = answer["message"].as_str().unwrap_or_default();
    assert!(message.contains(fragment), "expected `{fragment}` in: {answer}");
}

// Authoring refines one request over the order-export specification:
// earlier edits stand, untouched requirements stay out of it, additions take
// placeholders, and a refusal saves nothing.
#[tokio::test]
async fn refine_order_export() {
    use serde_json::json;

    let store = changes::Changes::new();
    let roots = &store.roots;
    roots.stored(SOURCE, MOCK_SOURCE);
    let repo = roots.repo();
    fs::create_dir_all(repo.join("spec")).expect("creating `spec/`");
    fs::write(repo.join("spec/spec.json"), ORDER_SPEC).expect("writing the specification");
    fs::write(repo.join("spec/design.json"), ORDER_DESIGN).expect("writing the design");
    fs::write(repo.join("spec/contracts.json"), ORDER_CONTRACTS).expect("writing the contracts");
    let authored_at = roots.git.seal(&repo, "the order-export specification");

    // a new request withdraws CSV and keeps what the source restates
    let model = ScriptedModel::answering([EXTRACT_RETIRE_CSV]);
    let opened =
        store.author(json!([authoring(RETIRE_CSV, "target", None), {"Read": 1}]), &model).await;
    model.assert_exhausted();
    let first = json!({
        "target": "target",
        "authored-at": authored_at,
        "title": RETIRE_CSV,
        "intent": RETIRE_CSV,
        "notes": [],
        "base": {"requirements": [order_requirement(0)], "decisions": [], "contracts": []},
        "proposed": {"requirements": [], "decisions": [], "contracts": []},
        "work-items": [{"id": "item-1", "title": RETIRE_CSV, "description": RETIRE_CSV,
            "records": ["REQ-001"], "depends-on": []}],
        "citations": [
            {"record-id": "REQ-001", "source": "intent", "claim": "orders.export-csv", "path": null}],
    });
    assert_eq!(
        opened[0],
        json!({"output": {"request": first, "changes": [{"operation": "retire", "id": "REQ-001"}],
            "uncovered": []}, "saved": {"Ok": 1}}),
        "{opened}"
    );
    assert_eq!(opened[1]["Ok"]["request"], first);

    // the count extends `REQ-002` beside the withdrawal; `REQ-003` stays out
    let model = ScriptedModel::answering([EXTRACT_COUNT, SCENARIOS_COUNT]);
    let counted =
        store.author(json!([authoring(COUNT, "target", Some(1)), {"Read": 1}]), &model).await;
    model.assert_exhausted();
    assert_eq!(counted[0]["output"]["changes"], json!([{"operation": "change", "id": "REQ-002"}]));
    assert_eq!(counted[0]["saved"], json!({"Ok": 1}));
    let second = counted[1]["Ok"]["request"].clone();
    assert_eq!(counted[0]["output"]["request"], second);
    let download = order_requirement(1)["scenarios"][0].clone();
    let mut json_export = order_requirement(1);
    json_export["statement"] = json!(
        "An authorized operator can download their visible orders as JSON and see how many were included."
    );
    json_export["scenarios"] = json!([download,
        {"id": "SCN-002", "name": "Count no visible orders", "given": permitted("no orders are visible to them"),
         "when": "the operator downloads the JSON export",
         "then": ["it contains no orders", "it reports a count of 0"]},
        {"id": "SCN-003", "name": "Count two visible orders", "given": permitted("two orders are visible to them"),
         "when": "the operator downloads the JSON export",
         "then": ["it contains those two orders", "it reports a count of 2"]}]);
    assert_eq!(
        second["base"],
        json!({"requirements": [order_requirement(0), order_requirement(1)], "decisions": [],
            "contracts": []})
    );
    assert_eq!(
        second["proposed"],
        json!({"requirements": [json_export], "decisions": [], "contracts": []})
    );
    for field in ["target", "authored-at", "title", "intent", "notes"] {
        assert_eq!(second[field], first[field], "{field}");
    }
    assert_eq!(
        second["work-items"],
        json!([first["work-items"][0],
            {"id": "item-2", "title": COUNT, "description": COUNT, "records": ["REQ-002"],
             "depends-on": []}])
    );
    assert_eq!(
        second["citations"],
        json!([first["citations"][0],
            {"record-id": "REQ-002", "source": "intent", "claim": "orders.export-json", "path": null},
            {"record-id": "REQ-002", "source": "intent", "claim": "orders.export-json.count",
             "path": null}])
    );

    refine_further(&store, &first, &second, &counted[1]).await;
    refine_additions(&store).await;
    refine_stale(&store, &counted[1]).await;
}

// Refinements of the two requests `refine_order_export` saved: a revision
// beside an earlier one, each refusal, and a new target's request. `saved`
// is change 1 as the store holds it.
async fn refine_further(store: &changes::Changes, first: &Value, second: &Value, saved: &Value) {
    use serde_json::json;

    // a criterion alone revises a scenario under its id beside a new one;
    // the run's item shares `REQ-002`, and the withdrawal no item names is reported
    let mut uncovered = second.clone();
    uncovered["work-items"] = json!([second["work-items"][1]]);
    let model = ScriptedModel::answering([
        EXTRACT_EMPTY,
        SCENARIOS_EMPTY,
        EXTRACT_SCHEDULE,
        GROUPING_ALONE,
        SCENARIOS_SCHEDULE,
        EXTRACT_CSV_AGAIN,
        GROUPING_ALONE,
        EXTRACT_PERMISSION,
        GROUPING_PERMISSION,
        EXTRACT_FRESH,
        SCENARIOS_FRESH,
    ]);
    let mut unknown = first.clone();
    unknown["work-items"][0]["records"] = json!(["REQ-009"]);
    let refined = store
        .author(
            json!([
                refining(EMPTY, &uncovered),
                authoring(SCHEDULE, "target", Some(1)),
                authoring("Retire CSV export.", "target", Some(1)),
                authoring("Only operators with permission may export; any operator may export.", "target", Some(1)),
                refining("Count exports.", &unknown),
                authoring("Export orders as JSON.", "fresh", None),
                {"Read": 1},
            ]),
            &model,
        )
        .await;
    model.assert_exhausted();
    let revised = &refined[0]["output"];
    assert_eq!(refined[0]["saved"], json!({"Ok": 2}));
    assert_eq!(revised["changes"], json!([{"operation": "change", "id": "REQ-002"}]));
    assert_eq!(revised["uncovered"], json!([{"operation": "retire", "id": "REQ-001"}]));
    let request = &revised["request"];
    assert_eq!(request["base"], second["base"]);
    let mut scenarios = second["proposed"]["requirements"][0]["scenarios"].clone();
    scenarios[1] = json!({"id": "SCN-002", "name": "Report an empty export",
        "given": permitted("no orders are visible to them"), "when": "the operator downloads the JSON export",
        "then": ["it contains no orders", "it reports a count of 0", "it says that no orders were found"]});
    scenarios.as_array_mut().expect("scenarios").push(json!({"id": "SCN-004",
        "name": "Count one visible order", "given": permitted("one order is visible to them"),
        "when": "the operator downloads the JSON export",
        "then": ["it contains that order", "it reports a count of 1"]}));
    let revision = &request["proposed"]["requirements"][0];
    assert_eq!(revision["scenarios"], scenarios);
    for field in ["id", "subject", "statement"] {
        assert_eq!(revision[field], second["proposed"]["requirements"][0][field], "{field}");
    }
    assert_eq!(
        request["work-items"],
        json!([second["work-items"][1],
            {"id": "item-3", "title": EMPTY, "description": EMPTY, "records": ["REQ-002"],
             "depends-on": []}])
    );
    assert_eq!(
        request["citations"][3],
        json!({"record-id": "REQ-002", "source": "intent", "claim": "orders.export-json.empty",
            "path": null})
    );

    // scheduling is a new requirement, under a placeholder, with no evidenced
    // outcome, so the author is asked rather than an outcome invented
    declined(
        &refined[1],
        "proposal-unresolved",
        "`orders.export-schedule` (REQ-NEW-1): scenario `SCN-001` states no outcome a source evidences",
    );
    // the request already withdraws CSV
    declined(
        &refined[2],
        "retire-unmatched",
        "`orders.export-csv` from `intent` withdraws a behaviour no requirement of the current specification states",
    );
    declined(
        &refined[3],
        "proposal-unresolved",
        "`orders.export-permission` (REQ-003) is in conflict between sources tied at the top rank",
    );
    declined(
        &refined[4],
        "bad_request",
        "the request to refine is invalid: work item `item-1` names `REQ-009`, which the request does not hold",
    );

    // a new target's request holds additions alone
    let fresh = &refined[5]["output"]["request"];
    assert_eq!(refined[5]["saved"], json!({"Ok": 3}));
    let repo = store.roots.project.path().join(".emery/vcs/repos/fresh");
    assert_eq!(fresh["authored-at"], store.roots.git.head(&repo));
    assert_eq!(fresh["base"], json!({"requirements": [], "decisions": [], "contracts": []}));
    let mut addition = order_requirement(1);
    addition["id"] = json!("REQ-NEW-1");
    assert_eq!(
        fresh["proposed"],
        json!({"requirements": [addition], "decisions": [], "contracts": []})
    );

    // no refusal touched change 1
    assert_eq!(refined[6], *saved);
}

// Refinements of change 3, the new target's request, whose records are all
// additions: placeholders kept, shared and allocated above the request's
// own, a decision added, and edits leaving the request.
async fn refine_additions(store: &changes::Changes) {
    use serde_json::json;

    let model = ScriptedModel::answering([
        EXTRACT_DROP_JSON,
        EXTRACT_DECIDE,
        DECISION_DECIDE,
        EXTRACT_CSV_COUNT,
        GROUPING_CSV,
        SCENARIOS_CSV_COUNT,
        EXTRACT_CSV_AGAIN,
    ]);
    let before = store.author(json!([{"Read": 3}]), &ScriptedModel::default()).await;
    let fresh = &before[0]["Ok"]["request"];
    let runs = store
        .author(
            json!([
                authoring(DROP_JSON, "fresh", Some(3)),
                {"Read": 3},
                authoring(DECIDE, "fresh", Some(3)),
                authoring(CSV_COUNT, "fresh", Some(3)),
                authoring("Retire CSV export.", "fresh", Some(3)),
                {"Read": 3},
            ]),
            &model,
        )
        .await;
    model.assert_exhausted();

    // undoing the request's one edit is refused, leaving it as stored
    declined(&runs[0], "bad_request", "the sources undo every edit the request holds");
    assert_eq!(runs[1], before[0]);

    // a decision takes the first decision placeholder
    let decided = &runs[2]["output"];
    assert_eq!(decided["changes"], json!([{"operation": "add", "id": "ADR-NEW-1"}]));
    let decision = json!({"id": "ADR-NEW-1", "title": "JSON export response",
        "context": "Clients read one body per export.",
        "decision": "Return a JSON object with an orders array.", "consequences": []});
    assert_eq!(decided["request"]["proposed"]["decisions"], json!([decision]));

    // a requirement takes the placeholder above the request's, and a
    // criterion revises the earlier addition under its own placeholder
    let counted = &runs[3]["output"];
    assert_eq!(
        counted["changes"],
        json!([{"operation": "change", "id": "REQ-NEW-1"}, {"operation": "add", "id": "REQ-NEW-2"}])
    );
    let requirements = &counted["request"]["proposed"]["requirements"];
    assert_eq!(requirements[0]["id"], "REQ-NEW-1");
    assert_eq!(requirements[0]["scenarios"][1]["id"], "SCN-002");
    assert_eq!(requirements[1]["id"], "REQ-NEW-2");
    assert_eq!(requirements[1]["scenarios"][0]["id"], "SCN-001");
    assert_eq!(counted["request"]["work-items"][2]["records"], json!(["REQ-NEW-1", "REQ-NEW-2"]));

    // withdrawing the CSV addition drops it, its citations and its place in
    // the work items; the JSON addition and the decision stand
    let retired = &runs[4]["output"];
    assert_eq!(runs[4]["saved"], json!({"Ok": 3}), "{}", runs[4]);
    assert_eq!(retired["changes"], json!([{"operation": "retire", "id": "REQ-NEW-2"}]));
    let request = &runs[5]["Ok"]["request"];
    assert_eq!(*request, retired["request"]);
    assert_eq!(request["base"], json!({"requirements": [], "decisions": [], "contracts": []}));
    assert_eq!(
        request["proposed"],
        json!({"requirements": [requirements[0]], "decisions": [decision], "contracts": []})
    );
    for field in ["authored-at", "title", "intent"] {
        assert_eq!(request[field], fresh[field], "{field}");
    }
    let item = |id: &str, words: &str, records: Value| {
        json!({"id": id, "title": words, "description": words, "records": records,
            "depends-on": []})
    };
    assert_eq!(
        request["work-items"],
        json!([
            fresh["work-items"][0],
            item("item-2", DECIDE, json!(["ADR-NEW-1"])),
            item("item-3", CSV_COUNT, json!(["REQ-NEW-1"]))
        ])
    );
    let cited = |record: &str, claim: &str| json!({"record-id": record, "source": "intent", "claim": claim, "path": null});
    assert_eq!(
        request["citations"],
        json!([
            cited("REQ-NEW-1", "orders.export-json"),
            cited("ADR-NEW-1", "orders.export-response"),
            cited("REQ-NEW-1", "orders.export-json.count")
        ])
    );

    // the run's item takes the first free number when the next would overflow
    let mut highest = request.clone();
    highest["work-items"][0]["id"] = json!("item-18446744073709551615");
    let model = ScriptedModel::answering([EXTRACT_ENCODE, DECISION_ENCODE]);
    let encoded = store.author(json!([refining(ENCODE, &highest)]), &model).await;
    model.assert_exhausted();
    assert_eq!(encoded[0]["saved"], json!({"Ok": 4}), "{}", encoded[0]);
    let items = &encoded[0]["output"]["request"]["work-items"];
    assert_eq!(items[3], item("item-1", ENCODE, json!(["ADR-NEW-2"])));

    refine_named(store, &counted["request"]).await;
    refine_unnamed(store, &counted["request"]).await;
}

// `request`, holding `REQ-NEW-1`, `REQ-NEW-2` and `ADR-NEW-1`, refined by
// withdrawals naming a placeholder under a claim id no subject shares: each
// withdraws its addition with no grouping turn.
async fn refine_named(store: &changes::Changes, request: &Value) {
    use serde_json::json;

    let model = ScriptedModel::answering([EXTRACT_WITHDRAW_CSV, EXTRACT_WITHDRAW_DECISION]);
    let named = store
        .author(
            json!([refining(WITHDRAW_CSV, request), refining(WITHDRAW_DECISION, request)]),
            &model,
        )
        .await;
    model.assert_exhausted();
    let requirements = &request["proposed"]["requirements"];
    let retired = &named[0]["output"];
    assert_eq!(retired["changes"], json!([{"operation": "retire", "id": "REQ-NEW-2"}]));
    assert_eq!(retired["request"]["proposed"]["requirements"], json!([requirements[0]]));
    let withdrawn = &named[1]["output"];
    assert_eq!(withdrawn["changes"], json!([{"operation": "retire", "id": "ADR-NEW-1"}]));
    assert_eq!(withdrawn["request"]["proposed"]["decisions"], json!([]));
    assert_eq!(withdrawn["request"]["proposed"]["requirements"], *requirements);
}

// `request`, its one work item naming only the CSV addition, refined to
// withdraw that addition, which would leave its other edits unnamed.
async fn refine_unnamed(store: &changes::Changes, request: &Value) {
    use serde_json::json;

    let mut uncovered = request.clone();
    uncovered["work-items"] = json!([{"id": "item-1", "title": CSV_COUNT, "description": CSV_COUNT,
        "records": ["REQ-NEW-2"], "depends-on": []}]);
    let mut run = authoring("Retire CSV export.", "fresh", None);
    run["Author"]["input"]["request"] = uncovered;
    let model = ScriptedModel::answering([EXTRACT_CSV_AGAIN]);
    let orphaned = store.author(json!([run]), &model).await;
    model.assert_exhausted();
    declined(
        &orphaned[0],
        "bad_request",
        "the sources leave no work item naming `ADR-NEW-1`, `REQ-NEW-1`, so nothing was saved",
    );
}

// Change 1 refined after Git changes a record it does not hold, then after
// Git rewords an original it holds, then the storage every run left.
// `saved` is change 1 as the store holds it.
async fn refine_stale(store: &changes::Changes, saved: &Value) {
    use serde_json::json;

    let roots = &store.roots;
    let repo = roots.repo();
    let mut spec: Value = serde_json::from_str(ORDER_SPEC).expect("the order-export specification");

    // a newly affected original is read as Git holds it now; `authored-at` stays
    let permission = "Only an operator with export permission may download any order export.";
    spec["requirements"][2]["statement"] = json!(permission);
    fs::write(repo.join("spec/spec.json"), laid_out(&spec)).expect("rewording `REQ-003`");
    roots.git.committed(&repo, "spec/spec.json", "reword REQ-003");
    let model = ScriptedModel::answering([EXTRACT_AUDIT, SCENARIOS_AUDIT]);
    let audited =
        store.author(json!([authoring(AUDIT, "target", Some(1)), {"Read": 1}]), &model).await;
    model.assert_exhausted();
    let request = &audited[1]["Ok"]["request"];
    assert_eq!(audited[0]["output"]["request"], *request);
    assert_eq!(request["authored-at"], saved["Ok"]["request"]["authored-at"]);
    let original = &request["base"]["requirements"][2];
    assert_eq!(original["id"], "REQ-003");
    assert_eq!(original["statement"], permission);
    assert_eq!(request["proposed"]["requirements"][1]["statement"], permission);
    let saved = &audited[1];

    // an `authored-at` the repository no longer holds, or the current
    // commit does not descend from, cannot be refined
    let elsewhere = roots.git.forged(&repo, None, "elsewhere");
    let idle = ScriptedModel::default();
    for (authored, why) in
        [("0".repeat(40), "no longer holds"), (elsewhere, "does not descend from")]
    {
        let mut moved = saved["Ok"]["request"].clone();
        moved["authored-at"] = json!(authored);
        let unreachable = store.author(json!([refining(COUNT, &moved)]), &idle).await;
        declined(&unreachable[0], "revision-not-found", why);
        declined(&unreachable[0], "revision-not-found", "abandon the request and author it again");
    }
    idle.assert_exhausted();

    // an original Git has since changed is stale
    spec["requirements"][1]["statement"] = json!("An operator can download orders as JSON.");
    fs::write(repo.join("spec/spec.json"), laid_out(&spec)).expect("rewording `REQ-002`");
    roots.git.committed(&repo, "spec/spec.json", "reword REQ-002");
    let idle = ScriptedModel::default();
    let stale =
        store.author(json!([authoring(COUNT, "target", Some(1)), {"Read": 1}]), &idle).await;
    idle.assert_exhausted();
    declined(
        &stale[0],
        "proposal-unresolved",
        "`REQ-002` changed in Git since the request was reconciled",
    );
    assert_eq!(stale[1], *saved);

    // authoring never writes the staging slot
    let mut stack = vec![roots.project.path().join(".emery/storage")];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("reading storage") {
            let path = entry.expect("a storage entry").path();
            assert!(!path.to_string_lossy().contains("staged"), "{}", path.display());
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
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
        .run(backends, <production::Hooks as omnia::Wiring<Bundle>>::link)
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
