//! Zone target adapter: builds a postcode-to-zone lookup from the table its assignment binds, and checks one.
//!
//! The build reads the table from the record that binds it and writes the
//! lookup at [`LOOKUP`], answering any zone the script under [`ZONES`]
//! overrides instead. The verification reads the table from the same record
//! and the lookup from the candidate it is lent, and fails the record's
//! checks on each postcode the two disagree on. No model turn is put.

#![cfg(target_arch = "wasm32")]

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use emery_adapter::bound::{Bound, Pin};
use emery_adapter::target::{Assignment, Check, Report, Requirement, Status, Task, Verdict};
use emery_adapter::{beneath, standing, write_whole};
use emery_sdk::target::export::{self, Guest};
use omnia_sdk::{Error, bad_request, server_error};
use test_programs::script::{LOOKUP, MOUNT, ZONES, ZoneScript, zone_rows};

struct Adapter;

impl Guest for Adapter {
    fn metadata(_id: export::AdapterId) -> export::TargetMetadata {
        export::TargetMetadata::from(emery_sdk::target::metadata())
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the generated trait is async; the zone target answers at once"
    )]
    async fn run(
        _id: export::AdapterId, workspace: String, task: export::Task,
    ) -> Result<export::Outcome, export::Error> {
        Ok(match Task::from(task) {
            Task::Init => export::Outcome::Initialised,
            Task::Build { assignment, .. } => {
                export::Outcome::Built(build(&workspace, &assignment)?.into())
            }
            Task::Verify(assignment) => {
                export::Outcome::Verified(verify(&workspace, &assignment)?.into())
            }
        })
    }
}

fn record(assignment: &Assignment) -> Result<&Requirement, Error> {
    assignment
        .requirements
        .iter()
        .find(|r| r.subject == "delivery.zone")
        .ok_or_else(|| bad_request!("the assignment binds no postcode table"))
}

// The expected digest comes from the assignment, never from the candidate.
fn table(statement: &str, workspace: &str) -> Result<(String, Option<String>), String> {
    let pin = match Bound::split(statement).map_err(|bad| bad.to_string())? {
        (_, Some(Bound::Inline { data, .. })) => return Ok((data.to_owned(), None)),
        (_, Some(Bound::File { pin, .. })) => pin,
        (_, None) => return Err("no table reference".to_owned()),
    };
    let path = pin.path.clone();
    if !matches!(standing(Path::new(workspace), &path), Ok(emery_adapter::Standing::File)) {
        return Err(format!("no regular file at {path}"));
    }
    let text = fs::read_to_string(Path::new(workspace).join(&path)).map_err(|e| e.to_string())?;
    if !Pin::read(path.clone(), text.as_bytes()).is_ok_and(|held| held.agrees(&pin)) {
        return Err(format!("{path} does not match the reviewed digest"));
    }
    Ok((text, Some(path)))
}

fn build(workspace: &str, assignment: &Assignment) -> Result<Report, Error> {
    let (text, path) =
        table(&record(assignment)?.statement, workspace).map_err(|why| bad_request!("{why}"))?;
    let mut zones = zone_rows(&text);
    let script = match fs::read(Path::new(MOUNT).join(ZONES)) {
        Ok(bytes) => serde_json::from_slice::<ZoneScript>(&bytes)
            .map_err(|error| server_error!("the zone script: {error}"))?,
        Err(_absent) => ZoneScript::default(),
    };
    zones.extend(script.overrides);

    let root = Path::new(workspace);
    let mut written = Vec::new();
    if let Some(path) = path
        && (script.replace_table || script.convert_table)
    {
        let mut text = text;
        if script.replace_table {
            text = text.replace("EC1A,A", "EC1A,B");
        }
        if script.convert_table {
            fs::write(root.join(".gitattributes"), "*.csv text eol=crlf\n")
                .map_err(|e| server_error!("{e}"))?;
            written.push(".gitattributes".to_owned());
            text = text.replace("\r\n", "\n");
        }
        fs::write(root.join(&path), text).map_err(|e| server_error!("{e}"))?;
        written.push(path);
    }
    let file = beneath(LOOKUP).map_err(|bad| server_error!("`{LOOKUP}` {bad}"))?;
    let found = standing(root, &file).map_err(|refusal| server_error!("`{LOOKUP}`: {refusal}"))?;
    let body = serde_json::to_vec_pretty(&zones).map_err(|error| server_error!("{error}"))?;
    write_whole(root, &file, found, &body).map_err(|error| server_error!("`{LOOKUP}`: {error}"))?;
    written.push(file);
    Ok(Report {
        covered: assignment.obligations().map(str::to_owned).collect(),
        written,
    })
}

fn verify(workspace: &str, assignment: &Assignment) -> Result<Verdict, Error> {
    let requirement = record(assignment)?;
    let (zones, unreadable) = match table(&requirement.statement, workspace) {
        Ok((text, _)) => (zone_rows(&text), None),
        Err(error) => (BTreeMap::new(), Some(error)),
    };
    let answered: BTreeMap<String, String> = fs::read(Path::new(workspace).join(LOOKUP))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let disagreements: Vec<String> = zones
        .iter()
        .filter(|(postcode, zone)| answered.get(*postcode) != Some(*zone))
        .map(|(postcode, zone)| {
            let answer = answered.get(postcode).map_or("nothing", String::as_str);
            format!(
                "postcode {postcode}: the record binds zone {zone}, the candidate answers {answer}"
            )
        })
        .chain(unreadable)
        .collect();

    let checks = assignment
        .judged()
        .into_iter()
        .map(|judged| {
            let (command, status, output) = if judged.id != requirement.id {
                ("none", Status::Passed, "binds no table".to_owned())
            } else if disagreements.is_empty() {
                (
                    "zone lookup",
                    Status::Passed,
                    format!("{} postcodes answer their bound zone", zones.len()),
                )
            } else {
                ("zone lookup", Status::Failed, disagreements.join("\n"))
            };
            Check {
                name: format!("zone lookup of {judged}"),
                obligation: judged.id.to_owned(),
                scenario: judged.scenario,
                command: command.to_owned(),
                status,
                output,
            }
        })
        .collect();
    Ok(Verdict { checks })
}

emery_sdk::target::export::export!(Adapter with_types_in emery_sdk::target::export);
