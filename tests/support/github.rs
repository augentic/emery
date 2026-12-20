//! A strict scripted GitHub behind the production GitHub change store.
//!
//! Each request must be the next scripted exchange, named by its `GraphQL`
//! operation, so a request no test expects fails the test, and a test
//! asserts it used every exchange. An exchange answers from a small model of
//! one repository's issues, their edit histories and timelines, which a
//! scripted exchange can change first, as another person's edit landing
//! between Emery's read and its write does.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use emery_change_github::{Github, HeaderValue, Transport};
use emery_change_host::store::Failure;
use omnia::futures::future::BoxFuture;
use serde_json::{Value, json};

// The credential the scripted client holds, which no request body carries.
const TOKEN: &str = "emery-test-credential";
// Issues a listing answers per page, fewer than GitHub's, so a test pages.
const PAGE: usize = 2;

pub const REPOSITORY: &str = "disposable/sandbox";
pub const REPOSITORY_ID: &str = "R_1";

// How an exchange ends once the model has served it.
pub enum Outcome {
    // GitHub acts and answers
    Serve,
    // GitHub acts, and the reply is lost
    Lost,
    // the request never reaches GitHub, and the reply is lost
    Unsent,
    // GitHub answers this HTTP status and acts on nothing
    Status(u16),
}

type Before = Box<dyn FnOnce(&mut Model, &Value) + Send>;

pub struct Exchange {
    operation: &'static str,
    before: Option<Before>,
    outcome: Outcome,
}

impl Exchange {
    pub fn new(operation: &'static str) -> Self {
        Self {
            operation,
            before: None,
            outcome: Outcome::Serve,
        }
    }

    // The model changes first, given the request's variables.
    pub fn after(mut self, before: impl FnOnce(&mut Model, &Value) + Send + 'static) -> Self {
        self.before = Some(Box::new(before));
        self
    }

    pub fn ending(mut self, outcome: Outcome) -> Self {
        self.outcome = outcome;
        self
    }
}

// One repository's issues, as GitHub would hold them.
pub struct Model {
    pub name: String,
    // GitHub's stable ID of the repository, which a replacement changes
    pub id: &'static str,
    pub visibility: &'static str,
    pub issues: BTreeMap<u64, Issue>,
    // whether the clock stands still, so events share one second
    pub held: bool,
    clock: u32,
    ids: u32,
}

pub struct Issue {
    id: String,
    pub title: String,
    pub body: String,
    pub open: bool,
    // whether the history holds the created body, oldest first
    created: bool,
    pub edits: Vec<Edit>,
    events: Vec<Event>,
}

pub struct Edit {
    id: String,
    pub text: Option<String>,
    pub at: String,
    editor: String,
}

struct Event {
    kind: &'static str,
    id: String,
    at: String,
    actor: String,
}

impl Model {
    fn tick(&mut self) -> (String, String) {
        if !self.held {
            self.clock += 1;
        }
        self.ids += 1;
        let at = format!("2026-12-20T00:{:02}:{:02}Z", self.clock / 60, self.clock % 60);
        (format!("N_{}", self.ids), at)
    }

    // Files an issue no change keeps, as a person would.
    pub fn file(&mut self, title: &str, body: &str) -> u64 {
        let number = self.issues.keys().last().map_or(1, |last| last + 1);
        let (id, _) = self.tick();
        self.issues.insert(
            number,
            Issue {
                id: format!("I_{number}_{id}"),
                title: title.to_owned(),
                body: body.to_owned(),
                open: true,
                created: false,
                edits: Vec::new(),
                events: Vec::new(),
            },
        );
        number
    }

    // `login` replaces issue `number`'s body with `body`; the same body
    // records no edit, as on GitHub.
    pub fn edit(&mut self, number: u64, login: &str, body: &str) {
        let (id, at) = self.tick();
        let issue = self.issues.get_mut(&number).expect("a filed issue");
        if issue.body == body {
            return;
        }
        if issue.edits.is_empty() {
            issue.created = true;
            issue.edits.push(Edit {
                id: format!("{id}c"),
                text: Some(issue.body.clone()),
                at: at.clone(),
                editor: login.to_owned(),
            });
        }
        issue.body = body.to_owned();
        issue.edits.push(Edit {
            id,
            text: Some(body.to_owned()),
            at,
            editor: login.to_owned(),
        });
    }

    pub fn close(&mut self, number: u64, login: &str) {
        self.happen(number, "ClosedEvent", login);
        self.issues.get_mut(&number).expect("a filed issue").open = false;
    }

    pub fn rename(&mut self, number: u64, login: &str, title: &str) {
        self.happen(number, "RenamedTitleEvent", login);
        self.issues.get_mut(&number).expect("a filed issue").title = title.to_owned();
    }

    fn happen(&mut self, number: u64, kind: &'static str, login: &str) {
        let (id, at) = self.tick();
        let issue = self.issues.get_mut(&number).expect("a filed issue");
        issue.events.push(Event {
            kind,
            id,
            at,
            actor: login.to_owned(),
        });
    }

    fn repository(&self) -> Value {
        json!({"id": self.id, "nameWithOwner": self.name, "visibility": self.visibility})
    }

    fn issue(&self, number: u64, edits: usize, events: usize) -> Value {
        let issue = &self.issues[&number];
        let newest: Vec<Value> = issue
            .edits
            .iter()
            .rev()
            .take(edits)
            .map(|edit| {
                json!({
                    "id": edit.id, "diff": edit.text, "editedAt": edit.at,
                    "deletedAt": edit.text.is_none().then_some("2026-12-21T00:00:00Z"),
                    "editor": {"login": edit.editor},
                })
            })
            .collect();
        let skip = issue.events.len().saturating_sub(events);
        let latest: Vec<Value> = issue.events[skip..]
            .iter()
            .map(|event| {
                json!({
                    "__typename": event.kind, "id": event.id, "createdAt": event.at,
                    "actor": {"login": event.actor},
                })
            })
            .collect();
        json!({
            "id": issue.id, "number": number, "title": issue.title,
            "state": if issue.open { "OPEN" } else { "CLOSED" },
            "body": issue.body, "includesCreatedEdit": issue.created,
            "userContentEdits": {"totalCount": issue.edits.len(), "nodes": newest},
            "timelineItems": {"totalCount": issue.events.len(), "nodes": latest},
        })
    }

    // One page of `numbers`, resuming after the cursor `p<index>`.
    fn page(numbers: &[u64], variables: &Value, node: impl Fn(u64) -> Value) -> Value {
        let start = variables["after"]
            .as_str()
            .map_or(0, |cursor| cursor.trim_start_matches('p').parse().expect("a model cursor"));
        let end = (start + PAGE).min(numbers.len());
        let nodes: Vec<Value> = numbers[start..end].iter().map(|&number| node(number)).collect();
        json!({
            "pageInfo": {"hasNextPage": end < numbers.len(), "endCursor": format!("p{end}")},
            "nodes": nodes,
        })
    }

    fn by_id(&self, id: &str) -> u64 {
        *self.issues.iter().find(|(_, issue)| issue.id == id).expect("an issue's node ID").0
    }

    // GitHub's answer to one request, after acting on it.
    fn serve(&mut self, operation: &str, variables: &Value) -> Value {
        let number = |variables: &Value| variables["number"].as_u64().expect("an issue number");
        let count =
            |key: &str| usize::try_from(variables[key].as_u64().expect("a window")).unwrap();
        let repository = match operation {
            "Resolve" => {
                let latest: Vec<Value> =
                    self.issues.keys().last().map(|n| json!({"number": n})).into_iter().collect();
                let mut repository = self.repository();
                repository["issues"] = json!({"nodes": latest});
                repository
            }
            "Issue" => {
                let number = number(variables);
                if !self.issues.contains_key(&number) {
                    return json!({"data": {"repository": null}, "errors": [{"type": "NOT_FOUND"}]});
                }
                let mut repository = self.repository();
                repository["issue"] = self.issue(number, count("edits"), count("events"));
                repository
            }
            "Issues" => {
                let open: Vec<u64> =
                    self.issues.iter().filter(|(_, issue)| issue.open).map(|(n, _)| *n).collect();
                let page = Self::page(&open, variables, |number| {
                    self.issue(number, count("edits"), count("events"))
                });
                json!({"issues": page})
            }
            "Recent" => {
                let newest: Vec<u64> = self.issues.keys().rev().copied().collect();
                let page =
                    Self::page(&newest, variables, |number| {
                        let issue = &self.issues[&number];
                        let oldest: Vec<Value> = issue
                            .edits
                            .first()
                            .map(|edit| json!({
                                "diff": edit.text,
                                "deletedAt": edit.text.is_none().then_some("2026-12-21T00:00:00Z"),
                            }))
                            .into_iter()
                            .collect();
                        json!({
                            "number": number, "body": issue.body,
                            "includesCreatedEdit": issue.created,
                            "userContentEdits": {"nodes": oldest},
                        })
                    });
                json!({"issues": page})
            }
            "Create" => {
                assert_eq!(variables["repository"], self.id);
                let title = variables["title"].as_str().expect("a title");
                let number = self.file(title, variables["body"].as_str().expect("a body"));
                return json!({"data": {"createIssue": {"issue": {"number": number}}}});
            }
            "Update" => {
                let number = self.by_id(variables["issue"].as_str().expect("an issue ID"));
                let title = variables["title"].as_str().expect("a title");
                // one mutation stamps all it does in one second
                let held = self.held;
                if !held {
                    self.clock += 1;
                }
                self.held = true;
                if self.issues[&number].title != title {
                    self.rename(number, "emery", title);
                }
                self.edit(number, "emery", variables["body"].as_str().expect("a body"));
                if variables["state"] == "CLOSED" && self.issues[&number].open {
                    self.close(number, "emery");
                }
                self.held = held;
                return json!({"data": {"updateIssue": {"issue": {"number": number}}}});
            }
            other => panic!("no model of `{other}`"),
        };
        json!({"data": {"repository": repository}})
    }
}

// The scripted GitHub, shared by every run of one test.
#[derive(Clone)]
pub struct Scripted(Arc<Mutex<(Model, VecDeque<Exchange>)>>);

impl Scripted {
    // A private repository holding the issues `filed` names, none a change.
    pub fn new(filed: &[(&str, &str)]) -> Self {
        let mut model = Model {
            name: REPOSITORY.to_owned(),
            id: REPOSITORY_ID,
            visibility: "PRIVATE",
            issues: BTreeMap::new(),
            held: false,
            clock: 0,
            ids: 0,
        };
        for (title, body) in filed {
            model.file(title, body);
        }
        Self(Arc::new(Mutex::new((model, VecDeque::new()))))
    }

    // The client the store uses, holding the scripted credential.
    pub fn client(&self) -> Github {
        Github::new(self.clone(), Some(TOKEN))
    }

    // Scripts `exchanges`, after any still unused.
    pub fn expect(&self, exchanges: impl IntoIterator<Item = Exchange>) {
        self.0.lock().unwrap().1.extend(exchanges);
    }

    // Scripts each operation `operations` names, served as it comes.
    pub fn expect_served(&self, operations: &[&'static str]) {
        self.expect(operations.iter().map(|operation| Exchange::new(operation)));
    }

    pub fn assert_exhausted(&self) {
        let remaining: Vec<&str> =
            self.0.lock().unwrap().1.iter().map(|exchange| exchange.operation).collect();
        assert!(remaining.is_empty(), "unused GitHub exchanges: {remaining:?}");
    }

    // Reads or changes the model directly, outside any request.
    pub fn model<T>(&self, with: impl FnOnce(&mut Model) -> T) -> T {
        with(&mut self.0.lock().unwrap().0)
    }
}

impl Transport for Scripted {
    fn send(
        &self, authorization: HeaderValue, request: Value,
    ) -> BoxFuture<'_, Result<(u16, Value), Failure>> {
        assert!(authorization.is_sensitive());
        assert!(authorization == format!("Bearer {TOKEN}"));
        assert!(!request.to_string().contains(TOKEN));
        let query = request["query"].as_str().expect("a GraphQL query");
        let operation = query.split([' ', '(']).nth(1).expect("a named operation");
        let variables = &request["variables"];

        let mut state = self.0.lock().unwrap();
        let (model, script) = &mut *state;
        let exchange =
            script.pop_front().unwrap_or_else(|| panic!("unexpected GitHub request `{operation}`"));
        assert_eq!(operation, exchange.operation, "the next scripted exchange");
        if let Some(before) = exchange.before {
            before(model, variables);
        }
        let answer = match exchange.outcome {
            Outcome::Serve => Ok((200, model.serve(operation, variables))),
            Outcome::Lost => {
                model.serve(operation, variables);
                Err(Failure::Unavailable)
            }
            Outcome::Unsent => Err(Failure::Unavailable),
            Outcome::Status(status) => Ok((status, Value::Null)),
        };
        drop(state);
        Box::pin(std::future::ready(answer))
    }
}
