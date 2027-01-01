//! Reads, writes and compares a target's system specification, the three documents under `spec/`.
//!
//! A [`Blueprint`] holds requirements (`spec.json`), decisions
//! (`design.json`) and contracts (`contracts.json`). Every contract
//! reference in it resolves against its own requirements: only
//! [`Blueprint::read`] and [`Blueprint::new`] build one, and both hold it to
//! the same rules.
//!
//! - A document is the format or malformed. An unknown field, such as a
//!   format version, or a field given twice refuses the whole
//!   specification.
//! - [`Blueprint::laid_out`] holds documents to the one layout Emery writes.
//!   Reading one in any layout is not the same as accepting it as a base.
//! - Markdown is a `Display` projection and is never parsed back.
//! - [`Changes`] is what a proposed specification adds, changes, or retires
//!   against the one it was drafted over, derived by record id and never
//!   stored.

mod change;
mod markdown;

use std::collections::BTreeSet;
use std::error::Error as StdError;
use std::fmt::{self, Display, Formatter};

use emery_adapter::spec::{
    Contract, Decision, MalformedExample, Requirement, Scenario, Specification,
};
use omnia_sdk::Error;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub use self::change::{Change, Changes, Operation, Summary};
use crate::document::{canonical, exact, laid_out};
use crate::id::{BadId, numbered_id};

// The names of the three documents under `spec/`, in the order a specification holds them.
pub const DOCUMENTS: [&str; 3] = [Requirements::NAME, Design::NAME, Contracts::NAME];

// A complete system specification. Only `read` and `new` build one, so
// every reference in it resolves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blueprint {
    requirements: Requirements,
    design: Design,
    contracts: Contracts,
}

// What stands at each document's name under `spec/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Documents<T> {
    pub spec: T,
    pub design: T,
    pub contracts: T,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Requirements {
    requirements: Vec<Requirement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    decisions: Vec<Decision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Contracts {
    contracts: Vec<Contract>,
}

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

// A record a specification holds under a permanent ID of its kind.
pub trait Record: Clone + PartialEq {
    // What every ID of the kind starts with.
    const PREFIX: &'static str;

    fn id(&self) -> &str;

    fn id_mut(&mut self) -> &mut String;

    // What the record is about: a requirement's subject, a decision's title
    // or a contract's name.
    fn headline(&self) -> &str;
}

impl Record for Requirement {
    const PREFIX: &'static str = "REQ-";

    fn id(&self) -> &str {
        &self.id
    }

    fn headline(&self) -> &str {
        &self.subject
    }

    fn id_mut(&mut self) -> &mut String {
        &mut self.id
    }
}

impl Record for Decision {
    const PREFIX: &'static str = "ADR-";

    fn id(&self) -> &str {
        &self.id
    }

    fn headline(&self) -> &str {
        &self.title
    }

    fn id_mut(&mut self) -> &mut String {
        &mut self.id
    }
}

impl Record for Contract {
    const PREFIX: &'static str = "CON-";

    fn id(&self) -> &str {
        &self.id
    }

    fn headline(&self) -> &str {
        &self.name
    }

    fn id_mut(&mut self) -> &mut String {
        &mut self.id
    }
}

// Why documents read as no blueprint.
#[derive(Debug)]
pub enum Refusal {
    Missing(&'static str),
    Malformed { document: &'static str, reason: String },
    BadId { within: Option<String>, id: BadId },
    Duplicate(String),
    Empty { record: String, field: &'static str },
    NoScenario(String),
    NoOutcome(String),
    UnknownRequirement { contract: String, requirement: String },
    RepeatedRequirement { contract: String, requirement: String },
    Example(MalformedExample),
}

impl Blueprint {
    // The specification a new target starts from: three empty lists.
    pub const fn empty() -> Self {
        Self {
            requirements: Requirements {
                requirements: Vec::new(),
            },
            design: Design {
                decisions: Vec::new(),
            },
            contracts: Contracts {
                contracts: Vec::new(),
            },
        }
    }

    // The specification of these records, held to the rules a read holds
    // one to.
    pub fn new(
        requirements: Vec<Requirement>, decisions: Vec<Decision>, contracts: Vec<Contract>,
    ) -> Result<Self, Refusal> {
        let blueprint = Self {
            requirements: Requirements { requirements },
            design: Design { decisions },
            contracts: Contracts { contracts },
        };
        blueprint.validate()?;
        Ok(blueprint)
    }

    // `None` when no document stands; any one requires the whole set.
    // Documents are read in order, each refused at the first failure.
    pub fn read(documents: Documents<Option<&[u8]>>) -> Result<Option<Self>, Refusal> {
        if documents.spec.is_none() && documents.design.is_none() && documents.contracts.is_none() {
            return Ok(None);
        }
        let blueprint = Self {
            requirements: part(documents.spec)?,
            design: part(documents.design)?,
            contracts: part(documents.contracts)?,
        };
        blueprint.validate()?;
        Ok(Some(blueprint))
    }

    // Refuses a document whose bytes, those this specification was read
    // from, are not what `documents` writes of it.
    pub fn laid_out(&self, documents: Documents<&[u8]>) -> Result<(), Refusal> {
        layout(&self.requirements, documents.spec)?;
        layout(&self.design, documents.design)?;
        layout(&self.contracts, documents.contracts)
    }

    pub fn requirements(&self) -> &[Requirement] {
        &self.requirements.requirements
    }

    pub fn decisions(&self) -> &[Decision] {
        &self.design.decisions
    }

    pub fn contracts(&self) -> &[Contract] {
        &self.contracts.contracts
    }

    // The ids of the requirements no id in `proven` names, in id order:
    // those a report lists as unproven.
    pub fn unproven<'a>(&self, proven: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let proven: BTreeSet<&str> = proven.into_iter().collect();
        let mut ids: Vec<&str> = self
            .requirements()
            .iter()
            .map(|requirement| requirement.id.as_str())
            .filter(|id| !proven.contains(id))
            .collect();
        ids.sort_unstable_by_key(|id| change::key(id));
        ids.into_iter().map(str::to_owned).collect()
    }

    // The specification document, for its projection.
    pub const fn spec(&self) -> &Requirements {
        &self.requirements
    }

    // The design document, for its projection.
    pub const fn design(&self) -> &Design {
        &self.design
    }

    // The contracts document, for its projection.
    pub const fn contract_document(&self) -> &Contracts {
        &self.contracts
    }

    // The three lists as a target adapter's assignment carries them.
    pub fn into_specification(self) -> Specification {
        Specification {
            requirements: self.requirements.requirements,
            decisions: self.design.decisions,
            contracts: self.contracts.contracts,
        }
    }

    // The three documents as canonical JSON, pretty-printed in declaration
    // order with one trailing newline: the bytes stored and committed.
    pub fn documents(&self) -> Result<Documents<String>, Error> {
        Ok(Documents {
            spec: canonical(&self.requirements, Requirements::NAME)?,
            design: canonical(&self.design, Design::NAME)?,
            contracts: canonical(&self.contracts, Contracts::NAME)?,
        })
    }

    fn validate(&self) -> Result<(), Refusal> {
        let mut requirements = Ids::new(Requirement::PREFIX, None);
        for requirement in self.requirements() {
            requirements.add(&requirement.id)?;
            validate_requirement(requirement)?;
        }

        let mut decisions = Ids::new(Decision::PREFIX, None);
        for decision in self.decisions() {
            decisions.add(&decision.id)?;
            validate_decision(decision)?;
        }

        let mut contracts = Ids::new(Contract::PREFIX, None);
        for contract in self.contracts() {
            contracts.add(&contract.id)?;
            validate_contract(contract, |id| requirements.contains(id))?;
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

    // Each document beside its name, in the order a specification holds them.
    pub const fn named(&self) -> [(&'static str, &T); 3] {
        [
            (Requirements::NAME, &self.spec),
            (Design::NAME, &self.design),
            (Contracts::NAME, &self.contracts),
        ]
    }

    // Each document borrowed, as `[T; N]::each_ref` borrows an array's.
    pub const fn each_ref(&self) -> Documents<&T> {
        Documents {
            spec: &self.spec,
            design: &self.design,
            contracts: &self.contracts,
        }
    }

    pub fn map<U>(self, mut f: impl FnMut(T) -> U) -> Documents<U> {
        Documents {
            spec: f(self.spec),
            design: f(self.design),
            contracts: f(self.contracts),
        }
    }
}

impl Refusal {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Missing(_) => "spec-incomplete",
            Self::Malformed { .. }
            | Self::BadId { .. }
            | Self::Duplicate(_)
            | Self::Empty { .. }
            | Self::NoScenario(_)
            | Self::NoOutcome(_)
            | Self::UnknownRequirement { .. }
            | Self::RepeatedRequirement { .. }
            | Self::Example(_) => "spec-malformed",
        }
    }
}

impl Display for Refusal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(document) => write!(f, "`{document}` is missing"),
            Self::Malformed { document, reason } => {
                write!(f, "`{document}` is not a specification document: {reason}")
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
            Self::Example(malformed) => write!(f, "{malformed}"),
        }
    }
}

impl StdError for Refusal {}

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

fn part<T: Part>(bytes: Option<&[u8]>) -> Result<T, Refusal> {
    let bytes = bytes.ok_or(Refusal::Missing(T::NAME))?;
    exact(bytes).map_err(|reason| Refusal::Malformed {
        document: T::NAME,
        reason,
    })
}

fn layout<T: Part>(document: &T, bytes: &[u8]) -> Result<(), Refusal> {
    laid_out(document, bytes).map_err(|reason| Refusal::Malformed {
        document: T::NAME,
        reason,
    })
}

// The rules below hold a record whatever holds it: a whole specification or
// the records a change request affects. Its own ID is the holder's to check,
// and so is which requirement IDs a contract may name (`known`).
pub fn validate_requirement(requirement: &Requirement) -> Result<(), Refusal> {
    filled(&requirement.id, "subject", &requirement.subject)?;
    filled(&requirement.id, "statement", &requirement.statement)?;
    if requirement.scenarios.is_empty() {
        return Err(Refusal::NoScenario(requirement.id.clone()));
    }
    let mut scenarios = Ids::new("SCN-", Some(&requirement.id));
    for scenario in &requirement.scenarios {
        scenarios.add(&scenario.id)?;
        validate_scenario(scenario, &requirement.id)?;
    }
    Ok(())
}

fn validate_scenario(scenario: &Scenario, requirement: &str) -> Result<(), Refusal> {
    let record = || format!("{requirement}/{}", scenario.id);
    let filled = |field, text: &str| {
        if text.trim().is_empty() {
            return Err(Refusal::Empty {
                record: record(),
                field,
            });
        }
        Ok(())
    };
    filled("name", &scenario.name)?;
    for condition in &scenario.given {
        filled("given", condition)?;
    }
    filled("when", &scenario.when)?;
    if scenario.then.is_empty() {
        return Err(Refusal::NoOutcome(record()));
    }
    for outcome in &scenario.then {
        filled("then", outcome)?;
    }
    Ok(())
}

pub fn validate_decision(decision: &Decision) -> Result<(), Refusal> {
    filled(&decision.id, "title", &decision.title)?;
    filled(&decision.id, "context", &decision.context)?;
    filled(&decision.id, "decision", &decision.decision)?;
    for line in &decision.consequences {
        filled(&decision.id, "consequences", line)?;
    }
    Ok(())
}

pub fn validate_contract(contract: &Contract, known: impl Fn(&str) -> bool) -> Result<(), Refusal> {
    filled(&contract.id, "name", &contract.name)?;
    filled(&contract.id, "description", &contract.description)?;
    filled(&contract.id, "content", &contract.content)?;
    let mut seen = BTreeSet::new();
    for id in &contract.requirements {
        if !known(id) {
            return Err(Refusal::UnknownRequirement {
                contract: contract.id.clone(),
                requirement: id.clone(),
            });
        }
        if !seen.insert(id) {
            return Err(Refusal::RepeatedRequirement {
                contract: contract.id.clone(),
                requirement: id.clone(),
            });
        }
    }
    contract.example().map_err(Refusal::Example)?;
    Ok(())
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
