//! The order-export review on a real GitHub board, which writes to GitHub and so runs only when asked.
//!
//! Run it with `cargo test --locked --test roadmap_journey -- --ignored --nocapture` and the
//! `ROADMAP_JOURNEY_*` variables `docs/how-to/review-on-github.md` names.

#![cfg(not(target_arch = "wasm32"))]

#[path = "support/envelope.rs"]
mod envelope;
#[path = "journey/git.rs"]
mod git;
#[path = "../src/github.rs"]
mod host;
#[path = "journey/proposal.rs"]
mod proposal;
#[path = "support/real.rs"]
mod real;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use omnia::futures::future::BoxFuture;
use omnia::{HostCtx, Provides};
use omnia_test::host::{Run, ScriptedModel};
use omnia_wasi_blobstore::WasiBlobStore;
use omnia_wasi_keyvalue::WasiKeyValue;
use omnia_wasi_model::WasiModel;
use omnia_wasi_otel::WasiOtel;
use omnia_wasi_vcs::WasiVcs;
use reqwest::header::{HeaderValue, USER_AGENT};
use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::{Value, json};

use crate::envelope::envelope_bytes;
use crate::git::Refs;
use crate::host::{Failure, Github, Https, Transport, WasiGithub};
use crate::proposal::{Journey, outcome};

const CONFIG: &str = ".scratch/changes/roadmap.toml";
const COMBINE: &str =
    "Combine the export issues; keep the permission rule a condition of the combined item.";
const RENAME: &str = "Say replace the CSV export.";
const REWORD: &str = "Say the JSON export alone serves orders.";
const EDITED_TITLE: &str = "Retitled on GitHub by the roadmap journey";

// The authorized disposable destination and the token that writes to it.
struct Destination {
    org: String,
    repo: String,
    project: u32,
    token: String,
}

impl Destination {
    // The opt-in variables; none is an `EMERY_*` name, which the runtime passes to guests.
    const ORG: &str = "ROADMAP_JOURNEY_ORG";
    const PROJECT: &str = "ROADMAP_JOURNEY_PROJECT";
    const REPO: &str = "ROADMAP_JOURNEY_REPO";
    const TOKEN_FILE: &str = "ROADMAP_JOURNEY_TOKEN_FILE";
    const WRITE: &str = "ROADMAP_JOURNEY_WRITE";

    // Refuses to start unless every opt-in variable is set and `ROADMAP_JOURNEY_WRITE` names the
    // same destination, which is never a production board or repository.
    fn from_env() -> Self {
        let required = |name: &str| {
            std::env::var(name)
                .unwrap_or_else(|_| panic!("set {name}; see docs/how-to/review-on-github.md"))
        };
        let org = required(Self::ORG);
        let repo = required(Self::REPO);
        let project = required(Self::PROJECT).parse().expect("a numeric project number");
        let named = format!("{org}/{repo}#{project}");
        assert_eq!(required(Self::WRITE), named, "{} must name the destination", Self::WRITE);
        assert!(
            !org.eq_ignore_ascii_case("augentic")
                || (!matches!(project, 2 | 3)
                    && !matches!(repo.to_ascii_lowercase().as_str(), "emery" | "omnia")),
            "{named} is a production board or repository"
        );
        let file = std::fs::canonicalize(required(Self::TOKEN_FILE)).expect("the token file");
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).canonicalize().expect("checkout");
        assert!(!file.starts_with(workspace), "keep the token file outside the Emery checkout");
        let token = std::fs::read_to_string(file).expect("read the token file").trim().to_owned();
        Self {
            org,
            repo,
            project,
            token,
        }
    }

    fn repository(&self) -> String {
        format!("{}/{}", self.org, self.repo)
    }

    // The `[roadmap]` table naming this destination under `lineage`.
    fn config(&self, lineage: &str) -> String {
        format!(
            "[roadmap]\norganization = \"{}\"\nproject = {}\nrepository = \"{}\"\nlineage = \"{lineage}\"\n",
            self.org,
            self.project,
            self.repository()
        )
    }
}

// The shipped transport, logging the GitHub writes Emery sends through it.
#[derive(Clone, Default)]
struct RecordingTransport {
    https: Arc<Https>,
    writes: Arc<Mutex<Vec<String>>>,
}

impl RecordingTransport {
    const WRITES: [&str; 3] = ["Create", "Membership", "Update"];

    // The writes sent since the last call, leaving the log empty.
    fn take_writes(&self) -> Vec<String> {
        std::mem::take(&mut *self.writes.lock().expect("the write log"))
    }
}

impl Transport for RecordingTransport {
    fn send(
        &self, authorization: HeaderValue, request: Value,
    ) -> BoxFuture<'_, Result<(u16, Value), Failure>> {
        let operation = request["query"].as_str().and_then(|query| query.split([' ', '(']).nth(1));
        if let Some(write) = operation.filter(|operation| Self::WRITES.contains(operation)) {
            self.writes.lock().expect("the write log").push(write.to_owned());
        }
        self.https.send(authorization, request)
    }
}

// The journey's backends beside the GitHub host.
#[derive(Clone)]
struct Hosted {
    backends: real::Bundle,
    github: Github,
}

impl Provides<WasiGithub> for Hosted {
    fn borrow(&mut self) -> <WasiGithub as HostCtx>::Borrow<'_> {
        &mut self.github
    }
}

macro_rules! forward {
    ($($host:ty),+ $(,)?) => {$(
        impl Provides<$host> for Hosted {
            fn borrow(&mut self) -> <$host as HostCtx>::Borrow<'_> {
                Provides::<$host>::borrow(&mut self.backends)
            }
        }
    )+};
}

forward!(WasiModel, WasiKeyValue, WasiBlobStore, WasiOtel, WasiVcs);

fn link(deployment: &mut omnia::Deployment<Hosted>) -> anyhow::Result<()> {
    real::link(deployment)?;
    deployment.host::<WasiGithub>()?;
    Ok(())
}

// An issue as GitHub reports it, with every card it has on any project.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issue {
    id: String,
    title: String,
    body: String,
    updated_at: String,
    project_items: Nodes<Card>,
}

impl Issue {
    // The one card the issue has on `destination`'s project.
    fn card(&self, destination: &Destination) -> &Card {
        let cards: Vec<&Card> =
            self.project_items.nodes.iter().filter(|card| card.is_on(destination)).collect();
        match cards.as_slice() {
            [card] => card,
            cards => panic!("expected one card on the project, found {cards:?}"),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Card {
    id: String,
    is_archived: bool,
    project: Project,
}

impl Card {
    fn is_on(&self, destination: &Destination) -> bool {
        self.project.number == destination.project
            && self.project.owner.login.eq_ignore_ascii_case(&destination.org)
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Project {
    id: String,
    number: u32,
    owner: Owner,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
struct Owner {
    login: String,
}

#[derive(Deserialize)]
struct Resource {
    resource: Issue,
}

// The board as the operator sees it, read and edited outside Emery with the same token.
struct Board {
    client: reqwest::Client,
    destination: Destination,
}

impl Board {
    async fn graphql<T: DeserializeOwned>(&self, query: &str, variables: Value) -> T {
        let response = self
            .client
            .post("https://api.github.com/graphql")
            .bearer_auth(&self.destination.token)
            .header(USER_AGENT, "emery-roadmap-journey")
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await
            .expect("GitHub answers");
        let status = response.status();
        let mut body: Value = response.json().await.expect("a JSON answer");
        assert!(status.is_success() && body.get("errors").is_none(), "GitHub: {status} {body}");
        serde_json::from_value(body["data"].take()).expect("the data asked for")
    }

    async fn issue(&self, url: &str) -> Issue {
        let found: Resource = self
            .graphql(
                "query($url: URI!) { resource(url: $url) { ... on Issue {
                    id title body updatedAt
                    projectItems(first: 100, includeArchived: true) { nodes {
                        id isArchived project { id number owner { ... on Organization { login } } }
                    } }
                } } }",
                json!({ "url": url }),
            )
            .await;
        found.resource
    }

    async fn archive(&self, card: &Card) {
        let _: IgnoredAny = self
            .graphql(
                "mutation($project: ID!, $item: ID!) {
                    archiveProjectV2Item(input: { projectId: $project, itemId: $item }) { item { id } }
                }",
                json!({ "project": card.project.id, "item": card.id }),
            )
            .await;
    }

    async fn retitle(&self, issue: &Issue, title: &str) {
        let _: IgnoredAny = self
            .graphql(
                "mutation($id: ID!, $title: String!) {
                    updateIssue(input: { id: $id, title: $title }) { issue { id } }
                }",
                json!({ "id": issue.id, "title": title }),
            )
            .await;
    }
}

// One `emery roadmap` call, with the GitHub writes it sent.
struct RoadmapRun {
    run: Run,
    writes: Vec<String>,
}

impl RoadmapRun {
    fn published(&self) -> Value {
        let value: Value = serde_json::from_str(&self.run.stdout).expect("one JSON document");
        assert_eq!(value["outcome"], "published", "{value}");
        value
    }

    // The message of the refusal `code`.
    fn refused(&self, code: &str) -> String {
        let envelope: Value = serde_json::from_slice(envelope_bytes(self.run.stderr.as_bytes()))
            .expect("one JSON envelope");
        assert_eq!(envelope["error"], code, "{envelope}");
        envelope["message"].as_str().expect("a message").to_owned()
    }
}

// What the review must never change.
#[derive(Debug, PartialEq, Eq)]
struct Footprint {
    refs: Refs,
    amendment: String,
    built: bool,
}

// The two issues the first publication creates.
struct Published {
    csv: String,
    json: String,
}

struct Review {
    journey: Journey,
    github: Github,
    transport: RecordingTransport,
    board: Board,
}

impl Review {
    // Stages the order-export proposal and names the destination under a fresh lineage, which
    // no earlier run's issues carry.
    async fn new(destination: Destination) -> Self {
        let transport = RecordingTransport::default();
        let github = Github::new(transport.clone(), Some(&destination.token)).expect("a token");
        let journey = Journey::new().await;
        journey.first_proposal().await;
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH).expect("a clock").as_secs();
        let lineage = format!("journey-{seconds}");
        journey.repo.project.write(CONFIG, destination.config(&lineage));
        evidence(
            "destination",
            &format!(
                "{}, project #{}, lineage `{lineage}`",
                destination.repository(),
                destination.project
            ),
        );
        Self {
            journey,
            github,
            transport,
            board: Board {
                client: reqwest::Client::new(),
                destination,
            },
        }
    }

    fn destination(&self) -> &Destination {
        &self.board.destination
    }

    async fn roadmap(
        &self, step: &str, flags: &[&str], model: &ScriptedModel, exit: i32,
    ) -> RoadmapRun {
        let mut argv = vec!["--format", "json", "roadmap", "--config", CONFIG];
        argv.extend(flags);
        evidence(step, &format!("emery {}", argv.join(" ")));
        let repo = &self.journey.repo;
        repo.unchanged_checkout();
        let hosted = Hosted {
            backends: self.journey.backends.clone().model(model.clone()),
            github: self.github.clone(),
        };
        let run = real::deployment(&repo.project, &self.journey.store, &argv)
            .captured()
            .run(hosted, link)
            .await
            .expect("the deployment assembles and the command runs");
        repo.unchanged_checkout();
        assert_eq!(run.status.code(), exit, "{step}\n{}", outcome(&run));
        model.assert_exhausted();
        let writes = self.transport.take_writes();
        evidence(step, &format!("GitHub writes {writes:?}"));
        RoadmapRun { run, writes }
    }

    async fn footprint(&self) -> Footprint {
        let argv = ["--format", "json", "show", "amendment"];
        let amendment =
            self.journey.invoke("show amendment", &argv, &ScriptedModel::default(), 0).await;
        let worktrees = self.journey.repo.project.path().join(".emery/vcs/worktrees");
        Footprint {
            refs: self.journey.repo.refs(),
            amendment: amendment.stdout,
            built: worktrees.read_dir().is_ok_and(|mut entries| entries.next().is_some()),
        }
    }

    // R1: the destination challenge writes nothing and names the repository as private.
    // Returns the confirmation it asks for.
    async fn challenge(&self) -> String {
        let challenge = self.roadmap("R1 challenge", &[], &ScriptedModel::default(), 1).await;
        let message = challenge.refused("destination-unconfirmed");
        evidence("R1 challenge", &message);
        assert_eq!(challenge.writes, Vec::<String>::new(), "the challenge writes nothing");
        let private = format!("repository `{}` (private)", self.destination().repository());
        assert!(message.contains(&private), "the journey writes only to a private repository");
        let Some((confirmation, _)) =
            message.split_once("with confirmation `").and_then(|(_, rest)| rest.split_once('`'))
        else {
            panic!("no confirmation in {message}");
        };
        confirmation.to_owned()
    }

    // R2: confirmed and drafted, with both issues on the board.
    async fn publish(&self, confirmation: &str) -> Published {
        let flags = ["--confirm-destination", confirmation];
        let first = self.roadmap("R2 publish", &flags, &breakdown("draft.json"), 0).await;
        let published = first.published();
        assert_eq!(published["breakdown"], "drafted");
        assert_eq!(first.writes, ["Create", "Membership", "Create", "Membership"]);
        let issues = Published {
            csv: issue_of(&published, "ITEM-001"),
            json: issue_of(&published, "ITEM-002"),
        };
        evidence(
            "R2 publish",
            &format!(
                "board {}, ITEM-001 {}, ITEM-002 {}",
                published["published"]["project"], issues.csv, issues.json
            ),
        );
        let csv = self.board.issue(&issues.csv).await;
        let json = self.board.issue(&issues.json).await;
        assert_eq!(csv.title, "Remove CSV export");
        assert_eq!(json.title, "Report the visible-order count in JSON");
        let destination = self.destination();
        assert!(!csv.card(destination).is_archived && !json.card(destination).is_archived);
        assert!(csv.body.contains("<!-- emery-roadmap v1 lineage "), "{}", csv.body);
        assert!(json.body.contains("Preserves `REQ-003`"), "{}", json.body);
        issues
    }

    // R3: combined; the JSON issue keeps its URL and covers the CSV retirement and the
    // permission rule, while the flagged CSV issue is reported and left untouched.
    async fn combine(&self, issues: &Published) {
        let (csv, json) =
            (self.board.issue(&issues.csv).await, self.board.issue(&issues.json).await);
        let combined = self
            .roadmap("R3 combine", &["--feedback", COMBINE], &breakdown("combine.json"), 0)
            .await;
        let published = combined.published();
        assert_eq!(published["breakdown"], "refined");
        assert_eq!(combined.writes, ["Update"]);
        assert_eq!(issue_of(&published, "ITEM-002"), issues.json, "the issue keeps its URL");
        assert_eq!(published["published"]["flagged"], json!(["ITEM-001"]));
        let reported = published["trace"]["issues"].as_array().expect("traced issues");
        assert!(
            reported.iter().any(|issue| issue["item"] == "ITEM-001"
                && issue["issue"]["url"] == issues.csv.as_str()
                && issue["action"] == "report-only"),
            "the CSV issue is reported: {reported:?}"
        );
        let joined = self.board.issue(&issues.json).await;
        assert_eq!(joined.title, "Replace CSV export with a counted JSON export");
        assert!(joined.body.contains("- Withdraws `REQ-001`"), "{}", joined.body);
        assert!(joined.body.contains("- Preserves `REQ-003`"), "{}", joined.body);
        assert_eq!(self.board.issue(&issues.csv).await, csv, "the CSV issue is untouched");
        evidence(
            "R3 combine",
            &format!(
                "{} updated {} -> {}; {} untouched at {}",
                issues.json, json.updated_at, joined.updated_at, issues.csv, csv.updated_at
            ),
        );
    }

    // R4: with the CSV card archived on GitHub, refining updates the JSON issue and never
    // adds the card again.
    async fn refine_archived(&self, issues: &Published) {
        let destination = self.destination();
        self.board.archive(self.board.issue(&issues.csv).await.card(destination)).await;
        let archived = self.board.issue(&issues.csv).await;
        assert!(archived.card(destination).is_archived, "the CSV card is archived");
        let renamed =
            self.roadmap("R4 refine", &["--feedback", RENAME], &breakdown("rename.json"), 0).await;
        assert_eq!(renamed.published()["breakdown"], "refined");
        assert_eq!(renamed.writes, ["Update"]);
        let retitled = self.board.issue(&issues.json).await;
        assert_eq!(retitled.title, "Replace the CSV export with a counted JSON export");
        assert_eq!(self.board.issue(&issues.csv).await, archived, "the card is not added again");
        evidence(
            "R4 refine",
            &format!(
                "{} retitled; {} card {} stays archived",
                issues.json,
                issues.csv,
                archived.card(destination).id
            ),
        );
    }

    // R5: a repeat of the same delivery writes nothing.
    async fn repeat(&self, issues: &Published) {
        let (csv, json) =
            (self.board.issue(&issues.csv).await, self.board.issue(&issues.json).await);
        let repeat = self.roadmap("R5 repeat", &[], &ScriptedModel::default(), 0).await;
        assert_eq!(repeat.published()["breakdown"], "resumed");
        assert_eq!(repeat.writes, Vec::<String>::new(), "a clean repeat writes nothing");
        assert_eq!(self.board.issue(&issues.csv).await, csv);
        assert_eq!(self.board.issue(&issues.json).await, json);
    }

    // R6: a title edited on GitHub stops the next update, with no overwrite and no import.
    async fn conflict(&self, issues: &Published) {
        self.board.retitle(&self.board.issue(&issues.json).await, EDITED_TITLE).await;
        let edited = self.board.issue(&issues.json).await;
        let conflict = self
            .roadmap("R6 conflict", &["--feedback", REWORD], &breakdown("reword.json"), 5)
            .await;
        let message = conflict.refused("issue-conflict");
        evidence("R6 conflict", &message);
        assert!(message.contains("its title changed"), "{message}");
        assert!(message.contains(&issues.json), "{message}");
        assert_eq!(conflict.writes, Vec::<String>::new(), "the conflict writes nothing");
        assert_eq!(self.board.issue(&issues.json).await, edited, "the edit is not overwritten");
        assert!(
            !conflict.run.stdout.contains(EDITED_TITLE) && !message.contains(EDITED_TITLE),
            "the edit is not imported"
        );
    }
}

// A model whose one answer is the breakdown fixture `name`.
fn breakdown(name: &str) -> ScriptedModel {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/journey/roadmap").join(name);
    ScriptedModel::answering([std::fs::read_to_string(path).expect("a breakdown fixture")])
}

// The issue URL a published breakdown gives item `id`.
fn issue_of(published: &Value, id: &str) -> String {
    published["published"]["items"]
        .as_array()
        .expect("published items")
        .iter()
        .find(|item| item["id"] == id)
        .and_then(|item| item["issue"]["url"].as_str())
        .map_or_else(|| panic!("no issue for `{id}` in {published}"), str::to_owned)
}

#[expect(clippy::print_stderr, reason = "the live journey records sanitized evidence")]
fn evidence(step: &str, evidence: &str) {
    eprintln!("{step}: {evidence}");
}

#[tokio::test]
#[ignore = "creates, updates and archives real issues and cards in an explicitly authorized disposable GitHub destination"]
async fn order_export_review() {
    let review = Review::new(Destination::from_env()).await;
    let before = review.footprint().await;

    let confirmation = review.challenge().await;
    let issues = review.publish(&confirmation).await;
    review.combine(&issues).await;
    review.refine_archived(&issues).await;
    review.repeat(&issues).await;
    review.conflict(&issues).await;

    assert_eq!(
        review.footprint().await,
        before,
        "the review leaves Git, the pair and builds alone"
    );
    evidence(
        "cleanup",
        &format!("close {} and {} and remove their cards", issues.csv, issues.json),
    );
}
