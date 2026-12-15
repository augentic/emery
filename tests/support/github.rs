//! A strict scripted GitHub transport behind the production GitHub host.
//!
//! Every run links the real `src/github.rs` host over a [`GithubScript`]:
//! each request must be the next scripted exchange, so a request no test
//! expects fails the test, and a test asserts it used every exchange.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use omnia::futures::future::BoxFuture;
use reqwest::header::HeaderValue;
use serde_json::{Value, json};

#[path = "../../src/github.rs"]
mod host;

pub use host::{Failure, Github, Transport, WasiGithub};

// The credential the scripted host holds, which no request body carries.
const TOKEN: &str = "emery-test-credential";

// The repository and project the scripted destination names. The board
// belongs to the repository's owner, `disposable`.
pub const REPOSITORY: &str = "disposable/sandbox";
pub const PROJECT: u32 = 7;
pub const PROJECT_URL: &str = "https://github.com/orgs/disposable/projects/7";
pub const REPOSITORY_ID: &str = "R_1";
pub const PROJECT_ID: &str = "PVT_1";
pub const ISSUE_ID: &str = "I_12";
pub const ISSUE_URL: &str = "https://github.com/disposable/sandbox/issues/12";
pub const ITEM_ID: &str = "PVTI_12";

// One GraphQL request the script expects, and the answer it gives.
#[derive(Debug, Clone)]
pub struct Exchange {
    pub operation: String,
    pub variables: Value,
    pub status: u16,
    pub response: Value,
}

impl Exchange {
    // A resolve of the scripted destination answering with the repository
    // and project as `resolved` describes them.
    pub fn resolve(resolved: &Resolved) -> Self {
        Self::resolve_at(REPOSITORY, PROJECT, resolved)
    }

    // A resolve of repository `repository` and project `number` of its
    // owner's organization, answering as `resolved` describes them.
    pub fn resolve_at(repository: &str, number: u32, resolved: &Resolved) -> Self {
        let (owner, repo) = repository.split_once('/').expect("an `owner/name` repository");
        Self {
            operation: "Resolve".to_owned(),
            variables: json!({
                "owner": owner, "repo": repo, "org": owner, "number": number,
            }),
            status: 200,
            response: json!({"data": {
                "repository": {
                    "id": resolved.repository_id,
                    "nameWithOwner": resolved.repository_name,
                    "visibility": resolved.repository_visibility,
                },
                "organization": { "login": owner, "projectV2": {
                    "id": resolved.project_id,
                    "number": number,
                    "url": format!("https://github.com/orgs/{owner}/projects/{number}"),
                    "public": resolved.project_public,
                }},
            }}),
        }
    }

    // A create in the scripted repository of an issue titled `title` with
    // `body`, which GitHub answers as issue #12.
    pub fn create(title: &str, body: &str) -> Self {
        Self::create_numbered(title, body, 12)
    }

    // A create GitHub answers as issue `number`.
    pub fn create_numbered(title: &str, body: &str, number: u32) -> Self {
        Self {
            operation: "Create".to_owned(),
            variables: json!({"id": REPOSITORY_ID, "title": title, "body": body}),
            status: 200,
            response: json!({"data": {"createIssue": {
                "issue": {"id": issue_id(number), "url": issue_url(number)},
            }}}),
        }
    }

    // Puts issue #12 on the scripted project.
    pub fn membership() -> Self {
        Self::membership_numbered(12)
    }

    // Puts issue `number` on the scripted project as its item.
    pub fn membership_numbered(number: u32) -> Self {
        Self {
            operation: "Membership".to_owned(),
            variables: json!({"project": PROJECT_ID, "issue": issue_id(number)}),
            status: 200,
            response: json!({"data": {"addProjectV2ItemById": {"item": {"id": item_id(number)}}}}),
        }
    }

    // A search of the scripted repository's issues for the word `phrase`,
    // answering with `found` (number and body each) and whether more
    // matched than one page.
    pub fn find(phrase: &str, found: &[(u32, &str)], more: bool) -> Self {
        let nodes: Vec<Value> = found
            .iter()
            .map(|(number, body)| {
                json!({
                    "id": issue_id(*number),
                    "url": issue_url(*number),
                    "body": body,
                    "repository": {"id": REPOSITORY_ID},
                })
            })
            .collect();
        Self {
            operation: "Find".to_owned(),
            variables: json!({"query": format!("repo:{REPOSITORY} is:issue in:body {phrase}")}),
            status: 200,
            response: json!({"data": {"search": {
                "pageInfo": {"hasNextPage": more},
                "nodes": nodes,
            }}}),
        }
    }

    // A read of issue `number`'s cards, answering with its card on the
    // scripted project, `Some(archived)`, or none.
    pub fn card(number: u32, card: Option<bool>) -> Self {
        let nodes: Vec<Value> = card
            .into_iter()
            .map(|archived| {
                json!({"id": item_id(number), "isArchived": archived, "project": {"id": PROJECT_ID}})
            })
            .collect();
        Self {
            operation: "Card".to_owned(),
            variables: json!({"issue": issue_id(number)}),
            status: 200,
            response: json!({"data": {"node": {"projectItems": {
                "pageInfo": {"hasNextPage": false},
                "nodes": nodes,
            }}}}),
        }
    }

    // A read of issue `number`, in the scripted repository, titled `title`
    // with `body`, answering with its card on the scripted project,
    // `Some(archived)`, or none.
    pub fn issue(number: u32, title: &str, body: &str, card: Option<bool>) -> Self {
        let nodes: Vec<Value> = card
            .into_iter()
            .map(|archived| {
                json!({"id": item_id(number), "isArchived": archived, "project": {"id": PROJECT_ID}})
            })
            .collect();
        Self {
            operation: "Issue".to_owned(),
            variables: json!({"issue": issue_id(number)}),
            status: 200,
            response: json!({"data": {"node": {
                "id": issue_id(number),
                "url": issue_url(number),
                "title": title,
                "body": body,
                "repository": {"id": REPOSITORY_ID},
                "projectItems": {"pageInfo": {"hasNextPage": false}, "nodes": nodes},
            }}}),
        }
    }

    // An update of issue `number` to `title` and `body`, which names no
    // other field.
    pub fn update(number: u32, title: &str, body: &str) -> Self {
        Self {
            operation: "Update".to_owned(),
            variables: json!({"id": issue_id(number), "title": title, "body": body}),
            status: 200,
            response: json!({"data": {"updateIssue": {
                "issue": {"id": issue_id(number), "url": issue_url(number)},
            }}}),
        }
    }

    // The same request answered with `status` and no body.
    #[must_use]
    pub fn answered(mut self, status: u16) -> Self {
        self.status = status;
        self.response = Value::Null;
        self
    }
}

// Issue `number`'s node id, address, and item on the scripted project.
pub fn issue_id(number: u32) -> String {
    format!("I_{number}")
}

pub fn issue_url(number: u32) -> String {
    format!("https://github.com/{REPOSITORY}/issues/{number}")
}

pub fn item_id(number: u32) -> String {
    format!("PVTI_{number}")
}

// The repository and project a scripted resolve reports.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub repository_id: String,
    pub repository_name: String,
    pub repository_visibility: String,
    pub project_id: String,
    pub project_public: bool,
}

impl Default for Resolved {
    // A public issue repository on a private board.
    fn default() -> Self {
        Self {
            repository_id: REPOSITORY_ID.to_owned(),
            repository_name: REPOSITORY.to_owned(),
            repository_visibility: "PUBLIC".to_owned(),
            project_id: PROJECT_ID.to_owned(),
            project_public: false,
        }
    }
}

// The exchanges a run may consume, in order, and the operations it sent.
#[derive(Clone, Default)]
pub struct GithubScript {
    expected: Arc<Mutex<VecDeque<Exchange>>>,
    sent: Arc<Mutex<Vec<String>>>,
}

impl GithubScript {
    pub fn expect(&self, exchanges: impl IntoIterator<Item = Exchange>) {
        self.expected.lock().expect("github script").extend(exchanges);
    }

    // The operation of every request sent so far, in order.
    pub fn sent(&self) -> Vec<String> {
        self.sent.lock().expect("github sent").clone()
    }

    pub fn assert_exhausted(&self) {
        let left = self.expected.lock().expect("github script").clone();
        assert!(left.is_empty(), "unused GitHub exchanges: {left:?}");
    }

    // The production client over this script, holding the test credential.
    pub fn client(&self) -> Github {
        Github::new(self.clone(), Some(TOKEN)).expect("the scripted GitHub client")
    }
}

impl Transport for GithubScript {
    fn send(
        &self, authorization: HeaderValue, request: Value,
    ) -> BoxFuture<'_, Result<(u16, Value), Failure>> {
        assert!(authorization.is_sensitive());
        assert!(!request.to_string().contains(TOKEN), "no request carries the credential");
        let query = request["query"].as_str().expect("a GraphQL query");
        let operation = query.split([' ', '(']).nth(1).expect("a named operation").to_owned();
        self.sent.lock().expect("github sent").push(operation.clone());
        let exchange = self
            .expected
            .lock()
            .expect("github script")
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected GitHub request `{operation}`: {request}"));
        assert_eq!(operation, exchange.operation, "the next scripted GitHub request");
        assert_eq!(request["variables"], exchange.variables, "`{operation}` variables");
        Box::pin(std::future::ready(Ok((exchange.status, exchange.response))))
    }
}
