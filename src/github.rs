//! Native transport and component interface for GitHub issue and project operations.

use std::future::ready;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use omnia::anyhow::Result;
use omnia::futures::future::BoxFuture;
use omnia::wasmtime::component::{Accessor, HasData, Linker, ResourceTable};
use omnia::{Connect, Grants, Host, HostCtx, NoOptions, Provides, StoreCtx};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};

mod bindings {
    #![allow(missing_docs, reason = "generated bindings include undocumented enum helpers")]

    omnia::wasmtime::component::bindgen!({
        path: "wit/github",
        world: "imports",
        wasmtime_crate: ::omnia::wasmtime,
    });
}

pub use self::bindings::emery::github::projection::Failure;
use self::bindings::emery::github::projection::{
    self, Card, Destination, Found, HostWithStore, Issue, Matches, Observed, Project, Repository,
    Visibility,
};

const RESOLVE: &str = "\
    query Resolve($owner: String!, $repo: String!, $org: String!, $number: Int!) {
      repository(owner: $owner, name: $repo) { id nameWithOwner visibility }
      organization(login: $org) { login projectV2(number: $number) { id url public number } }
    }";
const CREATE: &str = "\
    mutation Create($id: ID!, $title: String!, $body: String!) {
      createIssue(input: {repositoryId: $id, title: $title, body: $body}) { issue { id url } }
    }";
// GitHub answers with the existing item when the issue is already on the project.
const MEMBERSHIP: &str = "\
    mutation Membership($project: ID!, $issue: ID!) {
      addProjectV2ItemById(input: {projectId: $project, contentId: $issue}) { item { id } }
    }";
// Closed issues match too: the query names no state.
const FIND: &str = "\
    query Find($query: String!) {
      search(query: $query, type: ISSUE, first: 100) {
        pageInfo { hasNextPage }
        nodes { ... on Issue { id url body repository { id } } }
      }
    }";
const CARD: &str = "\
    query Card($issue: ID!) {
      node(id: $issue) {
        ... on Issue {
          projectItems(first: 100, includeArchived: true) {
            pageInfo { hasNextPage }
            nodes { id isArchived project { id } }
          }
        }
      }
    }";
const ISSUE: &str = "\
    query Issue($issue: ID!) {
      node(id: $issue) {
        ... on Issue {
          id url title body repository { id }
          projectItems(first: 100, includeArchived: true) {
            pageInfo { hasNextPage }
            nodes { id isArchived project { id } }
          }
        }
      }
    }";
// Only the title and body: no label, assignee, state, or other field.
const UPDATE: &str = "\
    mutation Update($id: ID!, $title: String!, $body: String!) {
      updateIssue(input: {id: $id, title: $title, body: $body}) { issue { id url } }
    }";

/// The native host for the GitHub projection WIT package.
pub struct WasiGithub;

impl HasData for WasiGithub {
    type Data<'a> = &'a mut Github;
}

impl HostCtx for WasiGithub {
    type Borrow<'a> = &'a mut Github;

    fn view<'a>(
        client: Self::Borrow<'a>, _: &'a mut ResourceTable, _: &'a Arc<Grants>,
    ) -> Self::Data<'a> {
        client
    }
}

impl<B: Provides<Self>> Host<B> for WasiGithub {
    fn packages() -> &'static [&'static str] {
        &["emery:github"]
    }

    fn add_to_linker(linker: &mut Linker<StoreCtx<B>>) -> Result<()> {
        Ok(projection::add_to_linker::<_, Self>(linker, StoreCtx::view::<Self>)?)
    }
}

impl projection::Host for &mut Github {}

impl<B: Send + 'static> HostWithStore<StoreCtx<B>> for WasiGithub {
    async fn resolve(
        accessor: &Accessor<StoreCtx<B>, Self>, owner: String, repo: String, org: String,
        number: u32,
    ) -> ResultValue<Destination> {
        let github = accessor.with(|mut access| access.get().clone());
        github.resolve(&owner, &repo, &org, number).await
    }

    async fn create_issue(
        accessor: &Accessor<StoreCtx<B>, Self>, repository: String, title: String, body: String,
    ) -> ResultValue<Issue> {
        let github = accessor.with(|mut access| access.get().clone());
        github.create(&repository, &title, &body).await
    }

    async fn ensure_membership(
        accessor: &Accessor<StoreCtx<B>, Self>, project: String, issue: String,
    ) -> ResultValue<String> {
        let github = accessor.with(|mut access| access.get().clone());
        github.membership(&project, &issue).await
    }

    async fn find_issues(
        accessor: &Accessor<StoreCtx<B>, Self>, repository: String, phrase: String,
    ) -> ResultValue<Matches> {
        let github = accessor.with(|mut access| access.get().clone());
        github.find(&repository, &phrase).await
    }

    async fn project_item(
        accessor: &Accessor<StoreCtx<B>, Self>, project: String, issue: String,
    ) -> ResultValue<Option<Card>> {
        let github = accessor.with(|mut access| access.get().clone());
        github.card(&project, &issue).await
    }

    async fn read_issue(
        accessor: &Accessor<StoreCtx<B>, Self>, project: String, issue: String,
    ) -> ResultValue<Observed> {
        let github = accessor.with(|mut access| access.get().clone());
        github.read_issue(&project, &issue).await
    }

    async fn update_issue(
        accessor: &Accessor<StoreCtx<B>, Self>, issue: String, title: String, body: String,
    ) -> ResultValue<Issue> {
        let github = accessor.with(|mut access| access.get().clone());
        github.update(&issue, &title, &body).await
    }
}

type ResultValue<T> = std::result::Result<T, Failure>;

/// Sends one GitHub API request and returns its HTTP status and JSON document.
pub trait Transport: Send + Sync {
    /// Sends the request without retrying on error.
    fn send(
        &self, authorization: HeaderValue, request: Value,
    ) -> BoxFuture<'_, ResultValue<(u16, Value)>>;
}

/// A GitHub client that accepts credentials only through native construction.
///
/// The runtime connects it with the token in [`Github::TOKEN_VAR`], read by
/// the host alone; no guest's environment holds it. Without one, every
/// operation it serves fails with [`Failure::MissingCredential`].
#[derive(Clone)]
pub struct Github {
    credential: Credential,
    transport: Arc<dyn Transport>,
}

impl Connect for Github {
    type ConnectOptions = NoOptions;

    fn connect_with(_: NoOptions) -> impl Future<Output = Result<Self>> {
        ready(Ok(Self::from_env(Https::default())))
    }
}

// What the client sends GitHub as its credential.
#[derive(Clone)]
enum Credential {
    Missing,
    // A token that is no header value, so no request can carry it.
    Malformed,
    Bearer(HeaderValue),
}

impl Credential {
    // `token` as a bearer credential, or `None` when it is no header value.
    fn bearer(token: &str) -> Option<Self> {
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
        authorization.set_sensitive(true);
        Some(Self::Bearer(authorization))
    }

    fn authorization(&self) -> ResultValue<HeaderValue> {
        match self {
            Self::Missing => Err(Failure::MissingCredential),
            Self::Malformed => Err(Failure::Unauthenticated),
            Self::Bearer(authorization) => Ok(authorization.clone()),
        }
    }
}

impl Github {
    /// The host environment variable the runtime reads the GitHub token from.
    ///
    /// It is not an `EMERY_*` name, since the runtime passes those to the
    /// engine guest.
    pub const TOKEN_VAR: &str = "GITHUB_TOKEN";

    /// Constructs the client with the given native transport and optional token.
    ///
    /// # Errors
    ///
    /// Returns an error if a supplied token is empty or not a valid header value.
    pub fn new(transport: impl Transport + 'static, token: Option<&str>) -> Result<Self> {
        let credential = match token.map(str::trim) {
            None => Credential::Missing,
            Some("") => omnia::anyhow::bail!("empty GitHub credential"),
            Some(token) => Credential::bearer(token)
                .ok_or_else(|| omnia::anyhow::anyhow!("invalid GitHub credential"))?,
        };
        Ok(Self {
            credential,
            transport: Arc::new(transport),
        })
    }

    /// Constructs the client with the given native transport and the token in [`Github::TOKEN_VAR`], if set.
    ///
    /// An unset or blank variable leaves the client without a credential, so
    /// every operation fails with [`Failure::MissingCredential`]. A token that
    /// is not a valid header value fails every operation with
    /// [`Failure::Unauthenticated`] instead. Neither stops the runtime, so a
    /// command that never calls GitHub is unaffected.
    pub fn from_env(transport: impl Transport + 'static) -> Self {
        let token = std::env::var(Self::TOKEN_VAR).ok();
        let credential = match token.as_deref().map(str::trim) {
            None | Some("") => Credential::Missing,
            Some(token) => Credential::bearer(token).unwrap_or(Credential::Malformed),
        };
        Self {
            credential,
            transport: Arc::new(transport),
        }
    }

    /// Constructs a client using only the fixed GitHub.com API endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error if a supplied token is invalid.
    pub fn https(token: Option<&str>) -> Result<Self> {
        Self::new(Https::default(), token)
    }

    async fn resolve(
        &self, owner: &str, repo: &str, org: &str, number: u32,
    ) -> ResultValue<Destination> {
        if owner.is_empty()
            || repo.is_empty()
            || org.is_empty()
            || !(1..=i32::MAX.unsigned_abs()).contains(&number)
        {
            return Err(Failure::InvalidRequest);
        }
        let resolved: Resolved = self
            .query(RESOLVE, json!({"owner": owner, "repo": repo, "org": org, "number": number}))
            .await?;
        let repository = resolved.repository.ok_or(Failure::NotFound)?;
        let organization = resolved.organization.ok_or(Failure::NotFound)?;
        let project = organization.project_v2.ok_or(Failure::NotFound)?;
        Ok(Destination {
            repository: Repository {
                id: repository.id,
                name: repository.name_with_owner,
                visibility: repository.visibility.into(),
            },
            project: Project {
                id: project.id,
                organization: organization.login,
                number: project.number,
                url: project.url,
                visibility: if project.public { Visibility::Public } else { Visibility::Private },
            },
        })
    }

    async fn create(&self, repository: &str, title: &str, body: &str) -> ResultValue<Issue> {
        let created: Created =
            self.query(CREATE, json!({"id": repository, "title": title, "body": body})).await?;
        let issue = created.create_issue.issue;
        Ok(Issue {
            id: issue.id,
            url: issue.url,
        })
    }

    async fn membership(&self, project: &str, issue: &str) -> ResultValue<String> {
        let added: Added =
            self.query(MEMBERSHIP, json!({"project": project, "issue": issue})).await?;
        Ok(added.add_project_v2_item_by_id.item.id)
    }

    // `phrase` is one word of letters and digits, so it cannot widen the
    // search beyond the repository.
    async fn find(&self, repository: &str, phrase: &str) -> ResultValue<Matches> {
        let is_part = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        };
        let well_formed =
            repository.split_once('/').is_some_and(|(owner, name)| is_part(owner) && is_part(name));
        if !well_formed
            || phrase.is_empty()
            || !phrase.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            return Err(Failure::InvalidRequest);
        }
        let query = format!("repo:{repository} is:issue in:body {phrase}");
        let searched: Searched = self.query(FIND, json!({"query": query})).await?;
        let search = searched.search;
        Ok(Matches {
            issues: search
                .nodes
                .into_iter()
                .map(|issue| Found {
                    id: issue.id,
                    url: issue.url,
                    repository_id: issue.repository.id,
                    body: issue.body,
                })
                .collect(),
            complete: !search.page_info.has_next_page,
        })
    }

    async fn card(&self, project: &str, issue: &str) -> ResultValue<Option<Card>> {
        let read: CardRead = self.query(CARD, json!({"issue": issue})).await?;
        read.node.ok_or(Failure::NotFound)?.project_items.card(project)
    }

    async fn read_issue(&self, project: &str, issue: &str) -> ResultValue<Observed> {
        let read: IssueRead = self.query(ISSUE, json!({"issue": issue})).await?;
        let issue = read.node.ok_or(Failure::NotFound)?;
        Ok(Observed {
            card: issue.project_items.card(project)?,
            id: issue.id,
            url: issue.url,
            repository_id: issue.repository.id,
            title: issue.title,
            body: issue.body,
        })
    }

    async fn update(&self, issue: &str, title: &str, body: &str) -> ResultValue<Issue> {
        let updated: Updated =
            self.query(UPDATE, json!({"id": issue, "title": title, "body": body})).await?;
        let issue = updated.update_issue.issue;
        Ok(Issue {
            id: issue.id,
            url: issue.url,
        })
    }

    async fn query<T: serde::de::DeserializeOwned>(
        &self, query: &str, variables: Value,
    ) -> ResultValue<T> {
        let authorization = self.credential.authorization()?;
        let (status, response) = self
            .transport
            .send(authorization, json!({"query": query, "variables": variables}))
            .await?;
        match status {
            401 => return Err(Failure::Unauthenticated),
            403 => return Err(Failure::Denied),
            404 => return Err(Failure::NotFound),
            429 | 500..=599 => return Err(Failure::Unavailable),
            200 => (),
            _ => return Err(Failure::UnexpectedResponse),
        }
        let response: Envelope =
            serde_json::from_value(response).map_err(|_decode| Failure::UnexpectedResponse)?;
        if let Some(error) = response.errors.first() {
            return Err(match error.kind.as_deref() {
                Some("FORBIDDEN" | "INSUFFICIENT_SCOPES") => Failure::Denied,
                Some("NOT_FOUND") => Failure::NotFound,
                Some("RATE_LIMITED") => Failure::Unavailable,
                // a validation refusal: a mutation it answers made no change
                Some("UNPROCESSABLE") => Failure::InvalidRequest,
                _ => Failure::UnexpectedResponse,
            });
        }
        serde_json::from_value(response.data).map_err(|_decode| Failure::UnexpectedResponse)
    }
}

#[derive(Default)]
struct Https(OnceLock<reqwest::Result<reqwest::Client>>);

impl Transport for Https {
    fn send(
        &self, authorization: HeaderValue, request: Value,
    ) -> BoxFuture<'_, ResultValue<(u16, Value)>> {
        Box::pin(async move {
            let client = self
                .0
                .get_or_init(|| {
                    reqwest::Client::builder()
                        .user_agent("emery-github")
                        .no_proxy()
                        .redirect(reqwest::redirect::Policy::none())
                        .retry(reqwest::retry::never())
                        .timeout(Duration::from_secs(30))
                        .build()
                })
                .as_ref()
                .map_err(|_client| Failure::Unavailable)?;
            let response = client
                .post("https://api.github.com/graphql")
                .header(AUTHORIZATION, authorization)
                .json(&request)
                .send()
                .await
                .map_err(|_request| Failure::Unavailable)?;
            let status = response.status().as_u16();
            if status == 403
                && (response.headers().contains_key(reqwest::header::RETRY_AFTER)
                    || response
                        .headers()
                        .get("x-ratelimit-remaining")
                        .is_some_and(|remaining| remaining == "0"))
            {
                return Err(Failure::Unavailable);
            }
            let body = if status == 200 {
                response.json().await.map_err(|_decode| Failure::UnexpectedResponse)?
            } else {
                Value::Null
            };
            Ok((status, body))
        })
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
struct Resolved {
    repository: Option<ResolvedRepository>,
    organization: Option<Organization>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolvedRepository {
    id: String,
    name_with_owner: String,
    visibility: RepositoryVisibility,
}

#[derive(Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum RepositoryVisibility {
    Private,
    Public,
    Internal,
}

impl From<RepositoryVisibility> for Visibility {
    fn from(visibility: RepositoryVisibility) -> Self {
        match visibility {
            RepositoryVisibility::Private => Self::Private,
            RepositoryVisibility::Public => Self::Public,
            RepositoryVisibility::Internal => Self::Internal,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Organization {
    login: String,
    project_v2: Option<ResolvedProject>,
}

#[derive(Deserialize)]
struct ResolvedProject {
    id: String,
    url: String,
    public: bool,
    number: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Created {
    create_issue: IssuePayload,
}

#[derive(Deserialize)]
struct IssuePayload {
    issue: CreatedIssue,
}

#[derive(Deserialize)]
struct CreatedIssue {
    id: String,
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Added {
    add_project_v2_item_by_id: ItemPayload,
}

#[derive(Deserialize)]
struct ItemPayload {
    item: ProjectItem,
}

#[derive(Deserialize)]
struct ProjectItem {
    id: String,
}

#[derive(Deserialize)]
struct Searched {
    search: Search,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Search {
    page_info: PageInfo,
    nodes: Vec<SearchedIssue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
}

#[derive(Deserialize)]
struct SearchedIssue {
    id: String,
    url: String,
    body: String,
    repository: NodeId,
}

#[derive(Deserialize)]
struct NodeId {
    id: String,
}

#[derive(Deserialize)]
struct CardRead {
    node: Option<CardIssue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardIssue {
    project_items: CardItems,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardItems {
    page_info: PageInfo,
    nodes: Vec<CardItem>,
}

impl CardItems {
    // The card on the project with node id `project`, archived or not.
    fn card(self, project: &str) -> ResultValue<Option<Card>> {
        match self.nodes.into_iter().find(|item| item.project.id == project) {
            Some(card) => Ok(Some(Card {
                id: card.id,
                archived: card.is_archived,
            })),
            // a card past the first page may still exist
            None if self.page_info.has_next_page => Err(Failure::UnexpectedResponse),
            None => Ok(None),
        }
    }
}

#[derive(Deserialize)]
struct IssueRead {
    node: Option<ReadIssue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadIssue {
    id: String,
    url: String,
    title: String,
    body: String,
    repository: NodeId,
    project_items: CardItems,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Updated {
    update_issue: IssuePayload,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CardItem {
    id: String,
    is_archived: bool,
    project: NodeId,
}
