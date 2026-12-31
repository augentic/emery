//! Adds the recorded examples an operator states in files to an open change request.
//!
//! No source runs and no model is asked. Each entry is held to the example
//! format and the request's rules in code, then appended under a placeholder.

use std::collections::BTreeSet;

use emery_adapter::spec::Contract;
use omnia_sdk::{Error, bad_request, server_error};
use serde::Deserialize;
use serde_json::value::RawValue;

use super::{append, applied};
use crate::blueprint::{self, Change, Operation, Summary};
use crate::change::{EXAMPLES_UNRESOLVED, ExampleFile, Request};
use crate::current::Current;
use crate::id::{self, ConId, Key};
use crate::vcs::TargetRef;

// One entry of an example file. Each is decoded from its own raw value, so
// one at fault hides none after it, and only from a JSON object, since
// serde would also read the struct from a positional array.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    requirement: String,
    name: String,
    description: String,
    // Kept as written, so the stored example is the operator's bytes and
    // `Contract::example` stays its one parser.
    example: Box<RawValue>,
}

// Appends each entry of `files` to `request` as a contract, and one work
// item naming them, by the rule `change::run` documents. Returns what the
// run added and the operations no work item names. On an error the caller
// saves nothing, whatever `request` then holds.
pub async fn add(
    request: &mut Request, target: &TargetRef, files: &[ExampleFile],
) -> Result<(Summary, Summary), Error> {
    request
        .check()
        .map_err(|refusal| bad_request!("the request to refine is invalid: {refusal}"))?;

    // the change applied to what is current, as an ordinary refinement
    // applies it, which refuses an original that no longer matches
    let repo = target.repo()?;
    let current = Current::start(&repo, &target.name).await?;
    let (Some(blueprint), Some(commit)) = (current.blueprint()?, current.commit.as_deref()) else {
        return Err(server_error!("`{}` has no commit after it was started", repo.path()));
    };
    let git = blueprint.clone().into_specification();
    let (applied, _) = applied(request, &repo, commit, &git, false).await?;

    // each entry as a contract, every fault listed at once
    let standing: BTreeSet<&str> = applied.requirements.iter().map(|r| r.id.as_str()).collect();
    let retired = |id: &str| request.base.requirements.iter().any(|r| r.id == id);
    let keys: Vec<Key<ConId>> = request
        .proposed
        .contracts
        .iter()
        .map(|contract| id::held(&contract.id))
        .collect::<Result<_, _>>()?;
    let mut free = id::placeholders(keys);
    let mut added = Vec::new();
    let mut faults = Vec::new();
    for file in files {
        let entries: Vec<Box<RawValue>> = match serde_json::from_str(&file.text) {
            Ok(entries) => entries,
            Err(err) => {
                faults.push(format!("`{}` is not a JSON array of examples: {err}", file.path));
                continue;
            }
        };
        if entries.is_empty() {
            faults.push(format!("`{}` lists no example", file.path));
        }
        for (n, raw) in (1..).zip(entries) {
            let at = format!("`{}` entry {n}", file.path);
            if !raw.get().starts_with('{') {
                faults.push(format!("{at} is not a JSON object"));
                continue;
            }
            let entry: Entry = match serde_json::from_str(raw.get()) {
                Ok(entry) => entry,
                Err(err) => {
                    faults.push(format!("{at} is not an example entry: {err}"));
                    continue;
                }
            };
            let requirement = entry.requirement;
            if !standing.contains(requirement.as_str()) {
                let why = if retired(&requirement) {
                    "which the change retires"
                } else {
                    "which neither the current specification nor the change holds"
                };
                faults.push(format!("{at} names `{requirement}`, {why}"));
                continue;
            }
            let id = free
                .next()
                .ok_or_else(|| server_error!("the change's contract placeholders are exhausted"))?;
            let contract = Contract {
                id: id.to_string(),
                name: entry.name,
                description: entry.description,
                requirements: vec![requirement],
                content: format!("```emery-example/1\n{}\n```\n", entry.example.get()),
            };
            match blueprint::validate_contract(&contract, |id| standing.contains(id)) {
                Ok(()) => added.push(contract),
                Err(refusal) => faults.push(format!("{at}: {refusal}")),
            }
        }
    }
    if !faults.is_empty() {
        let listed: Vec<String> = faults.iter().map(|fault| format!("- {fault}")).collect();
        return Err(Error::bad_request(
            "proposal-unresolved",
            format!("{EXAMPLES_UNRESOLVED}, so nothing was saved:\n{}", listed.join("\n")),
        ));
    }

    // the request with its additions and the run's work item
    let changes = Summary(
        added
            .iter()
            .map(|contract| Change {
                operation: Operation::Add,
                id: contract.id.clone(),
            })
            .collect(),
    );
    request.proposed.contracts.extend(added);
    let words: Vec<String> = files.iter().map(|file| format!("example: {}", file.path)).collect();
    let records = changes.0.iter().map(|change| change.id.clone()).collect();
    append(&mut request.work_items, records, &words.join("\n\n"));
    let uncovered = request
        .check()
        .map_err(|refusal| server_error!("the request with its examples is invalid: {refusal}"))?;
    Ok((changes, uncovered))
}
