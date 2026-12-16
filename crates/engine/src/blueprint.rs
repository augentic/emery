//! Reads a complete grammar 12 system specification from the documents committed together in Git.
//!
//! A [`Blueprint`] resolves every contract reference against its own requirements.
//! Unlike a subset of the shared records, it cannot refer to an absent requirement.

mod generated;
mod markdown;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::error::Error as StdError;
use std::fmt::{self, Display, Formatter};

use serde::de::{self, DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use self::generated::emery::spec::types::{Contract, Decision, Requirement, Scenario};
use crate::id::{BadId, numbered_id};

pub const EMERY: u32 = 12;
pub const DOCUMENTS: [&str; 3] = [Requirements::NAME, Design::NAME, Contracts::NAME];

// A complete system specification. Only `read` builds one, so every
// reference in it resolves.
#[derive(Debug)]
pub struct Blueprint {
    requirements: Requirements,
    design: Design,
    contracts: Contracts,
}

// What stands at each document's name under `spec/`.
pub struct Documents<T> {
    pub spec: T,
    pub design: T,
    pub contracts: T,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Requirements {
    emery: Grammar,
    requirements: Vec<Requirement>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    emery: Grammar,
    decisions: Vec<Decision>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Contracts {
    emery: Grammar,
    contracts: Vec<Contract>,
}

// The `emery` stamp of a grammar 12 document, which reads as nothing else.
#[derive(Debug, Clone, Copy)]
struct Grammar;

// One document of a blueprint, committed as `spec/<NAME>`.
trait Part: DeserializeOwned + Serialize {
    const NAME: &'static str;
}

impl Part for Requirements {
    const NAME: &'static str = "spec.json";
}

impl Part for Design {
    const NAME: &'static str = "design.json";
}

impl Part for Contracts {
    const NAME: &'static str = "contracts.json";
}

// Why committed documents read as no blueprint.
#[derive(Debug)]
pub enum Refusal {
    Missing(&'static str),
    Mixed { document: &'static str, stamp: String },
    Malformed { document: &'static str, reason: String },
    BadId { within: Option<String>, id: BadId },
    Duplicate(String),
    Empty { record: String, field: &'static str },
    NoScenario(String),
    NoOutcome(String),
    UnknownRequirement { contract: String, requirement: String },
    RepeatedRequirement { contract: String, requirement: String },
}

impl Blueprint {
    // `None` when no document carries the grammar 12 stamp. Any one stamp
    // requires the whole set, and stamps are checked before presence, so
    // mixed grammars stay unsupported rather than incomplete.
    pub fn read(documents: &Documents<Option<Vec<u8>>>) -> Result<Option<Self>, Refusal> {
        let found = [
            (Requirements::NAME, documents.spec.as_deref()),
            (Design::NAME, documents.design.as_deref()),
            (Contracts::NAME, documents.contracts.as_deref()),
        ];
        let stamps = found.map(|(name, bytes)| (name, bytes.map(|bytes| stamp(name, bytes))));
        if !stamps
            .iter()
            .any(|(_, stamp)| matches!(stamp, Some(Ok(Some(found))) if *found == EMERY))
        {
            return Ok(None);
        }
        for (document, stamp) in stamps {
            match stamp.transpose()? {
                Some(Some(found)) if found == EMERY => {}
                Some(found) => {
                    return Err(Refusal::Mixed {
                        document,
                        stamp: found.map_or_else(|| "(none)".to_owned(), |found| found.to_string()),
                    });
                }
                None => {}
            }
        }

        let blueprint = Self {
            requirements: part(documents.spec.as_deref())?,
            design: part(documents.design.as_deref())?,
            contracts: part(documents.contracts.as_deref())?,
        };
        blueprint.validate()?;
        Ok(Some(blueprint))
    }

    pub const fn requirements(&self) -> &Requirements {
        &self.requirements
    }

    pub const fn design(&self) -> &Design {
        &self.design
    }

    fn validate(&self) -> Result<(), Refusal> {
        let mut requirements = Ids::new("REQ-", None);
        for requirement in &self.requirements.requirements {
            requirements.add(&requirement.id)?;
            requirement.validate()?;
        }

        let mut decisions = Ids::new("ADR-", None);
        for decision in &self.design.decisions {
            decisions.add(&decision.id)?;
            filled(&decision.id, "title", &decision.title)?;
            filled(&decision.id, "context", &decision.context)?;
            filled(&decision.id, "decision", &decision.decision)?;
            for line in &decision.consequences {
                filled(&decision.id, "consequences", line)?;
            }
        }

        let mut contracts = Ids::new("CON-", None);
        for contract in &self.contracts.contracts {
            contracts.add(&contract.id)?;
            contract.validate(&requirements)?;
        }
        Ok(())
    }
}

impl<T> Documents<T> {
    // Reads each document by its name under `spec/`.
    pub fn try_from_fn<E>(mut read: impl FnMut(&'static str) -> Result<T, E>) -> Result<Self, E> {
        Ok(Self {
            spec: read(Requirements::NAME)?,
            design: read(Design::NAME)?,
            contracts: read(Contracts::NAME)?,
        })
    }
}

impl Requirement {
    fn validate(&self) -> Result<(), Refusal> {
        filled(&self.id, "subject", &self.subject)?;
        filled(&self.id, "statement", &self.statement)?;
        if self.scenarios.is_empty() {
            return Err(Refusal::NoScenario(self.id.clone()));
        }
        let mut scenarios = Ids::new("SCN-", Some(&self.id));
        for scenario in &self.scenarios {
            scenarios.add(&scenario.id)?;
            scenario.validate(&self.id)?;
        }
        Ok(())
    }
}

impl Scenario {
    fn validate(&self, requirement: &str) -> Result<(), Refusal> {
        let record = || format!("{requirement}/{}", self.id);
        let filled = |field, text: &str| {
            if text.trim().is_empty() {
                return Err(Refusal::Empty {
                    record: record(),
                    field,
                });
            }
            Ok(())
        };
        filled("name", &self.name)?;
        for condition in &self.given {
            filled("given", condition)?;
        }
        filled("when", &self.when)?;
        if self.then.is_empty() {
            return Err(Refusal::NoOutcome(record()));
        }
        for outcome in &self.then {
            filled("then", outcome)?;
        }
        Ok(())
    }
}

impl Contract {
    fn validate(&self, requirements: &Ids<'_>) -> Result<(), Refusal> {
        filled(&self.id, "name", &self.name)?;
        filled(&self.id, "description", &self.description)?;
        filled(&self.id, "content", &self.content)?;
        let mut seen = BTreeSet::new();
        for id in &self.requirements {
            let (contract, requirement) = (self.id.clone(), id.clone());
            if !requirements.contains(id) {
                return Err(Refusal::UnknownRequirement {
                    contract,
                    requirement,
                });
            }
            if !seen.insert(id) {
                return Err(Refusal::RepeatedRequirement {
                    contract,
                    requirement,
                });
            }
        }
        Ok(())
    }
}

impl Refusal {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Missing(_) => "spec-incomplete",
            Self::Mixed { .. } => "spec-unsupported",
            Self::Malformed { .. }
            | Self::BadId { .. }
            | Self::Duplicate(_)
            | Self::Empty { .. }
            | Self::NoScenario(_)
            | Self::NoOutcome(_)
            | Self::UnknownRequirement { .. }
            | Self::RepeatedRequirement { .. } => "spec-malformed",
        }
    }
}

impl Display for Refusal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(document) => write!(f, "`{document}` is missing"),
            Self::Mixed { document, stamp } => write!(
                f,
                "`{document}` has emery stamp {stamp}; all documents must carry grammar {EMERY}"
            ),
            Self::Malformed { document, reason } => {
                write!(f, "`{document}` is not a grammar {EMERY} document: {reason}")
            }
            Self::BadId {
                within: Some(within),
                id,
            } => write!(f, "`{within}`: {id}"),
            Self::BadId { within: None, id } => write!(f, "{id}"),
            Self::Duplicate(record) => write!(f, "`{record}` occurs more than once"),
            Self::Empty { record, field } => write!(f, "`{record}` has an empty `{field}`"),
            Self::NoScenario(requirement) => write!(f, "`{requirement}` states no scenario"),
            Self::NoOutcome(scenario) => write!(f, "`{scenario}` states no outcome"),
            Self::UnknownRequirement {
                contract,
                requirement,
            } => {
                write!(f, "`{contract}` names unknown requirement `{requirement}`")
            }
            Self::RepeatedRequirement {
                contract,
                requirement,
            } => {
                write!(f, "`{contract}` names requirement `{requirement}` more than once")
            }
        }
    }
}

impl StdError for Refusal {}

impl Serialize for Grammar {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(EMERY)
    }
}

impl<'de> Deserialize<'de> for Grammar {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match u32::deserialize(deserializer)? {
            EMERY => Ok(Self),
            other => Err(de::Error::custom(format!("emery stamp {other} is not grammar {EMERY}"))),
        }
    }
}

// The record IDs of one kind, each in its canonical spelling and used once.
// Scenario IDs are scoped to their requirement, which `within` names.
struct Ids<'a> {
    prefix: &'static str,
    within: Option<&'a str>,
    seen: BTreeSet<&'a str>,
}

impl<'a> Ids<'a> {
    const fn new(prefix: &'static str, within: Option<&'a str>) -> Self {
        Self {
            prefix,
            within,
            seen: BTreeSet::new(),
        }
    }

    fn add(&mut self, id: &'a str) -> Result<(), Refusal> {
        if let Err(bad) = numbered_id(id, self.prefix) {
            return Err(Refusal::BadId {
                within: self.within.map(str::to_owned),
                id: bad,
            });
        }
        if !self.seen.insert(id) {
            let record =
                self.within.map_or_else(|| id.to_owned(), |within| format!("{within}/{id}"));
            return Err(Refusal::Duplicate(record));
        }
        Ok(())
    }

    fn contains(&self, id: &str) -> bool {
        self.seen.contains(id)
    }
}

// The document's stamp as found, `None` where the object has none.
fn stamp(document: &'static str, bytes: &[u8]) -> Result<Option<Value>, Refusal> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(mut fields)) => Ok(fields.remove("emery")),
        Ok(_) => Err(Refusal::Malformed {
            document,
            reason: "not a JSON object".to_owned(),
        }),
        Err(error) => Err(Refusal::Malformed {
            document,
            reason: error.to_string(),
        }),
    }
}

// Serde reads a record from a JSON array of its fields in order. Comparing
// the typed document with the JSON it came from refuses that form, and any
// other the typed document would not write back.
fn part<T: Part>(bytes: Option<&[u8]>) -> Result<T, Refusal> {
    let malformed = |reason: String| Refusal::Malformed {
        document: T::NAME,
        reason,
    };
    let bytes = bytes.ok_or(Refusal::Missing(T::NAME))?;
    let typed: T = serde_json::from_slice(bytes).map_err(|error| malformed(error.to_string()))?;
    let found: Value =
        serde_json::from_slice(bytes).map_err(|error| malformed(error.to_string()))?;
    let written = serde_json::to_value(&typed).map_err(|error| malformed(error.to_string()))?;
    if written != found {
        return Err(malformed("every record must be a JSON object of named fields".to_owned()));
    }
    Ok(typed)
}

fn filled(record: &str, field: &'static str, text: &str) -> Result<(), Refusal> {
    if text.trim().is_empty() {
        return Err(Refusal::Empty {
            record: record.to_owned(),
            field,
        });
    }
    Ok(())
}
