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

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Companion, Pair, Refusal};
    use crate::revision::{AdrId, ReqId};

    const CURRENT_SPEC: &[u8] =
        include_bytes!("../../../design/order-export/current/spec/spec.json");
    const CURRENT_DESIGN: &[u8] =
        include_bytes!("../../../design/order-export/current/spec/design.json");
    const PROPOSED_SPEC: &[u8] = include_bytes!("../../../design/order-export/proposed/spec.json");
    const PROPOSED_DESIGN: &[u8] =
        include_bytes!("../../../design/order-export/proposed/design.json");

    fn value(bytes: &[u8]) -> Value {
        serde_json::from_slice(bytes).expect("fixture JSON")
    }

    fn read(spec: &Value, design: &Value) -> Result<Option<Pair>, Refusal> {
        let spec = serde_json::to_vec(spec).expect("spec JSON");
        let design = serde_json::to_vec(design).expect("design JSON");
        Pair::read(Some(&spec), Some(&design))
    }

    fn refusal(spec: &Value, design: &Value) -> Refusal {
        read(spec, design).expect_err("the pair is refused")
    }

    fn req(text: &str) -> ReqId {
        text.parse().expect("requirement id")
    }

    fn adr(text: &str) -> AdrId {
        text.parse().expect("decision id")
    }

    fn round_trip(spec: &[u8], design: &[u8]) {
        let pair = Pair::read(Some(spec), Some(design)).expect("reads").expect("a pair");
        let [(Companion::Spec, spec_out), (Companion::Design, design_out)] =
            pair.documents().expect("writes")
        else {
            panic!("documents are spec, then design");
        };
        assert_eq!(spec_out.as_bytes(), spec);
        assert_eq!(design_out.as_bytes(), design);
    }

    #[test]
    fn current_pair() {
        round_trip(CURRENT_SPEC, CURRENT_DESIGN);
    }

    #[test]
    fn proposed_pair() {
        round_trip(PROPOSED_SPEC, PROPOSED_DESIGN);
    }

    #[test]
    fn empty_pair() {
        round_trip(
            b"{\n  \"emery\": 11,\n  \"requirements\": []\n}\n",
            b"{\n  \"emery\": 11,\n  \"decisions\": []\n}\n",
        );
    }

    #[test]
    fn absent_pair() {
        assert_eq!(Pair::read(None, None), Ok(None));
    }

    #[test]
    fn missing_spec() {
        assert_eq!(
            Pair::read(None, Some(CURRENT_DESIGN)),
            Err(Refusal::MissingCompanion(Companion::Spec))
        );
    }

    #[test]
    fn missing_design() {
        assert_eq!(
            Pair::read(Some(CURRENT_SPEC), None),
            Err(Refusal::MissingCompanion(Companion::Design))
        );
    }

    #[test]
    fn cross_cutting() {
        let mut design = value(CURRENT_DESIGN);
        design["decisions"][0]["requirements"] = json!([]);
        let pair = read(&value(CURRENT_SPEC), &design).expect("reads").expect("a pair");
        assert_eq!(pair.design.decisions[0].requirements, []);
    }

    // A decision governing a retired requirement and a survivor stands once
    // it names only the survivor.
    #[test]
    fn survivor() {
        let mut design = value(CURRENT_DESIGN);
        design["decisions"][0]["requirements"] = json!(["REQ-001", "REQ-002"]);
        read(&value(CURRENT_SPEC), &design).expect("both requirements are stated");

        design["decisions"][0]["requirements"] = json!(["REQ-002"]);
        read(&value(PROPOSED_SPEC), &design).expect("the survivor is stated");
    }

    #[test]
    fn dangling_requirement() {
        let mut design = value(CURRENT_DESIGN);
        design["decisions"][0]["requirements"] = json!(["REQ-001", "REQ-002"]);
        assert_eq!(
            refusal(&value(PROPOSED_SPEC), &design),
            Refusal::UnknownRequirement {
                decision: adr("ADR-001"),
                requirement: req("REQ-001"),
            }
        );
    }

    #[test]
    fn unknown_grammar() {
        for (stamp, found) in
            [(None, "(none)"), (Some(json!(12)), "12"), (Some(json!("11")), "\"11\"")]
        {
            let mut spec = value(CURRENT_SPEC);
            let mut design = value(CURRENT_DESIGN);
            for document in [&mut spec, &mut design] {
                match &stamp {
                    Some(stamp) => document["emery"] = stamp.clone(),
                    None => {
                        document.as_object_mut().expect("object").remove("emery");
                    }
                }
            }
            assert_eq!(refusal(&spec, &design), Refusal::UnknownGrammar(found.to_owned()));
        }
    }

    #[test]
    fn legacy_grammar() {
        let spec = json!({ "emery": 10, "parent": null, "preamble": [], "requirements": [] });
        let design = json!({ "emery": 10, "parent": null, "preamble": [], "sections": [] });
        assert_eq!(refusal(&spec, &design), Refusal::Legacy);
    }

    #[test]
    fn mixed_grammar() {
        let mut design = value(CURRENT_DESIGN);
        design["emery"] = json!(10);
        assert_eq!(
            refusal(&value(CURRENT_SPEC), &design),
            Refusal::MixedGrammar {
                spec: "11".to_owned(),
                design: "10".to_owned(),
            }
        );
    }

    #[test]
    fn not_json() {
        let refused = Pair::read(Some(b"{"), Some(CURRENT_DESIGN)).expect_err("refused");
        assert!(matches!(
            refused,
            Refusal::Malformed {
                companion: Companion::Spec,
                ..
            }
        ));
    }

    // Grammar 10 names each scenario; grammar 11 does not.
    #[test]
    fn unknown_field() {
        let mut spec = value(CURRENT_SPEC);
        spec["requirements"][0]["scenarios"][0]["name"] = json!("downloads CSV");
        assert!(matches!(
            refusal(&spec, &value(CURRENT_DESIGN)),
            Refusal::Malformed {
                companion: Companion::Spec,
                ..
            }
        ));
    }

    #[test]
    fn duplicate_requirement() {
        let mut spec = value(PROPOSED_SPEC);
        let first = spec["requirements"][0].clone();
        spec["requirements"].as_array_mut().expect("array").push(first);
        assert_eq!(
            refusal(&spec, &value(PROPOSED_DESIGN)),
            Refusal::DuplicateRequirement(req("REQ-002"))
        );
    }

    #[test]
    fn duplicate_decision() {
        let mut design = value(PROPOSED_DESIGN);
        let first = design["decisions"][0].clone();
        design["decisions"].as_array_mut().expect("array").push(first);
        assert_eq!(
            refusal(&value(PROPOSED_SPEC), &design),
            Refusal::DuplicateDecision(adr("ADR-001"))
        );
    }

    #[test]
    fn no_scenario() {
        let mut spec = value(PROPOSED_SPEC);
        spec["requirements"][1]["scenarios"] = json!([]);
        assert_eq!(refusal(&spec, &value(PROPOSED_DESIGN)), Refusal::NoScenario(req("REQ-003")));
    }

    #[test]
    fn empty_text() {
        let mut spec = value(PROPOSED_SPEC);
        spec["requirements"][0]["statement"] = json!("  ");
        assert_eq!(
            refusal(&spec, &value(PROPOSED_DESIGN)),
            Refusal::EmptyText {
                record: "REQ-002".to_owned(),
                field: "statement",
            }
        );

        let mut design = value(PROPOSED_DESIGN);
        design["decisions"][0]["context"] = json!("");
        assert_eq!(
            refusal(&value(PROPOSED_SPEC), &design),
            Refusal::EmptyText {
                record: "ADR-001".to_owned(),
                field: "context",
            }
        );
    }

    #[test]
    fn bad_route() {
        for (key, text) in [("method", "get"), ("method", "FETCH"), ("path", "orders/export/json")]
        {
            let mut spec = value(PROPOSED_SPEC);
            spec["requirements"][0]["trigger"]["http"][key] = json!(text);
            assert!(
                matches!(
                    refusal(&spec, &value(PROPOSED_DESIGN)),
                    Refusal::BadTrigger { requirement, .. } if requirement == req("REQ-002")
                ),
                "{key} `{text}` is refused"
            );
        }
    }

    // A field the trigger grammar does not hold would be dropped on write.
    #[test]
    fn unknown_trigger_field() {
        for trigger in [
            json!({ "http": { "method": "GET", "path": "/orders/export/json", "query": "all" } }),
            json!({ "http": { "method": "GET", "path": "/orders/export/json" }, "message": "x" }),
        ] {
            let mut spec = value(PROPOSED_SPEC);
            spec["requirements"][0]["trigger"] = trigger.clone();
            assert!(
                matches!(
                    refusal(&spec, &value(PROPOSED_DESIGN)),
                    Refusal::Malformed {
                        companion: Companion::Spec,
                        ..
                    }
                ),
                "{trigger} is refused"
            );
        }
    }

    #[test]
    fn bad_message() {
        let mut spec = value(PROPOSED_SPEC);
        spec["requirements"][0]["trigger"] = json!({ "message": "two words" });
        assert!(matches!(
            refusal(&spec, &value(PROPOSED_DESIGN)),
            Refusal::BadTrigger { requirement, .. } if requirement == req("REQ-002")
        ));
    }

    #[test]
    fn projection() {
        let pair =
            Pair::read(Some(PROPOSED_SPEC), Some(PROPOSED_DESIGN)).expect("reads").expect("a pair");
        assert_eq!(
            pair.spec.to_string(),
            "# Specification

### Requirement: orders.export-json

ID: REQ-002
Route: GET /orders/export/json

An authorized operator can download their visible orders as JSON and see how many were included.

#### Scenario 1

- **GIVEN** an operator has export permission
- **WHEN** the operator downloads the JSON export
- **THEN** they receive their visible orders as JSON

#### Scenario 2

- **GIVEN** an operator has export permission
- **GIVEN** two orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains those two orders and reports a count of 2

#### Scenario 3

- **GIVEN** an operator has export permission
- **GIVEN** no orders are visible to them
- **WHEN** the operator downloads the JSON export
- **THEN** it contains no orders and reports a count of 0

### Requirement: orders.export-permission

ID: REQ-003

Only an operator with export permission may download an order export.

#### Scenario 1

- **GIVEN** an operator does not have export permission
- **WHEN** the operator requests an order export
- **THEN** the request is denied without disclosing any orders
"
        );
        assert_eq!(
            pair.design.to_string(),
            "# Design

## ADR-001: JSON order export response

Requirements: [REQ-002]

### Context

Clients consume the orders included in a single export.

### Decision

Return a JSON object with an orders array and an integer orderCount alongside it. Set orderCount to the number of entries in that array.
"
        );
    }
}
