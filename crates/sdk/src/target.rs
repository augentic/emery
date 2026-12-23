//! Provides the types and functions a target adapter is written with.
//!
//! A target adapter implements [`TargetAdapter`] and exports it with
//! [`export_target!`](crate::export_target). Each [`Task`] answers an
//! [`Outcome`]:
//!
//! - [`Task::Init`] scaffolds the layout's initial files without a model turn.
//! - [`Task::Build`] runs [`build`] to implement one [`Assignment`] and return
//!   a validated [`Report`]. A repair build also carries the [`Failure`]s of
//!   the verdict before it.
//! - [`Task::Verify`] runs [`verify`] to check a clean copy of the candidate
//!   commit the engine made of the build, without changing it, and return a
//!   validated [`Verdict`].
//!
//! # Examples
//!
//! This adapter initialises every repository with one manifest, builds every
//! assignment, and verifies every build through the SDK's turns, holding each
//! report to one rule of its layout's own:
//!
//! ```
//! use std::fs::OpenOptions;
//! use std::io::{ErrorKind, Write as _};
//! use std::path::Path;
//!
//! use emery_sdk::target::{Grant, Metadata, Outcome, TargetAdapter, Task};
//! use emery_sdk::{Doc, Error, server_error};
//!
//! pub struct Adapter;
//!
//! impl TargetAdapter for Adapter {
//!     fn metadata() -> Metadata {
//!         Metadata {
//!             grants: vec![
//!                 // cargo fetches from crates.io's sparse index and download host
//!                 Grant::new().egress(["index.crates.io", "static.crates.io"]),
//!                 // rustup finds its toolchains under `RUSTUP_HOME`, which the
//!                 // worker's private `HOME` would otherwise hide
//!                 Grant::new()
//!                     .read(["~/.rustup", "~/.cargo/bin"])
//!                     .env([("RUSTUP_HOME", "~/.rustup")]),
//!             ],
//!         }
//!     }
//!
//!     async fn run(task: Task) -> Result<Outcome, Error> {
//!         match task {
//!             Task::Init(ctx) => {
//!                 // a held manifest stands; the tree lacking one gets the layout's
//!                 let manifest = Path::new(&ctx.workspace).join("Cargo.toml");
//!                 match OpenOptions::new().write(true).create_new(true).open(manifest) {
//!                     Ok(mut file) => file
//!                         .write_all(b"[workspace]\nmembers = [\"crates/*\"]\n")
//!                         .map_err(|err| server_error!("scaffolding `Cargo.toml`: {err}"))?,
//!                     Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
//!                     Err(err) => return Err(server_error!("scaffolding `Cargo.toml`: {err}")),
//!                 }
//!                 Ok(Outcome::Initialised)
//!             }
//!             Task::Build(ctx) => emery_sdk::target::build(&ctx, PROSE, |report| {
//!                 let stray = report.written.iter().filter(|path| !path.starts_with("crates/"));
//!                 Ok(stray.map(|path| format!("`{path}` lies outside `crates/`")).collect())
//!             })
//!             .await
//!             .map(Outcome::Built),
//!             Task::Verify(ctx) => emery_sdk::target::verify(&ctx, PROSE, |_| Ok(Vec::new()))
//!                 .await
//!                 .map(Outcome::Verified),
//!         }
//!     }
//! }
//!
//! pub static PROSE: &[Doc] = &[
//!     Doc {
//!         path: "build.md",
//!         body: "Implement each operation as a Rust module under `crates/`.",
//!     },
//!     Doc {
//!         path: "verify.md",
//!         body: "Run `cargo test` in `$WORKSPACE`, one check per scenario.",
//!     },
//! ];
//!
//! #[cfg(target_arch = "wasm32")]
//! emery_sdk::export_target!(Adapter);
//! # fn main() {}
//! ```

mod assignment;
mod toolchain;
mod write;

use std::fmt::{self, Display, Formatter};
use std::path::Path;

#[cfg(target_arch = "wasm32")]
#[doc(inline)]
pub use emery_adapter::target::export;
pub use emery_adapter::target::{
    Action, Assignment, Check, Failure, Item, Operation, Outcome, Report, Status, TargetMetadata,
    Verdict,
};
use emery_prose::Doc;
use omnia_sdk::model::{Question, WorkerGrant};
use omnia_sdk::{Error, bad_request, server_error};
use serde::{Deserialize, Serialize};

pub use self::toolchain::{Command, Exit};
use self::write::{Writer, Written};
use crate::{BUILD, VERIFY, prompt, reference, unique};

/// Host dispatch to a loaded target adapter through [`emery_adapter::target`].
///
/// [`Task`](capability::Task) is the task the engine passes to
/// [`run`](capability::run), `init`, `build` of an assignment and the
/// previous attempt's failures, or `verify(assignment)`, each answered by
/// the [`Outcome`] of its kind.
pub mod capability {
    pub use emery_adapter::target::{Task, metadata, run};
}

/// What one program of the worker's toolchain is granted beyond the lent tree.
///
/// A target adapter builds one per program its prompts run, as that program's
/// own documentation states its reach, and lists them as its
/// [`Metadata::grants`]. [`build`] and [`verify`] carry the list with every
/// turn as the completion's worker grant, their [`union`](Self::union), each
/// entry once however many grants spell it. The host holds each entry to its
/// shape and the backend applies what exists on its machine. The adapter is
/// trusted by its digest, so what it spells is what the deployment granted
/// when it pinned it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Grant {
    /// Host names the program's commands may reach through the backend's
    /// egress proxy: a name whole, or `*.suffix` for a domain and every
    /// host beneath it. Never an IP literal, a port, a scheme, or a path.
    pub egress: Vec<String>,
    /// Directories the program may read beside the lend and the system,
    /// each `~/<path>`: beneath the operator's home, never `~/` itself and
    /// never holding `..`. One the machine lacks grants nothing.
    pub read: Vec<String>,
    /// Environment variables set for the program, each a name of the shape
    /// `[A-Za-z_][A-Za-z0-9_]*` and a value whose leading `~/` the backend
    /// expands to the operator's home.
    pub env: Vec<(String, String)>,
}

impl Grant {
    /// Returns an empty grant carrying no hosts, read roots, or variables.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            egress: Vec::new(),
            read: Vec::new(),
            env: Vec::new(),
        }
    }

    /// Appends `hosts` to [`egress`](field@Self::egress).
    #[must_use]
    pub fn egress(mut self, hosts: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.egress.extend(hosts.into_iter().map(Into::into));
        self
    }

    /// Appends `roots` to [`read`](field@Self::read).
    #[must_use]
    pub fn read(mut self, roots: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.read.extend(roots.into_iter().map(Into::into));
        self
    }

    /// Appends `vars` to [`env`](field@Self::env).
    #[must_use]
    pub fn env<K, V>(mut self, vars: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<String>,
        V: Into<String>,
    {
        self.env.extend(vars.into_iter().map(|(name, value)| (name.into(), value.into())));
        self
    }

    /// Returns the worker grant a turn carries for `grants`: `None` when
    /// they unite to nothing, every entry once otherwise, in
    /// first-occurrence order.
    #[must_use]
    pub fn union(grants: &[Self]) -> Option<WorkerGrant> {
        let union = WorkerGrant {
            egress: unique(grants.iter().flat_map(|grant| grant.egress.iter().cloned())),
            read: unique(grants.iter().flat_map(|grant| grant.read.iter().cloned())),
            env: unique(grants.iter().flat_map(|grant| grant.env.iter().cloned())),
        };
        if union.egress.is_empty() && union.read.is_empty() && union.env.is_empty() {
            None
        } else {
            Some(union)
        }
    }

    fn checked_union(grants: &[Self]) -> Result<Option<WorkerGrant>, String> {
        let findings = Self::findings(grants);
        if !findings.is_empty() {
            return Err(format!(
                "the adapter's grants break the grant's shape: {}",
                findings.join("; ")
            ));
        }
        Ok(Self::union(grants))
    }

    /// Returns the entries of `grants` that violate the grant grammar.
    ///
    /// An empty vector means `grants` is valid. [`build`] and [`verify`]
    /// reject invalid grants before starting a turn.
    ///
    /// Every grant must satisfy four rules:
    ///
    /// - Each `egress` entry is a host name (`example.com` or `*.example.com`).
    /// - Each `read` entry is `~/<path>` over a plain relative path.
    /// - Each `env` name matches `[A-Za-z_][A-Za-z0-9_]*`.
    /// - No environment variable is assigned two different values.
    #[must_use]
    pub fn findings(grants: &[Self]) -> Vec<String> {
        let mut findings = Vec::new();
        for grant in grants {
            for host in &grant.egress {
                if !is_host_name(host) {
                    findings.push(format!(
                        "egress `{host}` is not a host name: a name whole or `*.suffix`, never a \
                         scheme, a port, or a path"
                    ));
                }
            }
            for root in &grant.read {
                if !is_home_root(root) {
                    findings.push(format!(
                        "read root `{root}` is not `~/<path>` over a plain relative path"
                    ));
                }
            }
            for (name, _) in &grant.env {
                if !is_variable_name(name) {
                    findings.push(format!(
                        "variable `{name}` is not a name of the shape `[A-Za-z_][A-Za-z0-9_]*`"
                    ));
                }
            }
        }

        // one value per variable across the grants
        let env = unique(grants.iter().flat_map(|grant| {
            grant.env.iter().map(|(name, value)| (name.as_str(), value.as_str()))
        }));
        for (index, (name, value)) in env.iter().enumerate() {
            let earlier = env[..index].iter().find(|(other, _)| other == name);
            if let Some((_, other)) = earlier {
                findings.push(format!("variable `{name}` is set to `{other}` and to `{value}`"));
            }
        }
        unique(findings)
    }
}

fn is_host_name(host: &str) -> bool {
    !host.is_empty() && !host.contains(['/', ':']) && !host.chars().any(char::is_whitespace)
}

fn is_home_root(root: &str) -> bool {
    root.strip_prefix("~/").is_some_and(|path| {
        !path.is_empty()
            && !path.contains('\\')
            && path.split('/').all(|segment| !matches!(segment, "" | "." | ".."))
    })
}

fn is_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Configuration a target adapter declares: the worker grants its turns carry.
///
/// Returned by [`TargetAdapter::metadata`]. [`build`] and [`verify`] attach
/// [`grants`](Self::grants) to every turn. The default declares no grants.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Metadata {
    /// Toolchain access granted to the model's worker in [`build`] and
    /// [`verify`] turns, one [`Grant`] per program the prompts run.
    pub grants: Vec<Grant>,
}

/// The adapter addressed and the tree it initialises.
///
/// An init carries no model: it is the adapter's own code scaffolding the
/// layout's initial files where the tree lacks them, so two inits over one
/// tree scaffold the same files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitContext {
    /// The identifier used to address the adapter.
    pub adapter_id: String,
    /// The deployment-local path of the tree root the layout is scaffolded
    /// beneath. The deployment's grant decides whether it may be written.
    pub workspace: String,
}

impl InitContext {
    /// Returns an initialisation context for `adapter_id` in `workspace`.
    #[must_use]
    pub fn new(adapter_id: impl Into<String>, workspace: impl Into<String>) -> Self {
        Self {
            adapter_id: adapter_id.into(),
            workspace: workspace.into(),
        }
    }
}

/// The adapter addressed, the assignment it builds, and the tree it builds into.
///
/// [`build`] takes it; each turn reaches the host model through Omnia's
/// `model` interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildContext {
    /// The identifier used to address the adapter.
    pub adapter_id: String,
    /// The [`Assignment`] to build.
    pub assignment: Assignment,
    /// The deployment-local path of the tree root, which the turn lends to
    /// the model and writes beneath through `write_files` and `edit_files`.
    /// The deployment's grant decides whether it may be written.
    pub workspace: String,
    /// What the model's worker reaches beyond the tree, the adapter's
    /// [`Metadata::grants`].
    pub grants: Vec<Grant>,
    /// What the adapter's own code scaffolded into the workspace for the
    /// build before the turn, where it scaffolded anything. The host lifts
    /// the context with `None`; an adapter that scaffolds a skeleton sets it
    /// through [`with_scaffold`](Self::with_scaffold).
    pub scaffold: Option<Scaffold>,
    /// Why the previous attempt's verdict did not pass, empty on a first build.
    ///
    /// On a repair the workspace holds what the failed build wrote, and
    /// [`build`] lists these in its brief.
    pub failures: Vec<Failure>,
}

impl BuildContext {
    /// Returns a build context for `adapter_id` building `assignment` in `workspace`.
    #[must_use]
    pub fn new(
        adapter_id: impl Into<String>, workspace: impl Into<String>, assignment: Assignment,
    ) -> Self {
        Self {
            adapter_id: adapter_id.into(),
            assignment,
            workspace: workspace.into(),
            grants: Vec::new(),
            scaffold: None,
            failures: Vec::new(),
        }
    }

    /// Returns the context with [`failures`](Self::failures) set.
    #[must_use]
    pub fn with_failures(mut self, failures: impl Into<Vec<Failure>>) -> Self {
        self.failures = failures.into();
        self
    }

    /// Returns the context with [`grants`](Self::grants) set.
    #[must_use]
    pub fn with_grants(mut self, grants: impl Into<Vec<Grant>>) -> Self {
        self.grants = grants.into();
        self
    }

    /// Returns the context with [`scaffold`](Self::scaffold) set.
    #[must_use]
    pub fn with_scaffold(mut self, scaffold: Scaffold) -> Self {
        self.scaffold = Some(scaffold);
        self
    }

    /// Runs `command` in the lent tree under the union of [`grants`](Self::grants).
    ///
    /// The host runs the program in the root of the tree lent to this
    /// call, inside the kernel sandbox a model's worker runs in, and
    /// reaches beyond the tree only what the grants open. It refuses a
    /// call from any task but a build or a verification.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::BadRequest`](crate::ErrorKind::BadRequest) with
    /// code `invalid` for malformed grants. If the host refuses or stops the
    /// program, the code is `denied`, `invalid`, `timed-out`, `unavailable`
    /// or `other`.
    ///
    /// # Panics
    ///
    /// Panics when called off `wasm32`, where the host import is not linked.
    pub async fn run(&self, command: &Command) -> Result<Exit, Error> {
        toolchain::run(&self.grants, command).await
    }
}

/// Files and prompt context an adapter scaffolds into the workspace before a [`build`] turn.
///
/// Attach a scaffold to [`BuildContext`] with [`BuildContext::with_scaffold`]
/// when the adapter generates skeleton files from the typed [`Assignment`]
/// for the model to fill in place.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Scaffold {
    /// Markdown rendered after the assignment under `What the adapter
    /// scaffolded for this build before this turn:`.
    ///
    /// Names the scaffolded files and the markers to fill. An empty string
    /// omits the section.
    pub brief: String,
    /// Reference passages appended verbatim after the scaffold section. An
    /// empty string appends nothing.
    pub passages: String,
    /// Guarded files that `write_files` may not delete or overwrite without
    /// their [`Guarded::keeps`] tokens.
    pub files: Vec<Guarded>,
}

impl Scaffold {
    fn section(&self) -> Option<&str> {
        Some(self.brief.trim_end()).filter(|brief| !brief.is_empty())
    }

    fn quoted(&self) -> Option<&str> {
        Some(self.passages.trim_end()).filter(|passages| !passages.is_empty())
    }
}

/// A scaffolded file protected against accidental overwrite or deletion during [`build`].
///
/// `write_files` rejects any `delete` of `path`, and rejects any whole-file
/// write to `path` while it exists in the workspace unless the new content
/// contains every token in [`keeps`](Self::keeps). An empty `keeps` list
/// allows any whole-file write while still preventing deletion.
///
/// `edit_files` fills a [`Marker`] in [`markers`](Self::markers) when an
/// edit's `find` is the marker's key alone, replacing the block the scaffold
/// laid for it without the model copying the block's lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Guarded {
    /// Root-relative path of the scaffolded file.
    pub path: String,
    /// Substrings that any whole-file write to `path` must preserve, such as
    /// requirement markers, item declarations, or anchored list lines.
    #[serde(default)]
    pub keeps: Vec<String>,
    /// Markers in `path` that `edit_files` addresses by key.
    #[serde(default)]
    pub markers: Vec<Marker>,
}

impl Guarded {
    /// Returns a guard over `path` keeping `keeps`, with no markers.
    #[must_use]
    pub fn new(
        path: impl Into<String>, keeps: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            path: path.into(),
            keeps: keeps.into_iter().map(Into::into).collect(),
            markers: Vec::new(),
        }
    }

    /// Returns the guard with `markers` appended to [`markers`](Self::markers).
    #[must_use]
    pub fn with_markers(mut self, markers: impl IntoIterator<Item = Marker>) -> Self {
        self.markers.extend(markers);
        self
    }
}

/// A scaffolded block in a [`Guarded`] file that `edit_files` fills by key.
///
/// An edit whose `find` equals [`key`](Self::key), trimmed, replaces the one
/// place the file holds [`block`](Self::block), as written or with its line
/// breaks and indentation read past, so the model names the marker rather
/// than copying its lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Marker {
    /// The key an edit's `find` names the marker by, such as
    /// `REQ-001 orders.read: the handler`.
    pub key: String,
    /// The block the scaffold laid for the marker, as the file holds it.
    pub block: String,
}

impl Marker {
    /// Returns a marker addressed by `key` standing for `block`.
    #[must_use]
    pub fn new(key: impl Into<String>, block: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            block: block.into(),
        }
    }
}
/// The adapter addressed, the assignment it judges, and the tree it judges.
///
/// [`verify`] takes it; each turn reaches the host model through Omnia's
/// `model` interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyContext {
    /// The identifier used to address the adapter.
    pub adapter_id: String,
    /// The [`Assignment`] the build was held to, which the checks judge.
    pub assignment: Assignment,
    /// The deployment-local path of a clean copy of the candidate commit the
    /// engine made of the build, which the turn lends to the model for its
    /// checks to run in. The turn carries no tool that writes it, and the
    /// engine refuses a verdict over a tree the turn changed.
    pub workspace: String,
    /// What the model's worker reaches beyond the tree, the adapter's
    /// [`Metadata::grants`].
    pub grants: Vec<Grant>,
}

impl VerifyContext {
    /// Returns a verification context for `adapter_id` judging `assignment` in `workspace`.
    #[must_use]
    pub fn new(
        adapter_id: impl Into<String>, workspace: impl Into<String>, assignment: Assignment,
    ) -> Self {
        Self {
            adapter_id: adapter_id.into(),
            assignment,
            workspace: workspace.into(),
            grants: Vec::new(),
        }
    }

    /// Returns the context with [`grants`](Self::grants) set.
    #[must_use]
    pub fn with_grants(mut self, grants: impl Into<Vec<Grant>>) -> Self {
        self.grants = grants.into();
        self
    }

    /// Runs `command` in the lent tree under the union of [`grants`](Self::grants).
    ///
    /// The host runs the program in the root of the tree lent to this
    /// call, inside the kernel sandbox a model's worker runs in, and
    /// reaches beyond the tree only what the grants open. It refuses a
    /// call from any task but a build or a verification.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::BadRequest`](crate::ErrorKind::BadRequest) with
    /// code `invalid` for malformed grants. If the host refuses or stops the
    /// program, the code is `denied`, `invalid`, `timed-out`, `unavailable`
    /// or `other`.
    ///
    /// # Panics
    ///
    /// Panics when called off `wasm32`, where the host import is not linked.
    pub async fn run(&self, command: &Command) -> Result<Exit, Error> {
        toolchain::run(&self.grants, command).await
    }
}

/// The task a target adapter is asked, each with the context its turn needs.
///
/// [`TargetAdapter::run`] takes one and answers the matching [`Outcome`]:
///
/// - [`Init`](Self::Init) answers [`Outcome::Initialised`].
/// - [`Build`](Self::Build) answers [`Outcome::Built`].
/// - [`Verify`](Self::Verify) answers [`Outcome::Verified`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    /// Scaffold the layout's initial files the tree lacks, a held file left
    /// as it stands. Put once before a new target's first build.
    Init(InitContext),
    /// Implement the assignment in the tree, through [`build`](fn@build).
    Build(BuildContext),
    /// Run the checks the assignment needs over a clean copy of the
    /// candidate commit, without changing it, through [`verify`](fn@verify).
    Verify(VerifyContext),
}

/// A target adapter that initialises, builds, and verifies a workspace.
///
/// Implement it on a unit struct and hand that type to
/// [`export_target!`](crate::export_target), which exports the
/// `target-adapter` world over it.
pub trait TargetAdapter {
    /// Returns what the adapter declares about itself: the grants its worker carries.
    ///
    /// Answered without model calls or filesystem access. [`Metadata::default`]
    /// by default, for an adapter whose turns run nothing that reaches beyond
    /// the tree.
    #[must_use]
    fn metadata() -> Metadata {
        Metadata::default()
    }

    /// Runs `task` in the tree its context names and returns the matching [`Outcome`].
    ///
    /// Returning an [`Outcome`] that does not match `task` is an adapter defect
    /// and is rejected by the component export as `internal`.
    ///
    /// # Errors
    ///
    /// - Returns [`ErrorKind::BadRequest`](crate::ErrorKind::BadRequest) when the tree refuses [`Task::Init`], such
    ///   as when a directory or symlink occupies a layout file's path.
    /// - Returns [`ErrorKind::ServerError`](crate::ErrorKind::ServerError) when [`Task::Init`] cannot write the tree.
    /// - Returns what [`build`](fn@build) or [`verify`](fn@verify) returns.
    fn run(task: Task) -> impl Future<Output = Result<Outcome, Error>>;
}

/// Returns the `metadata` answer for a target adapter.
///
/// [`export_target!`](crate::export_target) answers the component's
/// `metadata` with it. The `emery-version` pin is this SDK's own version,
/// identifying the contract the adapter compiled against. Build a
/// [`TargetMetadata`] directly only when the adapter must loosen or tighten
/// that pin.
#[must_use]
pub fn metadata() -> TargetMetadata {
    TargetMetadata {
        emery_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
    }
}

/// Builds the assignment of `ctx` into its workspace through one gated model turn.
///
/// `docs` must contain `build.md`, which becomes the system prompt. The brief
/// carries the assignment's operations, each with the record as the base
/// held it, the records to keep, the proposed specification as reference, any
/// [`Scaffold`] set on `ctx`, and on a repair each of `ctx`'s
/// [`failures`](BuildContext::failures). The workspace is lent with the [`Grant::union`]
/// of `ctx`'s [`grants`](BuildContext::grants).
///
/// The turn serves `docs` through `list_docs` and `read_doc`, and modifies the
/// workspace through two tools:
///
/// - `write_files` creates or replaces files whole at paths
///   [`beneath`](crate::beneath) accepts (following no symlink, and never
///   under `spec/`) and removes files listed in `delete`. It refuses writes
///   that empty an existing file or halve its size without `shrink: true`,
///   and refuses writes or deletions that violate a [`Guarded`] file in
///   [`Scaffold::files`].
/// - `edit_files` replaces the single occurrence of each edit's `find` string
///   in an existing file.
///
/// Any tool call that fails a check is rejected as a whole without changing the
/// workspace.
///
/// Each candidate [`Report`] must pass three checks before the turn completes:
///
/// - [`Report::findings`] verifies that `covered` names only the assignment's
///   records and `written` contains valid root-relative paths.
/// - Every `written` path must name a regular file in the workspace.
/// - `check` runs the adapter's own validation over the candidate report and
///   workspace; pass `|_| Ok(Vec::new())` when none is needed.
///
/// Findings from all three checks are returned to the model for correction
/// until a candidate passes or the round limit is reached. The accepted
/// report's `written` list is normalised and augmented with every file the
/// tools wrote that still stands in the workspace.
///
/// Upstream failures are not retried because the turn mutates the workspace in
/// place. The caller may cut a fresh working copy and call `build` again.
///
/// # Errors
///
/// - Returns [`ErrorKind::BadRequest`](crate::ErrorKind::BadRequest) when the model rejects the request or
///   produces no valid report within the round limit or time budget.
/// - Returns [`ErrorKind::ServerError`](crate::ErrorKind::ServerError) before any turn when `docs` lacks
///   `build.md` or `ctx`'s [`grants`](BuildContext::grants) have
///   [`findings`](Grant::findings).
/// - Returns [`ErrorKind::BadGateway`](crate::ErrorKind::BadGateway) when a model tool or transport fails.
/// - Returns the [`Error`] returned by `check`, ending the turn immediately.
pub async fn build(
    ctx: &BuildContext, docs: &[Doc],
    mut check: impl FnMut(&Report) -> Result<Vec<String>, Error> + Send,
) -> Result<Report, Error> {
    let assignment = &ctx.assignment;
    let root = Path::new(&ctx.workspace);
    let scaffolded = ctx.scaffold.as_ref().map_or(&[][..], |scaffold| scaffold.files.as_slice());
    let writer = Writer::new(&ctx.workspace, BUILD_TURN).guarding(scaffolded);
    let written = writer.written();
    let mut tools = reference::tools();
    tools.extend(writer.tools());
    let question = granted(
        Question::<Report>::new(BUILD_TURN)
            .system(prompt(docs, BUILD)?)
            .tools(tools)
            .workspace(&ctx.workspace),
        &ctx.grants,
    )?;
    let brief = Brief {
        adapter_id: &ctx.adapter_id,
        assignment,
        scaffold: ctx.scaffold.as_ref(),
        failures: &ctx.failures,
    };

    tracing::info!(
        proposal = %assignment.proposal,
        operations = assignment.operations.len(),
        keep = assignment.keep.len(),
        failures = ctx.failures.len(),
        scaffold = ctx.scaffold.is_some(),
        scaffolded = scaffolded.len(),
        "building"
    );
    let tools = writer.serve(reference::serve(docs, &[], BUILD_TURN, None));
    let mut failed = None;
    let report = question
        .ask(brief.to_string(), Some(tools), |answer| {
            let mut findings = answer.findings(assignment);
            findings.extend(Written::findings(root, answer));
            match check(answer) {
                Ok(more) => findings.extend(more),
                Err(error) => {
                    stash(&mut failed, error);
                    return Ok(());
                }
            }
            if findings.is_empty() {
                return Ok(());
            }
            tracing::debug!(?findings, "candidate rejected");
            Err(findings)
        })
        .await?
        .map_err(Error::from)?;
    if let Some(error) = failed {
        return Err(error);
    }
    let mut report = report;
    written.fill(root, &mut report);

    let uncovered = report.uncovered(assignment);
    tracing::info!(
        covered = report.covered.len(),
        uncovered = uncovered.len(),
        written = report.written.len(),
        "built"
    );
    tracing::debug!(?uncovered, written = ?report.written, "the build's report");

    Ok(report)
}

const BUILD_TURN: &str = "build";
const VERIFY_TURN: &str = "verify";

/// Verifies the tree of `ctx` against its assignment through one gated model turn, without changing it.
///
/// `docs` must contain `verify.md`, which becomes the system prompt. The turn
/// lends `ctx.workspace` with the [`Grant::union`] of `ctx`'s
/// [`grants`](VerifyContext::grants) so the model can run the prompt's checks
/// in its shell, and serves `docs` through `list_docs` and `read_doc`. It
/// carries no tool that writes the tree. The brief names every record the
/// assignment needs judged, and asks for one [`Check`] per check, a check
/// that did not run reported as [`Status::Skipped`].
///
/// Each candidate [`Verdict`] is held to [`Verdict::findings`], whose findings
/// are returned to the model for correction until a candidate passes or the
/// round limit is reached. That gate holds only the shape of each result: a
/// missing, failed, or skipped check is no finding, and is the caller's to
/// judge with [`Verdict::unmet`], since a model asked for a result it did not
/// report would be pushed to invent one.
///
/// `check` then reads the accepted verdict once, beside the tree, for the
/// adapter's own rules (use `|_| Ok(Vec::new())` when it has none). What it
/// finds is never put to the model, which could not change the tree to
/// answer it: any finding ends the call refused, one line each.
///
/// # Errors
///
/// - Returns [`ErrorKind::BadRequest`](crate::ErrorKind::BadRequest) when the model rejects the request or
///   produces no valid verdict within the round limit or time budget, or
///   when `check` answers any finding.
/// - Returns [`ErrorKind::ServerError`](crate::ErrorKind::ServerError) before any turn when `docs` lacks
///   `verify.md` or `ctx`'s [`grants`](VerifyContext::grants) have
///   [`findings`](Grant::findings).
/// - Returns [`ErrorKind::BadGateway`](crate::ErrorKind::BadGateway) when a model tool or transport fails.
/// - Returns the [`Error`] returned by `check`.
pub async fn verify(
    ctx: &VerifyContext, docs: &[Doc], check: impl FnOnce(&Verdict) -> Result<Vec<String>, Error>,
) -> Result<Verdict, Error> {
    let assignment = &ctx.assignment;
    let question = granted(
        Question::<Verdict>::new(VERIFY_TURN)
            .system(prompt(docs, VERIFY)?)
            .tools(reference::tools())
            .workspace(&ctx.workspace),
        &ctx.grants,
    )?;
    let brief = VerifyBrief {
        adapter_id: &ctx.adapter_id,
        assignment,
    };

    tracing::info!(proposal = %assignment.proposal, "verifying");
    let tools = reference::serve(docs, &[], VERIFY_TURN, None);
    let verdict = question
        .ask(brief.to_string(), Some(tools), |answer| {
            let findings = answer.findings(assignment);
            if findings.is_empty() {
                return Ok(());
            }
            tracing::debug!(?findings, "candidate rejected");
            Err(findings)
        })
        .await?
        .map_err(Error::from)?;

    // the adapter's own rules, over the accepted verdict and the tree
    let refusals = check(&verdict)?;
    if !refusals.is_empty() {
        return Err(bad_request!(
            "the adapter's checks refuse the tree the verdict judged:\n{}",
            refusals.join("\n")
        ));
    }

    let unmet = verdict.unmet(assignment);
    tracing::info!(checks = verdict.checks.len(), unmet = unmet.len(), "verified");
    tracing::debug!(?unmet, "what the verdict leaves unmet");

    Ok(verdict)
}

/// The `run` arm of [`export_target!`](crate::export_target), reached through the macro alone.
#[cfg(target_arch = "wasm32")]
#[doc(hidden)]
#[omnia_sdk::otel::instrument(name = "target_adapter_run")]
pub async fn call<A: TargetAdapter>(
    id: export::AdapterId, workspace: String, task: export::Task,
) -> Result<export::Outcome, export::Error> {
    let asked = emery_adapter::target::Task::from(task);
    let label = asked.to_string();
    let (accepts, task): (fn(&Outcome) -> bool, _) = match asked {
        emery_adapter::target::Task::Init => (
            |outcome| matches!(outcome, Outcome::Initialised),
            Task::Init(InitContext::new(id, workspace)),
        ),
        emery_adapter::target::Task::Build { assignment, failures } => (
            |outcome| matches!(outcome, Outcome::Built(_)),
            Task::Build(
                BuildContext::new(id, workspace, assignment)
                    .with_grants(A::metadata().grants)
                    .with_failures(failures),
            ),
        ),
        emery_adapter::target::Task::Verify(assignment) => (
            |outcome| matches!(outcome, Outcome::Verified(_)),
            Task::Verify(
                VerifyContext::new(id, workspace, assignment).with_grants(A::metadata().grants),
            ),
        ),
    };
    let outcome = A::run(task).await?;
    if !accepts(&outcome) {
        return Err(export::Error::Internal(format!("answered {outcome} to {label}")));
    }
    Ok(outcome.into())
}

// A host error the adapter's check met is the run's, not the model's: the
// caller accepts the candidate to end the completion and carries the error
// out after `ask` returns.
fn stash(failed: &mut Option<Error>, error: Error) {
    tracing::warn!(%error, "the adapter's check failed; ending the turn");
    *failed = Some(error);
}

// `question` carrying the worker grant `grants` unite to, when they unite
// to one. A grant that breaks the shape is the adapter build's own defect,
// reported before a turn is spent as a missing prompt is.
fn granted<T>(question: Question<T>, grants: &[Grant]) -> Result<Question<T>, Error>
where
    T: schemars::JsonSchema + serde::de::DeserializeOwned + Send,
{
    Ok(match Grant::checked_union(grants).map_err(|detail| server_error!("{detail}"))? {
        Some(grant) => question.worker(grant),
        None => question,
    })
}

// The two tools' rules, stated once in both briefs: a build's and a
// verify's write under the same rules.
const TOOLS_RULE: &str = "`write_files` writes one or more files beneath `$WORKSPACE` per call, \
                          each created or replaced whole, the directories above it created, and \
                          removes the files its `delete` names; `edit_files` changes within \
                          files the tree holds, each edit replacing the one place its `find` \
                          matches. A call naming a path outside the tree, under `.emery/` or \
                          `.git/`, naming a projection, or leading through a symlink is refused \
                          whole and changes nothing; so is a `write_files` entry that would leave \
                          a file empty or under half its size unless it sets `shrink: true`, \
                          since a fragment sent as the whole file loses the rest.";

// The user turn of a build. The lend carries the root, so the brief never
// names it.
struct Brief<'a> {
    adapter_id: &'a str,
    assignment: &'a Assignment,
    scaffold: Option<&'a Scaffold>,
    failures: &'a [Failure],
}

impl Display for Brief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let assignment = self.assignment;
        write!(
            f,
            "Build proposal `{proposal}`, bound to adapter `{adapter}`.\n\n\
             `$WORKSPACE` is the project tree, lent writable: the root of every file you can \
             read, and the root every `written` path is relative to. {base} Write through this \
             call's two tools alone: {TOOLS_RULE} Write the files you have ready together in one \
             `write_files` call, and make a change within a file through `edit_files`. Change \
             code and tests as the prompt describes, never `spec/`, which the engine writes, and \
             change nothing the assignment does not ask for.\n\n\
             A contract's definition binds exactly: a route, a topic, a field, or a schema it \
             states is the one the code implements. A detail no contract or decision fixes is \
             yours to choose, by the prompt's conventions before your own judgement; a contract \
             that defines only a response leaves its route free within the decisions. Never \
             record such a choice in the specification. Where you cannot tell what an \
             obligation requires, or the layout cannot satisfy it, leave its id out of `covered` \
             rather than guess. A test of behaviour a definition governs expects the values it \
             states, never a value read back from the code. A recorded example is not a definition.\n\n",
            proposal = assignment.proposal,
            adapter = self.adapter_id,
            base = assignment::base(assignment),
        )?;
        write!(f, "{}\n\n", assignment::work(assignment))?;

        // on a repair, why the previous candidate's verdict did not pass
        if !self.failures.is_empty() {
            f.write_str(
                "## Failed verification\n\nThe previous build of this assignment was committed \
                 and verified, and its verdict did not pass. The tree holds what that build \
                 wrote, on the same base. Repair it so each of these passes, and keep what \
                 already works:\n\n",
            )?;
            for failure in self.failures {
                writeln!(f, "- {}", failure.describe(assignment))?;
            }
            f.write_str("\n")?;
        }

        // what the adapter scaffolded before the turn, where it scaffolded
        // anything, and what it quotes for the turn
        if let Some(scaffold) = self.scaffold {
            if let Some(brief) = scaffold.section() {
                write!(
                    f,
                    "What the adapter scaffolded for this build before this turn:\n\n{brief}\n\n"
                )?;
            }
            if !scaffold.files.is_empty() {
                write!(
                    f,
                    "The {count} the adapter scaffolded for this build {are} filled in place: \
                     change {one} through `edit_files`, or send the whole file through \
                     `write_files` with every marker and name the skeleton holds still in it; \
                     an entry that drops one is refused whole naming what it dropped, as a \
                     `delete` naming one of them is.{keyed}\n\n",
                    count = if scaffold.files.len() == 1 { "file" } else { "files" },
                    are = if scaffold.files.len() == 1 { "is" } else { "are" },
                    one = if scaffold.files.len() == 1 { "it" } else { "one" },
                    keyed = if scaffold.files.iter().any(|file| !file.markers.is_empty()) {
                        " A marker the brief quotes a key for is filled by one `edit_files` \
                         edit whose `find` is that key alone and whose `replace` is the text \
                         that takes the block's place, so its lines are never copied; a `find` \
                         copied from the brief matches where the formatter has broken its lines \
                         or moved its indentation."
                    } else {
                        ""
                    },
                )?;
            }
            if let Some(passages) = scaffold.quoted() {
                write!(f, "{passages}\n\n")?;
            }
        }

        // the records and the report rules
        write!(
            f,
            "Implement every operation above{kept} — {ids} — and nothing else.\n\n\
             The prompt's references are available through this call's `read_doc` tool \
             (`list_docs` enumerates them); load referenced bodies on demand.\n\n\
             Answer with one JSON object matching the report schema: `covered` lists each of \
             those ids the tree now satisfies, once each and no other id; `written` lists the \
             files the tools wrote, once each, as a `/`-separated path relative to \
             `$WORKSPACE`, and only a file the tree now holds; a file you wrote and leave out is \
             added for you. Leave an id out of `covered` rather than claim what the tree does \
             not hold. The report is never taken as a verdict: a separate verification judges \
             the tree.",
            kept = if assignment.keep.is_empty() { "" } else { " and keep every kept record" },
            ids = quoted_or_none(assignment.obligations()),
        )
    }
}

// The user turn of a verification. The lend carries the root, so the brief
// never names it.
struct VerifyBrief<'a> {
    adapter_id: &'a str,
    assignment: &'a Assignment,
}

impl Display for VerifyBrief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let assignment = self.assignment;
        let judged = assignment.judged();
        write!(
            f,
            "Verify proposal `{proposal}`, bound to adapter `{adapter}`.\n\n\
             `$WORKSPACE` is a clean copy of the candidate commit, lent with the shell for the \
             checks to run in. {base} You cannot change it: this call has no tool that writes \
             it, and the engine refuses the verdict when any file the commit tracks differs \
             after this turn. What the checks write beyond those, such as build output, is \
             discarded with the tree. A needed repair is not yours to make: report the check as \
             failed.\n\n\
             Run the checks the prompt names, and probe each record below as its scenarios \
             state it. {}\n\n",
            assignment::judged(&judged),
            proposal = assignment.proposal,
            adapter = self.adapter_id,
            base = assignment::candidate(assignment),
        )?;
        if judged.iter().any(|item| item.contract.is_some()) {
            f.write_str(
                "A scenario listed against a contract needs a check that names that contract in \
                 `contracts`, showing the scenario's behaviour honours the contract's definition. \
                 Take every expected value from the definition and the scenario, never from the \
                 code under test: a check of the definition alone, or one whose expectation is \
                 read back from the implementation, proves nothing. Where a scenario contradicts \
                 a contract, report its check `failed`, naming both in its `output`, and change \
                 neither. Where you cannot test a contract's definition itself, report that \
                 contract's check `unsupported`, naming in its `output` what you cannot check; it \
                 fails with a blank `output`, and stands only when every scenario listed against \
                 that contract has a passing check naming it.\n\n",
            )?;
        }
        let replays: Vec<String> =
            judged.iter().filter(|item| item.example.is_some()).map(ToString::to_string).collect();
        if !replays.is_empty() {
            write!(
                f,
                "Each of these replays a recorded example: {}. A replay is one check naming the \
                 requirement as `obligation` and the example's id as `example`, with no \
                 `scenario` and no `contracts`. Start the candidate from the example's `given` \
                 state, send its `when`, and compare what follows with its `then`. Take every \
                 expected value from the example, never from the code or the build's tests. A \
                 replay you cannot run is `skipped`, or `failed` naming why in its `output`; it \
                 is never `unsupported`. A replay never stands for a scenario check, and a \
                 scenario check never stands for a replay, so a requirement listed both ways \
                 needs both.\n\n",
                replays.join(", ")
            )?;
        }
        write!(f, "{}\n\n", assignment::work(assignment))?;
        f.write_str(
            "The prompt's references are available through this call's `read_doc` tool \
             (`list_docs` enumerates them); load referenced bodies on demand.\n\n\
             Answer with one JSON object matching the verdict schema: `checks` lists every check \
             you ran or meant to run. Each names the record it judges as `obligation`, the id \
             (`SCN-NNN`) of the `scenario` of that requirement it exercises where it exercises \
             one, never its position, the ids of the `contracts` it shows that requirement \
             honours, the recorded `example` it replays where it replays one, the `command` \
             run, its `status`, and the tail of its `output`. `status` is \
             `passed` or `failed` as the command's own outcome showed, `unsupported` for a \
             contract's definition you cannot check, and `skipped` for a check you did not run; \
             a check you did not run is never `passed`. Report what ran rather than what the \
             tree should hold.",
        )
    }
}

// Each id in backticks, comma-separated, or `none` for no id.
fn quoted_or_none<'a>(ids: impl Iterator<Item = &'a str>) -> String {
    let ids: Vec<&str> = ids.collect();
    if ids.is_empty() { "none".to_owned() } else { crate::quoted(ids) }
}
