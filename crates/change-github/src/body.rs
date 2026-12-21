//! The body of an issue that keeps a change: a readable summary, then the typed request.
//!
//! The request travels as compact JSON in an HTML comment at the end of the
//! body, which GitHub does not render. Its `<` and `>` are escaped, so the
//! comment holds no `-->` and the marker opening it cannot appear inside it.
//! The summary is never read back.

use std::fmt::Write as _;

use emery_change_host::spec::Specification;
use emery_change_host::store::{Delivery, Failure, Request, Size, State, Unit};
use serde::{Deserialize, Serialize};

// The most Unicode characters GitHub accepts in an issue body, on a create
// or an edit.
const MAXIMUM: u64 = 65_536;

const MARKER: &str = "<!-- emery-change ";
const END: &str = " -->";

// What an issue keeps of one version of a change.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Payload {
    // the version this one replaced, so a write always changes the body
    pub previous: Option<String>,
    pub state: State,
    pub request: Request,
    pub digest: String,
}

impl Payload {
    // The issue body: the summary, then this payload, no longer than GitHub
    // accepts. An open change is measured as it would stand completed by the
    // longest delivery, its largest form, so every change it accepts can
    // still be completed or abandoned.
    pub fn render(&self) -> Result<String, Failure> {
        let body = self.text()?;
        let largest = if self.state == State::Open {
            let completed = Self {
                previous: None,
                state: State::Completed(Delivery {
                    // GitHub numbers issues with a 32-bit integer
                    id: i32::MAX.unsigned_abs().into(),
                    digest: self.digest.clone(),
                    // the longest proposal and commit IDs, SHA-256 hex
                    proposal: "f".repeat(64),
                    commit: "f".repeat(64),
                }),
                ..self.clone()
            };
            completed.text()?
        } else {
            body.clone()
        };
        let actual = body.chars().count().max(largest.chars().count()) as u64;
        if actual > MAXIMUM {
            return Err(Failure::TooLarge(Size {
                actual,
                maximum: MAXIMUM,
                unit: Unit::Characters,
            }));
        }
        Ok(body)
    }

    fn text(&self) -> Result<String, Failure> {
        let json = serde_json::to_string(self)
            .map_err(|_encode| Failure::Unavailable)?
            .replace('<', "\\u003c")
            .replace('>', "\\u003e");
        Ok(format!("{}\n{MARKER}{json}{END}\n", summary(&self.request, &self.state)))
    }

    // The payload `body` ends with: `None` when it holds none, so it keeps
    // no change, and `Some(Err)` when the one it holds cannot be read.
    pub fn parse(body: &str) -> Option<Result<Self, Failure>> {
        let start = body.rfind(MARKER)? + MARKER.len();
        let parsed = body[start..]
            .find(END)
            .and_then(|end| serde_json::from_str(&body[start..start + end]).ok())
            .ok_or(Failure::Incomplete);
        Some(parsed)
    }
}

// What a person reads of a change: what it asks for, its work items, and
// each record it adds, changes or retires. It repeats nothing the payload
// holds at length, since both count against GitHub's limit.
fn summary(request: &Request, state: &State) -> String {
    let mut text = String::from(
        "> [!NOTE]\n> Emery keeps a change request in this issue. Refine it with `emery change` \
         and this issue's number. Comments and edits to this text never change the request.\n",
    );
    let state = match state {
        State::Open => "open".to_owned(),
        State::Completed(delivery) => {
            format!("completed by commit `{}`, proposal `{}`", delivery.commit, delivery.proposal)
        }
        State::Abandoned => "abandoned".to_owned(),
    };
    let _ = write!(
        text,
        "\n**Target:** `{}` · **State:** {state}\n\n## Intent\n\n{}\n",
        request.target, request.intent
    );
    if !request.notes.is_empty() {
        text.push_str("\n## Notes\n\n");
        for note in &request.notes {
            let _ = writeln!(text, "- {note}");
        }
    }
    text.push_str("\n## Work items\n\n");
    for item in &request.work_items {
        if item.title == request.intent {
            let _ = write!(text, "- **{}**", item.id);
        } else {
            let _ = write!(text, "- **{}: {}**", item.id, item.title);
        }
        let _ = write!(text, " Records: {}.", ids(&item.records));
        if !item.depends_on.is_empty() {
            let _ = write!(text, " After: {}.", ids(&item.depends_on));
        }
        text.push('\n');
    }
    text.push_str("\n## Records\n\n");
    for (id, what, label) in records(&request.base, &request.proposed) {
        let _ = writeln!(text, "- `{id}` {what}: {label}");
    }
    text
}

fn ids(ids: &[String]) -> String {
    ids.iter().map(|id| format!("`{id}`")).collect::<Vec<_>>().join(", ")
}

// Each record by ID, what the change does to it, and a label: proposed
// records in order, then retirements.
fn records<'a>(
    base: &'a Specification, proposed: &'a Specification,
) -> Vec<(&'a str, &'static str, &'a str)> {
    let labelled = |specification: &'a Specification| -> Vec<(&'a str, &'a str)> {
        let requirements =
            specification.requirements.iter().map(|r| (r.id.as_str(), r.subject.as_str()));
        let decisions = specification.decisions.iter().map(|d| (d.id.as_str(), d.title.as_str()));
        let contracts = specification.contracts.iter().map(|c| (c.id.as_str(), c.name.as_str()));
        requirements.chain(decisions).chain(contracts).collect()
    };
    let before = labelled(base);
    let after = labelled(proposed);
    let held = |side: &[(&str, &str)], id: &str| side.iter().any(|(other, _)| *other == id);
    let mut records: Vec<_> = after
        .iter()
        .map(|&(id, label)| (id, if held(&before, id) { "changed" } else { "added" }, label))
        .collect();
    records.extend(
        before
            .iter()
            .filter(|(id, _)| !held(&after, id))
            .map(|&(id, label)| (id, "retired", label)),
    );
    records
}
