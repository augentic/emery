//! An issue's version, and what its edit history and timeline say about a write.
//!
//! A version names the newest body edit and the newest close, reopen or
//! rename. An issue never edited names its creation. Several edits can share
//! one timestamp, so a version is the edits' and events' IDs, never a time.

use emery_change_host::store::{Event, Intervening};
use omnia::Digest;

// What a version names for an issue never edited, or never closed,
// reopened or renamed.
const CREATED: &str = "created";
const QUIET: &str = "none";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Closed,
}

// One read of an issue: its text, and a window of its history.
pub struct Issue {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub state: State,
    pub body: String,
    // whether the history holds the created body as its oldest entry
    pub created_edit: bool,
    // body edits, newest first, and how many the history holds
    pub edits: Vec<Edit>,
    pub edits_total: u32,
    // closes, reopens and renames, oldest first, and how many there are
    pub events: Vec<Happened>,
    pub events_total: u32,
}

pub struct Edit {
    pub id: String,
    // the body this edit left, unless its text was deleted
    pub text: Option<String>,
    pub at: String,
    pub editor: String,
}

pub struct Happened {
    pub id: String,
    pub event: Event,
    pub at: String,
    pub actor: String,
}

// What a write itself was to do beside its body: rename the issue, close it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Expected {
    pub renamed: bool,
    pub closed: bool,
}

// What the history shows of one write.
pub enum Outcome {
    // it landed directly after the version read, leaving this version
    Landed(String),
    // it landed over this, which came after the version read
    Over(Intervening),
    // no edit holds its body
    Missing,
    // several edits hold its body, or the window does not reach the version read
    Unclear,
}

impl Issue {
    pub fn version(&self) -> String {
        let edit = self.edits.first().map_or(CREATED, |edit| edit.id.as_str());
        let event = self.events.last().map_or(QUIET, |event| event.id.as_str());
        format!("{edit}/{event}")
    }

    // Whether the body is the one the newest edit left, where its text stands.
    pub fn consistent(&self) -> bool {
        self.edits.first().and_then(|edit| edit.text.as_ref()).is_none_or(|text| *text == self.body)
    }

    // The edits newer than `expected`, newest first, or `None` where the
    // window does not reach it.
    fn edits_after(&self, expected: &str) -> Option<&[Edit]> {
        if expected == CREATED {
            return match self.edits.len() {
                0 => Some(&[]),
                // the created body is the oldest entry, once the window holds them all
                len if self.created_edit && len == self.edits_total as usize => {
                    Some(&self.edits[..len - 1])
                }
                _ => None,
            };
        }
        let at = self.edits.iter().position(|edit| edit.id == expected)?;
        Some(&self.edits[..at])
    }

    // The events newer than `expected`, oldest first, or `None` where the
    // window does not reach it.
    fn events_after(&self, expected: &str) -> Option<&[Happened]> {
        if expected == QUIET {
            return (self.events.len() == self.events_total as usize).then_some(&self.events[..]);
        }
        let at = self.events.iter().position(|event| event.id == expected)?;
        Some(&self.events[at + 1..])
    }

    // Whether this issue, as created, holds `body` and nothing since.
    pub fn created(&self, body: &str) -> Outcome {
        let created = match (self.edits.len(), self.edits.last()) {
            (0, _) => Some(self.body.as_str()),
            (len, Some(oldest)) if self.created_edit && len == self.edits_total as usize => {
                oldest.text.as_deref()
            }
            _ => return Outcome::Unclear,
        };
        if created != Some(body) {
            return Outcome::Missing;
        }
        Outcome::Landed(format!("{CREATED}/{QUIET}"))
    }

    // What the history shows of a write over the version `expected` that
    // left the body whose digest is `intended`, doing `doing` besides.
    //
    // The write is judged by its result, whoever saved it: it landed when
    // exactly one edit holds that body, and that edit directly follows the
    // version read.
    pub fn judge(&self, expected: &str, intended: &str, doing: Expected) -> Outcome {
        let Some((edit, event)) = expected.split_once('/') else {
            return Outcome::Unclear;
        };
        let (Some(edits), Some(events)) = (self.edits_after(edit), self.events_after(event)) else {
            return Outcome::Unclear;
        };
        let mut holding = edits
            .iter()
            .enumerate()
            .filter(|(_, edit)| edit.text.as_ref().is_some_and(|text| digest(text) == intended));
        let Some((index, ours)) = holding.next() else {
            return Outcome::Missing;
        };
        if holding.next().is_some() {
            return Outcome::Unclear;
        }
        // the edit directly before ours, when it is newer than the version read
        if let Some(replaced) = edits.get(index + 1) {
            return Outcome::Over(Intervening {
                change: self.number,
                event: Event::Edited,
                actor: replaced.editor.clone(),
                at: replaced.at.clone(),
                kept: replaced.text.is_some(),
            });
        }

        // GitHub stamps the rename and close a write makes no earlier than
        // its edit, so an event before the edit came between the read and
        // the write. An event the write expects in the edit's own second is
        // the write's, unless that second holds more than it made.
        let mut renames = u8::from(doing.renamed);
        let mut closes = u8::from(doing.closed);
        let mut version = event;
        for happened in events {
            let allowance = match happened.event {
                Event::Renamed => Some(&mut renames),
                Event::Closed => Some(&mut closes),
                Event::Reopened | Event::Edited => None,
            };
            let before = happened.at < ours.at;
            if let Some(left) = allowance.filter(|_| !before) {
                if *left > 0 {
                    *left -= 1;
                } else if happened.at == ours.at {
                    return Outcome::Unclear;
                } else {
                    continue;
                }
            } else if happened.at > ours.at {
                continue;
            } else {
                return Outcome::Over(Intervening {
                    change: self.number,
                    event: happened.event,
                    actor: happened.actor.clone(),
                    at: happened.at.clone(),
                    kept: true,
                });
            }
            version = &happened.id;
        }
        Outcome::Landed(format!("{}/{version}", ours.id))
    }
}

// The digest a journal keeps of a body, rather than the body.
pub fn digest(body: &str) -> String {
    Digest::of(body.as_bytes()).to_string()
}
