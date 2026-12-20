//! The native GitHub client: its credential, its transport and the `GraphQL` it sends.

use std::sync::Arc;
use std::time::Duration;

use emery_change_host::store::{Destination, Event, Failure, Visibility};
use omnia::futures::future::BoxFuture;
use reqwest::header::AUTHORIZATION;
pub use reqwest::header::HeaderValue;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::history::{Edit, Happened, Issue, State};

// One issue's fields. `$edits` and `$events` bound how much history a
// query reads: a write's check reads a window, a listing only the newest.
const CHANGE: &str = "\
    fragment Change on Issue {
      number title state body includesCreatedEdit id
      userContentEdits(first: $edits) {
        totalCount nodes { id diff editedAt deletedAt editor { login } }
      }
      timelineItems(last: $events, itemTypes: [CLOSED_EVENT, REOPENED_EVENT, RENAMED_TITLE_EVENT]) {
        totalCount
        nodes {
          __typename
          ... on ClosedEvent { id createdAt actor { login } }
          ... on ReopenedEvent { id createdAt actor { login } }
          ... on RenamedTitleEvent { id createdAt actor { login } }
        }
      }
    }";

const RESOLVE: &str = "\
    query Resolve($owner: String!, $name: String!) {
      repository(owner: $owner, name: $name) {
        id nameWithOwner visibility
        issues(first: 1, orderBy: {field: CREATED_AT, direction: DESC}) { nodes { number } }
      }
    }";

const ISSUE: &str = "\
    query Issue($owner: String!, $name: String!, $number: Int!, $edits: Int!, $events: Int!) {
      repository(owner: $owner, name: $name) {
        id nameWithOwner visibility
        issue(number: $number) { ...Change }
      }
    }";

// Issues in number order, open on GitHub, a page at a time.
const ISSUES: &str = "\
    query Issues($owner: String!, $name: String!, $after: String, $edits: Int!, $events: Int!) {
      repository(owner: $owner, name: $name) {
        issues(first: 50, after: $after, states: [OPEN], orderBy: {field: CREATED_AT, direction: ASC}) {
          pageInfo { hasNextPage endCursor }
          nodes { ...Change }
        }
      }
    }";

// The newest issues first, whatever their state, each with its oldest
// history entry, which holds the body it was created with once edited.
const RECENT: &str = "\
    query Recent($owner: String!, $name: String!, $after: String) {
      repository(owner: $owner, name: $name) {
        issues(first: 50, after: $after, orderBy: {field: CREATED_AT, direction: DESC}) {
          pageInfo { hasNextPage endCursor }
          nodes { number body includesCreatedEdit userContentEdits(last: 1) { nodes { diff deletedAt } } }
        }
      }
    }";

const CREATE: &str = "\
    mutation Create($repository: ID!, $title: String!, $body: String!) {
      createIssue(input: {repositoryId: $repository, title: $title, body: $body}) { issue { number } }
    }";

// A null `$state` leaves the issue open or closed as it stands.
const UPDATE: &str = "\
    mutation Update($issue: ID!, $title: String!, $body: String!, $state: IssueState) {
      updateIssue(input: {id: $issue, title: $title, body: $body, state: $state}) { issue { number } }
    }";

// How much of an issue's history a write's check reads.
const WINDOW: u32 = 20;

/// Sends one GitHub `GraphQL` request and returns its HTTP status and JSON document.
///
/// An error means the reply was lost: the request may or may not have
/// reached GitHub.
pub trait Transport: Send + Sync {
    /// Sends the request once, without retrying.
    fn send(
        &self, authorization: HeaderValue, request: Value,
    ) -> BoxFuture<'_, Result<(u16, Value), Failure>>;
}

/// A GitHub client that takes its credential only through native construction.
///
/// The runtime reads the token from [`Github::TOKEN_VAR`] in its own
/// environment, which no guest holds. Without a usable token, every request
/// fails with [`Failure::Denied`].
#[derive(Clone)]
pub struct Github {
    credential: Option<HeaderValue>,
    transport: Arc<dyn Transport>,
}

// Why a request failed: refused, so GitHub changed nothing, or lost, so a
// mutation may have landed.
pub enum Fault {
    Refused(Failure),
    Lost,
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Refused(failure) => failure,
            Fault::Lost => Self::Unavailable,
        }
    }
}

impl Github {
    /// The host environment variable the runtime reads the GitHub token from.
    ///
    /// It is no `EMERY_*` name, since the runtime passes those to the engine
    /// guest.
    pub const TOKEN_VAR: &str = "GITHUB_TOKEN";

    /// Constructs the client over `transport` with `token`, if any.
    ///
    /// A missing, blank or malformed token leaves the client without a
    /// credential, so every request fails with [`Failure::Denied`].
    pub fn new(transport: impl Transport + 'static, token: Option<&str>) -> Self {
        let credential = token.map(str::trim).filter(|token| !token.is_empty()).and_then(|token| {
            let mut header = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
            header.set_sensitive(true);
            Some(header)
        });
        Self {
            credential,
            transport: Arc::new(transport),
        }
    }

    /// Constructs the client over `transport` with the token in [`Github::TOKEN_VAR`], if set.
    pub fn from_env(transport: impl Transport + 'static) -> Self {
        Self::new(transport, std::env::var(Self::TOKEN_VAR).ok().as_deref())
    }

    async fn query<T: DeserializeOwned>(&self, query: &str, variables: Value) -> Result<T, Fault> {
        let authorization = self.credential.clone().ok_or(Fault::Refused(Failure::Denied))?;
        let (status, response) = self
            .transport
            .send(authorization, json!({"query": query, "variables": variables}))
            .await
            .map_err(|_lost| Fault::Lost)?;
        let refused = |failure| Err(Fault::Refused(failure));
        match status {
            200 => (),
            401 | 403 => return refused(Failure::Denied),
            404 => return refused(Failure::NotFound),
            // a rate limit refuses before GitHub acts
            429 => return refused(Failure::Unavailable),
            _ => return Err(Fault::Lost),
        }
        let response: Envelope = serde_json::from_value(response).map_err(|_decode| Fault::Lost)?;
        if let Some(error) = response.errors.first() {
            return match error.kind.as_deref() {
                Some("FORBIDDEN" | "INSUFFICIENT_SCOPES") => refused(Failure::Denied),
                Some("NOT_FOUND") => refused(Failure::NotFound),
                Some("RATE_LIMITED") => refused(Failure::Unavailable),
                Some("UNPROCESSABLE") => {
                    refused(Failure::Invalid("GitHub refused the write".into()))
                }
                _ => Err(Fault::Lost),
            };
        }
        serde_json::from_value(response.data).map_err(|_decode| Fault::Lost)
    }

    // The repository `owner/name` names, as GitHub resolves it now.
    pub(crate) async fn resolve(&self, owner: &str, name: &str) -> Result<Resolved, Failure> {
        let read: Read<ResolvedRepository> =
            self.query(RESOLVE, json!({"owner": owner, "name": name})).await?;
        let repository = read.repository.ok_or(Failure::Denied)?;
        Ok(Resolved {
            latest: repository.issues.nodes.first().map_or(0, |issue| issue.number),
            repository: repository.place,
        })
    }

    // Issue `number` with a window of its history, beside its repository.
    pub(crate) async fn issue(
        &self, owner: &str, name: &str, number: u64,
    ) -> Result<(Repository, Option<Issue>), Failure> {
        let variables = json!({
            "owner": owner, "name": name, "number": number, "edits": WINDOW, "events": WINDOW,
        });
        let read: Read<IssueRepository> = match self.query(&with_change(ISSUE), variables).await {
            Err(Fault::Refused(Failure::NotFound)) => return self.missing(owner, name).await,
            read => read?,
        };
        let repository = read.repository.ok_or(Failure::Denied)?;
        Ok((repository.place, repository.issue.map(Issue::from)))
    }

    // GitHub answers `NOT_FOUND` for a number that is no issue, so the
    // repository is read again on its own.
    async fn missing(
        &self, owner: &str, name: &str,
    ) -> Result<(Repository, Option<Issue>), Failure> {
        Ok((self.resolve(owner, name).await?.repository, None))
    }

    // One page of issues open on GitHub after `after`, each with its newest edit and event.
    pub(crate) async fn issues(
        &self, owner: &str, name: &str, after: Option<&str>,
    ) -> Result<Listed<Issue>, Failure> {
        let variables =
            json!({"owner": owner, "name": name, "after": after, "edits": 1, "events": 1});
        let read: Read<IssuesRepository<RawIssue>> =
            self.query(&with_change(ISSUES), variables).await?;
        let issues = read.repository.ok_or(Failure::Denied)?.issues;
        Ok(Listed {
            next: issues.page_info.next(),
            nodes: issues.nodes.into_iter().map(Issue::from).collect(),
        })
    }

    // One page of the newest issues, whatever their state, after `after`.
    pub(crate) async fn recent(
        &self, owner: &str, name: &str, after: Option<&str>,
    ) -> Result<Listed<Recent>, Failure> {
        let variables = json!({"owner": owner, "name": name, "after": after});
        let read: Read<IssuesRepository<RawRecent>> = self.query(RECENT, variables).await?;
        let issues = read.repository.ok_or(Failure::Denied)?.issues;
        Ok(Listed {
            next: issues.page_info.next(),
            nodes: issues.nodes.into_iter().map(Recent::from).collect(),
        })
    }

    // Creates an issue, answering its number.
    pub(crate) async fn create(
        &self, repository: &str, title: &str, body: &str,
    ) -> Result<u64, Fault> {
        let variables = json!({"repository": repository, "title": title, "body": body});
        let created: Created = self.query(CREATE, variables).await?;
        Ok(created.create_issue.issue.number)
    }

    // Replaces an issue's title and body, closing it when `close` holds.
    pub(crate) async fn update(
        &self, issue: &str, title: &str, body: &str, close: bool,
    ) -> Result<(), Fault> {
        let state = close.then_some("CLOSED");
        let variables = json!({"issue": issue, "title": title, "body": body, "state": state});
        let _updated: Updated = self.query(UPDATE, variables).await?;
        Ok(())
    }
}

fn with_change(query: &str) -> String {
    format!("{query}\n{CHANGE}")
}

/// The [`Transport`] the runtime sends GitHub requests through, to the fixed GitHub.com API endpoint.
///
/// It follows no redirect or proxy, never retries, and gives up on a request
/// after 30 seconds.
pub struct Https;

impl Transport for Https {
    fn send(
        &self, authorization: HeaderValue, request: Value,
    ) -> BoxFuture<'_, Result<(u16, Value), Failure>> {
        Box::pin(async move {
            let client = reqwest::Client::builder()
                .user_agent("emery-change-github")
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .timeout(Duration::from_secs(30))
                .build()
                .map_err(|_client| Failure::Unavailable)?;
            let response = client
                .post("https://api.github.com/graphql")
                .header(AUTHORIZATION, authorization)
                .json(&request)
                .send()
                .await
                .map_err(|_request| Failure::Unavailable)?;
            let status = response.status().as_u16();
            // a secondary rate limit answers 403, and GitHub acted on nothing
            if status == 403
                && (response.headers().contains_key(reqwest::header::RETRY_AFTER)
                    || response
                        .headers()
                        .get("x-ratelimit-remaining")
                        .is_some_and(|remaining| remaining == "0"))
            {
                return Ok((429, Value::Null));
            }
            let body = if status == 200 {
                response.json().await.map_err(|_decode| Failure::Unavailable)?
            } else {
                Value::Null
            };
            Ok((status, body))
        })
    }
}

// A repository as GitHub names it now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    pub id: String,
    pub name_with_owner: String,
    visibility: RepositoryVisibility,
}

impl Repository {
    pub fn destination(&self) -> Destination {
        let (visibility, word) = match self.visibility {
            RepositoryVisibility::Public => (Visibility::Public, "public"),
            RepositoryVisibility::Internal => (Visibility::Internal, "internal"),
            RepositoryVisibility::Private => (Visibility::Private, "private"),
        };
        Destination {
            confirmation: format!("{}:{word}:{}", self.name_with_owner, self.id),
            name: self.name_with_owner.clone(),
            visibility,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum RepositoryVisibility {
    Public,
    Internal,
    Private,
}

pub struct Resolved {
    pub repository: Repository,
    // the newest issue's number, or zero for none
    pub latest: u64,
}

pub struct Listed<T> {
    pub nodes: Vec<T>,
    // the cursor of the next page, if any
    pub next: Option<String>,
}

// An issue and the body it was created with: `None` when its history
// no longer holds that text.
pub struct Recent {
    pub number: u64,
    pub created: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRecent {
    number: u64,
    body: String,
    includes_created_edit: bool,
    user_content_edits: Nodes<RawCreated>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCreated {
    diff: Option<String>,
    deleted_at: Option<String>,
}

impl From<RawRecent> for Recent {
    fn from(raw: RawRecent) -> Self {
        // an issue never edited holds its created body; once edited, the
        // oldest history entry does
        let created = if raw.includes_created_edit {
            raw.user_content_edits
                .nodes
                .into_iter()
                .next()
                .and_then(|oldest| oldest.diff.filter(|_| oldest.deleted_at.is_none()))
        } else {
            Some(raw.body)
        };
        Self {
            number: raw.number,
            created,
        }
    }
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    data: Value,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

// Only the type is kept: a raw message, like partial data, may carry request content.
#[derive(Deserialize)]
struct GraphqlError {
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Read<T> {
    repository: Option<T>,
}

#[derive(Deserialize)]
struct ResolvedRepository {
    #[serde(flatten)]
    place: Repository,
    issues: Nodes<Numbered>,
}

#[derive(Deserialize)]
struct Numbered {
    number: u64,
}

#[derive(Deserialize)]
struct IssueRepository {
    #[serde(flatten)]
    place: Repository,
    issue: Option<RawIssue>,
}

#[derive(Deserialize)]
struct IssuesRepository<T> {
    issues: Page<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    page_info: PageInfo,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

impl PageInfo {
    fn next(self) -> Option<String> {
        self.end_cursor.filter(|_| self.has_next_page)
    }
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Counted<T> {
    total_count: u32,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIssue {
    id: String,
    number: u64,
    title: String,
    state: RawState,
    body: String,
    includes_created_edit: bool,
    user_content_edits: Counted<RawEdit>,
    timeline_items: Counted<RawEvent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum RawState {
    Open,
    Closed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEdit {
    id: String,
    diff: Option<String>,
    edited_at: String,
    deleted_at: Option<String>,
    editor: Option<Login>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEvent {
    #[serde(rename = "__typename")]
    kind: String,
    id: String,
    created_at: String,
    actor: Option<Login>,
}

#[derive(Deserialize)]
struct Login {
    login: String,
}

// GitHub's name for a login it no longer knows.
fn login(login: Option<Login>) -> String {
    login.map_or_else(|| "ghost".to_owned(), |login| login.login)
}

impl From<RawIssue> for Issue {
    fn from(raw: RawIssue) -> Self {
        Self {
            id: raw.id,
            number: raw.number,
            title: raw.title,
            state: match raw.state {
                RawState::Open => State::Open,
                RawState::Closed => State::Closed,
            },
            body: raw.body,
            created_edit: raw.includes_created_edit,
            edits_total: raw.user_content_edits.total_count,
            edits: raw
                .user_content_edits
                .nodes
                .into_iter()
                .map(|edit| Edit {
                    text: edit.diff.filter(|_| edit.deleted_at.is_none()),
                    id: edit.id,
                    at: edit.edited_at,
                    editor: login(edit.editor),
                })
                .collect(),
            events_total: raw.timeline_items.total_count,
            events: raw
                .timeline_items
                .nodes
                .into_iter()
                .map(|event| Happened {
                    event: match event.kind.as_str() {
                        "ClosedEvent" => Event::Closed,
                        "ReopenedEvent" => Event::Reopened,
                        _ => Event::Renamed,
                    },
                    id: event.id,
                    at: event.created_at,
                    actor: login(event.actor),
                })
                .collect(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Created {
    create_issue: Payload,
}

#[derive(Deserialize)]
struct Payload {
    issue: Numbered,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Updated {
    #[expect(dead_code, reason = "only that GitHub answered with an issue matters")]
    update_issue: Payload,
}
