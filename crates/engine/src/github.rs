//! Reaches GitHub through the native `emery:github` host interface the engine guest alone is granted.
//!
//! Each call is one request the host sends on the engine's behalf. A
//! refusal carries the class of the probe's failure and no GitHub response
//! text. Off `wasm32`, where the import is not linked, every call is a
//! server error.

use omnia_sdk::Error;
use serde::{Deserialize, Serialize};

#[cfg(target_arch = "wasm32")]
mod generated {
    #![allow(
        missing_docs,
        unsafe_code,
        clippy::pedantic,
        clippy::nursery,
        clippy::same_length_and_capacity,
        reason = "wit-bindgen generated bindings are not hand-maintained; the generated code cannot carry this workspace's lint posture"
    )]

    wit_bindgen::generate!({ path: "../../wit/github", world: "imports" });
}

/// Who can see an issue repository or a project, as GitHub reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Visibility {
    /// Anyone.
    Public,
    /// Only those granted access.
    Private,
    /// Members of the owning enterprise.
    Internal,
}

// An issue repository as GitHub resolved it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Repository {
    pub id: String,
    pub name: String,
    pub visibility: Visibility,
}

// A Projects v2 board as GitHub resolved it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub organization: String,
    pub number: u32,
    pub url: String,
    pub visibility: Visibility,
}

// The issue repository and project one resolve names.
pub struct Resolved {
    pub repository: Repository,
    pub project: Project,
}

/// An issue GitHub created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Issue {
    /// The issue's node id.
    pub id: String,
    /// The issue's web address.
    pub url: String,
}

// The repository `owner/repo` and project `number` of `organization`.
#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(clippy::unused_async, reason = "native builds keep the wasm32 signature")
)]
pub async fn resolve(
    owner: &str, repo: &str, organization: &str, number: u32,
) -> Result<Resolved, Error> {
    #[cfg(target_arch = "wasm32")]
    {
        let resolved =
            wit::resolve(owner.to_owned(), repo.to_owned(), organization.to_owned(), number)
                .await
                .map_err(|failure| refused("resolving the destination", failure))?;
        Ok(Resolved {
            repository: Repository {
                id: resolved.repository.id,
                name: resolved.repository.name,
                visibility: resolved.repository.visibility.into(),
            },
            project: Project {
                id: resolved.project.id,
                organization: resolved.project.organization,
                number: resolved.project.number,
                url: resolved.project.url,
                visibility: resolved.project.visibility.into(),
            },
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (owner, repo, organization, number);
        Err(unlinked())
    }
}

// Creates an issue titled `title` with `body` in the repository `repository`.
#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(clippy::unused_async, reason = "native builds keep the wasm32 signature")
)]
pub async fn create_issue(repository: &str, title: &str, body: &str) -> Result<Issue, Error> {
    #[cfg(target_arch = "wasm32")]
    {
        let issue = wit::create_issue(repository.to_owned(), title.to_owned(), body.to_owned())
            .await
            .map_err(|failure| refused("creating an issue", failure))?;
        Ok(Issue {
            id: issue.id,
            url: issue.url,
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (repository, title, body);
        Err(unlinked())
    }
}

// Puts the issue `issue` on the project `project`; returns the project item's id.
#[cfg_attr(
    not(target_arch = "wasm32"),
    expect(clippy::unused_async, reason = "native builds keep the wasm32 signature")
)]
pub async fn ensure_membership(project: &str, issue: &str) -> Result<String, Error> {
    #[cfg(target_arch = "wasm32")]
    {
        wit::ensure_membership(project.to_owned(), issue.to_owned())
            .await
            .map_err(|failure| refused("adding an issue to the project", failure))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (project, issue);
        Err(unlinked())
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn unlinked() -> Error {
    omnia_sdk::server_error!("GitHub is reached only from the engine guest")
}

#[cfg(target_arch = "wasm32")]
use self::generated::emery::github::projection as wit;

#[cfg(target_arch = "wasm32")]
impl From<wit::Visibility> for Visibility {
    fn from(visibility: wit::Visibility) -> Self {
        match visibility {
            wit::Visibility::Public => Self::Public,
            wit::Visibility::Private => Self::Private,
            wit::Visibility::Internal => Self::Internal,
        }
    }
}

// The refusal of the call doing `what`: the failure's class, never text
// GitHub answered with.
#[cfg(target_arch = "wasm32")]
fn refused(what: &str, failure: wit::Failure) -> Error {
    use omnia_sdk::{bad_gateway, bad_request, not_found};

    match failure {
        wit::Failure::MissingCredential => {
            bad_request!("{what} on GitHub: no GitHub credential is configured")
        }
        wit::Failure::Unauthenticated => {
            bad_request!("{what} on GitHub: GitHub did not accept the credential")
        }
        wit::Failure::Denied => bad_request!("{what} on GitHub: GitHub denied the request"),
        wit::Failure::InvalidRequest => {
            bad_request!("{what} on GitHub: the request is not one GitHub accepts")
        }
        wit::Failure::NotFound => {
            not_found!("{what} on GitHub: GitHub found no such repository, project, or issue")
        }
        wit::Failure::Unavailable => bad_gateway!("{what} on GitHub: GitHub is unavailable"),
        wit::Failure::UnexpectedResponse => {
            bad_gateway!("{what} on GitHub: GitHub answered in an unexpected shape")
        }
    }
}
