//! Version-control paths, repositories, and working copies.
//!
//! [`SourceClone`] manages cached source clones beneath [`ROOT`],
//! [`BuildRepo`] resolves the target repository a specification lives in and a
//! build lands in, and [`WorkingCopy`] manages isolated worktrees. A build
//! claims its tree beneath [`WORKTREES`] for itself alone. Historical ID
//! discovery needs no working copy.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub use emery_adapter::SPECIFICATION;
use emery_adapter::{SKIP_DIRS, is_kebab};
use omnia_sdk::vcs::{self, Change, Entry, LogEntry, Workspace};
use omnia_sdk::{Error, ErrorKind, bad_gateway, bad_request, server_error};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use crate::blueprint::Blueprint;
use crate::files;
use crate::id::{AdrId, ConId, ReqId, ScnId};

/// The directory beneath the project root that holds every clone and working copy.
pub const ROOT: &str = ".emery/vcs";

// Read copies lie outside `WORKTREES`, the build worker's shell root,
// so no worker's shell reaches another read's tree.
const READS: &str = "./.emery/vcs/reads";

/// The directory each build claims the tree it builds and verifies in beneath, one of its own per run.
///
/// A tree is `<target>.<n>`, for the lowest `n` nothing stands at: a
/// [`WorkingCopy::claim`] cut at the proposal's base.
pub const WORKTREES: &str = "./.emery/vcs/worktrees";

/// The remote a clone fetches from: the URL it was cloned from.
pub const ORIGIN: &str = "origin";

/// The commit a build into a cloned repository starts from: the origin's default branch, as the last fetch left it.
pub const DEFAULT_BRANCH: &str = "origin/HEAD";

/// Closes the description of the refusal to read a clone whose origin has no [`DEFAULT_BRANCH`].
///
/// [`BuildRepo::head`] raises it with code `revision-not-found`, so a
/// caller can key a recovery hint on it.
pub const NO_DEFAULT_BRANCH: &str = "has no `origin/HEAD`";

/// Describes the refusal to start a specification in the project repository, which has no commit.
///
/// [`BuildRepo::init`] and [`build`](crate::build::build) raise it with code
/// `base-not-sealed`, so a caller can key a recovery hint on it.
pub const NO_PROJECT_COMMIT: &str =
    "the project repository has no commit to hold the specification";

// The first-parent commits beneath a commit the history read takes at once.
const STRIDE: usize = 64;

/// The project's own checkout, as the capability names it and as a target's `repository` names it to build into.
pub const PROJECT: &str = ".";

/// The repository a build lands in when the target is not the project, by target name.
#[must_use]
pub fn target_path(name: &str) -> String {
    format!("./{ROOT}/repos/{name}")
}

fn is_not_found(error: &Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound) || error.code() == "not-found"
}

/// The highest requirement, decision and contract ids a target's `spec/` ever held, by kind.
///
/// A new record takes an id above these, so an id a retired record held is
/// never given to another. The same holds for each requirement's scenarios.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Used {
    /// The highest requirement id; `None` when no commit held one.
    pub requirement: Option<ReqId>,
    /// The highest decision id; `None` when no commit held one.
    pub decision: Option<AdrId>,
    /// The highest contract id; `None` when no commit held one.
    pub contract: Option<ConId>,
    // The highest scenario id each requirement held.
    pub(crate) scenarios: BTreeMap<ReqId, ScnId>,
}

impl Used {
    // Historical documents need not satisfy the current specification's rules.
    async fn read(&mut self, workspace: &Workspace, commit: &str) -> Result<(), Error> {
        let documents = [
            ("spec.json", "requirements"),
            ("design.json", "decisions"),
            ("contracts.json", "contracts"),
        ];
        for (name, records) in documents {
            let subject = Subject::Historical { commit, name };
            let entry = workspace
                .read(commit.to_owned(), format!("{SPECIFICATION}/{name}"), u64::MAX)
                .await
                .map_err(|error| subject.refusal(error))?;
            let bytes = match entry {
                None => continue,
                Some(Entry::File(bytes)) => bytes,
                Some(Entry::Link(target)) => target.into_bytes(),
                Some(Entry::Other) => {
                    return Err(server_error!("{subject} is neither a file nor a link"));
                }
            };
            let Ok(document) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                tracing::warn!(
                    commit,
                    name,
                    "a document of the history is not JSON; its ids are not read"
                );
                continue;
            };
            let held = document.get(records).and_then(serde_json::Value::as_array);
            for record in held.into_iter().flatten() {
                let Some(id) = record.get("id").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                if let Ok(id) = id.parse::<ReqId>() {
                    self.requirement = self.requirement.max(Some(id));
                    let scenarios = record.get("scenarios").and_then(serde_json::Value::as_array);
                    let highest = scenarios
                        .into_iter()
                        .flatten()
                        .filter_map(|scenario| scenario.get("id")?.as_str()?.parse::<ScnId>().ok())
                        .max();
                    if let Some(highest) = highest {
                        let held = self.scenarios.entry(id).or_insert(highest);
                        *held = (*held).max(highest);
                    }
                } else if let Ok(id) = id.parse::<AdrId>() {
                    self.decision = self.decision.max(Some(id));
                } else if let Ok(id) = id.parse::<ConId>() {
                    self.contract = self.contract.max(Some(id));
                }
            }
        }
        Ok(())
    }
}

/// A source's repository named by URL, cloned once beneath [`ROOT`].
///
/// Two URLs that spell one repository — differing in case of scheme or
/// host, a trailing `/` or `.git`, or the `git@host:path` form of an SSH
/// URL — share one clone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceClone {
    url: String,
    key: String,
}

impl SourceClone {
    /// Names the repository at `url`.
    #[must_use]
    pub fn new(url: &str) -> Self {
        let normalised = normalise(url);
        let digest = Sha256::digest(normalised.as_bytes());
        Self {
            url: url.trim().to_owned(),
            key: hex::encode(&digest[..8]),
        }
    }

    /// The URL as the run named it.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The deployment-local path of the clone, `./.emery/vcs/repos/<key>`.
    #[must_use]
    pub fn path(&self) -> String {
        format!("./{ROOT}/repos/{}", self.key)
    }

    /// Clones the repository, or brings the clone a run already has up to date with its origin.
    ///
    /// # Errors
    ///
    /// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code `revision-not-found` when the
    ///   URL names no repository.
    /// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when the remote refuses, cannot be
    ///   reached, or wants credentials.
    /// - Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails otherwise.
    pub async fn ensure(&self) -> Result<(), Error> {
        ensure(&self.url, &self.path()).await
    }

    /// The commit `revision` names in the clone.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::NotFound`] with code `revision-not-found` when the
    /// repository holds no such revision, and the classes
    /// [`ensure`](Self::ensure) names otherwise.
    pub async fn resolve(&self, revision: &str) -> Result<String, Error> {
        resolve_at(&self.path(), self.subject(), revision).await
    }

    fn subject(&self) -> Subject<'_> {
        Subject::Repository(&self.url)
    }
}

async fn resolve_at(at: &str, subject: Subject<'_>, revision: &str) -> Result<String, Error> {
    let workspace = subject.open(at).await?;
    resolve_in(&workspace, subject, revision)
        .await?
        .ok_or_else(|| revision_not_found(subject, format_args!("has no `{revision}`")))
}

async fn resolve_in(
    workspace: &Workspace, subject: Subject<'_>, revision: &str,
) -> Result<Option<String>, Error> {
    workspace.resolve(revision.to_owned()).await.map_err(|error| subject.refusal(error))
}

// The refusal of `subject`, which holds no commit where `missing` says.
fn revision_not_found(subject: Subject<'_>, missing: impl fmt::Display) -> Error {
    Error::not_found("revision-not-found", format!("{subject} {missing}"))
}

// One spelling for every URL that names one repository: trimmed, the
// `git@host:path` form as `ssh://git@host/path`, scheme and host lowercased,
// a trailing `/` and `.git` dropped.
fn normalise(url: &str) -> String {
    let url = url.trim();
    let url = match scp_like(url) {
        Some((authority, path)) => format!("ssh://{authority}/{path}"),
        None => url.to_owned(),
    };
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url.as_str()));
    let (authority, path) =
        if scheme.is_empty() { ("", rest) } else { rest.split_once('/').unwrap_or((rest, "")) };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path).trim_end_matches('/');
    if scheme.is_empty() {
        path.to_owned()
    } else {
        format!("{}://{}/{path}", scheme.to_ascii_lowercase(), authority.to_ascii_lowercase())
    }
}

// `user@host:path` and `host:path`, which git reads as SSH: a colon before
// any slash, and no scheme.
fn scp_like(url: &str) -> Option<(&str, &str)> {
    if url.contains("://") {
        return None;
    }
    let (authority, path) = url.split_once(':')?;
    (!authority.is_empty() && !authority.contains('/') && !path.starts_with("//"))
        .then_some((authority, path))
}

// Clones `url` at `at`, or fetches its origin when a run already cloned it:
// the clone is the one operation that creates its location, so a read or a
// fetch at a path the run does not hold yet is refused there.
async fn ensure(url: &str, at: &str) -> Result<(), Error> {
    let subject = Subject::Repository(url);
    match vcs::clone(url, at, None).await.map_err(|error| subject.refusal(error))? {
        Ok(_workspace) => {
            tracing::info!(repository = url, clone = at, "cloned");
            Ok(())
        }
        Err(_occupied) => {
            tracing::info!(repository = url, clone = at, "fetching");
            subject.open(at).await?.fetch(ORIGIN).await.map_err(|error| subject.refusal(error))
        }
    }
}

// What a run addressed when the capability refused, which decides the
// class and code the refusal reaches the operator as.
#[derive(Clone, Copy)]
enum Subject<'a> {
    Project,
    Repository(&'a str),
    Target(&'a str),
    WorkingCopy(&'a str),
    Historical { commit: &'a str, name: &'a str },
}

impl Subject<'_> {
    async fn open(self, at: &str) -> Result<Workspace, Error> {
        vcs::open(at).await.map_err(|error| self.refusal(error))
    }

    fn refusal(self, error: impl Into<Error>) -> Error {
        let error = error.into();
        match error.kind() {
            ErrorKind::NotFound => Error::not_found(
                "revision-not-found",
                if error.description().is_empty() {
                    format!("{self} has no such revision")
                } else {
                    format!("{self}: {}", error.description())
                },
            ),
            ErrorKind::BadRequest
                if matches!(error.code(), "repository-required" | "base-not-sealed") =>
            {
                error
            }
            ErrorKind::Conflict if error.code() == "pending" => Error::bad_request(
                "base-not-sealed",
                format!("{self} holds pending changes: {}", error.description()),
            ),
            ErrorKind::BadGateway => bad_gateway!("{self}: {}", error.description()),
            ErrorKind::ServerError if error.code() == "denied" => match self {
                Self::Project => Error::bad_request(
                    "repository-required",
                    "the project directory is not a repository",
                ),
                Self::Repository(_) | Self::Historical { .. } => {
                    server_error!("{self} was refused: {}", error.description())
                }
                Self::Target(_) | Self::WorkingCopy(_) => {
                    server_error!("{self} is not a repository")
                }
            },
            ErrorKind::ServerError if error.code() == "not-found" => match self {
                Self::Project => Error::bad_request(
                    "repository-required",
                    "the project directory is not a repository",
                ),
                Self::Repository(_)
                | Self::Target(_)
                | Self::WorkingCopy(_)
                | Self::Historical { .. } => Error::not_found(
                    "revision-not-found",
                    format!("{self}: {}", error.description()),
                ),
            },
            _ => server_error!("{self}: {}", error.description()),
        }
    }
}

impl fmt::Display for Subject<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Project => f.write_str("the project repository"),
            Self::Repository(url) => write!(f, "repository `{url}`"),
            Self::Target(name) => write!(f, "the target repository `{}`", target_path(name)),
            Self::WorkingCopy(at) => write!(f, "working copy `{at}`"),
            Self::Historical { commit, name } => {
                write!(f, "`{SPECIFICATION}/{name}` at historical commit `{commit}`")
            }
        }
    }
}

/// The target as a run names it: the name its repository is kept under and where that repository is.
///
/// A run's `[target]` table, or its command line, carries one; a verb
/// settles it into a [`BuildRepo`] through [`repo`](TargetRef::repo).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetRef {
    /// The target's name, kebab-case, which its repository is kept under.
    pub name: String,
    /// Where the repository is: [`PROJECT`] for the project checkout, a URL
    /// for a clone, `None` for a repository the engine creates and keeps.
    pub repository: Option<String>,
}

impl TargetRef {
    /// The repository the target names.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::BadRequest`] when the name is not kebab-case.
    pub fn repo(&self) -> Result<BuildRepo, Error> {
        BuildRepo::settle(&self.name, self.repository.as_deref())
    }
}

/// The repository a specification lives in, a build's base comes from, and its result branch moves in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildRepo {
    /// The project's own repository, read through the `.` mount.
    Project,
    /// The target's own repository, at [`target_path`] of its name: a clone
    /// of `url`, or, with none, the one the engine creates and keeps.
    Target {
        /// The target's name, which the repository is kept under.
        name: String,
        /// The URL the repository is cloned from, when the target names one.
        url: Option<String>,
    },
}

impl BuildRepo {
    /// The repository a target named `name` keeps at `repository`: the project for [`PROJECT`], a clone for a URL, a created one for none.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::BadRequest`] when `name` is not kebab-case.
    pub fn settle(name: &str, repository: Option<&str>) -> Result<Self, Error> {
        if !is_kebab(name) {
            return Err(bad_request!("target `{name}` is not a kebab-case name"));
        }
        Ok(match repository {
            Some(PROJECT) => Self::Project,
            url => Self::Target {
                name: name.to_owned(),
                url: url.map(str::to_owned),
            },
        })
    }

    /// The deployment-local path a working copy is cut from.
    #[must_use]
    pub fn path(&self) -> String {
        match self {
            Self::Project => PROJECT.to_owned(),
            Self::Target { name, .. } => target_path(name),
        }
    }

    // Whether this is the repository the engine keeps, the only kind that
    // may hold a new target.
    pub(crate) const fn is_kept(&self) -> bool {
        matches!(self, Self::Target { url: None, .. })
    }

    // The name of the repository the engine keeps, refusing the other two:
    // the project checkout and a clone are never laid by the engine.
    // Proposing and building agree on this.
    pub(crate) fn kept(&self) -> Result<&str, Error> {
        match self {
            Self::Target { name, url: None } => Ok(name),
            Self::Project => Err(Error::bad_request("base-not-sealed", NO_PROJECT_COMMIT)),
            Self::Target { url: Some(_), .. } => {
                Err(server_error!("{} answered no commit to seal over", self.path()))
            }
        }
    }

    /// The name of the commit [`head`](Self::head) answers, as an operator spells it.
    ///
    /// `HEAD` for the project checkout and a created repository, and
    /// [`DEFAULT_BRANCH`] for a clone.
    #[must_use]
    pub const fn head_name(&self) -> &'static str {
        match self {
            Self::Target { url: Some(_), .. } => DEFAULT_BRANCH,
            Self::Project | Self::Target { url: None, .. } => "HEAD",
        }
    }

    /// The commit the repository stands at, with the repository brought to where it can be read.
    ///
    /// - The project's is the commit its checkout sits on, whatever it
    ///   holds pending.
    /// - A clone's is [`DEFAULT_BRANCH`], the origin's default branch:
    ///   cloned when the run has no clone, fetched when it has one.
    /// - A created repository's is its head.
    ///
    /// `None` when the project checkout has no commit yet, or no run has
    /// created the created repository, or one created it and stopped before
    /// its first commit.
    ///
    /// # Errors
    ///
    /// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code `repository-required` when
    ///   the project is no repository.
    /// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code `revision-not-found` when the
    ///   URL names no repository or the clone has no default branch.
    /// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when the remote refuses, cannot be
    ///   reached, or wants credentials.
    /// - Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails otherwise.
    pub async fn head(&self) -> Result<Option<String>, Error> {
        Ok(self.at_head().await?.and_then(|(_, head)| head))
    }

    // An unborn checkout can coexist with a result branch (git switch
    // --orphan). Only an absent repository implies that both refs are absent.
    pub(crate) async fn refs(
        &self, branch: &str,
    ) -> Result<(Option<String>, Option<String>), Error> {
        let Some((workspace, head)) = self.at_head().await? else {
            return Ok((None, None));
        };
        let result = workspace
            .bookmark(branch.to_owned())
            .await
            .map_err(|error| self.subject().refusal(error))?;
        Ok((head, result))
    }

    async fn at_head(&self) -> Result<Option<(Workspace, Option<String>)>, Error> {
        let workspace = match self {
            Self::Project => self.open().await?,
            Self::Target { name, url: Some(url) } => {
                let at = target_path(name);
                ensure(url, &at).await?;
                let workspace = Subject::Repository(url).open(&at).await?;
                let subject = Subject::Repository(url);
                let head = resolve_in(&workspace, subject, DEFAULT_BRANCH)
                    .await?
                    .ok_or_else(|| revision_not_found(subject, NO_DEFAULT_BRANCH))?;
                return Ok(Some((workspace, Some(head))));
            }
            Self::Target { name, url: None } => match vcs::open(&target_path(name)).await {
                Err(error) if is_not_found(&error) => return Ok(None),
                Err(error) => return Err(self.subject().refusal(error)),
                Ok(workspace) => workspace,
            },
        };
        let head = workspace.head().await.map_err(|error| self.subject().refusal(error))?;
        Ok(Some((workspace, head)))
    }

    /// Holds `head`, the commit the repository stands at, as the one a build starts from.
    ///
    /// The project's checkout must hold nothing pending outside the
    /// engine's own [`SKIP_DIRS`], so a build starts from a sealed tree; a
    /// clone's and a created repository's head is its base as it stands.
    ///
    /// # Errors
    ///
    /// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code `repository-required` when
    ///   the project is no repository, and with code `base-not-sealed` when
    ///   its checkout holds pending changes, listed.
    /// - Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails otherwise.
    pub async fn base(&self, head: &str) -> Result<String, Error> {
        if matches!(self, Self::Project) {
            project_clean().await?;
        }
        Ok(head.to_owned())
    }

    /// Starts the repository the engine keeps with a first commit holding an empty specification, and answers that commit.
    ///
    /// A repository a run created and left without a commit is completed,
    /// and one that already has a commit is left as it stands. Where this
    /// run's start fails, a first commit another run made at the same moment
    /// is answered instead, when it has no parent and holds the empty
    /// specification alone. The other two kinds are never started: the
    /// project is the operator's and a clone is its origin's.
    ///
    /// # Errors
    ///
    /// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code `base-not-sealed` for
    ///   the project repository.
    /// - Returns [`omnia_sdk::ErrorKind::ServerError`] for a clone; when a link
    ///   or a file with other bytes stands where an empty document goes,
    ///   or Git would commit anything but the three documents, or leaves one out,
    ///   naming the repository and each path, with nothing committed; when the first
    ///   commit holds nothing; or when the capability fails.
    pub async fn init(&self) -> Result<String, Error> {
        let name = self.kept()?;
        let at = target_path(name);
        if vcs::init(&at).await.map_err(|error| self.subject().refusal(error))?.is_ok() {
            tracing::info!(repository = %at, "created the target repository");
        }
        if let Some(first) = head(&at).await? {
            return Ok(first);
        }
        match start(name, &at).await {
            Ok(first) => {
                tracing::info!(repository = %at, commit = %first, "started the target repository");
                Ok(first)
            }
            Err(failed) => self.started_beside(&at, failed).await,
        }
    }

    // The first commit another run started the repository at `at` with while
    // this run's start failed: read once, and answered only when it has no
    // parent and holds the empty specification alone. Anything else, a read
    // that fails included, answers `failed`, and nothing is committed.
    async fn started_beside(&self, at: &str, failed: Error) -> Result<String, Error> {
        let first = match head(at).await {
            Ok(Some(first)) => first,
            Ok(None) => return Err(failed),
            Err(error) => {
                tracing::warn!(repository = %at, %error, "the head could not be read again");
                return Err(failed);
            }
        };
        let started = async {
            if self.parent(&first).await?.is_some() {
                return Ok(false);
            }
            let copy = WorkingCopy::read(at, "revision", &first).await?;
            let empty = holds_empty(copy.path());
            settled(empty, copy.remove().await)
        };
        match started.await {
            Ok(true) => {
                tracing::info!(repository = %at, commit = %first, "another run started the target repository");
                Ok(first)
            }
            Ok(false) => Err(failed),
            Err(error) => {
                tracing::warn!(repository = %at, commit = %first, %error, "the commit standing could not be read");
                Err(failed)
            }
        }
    }

    /// The commit the local branch `name` points at; `None` when the repository has no such branch.
    ///
    /// A tag or a remote's branch of the same spelling is never read.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails.
    pub async fn branch(&self, name: &str) -> Result<Option<String>, Error> {
        self.open()
            .await?
            .bookmark(name.to_owned())
            .await
            .map_err(|error| self.subject().refusal(error))
    }

    /// The first parent of `commit`; `None` for a commit with no parent.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails.
    pub async fn parent(&self, commit: &str) -> Result<Option<String>, Error> {
        self.open()
            .await?
            .resolve(format!("{commit}^"))
            .await
            .map_err(|error| self.subject().refusal(error))
    }

    /// Whether the repository holds `commit`.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails.
    pub async fn holds(&self, commit: &str) -> Result<bool, Error> {
        let found = self
            .open()
            .await?
            .resolve(format!("{commit}^{{commit}}"))
            .await
            .map_err(|error| self.subject().refusal(error))?;
        Ok(found.is_some())
    }

    /// Whether `descendant` descends from `ancestor` in the repository.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::NotFound`] with code `revision-not-found` when the
    /// repository holds neither commit, and [`omnia_sdk::ErrorKind::ServerError`] when the
    /// capability fails otherwise.
    pub async fn descends(&self, ancestor: &str, descendant: &str) -> Result<bool, Error> {
        self.open()
            .await?
            .is_ancestor(ancestor.to_owned(), descendant.to_owned())
            .await
            .map_err(|error| self.subject().refusal(error))
    }

    /// The highest ids `spec/` held at any commit `tip` reaches through any parent, `tip` itself excepted.
    ///
    /// The caller reads `tip`. Earlier documents are read as committed,
    /// without checkouts. Absent documents and malformed JSON contribute no IDs.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::NotFound`] with code `revision-not-found` when the
    /// repository lacks a revision, [`omnia_sdk::ErrorKind::BadGateway`] when
    /// the backend is unavailable, and [`omnia_sdk::ErrorKind::ServerError`]
    /// when a document cannot otherwise be read.
    pub async fn used(&self, tip: &str) -> Result<Used, Error> {
        let workspace = self.open().await?;
        let (logged, roots) = self.walk(&workspace, tip).await?;
        let commits = logged.into_iter().map(|entry| entry.id).chain(roots);
        let mut used = Used::default();
        let mut count = 0;
        for commit in commits.filter(|id| id != tip) {
            used.read(&workspace, &commit).await?;
            count += 1;
        }
        tracing::debug!(commits = count, ?used, "history read for the ids it held");
        Ok(used)
    }

    // Each commit `tip` reaches through any parent, `tip` included, with its
    // message. A commit with no parent is left out: no log reads its message.
    pub(crate) async fn history(&self, tip: &str) -> Result<Vec<LogEntry>, Error> {
        Ok(self.walk(&self.open().await?, tip).await?.0)
    }

    // Every commit `tip` reaches through any parent: each with a parent as
    // its log entry, then each root, which no log reads.
    async fn walk(
        &self, workspace: &Workspace, tip: &str,
    ) -> Result<(Vec<LogEntry>, Vec<String>), Error> {
        // a first-parent stride at a time; a line stops at a commit another
        // logged, and a root, which no stride logs, is taken alone
        let mut seen = BTreeSet::new();
        let (mut logged, mut roots) = (Vec::new(), Vec::new());
        let mut pending = vec![tip.to_owned()];
        'history: while let Some(at) = pending.pop() {
            if seen.contains(&at) {
                continue;
            }
            let Some(below) = self.beneath(workspace, &at).await? else {
                seen.insert(at.clone());
                roots.push(at);
                continue;
            };
            let entries = workspace
                .log_all(&at, Some(&below))
                .await
                .map_err(|error| self.subject().refusal(error))?;
            if entries.is_empty() {
                return Err(server_error!(
                    "{} read no commit from `{at}` back to `{below}`",
                    self.path()
                ));
            }
            for entry in entries {
                if !seen.insert(entry.id.clone()) {
                    continue 'history;
                }
                for n in 2.. {
                    let parent = workspace
                        .resolve(format!("{}^{n}", entry.id))
                        .await
                        .map_err(|error| self.subject().refusal(error))?;
                    let Some(parent) = parent else { break };
                    pending.push(parent);
                }
                logged.push(entry);
            }
            pending.push(below);
        }
        Ok((logged, roots))
    }

    // The first-parent ancestor of `commit` at most `STRIDE` commits below
    // it, the stride halved near the root; `None` when `commit` is the root.
    async fn beneath(&self, workspace: &Workspace, commit: &str) -> Result<Option<String>, Error> {
        let mut stride = STRIDE;
        loop {
            let below = workspace
                .resolve(format!("{commit}~{stride}"))
                .await
                .map_err(|error| self.subject().refusal(error))?;
            if below.is_some() || stride == 1 {
                return Ok(below);
            }
            stride /= 2;
        }
    }

    async fn open(&self) -> Result<Workspace, Error> {
        self.subject().open(&self.path()).await
    }

    fn subject(&self) -> Subject<'_> {
        match self {
            Self::Project => Subject::Project,
            Self::Target { url: Some(url), .. } => Subject::Repository(url),
            Self::Target { name, url: None } => Subject::Target(name),
        }
    }
}

// Holds the project checkout to nothing pending outside the engine's own
// directories, so a build starts from a sealed tree.
async fn project_clean() -> Result<(), Error> {
    let pending = pending(PROJECT).await?;
    let unsealed: Vec<String> = pending
        .into_iter()
        .map(|change| change.path)
        .filter(|path| !path.split('/').next().is_some_and(|first| SKIP_DIRS.contains(&first)))
        .collect();
    if !unsealed.is_empty() {
        return Err(Error::bad_request(
            "base-not-sealed",
            format!("the project checkout holds pending changes: {}", unsealed.join(", ")),
        ));
    }
    Ok(())
}

/// A working copy cut from a repository for one run, on no label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingCopy {
    at: String,
}

impl WorkingCopy {
    /// Cuts a working copy of `repo` on `revision` in a directory claimed for this run alone beneath [`WORKTREES`].
    ///
    /// The directory is `<stem>.<n>` for the lowest `n` nothing stands at,
    /// so a copy an earlier or a concurrent run holds is never removed or
    /// reused. A claim the cut fails in is given up.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::NotFound`] with code `revision-not-found` when the
    /// repository holds no such revision, and [`omnia_sdk::ErrorKind::ServerError`] when
    /// no directory can be claimed, a link stands on the way to it, or the
    /// capability fails otherwise.
    pub async fn claim(repo: &str, stem: &str, revision: &str) -> Result<Self, Error> {
        Self::claimed(WORKTREES, repo, stem, revision).await
    }

    /// Cuts a working copy of `repo` on `revision` to read, claimed as [`claim`](Self::claim) claims one but outside [`WORKTREES`].
    ///
    /// No build worker's shell reaches the copy, and no read removes or
    /// reuses another's.
    ///
    /// # Errors
    ///
    /// As [`claim`](Self::claim).
    pub async fn read(repo: &str, stem: &str, revision: &str) -> Result<Self, Error> {
        Self::claimed(READS, repo, stem, revision).await
    }

    async fn claimed(parent: &str, repo: &str, stem: &str, revision: &str) -> Result<Self, Error> {
        let at = files::claim(parent, stem)?;
        let copy = Self::checkout(&at);
        let cut = async {
            copy.subject()
                .open(repo)
                .await?
                .add(&at, revision)
                .await
                .map_err(|error| copy.subject().refusal(error))?
                .map(|_workspace| ())
                .map_err(|_occupied| server_error!("the working copy could not be cut at `{at}`"))
        }
        .await;
        if let Err(error) = cut {
            give_up(&at);
            return Err(error);
        }
        Ok(copy)
    }

    /// A repository's own checkout at `at`, addressed as a working copy that is never removed.
    #[must_use]
    pub fn checkout(at: &str) -> Self {
        Self { at: at.to_owned() }
    }

    /// The deployment-local path of the working copy.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.at
    }

    /// What the working copy holds that its head does not.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails.
    pub async fn pending(&self) -> Result<Vec<Change>, Error> {
        pending(&self.at).await
    }

    /// Seals every pending change as one commit under `message`; `None` when there is nothing to seal.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails.
    pub async fn commit(&self, message: &str) -> Result<Option<String>, Error> {
        commit(&self.at, message).await
    }

    pub(crate) async fn publish(
        &self, branch: &str, commit: &str, expected: Option<&str>,
    ) -> Result<(), Error> {
        use vcs::types::Precondition;
        let when =
            expected.map_or(Precondition::Absent, |tip| Precondition::Matches(tip.to_owned()));
        self.open()
            .await?
            .set_bookmark(branch.to_owned(), commit.to_owned(), Some(when))
            .await
            .map_err(|error| self.subject().refusal(error))?
            .map_err(|conflict| {
                let now = conflict
                    .current
                    .as_ref()
                    .map_or_else(|| "absent".to_owned(), |tip| format!("at `{tip}`"));
                Error::bad_request("proposal-stale", format!(
                    "result branch `{branch}` is now {now}; left candidate `{commit}` unpublished"
                ))
                .with_detail(json!({
                    "branch": branch,
                    "tip": conflict.current,
                    "candidate": commit,
                }))
            })
    }

    /// Removes the working copy and everything it holds.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails.
    pub async fn remove(self) -> Result<(), Error> {
        self.open().await?.remove().await.map_err(|error| self.subject().refusal(error))
    }

    // Removes every copy, each attempted whatever another answered: the
    // first failure is answered and each later one logged.
    pub(crate) async fn remove_all(copies: Vec<Self>) -> Result<(), Error> {
        let mut first = None;
        for copy in copies {
            let at = copy.at.clone();
            if let Err(error) = copy.remove().await {
                if first.is_none() {
                    first = Some(error);
                } else {
                    tracing::warn!(at, %error, "a claimed copy could not be removed");
                }
            }
        }
        first.map_or(Ok(()), Err)
    }

    async fn open(&self) -> Result<Workspace, Error> {
        self.subject().open(&self.at).await
    }

    fn subject(&self) -> Subject<'_> {
        Subject::WorkingCopy(&self.at)
    }
}

// Writes the empty specification into the repository at `at` and commits it
// as the first commit. A document is created only where nothing stands, and
// one standing in the empty specification's bytes is left, so no run
// truncates what another is about to commit. Git must see the three
// documents alone as pending; nothing to commit is Git leaving them out.
async fn start(target: &str, at: &str) -> Result<String, Error> {
    let documents = Blueprint::empty().documents()?;
    let (mut held, mut absent) = (Vec::new(), Vec::new());
    for (name, body) in documents.named() {
        let path = format!("{SPECIFICATION}/{name}");
        match files::read_entry(at, &path)? {
            None => absent.push((path, body)),
            Some((files::EntryKind::File, bytes)) if bytes == body.as_bytes() => {}
            Some((files::EntryKind::Link, _)) => {
                held.push(format!("- `{path}` is a symbolic link: move it out"));
            }
            Some(_) => held.push(format!(
                "- `{path}` holds other bytes than the empty specification: move it out"
            )),
        }
    }
    if !held.is_empty() {
        return Err(server_error!(
            "the first commit of the target repository `{at}` would overwrite what stands \
             there, so nothing was written or committed:\n{}",
            held.join("\n")
        ));
    }
    for (path, body) in absent {
        files::create(at, &path, body.as_bytes())?;
    }

    // all Git would commit, then the first commit
    let expected: BTreeSet<String> =
        documents.named().iter().map(|(name, _)| format!("{SPECIFICATION}/{name}")).collect();
    let pending: BTreeSet<String> =
        pending(at).await?.into_iter().map(|change| change.path).collect();
    if !pending.is_empty() && pending != expected {
        return Err(first_commit_refusal(at, &expected, &pending));
    }
    commit(at, &format!("Start target {target}")).await?.ok_or_else(|| {
        server_error!(
            "the first commit of the target repository `{at}` holds nothing: Git left \
             `{SPECIFICATION}/` out of it, so check the ignore rules that apply there"
        )
    })
}

// Whether the tree at `at` holds the empty specification alone: `spec/`
// beside nothing but `.git`, holding the three documents in their empty
// bytes and nothing else, none a link.
fn holds_empty(at: &str) -> Result<bool, Error> {
    let has = |entries: &[files::Entry], name: &str, kind| {
        entries.iter().any(|entry| entry.name == name && entry.kind == kind)
    };
    let root = files::list(at, ".")?;
    if root.len() != 2
        || !has(&root, ".git", files::EntryKind::File)
        || !has(&root, SPECIFICATION, files::EntryKind::Directory)
    {
        return Ok(false);
    }
    let documents = Blueprint::empty().documents()?;
    let entries = files::list(at, SPECIFICATION)?;
    if entries.len() != documents.named().len() {
        return Ok(false);
    }
    for (name, body) in documents.named() {
        if !has(&entries, name, files::EntryKind::File) {
            return Ok(false);
        }
        match files::read_entry(at, &format!("{SPECIFICATION}/{name}"))? {
            Some((files::EntryKind::File, bytes)) if bytes == body.as_bytes() => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

// What a read answers once the copies it read in are removed: the read's own
// failure stands, and a removal failing after it is logged; a removal
// failing after a read that succeeded is the run's failure.
pub(crate) fn settled<T>(read: Result<T, Error>, removed: Result<(), Error>) -> Result<T, Error> {
    match (read, removed) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(removal)) => Err(removal),
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(removal)) => {
            tracing::warn!(%removal, "a claimed copy could not be removed after the run failed");
            Err(error)
        }
    }
}

// The refusal of a first commit that would not hold the empty specification alone:
// each document Git does not see as a change, and each other path it would
// commit. Nothing was committed.
fn first_commit_refusal(
    at: &str, expected: &BTreeSet<String>, pending: &BTreeSet<String>,
) -> Error {
    let mut listed = Vec::new();
    for path in expected.difference(pending) {
        listed.push(format!("- `{path}` is left out: check the ignore rules that apply there"));
    }
    for path in pending.difference(expected) {
        listed.push(format!("- `{path}` stands beside the specification: remove it"));
    }
    server_error!(
        "the first commit of the target repository `{at}` would not hold the empty \
         specification alone, so nothing was committed:\n{}",
        listed.join("\n")
    )
}

// Gives up a claim nothing was laid in; a claim that will not go is logged,
// since the failure that ended the claim is the run's.
fn give_up(at: &str) {
    if let Err(error) = files::remove_tree(at) {
        tracing::warn!(at, %error, "a claimed tree could not be given up");
    }
}

/// What the tree at `at`, a working copy or a repository's own checkout, holds that its head does not.
///
/// # Errors
///
/// Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails.
pub async fn pending(at: &str) -> Result<Vec<Change>, Error> {
    let subject = Subject::WorkingCopy(at);
    subject.open(at).await?.status_all().await.map_err(|error| subject.refusal(error))
}

/// Seals every pending change of the tree at `at`, a working copy or a repository's own checkout, as one commit under `message`.
///
/// The tree then sits on the new commit. A detached working copy moves no
/// branch. A repository's own checkout advances the branch it is on.
/// `None` when nothing is pending.
///
/// # Errors
///
/// Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails.
pub async fn commit(at: &str, message: &str) -> Result<Option<String>, Error> {
    let subject = Subject::WorkingCopy(at);
    subject.open(at).await?.commit(message.to_owned()).await.map_err(|error| subject.refusal(error))
}

/// The commit the tree at `at` sits on; `None` while its repository has no commit.
///
/// # Errors
///
/// Returns [`omnia_sdk::ErrorKind::ServerError`] when the capability fails.
pub async fn head(at: &str) -> Result<Option<String>, Error> {
    let subject = Subject::WorkingCopy(at);
    subject.open(at).await?.head().await.map_err(|error| subject.refusal(error))
}
