//! End-to-end runtime integration tests for the engine guest, plugin loader, and git VCS.
//!
//! Deploys `EMERY_GUEST` under `omnia_test::host` over scratch mounts, a local
//! package registry, a hermetic git client, and a scripted model.

#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use emery_engine::amend::PartClass;
use emery_engine::vcs::{Message, PartSummary, RevisionMessage, Summary};
use omnia::{CompileOptions, Digest, ExitStatus};
use omnia_test::host::{Deployment, Run, Scratch, ScriptedModel, scratch};
use serde_json::Value;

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
const SPEC_ANSWER: &str = include_str!("specify/spec-draft.json");
const DESIGN_ANSWER: &str = include_str!("specify/design-draft.json");
const WRITE_GREETING: &str =
    r##"{"files": [{"path": "build/greeting.md", "content": "# Greeting\n"}]}"##;
const REPORT_ANSWER: &str = r#"{"covered": ["REQ-001"], "written": ["build/greeting.md"]}"#;
const VERDICT_ANSWER: &str = r#"{"passed": true, "failures": []}"#;
// A build that writes a private key beside the greeting, and reports both.
const WRITE_LEAK: &str = r##"{"files": [
    {"path": "build/greeting.md", "content": "# Greeting\n"},
    {"path": "build/leak.pem", "content": "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\n"}]}"##;
const REPORT_LEAK: &str =
    r#"{"covered": ["REQ-001"], "written": ["build/greeting.md", "build/leak.pem"]}"#;
// A build whose turn wrote nothing through `write_files`.
const REPORT_BARE: &str = r#"{"covered": ["REQ-001"], "written": []}"#;
// A token spelled as a symbolic link's target: the text a commit stores of the link.
const TOKEN: &str = "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

// A two-stem journey: a greeting and a farewell, grouped apart, drafted in
// one chunk, and sliced one stem apiece, so the plan is one wave of two.
const EXTRACT_PAIR: &str = r#"{"claims": [
    {"kind": "requirement", "id": "greeting.behaviour", "path": "docs/greeting.md#L3",
     "statement": "GET /greeting returns the static string 'hello'."},
    {"kind": "requirement", "id": "farewell.behaviour", "path": "docs/greeting.md#L7",
     "statement": "GET /farewell returns the static string 'bye'."}]}"#;
const GROUPING_PAIR: &str =
    r#"{"groups": [{"claims": [0], "classes": [[0]]}, {"claims": [1], "classes": [[1]]}]}"#;
const SPEC_PAIR: &str = r#"{"preamble": ["Two surfaces: a greeting and a farewell."],
    "requirements": [
    {"subject": "greeting.behaviour", "scenarios": [{"name": "Greeting requested",
     "given": ["the greeting surface is bound"], "when": "`/greeting` is requested",
     "then": "the response is `hello`"}]},
    {"subject": "farewell.behaviour", "scenarios": [{"name": "Farewell requested",
     "given": ["the farewell surface is bound"], "when": "`/farewell` is requested",
     "then": "the response is `bye`"}]}]}"#;
const SLICING_PAIR: &str = r#"{"preamble": [], "parts": [
    {"name": "greeting", "requirements": ["REQ-001"]},
    {"name": "farewell", "requirements": ["REQ-002"]}]}"#;
// The farewell slice writes a file of its own beside the greeting's.
const WRITE_FAREWELL: &str =
    r##"{"files": [{"path": "build/farewell.md", "content": "# Farewell\n"}]}"##;
const REPORT_FAREWELL: &str = r#"{"covered": ["REQ-002"], "written": ["build/farewell.md"]}"#;
// Both slices write `build/index.md`, each with its own line.
const WRITE_INDEX_GREETING: &str =
    r##"{"files": [{"path": "build/index.md", "content": "# Index\n\n- greeting\n"}]}"##;
const WRITE_INDEX_FAREWELL: &str =
    r##"{"files": [{"path": "build/index.md", "content": "# Index\n\n- farewell\n"}]}"##;
const REPORT_INDEX_GREETING: &str = r#"{"covered": ["REQ-001"], "written": ["build/index.md"]}"#;
const REPORT_INDEX_FAREWELL: &str = r#"{"covered": ["REQ-002"], "written": ["build/index.md"]}"#;
const RESOLVED_INDEX: &str = "# Index\n\n- greeting\n- farewell\n";
const MERGE_INDEX: &str = r##"{"files": [{"path": "build/index.md", "content": "# Index\n\n- greeting\n- farewell\n"}]}"##;

// A two-part journey where `greeting` holds two sub-stems (`morning` with two
// requirements and `evening` with one) and `farewell` holds one requirement:
// at the mock target's budget of 2, `greeting` cuts into two serial slices
// across two waves while `farewell` builds beside the first.
const EXTRACT_SERIAL: &str = r#"{"claims": [
    {"kind": "requirement", "id": "greeting.morning.behaviour", "path": "docs/greeting.md#L3",
     "statement": "GET /greeting/morning returns the static string 'good morning'."},
    {"kind": "requirement", "id": "greeting.morning.format", "path": "docs/greeting.md#L4",
     "statement": "Morning greetings are plain text."},
    {"kind": "requirement", "id": "greeting.evening.behaviour", "path": "docs/greeting.md#L5",
     "statement": "GET /greeting/evening returns the static string 'good evening'."},
    {"kind": "requirement", "id": "farewell.behaviour", "path": "docs/greeting.md#L7",
     "statement": "GET /farewell returns the static string 'bye'."}]}"#;
const GROUPING_SERIAL: &str = r#"{"groups": [
    {"claims": [0], "classes": [[0]]},
    {"claims": [1], "classes": [[1]]},
    {"claims": [2], "classes": [[2]]},
    {"claims": [3], "classes": [[3]]}]}"#;
const SPEC_SERIAL: &str = r#"{"preamble": ["Morning and evening greetings, and a farewell."],
    "requirements": [
    {"subject": "greeting.morning.behaviour", "scenarios": [{"name": "Morning greeting",
     "given": ["the greeting surface is bound"], "when": "`/greeting/morning` is requested",
     "then": "the response is `good morning`"}]},
    {"subject": "greeting.morning.format", "scenarios": [{"name": "Morning format",
     "given": ["the greeting surface is bound"], "when": "`/greeting/morning` is requested",
     "then": "the response is plain text"}]},
    {"subject": "greeting.evening.behaviour", "scenarios": [{"name": "Evening greeting",
     "given": ["the greeting surface is bound"], "when": "`/greeting/evening` is requested",
     "then": "the response is `good evening`"}]},
    {"subject": "farewell.behaviour", "scenarios": [{"name": "Farewell requested",
     "given": ["the farewell surface is bound"], "when": "`/farewell` is requested",
     "then": "the response is `bye`"}]}]}"#;
const SLICING_SERIAL: &str = r#"{"preamble": [], "parts": [
    {"name": "greeting", "requirements": ["REQ-001", "REQ-002", "REQ-003"]},
    {"name": "farewell", "requirements": ["REQ-004"]}]}"#;
const WRITE_GREETING_MORNING: &str =
    r##"{"files": [{"path": "build/greeting.md", "content": "# Greeting\n\n- morning\n"}]}"##;
const WRITE_GREETING_EVENING: &str = r##"{"files": [{"path": "build/greeting.md", "content": "# Greeting\n\n- morning\n- evening\n"}]}"##;
const REPORT_GREETING_MORNING: &str =
    r#"{"covered": ["REQ-001", "REQ-002"], "written": ["build/greeting.md"]}"#;
const REPORT_GREETING_EVENING: &str =
    r#"{"covered": ["REQ-003"], "written": ["build/greeting.md"]}"#;
const REPORT_FAREWELL_FOUR: &str = r#"{"covered": ["REQ-004"], "written": ["build/farewell.md"]}"#;
const REPORT_LEAK_EVENING: &str =
    r#"{"covered": ["REQ-003"], "written": ["build/greeting.md", "build/leak.pem"]}"#;

// The amendment journey over the one-slice revision: one brief revising the
// greeting, adding a farewell under a stem no slice holds, and prescribing
// the store behind it, so the run puts every turn an amend can put — the
// extract, the grouping, the spec draft beside the design turn the decision
// informs, and the slicing turn the new stem opens — in that order.
const DESCRIPTION_AMEND: &str = "acme:source@0.1.0=GET /greeting returns the static string \
                                 'hello, world'. GET /farewell returns the static string 'bye'. \
                                 Keep the farewell's phrasebook in PostgreSQL.";
const EXTRACT_AMEND: &str = r#"{"claims": [
    {"kind": "requirement", "id": "greeting.behaviour",
     "statement": "GET /greeting returns the static string 'hello, world'."},
    {"kind": "requirement", "id": "farewell.behaviour",
     "statement": "GET /farewell returns the static string 'bye'."},
    {"kind": "decision", "decision": "Keep the farewell's phrasebook in PostgreSQL."}]}"#;
// Indices 0 and 1 are the brief's requirements, 2 the standing greeting,
// pre-merged with the brief's by id and revised by it.
const GROUPING_AMEND: &str = r#"{"groups": [
    {"claims": [0, 2], "classes": [[0], [2]]},
    {"claims": [1], "classes": [[1]]}]}"#;
const SPEC_AMEND: &str = r#"{"preamble": [], "requirements": [
    {"subject": "greeting.behaviour", "scenarios": [{"name": "Greeting requested",
     "given": ["the greeting surface is bound"], "when": "`/greeting` is requested",
     "then": "the response is `hello, world`"}]},
    {"subject": "farewell.behaviour", "scenarios": [{"name": "Farewell requested",
     "given": ["the farewell surface is bound"], "when": "`/farewell` is requested",
     "then": "the response is `bye`"}]}]}"#;
// The overview's one paragraph reworded over both requirements, and the
// section the decision informs drafted where the base has none.
const DESIGN_AMEND: &str = r#"{"sections": [
    {"kind": "overview", "blocks": [{"text": "Two static endpoints: `GET /greeting` returning `'hello, world'` (`REQ-001`) and `GET /farewell` returning `'bye'` (`REQ-002`); no state or configuration is involved."}], "revised": [1]},
    {"kind": "apis", "blocks": [{"text": "The farewell's phrasebook is kept in a relational store."}], "revised": []}]}"#;
const SLICING_AMEND: &str = r#"{"parts": [
    {"name": "farewell", "requirements": ["REQ-002"], "types": [], "uses": [],
     "brief": ["Delivers the farewell beside the greeting."]}], "joins": [],
    "briefs": [{"part": "PART-001", "brief": ["Delivers the revised greeting, `hello, world`."]}]}"#;
// The greeting slice built again under the amended revision writes the
// revised greeting, so its merge changes the tree this time.
const WRITE_GREETING_AMEND: &str =
    r##"{"files": [{"path": "build/greeting.md", "content": "# Greeting\n\nhello, world\n"}]}"##;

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

    // Advances the `main` of the repository at `url` by one commit writing
    // `files`, through a clone of its own, and returns that commit.
    fn advanced(&self, name: &str, url: &str, files: &[(&str, &str)]) -> String {
        let work = self.root.path().join(name);
        self.run(self.root.path(), &["clone", "--quiet", url, name]);
        for (relative, contents) in files {
            fs::write(work.join(relative), contents).expect("writing the tree");
        }
        let commit = self.seal(&work, "next");
        self.run(&work, &["push", "--quiet", url, "HEAD:refs/heads/main"]);
        commit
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

    // The full commit message of `commit`.
    fn message(&self, at: &Path, commit: &str) -> String {
        self.run(at, &["log", "-1", "--format=%B", commit])
    }

    // The commit `HEAD` resolves to.
    fn head(&self, at: &Path) -> String {
        self.run(at, &["rev-parse", "HEAD"])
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

    // The `specify --apply` run over the mock source under `model`, the
    // project's `emery.toml` read for the `[target]` the seal lands in.
    async fn applied(&self, backends: &Bundle, model: &ScriptedModel) -> Run {
        let run = self.run(&["specify", SOURCE, "--config", "--apply"], backends, model).await;
        assert_ok(&run);
        model.assert_exhausted();
        run
    }

    // The engine over these roots, the `acme` namespace routed to the
    // scratch registry.
    fn deployment(&self, args: &[&str]) -> Deployment {
        self.unrouted(args).registries(local_registry_toml(self.registry.path()))
    }

    // The engine over these roots routing no namespace, as the binary routes
    // no `acme`.
    fn unrouted(&self, args: &[&str]) -> Deployment {
        real::deployment(&self.project, &self.store, args)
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

// The revision id a `specify`, `apply`, or `build` run reports on its first line.
fn revision_of(run: &Run) -> String {
    let first = run.stdout.lines().next().unwrap_or_default();
    first
        .strip_prefix("staged candidate ")
        .or_else(|| first.strip_prefix("sealed revision "))
        .or_else(|| first.strip_prefix("built revision "))
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no revision line: {}", run.stdout))
        .to_owned()
}

// The amendment id an `amend` run reports on its first line.
fn amendment_of(run: &Run) -> String {
    run.stdout
        .strip_prefix("staged amendment ")
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no amendment line: {}", run.stdout))
        .to_owned()
}

// The revision id an `amend --apply` run reports on its indented seal line.
fn sealed_of(run: &Run) -> String {
    run.stdout
        .lines()
        .find_map(|line| line.trim_start().strip_prefix("sealed revision "))
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("no seal line: {}", run.stdout))
        .to_owned()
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

// The specify script: the mock source's one extract turn, then the engine's
// spec and design drafts; one stem plans with no turn spent.
fn specifying() -> ScriptedModel {
    ScriptedModel::answering([EXTRACT_ANSWER, SPEC_ANSWER, DESIGN_ANSWER])
}

// The two-stem specify script: the extract, the grouping the model judges
// across two stems, the spec and design drafts, and the slicing.
fn specifying_pair() -> ScriptedModel {
    ScriptedModel::answering([EXTRACT_PAIR, GROUPING_PAIR, SPEC_PAIR, DESIGN_ANSWER, SLICING_PAIR])
}

// The two-part specify script whose `greeting` part holds three requirements
// across two sub-stems, so the mock target's budget of 2 cuts it into two
// serial slices.
fn specifying_serial() -> ScriptedModel {
    ScriptedModel::answering([
        EXTRACT_SERIAL,
        GROUPING_SERIAL,
        SPEC_SERIAL,
        DESIGN_ANSWER,
        SLICING_SERIAL,
    ])
}

// The amend script: the mock source's one extract turn over the brief, the
// grouping against the standing greeting, the spec draft and the design
// turn the decision informs, which the engine puts together and the host
// answers in that order, then the slicing turn the new stem opens.
fn amending() -> ScriptedModel {
    ScriptedModel::answering([
        EXTRACT_AMEND,
        GROUPING_AMEND,
        SPEC_AMEND,
        DESIGN_AMEND,
        SLICING_AMEND,
    ])
}

// The build script over the one-slice plan: the mock target's build turn,
// writing the greeting through `write_files`, then its verify turn over the
// integrated tree.
fn building() -> ScriptedModel {
    ScriptedModel::answering([REPORT_ANSWER, VERDICT_ANSWER])
        .calling(0, [("write_files", WRITE_GREETING)])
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

// The one-slice journey up to its build: both mocks stored, and the project
// specified with its revision sealed as the root commit of the repository
// the engine creates. Returns the roots, the backends, and that commit.
async fn specified() -> (Roots, Bundle, String) {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    roots.applied(&backends, &specifying()).await;
    let base = roots.git.result(&roots.repo());
    (roots, backends, base)
}

// The journey through its first build: both mocks stored, the project
// specified and sealed, the plan built onto the result branch. Returns the
// roots, the backends, the revision, and the base the build started from.
async fn built() -> (Roots, Bundle, String, String) {
    let (roots, backends, base) = specified().await;
    let model = building();
    let run = emery(roots.deployment(&["build"]), &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let seen = model.seen();
    assert!(
        seen[0].messages[0].starts_with(
            "Build slice 1 of 1 of part `greeting` (PART-001) as SLICE-001, bound to adapter \
             `acme:target`.\n\n"
        ),
        "{}",
        seen[0].messages[0]
    );
    let revision = revision_of(&run);
    (roots, backends, revision, base)
}

// --- the store ---

// A release the store holds is the adapter: nothing is fetched, the file is
// read, and the run proceeds through every turn to a staged candidate, which
// `show --staged` reads with no repository named and `apply` seals as the
// root commit of the repository the engine creates for a new target, its
// result branch pointed there, as the revision `show` reads.
#[tokio::test]
async fn specify_stored() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    let model = specifying();

    let run = emery(roots.deployment(&["specify", SOURCE]), &backends, &model).await;

    assert_ok(&run);
    assert!(run.stdout.starts_with("staged candidate "), "{}", run.stdout);
    assert!(run.stdout.ends_with("nothing sealed; `emery apply` seals it\n"), "{}", run.stdout);
    model.assert_exhausted();
    assert_eq!(roots.stored_files(), [stored_name(SOURCE)], "the store is read, never written");
    let candidate = revision_of(&run);

    // the candidate is what `show --staged` reads; nothing is sealed yet
    let idle = ScriptedModel::default();
    let shown = emery(roots.deployment(&["show", "spec", "--staged"]), &backends, &idle).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains("### Requirement: greeting.behaviour"), "{}", shown.stdout);
    roots.targeted();
    let run =
        emery(roots.deployment(&["--format", "json", "show", "spec"]), &backends, &idle).await;
    let envelope = refused(&run, 2, "spec-not-generated");
    assert_message(&envelope, &format!("candidate `{candidate}` is staged and not sealed"));

    // apply seals it as the created repository's root commit
    let run = emery(roots.deployment(&["apply"]), &backends, &idle).await;
    assert_ok(&run);
    let repo = roots.repo();
    let sealed = roots.git.result(&repo);
    assert_eq!(
        run.stdout,
        format!(
            "sealed revision {candidate} on {BRANCH} at {}\n  repository ./{TARGET_REPO}\n",
            &sealed[..8]
        )
    );
    assert_eq!(roots.git.subject(&repo, &sealed), format!("Revision {candidate}"));
    assert_eq!(roots.git.run(&repo, &["rev-list", "--max-parents=0", BRANCH]), sealed);
    assert_eq!(
        roots.git.run(&repo, &["ls-tree", "-r", "--name-only", &sealed]),
        "spec/design.json\nspec/plan.json\nspec/spec.json"
    );
    assert_eq!(roots.git.branches(&repo), [BRANCH.to_owned(), "main".to_owned()]);
    assert!(
        !roots.git.branches(&repo).iter().any(|branch| branch.contains(&candidate)),
        "no branch is named for the revision"
    );
    assert!(roots.project.read("spec/spec.json").is_none(), "nothing lands in the project");
    let shown = emery(roots.deployment(&["show", "spec"]), &backends, &idle).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains("### Requirement: greeting.behaviour"), "{}", shown.stdout);
    let run = emery(
        roots.deployment(&["--format", "json", "show", "spec", "--staged"]),
        &backends,
        &idle,
    )
    .await;
    refused(&run, 2, "nothing-staged");
}

// --- the specification in the repository ---

// A candidate stands staged until `apply` seals it: a build reads the
// sealed revision alone and is refused naming the candidate it did not
// read, a second `specify` replaces the candidate, nothing is created
// throughout, and the seal is one root commit under a message a later run
// reads back as the revision's.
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
    let first = revision_of(&run);
    assert!(run.stdout.ends_with("nothing sealed; `emery apply` seals it\n"), "{}", run.stdout);
    assert!(!repo.exists(), "nothing is created until the seal");

    // a build reads the sealed revision alone, and names the candidate it did not read
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    let envelope = refused(&run, 2, "spec-not-generated");
    assert_message(
        &envelope,
        &format!(
            "no specification revision is current for target `target`: `./{TARGET_REPO}` has no \
             commit; candidate `{first}` is staged and not sealed"
        ),
    );
    assert_hint(&envelope, "run `emery apply`");

    // a second run replaces the candidate, which `show --staged` reads
    let model = specifying_pair();
    let run = roots.run(&["specify", SOURCE, "--config"], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let second = revision_of(&run);
    assert_ne!(second, first, "two parts draft another candidate");
    let shown = roots.run_idle(&["show", "plan", "--staged"], &backends).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains(&format!("revision: {second}\n")), "{}", shown.stdout);
    assert!(shown.stdout.contains("## Part: farewell"), "{}", shown.stdout);
    assert!(!repo.exists(), "still nothing is created");

    // the seal is one root commit, the branch on it, under the revision's message
    let run = roots.run_idle(&["apply"], &backends).await;
    assert_ok(&run);
    let sealed = roots.git.result(&repo);
    let message = roots.git.message(&repo, &sealed);
    assert_eq!(
        RevisionMessage::parse(&message),
        Some(RevisionMessage {
            revision: second.clone(),
            parent: None,
            base: None,
            summary: None,
        }),
        "{message}"
    );
    let shown = roots.run_idle(&["show", "plan"], &backends).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains("## Part: farewell"), "{}", shown.stdout);
}

// The candidate a `specify` run naming its sources on the command line
// stages, so bound to no target, by id.
async fn unbound(roots: &Roots, backends: &Bundle) -> String {
    let model = specifying();
    let run = roots.run(&["specify", SOURCE], backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    revision_of(&run)
}

// A seal that stopped before its branch moved leaves the created
// repository's head at the candidate's root commit with no result branch:
// `apply` of that candidate again seals nothing and points the branch
// there. A head holding the same documents over a parent is no such seal,
// and is refused as a target that is not new, no branch created.
#[tokio::test]
async fn apply_resumed() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    let candidate = unbound(&roots, &backends).await;
    roots.targeted();
    let repo = roots.repo();
    roots.git.run(roots.project.path(), &["init", "--quiet", TARGET_REPO]);
    let lock = repo.join(format!(".git/refs/heads/{BRANCH}.lock"));
    fs::create_dir_all(lock.parent().unwrap()).expect("creating the ref directory");
    fs::write(&lock, "").expect("holding the result branch lock");
    let interrupted = roots.run_idle(&["apply"], &backends).await;
    assert_ne!(interrupted.status.code(), 0, "the result branch cannot be created");
    let sealed = roots.git.head(&repo);
    assert_eq!(roots.git.revision_at(&repo, &sealed), candidate);
    assert_eq!(roots.git.branches(&repo), ["main"]);
    fs::remove_file(lock).expect("releasing the result branch lock");

    let run = roots.run_idle(&["apply"], &backends).await;

    assert_ok(&run);
    assert_eq!(roots.git.result(&repo), sealed, "the branch points at the root seal");
    assert_eq!(roots.git.run(&repo, &["rev-list", "--count", "--all"]), "1", "nothing sealed");
    assert_eq!(
        run.stdout,
        format!(
            "sealed revision {candidate} on {BRANCH} at {}\n  repository ./{TARGET_REPO}\n  diff \
             vs {candidate}: none (byte-stable)\n",
            &sealed[..8]
        )
    );

    // a newly drafted identical candidate does not own the completed seal
    assert_eq!(unbound(&roots, &backends).await, candidate);
    let run = roots.run_idle(&["--format", "json", "apply"], &backends).await;
    refused(&run, 1, "spec-legacy");
    assert_eq!(roots.git.result(&repo), sealed);

    // the head holds the same documents over a parent, with no branch
    let forged = roots.git.forged(&repo, Some(&sealed), "Copy the specification");
    roots.git.run(&repo, &["reset", "--quiet", "--hard", &forged]);
    roots.git.run(&repo, &["branch", "-D", BRANCH]);
    let run = roots.run_idle(&["--format", "json", "apply"], &backends).await;

    refused(&run, 1, "spec-legacy");
    assert_eq!(roots.git.branches(&repo), ["main".to_owned()], "no branch is created");
    let run = roots.run_idle(&["--format", "json", "show", "spec", "--staged"], &backends).await;
    assert_ok(&run);
}

// `apply`, and `specify --apply`, need the repository the specification
// lives in: with no `[target]` both are refused before anything loads or
// is staged, and the hint names the table.
#[tokio::test]
async fn apply_target_required() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;

    let run = roots.run_idle(&["--format", "json", "apply"], &backends).await;

    let envelope = refused(&run, 1, "build-target-required");
    assert_message(
        &envelope,
        "the specification has no repository to live in: `emery apply` needs a `[target]` table \
         naming one",
    );
    assert_hint(&envelope, "add a `[target]` table");

    // a run naming its sources on the command line reads no file, so it knows
    // no target, and the hint says to pass `--config`
    let run = roots.run_idle(&["--format", "json", "specify", SOURCE, "--apply"], &backends).await;
    let envelope = refused(&run, 1, "build-target-required");
    assert_message(&envelope, "`emery specify --apply` needs a `[target]` table");
    assert_hint(&envelope, "pass `--config`");
    let run = roots.run_idle(&["--format", "json", "show", "spec", "--staged"], &backends).await;
    refused(&run, 2, "nothing-staged");
}

// Once the result branch exists its tip is current, wherever the checkout
// stands: a checkout behind it reads the tip; one holding commits the tip
// lacks is refused `checkout-ahead` by every verb that would change the
// target, naming both refs and both commits, while `show` still reads the
// tip; and the operator's conditional move of the branch onto the checkout
// is what adopts it. No verb moves `HEAD`, and deleting the engine's
// storage changes none of it.
#[tokio::test]
async fn checkout_ahead() {
    let (roots, backends, sealed) = specified().await;
    let repo = roots.repo();
    let reflog = roots.git.reflog(&repo);
    assert_eq!(roots.git.head(&repo), sealed, "the created repository's checkout is the root");

    // the operator takes the result onto their line and commits beyond it
    fs::write(repo.join("notes.md"), "later\n").expect("writing a note");
    let ahead = roots.git.committed(&repo, "notes.md", "notes");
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
                 result branch `{BRANCH}` is at `{sealed}`; nothing was changed"
            ),
        );
        assert_hint(&envelope, "git update-ref refs/heads/emery/<target>");
    }
    assert_eq!(roots.git.result(&repo), sealed, "the branch stands");
    assert_eq!(roots.git.head(&repo), ahead, "the checkout stands");

    // over storage of its own, as a cleared `.emery/storage` is, the branch alone decides
    let fresh = roots.backends().await;
    let run = roots.run_idle(&["--format", "json", "build"], &fresh).await;
    refused(&run, 1, "checkout-ahead");

    // the operator selects the checkout's commit, conditionally on the tip
    roots.git.run(&repo, &["update-ref", &format!("refs/heads/{BRANCH}"), &ahead, &sealed]);
    let model = building();
    let run = roots.run(&["build"], &fresh, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let head = roots.git.result(&repo);
    assert_eq!(roots.git.run(&repo, &["show", &format!("{head}:notes.md")]), "later");
    assert_eq!(roots.git.run(&repo, &["show", &format!("{head}:build/greeting.md")]), "# Greeting");
    assert_eq!(roots.git.head(&repo), ahead, "the build moves the branch, never `HEAD`");
    let mut moved = reflog.clone();
    moved.insert_str(0, &format!("{ahead} commit: notes\n"));
    assert_eq!(roots.git.reflog(&repo), moved, "the operator's commit is the one `HEAD` move");
}

// A checkout whose line and the result branch's each hold commits the other
// lacks is refused `checkout-diverged`, naming both; once the operator
// integrates both lines on their own branch and selects that commit, the
// build continues from it.
#[tokio::test]
async fn checkout_diverged() {
    let (roots, backends, _, sealed) = built().await;
    let repo = roots.repo();
    let tip = roots.git.result(&repo);

    // a line of the operator's own, off the root and not through the tip
    fs::write(repo.join("notes.md"), "theirs\n").expect("writing a note");
    let theirs = roots.git.committed(&repo, "notes.md", "notes");
    assert_ne!(theirs, tip);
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
    let shown = roots.run_idle(&["show", "spec"], &backends).await;
    assert_ok(&shown);

    // both lines integrated, the merge selected, the run builds nothing new
    roots.git.run(&repo, &["merge", "--quiet", "--no-edit", BRANCH]);
    let merged = roots.git.head(&repo);
    assert_eq!(roots.git.run(&repo, &["rev-parse", "HEAD^2"]), tip);
    roots.git.run(&repo, &["update-ref", &format!("refs/heads/{BRANCH}"), &merged, &tip]);
    let run = roots.run_idle(&["build"], &backends).await;
    assert_ok(&run);
    assert!(run.stdout.contains("\n  resumed: SLICE-001\n"), "{}", run.stdout);
    assert!(run.stdout.contains(&format!("\n  base {merged}\n")), "{}", run.stdout);
    assert_eq!(roots.git.result(&repo), merged);
    assert_eq!(roots.git.run(&repo, &["rev-list", "--max-parents=0", BRANCH]), sealed);
}

#[tokio::test]
async fn orphan_with_result() {
    let (roots, backends, _, _) = built().await;
    let repo = roots.repo();
    let result = roots.git.result(&repo);
    roots.git.run(&repo, &["switch", "--orphan", "empty"]);

    assert_ok(&roots.run_idle(&["show", "spec"], &backends).await);
    let run = roots.run_idle(&["build"], &backends).await;
    assert_ok(&run);
    assert!(run.stdout.contains("\n  resumed: SLICE-001\n"), "{}", run.stdout);
    assert_eq!(roots.git.result(&repo), result);
    assert_eq!(roots.git.run(&repo, &["symbolic-ref", "HEAD"]), "refs/heads/empty");
    assert!(!roots.git.branches(&repo).contains(&"empty".to_owned()));
}

// A target holding a grammar 10 revision is not new however much of its
// history Emery wrote: its seal, a build's slice trailers, and a verify that
// passed are no evidence of a grammar 11 pair, so a further `specify` is
// refused `spec-legacy` before any adapter loads, naming the revision, and
// the hint keeps the target amendable.
#[tokio::test]
async fn specify_over_built() {
    let (roots, backends, first, sealed) = built().await;
    let repo = roots.repo();
    let built_head = roots.git.result(&repo);
    let reflog = roots.git.reflog(&repo);
    assert!(
        roots.git.message(&repo, &built_head).contains(&format!("Revision: {first}")),
        "the build sealed its slice under the revision's trailers"
    );

    for argv in [
        vec!["--format", "json", "specify", SOURCE, "--config"],
        vec!["--format", "json", "specify", SOURCE, "--config", "--apply"],
    ] {
        let run = roots.run_idle(&argv, &backends).await;
        let envelope = refused(&run, 1, "spec-legacy");
        assert_message(
            &envelope,
            &format!(
                "result branch `{BRANCH}` at `{built_head}` holds grammar 10 revision `{first}`"
            ),
        );
        assert_hint(&envelope, "emery amend");
        assert!(!envelope["hint"].as_str().unwrap_or("").contains("--fresh"), "{envelope}");
    }
    assert_eq!(roots.git.result(&repo), built_head, "the branch stands");
    assert_eq!(roots.git.reflog(&repo), reflog, "`HEAD` never moves");
    assert_eq!(roots.git.head(&repo), sealed);
    let run = roots.run_idle(&["--format", "json", "show", "spec", "--staged"], &backends).await;
    refused(&run, 2, "nothing-staged");
}

// The staged block an amend over the built revision prints, up to the line
// that says what became of the amendment.
fn amend_block(amendment: &str, parent: &str, over: &str) -> String {
    format!(
        "staged amendment {amendment}\n  base {parent} at {}\n  1 added, 1 changed, 0 retired, 0 \
         conflict, 0 unchanged\n  stems: farewell, greeting\n  design: overview, apis\n  parts: \
         greeting, farewell (new)\n",
        &over[..8]
    )
}

// What `apply` prints sealing the amendment as `revision` over `parent`.
fn amend_seal(indent: &str, revision: &str, parent: &str, commit: &str) -> String {
    format!(
        "{indent}sealed revision {revision} on {BRANCH} at {}\n{indent}  amends {parent}\n",
        &commit[..8]
    )
}

// Holds the repository to the amendment sealed as `revision` over the built
// `parent`, whose build left the result branch at `over`: the branch is one
// commit over `over`, its tree the three documents of the amended revision
// over the code the parent's build sealed, its message the parent and the
// summary trailers, the checkout at `base` untouched, and `show spec`
// reading the amended specification under the parent.
async fn assert_amended(
    roots: &Roots, backends: &Bundle, base: &str, parent: &str, over: &str, revision: &str,
) {
    let repo = roots.repo();
    let sealed = roots.git.result(&repo);
    assert_eq!(
        roots.git.run(&repo, &["rev-parse", &format!("{sealed}~1")]),
        over,
        "the amendment is sealed over the branch's built head"
    );
    assert_eq!(
        roots.git.run(&repo, &["diff", "--name-only", over, &sealed]),
        "spec/design.json\nspec/plan.json\nspec/spec.json",
        "the three documents and nothing else"
    );
    assert_eq!(
        roots.git.run(&repo, &["show", &format!("{sealed}:build/greeting.md")]),
        "# Greeting",
        "the tree holds the code the parent's build sealed"
    );
    let message = roots.git.message(&repo, &sealed);
    assert_eq!(
        RevisionMessage::parse(&message),
        Some(RevisionMessage {
            revision: revision.to_owned(),
            parent: Some(parent.to_owned()),
            base: Some(over.to_owned()),
            summary: Some(Summary {
                added: 1,
                changed: 1,
                retired: 0,
                parts: vec![
                    PartSummary {
                        id: "PART-001".parse().expect("a part id"),
                        name: "greeting".to_owned(),
                        class: PartClass::Changed,
                    },
                    PartSummary {
                        id: "PART-002".parse().expect("a part id"),
                        name: "farewell".to_owned(),
                        class: PartClass::Added,
                    },
                ],
            }),
        }),
        "{message}"
    );
    let parent_trailer = format!("Parent: {parent}");
    for trailer in [
        parent_trailer.as_str(),
        "Added: 1",
        "Changed: 1",
        "Retired: 0",
        "Parts: PART-001 greeting changed, PART-002 farewell added",
    ] {
        assert!(message.contains(trailer), "`{trailer}` in: {message}");
    }
    assert_eq!(roots.git.branches(&repo), [BRANCH.to_owned(), "main".to_owned()]);
    assert_eq!(roots.git.head(&repo), base, "the checkout is untouched");

    // the amended specification is the current revision, under its parent;
    // the Markdown projection carries no parent line
    let shown = roots.run_idle(&["--format", "json", "show", "spec"], backends).await;
    assert_ok(&shown);
    let envelope: Value = serde_json::from_str(&shown.stdout).expect("the show envelope");
    assert_eq!(envelope["revision"], revision);
    assert_eq!(envelope["document"]["parent"], parent, "{envelope}");
    assert_eq!(envelope["document"]["requirements"].as_array().map(Vec::len), Some(2));
    let shown = roots.run_idle(&["show", "spec"], backends).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains(&format!("revision: {revision}\n")), "{}", shown.stdout);
    assert!(shown.stdout.contains("### Requirement: greeting.behaviour"), "{}", shown.stdout);
    assert!(shown.stdout.contains("### Requirement: farewell.behaviour"), "{}", shown.stdout);
    assert!(shown.stdout.contains("the response is `hello, world`"), "{}", shown.stdout);
    let shown = roots.run_idle(&["show", "design"], backends).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains("## APIs and integrations"), "{}", shown.stdout);
    let shown = roots.run_idle(&["show", "plan"], backends).await;
    assert_ok(&shown);
    assert!(shown.stdout.contains("## Part: greeting\n\nID: PART-001\n"), "{}", shown.stdout);
    assert!(shown.stdout.contains("## Part: farewell\n\nID: PART-002\n"), "{}", shown.stdout);
    let shown = roots.run_idle(&["show", "schedule"], backends).await;
    assert_ok(&shown);
    assert!(
        shown.stdout.contains(
            "# Schedule\n\nBudget: 2 (adapter)\nWaves: [SLICE-001, SLICE-002]\n\n## Slice: \
             greeting\n\nID: SLICE-001\nPart: PART-001 (1/1)\nWave: 1\nRequirements: [REQ-001]\n\n\
             ## Slice: farewell\n\nID: SLICE-002\nPart: PART-002 (1/1)\nWave: 1\nRequirements: \
             [REQ-002]\n"
        ),
        "{}",
        shown.stdout
    );
    let run = roots.run_idle(&["--format", "json", "show", "amendment"], backends).await;
    refused(&run, 2, "nothing-staged");
}

// Builds the amended `revision` over the parent's built tree: the layout is
// held, so nothing is initialised and no slice is resumed, since the
// parent's merges name another revision; both slices are built in one wave
// over the `Revision` commit and merged, the greeting's merge changing the
// file the parent's build sealed, and the branch moves to the verified wave
// with the amended documents still in its tree.
async fn assert_rebuilt(roots: &Roots, backends: &Bundle, base: &str, revision: &str) {
    let repo = roots.repo();
    let project = repo.as_path();
    let label = BRANCH;
    let sealed = roots.git.result(project);

    // one build at a time, so the turns arrive in slice order
    let model = ScriptedModel::answering([REPORT_ANSWER, REPORT_FAREWELL, VERDICT_ANSWER])
        .calling(0, [("write_files", WRITE_GREETING_AMEND)])
        .calling(1, [("write_files", WRITE_FAREWELL)]);
    let run = roots.run(&["build", "--jobs", "1"], backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(revision_of(&run), revision);
    assert!(
        run.stdout.contains(
            "\n  plan: 2 parts in 1 wave; budget 2 (adapter): 2 slices in 1 wave, widest 2\n"
        ),
        "{}",
        run.stdout
    );
    assert!(run.stdout.contains(&format!("\n  base {base}\n")), "{}", run.stdout);
    assert!(!run.stdout.contains("initialised"), "the layout is held: {}", run.stdout);
    assert!(!run.stdout.contains("resumed:"), "the parent's slices are not this revision's");
    assert!(!run.stdout.contains("candidate"), "nothing stands staged: {}", run.stdout);
    assert!(run.stdout.contains("\n  wave 1: 2 slices verified at "), "{}", run.stdout);
    let head = roots.git.result(project);
    assert!(
        run.stdout.ends_with(&format!("  result branch {label} at {head}\n")),
        "{}",
        run.stdout
    );
    assert_eq!(
        roots
            .git
            .run(project, &["log", "--first-parent", "--format=%s", &format!("{sealed}..{label}")]),
        "SLICE-002 farewell\nSLICE-001 greeting",
        "one merge per slice over the amended revision"
    );
    let first_merge = roots.git.message(project, &format!("{label}~1"));
    assert!(first_merge.contains("Slice: SLICE-001\nPart: PART-001\n"), "{first_merge}");
    assert!(first_merge.contains("Budget: 2\nRequirements: REQ-001\n"), "{first_merge}");
    let second_merge = roots.git.message(project, label);
    assert!(second_merge.contains("Slice: SLICE-002\nPart: PART-002\n"), "{second_merge}");
    assert!(second_merge.contains("Budget: 2\nRequirements: REQ-002\n"), "{second_merge}");
    assert_eq!(
        roots.git.run(project, &["show", &format!("{label}:build/greeting.md")]),
        "# Greeting\n\nhello, world"
    );
    assert_eq!(
        roots.git.run(project, &["show", &format!("{label}:build/farewell.md")]),
        "# Farewell"
    );
    assert_eq!(
        roots.git.run(project, &["diff", "--name-only", &sealed, label]),
        "build/farewell.md\nbuild/greeting.md",
        "the documents stand as the seal wrote them"
    );
    assert_eq!(
        roots.git.run(project, &["ls-tree", "--name-only", &format!("{label}:spec")]),
        "design.json\nplan.json\nspec.json"
    );
    assert_eq!(roots.git.head(project), base);
    assert!(
        !roots.project.path().join(".emery/vcs/integration").exists(),
        "the working copy is removed"
    );
}

// The amendment journey: over a built revision, `amend` extracts the brief
// through the mock source, matches it against the standing greeting, drafts
// the revised and added requirements, redrafts the design over the
// decision, slices the new stem, and stages the amendment, which `show
// amendment` renders; `apply` seals it as the next revision over the result
// branch's built head, carrying the parent and the summary in its message;
// `show spec` reads it under the parent; and the build that follows builds
// every slice of it over the parent's code with the layout held.
#[tokio::test]
async fn amend_applied_built() {
    let (roots, backends, parent, base) = built().await;
    let repo = roots.repo();
    let over = roots.git.result(&repo);

    let model = amending();
    let run = roots
        .run(&["amend", "--description", DESCRIPTION_AMEND, "--config"], &backends, &model)
        .await;

    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(
        model.lent(),
        [const { None }; 5],
        "the extract over an inline brief lends nothing, and the engine's four turns none"
    );
    let amendment = amendment_of(&run);
    assert_eq!(
        run.stdout,
        format!(
            "{}  nothing sealed; `emery show amendment` reviews it\n",
            amend_block(&amendment, &parent, &over)
        )
    );
    assert_eq!(roots.git.result(&repo), over, "nothing is sealed yet");

    // the staged amendment is what `show amendment` renders, and what a
    // specify must not displace
    let shown = roots.run_idle(&["show", "amendment"], &backends).await;
    assert_ok(&shown);
    let base_line = format!("Base: {parent} at {over}\n");
    for fragment in [
        "# Amendment\n\n",
        base_line.as_str(),
        "1 added, 1 changed, 0 retired, 0 conflict, 0 unchanged",
        "## Added\n\n### Requirement: farewell.behaviour\n\nID: REQ-002\n",
        "## Changed\n\n### Requirement: greeting.behaviour\n\nID: REQ-001\n",
        "Before: GET /greeting returns the static string 'hello'.\n\nAfter: GET /greeting \
         returns the static string 'hello, world'.",
        "## Design\n\nChanged: Overview; added: APIs and integrations.\n",
        "## Plan\n\n### Part: greeting [changed]\n\nID: PART-001\n",
        "Delivers the revised greeting, `hello, world`.\n\n### Part: farewell [added]\n\nID: \
         PART-002\n",
    ] {
        assert!(shown.stdout.contains(fragment), "`{fragment}` in: {}", shown.stdout);
    }
    let run = roots.run_idle(&["--format", "json", "specify", SOURCE, "--config"], &backends).await;
    let envelope = refused(&run, 1, "amendment-pending");
    assert_message(&envelope, &format!("amendment `{amendment}` is staged"));
    assert_hint(&envelope, "emery show amendment");

    // apply seals it over the parent's built head as the next revision
    let run = roots.run_idle(&["apply"], &backends).await;
    assert_ok(&run);
    let revision = revision_of(&run);
    assert_ne!(revision, parent);
    let sealed = roots.git.result(&repo);
    assert_eq!(
        run.stdout,
        format!(
            "{}  repository ./{TARGET_REPO}\n  diff vs {parent}: spec +1 -0 ~1, design +1 -0 \
             ~1, plan +1 -0 ~1\n",
            amend_seal("", &revision, &parent, &sealed)
        )
    );
    assert_amended(&roots, &backends, &base, &parent, &over, &revision).await;
    let run = roots.run_idle(&["--format", "json", "apply"], &backends).await;
    refused(&run, 2, "nothing-staged");

    assert_rebuilt(&roots, &backends, &base, &revision).await;
}

// `amend --apply` stages and seals in one run: the staged block is printed
// over the seal lines with no `diff vs` line, the repository is as `apply`
// leaves it, nothing stands staged after it, and the build that follows is
// the same. The scripted suite proves `proposal-stale`; here the target
// cannot move between the stage and the seal.
#[tokio::test]
async fn amend_apply_runtime() {
    let (roots, backends, parent, base) = built().await;
    let repo = roots.repo();
    let over = roots.git.result(&repo);

    let model = amending();
    let run = roots
        .run(
            &["amend", "--description", DESCRIPTION_AMEND, "--config", "--apply"],
            &backends,
            &model,
        )
        .await;

    assert_ok(&run);
    model.assert_exhausted();
    let revision = sealed_of(&run);
    assert_ne!(revision, parent);
    let sealed = roots.git.result(&repo);
    let amendment = amendment_of(&run);
    assert_eq!(
        run.stdout,
        format!(
            "{}{}",
            amend_block(&amendment, &parent, &over),
            amend_seal("  ", &revision, &parent, &sealed)
        )
    );
    assert_amended(&roots, &backends, &base, &parent, &over, &revision).await;

    // nothing stands staged after the seal
    let run = roots.run_idle(&["--format", "json", "apply"], &backends).await;
    let envelope = refused(&run, 2, "nothing-staged");
    assert_hint(&envelope, "run `emery specify <adapter>...` to stage a candidate");

    assert_rebuilt(&roots, &backends, &base, &revision).await;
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

// An unborn project is not a destination for a root seal. Even a source
// that cannot load must get the target refusal first. The suggested target
// must accept the original unbound candidate without another drafting run.
#[tokio::test]
async fn checkout_unborn() {
    let roots = Roots::new();
    let project = roots.project.path();
    roots.git.run(project, &["init", "--quiet"]);
    roots.checkout_targeted();
    roots.project.write("notes.txt", "operator's work\n");
    roots.git.run(project, &["add", "notes.txt"]);
    let backends = roots.backends().await;
    let hint = "omit `repository` from `[target]`";

    let run = roots.run_idle(&["--format", "json", "specify", SOURCE, "--config"], &backends).await;
    assert_hint(&refused(&run, 1, "base-not-sealed"), hint);
    let run = roots.run_idle(&["--format", "json", "show", "spec", "--staged"], &backends).await;
    refused(&run, 2, "nothing-staged");

    roots.stored(SOURCE, MOCK_SOURCE);
    let candidate = unbound(&roots, &backends).await;
    for args in [
        &["--format", "json", "specify", SOURCE, "--config", "--apply"][..],
        &["--format", "json", "apply"],
    ] {
        let run = roots.run_idle(args, &backends).await;
        assert_hint(&refused(&run, 1, "base-not-sealed"), hint);
    }
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    assert_hint(&refused(&run, 2, "spec-not-generated"), hint);

    roots.targeted();
    let run = roots.run_idle(&["apply"], &backends).await;
    assert_ok(&run);
    let repo = roots.repo();
    assert_eq!(roots.git.revision_at(&repo, &roots.git.result(&repo)), candidate);
    assert!(roots.git.branches(project).is_empty(), "the project still has no commit");
    assert_eq!(roots.git.run(project, &["diff", "--cached", "--name-only"]), "notes.txt");
    assert!(!project.join("spec").exists(), "nothing was written to the checkout");
}

// A project checkout holding code and no pair is no new target: `specify`
// naming it is refused `target-unmanaged` before any adapter loads, and a
// candidate staged without it is refused the same at `apply`, which seals
// nothing. A `spec/` of the operator's own there is refused
// `spec-ambiguous`, naming what it holds.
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

    let model = specifying();
    let run = roots.run(&["specify", SOURCE], &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    let candidate = revision_of(&run);
    let run = roots.run_idle(&["--format", "json", "apply"], &backends).await;
    refused(&run, 1, "target-unmanaged");
    assert_eq!(roots.git.branches(project), ["main"], "nothing is sealed");
    assert_eq!(roots.git.head(project), base);
    let shown = roots.run_idle(&["show", "spec", "--staged"], &backends).await;
    assert!(shown.stdout.contains(&format!("revision: {candidate}\n")), "it stays staged");

    // the operator's own `spec/`
    roots.project.write("spec/notes.md", "the operator's\n");
    let base = roots.git.seal(project, "notes");
    for argv in
        [vec!["--format", "json", "apply"], vec!["--format", "json", "specify", SOURCE, "--config"]]
    {
        let run = roots.run_idle(&argv, &backends).await;
        let envelope = refused(&run, 1, "spec-ambiguous");
        assert_message(
            &envelope,
            &format!("`spec/` at commit `{base}` holds `notes.md` and no specification pair"),
        );
    }
    assert_eq!(roots.git.branches(project), ["main"], "nothing is sealed");
}

// A stored target initialises the integration working copy with its
// layout, sealed as `Initialise` over the revision `apply` sealed as the
// created repository's root commit, builds the committed plan's one
// slice through its turn's `write_files` into a working copy of its own cut
// from that commit, verifies the integrated tree through a second turn, and
// the result branch holds one merge commit over the initialised tree whose
// message carries the trailers a later run reads; the checkout itself is
// untouched.
#[tokio::test]
async fn build_merged() {
    let (roots, backends, base) = specified().await;
    let repo = roots.repo();
    let project = repo.as_path();
    let mount = roots.project.path();
    let sealed = roots.git.result(project);

    let model = building();
    let run = emery(roots.deployment(&["build"]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let lent = model.lent();
    let [build, verify] = lent.as_slice() else {
        panic!("a build turn, then a verify turn: {lent:?}");
    };
    assert!(
        build.as_deref().is_some_and(|at| at.ends_with(".emery/vcs/worktrees/SLICE-001")),
        "the build turn is lent the slice's working copy: {lent:?}"
    );
    assert!(
        verify.as_deref().is_some_and(|at| at.ends_with(".emery/vcs/integration")),
        "the verify turn is lent the integration working copy: {lent:?}"
    );
    let revision = revision_of(&run);
    let label = BRANCH.to_owned();
    let head = roots.git.run(project, &["rev-parse", &label]);
    let initialised = roots.git.run(project, &["rev-parse", &format!("{label}~1")]);
    assert!(
        run.stdout.contains(&format!(
            "\n  base {base}\n  repository ./{TARGET_REPO}\n  initialised {}, 2 files\n  wave 1: 1 \
             slice verified at {}\n    SLICE-001 greeting: covered 1/1, written 1 file, merged \
             {head}\n",
            &initialised[..8],
            &head[..8]
        )),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.ends_with(&format!("  result branch {label} at {head}\n")),
        "{}",
        run.stdout
    );

    // the branch holds one merge over the initialised tree, which stands
    // over the sealed revision, bringing in the slice's own commit, which
    // was built over the initialised tree too
    assert_eq!(roots.git.subject(project, &initialised), "Initialise");
    assert_eq!(roots.git.run(project, &["rev-parse", &format!("{initialised}~1")]), sealed);
    assert_eq!(roots.git.subject(project, &sealed), format!("Revision {revision}"));
    assert_eq!(
        roots.git.run(project, &["diff", "--name-only", &sealed, &initialised]),
        ".gitignore\nbuild/README.md",
        "the initialisation seals what the adapter's layout scaffolded"
    );
    assert_eq!(
        roots.git.run(project, &["ls-tree", "--name-only", &format!("{label}:spec")]),
        "design.json\nplan.json\nspec.json",
        "the branch's tree still holds the specification"
    );
    let side = roots.git.run(project, &["rev-parse", &format!("{label}^2")]);
    assert_eq!(roots.git.run(project, &["rev-parse", &format!("{side}~1")]), initialised);
    assert_eq!(
        roots.git.run(project, &["show", &format!("{label}:build/greeting.md")]),
        "# Greeting",
        "the target wrote the working copy through the turn"
    );
    let readme = roots.git.run(project, &["show", &format!("{initialised}:build/README.md")]);
    assert!(readme.starts_with("# Build\n"), "the layout, scaffolded before any slice");
    assert_eq!(
        roots
            .git
            .run(project, &["log", "--first-parent", "--format=%s", &format!("{base}..{label}")]),
        "SLICE-001 greeting\nInitialise",
        "the revision, the initialisation, then one merge per slice along the first-parent chain"
    );
    let message = roots.git.run(project, &["log", "-1", "--format=%B", &label]);
    assert!(message.starts_with("SLICE-001 greeting\n\n"), "{message}");
    for trailer in [
        "Slice: SLICE-001".to_owned(),
        "Part: PART-001".to_owned(),
        format!("Revision: {revision}"),
        "Budget: 2".to_owned(),
        "Requirements: REQ-001".to_owned(),
        "Covered: REQ-001".to_owned(),
        format!("Adapter: {TARGET}"),
        format!("Base: {initialised}"),
        "Wave: 1".to_owned(),
    ] {
        assert!(message.contains(&trailer), "`{trailer}` in: {message}");
    }
    assert_eq!(
        roots.git.run(project, &["log", "-1", "--format=%B", &side]),
        message,
        "the slice's commit and its merge carry one message"
    );

    // the checkout is as the operator left it, and the working copies are gone
    assert_eq!(roots.git.run(project, &["rev-parse", "HEAD"]), base);
    assert!(roots.project.read("build/greeting.md").is_none(), "nothing lands in the checkout");
    assert!(!mount.join(".emery/vcs/integration").exists(), "the working copy is removed");
    assert!(!mount.join(".emery/vcs/worktrees/SLICE-001").exists(), "the slice's too");
    let listed = roots.git.run(project, &["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 1, "{listed}");
    assert_eq!(roots.git.branches(project), [label, "main".to_owned()]);
}

// A second run over a built revision resumes from the result branch: the
// slice its history records is not built again, so no turn is put, and the branch
// stands where the first run left it.
#[tokio::test]
async fn build_resumed() {
    let (roots, backends, revision, base) = built().await;
    let label = BRANCH.to_owned();
    let repo = roots.repo();
    let project = repo.as_path();
    let mount = roots.project.path();
    let head = roots.git.run(project, &["rev-parse", &label]);

    let model = ScriptedModel::default();
    let run = emery(roots.deployment(&["build"]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert!(model.lent().is_empty(), "no turn is put: {:?}", model.lent());
    assert_eq!(
        run.stdout,
        format!(
            "built revision {revision}\n  plan: 1 part in 1 wave; budget 2 (adapter): 1 slice in \
             1 wave, widest 1\n  base {base}\n  repository ./{TARGET_REPO}\n  resumed: \
             SLICE-001\n  result branch {label} at {head}\n"
        )
    );
    assert_eq!(roots.git.run(project, &["rev-parse", &label]), head, "the branch stands");
    assert_eq!(roots.git.run(project, &["rev-parse", "HEAD"]), base);
    assert!(!mount.join(".emery/vcs/integration").exists(), "the working copy is removed");
    assert_eq!(roots.git.branches(project), [label, "main".to_owned()]);
}

// A checkout standing at the result branch's tip, as one that took the
// build leaves it, holds no commit the branch lacks: the next run reads the
// slices on the chain beneath the head down to the revision's seal and
// resumes them, initialising and building nothing.
#[tokio::test]
async fn build_resumed_at_tip() {
    let (roots, backends, revision, _) = built().await;
    let repo = roots.repo();
    let tip = roots.git.result(&repo);
    roots.git.run(&repo, &["checkout", "--quiet", BRANCH]);

    let model = ScriptedModel::default();
    let run = emery(roots.deployment(&["build"]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(
        run.stdout,
        format!(
            "built revision {revision}\n  plan: 1 part in 1 wave; budget 2 (adapter): 1 slice in \
             1 wave, widest 1\n  base {tip}\n  repository ./{TARGET_REPO}\n  resumed: \
             SLICE-001\n  result branch {BRANCH} at {tip}\n"
        )
    );
    assert_eq!(roots.git.result(&repo), tip, "the branch stands");
}

fn slice_message(
    (slice, part, name): (&str, &str, &str), revision: &str, budget: usize, requirements: &[&str],
    base: &str, wave: usize,
) -> Message {
    let ids: Vec<_> = requirements.iter().map(|id| id.parse().expect("req id")).collect();
    Message {
        slice: slice.parse().expect("slice id"),
        part: part.parse().expect("part id"),
        name: name.to_owned(),
        revision: revision.to_owned(),
        budget,
        covered: ids.clone(),
        requirements: ids,
        adapter: TARGET.to_owned(),
        base: base.to_owned(),
        wave,
    }
}

async fn specified_serial() -> (Roots, Bundle, String, String) {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    let applied = roots.applied(&backends, &specifying_serial()).await;
    let revision = revision_of(&applied);
    let base = roots.git.result(&roots.repo());
    (roots, backends, base, revision)
}

// Over a multi-part plan where `greeting` holds three requirements across two
// sub-stems, the mock target's metadata budget of 2 cuts `greeting` into two
// serial slices (`SLICE-001` in wave 1 beside `farewell`'s `SLICE-003`, then
// `SLICE-002` in wave 2 over wave 1's verified head), each wave verified and
// moved onto in turn and each slice commit carrying its `Part:`, `Budget:`, and
// `Requirements:` trailers.
#[tokio::test]
async fn build_budget_serial() {
    let (roots, backends, base, revision) = specified_serial().await;

    let shown = roots.run_idle(&["show", "schedule"], &backends).await;
    assert_ok(&shown);
    assert!(
        shown.stdout.contains(
            "# Schedule\n\nBudget: 2 (adapter)\nWaves: [SLICE-001, SLICE-003], [SLICE-002]\n"
        ),
        "{}",
        shown.stdout
    );

    let model = ScriptedModel::answering([
        REPORT_GREETING_MORNING,
        REPORT_FAREWELL_FOUR,
        VERDICT_ANSWER,
        REPORT_GREETING_EVENING,
        VERDICT_ANSWER,
    ])
    .calling(0, [("write_files", WRITE_GREETING_MORNING)])
    .calling(1, [("write_files", WRITE_FAREWELL)])
    .calling(3, [("write_files", WRITE_GREETING_EVENING)]);
    let run = emery(roots.deployment(&["build", "--jobs", "1"]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let seen = model.seen();
    for (turn, pos) in [(0, "1 of 2"), (3, "2 of 2")] {
        let prefix = format!("Build slice {pos} of part `greeting` (PART-001) as SLICE-00");
        assert!(seen[turn].messages[0].starts_with(&prefix), "{}", seen[turn].messages[0]);
    }

    let repo = roots.repo();
    let project = repo.as_path();
    let label = BRANCH.to_owned();
    let head = roots.git.run(project, &["rev-parse", &label]);
    let wave1_head = roots.git.run(project, &["rev-parse", &format!("{label}~1")]);
    let slice1_merge = roots.git.run(project, &["rev-parse", &format!("{label}~2")]);
    let initialised = roots.git.run(project, &["rev-parse", &format!("{label}~3")]);

    assert!(
        run.stdout.contains(
            "\n  plan: 2 parts in 1 wave; budget 2 (adapter): 3 slices in 2 waves, widest 2\n"
        ),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.contains(&format!(
            "  wave 1: 2 slices verified at {}\n    SLICE-001 greeting (1/2): covered 2/2, \
             written 1 file, merged {slice1_merge}\n    SLICE-003 farewell: covered 1/1, written \
             1 file, merged {wave1_head}\n  wave 2: 1 slice verified at {}\n    SLICE-002 \
             greeting (2/2): covered 1/1, written 1 file, merged {head}\n",
            &wave1_head[..8],
            &head[..8]
        )),
        "{}",
        run.stdout
    );
    assert_eq!(
        roots
            .git
            .run(project, &["log", "--first-parent", "--format=%s", &format!("{base}..{label}")]),
        "SLICE-002 greeting\nSLICE-003 farewell\nSLICE-001 greeting\nInitialise"
    );
    for (commit, spec, reqs, parent, wave) in [
        (
            &slice1_merge,
            ("SLICE-001", "PART-001", "greeting"),
            &["REQ-001", "REQ-002"][..],
            &initialised,
            1,
        ),
        (&wave1_head, ("SLICE-003", "PART-002", "farewell"), &["REQ-004"][..], &initialised, 1),
        (&head, ("SLICE-002", "PART-001", "greeting"), &["REQ-003"][..], &wave1_head, 2),
    ] {
        assert_eq!(
            Message::parse(&roots.git.message(project, commit)),
            Some(slice_message(spec, &revision, 2, reqs, parent, wave))
        );
    }
    assert_eq!(
        roots.git.run(project, &["show", &format!("{wave1_head}:build/greeting.md")]),
        "# Greeting\n\n- morning"
    );
    assert_eq!(
        roots.git.run(project, &["show", &format!("{label}:build/greeting.md")]),
        "# Greeting\n\n- morning\n- evening"
    );
}

// Interrupting a 3-slice build after the first 2 slices are verified on the
// result branch and resuming at `--budget 4` reads the committed `Requirements:`
// trailers from the result branch's chain: neither `REQ-001`, `REQ-002`, nor `REQ-004`
// is built again, and only the remaining `REQ-003` builds under the new
// budget.
#[tokio::test]
async fn budget_resume_reqs() {
    let (roots, backends, base, revision) = specified_serial().await;
    let label = BRANCH.to_owned();
    let repo = roots.repo();
    let project = repo.as_path();

    // wave 1 builds and verifies SLICE-001 and SLICE-003 (2 of 3 slices);
    // wave 2 fails at SLICE-002 before sealing, leaving the branch at wave 1
    let first_run = ScriptedModel::answering([
        REPORT_GREETING_MORNING,
        REPORT_FAREWELL_FOUR,
        VERDICT_ANSWER,
        REPORT_LEAK_EVENING,
    ])
    .calling(0, [("write_files", WRITE_GREETING_MORNING)])
    .calling(1, [("write_files", WRITE_FAREWELL)])
    .calling(3, [("write_files", WRITE_LEAK)]);
    let failed = emery(
        roots.deployment(&["--format", "json", "build", "--jobs", "1"]),
        &backends,
        &first_run,
    )
    .await;
    refused(&failed, 1, "secret-detected");
    first_run.assert_exhausted();
    let wave1_head = roots.git.run(project, &["rev-parse", &label]);

    // re-run at `--budget 4`: the two slices from wave 1 are resumed by their
    // committed requirements, and only REQ-003 builds as SLICE-002
    let resumed_model = ScriptedModel::answering([REPORT_GREETING_EVENING, VERDICT_ANSWER])
        .calling(0, [("write_files", WRITE_GREETING_EVENING)]);
    let resumed =
        emery(roots.deployment(&["build", "--budget", "4"]), &backends, &resumed_model).await;

    assert_ok(&resumed);
    resumed_model.assert_exhausted();
    assert_eq!(resumed_model.seen().len(), 2, "one build turn for REQ-003 and one verify turn");
    let head = roots.git.run(project, &["rev-parse", &label]);
    assert!(
        resumed.stdout.contains(
            "\n  plan: 2 parts in 1 wave; budget 4 (flag): 3 slices in 2 waves, widest 2\n"
        ),
        "{}",
        resumed.stdout
    );
    assert!(resumed.stdout.contains("\n  resumed: SLICE-001, SLICE-003\n"), "{}", resumed.stdout);
    assert!(
        resumed.stdout.contains(&format!(
            "    SLICE-002 greeting (2/2): covered 1/1, written 1 file, merged {head}\n"
        )),
        "{}",
        resumed.stdout
    );
    assert_eq!(
        roots
            .git
            .run(project, &["log", "--first-parent", "--format=%s", &format!("{base}..{label}")]),
        "SLICE-002 greeting\nSLICE-003 farewell\nSLICE-001 greeting\nInitialise"
    );
    assert_eq!(
        Message::parse(&roots.git.message(project, &head)),
        Some(slice_message(
            ("SLICE-002", "PART-001", "greeting"),
            &revision,
            4,
            &["REQ-003"],
            &wave1_head,
            1,
        ))
    );
    assert_eq!(
        roots.git.run(project, &["show", &format!("{label}:build/greeting.md")]),
        "# Greeting\n\n- morning\n- evening"
    );
    assert_eq!(
        roots.git.run(project, &["show", &format!("{label}:build/farewell.md")]),
        "# Farewell"
    );
}

// A run whose wave the adapter does not verify leaves the slice merged in
// the integration working copy and moves no branch; the next run reads the
// slice from that copy's history, puts no build turn, verifies the wave
// from where the copy stands, and moves the branch there.
#[tokio::test]
async fn build_resumed_staged() {
    let (roots, backends, base) = specified().await;
    let repo = roots.repo();
    let project = repo.as_path();
    let mount = roots.project.path();
    let model = ScriptedModel::answering([
        REPORT_ANSWER,
        r#"{"passed": false, "failures": ["the greeting is not yet signed"]}"#,
    ])
    .calling(0, [("write_files", WRITE_GREETING)]);

    let run = emery(roots.deployment(&["--format", "json", "build"]), &backends, &model).await;

    let envelope = refused(&run, 1, "verify-failed");
    assert_message(
        &envelope,
        "SLICE-001 merged in it stays committed in `./.emery/vcs/integration`",
    );
    model.assert_exhausted();
    let integration = mount.join(".emery/vcs/integration");
    let staged = roots.git.run(&integration, &["rev-parse", "HEAD"]);
    let sealed = roots.git.result(project);
    assert_eq!(
        roots.git.run(
            project,
            &["log", "--first-parent", "--format=%s", &format!("{sealed}..{staged}")]
        ),
        "SLICE-001 greeting\nInitialise",
        "the slice merged over the initialised tree over the sealed revision"
    );
    assert!(
        roots.git.subject(project, &sealed).starts_with("Revision "),
        "the branch stands where `apply` left it"
    );

    let model = ScriptedModel::answering([VERDICT_ANSWER]);
    let run = emery(roots.deployment(&["build"]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let lent = model.lent();
    let [Some(verify)] = lent.as_slice() else {
        panic!("one verify turn over the integration working copy, no build: {lent:?}");
    };
    assert!(verify.ends_with(".emery/vcs/integration"), "{lent:?}");
    let revision = revision_of(&run);
    let label = BRANCH.to_owned();
    assert_eq!(
        run.stdout,
        format!(
            "built revision {revision}\n  plan: 1 part in 1 wave; budget 2 (adapter): 1 slice in \
             1 wave, widest 1\n  base {base}\n  repository ./{TARGET_REPO}\n  resumed: \
             SLICE-001\n  wave 1: 1 slice verified at \
             {}\n    SLICE-001: staged by an earlier run, not built again\n  result branch {label} at \
             {staged}\n",
            &staged[..8]
        )
    );
    assert_eq!(
        roots.git.run(project, &["rev-parse", &label]),
        staged,
        "the branch is set where the first run left the slice merged"
    );
    assert_eq!(roots.git.run(project, &["rev-parse", "HEAD"]), base);
    assert!(!integration.exists(), "the working copy is removed once every slice is merged");
    let listed = roots.git.run(project, &["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 1, "{listed}");
    assert_eq!(roots.git.branches(project), [label, "main".to_owned()]);
}

// Two slices of one wave write one file: the second's merge conflicts at it,
// so both sides are read from the working copies through the engine's own
// file capability and put to the model, whose resolution is written into
// the slice's copy, sealed over the slice's commit, and merged again with
// the path taken whole; the branch holds one merge per slice along the
// first-parent chain and the resolved file, and the slice's merge brings in
// the resolution over the slice's own commit.
#[tokio::test]
async fn build_conflict() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    roots.targeted();
    roots.applied(&backends, &specifying_pair()).await;
    let base = roots.git.result(&roots.repo());

    // one build at a time, so the turns arrive in slice order
    let model = ScriptedModel::answering([
        REPORT_INDEX_GREETING,
        REPORT_INDEX_FAREWELL,
        MERGE_INDEX,
        VERDICT_ANSWER,
    ])
    .calling(0, [("write_files", WRITE_INDEX_GREETING)])
    .calling(1, [("write_files", WRITE_INDEX_FAREWELL)]);
    let run = emery(roots.deployment(&["build", "--jobs", "1"]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let lent = model.lent();
    let [Some(first), Some(second), None, Some(verify)] = lent.as_slice() else {
        panic!("two build turns, the merge turn lending nothing, then the verify: {lent:?}");
    };
    assert!(first.ends_with(".emery/vcs/worktrees/SLICE-001"), "{lent:?}");
    assert!(second.ends_with(".emery/vcs/worktrees/SLICE-002"), "{lent:?}");
    assert!(verify.ends_with(".emery/vcs/integration"), "{lent:?}");
    let merge = &model.seen()[2];
    assert!(
        merge.messages[0].contains(
            "## `build/index.md`\n\n### Integrated tree\n\n```\n# Index\n\n- \
         greeting\n```\n\n### Slice\n\n```\n# Index\n\n- farewell\n```\n"
        ),
        "both sides are read from the working copies: {}",
        merge.messages[0]
    );
    assert!(
        merge.messages[0].contains("# Merged before it in the wave\n\n## Part: greeting\n"),
        "{}",
        merge.messages[0]
    );
    let label = BRANCH.to_owned();
    let repo = roots.repo();
    let project = repo.as_path();
    let mount = roots.project.path();
    let head = roots.git.run(project, &["rev-parse", &label]);
    assert!(
        run.stdout.contains(&format!(
            "    SLICE-002 farewell: covered 1/1, written 1 file, merged {head}, resolved \
             (build/index.md)\n"
        )),
        "{}",
        run.stdout
    );

    // one merge per slice along the first-parent chain over the initialised
    // tree, the resolved file at the branch's tip
    assert_eq!(
        roots
            .git
            .run(project, &["log", "--first-parent", "--format=%s", &format!("{base}..{label}")]),
        "SLICE-002 farewell\nSLICE-001 greeting\nInitialise"
    );
    let initialised = roots.git.run(project, &["rev-parse", &format!("{label}~2")]);
    assert_eq!(
        roots.git.run(project, &["show", &format!("{label}:build/index.md")]),
        RESOLVED_INDEX.trim_end()
    );
    assert_eq!(
        roots.git.run(project, &["show", &format!("{label}~1:build/index.md")]),
        "# Index\n\n- greeting",
        "the first slice's merge holds its own side"
    );

    // the second slice's merge brings in the resolution sealed over its commit
    let resolution = roots.git.run(project, &["rev-parse", &format!("{label}^2")]);
    assert_eq!(
        roots.git.run(project, &["log", "-1", "--format=%s", &resolution]),
        "SLICE-002 farewell resolved at build/index.md"
    );
    let commit = roots.git.run(project, &["rev-parse", &format!("{resolution}~1")]);
    assert_eq!(
        roots.git.run(project, &["log", "-1", "--format=%s", &commit]),
        "SLICE-002 farewell"
    );
    assert_eq!(roots.git.run(project, &["rev-parse", &format!("{commit}~1")]), initialised);
    assert_eq!(
        roots.git.run(project, &["show", &format!("{commit}:build/index.md")]),
        "# Index\n\n- farewell",
        "the slice's own commit holds what its build wrote"
    );
    assert_eq!(
        roots.git.run(project, &["diff", "--name-only", &commit, &resolution]),
        "build/index.md",
        "the resolution changes the resolved path alone"
    );
    assert!(!mount.join(".emery/vcs/integration").exists(), "the working copy is removed");
    assert!(!mount.join(".emery/vcs/worktrees/SLICE-002").exists(), "the slice's too");
    assert_eq!(roots.git.branches(project), [label, "main".to_owned()]);
}

// A credential in what the build's turn wrote is read from the slice's
// working copy through the engine's own file capability, and refuses the
// slice before anything is sealed: no branch moves, no verify turn is put,
// and the copy stays under `worktrees/` with the file as it was written.
#[tokio::test]
async fn build_secret() {
    let (roots, backends, base) = specified().await;
    let repo = roots.repo();
    let project = repo.as_path();
    let mount = roots.project.path();
    let sealed = roots.git.result(project);

    let model = ScriptedModel::answering([REPORT_LEAK]).calling(0, [("write_files", WRITE_LEAK)]);
    let run = emery(roots.deployment(&["--format", "json", "build"]), &backends, &model).await;

    let envelope = refused(&run, 1, "secret-detected");
    model.assert_exhausted();
    assert_message(
        &envelope,
        "slice `SLICE-001` (greeting) failed in wave 1: what the build wrote carries a credential, \
         so none of it is sealed:\n- build/leak.pem: a PEM private key block",
    );
    assert_hint(&envelope, ".emery/vcs/worktrees/<slice>");
    assert_eq!(roots.git.result(project), sealed, "the branch stands where `apply` left it");
    assert_eq!(roots.git.head(project), base);
    let copy = mount.join(".emery/vcs/worktrees/SLICE-001");
    assert!(copy.join("build/leak.pem").exists(), "the copy stays as it was written");
    assert_eq!(
        roots.git.run(&copy, &["status", "--porcelain", "--untracked-files=all"]),
        "?? build/greeting.md\n?? build/leak.pem",
        "nothing of the change set is sealed"
    );
    assert!(mount.join(".emery/vcs/integration").exists(), "left for inspection");
    assert!(roots.project.read("build/leak.pem").is_none(), "nothing lands in the checkout");
}

// A symbolic link the build's shell planted in the slice's working copy is read
// as the target it names, the text a commit would store of it, never as what
// it leads to: a token spelled there refuses the slice as a file holding it
// would, though the link leads nowhere, and the link stays in the copy.
#[tokio::test]
async fn build_secret_in_link() {
    let (roots, backends, base) = specified().await;
    let repo = roots.repo();
    let project = repo.as_path();
    let mount = roots.project.path();
    let sealed = roots.git.result(project);
    let copy = mount.join(".emery/vcs/worktrees/SLICE-001");

    let model = shelled(copy.clone(), |copy| {
        fs::create_dir_all(copy.join("src")).expect("creating the directory");
        symlink(TOKEN, copy.join("src/hook")).expect("planting the link");
    });
    let run = emery(roots.deployment(&["--format", "json", "build"]), &backends, &model).await;

    let envelope = refused(&run, 1, "secret-detected");
    assert_eq!(model.seen().len(), 1, "the build turn alone: no verify turn is put");
    assert_message(
        &envelope,
        "slice `SLICE-001` (greeting) failed in wave 1: what the build wrote carries a credential, \
         so none of it is sealed:\n- src/hook: a GitHub token",
    );
    assert_eq!(roots.git.result(project), sealed, "the branch stands where `apply` left it");
    assert_eq!(roots.git.run(project, &["rev-parse", "HEAD"]), base);
    assert_eq!(
        fs::read_link(copy.join("src/hook")).expect("the link stays").to_str(),
        Some(TOKEN),
        "the copy stays as it was left"
    );
    assert_eq!(
        roots.git.run(&copy, &["status", "--porcelain", "--untracked-files=all"]),
        "?? src/hook",
        "nothing of the change set is sealed"
    );
}

// A changed path that is neither a file nor a link — a repository the
// build's shell initialised inside the copy, which git lists by its
// directory — is nothing the gate can read and nothing it passes: the run
// ends as the read failed, nothing is sealed, and no branch moves.
#[tokio::test]
async fn build_change_unreadable() {
    let (roots, backends, base) = specified().await;
    let repo = roots.repo();
    let project = repo.as_path();
    let mount = roots.project.path();
    let sealed = roots.git.result(project);
    let copy = mount.join(".emery/vcs/worktrees/SLICE-001");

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
    let run = emery(roots.deployment(&["--format", "json", "build"]), &backends, &model).await;

    let envelope = refused(&run, 3, "server_error");
    assert_eq!(model.seen().len(), 1, "the build turn alone: no verify turn is put");
    assert_message(
        &envelope,
        "slice `SLICE-001` (greeting) failed in wave 1: reading `vendor/` under \
         `./.emery/vcs/worktrees/SLICE-001`: ",
    );
    assert_eq!(roots.git.result(project), sealed, "the branch stands where `apply` left it");
    assert_eq!(roots.git.run(project, &["rev-parse", "HEAD"]), base);
    assert!(copy.join("vendor/.git").is_dir(), "the copy stays as it was left");
    assert_eq!(
        roots.git.run(&copy, &["status", "--porcelain", "--untracked-files=all"]),
        "?? vendor/",
        "nothing of the change set is sealed"
    );
}

// The sealed specification a slice's working copy carries under `spec/` is
// the store's alone to write: the SDK's tools refuse the path, so the model's
// shell is the one way to it, and a document it rewrote there refuses the
// slice before anything is sealed, the sealed commit still holding the
// document as `apply` sealed it and the copy as the shell left it.
#[tokio::test]
async fn build_spec_rewritten() {
    let (roots, backends, base) = specified().await;
    let repo = roots.repo();
    let project = repo.as_path();
    let mount = roots.project.path();
    let sealed = roots.git.result(project);
    let document = roots.git.run(project, &["show", &format!("{sealed}:spec/spec.json")]);
    let copy = mount.join(".emery/vcs/worktrees/SLICE-001");

    let model = shelled(copy.clone(), |copy| {
        fs::write(copy.join("spec/spec.json"), "{}\n").expect("rewriting the specification");
    });
    let run = emery(roots.deployment(&["--format", "json", "build"]), &backends, &model).await;

    let envelope = refused(&run, 1, "spec-rewritten");
    assert_eq!(model.seen().len(), 1, "the build turn alone: no verify turn is put");
    assert_message(
        &envelope,
        "slice `SLICE-001` (greeting) failed in wave 1: what the build wrote touches `spec/`, \
         where the sealed specification lives, so none of it is sealed:\n- spec/spec.json",
    );
    assert_hint(&envelope, ".emery/vcs/worktrees/<slice>");
    assert_eq!(roots.git.result(project), sealed, "the branch stands where `apply` left it");
    assert_eq!(roots.git.head(project), base);
    assert_eq!(
        roots.git.run(project, &["show", &format!("{sealed}:spec/spec.json")]),
        document,
        "the sealed commit holds the document as it was sealed"
    );
    assert_eq!(
        fs::read_to_string(copy.join("spec/spec.json")).expect("the copy stays"),
        "{}\n",
        "the copy stays as the shell left it"
    );
    assert_eq!(
        roots.git.run(&copy, &["status", "--porcelain", "--untracked-files=all"]),
        "M spec/spec.json",
        "nothing of the change set is sealed"
    );
    assert!(mount.join(".emery/vcs/integration").exists(), "left for inspection");
}

// The three documents the result branch holds at `commit`, as a checkout
// would carry them under `spec/`.
fn documents(roots: &Roots, commit: &str) -> Vec<(String, String)> {
    ["design", "plan", "spec"]
        .into_iter()
        .map(|name| {
            let path = format!("spec/{name}.json");
            let body = roots.git.run(&roots.repo(), &["show", &format!("{commit}:{path}")]);
            (path, format!("{body}\n"))
        })
        .collect()
}

// A project checkout holding a grammar 10 revision is read at its head on
// first use, and a change the operator has not committed there is no base:
// the path is named, the engine's own `.emery/` is not, and nothing is built.
#[tokio::test]
async fn build_dirty_checkout() {
    let (roots, backends, sealed) = specified().await;
    let project = roots.project.path();
    for (path, body) in documents(&roots, &sealed) {
        roots.project.write(&path, body);
    }
    roots.project.write(".gitignore", ".emery/\n");
    roots.checkout_targeted();
    roots.git.seal(project, "project");
    roots.project.write("notes.md", "later\n");
    roots.project.write(".emery/scratch.txt", "the engine's own\n");

    let model = ScriptedModel::default();
    let run = emery(roots.deployment(&["--format", "json", "build"]), &backends, &model).await;

    let envelope = refused(&run, 1, "base-not-sealed");
    assert_message(&envelope, "the project checkout holds pending changes: notes.md");
    assert!(!envelope["message"].as_str().unwrap_or("").contains(".emery"), "{envelope}");
    assert_hint(&envelope, "commit or stash");
    assert_eq!(roots.git.branches(project), ["main"], "no branch is set");
    model.assert_exhausted();

    // a project that is no repository at all is told what a build into it needs
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    let backends = roots.backends().await;
    let model = specifying();
    assert_ok(&roots.run(&["specify", SOURCE], &backends, &model).await);
    roots.checkout_targeted();
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    let envelope = refused(&run, 1, "repository-required");
    assert_message(&envelope, "the project directory is not a repository");
    assert_hint(&envelope, "drop the key");
}

// A `[target] repository` is cloned under the target's name and built from
// its default branch as the origin holds it, here code beside a grammar 10
// revision read on first use: the clone gains `emery/<target>` over `main`,
// a branch the origin holds under that name is the origin's and never read,
// nothing is pushed, and the project directory need not be a repository at
// all. The next run fetches, so a `main` the origin moved past the result
// is refused `checkout-diverged`, naming `origin/HEAD`, until the operator
// integrates the two.
#[tokio::test]
async fn build_brownfield() {
    let (roots, backends, sealed) = specified().await;
    let mut files = vec![("README.md".to_owned(), "# Shop\n".to_owned())];
    files.extend(documents(&roots, &sealed));
    let files: Vec<(&str, &str)> =
        files.iter().map(|(path, body)| (path.as_str(), body.as_str())).collect();
    let (origin, url) = roots.git.bare("shop.git", &files);
    let main = roots.git.run(&origin, &["rev-parse", "main"]);
    let forged = roots.git.forged(&origin, Some(&main), "built elsewhere");
    roots.git.run(&origin, &["branch", "emery/shop", &forged]);
    roots.project.write(
        "emery.toml",
        format!("[target]\nname = \"shop\"\nadapter = \"{TARGET}\"\nrepository = \"{url}\"\n"),
    );

    let model = building();
    let run = emery(roots.deployment(&["build"]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert!(
        run.stdout.contains(&format!("\n  base {main}\n  repository ./.emery/vcs/repos/shop\n")),
        "{}",
        run.stdout
    );
    assert!(!run.stdout.contains("resumed:"), "the origin's branch is never read: {}", run.stdout);

    // the clone holds its result branch over main: the initialisation, then
    // one merge; the origin holds what it held
    let clone = roots.project.path().join(".emery/vcs/repos/shop");
    let head = roots.git.run(&clone, &["rev-parse", "refs/heads/emery/shop"]);
    assert_eq!(roots.git.subject(&clone, &format!("{head}~1")), "Initialise");
    assert_eq!(roots.git.run(&clone, &["rev-parse", &format!("{head}~2")]), main);
    assert_eq!(
        roots.git.run(&clone, &["show", &format!("{head}:build/greeting.md")]),
        "# Greeting"
    );
    assert_eq!(roots.git.run(&clone, &["show", &format!("{head}:README.md")]), "# Shop");
    assert_eq!(
        roots.git.run(&clone, &["rev-parse", "refs/remotes/origin/emery/shop"]),
        forged,
        "the origin's branch arrived with the clone and was never read as the result"
    );
    assert_eq!(roots.git.branches(&origin), ["emery/shop", "main"], "nothing is pushed");
    assert_eq!(roots.git.run(&origin, &["rev-parse", "main"]), main);
    assert_eq!(roots.git.run(&origin, &["rev-parse", "emery/shop"]), forged);
    assert!(!roots.project.path().join(".git").exists(), "the project is no repository");

    // the next run resumes from the local branch and builds nothing
    let idle = ScriptedModel::default();
    let run = emery(roots.deployment(&["build"]), &backends, &idle).await;
    assert_ok(&run);
    idle.assert_exhausted();
    assert!(run.stdout.contains("\n  resumed: SLICE-001\n"), "{}", run.stdout);

    // the origin's main moves past the result: the run refuses, naming both
    let moved = roots.git.advanced("shop-next", &url, &[("README.md", "# Shop, next\n")]);
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    let envelope = refused(&run, 1, "checkout-diverged");
    assert_message(
        &envelope,
        &format!(
            "`origin/HEAD` of `./.emery/vcs/repos/shop` is at `{moved}`, which has diverged from \
             it: result branch `emery/shop` is at `{head}`"
        ),
    );
    assert_eq!(roots.git.run(&clone, &["rev-parse", "refs/heads/emery/shop"]), head);
    assert_eq!(roots.git.branches(&origin), ["emery/shop", "main"], "still nothing is pushed");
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

#[tokio::test]
async fn build_from_published_result() {
    let (roots, backends, _, _) = built().await;
    let origin = roots.repo();
    let tip = roots.git.result(&origin);
    roots.git.run(&origin, &["merge", "--ff-only", BRANCH]);
    roots.project.write(
        "emery.toml",
        format!(
            "[target]\nname = \"shop\"\nadapter = \"{TARGET}\"\nrepository = \"file://{}\"\n",
            origin.display()
        ),
    );
    let clone = roots.project.path().join(".emery/vcs/repos/shop");
    assert!(!clone.exists());
    let run = roots.run_idle(&["build"], &backends).await;
    assert_ok(&run);
    assert!(run.stdout.contains("\n  resumed: SLICE-001\n"), "{}", run.stdout);
    assert_eq!(roots.git.run(&clone, &["rev-parse", "refs/heads/emery/shop"]), tip);

    fs::write(origin.join("notes.md"), "published later\n").expect("writing the note");
    let ahead = roots.git.committed(&origin, "notes.md", "published");
    let run = roots.run_idle(&["--format", "json", "build"], &backends).await;
    let envelope = refused(&run, 1, "checkout-ahead");
    assert_eq!(roots.git.head(&clone), tip);
    assert_message(
        &envelope,
        &format!("`origin/HEAD` of `./.emery/vcs/repos/shop` is at `{ahead}`"),
    );
    assert_hint(&envelope, "in the named repository");
    assert_hint(&envelope, "git diff <result> <commit>");
}

// A `[target]` naming no repository seals the revision into one the engine
// creates under the target's name, as its root commit, and a build naming
// its adapter on the command line builds there: `Initialise` over the root
// holds the adapter's layout and a `.gitignore` of the engine's own
// directory, the slice is merged over it and the result branch moved there,
// and the project directory is never a repository. The next run finds the
// repository and resumes from its result branch.
#[tokio::test]
async fn build_laid() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    roots.stored(TARGET, MOCK_TARGET);
    roots.project.write("emery.toml", format!("[target]\nadapter = \"{TARGET}\"\n"));
    let backends = roots.backends().await;
    let run = roots.applied(&backends, &specifying()).await;
    let revision = revision_of(&run);
    let label = BRANCH.to_owned();
    let repo = roots.repo();
    let root = roots.git.result(&repo);
    assert!(
        run.stdout
            .ends_with(&format!("  sealed revision {revision} on {label} at {}\n", &root[..8])),
        "{}",
        run.stdout
    );
    assert_eq!(roots.git.subject(&repo, &root), format!("Revision {revision}"));
    assert_eq!(roots.git.run(&repo, &["rev-list", "--max-parents=0", &label]), root);
    assert_eq!(roots.git.run(&repo, &["ls-tree", "--name-only", &root]), "spec");

    let model = building();
    let run = emery(roots.deployment(&["build", TARGET]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(revision_of(&run), revision);
    let head = roots.git.run(&repo, &["rev-parse", &label]);
    let initialised = roots.git.run(&repo, &["rev-parse", &format!("{label}~1")]);
    assert!(
        run.stdout.contains(&format!(
            "\n  base {root}\n  repository ./{TARGET_REPO}\n  initialised {}, 2 files\n",
            &initialised[..8]
        )),
        "{}",
        run.stdout
    );
    assert!(
        run.stdout.ends_with(&format!("  result branch {label} at {head}\n")),
        "{}",
        run.stdout
    );

    // the initialisation over the root commit is the adapter's layout beside
    // the engine's ignore file, and the one the slice was built over
    assert_eq!(roots.git.subject(&repo, &initialised), "Initialise");
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{initialised}~1")]), root);
    assert_eq!(
        roots.git.run(&repo, &["diff", "--name-only", &root, &initialised]),
        ".gitignore\nbuild/README.md"
    );
    assert_eq!(roots.git.run(&repo, &["show", &format!("{initialised}:.gitignore")]), ".emery/");
    assert!(
        roots
            .git
            .run(&repo, &["show", &format!("{initialised}:build/README.md")])
            .starts_with("# Build\n"),
        "the adapter scaffolded its layout at the initialisation"
    );
    assert_eq!(
        roots.git.run(&repo, &["show", &format!("{label}:build/greeting.md")]),
        "# Greeting"
    );
    assert_eq!(roots.git.branches(&repo), [label.clone(), "main".to_owned()]);
    assert_eq!(
        roots.git.run(&repo, &["rev-parse", "HEAD"]),
        root,
        "the checkout stands at the root"
    );
    assert!(!roots.project.path().join(".git").exists(), "the project is no repository");
    assert!(roots.project.read("build/greeting.md").is_none(), "nothing lands in the project");
    assert!(!roots.project.path().join(".emery/vcs/integration").exists());

    // the next run reuses the repository and resumes from the branch
    let model = ScriptedModel::default();
    let run = emery(roots.deployment(&["build", TARGET]), &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
    assert!(model.lent().is_empty(), "no turn is put: {:?}", model.lent());
    assert_eq!(
        run.stdout,
        format!(
            "built revision {revision}\n  plan: 1 part in 1 wave; budget 2 (adapter): 1 slice in \
             1 wave, widest 1\n  base {root}\n  repository ./{TARGET_REPO}\n  resumed: \
             SLICE-001\n  result branch {label} at {head}\n"
        )
    );
    assert_eq!(roots.git.run(&repo, &["rev-list", "--max-parents=0", &label]), root);
    assert_eq!(roots.git.run(&repo, &["rev-parse", &label]), head, "the branch stands");
}

// The message a build seals `SLICE-001` under for `revision` over `base`,
// as a forger would copy it.
fn forged_message(revision: &str, base: &str) -> String {
    Message {
        slice: "SLICE-001".parse().expect("a slice id"),
        part: "PART-001".parse().expect("a part id"),
        name: "greeting".to_owned(),
        revision: revision.to_owned(),
        budget: 2,
        requirements: vec!["REQ-001".parse().expect("a requirement id")],
        covered: vec!["REQ-001".parse().expect("a requirement id")],
        adapter: TARGET.to_owned(),
        base: base.to_owned(),
        wave: 1,
    }
    .to_string()
}

// A tag spelled `emery/<target>`, which git resolves the bare name to
// before the branch, is no result: the run reads the branch alone, builds
// every slice from it, and moves it, while the tag stands where it was.
#[tokio::test]
async fn build_resumed_shadowed() {
    let (roots, backends, base) = specified().await;
    let repo = roots.repo();
    let revision = roots.git.revision_at(&repo, &base);
    let forged = roots.git.forged(&repo, Some(&base), &forged_message(&revision, &base));
    roots.git.run(&repo, &["tag", BRANCH, &forged]);

    let model = building();
    let run = emery(roots.deployment(&["build"]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    assert_eq!(model.lent().len(), 2, "the slice is built and verified: {:?}", model.lent());
    assert!(!run.stdout.contains("resumed:"), "{}", run.stdout);
    let head = roots.git.result(&repo);
    assert!(
        run.stdout.ends_with(&format!("  result branch {BRANCH} at {head}\n")),
        "{}",
        run.stdout
    );
    assert_ne!(head, forged, "the branch is the build's");
    assert_eq!(roots.git.subject(&repo, &format!("{head}~1")), "Initialise");
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("{head}~2")]), base);
    assert_eq!(roots.git.run(&repo, &["rev-parse", &format!("refs/tags/{BRANCH}")]), forged);
    assert_eq!(
        roots.git.run(&repo, &["rev-parse", BRANCH]),
        forged,
        "the bare name is the tag's, which the run never read"
    );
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
             revision = \"v1\"\n"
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
        .collect();
    let [clone] = clones.as_slice() else { panic!("one clone: {clones:?}") };
    assert_eq!(roots.git.run(clone, &["rev-parse", "v1^{commit}"]), tagged, "the clone is kept");
    assert!(!roots.project.path().join(".emery/vcs/sources").join("docs").exists());
    let listed = roots.git.run(clone, &["worktree", "list", "--porcelain"]);
    assert_eq!(listed.matches("worktree ").count(), 1, "the working copy is gone: {listed}");

    // the extract turn was lent the working copy, not the project
    let lent = model.lent();
    let extract = lent.first().cloned().flatten().expect("the extract turn lends a workspace");
    assert!(extract.ends_with(".emery/vcs/sources/docs"), "{lent:?}");
}

// A release the store lacks is fetched through the registry its namespace
// is routed to and kept under its reference's name; the next run reads the
// file with the registry gone.
#[tokio::test]
async fn specify_fetched() {
    let roots = Roots::new();
    roots.published(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    let model = specifying();

    let run = emery(roots.deployment(&["specify", SOURCE]), &backends, &model).await;

    assert_ok(&run);
    model.assert_exhausted();
    let candidate = revision_of(&run);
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
    assert_eq!(revision_of(&run), candidate, "the same release drafts the same candidate");
    model.assert_exhausted();
}

// A registry serving a pre-compiled artifact is refused: a package admits
// raw wasm alone, and nothing is kept.
#[tokio::test]
async fn precompiled_fetched() {
    let roots = Roots::new();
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
        format!("[[source]]\nname = \"docs\"\nadapter = \"{SOURCE}\"\ndigest = \"{pin}\"\n"),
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
        format!("[[source]]\nname = \"docs\"\nadapter = \"{SOURCE}\"\ndigest = \"{pin}\"\n"),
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
    let run =
        emery(roots.deployment(&["specify", SOURCE, "--config", "--apply"]), &backends, &model)
            .await;
    assert_ok(&run);
    model.assert_exhausted();

    let model = building();
    let run = emery(roots.deployment(&["build", TARGET, "--config"]), &backends, &model).await;
    assert_ok(&run);
    model.assert_exhausted();
}

// A pre-compiled artifact copied into the store is refused however it hashes:
// the store is raw wasm alone.
#[tokio::test]
async fn precompiled_in_store() {
    let roots = Roots::new();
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
             [[source]]\nname = \"api\"\nadapter = \"acme:source@0.1.0-dev\"\n"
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
// slice is dispatched or a turn spent.
#[tokio::test]
async fn build_source_only() {
    let roots = Roots::new();
    roots.stored(SOURCE, MOCK_SOURCE);
    let backends = roots.backends().await;
    roots.targeted();
    roots.applied(&backends, &specifying()).await;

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
    assert!(roots.project.read("build/greeting.md").is_none(), "nothing is built");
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
