//! Reaches GitHub through the native `emery:github` host interface the engine guest alone is granted.
//!
//! Each call is one request the host sends on the engine's behalf. A
//! refusal carries the class of the probe's failure and no GitHub response
//! text. Off `wasm32`, where the import is not linked, every call is a
//! server error.

use serde::{Deserialize, Serialize};

/// The phrase a refusal of a GitHub call carries when the host holds no GitHub credential.
pub const NO_CREDENTIAL: &str = "no GitHub credential is configured";

#[cfg(target_arch = "wasm32")]
pub use self::linked::{
    create_issue, ensure_membership, find_issues, project_item, read_issue, resolve, update_issue,
};
#[cfg(not(target_arch = "wasm32"))]
pub use self::unlinked::{
    create_issue, ensure_membership, find_issues, project_item, read_issue, resolve, update_issue,
};

// Who can see an issue repository or a project, as GitHub reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Visibility {
    Public,
    Private,
    // Members of the owning enterprise.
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
#[derive(Debug)]
pub struct Resolved {
    pub repository: Repository,
    pub project: Project,
}

/// An issue on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Issue {
    /// The issue's node id.
    pub id: String,
    /// The issue's web address.
    pub url: String,
}

// An issue a search found, with the node id of the repository holding it.
#[derive(Debug)]
pub struct Found {
    pub issue: Issue,
    pub repository_id: String,
    pub body: String,
}

// The issues a search found; `complete` when they are every issue it
// matched.
#[derive(Debug)]
pub struct Matches {
    pub issues: Vec<Found>,
    pub complete: bool,
}

// An issue's card on a project.
#[derive(Debug)]
pub struct Card {
    pub id: String,
    pub archived: bool,
}

// An issue as GitHub holds it now: its managed title and body, the node
// id of the repository holding it, and its card on one project.
#[derive(Debug)]
pub struct Observed {
    pub repository_id: String,
    pub title: String,
    pub body: String,
    pub card: Option<Card>,
}

#[cfg(target_arch = "wasm32")]
mod linked {
    use omnia_sdk::{Error, bad_gateway, bad_request, not_found};

    use self::generated::emery::github::projection as wit;
    use super::{
        Card, Found, Issue, Matches, NO_CREDENTIAL, Observed, Project, Repository, Resolved,
        Visibility,
    };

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

    // The repository `owner/repo` and project `number` of `organization`.
    pub async fn resolve(
        owner: &str, repo: &str, organization: &str, number: u32,
    ) -> Result<Resolved, Error> {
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

    // Creates an issue titled `title` with `body` in the repository with node id `repository`.
    pub async fn create_issue(repository: &str, title: &str, body: &str) -> Result<Issue, Error> {
        let issue = wit::create_issue(repository.to_owned(), title.to_owned(), body.to_owned())
            .await
            .map_err(|failure| refused("creating an issue", failure))?;
        Ok(Issue {
            id: issue.id,
            url: issue.url,
        })
    }

    // Puts the issue with node id `issue` on the project with node id
    // `project`; returns the project item's id.
    pub async fn ensure_membership(project: &str, issue: &str) -> Result<String, Error> {
        wit::ensure_membership(project.to_owned(), issue.to_owned())
            .await
            .map_err(|failure| refused("adding an issue to the project", failure))
    }

    // The issues of `repository`, `owner/name`, open or closed, whose body
    // holds the word `phrase`.
    pub async fn find_issues(repository: &str, phrase: &str) -> Result<Matches, Error> {
        let matches = wit::find_issues(repository.to_owned(), phrase.to_owned())
            .await
            .map_err(|failure| refused("searching the issues", failure))?;
        Ok(Matches {
            issues: matches
                .issues
                .into_iter()
                .map(|found| Found {
                    issue: Issue {
                        id: found.id,
                        url: found.url,
                    },
                    repository_id: found.repository_id,
                    body: found.body,
                })
                .collect(),
            complete: matches.complete,
        })
    }

    // The card the issue with node id `issue` has on the project with node
    // id `project`, archived or not.
    pub async fn project_item(project: &str, issue: &str) -> Result<Option<Card>, Error> {
        let card = wit::project_item(project.to_owned(), issue.to_owned())
            .await
            .map_err(|failure| refused("reading the issue's project card", failure))?;
        Ok(card.map(Card::from))
    }

    // The issue with node id `issue` as it stands now, with its card on the
    // project with node id `project`.
    pub async fn read_issue(project: &str, issue: &str) -> Result<Observed, Error> {
        let observed = wit::read_issue(project.to_owned(), issue.to_owned())
            .await
            .map_err(|failure| refused("reading the issue", failure))?;
        Ok(Observed {
            repository_id: observed.repository_id,
            title: observed.title,
            body: observed.body,
            card: observed.card.map(Card::from),
        })
    }

    // Sets the title and body of the issue with node id `issue`.
    pub async fn update_issue(issue: &str, title: &str, body: &str) -> Result<Issue, Error> {
        let issue = wit::update_issue(issue.to_owned(), title.to_owned(), body.to_owned())
            .await
            .map_err(|failure| refused("updating an issue", failure))?;
        Ok(Issue {
            id: issue.id,
            url: issue.url,
        })
    }

    impl From<wit::Card> for Card {
        fn from(card: wit::Card) -> Self {
            Self {
                id: card.id,
                archived: card.archived,
            }
        }
    }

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
    fn refused(what: &str, failure: wit::Failure) -> Error {
        match failure {
            wit::Failure::MissingCredential => {
                bad_request!("{what} on GitHub: {NO_CREDENTIAL}")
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
}

// Off `wasm32` the import is not linked: each call has `linked`'s signature
// and is ready at once with a server error.
#[cfg(not(target_arch = "wasm32"))]
mod unlinked {
    use std::future::{Ready, ready};

    use omnia_sdk::{Error, server_error};

    use super::{Card, Issue, Matches, Observed, Resolved};

    pub fn resolve(_: &str, _: &str, _: &str, _: u32) -> Ready<Result<Resolved, Error>> {
        refused()
    }

    pub fn create_issue(_: &str, _: &str, _: &str) -> Ready<Result<Issue, Error>> {
        refused()
    }

    pub fn ensure_membership(_: &str, _: &str) -> Ready<Result<String, Error>> {
        refused()
    }

    pub fn find_issues(_: &str, _: &str) -> Ready<Result<Matches, Error>> {
        refused()
    }

    pub fn project_item(_: &str, _: &str) -> Ready<Result<Option<Card>, Error>> {
        refused()
    }

    pub fn read_issue(_: &str, _: &str) -> Ready<Result<Observed, Error>> {
        refused()
    }

    pub fn update_issue(_: &str, _: &str, _: &str) -> Ready<Result<Issue, Error>> {
        refused()
    }

    fn refused<T>() -> Ready<Result<T, Error>> {
        ready(Err(server_error!("GitHub is reached only from the engine guest")))
    }
}
