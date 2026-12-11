//! Holds a roadmap lineage to the GitHub destination its operator confirmed.
//!
//! A destination is an issue repository and a Projects v2 board, named
//! explicitly and resolved fresh from GitHub on every use. Its visibility
//! is checked twice, once for each: a private board does not hide the
//! issues of a public repository.
//!
//! - [`destination`] resolves what a request names and answers whether the
//!   lineage stands authorized for it, or the [`Challenge`] to confirm.
//! - [`authorize`] stores the operator's confirmation of a fresh challenge.
//! - [`Authorized`] is the only way the engine writes to GitHub, and it
//!   checks the outgoing text and the destination again before each write.
//!
//! Neither [`destination`] nor a write reads or writes the staged proposal,
//! a breakdown, `spec/`, or a branch.

use std::fmt::{self, Display};

use omnia_sdk::{Error, ErrorKind, bad_gateway, bad_request, keyvalue, server_error};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::projection;
use crate::github::{self, Card, Issue, Matches, Observed, Project, Repository, Visibility};
use crate::secrets;

/// The state-store key every lineage's authorized destination is kept under, as `roadmap-destination.<target>.<lineage>`.
pub const DESTINATION_KEY: &str = "roadmap-destination";

// The shape of a stored authorization.
const VERSION: u32 = 1;

// The code of every refusal a fresh confirmation would lift.
const UNCONFIRMED: &str = "destination-unconfirmed";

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

/// The destination a request names, as GitHub resolves it now, for the operator to confirm.
///
/// Serialises as the `target`, the `requested` [`Destination`], the
/// resolved `repository` (`id`, canonical `name`, `visibility`) and
/// `project` (`id`, `organization`, `number`, `url`, `visibility`),
/// `public-issues` when the repository is public whatever the board's
/// visibility, and `confirmation`, a digest of all of these. Each
/// visibility is `public`, `private`, or `internal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Challenge {
    target: String,
    requested: Destination,
    repository: Repository,
    project: Project,
    public_issues: bool,
    confirmation: String,
}

impl Challenge {
    /// Returns the digest an operator passes to [`authorize`] to confirm this destination.
    #[must_use]
    pub fn confirmation(&self) -> &str {
        &self.confirmation
    }

    // Resolves what `request` names for `target` now.
    async fn resolve(target: &str, request: &Destination) -> Result<Self, Error> {
        if !emery_adapter::is_kebab(target) {
            return Err(bad_request!("target `{target}` is not a kebab-case name"));
        }
        let (owner, name) = request.validate()?;
        let resolved = github::resolve(owner, name, &request.organization, request.project).await?;
        let (repository, project) = (resolved.repository, resolved.project);
        if !repository.name.eq_ignore_ascii_case(&request.repository)
            || !project.organization.eq_ignore_ascii_case(&request.organization)
            || project.number != request.project
        {
            return Err(bad_gateway!(
                "GitHub resolved repository `{}` and project `{}` #{} for repository `{}` and \
                 project `{}` #{}",
                repository.name,
                project.organization,
                project.number,
                request.repository,
                request.organization,
                request.project
            ));
        }

        let mut challenge = Self {
            target: target.to_owned(),
            requested: request.clone(),
            public_issues: repository.visibility == Visibility::Public,
            repository,
            project,
            confirmation: String::new(),
        };
        challenge.confirmation = challenge.digest()?;
        Ok(challenge)
    }

    // The digest of every field, taken while `confirmation` is still empty.
    fn digest(&self) -> Result<String, Error> {
        let bytes = serde_json::to_vec(self).map_err(|error| server_error!("{error}"))?;
        let mut hasher = Sha256::new();
        hasher.update(b"emery destination\n");
        hasher.update(&bytes);
        Ok(hex::encode(hasher.finalize()))
    }

    // Where `self`, resolved fresh, stands against the authorization `stored`.
    fn standing(self, stored: Option<Self>) -> Result<Standing, Error> {
        let standing = match stored {
            None => Standing::Unconfirmed {
                challenge: self,
                reason: Reason::Absent,
            },
            Some(stored) if stored == self => Standing::Authorized(Authorized { challenge: self }),
            Some(stored) => Standing::Unconfirmed {
                reason: Reason::Changed {
                    fields: self.differences(&stored)?,
                },
                challenge: self,
            },
        };
        Ok(standing)
    }

    // Every field, dotted, where `self` and `other` differ, the digest aside.
    fn differences(&self, other: &Self) -> Result<Vec<String>, Error> {
        fn walk(path: &str, ours: &Value, theirs: &Value, found: &mut Vec<String>) {
            match (ours, theirs) {
                (Value::Object(ours), Value::Object(theirs)) => {
                    for (key, value) in ours {
                        let path =
                            if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                        walk(&path, value, theirs.get(key).unwrap_or(&Value::Null), found);
                    }
                }
                _ if ours != theirs => found.push(path.to_owned()),
                _ => {}
            }
        }
        let value = |challenge: &Self| {
            let mut value =
                serde_json::to_value(challenge).map_err(|error| server_error!("{error}"))?;
            if let Value::Object(fields) = &mut value {
                fields.remove("confirmation");
            }
            Ok::<_, Error>(value)
        };
        let mut found = Vec::new();
        walk("", &value(self)?, &value(other)?, &mut found);
        Ok(found)
    }

    fn lineage(&self) -> &str {
        &self.requested.lineage
    }

    // The refusal of a write to this destination, which stands unconfirmed
    // for the reason `why`. It names the digest that confirms the
    // destination as it stands now.
    fn refusal(&self, why: impl Display) -> Error {
        let (target, lineage) = (&self.target, self.lineage());
        let public = if self.public_issues { "; its issues are public" } else { "" };
        Error::bad_request(
            UNCONFIRMED,
            format!(
                "the GitHub destination of target `{target}`, lineage `{lineage}`, is not \
                 authorized: {why}. Confirm repository `{}` ({}) and project `{}` #{} ({}){public} \
                 before Emery writes to them, with confirmation `{}`",
                self.repository.name,
                self.repository.visibility,
                self.project.organization,
                self.project.number,
                self.project.visibility,
                self.confirmation,
            ),
        )
    }
}

/// Whether a lineage stands authorized for the destination its request names.
///
/// Serialises with `standing` naming the variant: `authorized` with the
/// confirmed `challenge`, or `unconfirmed` with the fresh `challenge` and
/// the `reason`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "standing")]
pub enum Standing {
    /// The destination is the one the operator confirmed, as it stands now.
    Authorized(Authorized),
    /// The destination needs the operator's confirmation before any write.
    Unconfirmed {
        /// The destination as GitHub resolves it now.
        challenge: Challenge,
        /// Why the destination stands unconfirmed.
        reason: Reason,
    },
}

impl Standing {
    // Requires the lineage, where it published before, to have published to
    // the destination as GitHub resolves it now, by node id.
    //
    // # Errors
    //
    // As `projection::require_destination`.
    pub(crate) async fn require_kept(&self) -> Result<(), Error> {
        let challenge = match self {
            Self::Authorized(authorized) => &authorized.challenge,
            Self::Unconfirmed { challenge, .. } => challenge,
        };
        projection::require_destination(
            &challenge.target,
            challenge.lineage(),
            &challenge.project.id,
            &challenge.repository.id,
        )
        .await
    }

    /// Returns the authorized destination.
    ///
    /// # Errors
    ///
    /// Returns [`omnia_sdk::ErrorKind::BadRequest`] with code
    /// `destination-unconfirmed` when the destination stands unconfirmed.
    pub fn authorized(self) -> Result<Authorized, Error> {
        match self {
            Self::Authorized(authorized) => Ok(authorized),
            Self::Unconfirmed { challenge, reason } => Err(challenge.refusal(reason)),
        }
    }
}

/// Why a destination stands unconfirmed.
///
/// Serialises with `reason` naming the variant: `absent`, or `changed`
/// with the dotted `fields` that differ from what was confirmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "reason")]
pub enum Reason {
    /// No confirmation is saved for the lineage.
    Absent,
    /// The destination, or the request naming it, differs from what was confirmed.
    Changed {
        /// Each field that differs, such as `repository.visibility`.
        fields: Vec<String>,
    },
}

impl Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absent => f.write_str("no confirmation is saved for it"),
            Self::Changed { fields } => {
                write!(f, "it changed since it was confirmed: {}", fields.join(", "))
            }
        }
    }
}

/// A destination the operator confirmed, and the engine's only way to write to GitHub.
///
/// It cannot be built from a request: only [`destination`] and
/// [`authorize`] return one. Serialises as the confirmed `challenge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Authorized {
    challenge: Challenge,
}

impl Authorized {
    /// Returns the confirmed destination.
    #[must_use]
    pub const fn challenge(&self) -> &Challenge {
        &self.challenge
    }

    /// Creates an issue titled `title` with `body` in the authorized repository.
    ///
    /// The title and body are checked for credentials first, then the
    /// destination is resolved and held to the stored confirmation again.
    /// Only then is the issue created.
    ///
    /// # Errors
    ///
    /// - Returns [`omnia_sdk::ErrorKind::BadRequest`]:
    ///   - with code `secret-detected` when the title or body carries a
    ///     credential, naming the field and the kind, never the value;
    ///   - with code `destination-unconfirmed` when the confirmation was
    ///     removed, or the destination or its visibility changed since;
    ///   - when GitHub refuses the credential or the request.
    /// - Returns [`omnia_sdk::ErrorKind::NotFound`] when GitHub finds no such
    ///   repository or project.
    /// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when GitHub is
    ///   unavailable or answers in an unexpected shape.
    /// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage or
    ///   comparing the destination with its confirmation fails.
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
            repository: self.challenge.repository.id.clone(),
            title,
            body,
        })
    }

    /// Puts the issue with node id `issue` on the authorized project; returns the project item's id.
    ///
    /// The destination is resolved and held to the stored confirmation
    /// again first.
    ///
    /// # Errors
    ///
    /// Returns the errors [`create_issue`](Self::create_issue) raises, but
    /// for `secret-detected`.
    pub async fn ensure_membership(&self, issue: &str) -> Result<String, Error> {
        self.recheck().await?;
        github::ensure_membership(&self.challenge.project.id, issue).await
    }

    // The issues of the authorized repository, open or closed, whose body
    // holds the word `phrase`. A read, so the destination is not rechecked.
    pub(crate) async fn find_issues(&self, phrase: &str) -> Result<Matches, Error> {
        github::find_issues(&self.challenge.repository.name, phrase).await
    }

    // The card the issue with node id `issue` has on the authorized project.
    pub(crate) async fn project_item(&self, issue: &str) -> Result<Option<Card>, Error> {
        github::project_item(&self.challenge.project.id, issue).await
    }

    // The issue with node id `issue` as it stands now, with its card on the
    // authorized project. A read, so the destination is not rechecked.
    pub(crate) async fn read_issue(&self, issue: &str) -> Result<Observed, Error> {
        github::read_issue(&self.challenge.project.id, issue).await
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
        &self.challenge.target
    }

    pub(crate) fn lineage(&self) -> &str {
        self.challenge.lineage()
    }

    pub(crate) const fn repository(&self) -> &Repository {
        &self.challenge.repository
    }

    pub(crate) const fn project(&self) -> &Project {
        &self.challenge.project
    }

    // Requires the destination to stand as it was checked, and the stored
    // confirmation to still name it.
    async fn recheck(&self) -> Result<(), Error> {
        let checked = &self.challenge;
        let fresh = Challenge::resolve(&checked.target, &checked.requested).await?;
        let stored = Grant::read(&checked.target, checked.lineage()).await?;
        let now = fresh.standing(stored)?.authorized()?.challenge;
        if now == *checked {
            return Ok(());
        }
        let fields = now.differences(checked)?;
        Err(now.refusal(Reason::Changed { fields }))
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

/// Resolves the destination `request` names and answers whether `target`'s lineage stands authorized for it.
///
/// The lineage stands authorized only while the destination GitHub resolves
/// now equals the one the operator confirmed, field for field: node ids,
/// canonical names, both visibilities, and the request itself. Otherwise
/// the answer is the fresh [`Challenge`] to confirm. Nothing is written.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when `target` or the
///   lineage is not kebab-case, a field of `request` is malformed, or
///   GitHub refuses the credential or the request.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] when GitHub finds no such
///   repository or project.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when GitHub is
///   unavailable, answers in an unexpected shape, or resolves another
///   destination than the one named.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage or comparing
///   the destination with its confirmation fails.
pub async fn destination(target: &str, request: &Destination) -> Result<Standing, Error> {
    let fresh = Challenge::resolve(target, request).await?;
    let stored = Grant::read(target, &request.lineage).await?;
    fresh.standing(stored)
}

/// Authorizes `target`'s lineage to write to the destination `request` names, as the operator confirmed it.
///
/// `confirmation` must be the [`Challenge::confirmation`] of the
/// destination as GitHub resolves it now. The authorization is stored apart
/// from the staged proposal and every breakdown, and replaces any earlier
/// one for the lineage.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code
///   `destination-unconfirmed` when `confirmation` does not match the fresh
///   challenge; nothing is stored.
/// - Returns every other error class [`destination`] raises.
pub async fn authorize(
    target: &str, request: &Destination, confirmation: &str,
) -> Result<Authorized, Error> {
    let fresh = Challenge::resolve(target, request).await?;
    if fresh.confirmation != confirmation {
        return Err(fresh.refusal(
            "the confirmation given does not match the destination as GitHub resolves it now",
        ));
    }
    Grant::write(&fresh).await?;
    tracing::info!(target = %target, lineage = %fresh.lineage(), "destination authorized");
    Ok(Authorized { challenge: fresh })
}

// A stored authorization: the challenge the operator confirmed.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Grant {
    version: u32,
    challenge: Challenge,
}

impl Grant {
    fn key(target: &str, lineage: &str) -> String {
        format!("{DESTINATION_KEY}.{target}.{lineage}")
    }

    async fn read(target: &str, lineage: &str) -> Result<Option<Challenge>, Error> {
        let key = Self::key(target, lineage);
        let value = keyvalue::default().await?.get_json::<Value>(&key).await.map_err(|error| {
            server_error!("reading the destination of `{target}`/`{lineage}`: {error}")
        })?;
        let Some(value) = value else {
            return Ok(None);
        };
        if value["version"] != VERSION {
            return Err(server_error!(
                "the destination of `{target}`/`{lineage}` is stored under version {}; this reads \
                 {VERSION}",
                value["version"]
            ));
        }
        let grant: Self = serde_json::from_value(value).map_err(|error| {
            server_error!("decoding the destination of `{target}`/`{lineage}`: {error}")
        })?;
        Ok(Some(grant.challenge))
    }

    async fn write(challenge: &Challenge) -> Result<(), Error> {
        let (target, lineage) = (&challenge.target, challenge.lineage());
        let grant = Self {
            version: VERSION,
            challenge: challenge.clone(),
        };
        keyvalue::default()
            .await?
            .set_json(&Self::key(target, lineage), &grant, None)
            .await
            .map_err(|error| {
                server_error!("storing the destination of `{target}`/`{lineage}`: {error}")
            })
    }
}
