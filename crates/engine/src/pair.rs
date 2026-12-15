//! Defines the grammar 11 document pair: behaviour and design decisions.
//!
//! A [`Pair`] holds a [`Spec`] of requirements and a [`Design`] of
//! architecture decision records, read from the bytes of `spec/spec.json`
//! and `spec/design.json` and written back as canonical JSON.
//!
//! - Reading accepts only a complete, valid grammar 11 pair; anything else is
//!   a [`Refusal`], never an empty pair.
//! - Markdown is a `Display` projection and is never parsed back.
//! - `specify` stages the proposed pair; `show spec` and `show design` read
//!   the pair a target holds.
//! - [`Changes`] is what a proposed pair adds, changes, or retires against
//!   the pair it was drafted over; `specify` stages a proposal only when it
//!   is not empty, and `show amendment` renders it.

pub mod bound;
mod change;
mod design;
mod spec;

use std::collections::BTreeSet;
use std::error::Error as StdError;
use std::fmt::{self, Display, Formatter};

use anyhow::Context;
use emery_adapter::{Route, Trigger};
use omnia_sdk::Error;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub use self::change::{Change, Changes, Operation, Summary};
pub use self::design::{Decision, Design};
pub use self::spec::{Requirement, Scenario, Spec};
use crate::revision::{AdrId, ReqId};

// The grammar the pair is written and read under.
pub const EMERY: u32 = 11;

// The grammar of today's three-document revision, refused as legacy rather
// than as unknown: such a target is never adopted as a pair directly.
const LEGACY: u32 = 10;

// The specification and design committed together beside the code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub spec: Spec,
    pub design: Design,
}

impl Pair {
    // The pair a new target starts from: no requirement and no decision.
    pub const fn empty() -> Self {
        Self {
            spec: Spec {
                emery: EMERY,
                requirements: Vec::new(),
            },
            design: Design {
                emery: EMERY,
                decisions: Vec::new(),
            },
        }
    }

    // The pair of `spec` and `design`, held to the rules a read holds a
    // pair to: one stamp, unique ids, filled records, and links that name
    // stated requirements.
    pub fn new(spec: Spec, design: Design) -> Result<Self, Refusal> {
        let pair = Self { spec, design };
        if pair.spec.emery != EMERY || pair.design.emery != EMERY {
            return Err(Refusal::MixedGrammar {
                spec: pair.spec.emery.to_string(),
                design: pair.design.emery.to_string(),
            });
        }
        pair.validate()?;
        Ok(pair)
    }

    // Reads the pair from each document's bytes, `None` where the document
    // is absent. Neither present is no pair; one alone is a missing
    // companion. Checks run in order: presence, JSON, the grammar stamps,
    // the shape, then the records and their links, refusing at the first
    // failure.
    pub fn read(spec: Option<&[u8]>, design: Option<&[u8]>) -> Result<Option<Self>, Refusal> {
        let (spec, design) = match (spec, design) {
            (None, None) => return Ok(None),
            (Some(_), None) => return Err(Refusal::MissingCompanion(Companion::Design)),
            (None, Some(_)) => return Err(Refusal::MissingCompanion(Companion::Spec)),
            (Some(spec), Some(design)) => (spec, design),
        };

        // json, then the stamps, before the shape
        let spec = json(spec, Companion::Spec)?;
        let design = json(design, Companion::Design)?;
        grammar(spec.get("emery"), design.get("emery"))?;

        let pair = Self {
            spec: shape(spec, Companion::Spec)?,
            design: shape(design, Companion::Design)?,
        };
        pair.validate()?;
        Ok(Some(pair))
    }

    // The two documents as canonical JSON, pretty-printed in declaration
    // order with one trailing newline: the bytes stored and committed.
    pub fn documents(&self) -> Result<[(Companion, String); 2], Error> {
        Ok([
            (Companion::Spec, canonical(&self.spec, Companion::Spec)?),
            (Companion::Design, canonical(&self.design, Companion::Design)?),
        ])
    }

    fn validate(&self) -> Result<(), Refusal> {
        // requirements
        let mut stated = BTreeSet::new();
        for requirement in &self.spec.requirements {
            if !stated.insert(requirement.id) {
                return Err(Refusal::DuplicateRequirement(requirement.id));
            }
            requirement.validate()?;
        }

        // decisions and their links
        let mut decided = BTreeSet::new();
        for decision in &self.design.decisions {
            if !decided.insert(decision.id) {
                return Err(Refusal::DuplicateDecision(decision.id));
            }
            decision.validate()?;
            if let Some(&requirement) = decision.requirements.iter().find(|id| !stated.contains(id))
            {
                return Err(Refusal::UnknownRequirement {
                    decision: decision.id,
                    requirement,
                });
            }
        }
        Ok(())
    }
}

// One of the pair's two documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Companion {
    Spec,
    Design,
}

impl Display for Companion {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Spec => "spec.json",
            Self::Design => "design.json",
        })
    }
}

// Why bytes do not read as a grammar 11 pair, one case per kind of target
// #418's adoption policy names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    // The companion named is absent while the other document is present.
    MissingCompanion(Companion),
    // The two documents carry different stamps, each as found.
    MixedGrammar { spec: String, design: String },
    // Both documents are stamped with today's grammar 10.
    Legacy,
    // Both documents carry the same stamp, which is neither 11 nor 10.
    UnknownGrammar(String),
    // The document is not JSON, or not the grammar 11 shape.
    Malformed { companion: Companion, reason: String },
    // A text field holds nothing but whitespace.
    EmptyText { record: String, field: &'static str },
    DuplicateRequirement(ReqId),
    DuplicateDecision(AdrId),
    // A decision names a requirement the specification lacks.
    UnknownRequirement { decision: AdrId, requirement: ReqId },
    // A requirement states no observable scenario.
    NoScenario(ReqId),
    // A requirement's trigger is outside the route or message grammar.
    BadTrigger { requirement: ReqId, reason: String },
}

impl Display for Refusal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCompanion(companion) => {
                write!(f, "`{companion}` is missing beside its companion document")
            }
            Self::MixedGrammar { spec, design } => write!(
                f,
                "`spec.json` is stamped emery grammar {spec} and `design.json` {design}; a pair \
                 shares one grammar"
            ),
            Self::Legacy => write!(
                f,
                "the documents are emery grammar {LEGACY}, which is never read as grammar {EMERY}"
            ),
            Self::UnknownGrammar(stamp) => {
                write!(f, "the documents are stamped emery grammar {stamp}; this reads {EMERY}")
            }
            Self::Malformed { companion, reason } => {
                write!(f, "`{companion}` is not a grammar {EMERY} document: {reason}")
            }
            Self::EmptyText { record, field } => write!(f, "`{record}` has an empty `{field}`"),
            Self::DuplicateRequirement(id) => write!(f, "`{id}` is stated more than once"),
            Self::DuplicateDecision(id) => write!(f, "`{id}` is decided more than once"),
            Self::UnknownRequirement {
                decision,
                requirement,
            } => write!(
                f,
                "`{decision}` applies to `{requirement}`, which the specification does not state"
            ),
            Self::NoScenario(id) => write!(f, "`{id}` states no scenario"),
            Self::BadTrigger { requirement, reason } => {
                write!(f, "`{requirement}` has a trigger that {reason}")
            }
        }
    }
}

impl Refusal {
    // The recovery code a refusal reaches the operator under: one per kind
    // of target the adoption policy names.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MissingCompanion(_) => "spec-incomplete",
            Self::MixedGrammar { .. } | Self::UnknownGrammar(_) => "spec-unsupported",
            Self::Legacy => "spec-legacy",
            Self::Malformed { .. }
            | Self::EmptyText { .. }
            | Self::DuplicateRequirement(_)
            | Self::DuplicateDecision(_)
            | Self::UnknownRequirement { .. }
            | Self::NoScenario(_)
            | Self::BadTrigger { .. } => "spec-malformed",
        }
    }
}

impl StdError for Refusal {}

// A text field that must hold more than whitespace.
fn filled(text: &str, record: impl Display, field: &'static str) -> Result<(), Refusal> {
    if text.trim().is_empty() {
        return Err(Refusal::EmptyText {
            record: record.to_string(),
            field,
        });
    }
    Ok(())
}

// A trigger holds when it reads back to itself through the grammar that
// binds it: `Route` deserialises without that check.
fn trigger_reason(trigger: &Trigger) -> Option<String> {
    let read = match trigger {
        Trigger::Http(route) => {
            Route::parse(&route.to_string()).map(Trigger::Http).map_err(|bad| bad.to_string())
        }
        Trigger::Message(name) => Trigger::message(name).map_err(|bad| bad.to_string()),
    };
    match read {
        Ok(read) if read == *trigger => None,
        Ok(read) => Some(format!("`{trigger}` reads as `{read}`")),
        Err(reason) => Some(format!("`{trigger}` {reason}")),
    }
}

fn json(bytes: &[u8], companion: Companion) -> Result<Value, Refusal> {
    serde_json::from_slice(bytes).map_err(|error| Refusal::Malformed {
        companion,
        reason: error.to_string(),
    })
}

// Both stamps must be the pair's grammar, compared as found so `11.0` or
// `"11"` is no stamp of it.
fn grammar(spec: Option<&Value>, design: Option<&Value>) -> Result<(), Refusal> {
    let found = |value: Option<&Value>| value.map_or_else(|| "(none)".to_owned(), Value::to_string);
    if spec != design {
        return Err(Refusal::MixedGrammar {
            spec: found(spec),
            design: found(design),
        });
    }
    match spec.and_then(Value::as_u64) {
        Some(stamp) if stamp == u64::from(EMERY) => Ok(()),
        Some(stamp) if stamp == u64::from(LEGACY) => Err(Refusal::Legacy),
        _ => Err(Refusal::UnknownGrammar(found(spec))),
    }
}

fn shape<T: DeserializeOwned>(value: Value, companion: Companion) -> Result<T, Refusal> {
    serde_json::from_value(value).map_err(|error| Refusal::Malformed {
        companion,
        reason: error.to_string(),
    })
}

fn canonical<T: Serialize>(document: &T, companion: Companion) -> Result<String, Error> {
    let mut text = serde_json::to_string_pretty(document)
        .with_context(|| format!("`{companion}` does not serialise"))?;
    text.push('\n');
    Ok(text)
}
