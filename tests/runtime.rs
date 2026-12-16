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
use omnia::{CompileOptions, Digest, ExitStatus};
use omnia_test::host::{Backends, Deployment, Run, Scratch, ScriptedModel, scratch};
use omnia_wasi_blobstore::BlobStoreClient as _;
use omnia_wasi_otel::WasiOtel;
use serde_json::Value;
use test_programs::RUNTIME_SPEC;

#[path = "support/real.rs"]
mod real;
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
    {"given": ["the greeting surface is bound"], "when": "`/greeting` is requested",
     "then": "the response is `hello`"}]}]}"#;
// The new target's build of the greeting: the index and the requirement's
// file through `write_files`, then a verification of its one scenario.
const WRITE_GREETING: &str = r##"{"files": [
    {"path": "build/index.md", "content": "# Index\n\n- REQ-001\n"},
    {"path": "build/REQ-001.md", "content": "# REQ-001\n\nWHEN `/greeting` is requested THEN the response is `hello`\n"}]}"##;
const REPORT_GREETING: &str =
    r#"{"covered": ["REQ-001"], "written": ["build/index.md", "build/REQ-001.md"]}"#;
const VERDICT_GREETING: &str = r#"{"checks": [{"name": "greeting answers", "obligation": "REQ-001",
    "scenario": 1, "command": "grep -q hello build/REQ-001.md", "status": "passed", "output": ""}]}"#;
// The welcome a proposal adds over the greeting pair, built on first use:
// its file, then a verification of its scenario and of the kept greeting.
const WRITE_WELCOME: &str = r##"{"files": [
    {"path": "build/REQ-002.md", "content": "# REQ-002\n\nWHEN `/welcome` is requested THEN the response is `welcome`\n"}]}"##;
const REPORT_WELCOME: &str =
    r#"{"covered": ["REQ-002", "REQ-001"], "written": ["build/REQ-002.md"]}"#;
const VERDICT_WELCOME: &str = r#"{"checks": [
    {"name": "welcome answers", "obligation": "REQ-002", "scenario": 1,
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
    {"given": [], "when": "it is requested", "then": "it answers"}]}]}"#;
const REPORT_REWORD: &str = r#"{"covered": ["REQ-001"], "written": []}"#;
const VERDICT_REWORD: &str = r#"{"checks": [{"name": "greeting answers", "obligation": "REQ-001",
    "scenario": 1, "command": "test -f spec/spec.json", "status": "passed", "output": ""}]}"#;
// A token spelled as a symbolic link's target: the text a commit stores of the link.
const TOKEN: &str = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

// A two-stem proposal: a greeting and a farewell, grouped apart and drafted
// in one chunk.
const EXTRACT_PAIR: &str = r#"{"claims": [
    {"kind": "requirement", "id": "greeting.behaviour", "path": "docs/greeting.md#L3",
     "statement": "GET /greeting returns the static string 'hello'."},
    {"kind": "requirement", "id": "farewell.behaviour", "path": "docs/greeting.md#L7",
     "statement": "GET /farewell returns the static string 'bye'."}]}"#;
const GROUPING_PAIR: &str =
    r#"{"groups": [{"claims": [0], "classes": [[0]]}, {"claims": [1], "classes": [[1]]}]}"#;
const SCENARIOS_PAIR: &str = r#"{"requirements": [
    {"subject": "greeting.behaviour", "scenarios": [{"given": ["the greeting surface is bound"],
     "when": "`/greeting` is requested", "then": "the response is `hello`"}]},
    {"subject": "farewell.behaviour", "scenarios": [{"given": ["the farewell surface is bound"],
     "when": "`/farewell` is requested", "then": "the response is `bye`"}]}]}"#;
// A proposal over a pair holding the greeting: one new requirement, under a
// stem no standing requirement holds, so the grouping is put.
const EXTRACT_WELCOME: &str = r#"{"claims": [{"kind": "requirement", "id": "welcome.behaviour",
    "statement": "GET /welcome returns the static string 'welcome'."}]}"#;
const GROUPING_WELCOME: &str =
    r#"{"groups": [{"claims": [0], "classes": [[0]]}, {"claims": [1], "classes": [[1]]}]}"#;
const SCENARIOS_WELCOME: &str = r#"{"requirements": [{"subject": "welcome.behaviour", "scenarios": [
    {"when": "`/welcome` is requested", "then": "the response is `welcome`"}]}]}"#;
const PAIR_DESIGN: &str = "{\n  \"emery\": 11,\n  \"decisions\": []\n}\n";

// A grammar 11 specification holding a greeting-shaped requirement per
// `(number, subject)`.
fn pair_spec(requirements: &[(u32, &str)]) -> String {
    let requirements: Vec<Value> = requirements
        .iter()
        .map(|(number, subject)| {
            serde_json::json!({
                "id": format!("REQ-{number:03}"),
                "subject": subject,
                "statement": format!("GET /{subject} returns a static string."),
                "scenarios": [{"given": [], "when": "it is requested", "then": "it answers"}],
            })
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&serde_json::json!({
        "emery": 11,
        "requirements": requirements,
    }))
    .expect("JSON");
    text.push('\n');
    text
}

impl Git {
    // Commits `path` alone under `message`, as an operator working on the
    // branch would, and returns the commit; `.emery/` is never swept in.
    fn committed(&self, at: &Path, path: &str, message: &str) -> String {
        self.run(at, &["add", path]);
        self.run(at, &["commit", "--quiet", "--message", message]);
        self.run(at, &["rev-parse", "HEAD"])
    }

    // `branch` moved onto a commit rewriting `path` to `content` over it, as
    // an operator who checked the branch out, edited a document, and
    // committed would leave it; returns that commit.
    fn edited(&self, at: &Path, branch: &str, path: &str, content: &str) -> String {
        let work = self.root.path().join("edit");
        let work_path = work.to_str().expect("scratch path is UTF-8");
        self.run(at, &["worktree", "add", "--quiet", "--detach", work_path, branch]);
        fs::write(work.join(path), content).expect("editing the document");
        let commit = self.seal(&work, "hand edit");
        self.run(at, &["branch", "--force", branch, &commit]);
        self.run(at, &["worktree", "remove", "--force", work_path]);
        commit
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

    // The revision id the `Revision <id>` commit at `commit` sealed.
    fn revision_at(&self, at: &Path, commit: &str) -> String {
        let subject = self.subject(at, commit);
        subject
            .strip_prefix("Revision ")
            .unwrap_or_else(|| panic!("`{commit}` seals no revision: {subject}"))
            .to_owned()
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

    // The created repository holding `fixture`'s grammar 10 revision, as a
    // seal left it: its root commit under the revision's message, with the
    // result branch on it. Returns the revision and that commit.
    fn sealed(&self, fixture: &str) -> (String, String) {
        let repo = self.repo();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/runtime").join(fixture);
        let mut bodies = Vec::new();
        for name in ["spec.json", "design.json", "plan.json"] {
            let body = fs::read(fixtures.join(name)).expect("the sealed fixture");
            let path = repo.join("spec").join(name);
            fs::create_dir_all(path.parent().expect("a parent")).expect("creating `spec/`");
            fs::write(path, &body).expect("writing the document");
            bodies.push(body);
        }
        let revision = revision_id(&bodies);
        let commit = self.git.seal(&repo, &format!("Revision {revision}\n\nRevision: {revision}"));
        self.git.run(&repo, &["branch", BRANCH, &commit]);
        (revision, commit)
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

// The proposal id a `specify` run reports on its first line.
fn proposal_of(run: &Run) -> String {
    run.stdout
        .strip_prefix("proposal ")
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no proposal line: {}", run.stdout))
        .to_owned()
}

// The id of a grammar 10 revision of `bodies`, as the engine derives it.
fn revision_id(bodies: &[Vec<u8>]) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    for body in bodies {
        hasher.update((body.len() as u64).to_be_bytes());
        hasher.update(body);
    }
    hex::encode(hasher.finalize())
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

// The build script over the greeting pair: the welcome written, then a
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

// The one-slice grammar 10 journey: both mocks stored, and the greeting
// revision sealed as the root commit of the repository the engine keeps for
// the target. Returns the roots, the backends, and that commit.
async fn specified() -> (Roots, Bundle, String) {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let (_, base) = roots.sealed("greeting");
    (roots, backends, base)
}

// A new target with the greeting proposal staged for it: both mocks stored,
// the source's turns spent, and its repository started with an empty pair.
// Returns the proposal.
async fn staged() -> (Roots, Bundle, String) {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let model = specifying();
    let run = roots.run(&["specify", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let proposal = proposal_of(&run);
    (roots, backends, proposal)
}

// The repository the engine keeps for the target holding the greeting pair
// at its root commit, with no result branch: a target on first use.
async fn paired() -> (Roots, Bundle, String) {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let repo = roots.repo();
    fs::create_dir_all(repo.join("spec")).expect("creating `spec/`");
    fs::write(repo.join("spec/spec.json"), pair_spec(&[(1, "greeting.behaviour")]))
        .expect("writing the specification");
    fs::write(repo.join("spec/design.json"), PAIR_DESIGN).expect("writing the design");
    let base = roots.git.seal(&repo, "the pair");
    (roots, backends, base)
}

// The greeting pair on first use with the welcome proposed over it.
// Returns the roots, the backends, the base, and the proposal.
async fn welcomed() -> (Roots, Bundle, String, String) {
    let (roots, backends, base) = paired().await;
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let run = roots.run(&["specify", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let proposal = proposal_of(&run);
    (roots, backends, base, proposal)
}

// The greeting pair published as the result: the branch over the root,
// holding a build of it the operator verified and moved the branch onto.
// Returns the roots, the backends, the root, and the branch's tip.
async fn published() -> (Roots, Bundle, String, String) {
    let (roots, backends, root) = paired().await;
    let repo = roots.repo();
    fs::create_dir_all(repo.join("build")).expect("creating `build/`");
    fs::write(repo.join("build/REQ-001.md"), "# REQ-001\n").expect("writing the build");
    let tip = roots.git.committed(&repo, "build/REQ-001.md", "the greeting, verified");
    roots.git.run(&repo, &["branch", BRANCH, &tip]);
    roots.git.run(&repo, &["reset", "--quiet", "--hard", &root]);
    (roots, backends, root, tip)
}

// The first commit `specify` gave the target's repository: the repository's
// one commit, under its message, holding the empty pair and nothing else.
fn first_commit(roots: &Roots) -> String {
    let repo = roots.repo();
    assert_eq!(roots.git.run(&repo, &["rev-list", "--all", "--count"]), "1", "one commit");
    let first = roots.git.head(&repo);
    assert_eq!(roots.git.subject(&repo, &first), "Start target target");
    assert_eq!(
        roots.git.run(&repo, &["ls-tree", "-r", "--name-only", &first]),
        "spec/design.json\nspec/spec.json",
        "the first commit holds the pair alone"
    );
    for (name, records) in [("spec", "requirements"), ("design", "decisions")] {
        let shown = roots.git.run(&repo, &["show", &format!("{first}:spec/{name}.json")]);
        let document: Value = serde_json::from_str(&shown).expect("a document");
        assert_eq!(document, serde_json::json!({"emery": 11, records: []}), "{shown}");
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
// read, and the run proceeds through every turn to a proposal staged for the
// new target, which `show amendment` reads. The target's repository is
// started with one commit of an empty pair, which `show spec` reads.
#[tokio::test]
async fn specify_stored() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.targeted();
    let backends = roots.backends().await;
    let model = specifying();

    let run = emery(roots.deployment(&["specify", SOURCE]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let proposal = proposal_of(&run);
    let first = first_commit(&roots);
    assert_eq!(
        run.stdout,
        format!(
            "proposal {proposal} staged for target target\n  base {} ({BRANCH} not created \
             yet)\n  1 change: add REQ-001\n  ready to build with `emery build`; review it \
             with `emery show amendment`\n",
            &first[..8]
        )
    );
    assert_eq!(roots.stored_files(), [stored_name(SOURCE)], "the store is read, never written");

    let shown = roots.run_idle(&["show", "amendment"], &backends).await;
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
        assert_ok(&roots.run(&["specify", SOURCE, "--config"], &backends, &model).await);
        model.assert_exhausted();
    }

    first_commit(&roots);
    assert_eq!(roots.git.branches(&repo), ["main"], "no result branch is created");
    assert_eq!(roots.git.run(&repo, &["status", "--porcelain"]), "", "nothing is left pending");
}

// --- the specification in the repository ---

// A repository Emery keeps whose first commit would not hold the empty pair
// alone is not started: an ignore rule leaving one document out, a file
// standing beside the pair, and a document already standing there with
// other bytes, which is never overwritten, each refuse the run naming the
// path, with no commit made. Once the operator clears it, the next run
// starts it.
#[tokio::test]
async fn new_target_unclean() {
    for (blocker, named) in [
        ("info/exclude", "`spec/design.json` is left out"),
        ("notes.txt", "`notes.txt` stands beside the pair"),
        ("spec/design.json", "`spec/design.json` holds other bytes than the empty pair"),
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
            roots.run_idle(&["--format", "json", "specify", SOURCE, "--config"], &backends).await;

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
        assert_ok(&roots.run(&["specify", SOURCE, "--config"], &backends, &model).await);
        model.assert_exhausted();
        first_commit(&roots);
    }
}

// Git can spell a new repository's initial branch as the result branch
// (`init.defaultBranch`), so the first commit makes `emery/<target>`. That
// branch is no build's: `specify` and `build` refuse it, naming the branch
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
        [vec!["--format", "json", "specify", SOURCE, "--config"], vec!["--format", "json", "build"]]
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
    let run = roots.run(&["specify", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert!(run.stdout.contains(&format!("({BRANCH} not created yet)")), "{}", run.stdout);
    assert_eq!(roots.git.branches(&repo), ["main"]);
}

// A proposal stands staged for its target: `show spec` reads the repository
// alone, the empty pair its first commit holds, a second `specify` replaces
// the proposal, and no further commit is made.
#[tokio::test]
async fn specify_staged() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let repo = roots.repo();

    let model = specifying();
    let run = roots.run(&["specify", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let first = proposal_of(&run);

    // what is current is read from the repository alone
    let run = roots.run_idle(&["show", "spec"], &backends).await;
    assert_ok(&run);
    assert!(!run.stdout.contains("greeting.behaviour"), "{}", run.stdout);

    // a second run replaces the proposal
    let model = ScriptedModel::answering([EXTRACT_PAIR, GROUPING_PAIR, SCENARIOS_PAIR]);
    let run = roots.run(&["specify", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let second = proposal_of(&run);
    assert_ne!(second, first, "two requirements propose another pair");
    let shown = roots.run_idle(&["show", "amendment"], &backends).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains("farewell.behaviour"), "{}", shown.stdout);
    first_commit(&roots);
    assert_eq!(roots.git.branches(&repo), ["main"], "no result branch is created");
}

// A run that resolves no target is refused before anything loads or is
// staged, and the hint names the table.
#[tokio::test]
async fn specify_target_required() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;

    let run = roots.run_idle(&["--format", "json", "specify", SOURCE], &backends).await;

    let envelope = refused(&run, 1, "build-target-required");
    assert_message(
        &envelope,
        "the specification has no repository to live in: `emery specify` needs a `[target]` \
         table naming one",
    );
    assert_hint(&envelope, "add a `[target]` table");
}

// A pair on the project checkout, read on first use, is proposed over with
// what no claim touches carried through byte for byte. A new requirement
// takes an id above every id the history reachable from the base held,
// through every parent: here one a side line held and the merge dropped.
// Nothing is committed, and the working copies the history was read in are
// gone.
#[tokio::test]
async fn propose_over_pair() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let project = roots.project.path();
    roots.project.write(".gitignore", ".emery/\n");
    roots.project.write("spec/spec.json", pair_spec(&[(1, "greeting.behaviour")]));
    roots.project.write("spec/design.json", PAIR_DESIGN);
    let root = roots.git.seal(project, "the pair");

    // a side line that held REQ-005, merged with the main line's tree kept
    roots.git.run(project, &["switch", "--quiet", "--create", "side"]);
    roots.project.write(
        "spec/spec.json",
        pair_spec(&[(1, "greeting.behaviour"), (5, "farewell.behaviour")]),
    );
    roots.git.seal(project, "a farewell, later dropped");
    roots.git.run(project, &["switch", "--quiet", "main"]);
    roots.project.write("notes.md", "notes\n");
    roots.git.seal(project, "notes");
    roots.git.run(project, &["merge", "--quiet", "--strategy", "ours", "--no-edit", "side"]);
    let head = roots.git.head(project);
    assert_ne!(head, root);

    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let run =
        roots.run(&["--format", "json", "specify", SOURCE, "--config"], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let summary: Value = serde_json::from_str(&run.stdout).expect("proposal summary");
    assert_eq!(summary["base"], head, "{summary}");
    assert!(summary["result"].is_null(), "no result branch yet: {summary}");
    assert_eq!(summary["changes"], serde_json::json!([{"operation": "add", "id": "REQ-006"}]));
    let proposal = summary["proposal"].as_str().expect("staged proposal");
    let bytes = staged_document(&backends, proposal, "spec.json").await;
    let staged: Value = serde_json::from_slice(&bytes).unwrap();
    let base: Value = serde_json::from_str(&pair_spec(&[(1, "greeting.behaviour")])).expect("JSON");
    assert_eq!(staged["requirements"][0], base["requirements"][0], "the current greeting stands");
    assert_eq!(staged["requirements"][1]["id"], "REQ-006", "{staged}");
    assert_eq!(staged["requirements"][1]["subject"], "welcome.behaviour");
    assert_eq!(roots.git.head(project), head, "nothing is committed");
    assert_eq!(roots.git.branches(project), ["main", "side"], "no branch is created");
    assert!(!project.join(".emery/vcs/history").exists(), "the history's copy is removed");
}

// Two runs of `specify` for one target over one storage: the earlier run
// claims the target and is held reading its history while a later run
// claims it and finds nothing to change. Released, the earlier run drafts a
// change and is refused as superseded, so nothing is eligible, as the later
// run said.
#[tokio::test]
async fn specify_overlapping() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.targeted();
    let repo = roots.repo();
    fs::create_dir_all(repo.join("spec")).expect("creating `spec/`");
    fs::write(repo.join("spec/spec.json"), pair_spec(&[(1, "greeting.behaviour")]))
        .expect("writing the specification");
    fs::write(repo.join("spec/design.json"), PAIR_DESIGN).expect("writing the design");
    roots.git.seal(&repo, "the pair");

    // hold the first history read after the claim; the wrapper lives on the
    // read-only git mount and signals through the writable project mount
    let held = roots.project.path().join(".emery/history-held");
    let release = roots.project.path().join(".emery/history-release");
    let wrapper = roots.git.root.path().join("gated-git");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\ncase \"$*\" in *'~64'*) if mkdir '{held}' 2>/dev/null; then \
             n=0; while [ ! -e '{release}' ] && [ $n -lt 1200 ]; do sleep 0.05; n=$((n+1)); done; \
             fi;; esac\nexec '{git}' \"$@\"\n",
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
    let later = ScriptedModel::answering([r#"{"claims": []}"#]);
    let args = ["--format", "json", "specify", SOURCE, "--config"];
    let (earlier_run, later_run) = tokio::join!(roots.run(&args, &backends, &earlier), async {
        for _ in 0..600 {
            if held.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(held.exists(), "the earlier run reached its history read");
        let run = roots.run(&args, &backends, &later).await;
        fs::write(&release, "").expect("releasing the earlier run");
        run
    });

    assert_ok(&later_run);
    let summary: Value = serde_json::from_str(&later_run.stdout).expect("the later summary");
    assert!(summary["proposal"].is_null(), "the later run stages nothing: {summary}");
    later.assert_exhausted();
    let envelope = refused(&earlier_run, 5, "proposal-superseded");
    assert_message(
        &envelope,
        "run 1 of `emery specify` for target `target` was superseded by run 2",
    );
    earlier.assert_exhausted();

    let review = roots.run_idle(&["--format", "json", "show", "amendment"], &backends).await;
    let envelope = refused(&review, 2, "nothing-staged");
    assert_message(&envelope, "run 2 of `emery specify` found that its sources change nothing");
}

// A proposal is reviewed against the commit it was drafted over. Moving the
// result branch onto another pair changes nothing the review lists; once
// that commit is pruned from the repository, the review is refused naming
// it, and never compared with the branch's tip instead.
#[tokio::test]
async fn amendment_pinned_base() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let project = roots.project.path();
    let pair = |requirements: &[(u32, &str)]| {
        roots.project.write(".gitignore", ".emery/\n");
        roots.project.write("spec/spec.json", pair_spec(requirements));
        roots.project.write("spec/design.json", PAIR_DESIGN);
    };
    pair(&[(1, "greeting.behaviour")]);
    let base = roots.git.seal(project, "the pair");

    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let run =
        roots.run(&["--format", "json", "specify", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let summary: Value = serde_json::from_str(&run.stdout).expect("proposal summary");
    assert_eq!(summary["changes"], serde_json::json!([{"operation": "add", "id": "REQ-002"}]));
    let proposal = summary["proposal"].as_str().expect("staged proposal").to_owned();

    // the result branch moves onto a pair that also states a farewell
    pair(&[(1, "greeting.behaviour"), (3, "farewell.behaviour")]);
    let moved = roots.git.seal(project, "a farewell");
    roots.git.run(project, &["branch", BRANCH, &moved]);
    let review = roots.run_idle(&["--format", "json", "show", "amendment"], &backends).await;
    assert_ok(&review);
    let document = &serde_json::from_str::<Value>(&review.stdout).expect("review")["document"];
    assert_eq!(document["base"]["commit"], base, "{document}");
    assert_eq!(
        document["changes"],
        serde_json::json!([
            {"operation": "add", "id": "REQ-002", "new": document["spec"]["requirements"][1]}
        ]),
        "compared with the base commit, not with the farewell the branch now holds"
    );

    // the base commit is rewritten away and pruned
    roots.git.run(project, &["switch", "--quiet", "--orphan", "rewritten"]);
    roots.checkout_targeted();
    pair(&[(1, "greeting.behaviour"), (3, "farewell.behaviour")]);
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

    let run = roots.run_idle(&["--format", "json", "show", "amendment"], &backends).await;
    let envelope = refused(&run, 2, "revision-not-found");
    assert_message(
        &envelope,
        &format!("proposal `{proposal}` was drafted over commit `{base}`, which cannot be read"),
    );
    assert_hint(&envelope, "run `emery specify` again");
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
        [vec!["--format", "json", "build"], vec!["--format", "json", "specify", SOURCE, "--config"]]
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
    let run = roots.run_idle(&["--format", "json", "build"], &fresh).await;
    refused(&run, 1, "checkout-ahead");

    // the operator selects the checkout's commit, conditionally on the tip:
    // the target is current again, with nothing staged for it
    roots.git.run(&repo, &["update-ref", &format!("refs/heads/{BRANCH}"), &ahead, &tip]);
    let run = roots.run_idle(&["--format", "json", "build"], &fresh).await;
    refused(&run, 2, "nothing-staged");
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
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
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
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    refused(&run, 2, "nothing-staged");
    assert_eq!(roots.git.result(&repo), merged);
}

// An orphan checkout beside the result branch reads the branch's tip.
#[tokio::test]
async fn orphan_with_result() {
    let (roots, backends, _, tip) = published().await;
    let repo = roots.repo();
    roots.git.run(&repo, &["switch", "--quiet", "--orphan", "empty"]);

    assert_ok(&roots.run_idle(&["show", "spec"], &backends).await);
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    refused(&run, 2, "nothing-staged");
    assert_eq!(roots.git.result(&repo), tip);
    assert_eq!(roots.git.run(&repo, &["symbolic-ref", "HEAD"]), "refs/heads/empty");
}

// A target holding a grammar 10 revision is not new: its seal is no
// evidence of a grammar 11 pair, so `specify` and `build` are refused
// `spec-legacy` before any adapter loads, naming the revision, and the hint
// names a new target.
#[tokio::test]
async fn specify_over_legacy() {
    let (roots, backends, sealed) = specified().await;
    let repo = roots.repo();
    let revision = roots.git.revision_at(&repo, &sealed);
    let reflog = roots.git.reflog(&repo);

    for argv in
        [vec!["--format", "json", "specify", SOURCE, "--config"], vec!["--format", "json", "build"]]
    {
        let run = roots.run_idle(&argv, &backends).await;
        let envelope = refused(&run, 1, "spec-legacy");
        assert_message(
            &envelope,
            &format!(
                "result branch `{BRANCH}` at `{sealed}` holds grammar 10 revision `{revision}`"
            ),
        );
        assert_hint(&envelope, "name a new target");
    }
    assert_eq!(roots.git.result(&repo), sealed, "the branch stands");
    assert_eq!(roots.git.reflog(&repo), reflog, "`HEAD` never moves");
    let run = roots.run_idle(&["--format", "json", "show", "amendment"], &backends).await;
    refused(&run, 2, "nothing-staged");
}

// A document edited by hand on the result branch reads as no revision: the
// operator's commit moved the branch onto it, so `show` and `build` are
// refused naming that commit before any turn, and the branch pointed back
// at the sealed commit reads again.
#[tokio::test]
async fn show_spec_mismatch() {
    let (roots, backends, sealed) = specified().await;
    let repo = roots.repo();
    let revision = roots.git.revision_at(&repo, &sealed);
    let edited = roots.git.edited(&repo, BRANCH, "spec/spec.json", "{}\n");

    let run = roots.run_idle(&["--format", "json", "show", "spec"], &backends).await;

    let envelope = refused(&run, 1, "spec-mismatch");
    assert_message(
        &envelope,
        &format!("`spec/` at commit `{edited}` holds documents that read as no revision ("),
    );
    assert_message(&envelope, "edited or merged by hand");
    assert_hint(&envelope, "git restore --source=<good-commit>");
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    refused(&run, 1, "spec-mismatch");

    // the branch back at the sealed commit, the revision reads again
    roots.git.run(&repo, &["branch", "--force", BRANCH, &sealed]);
    let shown = roots.run_idle(&["show", "spec"], &backends).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains(&format!("revision: {revision}\n")), "{}", shown.stdout);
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

    let run = roots.run_idle(&["--format", "json", "specify", SOURCE, "--config"], &backends).await;
    assert_hint(&refused(&run, 1, "base-not-sealed"), "omit `repository` from `[target]`");
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    assert_hint(&refused(&run, 1, "base-not-sealed"), "omit `repository` from `[target]`");

    assert!(roots.git.branches(project).is_empty(), "the project still has no commit");
    assert_eq!(roots.git.run(project, &["diff", "--cached", "--name-only"]), "notes.txt");
    assert!(!project.join("spec").exists(), "nothing was written to the checkout");
}

// A project checkout holding code and no pair is no target to propose
// for: `specify` naming it is refused `target-unmanaged` before any adapter
// loads, and a `spec/` of the operator's own there is refused
// `spec-ambiguous`, naming what it holds. Nothing is staged or committed.
#[tokio::test]
async fn checkout_unmanaged() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.checkout_targeted();
    let base = roots.git.seal(roots.project.path(), "project");
    let project = roots.project.path();

    let run = roots.run_idle(&["--format", "json", "specify", SOURCE, "--config"], &backends).await;
    let envelope = refused(&run, 1, "target-unmanaged");
    assert_message(
        &envelope,
        &format!(
            "commit `{base}`, `HEAD` of `.` (result branch `{BRANCH}` absent), holds code and no \
             `spec/` pair"
        ),
    );
    assert_hint(&envelope, "name a new target");
    assert_hint(&envelope, "git branch emery/<target> origin/emery/<target>");

    // the operator's own `spec/`
    roots.project.write("spec/notes.md", "the operator's\n");
    let base = roots.git.seal(project, "notes");
    let run = roots.run_idle(&["--format", "json", "specify", SOURCE, "--config"], &backends).await;
    let envelope = refused(&run, 1, "spec-ambiguous");
    assert_message(
        &envelope,
        &format!("`spec/` at commit `{base}` holds `notes.md` and no specification pair"),
    );
    assert_eq!(roots.git.branches(project), ["main"], "nothing is committed");
    let run = roots.run_idle(&["--format", "json", "show", "amendment"], &backends).await;
    refused(&run, 2, "nothing-staged");
}

// The tree a build claims for the target `target` under the project: a
// working copy over a commit, or a new target's throwaway repository; and
// the copy a new target's candidate is verified in beside it.
const TREE: &str = ".emery/vcs/worktrees/target.1";
const NEXT_TREE: &str = ".emery/vcs/worktrees/target.2";

// The document `name` of `proposal`, as the latest run that staged it wrote it.
async fn staged_document(backends: &Bundle, proposal: &str, name: &str) -> Vec<u8> {
    let container =
        backends.blobstore.get_container(emery_engine::STAGED_CONTAINER.to_owned()).await.unwrap();
    let listed = container.list_objects(format!("{proposal}/"), None).await.unwrap();
    let suffix = format!("/{name}");
    let (_, latest) = listed
        .objects
        .into_iter()
        .filter_map(|object| {
            let run = object.name.strip_prefix(&format!("{proposal}/"))?.strip_suffix(&suffix)?;
            Some((run.parse::<u64>().ok()?, object.name))
        })
        .max()
        .expect("the staged document");
    container.get_data(latest, 0..u64::MAX).await.unwrap().expect("the staged document").to_vec()
}

// A new target's staged proposal is built in a working copy of its
// repository cut at the first commit `specify` gave it: the mock target
// initialises it with its layout, and the build turn writes the greeting.
// The candidate is a child of that first commit holding the staged pair
// byte for byte, which the verify turn checks in a clean copy cut at it.
// Nothing lands in the project, and no working copy remains.
#[tokio::test]
async fn build_bootstrap() {
    let (roots, backends, proposal) = staged().await;
    let mount = roots.project.path();
    let repo = roots.repo();
    let first = first_commit(&roots);
    let reflog = roots.git.reflog(&repo);

    let model = bootstrapping();
    let run = roots.run(&["build"], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert!(
        run.stdout.starts_with(&format!(
            "published proposal {proposal} for target target\n  base {}\n  \
             repository ./{TARGET_REPO}\n  1 change: add REQ-001\n  initialised 2 files\n  \
             covered 1/1, written 2 files\n  verified: 1 check passed\n  candidate ",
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
    assert!(run.stdout.contains(&format!("  candidate {candidate}\n")));
    assert_eq!(roots.git.run(&repo, &["cat-file", "-t", &candidate]), "commit");
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{candidate}^")]), first);
    assert_eq!(roots.git.subject(&repo, &candidate), format!("Build proposal {proposal}"));
    for name in ["spec.json", "design.json"] {
        let committed = roots.git.output(&repo, &["show", &format!("{candidate}:spec/{name}")]);
        assert_eq!(committed.stdout, staged_document(&backends, &proposal, name).await, "{name}");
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

    // the proposal stays staged and reviewable
    assert_ok(&roots.run_idle(&["show", "amendment"], &backends).await);
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let next =
        roots.run(&["--format", "json", "specify", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&next);
    model.assert_exhausted();
    let summary: Value = serde_json::from_str(&next.stdout).expect("the proposal");
    assert_eq!(summary["base"], candidate);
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
        "scenario": 1, "command": "grep -q hello build/REQ-001.md", "status": "failed",
        "output": "no greeting"}]}"#;
    const REPAIRED: &str = r#"{"covered": ["REQ-001"], "written": []}"#;

    let (roots, backends, _) = staged().await;
    let model = ScriptedModel::answering([REPORT_GREETING, FAILED, REPAIRED, VERDICT_GREETING])
        .calling(0, [("write_files", WRITE)]);
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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
    let candidate = receipt["candidate"].as_str().expect("the candidate");
    assert!(roots.git.subject(&roots.repo(), candidate).starts_with("Build proposal "));
}

// An ignore rule a build writes over the pair cannot leave it out of a new
// target's candidate: the first commit tracks both documents, and Git
// commits a change to a tracked file whatever is ignored.
#[tokio::test]
async fn build_bootstrap_ignored_pair() {
    let (roots, backends, _) = staged().await;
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
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    let candidate = receipt["candidate"].as_str().expect("the candidate");
    assert_eq!(
        roots.git.run(&repo, &["ls-tree", "-r", "--name-only", candidate, "spec/"]),
        "spec/design.json\nspec/spec.json",
        "the candidate carries both documents"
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

    let (roots, backends, _) = staged().await;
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
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

    assert_ok(&run);
    assert_eq!(model.seen().len(), 2, "one build turn, one verify turn");
    assert!(!marker.exists(), "no hook ran when the candidate was committed");
}

// A pair on first use is built in a working copy of its repository cut at
// the proposal's base: the welcome added, the greeting kept and judged, and
// a tag spelled as the result branch never read as one. The candidate is a
// child of the base holding the welcome and the proposed pair. Only the
// local branch of that name moves, not the tag.
#[tokio::test]
async fn build_over_pair() {
    let (roots, backends, base, proposal) = welcomed().await;
    let repo = roots.repo();
    let mount = roots.project.path();
    roots.git.run(&repo, &["tag", BRANCH, &base]);
    let reflog = roots.git.reflog(&repo);

    let model = welcoming();
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    assert_eq!(receipt["proposal"], proposal.as_str(), "{receipt}");
    assert_eq!(receipt["base"], base.as_str(), "{receipt}");
    assert_eq!(receipt["result"], receipt["candidate"]);
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("refs/tags/{BRANCH}")]), base);
    assert_eq!(receipt["keep"], serde_json::json!(["REQ-001"]), "{receipt}");
    assert!(receipt.get("initialised").is_none(), "an existing pair is not scaffolded: {receipt}");
    assert_eq!(receipt["written"], serde_json::json!(["build/REQ-002.md"]), "{receipt}");
    assert_eq!(receipt["checks"].as_array().map(Vec::len), Some(2), "{receipt}");
    assert_eq!(lent(&model)[0], TREE, "the build runs in a working copy");
    let brief = &model.seen()[0].messages[0];
    assert!(brief.contains("### Add `REQ-002`"), "{brief}");
    assert!(brief.contains("## Kept records"), "{brief}");

    assert_eq!(roots.git.branches(&repo), [BRANCH, "main"]);
    assert_eq!(roots.git.head(&repo), base, "`HEAD` stays");
    assert_eq!(roots.git.reflog(&repo), reflog, "`HEAD` never moves");
    let candidate = receipt["candidate"].as_str().expect("the candidate");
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

    let (roots, backends, _) = paired().await;
    let repo = roots.repo();
    fs::write(repo.join("NOTES.md"), "notes the build retires\n").expect("writing the notes");
    let base = roots.git.committed(&repo, "NOTES.md", "the notes");
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    let run = roots.run(&["specify", SOURCE, "--config"], &backends, &model).await;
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
            {"name": "welcome answers", "obligation": "REQ-002", "scenario": 1,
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
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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
        brief.contains("- `REQ-002` scenario 1: `welcome answers` failed: no welcome"),
        "{brief}"
    );
    assert!(!model.seen()[0].messages[0].contains("## Failed verification"));

    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    let candidate = receipt["candidate"].as_str().expect("the candidate");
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
async fn publish_over_pair() {
    let (roots, backends, base, _) = welcomed().await;
    let repo = roots.repo();
    let before = roots.git.checkout(&repo);
    let model = welcoming();
    let run = roots.run(&["build"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let result = roots.git.result(&repo);
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{result}^")]), base);
    assert_eq!(roots.git.run(&repo, &["reflog", "show", "--format=%H", BRANCH]), result);
    assert_eq!(roots.git.checkout(&repo), before);
    for line in [
        format!("  repository ./{TARGET_REPO}"),
        format!("  candidate {result}"),
        format!("  result branch {BRANCH} at {result}"),
        format!("  git -C ./{TARGET_REPO} diff {base} {result}"),
        "  the checkout did not move".into(),
    ] {
        assert!(run.stdout.lines().any(|actual| actual == line), "{}", run.stdout);
    }
}

#[tokio::test]
async fn publish_checked_out() {
    let (roots, backends, base) = paired().await;
    let repo = roots.repo();
    roots.git.run(&repo, &["switch", "-c", BRANCH]);
    let before = roots.git.checkout(&repo);
    let model = ScriptedModel::answering([EXTRACT_REWORD, SCENARIOS_REWORD]);
    assert_ok(&roots.run(&["specify", SOURCE, "--config"], &backends, &model).await);
    model.assert_exhausted();
    let model = ScriptedModel::answering([REPORT_REWORD, VERDICT_REWORD]);
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;
    let refusal = refused(&run, 3, "server_error");
    model.assert_exhausted();
    assert_message(&refusal, BRANCH);
    assert_message(&refusal, "another working copy has checked out");
    assert_eq!(roots.git.result(&repo), base);
    assert_eq!(roots.git.checkout(&repo), before);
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
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(
        *seen.lock().expect("seen"),
        Some((false, true)),
        "the copy holds the ignore file and not what it ignores"
    );
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    let candidate = receipt["candidate"].as_str().expect("the candidate");
    assert_eq!(roots.git.run(&repo, &["cat-file", "-t", candidate]), "commit");
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{candidate}^")]), base);
    assert_eq!(
        roots.git.run(&repo, &["diff", "--name-only", &base, candidate]),
        ".gitignore\nbuild/REQ-002.md\nspec/spec.json",
        "the build's files and the specification it changes"
    );
    for name in ["spec.json", "design.json"] {
        let committed = roots.git.output(&repo, &["show", &format!("{candidate}:spec/{name}")]);
        assert_eq!(
            committed.stdout,
            staged_document(&backends, &proposal, name).await,
            "`spec/{name}` as staged"
        );
    }
    assert_eq!(receipt["written"], serde_json::json!([".gitignore", "build/REQ-002.md"]));
    assert_eq!(roots.git.result(&repo), candidate);
    assert_eq!(roots.git.head(&repo), base, "`HEAD` stays");
    assert!(!copy.exists(), "the candidate's copy is removed");
}

#[tokio::test]
async fn build_verify_retry_clean() {
    let (roots, backends, _, _) = welcomed().await;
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
    let run = roots.run(&["build"], &backends, &model).await;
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
    let (roots, backends, _, _) = welcomed().await;
    let model = ScriptedModel::answering([REPORT_BARE]).writing(
        0,
        ".gitattributes",
        b"spec/design.json text eol=crlf\n",
    );
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

    let envelope = refused(&run, 1, "verify-failed");
    assert_message(&envelope, "`spec/design.json` byte for byte as staged");
    model.assert_exhausted();
    assert_eq!(model.seen().len(), 1, "no verifier judges the transformed document");
}

// A proposal that only rewords a statement is still judged in full: every
// scenario of the requirement it changes has a check, and when the build
// writes nothing the candidate differs from the base in the specification
// alone.
#[tokio::test]
async fn editorial_candidate() {
    let (roots, backends, base) = paired().await;
    let repo = roots.repo();
    let model = ScriptedModel::answering([EXTRACT_REWORD, SCENARIOS_REWORD]);
    let run = roots.run(&["specify", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert!(run.stdout.contains("1 change: change REQ-001"), "{}", run.stdout);

    let model = ScriptedModel::answering([REPORT_REWORD, VERDICT_REWORD]);
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let receipt: Value = serde_json::from_str(&run.stdout).expect("one JSON receipt");
    assert_eq!(receipt["checks"][0]["scenario"], 1, "the scenario is judged: {receipt}");
    assert_eq!(receipt["written"], serde_json::json!([]), "{receipt}");
    let candidate = receipt["candidate"].as_str().expect("the candidate");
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
    let (roots, backends, base, _) = welcomed().await;
    let repo = roots.repo();
    let copy = roots.project.path().join(TREE);

    let model = ScriptedModel::answering([REPORT_LEAK]).calling(0, [("write_files", WRITE_LEAK)]);
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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
    let (roots, backends, _, _) = welcomed().await;
    let copy = roots.project.path().join(TREE);

    let model = shelled(copy.clone(), |copy| {
        fs::create_dir_all(copy.join("src")).expect("creating the directory");
        symlink(TOKEN, copy.join("src/hook")).expect("planting the link");
    });
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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
    let (roots, backends, _, _) = welcomed().await;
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
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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
    let (roots, backends, base, _) = welcomed().await;
    let repo = roots.repo();
    let document = roots.git.run(&repo, &["show", &format!("{base}:spec/spec.json")]);
    let copy = roots.project.path().join(TREE);

    let model = shelled(copy.clone(), |copy| {
        fs::write(copy.join("spec/spec.json"), "{}\n").expect("rewriting the specification");
    });
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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
    let (roots, backends, _, _) = welcomed().await;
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
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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

    let (roots, backends, _, _) = welcomed().await;
    let copy = roots.project.path().join(TREE);

    let shell = copy.clone();
    let model = ScriptedModel::answering([REPORT_WELCOME])
        .calling(0, [("write_files", WRITE_WELCOME)])
        .then(move || {
            let file = shell.join("spec/design.json");
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).expect("chmod");
            VERDICT_WELCOME.to_owned()
        });
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

    let envelope = refused(&run, 1, "verify-failed");
    assert_message(&envelope, "verdict is refused:\n- spec/design.json");
}

// A build whose shell committed in the working copy moved its head off the
// base: the run is refused before it reads the tree against that commit,
// both commits named, nothing verified, and the copy left as it stood.
#[tokio::test]
async fn build_head_moved() {
    let (roots, backends, base, _) = welcomed().await;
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
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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
    let (roots, backends, _, _) = welcomed().await;
    let mount = roots.project.path();
    roots.project.write(&format!("{TREE}/notes.md"), "an earlier run's\n");

    let model = welcoming();
    let run = roots.run(&["build"], &backends, &model).await;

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
    let (roots, backends, _, _) = welcomed().await;
    let elsewhere = roots.registry.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("creating the link's target");
    fs::write(elsewhere.join("kept.txt"), "outside the project\n").expect("writing a file there");
    symlink(&elsewhere, roots.project.path().join(".emery/vcs/worktrees")).expect("the link");

    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;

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
    let (roots, backends, _) = staged().await;

    let model = ScriptedModel::answering([REPORT_GREETING, VERDICT_GREETING]).calling(
        0,
        [
            ("write_files", WRITE_GREETING),
            ("write_files", r#"{"files": [], "delete": ["build/README.md"]}"#),
        ],
    );
    let run = roots.run(&["--format", "json", "build"], &backends, &model).await;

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

// A proposal staged for a new target is never built into an unborn project
// checkout named in its place: only a repository the engine keeps starts a
// new target, as `specify` holds.
#[tokio::test]
async fn build_unborn_named() {
    let (roots, backends, _) = staged().await;
    let project = roots.project.path();
    roots.git.run(project, &["init", "--quiet"]);

    let run = roots.run_idle(&["--format", "json", "build", "--repository", "."], &backends).await;

    assert_hint(&refused(&run, 1, "base-not-sealed"), "omit `repository` from `[target]`");
    assert!(!project.join(TREE).exists(), "nothing is built");
    assert!(roots.git.branches(project).is_empty(), "the project still has no commit");
}

// A project checkout holding a pair is read at its head on first use, and a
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
    roots.project.write("spec/spec.json", pair_spec(&[(1, "greeting.behaviour")]));
    roots.project.write("spec/design.json", PAIR_DESIGN);
    roots.git.seal(project, "the pair");
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    assert_ok(&roots.run(&["specify", SOURCE, "--config"], &backends, &model).await);
    roots.project.write("notes.md", "later\n");
    roots.project.write(".emery/scratch.txt", "the engine's own\n");

    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;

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
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    let envelope = refused(&run, 1, "repository-required");
    assert_message(&envelope, "the project directory is not a repository");
    assert_hint(&envelope, "drop the key");
}

// A `[target] repository` is cloned under the target's name and read from
// its default branch as the origin holds it, here code beside a pair on
// first use: the build is cut in the clone at `main`, a branch the origin
// holds under the result branch's name is the origin's and never read,
// nothing is pushed, and the project directory need not be a repository.
#[tokio::test]
async fn build_cloned() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    let spec = pair_spec(&[(1, "greeting.behaviour")]);
    let (origin, url) = roots.git.bare(
        "shop.git",
        &[("README.md", "# Shop\n"), ("spec/spec.json", &spec), ("spec/design.json", PAIR_DESIGN)],
    );
    let main = roots.git.run(&origin, &["rev-parse", "main"]);
    let forged = roots.git.forged(&origin, Some(&main), "built elsewhere");
    roots.git.run(&origin, &["branch", "emery/shop", &forged]);
    roots.project.write(
        "emery.toml",
        format!("[target]\nname = \"shop\"\nadapter = \"{TARGET}\"\nrepository = \"{url}\"\n"),
    );
    let model = ScriptedModel::answering([EXTRACT_WELCOME, GROUPING_WELCOME, SCENARIOS_WELCOME]);
    assert_ok(&roots.run(&["specify", SOURCE, "--config"], &backends, &model).await);

    let model = welcoming();
    let run = roots.run(&["build"], &backends, &model).await;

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
    let run = roots.run_idle(&["--format", "json", "specify", SOURCE, "--config"], &backends).await;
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

    let run = emery(roots.deployment(&["specify"]), &backends, &model).await;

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
        real::deployment(&roots.project, &roots.store, &["--format", "json", "specify"])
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
async fn specify_fetched() {
    let roots = Roots::new();
    roots.targeted();
    roots.published(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    let model = specifying();

    let run = emery(roots.deployment(&["specify", SOURCE]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let candidate = proposal_of(&run);
    assert_eq!(roots.stored_files(), [stored_name(SOURCE)], "the fetched release is kept");
    assert_eq!(
        roots.store.read(&stored_name(SOURCE)),
        Some(fs::read(MOCK_SOURCE).expect("the mock source")),
        "the bytes are kept whole"
    );

    // the registry gone, the stored file answers
    fs::remove_dir_all(roots.registry.path().join("acme")).expect("unpublishing the release");
    let model = specifying();
    let run = emery(roots.deployment(&["specify", SOURCE]), &backends, &model).await;
    assert_ok(&run);
    assert_eq!(proposal_of(&run), candidate, "the same release proposes the same pair");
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
        emery(roots.deployment(&["--format", "json", "specify", SOURCE]), &backends, &model).await;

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
        roots.unrouted(&["--format", "json", "specify", "acme:nope@1.0.0"]),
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
        emery(roots.unrouted(&["--format", "json", "specify", SOURCE]), &backends, &model).await;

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

    let run = emery(roots.deployment(&["specify"]), &backends, &model).await;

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

    let run = emery(roots.deployment(&["--format", "json", "specify"]), &backends, &model).await;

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
    let run = emery(roots.deployment(&["specify", SOURCE, "--config"]), &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();

    let model = bootstrapping();
    let run = emery(roots.deployment(&["build", TARGET, "--config"]), &backends, &model).await;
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
        emery(roots.deployment(&["--format", "json", "specify", SOURCE]), &backends, &model).await;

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

    let run = emery(roots.deployment(&["--format", "json", "specify"]), &backends, &model).await;

    let envelope = refused(&run, 1, "bad_request");
    assert_message(&envelope, "adapters `acme:source@0.1.0-dev` and `acme:source@0.1.0`");
    assert_message(&envelope, "would both register as `acme:source`");
    model.assert_exhausted();
}

// A source adapter named as the target is refused on its exports before any
// build is dispatched or a turn spent.
#[tokio::test]
async fn build_source_only() {
    let (roots, backends, _) = staged().await;

    let model = ScriptedModel::default();
    let run = emery(
        roots.deployment(&["--format", "json", "build", SOURCE, "--config"]),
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

// --- bound data ---

const ZONES_SOURCE: &str = "acme:zones@0.1.0";
const ZONE_TARGET: &str = "acme:zone-target@0.1.0";
const ZONE_POLICY: &str = include_str!("runtime/zones/policy.md");
const ZONES_A: &str = include_str!("runtime/zones/zones-a.csv");
const ZONES_B: &str = include_str!("runtime/zones/zones-b.csv");
const ZONE_GROUPING: &str =
    r#"{"groups": [{"claims": [0], "classes": [[0]]}, {"claims": [1], "classes": [[1]]}]}"#;
const ZONE_SCENARIOS: &str = r#"{"requirements": [{"subject": "delivery.zone", "scenarios": [
    {"given": ["a postcode the bound table lists"], "when": "a delivery to that postcode is priced",
     "then": "it is charged the zone the bound table assigns to that postcode"}]}]}"#;

// The statement of the `delivery.zone` requirement `spec` holds.
fn zone_statement(spec: &Value) -> String {
    spec["requirements"]
        .as_array()
        .expect("the proposed requirements")
        .iter()
        .find(|requirement| requirement["subject"] == "delivery.zone")
        .and_then(|requirement| requirement["statement"].as_str())
        .unwrap_or_else(|| panic!("no delivery.zone requirement: {spec}"))
        .to_owned()
}

// The zone the candidate `commit` of `repo` answers for `postcode`.
fn answered(git: &Git, repo: &Path, commit: &str, postcode: &str) -> String {
    let lookup = git.run(repo, &["show", &format!("{commit}:{}", test_programs::script::LOOKUP)]);
    let zones: Value = serde_json::from_str(&lookup).expect("the candidate's lookup");
    zones[postcode].as_str().unwrap_or_else(|| panic!("no zone for {postcode}: {zones}")).to_owned()
}

// The greeting pair on first use, with a repository source `upstream` whose
// `main` holds the zone policy and table A under `delivery/`, bound at
// `path = "delivery"`, and the zone target. The scripted source answers one
// requirement anchored at the policy that binds `zones.csv`. Returns the
// roots, the backends, the base, the source's checkout and URL, and the
// commit `main` holds.
async fn zoned() -> (Roots, Bundle, String, PathBuf, String, String) {
    use test_programs::script::{CALLS_DIR, FAILURES_DIR, MOUNT, STATE, VERIFIES_DIR};

    let (roots, backends, base) = paired().await;
    roots.stored(ZONES_SOURCE, test_programs::ADAPTER_SCRIPT_SOURCE);
    roots.stored(ZONE_TARGET, test_programs::ADAPTER_POSTCODE_TARGET);
    let (upstream, url) = roots.git.published(
        "upstream",
        &[("delivery/policy.md", ZONE_POLICY), ("delivery/zones.csv", ZONES_A)],
        "v1",
    );
    let first = roots.git.head(&upstream);
    roots.project.write(
        "emery.toml",
        format!(
            "[[source]]\nname = \"delivery\"\nadapter = \"{ZONES_SOURCE}\"\nrepository = \"{url}\"\n\
             revision = \"main\"\npath = \"delivery\"\n\n[target]\nname = \"target\"\n\
             adapter = \"{ZONE_TARGET}\"\n"
        ),
    );
    for dir in [CALLS_DIR, FAILURES_DIR, VERIFIES_DIR] {
        fs::create_dir_all(roots.project.path().join(MOUNT).join(dir)).expect("the call logs");
    }
    roots.project.write(
        &format!("{MOUNT}/{STATE}"),
        serde_json::json!({"source": {"evidence": {"delivery": {"claims": [{
            "kind": "requirement",
            "id": "delivery.zone",
            "path": "policy.md#L3",
            "backing": {"path": "zones.csv"},
            "statement": "A delivery is charged the zone the published postcode table assigns to its postcode.",
            "binding": true,
        }]}}}, "target": {}})
        .to_string(),
    );
    (roots, backends, base, upstream, url, first)
}

// The candidate a failed build's message names.
fn named_candidate(message: &str) -> String {
    message.split_once("candidate `").and_then(|(_, rest)| rest.split_once('`')).map_or_else(
        || panic!("the failure names its candidate: {message}"),
        |(commit, _)| commit.to_owned(),
    )
}

// A requirement bound to a postcode table in a repository source: the
// directive in `delivery/policy.md`, the rows in `delivery/zones.csv`, the
// source bound at `path = "delivery"`. The source branch then moves so
// EC1A's zone changes from A to B. The reviewer, a correct build and its
// verification all hold A, and a candidate answering B fails verification
// on EC1A. The scripted target reads the table only from the record it is
// assigned, and checks the candidate by executing its lookup, never by a
// scripted verdict.
#[tokio::test]
async fn binding_table_after_branch_move() {
    use test_programs::script::{MOUNT, ZONES, bound_data, zone_rows};

    let (roots, backends, base, upstream, url, first) = zoned().await;

    // the proposal, drafted while main holds table A
    let model = ScriptedModel::answering([ZONE_GROUPING, ZONE_SCENARIOS]);
    let run = roots.run(&["specify"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert!(run.stdout.contains("1 change: add REQ-002"), "{}", run.stdout);

    // the source branch moves: EC1A is rezoned from A to B
    fs::write(upstream.join("delivery/zones.csv"), ZONES_B).expect("rezoning EC1A");
    let moved = roots.git.committed(&upstream, "delivery/zones.csv", "rezone EC1A");
    assert_ne!(moved, first);
    assert_eq!(roots.git.run(&upstream, &["rev-parse", "main"]), moved, "main has moved");

    // the reviewer reads table A, named by the commit it was read at
    let review = roots.run_idle(&["--format", "json", "show", "amendment"], &backends).await;
    assert_ok(&review);
    let reviewed: Value = serde_json::from_str(&review.stdout).expect("the review");
    let statement = zone_statement(&reviewed["document"]["spec"]);
    let digest = {
        use sha2::Digest as _;
        hex::encode(sha2::Sha256::digest(ZONES_A.as_bytes()))
    };
    assert!(
        statement.contains(&format!(
            "Bound data (v1): `delivery/zones.csv` at commit `{first}` of `{url}`, {} bytes, \
             sha256 `{digest}`:",
            ZONES_A.len()
        )),
        "the engine names the table by repository, commit, and repository path: {statement}"
    );
    let pinned = roots.git.output(&upstream, &["show", &format!("{first}:delivery/zones.csv")]);
    assert_eq!(
        bound_data(&statement).map(str::as_bytes),
        Some(pinned.stdout.as_slice()),
        "the record holds the bytes its reference names"
    );
    assert_eq!(zone_rows(bound_data(&statement).unwrap_or(""))["EC1A"], "A");
    assert!(!statement.contains(ZONES_B), "the moved branch's table is not the record's");

    // a candidate answering B for EC1A fails its verification on EC1A
    roots.project.write(&format!("{MOUNT}/{ZONES}"), r#"{"overrides": {"EC1A": "B"}}"#);
    let control = roots.run_idle(&["--format", "json", "build"], &backends).await;
    let envelope = refused(&control, 1, "verify-failed");
    assert_message(&envelope, "postcode EC1A: the record binds zone A, the candidate answers B");
    let message = envelope["message"].as_str().unwrap_or("");
    assert!(!message.contains("postcode N1"), "only EC1A disagrees: {message}");
    let wrong = named_candidate(message);
    assert_eq!(answered(&roots.git, &roots.repo(), &wrong, "EC1A"), "B");

    // the correct candidate answers A for EC1A, and its verification passes
    fs::remove_file(roots.project.path().join(MOUNT).join(ZONES)).expect("no overrides");
    let built = roots.run_idle(&["--format", "json", "build"], &backends).await;
    assert_ok(&built);
    let output: Value = serde_json::from_str(&built.stdout).expect("the build envelope");
    let candidate = output["candidate"].as_str().expect("the candidate").to_owned();
    let checks = output["checks"].as_array().expect("the checks");
    assert!(
        checks.iter().any(|check| check["obligation"] == "REQ-002"
            && check["command"] == "zone lookup"
            && check["status"] == "passed"),
        "the bound requirement was checked by its lookup: {output}"
    );
    assert_eq!(answered(&roots.git, &roots.repo(), &candidate, "EC1A"), "A");
    let parent = roots.git.run(&roots.repo(), &["rev-parse", &format!("{candidate}^")]);
    assert_eq!(parent, base, "the candidate is a child of the base");
    let committed: Value = serde_json::from_str(
        &roots.git.run(&roots.repo(), &["show", &format!("{candidate}:spec/spec.json")]),
    )
    .expect("the candidate's specification");
    assert_eq!(
        zone_statement(&committed),
        statement,
        "the builder and verifier held the review's record"
    );
}

// Even a candidate that changes both the lookup and its input cannot
// replace the digest in the assignment.
#[tokio::test]
async fn binding_table_target_copy() {
    use std::fmt::Write as _;

    use sha2::Digest as _;
    use test_programs::script::{MOUNT, ZONES};

    const PATH: &str = "delivery/zones.csv";
    let (roots, backends, _, upstream, url, _) = zoned().await;
    let mut table = ZONES_A.to_owned();
    for n in 0..3000 {
        writeln!(table, "EX{n:04},A").expect("a postcode row");
    }
    assert!(table.len() > emery_engine::specify::BOUND_BYTES);
    fs::write(upstream.join(PATH), &table).expect("source table");
    let first = roots.git.committed(&upstream, PATH, "publish full table");
    let repo = roots.repo();
    fs::create_dir_all(repo.join("delivery")).expect("target data");
    fs::write(repo.join(PATH), table.replace("EC1A,A", "EC1A,B"))
        .expect("different bytes, same size");
    roots.git.committed(&repo, PATH, "different target table");

    // the reference is refused as it is chosen, so no scenario is drafted
    let model = ScriptedModel::answering([ZONE_GROUPING]);
    let refused_pin = roots.run(&["--format", "json", "specify"], &backends, &model).await;
    let envelope = refused(&refused_pin, 1, "proposal-unresolved");
    assert_message(&envelope, "the target base cannot supply `delivery/zones.csv`");
    assert_message(
        &envelope,
        &format!("does not match the reviewed digest: it holds {} bytes", table.len()),
    );
    model.assert_exhausted();
    fs::write(repo.join(PATH), &table).expect("target table");
    let base = roots.git.committed(&repo, PATH, "adopt published table");
    let model = ScriptedModel::answering([ZONE_GROUPING, ZONE_SCENARIOS]);
    assert_ok(&roots.run(&["specify"], &backends, &model).await);
    model.assert_exhausted();
    fs::write(upstream.join(PATH), table.replace("EC1A,A", "EC1A,B")).expect("rezone source");
    roots.git.committed(&upstream, PATH, "rezone EC1A");

    let review = roots.run_idle(&["--format", "json", "show", "amendment"], &backends).await;
    assert_ok(&review);
    let reviewed: Value = serde_json::from_str(&review.stdout).expect("the review");
    let statement = zone_statement(&reviewed["document"]["spec"]);
    let bytes = roots.git.output(&repo, &["show", &format!("{base}:{PATH}")]).stdout;
    assert_eq!(bytes, roots.git.output(&upstream, &["show", &format!("{first}:{PATH}")]).stdout);
    let digest = hex::encode(sha2::Sha256::digest(&bytes));
    assert!(
        statement.contains(&format!(
            "`{PATH}` in the target tree, {} bytes, sha256 `{digest}`",
            bytes.len()
        )),
        "{statement}"
    );
    assert!(statement.contains(&format!("`{PATH}` at commit `{first}` of `{url}`")));
    assert!(!statement.contains("EC1A,A"), "the reference has no inline fallback");

    roots
        .project
        .write(&format!("{MOUNT}/{ZONES}"), r#"{"overrides":{"EC1A":"B"},"replace_table":true}"#);
    let wrong = roots.run_idle(&["--format", "json", "build"], &backends).await;
    let envelope = refused(&wrong, 1, "verify-failed");
    assert_message(&envelope, "`delivery/zones.csv` does not match the reviewed digest");
    let commit = named_candidate(envelope["message"].as_str().unwrap_or(""));
    assert_eq!(answered(&roots.git, &repo, &commit, "EC1A"), "B");

    fs::remove_file(roots.project.path().join(MOUNT).join(ZONES)).expect("no overrides");
    let built = roots.run_idle(&["--format", "json", "build"], &backends).await;
    assert_ok(&built);
    let output: Value = serde_json::from_str(&built.stdout).expect("the build");
    assert_eq!(
        answered(&roots.git, &repo, output["candidate"].as_str().expect("a commit"), "EC1A"),
        "A"
    );
}

#[tokio::test]
async fn binding_table_target_conversion() {
    use test_programs::script::{MOUNT, ZONES};

    const PATH: &str = "delivery/zones.csv";
    let lf = format!("{ZONES_A}{}", "EX00,A\n".repeat(3000));
    let crlf = lf.replace('\n', "\r\n");
    for converting_base in [true, false] {
        let (roots, backends, _, upstream, _, _) = zoned().await;
        fs::write(upstream.join(PATH), &crlf).expect("the reviewed CRLF source");
        roots.git.committed(&upstream, PATH, "publish the CRLF table");
        assert_eq!(
            roots.git.output(&upstream, &["show", &format!("HEAD:{PATH}")]).stdout,
            crlf.as_bytes()
        );

        let repo = roots.repo();
        fs::create_dir_all(repo.join("delivery")).expect("target data");
        if converting_base {
            fs::write(repo.join(".gitattributes"), "*.csv text eol=crlf\n")
                .expect("target attributes");
            roots.git.committed(&repo, ".gitattributes", "check out CRLF");
        }
        fs::write(repo.join(PATH), &crlf).expect("the identical checkout bytes");
        let base = roots.git.committed(&repo, PATH, "adopt postcode table");
        let (refusal, commit) = if converting_base {
            let model = ScriptedModel::answering([ZONE_GROUPING]);
            let run = roots.run(&["--format", "json", "specify"], &backends, &model).await;
            let refusal = refused(&run, 1, "proposal-unresolved");
            assert_message(&refusal, "the target base cannot supply");
            model.assert_exhausted();
            (refusal, base)
        } else {
            let model = ScriptedModel::answering([ZONE_GROUPING, ZONE_SCENARIOS]);
            assert_ok(&roots.run(&["specify"], &backends, &model).await);
            model.assert_exhausted();
            roots.project.write(&format!("{MOUNT}/{ZONES}"), r#"{"convert_table":true}"#);
            let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
            let refusal = refused(&run, 1, "verify-failed");
            assert_message(&refusal, "verification was not run");
            let candidate = named_candidate(refusal["message"].as_str().expect("the refusal"));
            (refusal, candidate)
        };
        assert_message(&refusal, "`delivery/zones.csv` cannot be bound exactly");
        assert_message(&refusal, "the attribute `eol=crlf`");
        assert_eq!(
            roots.git.output(&repo, &["show", &format!("{commit}:{PATH}")]).stdout,
            lf.as_bytes()
        );
    }
}

// A record's bytes are the ones `git show` reads at the commit it names. A
// `.gitattributes` that converts the bound file at checkout refuses the
// proposal, since the bytes Emery reads would not be the committed ones;
// one whose pattern cannot match the file binds it as committed.
#[tokio::test]
async fn binding_table_checkout_conversion() {
    use test_programs::script::bound_data;

    for (attributes, converts) in [
        ("*.csv text eol=crlf\n", true),
        ("*.psd filter=lfs diff=lfs merge=lfs -text\n", false),
        ("*.csv text eol=lf\n", false),
    ] {
        let (roots, backends, _, upstream, _, _) = zoned().await;
        if attributes.contains("eol=lf") {
            // commit CRLF before introducing the clean-side normalization rule
            fs::write(upstream.join("delivery/zones.csv"), ZONES_A.replace('\n', "\r\n"))
                .expect("the CRLF table");
            roots.git.committed(&upstream, "delivery/zones.csv", "publish CRLF rows");
        }
        fs::write(upstream.join(".gitattributes"), attributes).expect("the attributes");
        let commit = roots.git.committed(&upstream, ".gitattributes", "set checkout attributes");
        if converts {
            let model = ScriptedModel::answering([ZONE_GROUPING]);
            let run = roots.run(&["--format", "json", "specify"], &backends, &model).await;
            let envelope = refused(&run, 1, "proposal-unresolved");
            assert_message(
                &envelope,
                &format!(
                    "`delivery/zones.csv` at commit `{commit}` cannot be bound exactly: \
                     `.gitattributes` line 1 gives `*.csv` the attribute `eol=crlf`"
                ),
            );
            model.assert_exhausted();
            continue;
        }
        let model = ScriptedModel::answering([ZONE_GROUPING, ZONE_SCENARIOS]);
        assert_ok(&roots.run(&["specify"], &backends, &model).await);
        model.assert_exhausted();
        let review = roots.run_idle(&["--format", "json", "show", "amendment"], &backends).await;
        assert_ok(&review);
        let reviewed: Value = serde_json::from_str(&review.stdout).expect("the review");
        let statement = zone_statement(&reviewed["document"]["spec"]);
        let committed =
            roots.git.output(&upstream, &["show", &format!("{commit}:delivery/zones.csv")]);
        if attributes.contains("eol=lf") {
            assert_eq!(committed.stdout, ZONES_A.replace('\n', "\r\n").as_bytes());
        }
        assert_eq!(bound_data(&statement).map(str::as_bytes), Some(committed.stdout.as_slice()));
    }
}

#[tokio::test]
async fn binding_table_byte_glob() {
    converting_pattern("é.csv", "??.csv").await;
}

#[tokio::test]
async fn binding_table_literal_nbsp() {
    let name = "zone\u{a0}table.csv";
    converting_pattern(name, name).await;
}

#[tokio::test]
async fn binding_table_attributes_bom() {
    converting_attributes("bom.csv", "*.csv", "\u{feff}").await;
}

async fn converting_pattern(name: &str, pattern: &str) {
    converting_attributes(name, pattern, "").await;
}

async fn converting_attributes(name: &str, pattern: &str, prefix: &str) {
    use test_programs::script::{MOUNT, STATE};

    let (roots, backends, _, upstream, _, _) = zoned().await;
    let path = format!("delivery/{name}");
    fs::write(upstream.join(&path), ZONES_A).expect("the postcode table");
    roots.git.committed(&upstream, &path, "publish the table");
    fs::write(upstream.join(".gitattributes"), format!("{prefix}{pattern} text eol=crlf\n"))
        .expect("the attributes");
    roots.git.committed(&upstream, ".gitattributes", "convert the table on checkout");
    let object = format!("HEAD:{path}");
    assert_eq!(roots.git.output(&upstream, &["show", &object]).stdout, ZONES_A.as_bytes());
    assert_eq!(
        roots.git.output(&upstream, &["cat-file", "--filters", &object]).stdout,
        ZONES_A.replace('\n', "\r\n").as_bytes()
    );
    let state = roots.project.path().join(MOUNT).join(STATE);
    let mut script: Value =
        serde_json::from_slice(&fs::read(&state).expect("the script")).expect("JSON");
    script["source"]["evidence"]["delivery"]["claims"][0]["backing"]["path"] = name.into();
    fs::write(state, script.to_string()).expect("the script");
    let model = ScriptedModel::answering([ZONE_GROUPING]);
    let run = roots.run(&["--format", "json", "specify"], &backends, &model).await;
    let refusal = refused(&run, 1, "proposal-unresolved");
    assert_message(&refusal, &format!("gives `{pattern}` the attribute `eol=crlf`"));
    model.assert_exhausted();
}

// Two equal-ranked claims bind identical tables at different paths, and
// the target base holds only the second: the record references the one
// the target can supply rather than refusing the first.
#[tokio::test]
async fn binding_table_equal_paths() {
    use test_programs::script::{MOUNT, STATE};

    let (roots, backends, _, upstream, _, _) = zoned().await;
    let table = format!("{ZONES_A}{}", "EX00,A\n".repeat(3000));
    assert!(table.len() > emery_engine::specify::BOUND_BYTES);
    let repo = roots.repo();
    fs::create_dir_all(repo.join("delivery")).expect("the target's data");
    for (tree, path) in [
        (&upstream, "delivery/archive.csv"),
        (&upstream, "delivery/zones.csv"),
        (&repo, "delivery/zones.csv"),
    ] {
        fs::write(tree.join(path), &table).expect("the table");
        roots.git.committed(tree, path, "publish the table");
    }
    let state = roots.project.path().join(MOUNT).join(STATE);
    let mut script: Value =
        serde_json::from_slice(&fs::read(&state).expect("the script")).expect("JSON");
    let claims = script["source"]["evidence"]["delivery"]["claims"]
        .as_array_mut()
        .expect("the scripted claims");
    let mut archived = claims[0].clone();
    archived["backing"]["path"] = "archive.csv".into();
    claims.push(archived);
    fs::write(&state, script.to_string()).expect("the script");

    let grouping = r#"{"groups": [{"claims": [0, 1], "classes": [[0, 1]]}, {"claims": [2], "classes": [[2]]}]}"#;
    let model = ScriptedModel::answering([grouping, ZONE_SCENARIOS]);
    assert_ok(&roots.run(&["specify"], &backends, &model).await);
    model.assert_exhausted();
    let review = roots.run_idle(&["--format", "json", "show", "amendment"], &backends).await;
    assert_ok(&review);
    let reviewed: Value = serde_json::from_str(&review.stdout).expect("the review");
    let statement = zone_statement(&reviewed["document"]["spec"]);
    assert!(
        statement.contains("Bound file (v1): `delivery/zones.csv` in the target tree"),
        "{statement}"
    );
    assert!(!statement.contains("archive.csv"), "{statement}");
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
            .unrouted(&["specify", SOURCE])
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
// It is spelled as the consumer's generated records serialise. The grammar 12
// documents in Git have their own JSON, which is not this.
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
