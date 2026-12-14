//! Resolves the GitHub destination a roadmap lineage names, and gates every write to it.
//!
//! A destination is an issue repository and a Projects v2 board, named
//! explicitly and resolved fresh from GitHub on every use. The visibility
//! of each is read: a private board does not hide the issues of a public
//! repository.
//!
//! - [`Destination::resolve`] resolves what a request names.
//! - [`ResolvedDestination`] is the only way the engine writes to GitHub,
//!   and it checks the outgoing text and the destination again before each
//!   write.
//!
//! Neither [`Destination::resolve`] nor a write reads or writes the staged
//! proposal, a breakdown, `spec/`, or a branch.

use omnia_sdk::{Error, ErrorKind, bad_gateway, bad_request, conflict};
use serde::{Deserialize, Serialize};

use super::projection;
use crate::github::{self, Card, Issue, Matches, Observed, Project, Repository, Visibility};
use crate::secrets;

/// The GitHub destination a roadmap lineage publishes to, as the operator names it.
///
/// Every field is explicit. None is inferred from a checkout's remote, its
/// path, or a target's name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Destination {
    /// The organization that owns the Projects v2 board.
    pub organization: String,
    /// The board's number within the organization.
    pub project: u32,
    /// The issue repository, as `owner/name`.
    pub repository: String,
    /// The roadmap lineage the destination serves, kebab-case.
    pub lineage: String,
}

impl Destination {
    // The highest project number GitHub's GraphQL API, a signed 32-bit `Int`,
    // can name.
    const MAX_PROJECT: u32 = i32::MAX.unsigned_abs();

    /// Resolves this destination from GitHub for `target`, the only way to a [`ResolvedDestination`].
    ///
    /// Nothing is written.
    ///
    /// # Errors
    ///
    /// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when `target` or the
    ///   lineage is not kebab-case, a field is malformed, or GitHub refuses
    ///   the credential or the request.
    /// - Returns [`omnia_sdk::ErrorKind::NotFound`] when GitHub finds no such
    ///   repository or project.
    /// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when GitHub is
    ///   unavailable, answers in an unexpected shape, or resolves another
    ///   destination than the one named.
    pub async fn resolve(&self, target: &str) -> Result<ResolvedDestination, Error> {
        if !emery_adapter::is_kebab(target) {
            return Err(bad_request!("target `{target}` is not a kebab-case name"));
        }
        let (owner, name) = self.validate()?;
        let resolved = github::resolve(owner, name, &self.organization, self.project).await?;
        let (repository, project) = (resolved.repository, resolved.project);
        if !repository.name.eq_ignore_ascii_case(&self.repository)
            || !project.organization.eq_ignore_ascii_case(&self.organization)
            || project.number != self.project
        {
            return Err(bad_gateway!(
                "GitHub resolved repository `{}` and project `{}` #{} for repository `{}` and \
                 project `{}` #{}",
                repository.name,
                project.organization,
                project.number,
                self.repository,
                self.organization,
                self.project
            ));
        }

        Ok(ResolvedDestination {
            target: target.to_owned(),
            requested: self.clone(),
            public_issues: repository.visibility == Visibility::Public,
            repository,
            project,
        })
    }

    // The repository's owner and name, once every field is well formed.
    fn validate(&self) -> Result<(&str, &str), Error> {
        if !emery_adapter::is_kebab(&self.lineage) {
            return Err(bad_request!("lineage `{}` is not a kebab-case name", self.lineage));
        }
        if !is_login(&self.organization) {
            return Err(bad_request!(
                "organization `{}` is not a GitHub organization name",
                self.organization
            ));
        }
        if !(1..=Self::MAX_PROJECT).contains(&self.project) {
            return Err(bad_request!("project `{}` is not a Projects v2 number", self.project));
        }
        match self.repository.split_once('/') {
            Some((owner, name)) if is_login(owner) && is_repository_name(name) => Ok((owner, name)),
            _ => Err(bad_request!(
                "repository `{}` is not a GitHub repository, `owner/name`",
                self.repository
            )),
        }
    }
}

// A GitHub user or organization login: letters, digits, and single inner
// hyphens, at most 39 characters.
fn is_login(text: &str) -> bool {
    (1..=39).contains(&text.len())
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !text.starts_with('-')
        && !text.ends_with('-')
        && !text.contains("--")
}

fn is_repository_name(text: &str) -> bool {
    (1..=100).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && text != "."
        && text != ".."
}

/// A destination as GitHub resolves it, and the engine's only way to write to GitHub.
///
/// It cannot be built from a request: only [`Destination::resolve`] returns one.
/// Serialises as the `target`, the `requested` [`Destination`], the
/// resolved `repository` (`id`, canonical `name`, `visibility`) and
/// `project` (`id`, `organization`, `number`, `url`, `visibility`), and
/// `public-issues` when the repository is public whatever the board's
/// visibility. Each visibility is `public`, `private`, or `internal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct ResolvedDestination {
    target: String,
    requested: Destination,
    repository: Repository,
    project: Project,
    public_issues: bool,
}

impl ResolvedDestination {
    // Requires the lineage, where it published before, to have published to
    // this destination, by node id.
    //
    // # Errors
    //
    // As `projection::require_destination`.
    pub(crate) async fn require_kept(&self) -> Result<(), Error> {
        projection::require_destination(
            &self.target,
            self.lineage(),
            &self.project.id,
            &self.repository.id,
        )
        .await
    }

    /// Creates an issue titled `title` with `body` in the destination's repository.
    ///
    /// The title and body are checked for credentials first, then the
    /// destination is resolved again and must name the same repository and
    /// project. Only then is the issue created.
    ///
    /// # Errors
    ///
    /// - Returns [`omnia_sdk::ErrorKind::BadRequest`]:
    ///   - with code `secret-detected` when the title or body carries a
    ///     credential, naming the field and the kind, never the value;
    ///   - when GitHub refuses the credential or the request.
    /// - Returns [`omnia_sdk::ErrorKind::NotFound`] when GitHub finds no such
    ///   repository or project.
    /// - Returns [`omnia_sdk::ErrorKind::Conflict`] when the repository or
    ///   the project now resolves to another node; nothing is sent.
    /// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when GitHub is
    ///   unavailable or answers in an unexpected shape.
    pub async fn create_issue(&self, title: &str, body: &str) -> Result<Issue, Error> {
        let prepared = self.prepare_issue(title.to_owned(), body.to_owned()).await?;
        prepared.send().await.map_err(CreateFailure::into_error)
    }

    // Runs every check of `create_issue` and sends nothing, so a caller can
    // journal the create between the checks and the send. A failure here is
    // certain to have created no issue.
    pub(crate) async fn prepare_issue(
        &self, title: String, body: String,
    ) -> Result<PreparedIssue, Error> {
        screen_issue(&title, &body)?;
        self.recheck().await?;
        Ok(PreparedIssue {
            repository: self.repository.id.clone(),
            title,
            body,
        })
    }

    /// Puts the issue with node id `issue` on the destination's project; returns the project item's id.
    ///
    /// The destination is resolved again first and must name the same
    /// repository and project.
    ///
    /// # Errors
    ///
    /// Returns the errors [`create_issue`](Self::create_issue) raises, but
    /// for `secret-detected`.
    pub async fn ensure_membership(&self, issue: &str) -> Result<String, Error> {
        self.recheck().await?;
        github::ensure_membership(&self.project.id, issue).await
    }

    // The issues of the destination's repository, open or closed, whose body
    // holds the word `phrase`. A read, so the destination is not rechecked.
    pub(crate) async fn find_issues(&self, phrase: &str) -> Result<Matches, Error> {
        github::find_issues(&self.repository.name, phrase).await
    }

    // The card the issue with node id `issue` has on the destination's project.
    pub(crate) async fn project_item(&self, issue: &str) -> Result<Option<Card>, Error> {
        github::project_item(&self.project.id, issue).await
    }

    // The issue with node id `issue` as it stands now, with its card on the
    // destination's project. A read, so the destination is not rechecked.
    pub(crate) async fn read_issue(&self, issue: &str) -> Result<Observed, Error> {
        github::read_issue(&self.project.id, issue).await
    }

    // Runs every check before an update of the issue with node id `issue`
    // to `title` and `body`, as `prepare_issue` does for a create, and
    // sends nothing.
    pub(crate) async fn prepare_update(
        &self, issue: String, title: String, body: String,
    ) -> Result<PreparedUpdate, Error> {
        screen_issue(&title, &body)?;
        self.recheck().await?;
        Ok(PreparedUpdate { issue, title, body })
    }

    pub(crate) fn target(&self) -> &str {
        &self.target
    }

    pub(crate) fn lineage(&self) -> &str {
        &self.requested.lineage
    }

    pub(crate) const fn repository(&self) -> &Repository {
        &self.repository
    }

    pub(crate) const fn project(&self) -> &Project {
        &self.project
    }

    pub(crate) const fn public_issues(&self) -> bool {
        self.public_issues
    }

    // Requires the destination to resolve to the repository and project it
    // was resolved to, by node id.
    async fn recheck(&self) -> Result<(), Error> {
        let fresh = self.requested.resolve(&self.target).await?;
        let mut moved = Vec::new();
        if fresh.repository.id != self.repository.id {
            moved.push(format!(
                "repository `{}` resolves to `{}`, was `{}`",
                self.repository.name, fresh.repository.id, self.repository.id
            ));
        }
        if fresh.project.id != self.project.id {
            moved.push(format!(
                "project `{}` #{} resolves to `{}`, was `{}`",
                self.project.organization, self.project.number, fresh.project.id, self.project.id
            ));
        }
        if moved.is_empty() {
            return Ok(());
        }
        Err(conflict!(
            "the GitHub destination of target `{}`, lineage `{}`, changed during the run: {}; \
             nothing was sent",
            self.target,
            self.lineage(),
            moved.join(", and ")
        ))
    }
}

// An issue create that passed the write gate's checks and is not yet sent.
pub struct PreparedIssue {
    repository: String,
    title: String,
    body: String,
}

impl PreparedIssue {
    pub async fn send(self) -> Result<Issue, CreateFailure> {
        github::create_issue(&self.repository, &self.title, &self.body).await.map_err(|error| {
            match error.kind() {
                ErrorKind::BadRequest | ErrorKind::NotFound => CreateFailure::Refused(error),
                _ => CreateFailure::Unknown(error),
            }
        })
    }
}

// An issue update that passed the write gate's checks and is not yet sent.
// It sets the title and body alone.
pub struct PreparedUpdate {
    issue: String,
    title: String,
    body: String,
}

impl PreparedUpdate {
    pub async fn send(self) -> Result<Issue, Error> {
        github::update_issue(&self.issue, &self.title, &self.body).await
    }
}

// Why a sent create failed: GitHub refused it, so no issue exists, or its
// outcome is unknown, so one may.
pub enum CreateFailure {
    Refused(Error),
    Unknown(Error),
}

impl CreateFailure {
    pub fn into_error(self) -> Error {
        match self {
            Self::Refused(error) | Self::Unknown(error) => error,
        }
    }
}

// Refuses an issue `title` or `body` that carries a credential, naming the
// field and the kind, never the value.
pub fn screen_issue(title: &str, body: &str) -> Result<(), Error> {
    for (field, text) in [("title", title), ("body", body)] {
        if let Some(credential) = secrets::carried(text.as_bytes()) {
            return Err(Error::bad_request(
                "secret-detected",
                format!("the issue {field} carries {credential}, so nothing is sent to GitHub"),
            ));
        }
    }
    Ok(())
}
