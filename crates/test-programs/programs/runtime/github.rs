//! Test-only command guest for the native GitHub boundary.

#![cfg(target_arch = "wasm32")]

use emery_adapter::source::{self, SourceInput};
use omnia_sdk::command::Response;
use omnia_sdk::plugins::{self, Release, Source};
use serde_json::{Value, json};
use test_programs::github::projection::{
    Visibility, create_issue, ensure_membership, find_issues, project_item, read_issue, resolve,
    update_issue,
};
use test_programs::helpers::scenario;

omnia_sdk::command::export!(run);

async fn run() -> Response {
    let scenario = scenario::<Value>();
    let result = if scenario == "adapters" {
        // the host holds both sentinels, and only the engine's own one is granted
        let env = wasip3::cli::environment::get_environment();
        assert!(
            env.iter()
                .any(|(name, value)| name == "EMERY_PROBE_ENV" && value == "emery-env-sentinel")
        );
        assert!(env.iter().all(|(name, value)| {
            !name.starts_with("GITHUB_PROBE_") && !value.contains("emery-probe-sentinel")
        }));
        adapter_boundaries().await
    } else {
        publish(&scenario).await
    };
    let output = format!("{result}\n");
    if result.get("failure").is_some() {
        Response::failure(output, 1)
    } else {
        Response::success(output)
    }
}

async fn adapter_boundaries() -> Value {
    let load = |name: &str| {
        Source::Release(Release {
            reference: format!("probe:{name}@0.1.0"),
            registry: None,
            pin: None,
        })
    };
    plugins::load(load("env")).await.expect("environment adapter loads").expect("no conflict");
    source::extract("probe:env", &SourceInput::value("probe", ""))
        .await
        .expect("environment adapter ran");
    let rejected = plugins::load(load("github")).await.expect_err("GitHub import is denied");
    json!({ "denial": rejected.description() })
}

async fn publish(scenario: &Value) -> Value {
    let owner = scenario["owner"].as_str().expect("repository owner");
    let repo = scenario["repo"].as_str().expect("repository name");
    let org = scenario["org"].as_str().expect("project owner");
    let number = u32::try_from(scenario["number"].as_u64().expect("project number"))
        .expect("project number fits a u32");
    let destination = match resolve(owner.into(), repo.into(), org.into(), number).await {
        Ok(destination) => destination,
        Err(failure) => return json!({"phase": "resolve", "failure": failure.name()}),
    };
    let repository = &destination.repository;
    let project = &destination.project;
    if !repository.name.eq_ignore_ascii_case(&format!("{owner}/{repo}"))
        || !project.organization.eq_ignore_ascii_case(org)
        || project.number != number
        || (scenario["private_only"] == true
            && (repository.visibility != Visibility::Private
                || project.visibility != Visibility::Private))
    {
        return json!({"phase": "destination", "failure": "unexpected identity or visibility"});
    }
    if scenario["reads"] == true {
        return reads(&repository.name, &project.id).await;
    }
    if scenario["update"] == true {
        return update(&project.id).await;
    }
    let destination = json!({
        "repository": { "id": repository.id, "name": repository.name, "visibility": visibility(repository.visibility) },
        "project": { "id": project.id, "url": project.url, "visibility": visibility(project.visibility) },
    });
    let issue = match create_issue(
        repository.id.clone(),
        "Emery GitHub probe".into(),
        "Disposable issue for the native GitHub host test.".into(),
    )
    .await
    {
        Ok(issue) => issue,
        Err(failure) => {
            return json!({"phase": "create", "failure": failure.name(), "destination": destination});
        }
    };
    match ensure_membership(project.id.clone(), issue.id).await {
        Ok(item) => {
            json!({"phase": "done", "issue": issue.url, "item": item, "destination": destination})
        }
        Err(failure) => {
            json!({"phase": "membership", "failure": failure.name(), "issue": issue.url, "destination": destination})
        }
    }
}

// Searches the repository for a fixed word, then reads issue `I_12`'s card on the project.
async fn reads(repository: &str, project: &str) -> Value {
    let matches = match find_issues(repository.into(), "emery0probe".into()).await {
        Ok(matches) => matches,
        Err(failure) => return json!({"phase": "find", "failure": failure.name()}),
    };
    let found: Vec<Value> = matches
        .issues
        .iter()
        .map(|issue| json!({"id": issue.id, "url": issue.url, "repository": issue.repository_id, "body": issue.body}))
        .collect();
    match project_item(project.into(), "I_12".into()).await {
        Ok(card) => json!({
            "phase": "reads",
            "found": found,
            "complete": matches.complete,
            "card": card.map(|card| json!({"id": card.id, "archived": card.archived})),
        }),
        Err(failure) => json!({"phase": "card", "failure": failure.name(), "found": found}),
    }
}

// Reads issue `I_12` with its card on the project, then sets its title and body.
async fn update(project: &str) -> Value {
    let observed = match read_issue(project.into(), "I_12".into()).await {
        Ok(observed) => observed,
        Err(failure) => return json!({"phase": "read", "failure": failure.name()}),
    };
    let read = json!({
        "id": observed.id,
        "url": observed.url,
        "repository": observed.repository_id,
        "title": observed.title,
        "body": observed.body,
        "card": observed.card.map(|card| json!({"id": card.id, "archived": card.archived})),
    });
    match update_issue("I_12".into(), "Emery probe, updated".into(), "Updated body.".into()).await {
        Ok(issue) => json!({"phase": "updated", "read": read, "issue": issue.url}),
        Err(failure) => json!({"phase": "update", "failure": failure.name(), "read": read}),
    }
}

const fn visibility(value: Visibility) -> &'static str {
    match value {
        Visibility::Public => "public",
        Visibility::Private => "private",
        Visibility::Internal => "internal",
    }
}
