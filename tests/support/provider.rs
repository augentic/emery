//! Scripted adapter components and a deployment façade for root CLI suites.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use emery_adapter::source::{Claim, ClaimKind, Evidence, SourceInput};
use emery_adapter::target::{Assignment, Failure, Report, Verdict};
use emery_engine::vcs::{REVISION, SPECIFICATION};
use futures::FutureExt as _;
use futures::executor::block_on;
use omnia::{Digest, HostCtx, Provides, RegistryConfig, SourceSpec};
use omnia_sdk::Error;
use omnia_sdk::command::Response;
use omnia_test::host::{Backends, Deployment, Run, Scratch, ScriptedModel, precompiled, scratch};
use omnia_wasi_blobstore::WasiBlobStore;
use omnia_wasi_keyvalue::WasiKeyValue;
use omnia_wasi_model::{
    Answer, Error as ModelError, FutureResult, Limits, ModelClient, Request, ToolHost, WasiModel,
};
use omnia_wasi_otel::WasiOtel;
use omnia_wasi_vcs::WasiVcs;
use test_programs::script::{
    ARRIVED, CALLS_DIR, CombinedScript, EvidenceScript, FAILURES_DIR, MOUNT, ReportScript, STATE,
    ScriptCall, ScriptError, SourceScriptState, TargetScriptState, VERIFIES_DIR, VerdictScript,
};

use super::faults::{Faults, FaultyKeyValue};
use super::github::{Github, GithubScript, WasiGithub};
use super::guest::engine_guest;
use super::prefix::{PrefixedBlobStore, PrefixedKeyValue};
use super::storage::Storage;
use super::store::{EMPTY_CONTRACTS, EMPTY_DESIGN, EMPTY_SPEC};
use super::vcs::VcsScript;

type Recorded = Vec<(String, SourceInput)>;

#[derive(Clone, Debug)]
enum HostModel {
    Scripted(ScriptedModel),
    Failing(FailingCompletes),
}

impl ModelClient for HostModel {
    fn complete(&self, request: Request, tool_host: Arc<dyn ToolHost>) -> FutureResult<Answer> {
        match self {
            Self::Scripted(model) => model.complete(request, tool_host),
            Self::Failing(model) => model.complete(request, tool_host),
        }
    }

    fn limits(&self) -> Limits {
        match self {
            Self::Scripted(model) => ModelClient::limits(model),
            Self::Failing(model) => ModelClient::limits(model),
        }
    }
}

// Refuses either the first `left` completions before delegating to `inner`, or every completion when `left` is `None`.
#[derive(Clone, Debug)]
struct FailingCompletes {
    inner: ScriptedModel,
    left: Option<Arc<Mutex<usize>>>,
    message: String,
}

impl FailingCompletes {
    fn first(count: usize, message: impl Into<String>, inner: ScriptedModel) -> Self {
        Self {
            inner,
            left: Some(Arc::new(Mutex::new(count))),
            message: message.into(),
        }
    }

    fn always(message: impl Into<String>, inner: ScriptedModel) -> Self {
        Self {
            inner,
            left: None,
            message: message.into(),
        }
    }
}

impl ModelClient for FailingCompletes {
    fn complete(&self, request: Request, tool_host: Arc<dyn ToolHost>) -> FutureResult<Answer> {
        let Some(left) = &self.left else {
            let message = self.message.clone();
            return async move { Err(ModelError::Unavailable(message).into()) }.boxed();
        };
        let mut left = left.lock().expect("transport failures");
        if *left > 0 {
            *left -= 1;
            let message = self.message.clone();
            return async move { Err(ModelError::Unavailable(message).into()) }.boxed();
        }
        drop(left);
        self.inner.complete(request, tool_host)
    }

    fn limits(&self) -> Limits {
        ModelClient::limits(&self.inner)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Rendezvous {
    expected: BTreeSet<String>,
}

impl<T: Into<String>> FromIterator<T> for Rendezvous {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self {
            expected: iter.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SourceScript {
    pub evidence: BTreeMap<String, Result<Evidence, Error>>,
    pub held: BTreeSet<String>,
    pub calls: Arc<Mutex<Recorded>>,
    pub rendezvous: Option<Rendezvous>,
}

impl SourceScript {
    pub fn calls(&self) -> Vec<(String, SourceInput)> {
        self.calls.lock().expect("calls").clone()
    }
}

// What one build was handed: the failures, and each file its tree held.
pub type Handed = (Vec<Failure>, Vec<String>);

#[derive(Clone, Debug, Default)]
pub struct TargetScript {
    // The build's answer; `None` reports every obligation covered.
    pub report: Option<Result<Report, Error>>,
    // Files a build writes whole beneath its tree, by path.
    pub writes: BTreeMap<String, String>,
    // Files a verification writes whole beneath the tree it judges, by path.
    pub verify_writes: BTreeMap<String, String>,
    pub failures: Arc<Mutex<VecDeque<Option<Error>>>>,
    pub verdicts: Arc<Mutex<VecDeque<Result<Verdict, Error>>>>,
    pub inits: Arc<Mutex<Vec<String>>>,
    pub calls: Arc<Mutex<Vec<(String, Assignment, String)>>>,
    pub handed: Arc<Mutex<Vec<Handed>>>,
    pub verifies: Arc<Mutex<Vec<(Assignment, String)>>>,
}

impl TargetScript {
    pub fn inits(&self) -> Vec<String> {
        self.inits.lock().expect("inits").clone()
    }

    // Each build dispatched: the guest, the assignment, and the tree.
    pub fn calls(&self) -> Vec<(String, Assignment, String)> {
        self.calls.lock().expect("calls").clone()
    }

    // Each build dispatched: the failures it was handed, and each file its
    // tree held when it was dispatched.
    pub fn handed(&self) -> Vec<Handed> {
        self.handed.lock().expect("handed").clone()
    }

    // Each verification dispatched: the assignment and the tree.
    pub fn verifies(&self) -> Vec<(Assignment, String)> {
        self.verifies.lock().expect("verifies").clone()
    }

    pub fn verdict(&self, verdict: Result<Verdict, Error>) {
        self.verdicts.lock().expect("verdicts").push_back(verdict);
    }

    pub fn fails(&self, error: Error) {
        self.failures.lock().expect("failures").push_back(Some(error));
    }

    // Lets the next build attempt report, so a failure queued after it
    // fails a later attempt.
    pub fn reports(&self) {
        self.failures.lock().expect("failures").push_back(None);
    }
}

pub struct Provider {
    pub model: ScriptedModel,
    model_override: Option<FailingCompletes>,
    pub source: SourceScript,
    pub target: TargetScript,
    pub vcs: VcsScript,
    pub github: GithubScript,
    pub files: super::files::Files,
    pub storage: Storage,
    // Fails chosen keyvalue reads and deletes of every unscoped run.
    pub faults: Faults,
    backends: Backends,
    project: Scratch,
    store: Scratch,
    registry: Scratch,
    store_scope: Option<String>,
}

impl Provider {
    pub fn answering<T: Into<String>>(answers: impl IntoIterator<Item = T>) -> Self {
        Self::build(ScriptedModel::answering(answers))
    }

    pub fn idle() -> Self {
        Self::answering(Vec::<String>::new())
    }

    pub fn scoped(
        backends: Backends, scope: impl Into<String>,
        answers: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        let storage = Storage::from_backends(&backends);
        let mut provider = Self::build_on(backends, ScriptedModel::answering(answers));
        provider.storage = storage;
        provider.store_scope = Some(scope.into());
        provider
    }

    #[must_use]
    pub fn failing_model(mut self, count: usize, message: impl Into<String>) -> Self {
        self.model_override = Some(FailingCompletes::first(count, message, self.model.clone()));
        self
    }

    #[must_use]
    pub fn upstream_failing(mut self, message: impl Into<String>) -> Self {
        self.model_override = Some(FailingCompletes::always(message, self.model.clone()));
        self
    }

    pub fn continuing(self, answers: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let Self {
            storage,
            backends,
            vcs,
            source,
            target,
            faults,
            github,
            ..
        } = self;
        let mut next = Self::answering(answers);
        next.storage = storage;
        next.faults = faults;
        next.backends = backends;
        next.source = source;
        next.target = target;
        next.vcs = vcs;
        next.github = github;
        next.vcs.bind_project(next.project.path());
        next.model_override = self.model_override;
        next
    }

    // The repository the engine keeps for `target` as `emery specify` starts
    // one: standing at `HEAD`, its first commit holding an empty specification.
    pub fn started(&self, target: &str) {
        self.vcs.mark_ready(&format!("./.emery/vcs/repos/{target}"));
        let documents = [
            ("spec.json", EMPTY_SPEC),
            ("design.json", EMPTY_DESIGN),
            ("contracts.json", EMPTY_CONTRACTS),
        ];
        for (name, body) in documents {
            self.files.holds_bytes(REVISION, &format!("{SPECIFICATION}/{name}"), body);
        }
    }

    pub fn write_project(&self, relative: &str, contents: impl AsRef<[u8]>) -> String {
        self.project.write(relative, contents);
        relative.to_owned()
    }

    pub async fn cli(&self, argv: &[&str]) -> Response {
        let (command, command_args) = deployment_command(argv);
        self.run(self.deployment(engine_guest(), command, command_args)).await
    }

    // Runs the guest driver compiled at `driver` in the engine guest's place,
    // with its grants and over the same hosts, `args` its arguments.
    pub async fn drive(
        &self, driver: impl AsRef<Path>, args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Response {
        self.run(self.deployment(precompile_driver(driver.as_ref()), "emery", args)).await
    }

    async fn run(&self, deployment: Deployment) -> Response {
        self.stage_script();
        self.files.mark_run_start();
        let model = self.model_override.as_ref().map_or_else(
            || HostModel::Scripted(self.model.clone()),
            |failing| HostModel::Failing(failing.clone()),
        );
        let captured = deployment.captured();
        let github = self.github.client();
        let run = if let Some(scope) = &self.store_scope {
            let backends = self
                .backends
                .clone()
                .model(model)
                .vcs(self.vcs.clone())
                .keyvalue(PrefixedKeyValue::new(scope.clone(), self.storage.keyvalue()))
                .blobstore(PrefixedBlobStore::new(scope.clone(), self.storage.blobstore()));
            captured.run(Hosted { backends, github }, link_stores).await.expect("emery runs")
        } else {
            let backends = self
                .backends
                .clone()
                .model(model)
                .vcs(self.vcs.clone())
                .keyvalue(FaultyKeyValue::new(self.faults.clone(), self.storage.keyvalue()))
                .blobstore(self.storage.blobstore());
            captured.run(Hosted { backends, github }, link_stores).await.expect("emery runs")
        };
        self.ingest_calls();
        self.ingest_target_script();
        response_of(run)
    }
}

impl Provider {
    fn build(model: ScriptedModel) -> Self {
        Self::build_on(block_on(Backends::defaults()), model)
    }

    fn build_on(backends: Backends, model: ScriptedModel) -> Self {
        let project = scratch();
        seed_build_fixtures(project.path());
        let store = scratch();
        let registry = scratch();
        let storage = Storage::from_backends(&backends);
        let mut files = super::files::Files::default();
        files.bind(&project);
        let vcs = VcsScript::default();
        vcs.bind_project(project.path());
        vcs.bind_files(files.clone());
        publish_adapters(
            &store,
            &registry,
            Path::new(test_programs::ADAPTER_SCRIPT_SOURCE),
            Path::new(test_programs::ADAPTER_SCRIPT_TARGET),
        );
        Self {
            model,
            model_override: None,
            source: SourceScript::default(),
            target: TargetScript::default(),
            vcs,
            github: GithubScript::default(),
            files,
            storage,
            faults: Faults::default(),
            backends,
            project,
            store,
            registry,
            store_scope: None,
        }
    }

    fn deployment(
        &self, guest: SourceSpec, command: impl Into<String>,
        args: impl IntoIterator<Item = impl Into<String>>,
    ) -> Deployment {
        Deployment::new()
            .guest("emery", guest)
            .command(command)
            .mount(self.project.mount(true))
            .store(self.store.path())
            .registries(local_registry(self.registry.path()))
            .args(args)
    }

    fn stage_script(&self) {
        let script = CombinedScript {
            source: self.host_source_state(),
            target: self.host_target_state(),
        };
        let dir = self.project.path().join(MOUNT);
        for subdir in [ARRIVED, CALLS_DIR, FAILURES_DIR, VERIFIES_DIR] {
            let sub = dir.join(subdir);
            let _ = fs::remove_dir_all(&sub);
            fs::create_dir_all(&sub).expect("script subdir");
        }
        fs::write(dir.join(STATE), serde_json::to_vec_pretty(&script).expect("script JSON"))
            .expect("script state");
    }

    fn host_source_state(&self) -> SourceScriptState {
        SourceScriptState {
            evidence: self
                .source
                .evidence
                .iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_ref().map_or_else(
                            |err| EvidenceScript::Err(ScriptError::from(err)),
                            |evidence| EvidenceScript::Ok(evidence.clone()),
                        ),
                    )
                })
                .collect(),
            held: self.source.held.clone(),
            rendezvous: self.source.rendezvous.as_ref().map(|r| {
                test_programs::script::RendezvousScript {
                    expected: r.expected.clone(),
                }
            }),
        }
    }

    fn host_target_state(&self) -> TargetScriptState {
        TargetScriptState {
            writes: self.target.writes.clone(),
            verify_writes: self.target.verify_writes.clone(),
            report: self.target.report.as_ref().map(|value| {
                value.as_ref().map_or_else(
                    |err| ReportScript::Err(ScriptError::from(err)),
                    |report| ReportScript::Ok(report.clone()),
                )
            }),
            failures: self
                .target
                .failures
                .lock()
                .expect("failures")
                .iter()
                .map(|failure| failure.as_ref().map(ScriptError::from))
                .collect(),
            verdicts: self
                .target
                .verdicts
                .lock()
                .expect("verdicts")
                .iter()
                .map(|value| {
                    value.as_ref().map_or_else(
                        |err| VerdictScript::Err(ScriptError::from(err)),
                        |verdict| VerdictScript::Ok(verdict.clone()),
                    )
                })
                .collect(),
        }
    }

    // Drops the build failures this run consumed, one per attempt it claimed.
    fn ingest_target_script(&self) {
        let dir = self.project.path().join(MOUNT).join(FAILURES_DIR);
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let attempts = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("slot"))
            .count();
        let mut failures = self.target.failures.lock().expect("failures");
        let consumed = attempts.min(failures.len());
        drop(failures.drain(..consumed));
    }

    fn ingest_calls(&self) {
        let dir = self.project.path().join(MOUNT).join(CALLS_DIR);
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
            .collect();
        files.sort();
        for file in files {
            let bytes =
                fs::read(&file).unwrap_or_else(|err| panic!("reading {}: {err}", file.display()));
            let call: ScriptCall = serde_json::from_slice(&bytes)
                .unwrap_or_else(|err| panic!("call JSON {}: {err}", file.display()));
            match call {
                ScriptCall::SourceExtract { id, input } => {
                    self.source.calls.lock().expect("calls").push((id, input));
                }
                ScriptCall::TargetInit { workspace, .. } => {
                    self.target.inits.lock().expect("inits").push(workspace);
                }
                ScriptCall::TargetBuild {
                    id,
                    workspace,
                    assignment,
                    failures,
                    held,
                } => {
                    self.target.calls.lock().expect("calls").push((id, *assignment, workspace));
                    self.target.handed.lock().expect("handed").push((failures, held));
                }
                ScriptCall::TargetVerify {
                    workspace,
                    assignment,
                    ..
                } => {
                    self.target.verifies.lock().expect("verifies").push((*assignment, workspace));
                    let _ = self.target.verdicts.lock().expect("verdicts").pop_front();
                }
            }
        }
    }
}

static DRIVERS: Mutex<BTreeMap<PathBuf, SourceSpec>> = Mutex::new(BTreeMap::new());

// The guest driver compiled at `path`, precompiled once per test binary.
fn precompile_driver(path: &Path) -> SourceSpec {
    DRIVERS
        .lock()
        .expect("drivers")
        .entry(path.to_path_buf())
        .or_insert_with(|| precompiled(path).expect("precompiling the driver"))
        .clone()
}

pub async fn cli(provider: &Provider, argv: &[&str]) -> Response {
    provider.cli(argv).await
}

pub fn digest(pair: &str) -> String {
    format!("sha256:{}", pair.repeat(32))
}

pub fn claim(kind: ClaimKind, id: &str, (key, value): (&str, &str)) -> Claim {
    Claim::new(kind).with_id(id).with_extra(key, value)
}

pub fn requirement(id: &str, statement: &str) -> Claim {
    claim(ClaimKind::Requirement, id, ("statement", statement))
}

pub fn retire(id: &str, statement: &str) -> Claim {
    claim(ClaimKind::Retire, id, ("statement", statement))
}

pub const fn evidence(claims: Vec<Claim>) -> Evidence {
    Evidence { claims }
}

// A run's backends beside the GitHub host every run links.
#[derive(Clone)]
struct Hosted<B> {
    backends: B,
    github: Github,
}

impl<B: omnia::Backends> Provides<WasiGithub> for Hosted<B> {
    fn borrow(&mut self) -> <WasiGithub as HostCtx>::Borrow<'_> {
        &mut self.github
    }
}

macro_rules! forward {
    ($($host:ty),+ $(,)?) => {$(
        impl<B: Provides<$host>> Provides<$host> for Hosted<B> {
            fn borrow(&mut self) -> <$host as HostCtx>::Borrow<'_> {
                Provides::<$host>::borrow(&mut self.backends)
            }
        }
    )+};
}

forward!(WasiModel, WasiKeyValue, WasiBlobStore, WasiOtel, WasiVcs);

fn link_stores<
    B: Provides<WasiModel>
        + Provides<WasiKeyValue>
        + Provides<WasiBlobStore>
        + Provides<WasiOtel>
        + Provides<WasiVcs>
        + Provides<WasiGithub>,
>(
    deployment: &mut omnia::Deployment<B>,
) -> anyhow::Result<()> {
    deployment.host::<WasiModel>()?;
    deployment.host::<WasiKeyValue>()?;
    deployment.host::<WasiBlobStore>()?;
    deployment.host::<WasiOtel>()?;
    deployment.host::<WasiVcs>()?;
    deployment.host::<WasiGithub>()?;
    Ok(())
}

fn response_of(run: Run) -> Response {
    Response {
        stdout: run.stdout.into_bytes(),
        stderr: run.stderr.into_bytes(),
        exit: run.status.code().try_into().unwrap_or(1),
    }
}

pub fn builder_digest() -> String {
    let bytes =
        fs::read(test_programs::ADAPTER_SCRIPT_TARGET).expect("the scripted target adapter");
    Digest::of(&bytes).to_string()
}

fn publish_adapters(store: &Scratch, registry: &Scratch, source: &Path, target: &Path) {
    let root = store.path();
    for reference in [
        "acme:source@1.0.0",
        "acme:source@0.1.0",
        "acme:docs@1.0.0",
        "acme:docsv99@1.0.0",
        "acme:docs@1.2.0",
        "acme:wiki@1.0.0",
        "acme:wiki-live@1.0.0",
        "acme:code@1.0.0",
        "acme:api@1.0.0",
        "acme:intent@1.0.0",
        "acme:design-note@1.0.0",
        "acme:argv@1.0.0",
        "acme:change@1.0.0",
        "acme:local@1.0.0",
        "acme:builder@1.0.0",
        "acme:builder@2.1.0",
        "acme:builderv100@2.1.0",
        "acme:builderb4@2.1.0",
        "acme:builderb10@2.1.0",
        "acme:target@0.1.0",
        "emery:documentation@1.2.0",
        "emery:intent@1.0.0",
        "emery:demo@1.2.0",
        "emery:docs@1.2.0",
        "acme:ledger@2.1.0",
    ] {
        let wasm = if reference.starts_with("acme:builder") || reference == "acme:target@0.1.0" {
            target
        } else {
            source
        };
        copy_pkg(root, reference, wasm);
        publish_registry(registry.path(), reference, wasm);
    }
}

fn publish_registry(root: &Path, reference: &str, wasm: &Path) {
    let (package, version) = reference.split_once('@').expect("versioned reference");
    let (namespace, name) = package.split_once(':').expect("namespaced reference");
    let dir = root.join(namespace).join(name);
    fs::create_dir_all(&dir).expect("registry package dir");
    fs::copy(wasm, dir.join(format!("{version}.wasm"))).expect("publish to registry");
}

fn copy_pkg(store: &Path, reference: &str, wasm: &Path) {
    let destination = store.join(stored_name(reference));
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).expect("package dir");
    }
    fs::copy(wasm, &destination).expect("publish adapter");
}

fn stored_name(reference: &str) -> String {
    let (package, version) = reference.split_once('@').expect("versioned reference");
    format!("{}@{version}.wasm", package.replace(':', "_"))
}

fn seed_build_fixtures(root: &Path) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/build");
    let destination = root.join("tests/build");
    copy_tree(&source, &destination);
}

fn copy_tree(source: &Path, destination: &Path) {
    if source.is_dir() {
        fs::create_dir_all(destination).expect("fixture dir");
        for entry in fs::read_dir(source).expect("read fixtures") {
            let entry = entry.expect("fixture entry");
            let name = entry.file_name();
            copy_tree(&entry.path(), &destination.join(name));
        }
    } else {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).expect("fixture parent");
        }
        fs::copy(source, destination).expect("copy fixture");
    }
}

fn deployment_command<'a>(argv: &'a [&'a str]) -> (String, Vec<&'a str>) {
    match argv {
        [] => ("emery".to_owned(), Vec::new()),
        ["emery", rest @ ..] => ("emery".to_owned(), rest.to_vec()),
        [cmd, rest @ ..] if cmd.contains(':') => (cmd.to_string(), rest.to_vec()),
        all => ("emery".to_owned(), all.to_vec()),
    }
}

fn local_registry(root: &Path) -> RegistryConfig {
    format!(
        "[namespace_registries]\nacme = \"registry.test\"\nemery = \"registry.test\"\n\n\
         [registry.\"registry.test\"]\ndefault = \"local\"\n\n[registry.\"registry.test\".local]\n\
         root = {:?}\n",
        root.display()
    )
    .into()
}
