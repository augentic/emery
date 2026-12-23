//! Records supplied to a target adapter and returned by its metadata export.

use std::fmt::{self, Display, Formatter};

use serde::{Deserialize, Serialize};

use crate::spec::{Contract, Decision, Requirement, Scenario, Specification};
use crate::target::{Failure, Report, Verdict};

/// What the engine asks a target adapter to do in the lent tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Task {
    /// Scaffold the layout's initial files the tree lacks; a held file stands.
    ///
    /// Put once before a new target's first build, with no model turn
    /// expected.
    Init,
    /// Implement the assignment in the tree: code and tests, never `spec/`.
    ///
    /// A first build gets no `failures`. A run repairs one verdict that did
    /// not pass: the repair's tree is a fresh one at the base holding what
    /// the failed build wrote, and `failures` holds why that verdict did not
    /// pass ([`Verdict::failures`]).
    Build {
        /// The assignment to build.
        assignment: Assignment,
        /// Why the previous attempt's verdict did not pass; empty on a first build.
        failures: Vec<Failure>,
    },
    /// Run the checks the assignment needs over a clean copy of the candidate
    /// commit the engine made of the build, without changing it, and answer
    /// one result per check.
    Verify(Assignment),
}

impl Display for Task {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Init => f.write_str("init"),
            Self::Build { assignment, failures } if failures.is_empty() => {
                write!(f, "the build of proposal `{}`", assignment.proposal)
            }
            Self::Build { assignment, .. } => {
                write!(f, "the repair of proposal `{}`", assignment.proposal)
            }
            Self::Verify(assignment) => {
                write!(f, "the verification of proposal `{}`", assignment.proposal)
            }
        }
    }
}

/// The answer to a [`Task`].
///
/// [`Initialised`](Self::Initialised) answers [`Task::Init`],
/// [`Built`](Self::Built) answers [`Task::Build`], and
/// [`Verified`](Self::Verified) answers [`Task::Verify`]; any other pairing
/// is the adapter's defect, which [`answers`](Self::answers) tells.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// The tree holds the layout's initial files.
    Initialised,
    /// The assignment is built, and this is what the build reports beyond the tree.
    Built(Report),
    /// The tree is verified, and this is what the checks found.
    Verified(Verdict),
}

impl Outcome {
    /// Returns whether this outcome is the one `task` is answered by.
    #[must_use]
    pub const fn answers(&self, task: &Task) -> bool {
        matches!(
            (self, task),
            (Self::Initialised, Task::Init)
                | (Self::Built(_), Task::Build { .. })
                | (Self::Verified(_), Task::Verify(_))
        )
    }
}

impl Display for Outcome {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Initialised => "an initialised tree",
            Self::Built(_) => "a report",
            Self::Verified(_) => "a verdict",
        })
    }
}

/// What a build and its verification are held to: one proposal's operations, the records to keep, and the proposed specification.
///
/// Each record crosses once. An [`Operation`] names a record by id and
/// carries the record as the base holds it, where the base holds one; the
/// record as the proposal holds it is in [`specification`](Self::specification)
/// under the same id. The proposed specification is reference, not a second
/// assignment: the work is the operations, and the verification judges them
/// and the [`keep`](Self::keep) records ([`judged`](Self::judged)), with
/// evidence that each affected behaviour honours each contract the proposal
/// adds or changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Assignment {
    /// The proposal's id.
    pub proposal: String,
    /// The commit the proposal was drafted over, which a build's lent tree
    /// sits on: for a new target, the first commit of its repository. A
    /// verification's tree sits on the candidate commit the engine made
    /// over it.
    pub base: String,
    /// What the proposal adds, changes, or retires: requirements, then
    /// decisions, then contracts, each in id order.
    pub operations: Vec<Operation>,
    /// The ids of untouched proposed records the build must keep standing.
    ///
    /// - Every build keeps each requirement no operation names.
    /// - A target's first build over an existing specification keeps every
    ///   record no operation names.
    /// - A build whose proposal adds, changes, or retires a definition
    ///   contract keeps every untouched decision.
    ///
    /// A later build keeps no contract: a recorded example is replayed
    /// through the requirement it names.
    ///
    /// The verification judges each kept requirement too, with a replay of
    /// each recorded example of it, and on a build that edits a definition
    /// each kept decision.
    pub keep: Vec<String>,
    /// The proposed specification whole.
    pub specification: Specification,
}

impl Assignment {
    /// Returns the ids the build and its verification answer for: each operation's, then each kept record's.
    pub fn obligations(&self) -> impl Iterator<Item = &str> {
        self.operations.iter().map(Operation::id).chain(self.keep.iter().map(String::as_str))
    }

    /// Returns the proposed requirement `id` names, `None` where the proposal holds none.
    #[must_use]
    pub fn requirement(&self, id: &str) -> Option<&Requirement> {
        self.specification.requirements.iter().find(|requirement| requirement.id == id)
    }

    /// Returns the proposed decision `id` names, `None` where the proposal holds none.
    #[must_use]
    pub fn decision(&self, id: &str) -> Option<&Decision> {
        self.specification.decisions.iter().find(|decision| decision.id == id)
    }

    /// Returns the proposed contract `id` names, `None` where the proposal holds none.
    #[must_use]
    pub fn contract(&self, id: &str) -> Option<&Contract> {
        self.specification.contracts.iter().find(|contract| contract.id == id)
    }

    /// Returns the proposed recorded example `id` names, `None` where the proposal holds none.
    ///
    /// A contract whose content [`is_example`](Contract::is_example) is an
    /// example, never a definition.
    #[must_use]
    pub fn example(&self, id: &str) -> Option<&Contract> {
        self.contract(id).filter(|contract| contract.is_example())
    }

    // A definition naming no requirement is system-wide; an example applies
    // as no definition does. `false` when the proposal holds either record
    // under no such id.
    pub(crate) fn applies(&self, contract: &str, requirement: &str) -> bool {
        let Some(contract) = self.contract(contract) else { return false };
        !contract.is_example()
            && self.requirement(requirement).is_some()
            && (contract.requirements.is_empty()
                || contract.requirements.iter().any(|id| id == requirement))
    }

    /// Returns the operation naming `id`, `None` where the proposal leaves the record as it was.
    #[must_use]
    pub fn operation(&self, id: &str) -> Option<&Operation> {
        self.operations.iter().find(|operation| operation.id() == id)
    }

    /// Returns the scenarios a check of the requirement `id` names, as the side it judges holds them.
    ///
    /// A retired requirement's are its old record's; any other's are the
    /// proposal's. `None` when `id` names no requirement of either side.
    #[must_use]
    pub fn scenarios(&self, id: &str) -> Option<&[Scenario]> {
        if let Some(Operation::Retire {
            old: Item::Requirement(old),
        }) = self.operation(id)
        {
            return Some(&old.scenarios);
        }
        self.requirement(id).map(|requirement| requirement.scenarios.as_slice())
    }

    /// Returns each record, or scenario of one, a verification must check, in the assignment's order.
    ///
    /// - each scenario of a requirement the proposal adds or changes;
    /// - each requirement it retires, as a whole;
    /// - each decision and each definition contract it adds or changes;
    /// - each kept requirement: scenario by scenario where the proposal adds,
    ///   changes, or retires a definition contract, else as a whole;
    /// - each kept decision, where the proposal adds, changes, or retires a
    ///   definition contract.
    ///
    /// A scenario of a requirement that a definition the proposal adds or
    /// changes applies to is judged once against each such contract
    /// ([`Judged::contract`]), so its check must name that contract.
    ///
    /// Each recorded [`example`](Self::example) the proposal holds is
    /// replayed once ([`Judged::example`]) where its requirement is added,
    /// changed, or kept, after that requirement's other entries, in contract
    /// id order. An example is never a definition: it is judged by its
    /// replay alone, and editing one neither judges scenarios against it nor
    /// keeps decisions. A retired example is not replayed.
    #[must_use]
    pub fn judged(&self) -> Vec<Judged<'_>> {
        let whole = |id| Judged {
            id,
            scenario: None,
            contract: None,
            example: None,
        };
        let mut judged = Vec::new();
        for operation in &self.operations {
            let id = operation.id();
            match operation {
                Operation::Retire {
                    old: Item::Requirement(_),
                } => judged.push(whole(id)),
                Operation::Retire { .. } => {}
                Operation::Add { .. } | Operation::Change { .. } => match self.requirement(id) {
                    Some(requirement) => judged.extend(self.requirement_judged(requirement)),
                    None if self.decision(id).is_some()
                        || self.contract(id).is_some_and(|contract| !contract.is_example()) =>
                    {
                        judged.push(whole(id));
                    }
                    None => {}
                },
            }
        }
        let contract_edited =
            self.operations.iter().any(|operation| self.edits_contract(operation));
        for id in &self.keep {
            match self.requirement(id) {
                Some(requirement) if contract_edited => {
                    judged.extend(self.requirement_judged(requirement));
                }
                Some(requirement) => {
                    judged.push(whole(id));
                    judged.extend(self.replays(requirement));
                }
                None if contract_edited && self.decision(id).is_some() => judged.push(whole(id)),
                None => {}
            }
        }
        judged
    }

    // What a requirement the proposal adds, changes, or keeps on a build
    // that edits a definition needs judged: its scenarios, then its replays.
    fn requirement_judged<'a>(&'a self, requirement: &'a Requirement) -> Vec<Judged<'a>> {
        let mut judged = self.scenarios_judged(requirement);
        judged.extend(self.replays(requirement));
        judged
    }

    // One replay of each recorded example naming `requirement`, in contract
    // id order.
    fn replays<'a>(&'a self, requirement: &'a Requirement) -> impl Iterator<Item = Judged<'a>> {
        let id = requirement.id.as_str();
        let mut examples: Vec<&str> = self
            .specification
            .contracts
            .iter()
            .filter(|contract| {
                contract.is_example() && contract.requirements.iter().any(|named| named == id)
            })
            .map(|contract| contract.id.as_str())
            .collect();
        examples.sort_unstable_by_key(|&id| (id.len(), id));
        examples.into_iter().map(move |example| Judged {
            id,
            scenario: None,
            contract: None,
            example: Some(example),
        })
    }

    // Each scenario of `requirement`, once against each contract the
    // proposal adds or changes that applies to it, or once alone where none
    // does; the requirement as a whole where it holds no scenario.
    fn scenarios_judged<'a>(&'a self, requirement: &'a Requirement) -> Vec<Judged<'a>> {
        let id = requirement.id.as_str();
        let contracts: Vec<Option<&str>> = self
            .operations
            .iter()
            .filter(|operation| !matches!(operation, Operation::Retire { .. }))
            .map(Operation::id)
            .filter(|contract| self.applies(contract, id))
            .map(Some)
            .collect();
        let contracts = if contracts.is_empty() { vec![None] } else { contracts };
        let scenarios: Vec<Option<&str>> = if requirement.scenarios.is_empty() {
            vec![None]
        } else {
            requirement.scenarios.iter().map(|scenario| Some(scenario.id.as_str())).collect()
        };
        scenarios
            .into_iter()
            .flat_map(|scenario| {
                contracts.iter().map(move |&contract| Judged {
                    id,
                    scenario,
                    contract,
                    example: None,
                })
            })
            .collect()
    }

    // Whether `operation` edits a definition: an example, on both sides it
    // has, is none.
    fn edits_contract(&self, operation: &Operation) -> bool {
        let definition =
            |id: &str| self.contract(id).is_some_and(|contract| !contract.is_example());
        match operation {
            Operation::Add { id } => definition(id),
            Operation::Change {
                old: Item::Contract(old),
            } => !old.is_example() || definition(&old.id),
            Operation::Retire {
                old: Item::Contract(old),
            } => !old.is_example(),
            Operation::Change { .. } | Operation::Retire { .. } => false,
        }
    }
}

/// One record, or one scenario of a requirement, a verification must check, and the contract it must be checked against.
///
/// It displays as `` `REQ-002` scenario `SCN-001` against `CON-001` ``,
/// `` `REQ-002` scenario `SCN-001` ``, `` `REQ-002` example `CON-003` ``, or
/// `` `ADR-001` ``.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Judged<'a> {
    /// The record's id.
    pub id: &'a str,
    /// The id of the requirement's scenario, `SCN-NNN`, `None` for the record as a whole.
    pub scenario: Option<&'a str>,
    /// The id of the contract, `CON-NNN`, a check must name as honoured, `None` where none.
    pub contract: Option<&'a str>,
    /// The id of the recorded example, `CON-NNN`, a check must replay, `None` where none.
    ///
    /// A replay judges the requirement through that example alone. Only a
    /// check naming the same example judges it, and a check naming an
    /// example judges nothing else.
    pub example: Option<&'a str>,
}

impl Display for Judged<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "`{}`", self.id)?;
        if let Some(scenario) = self.scenario {
            write!(f, " scenario `{scenario}`")?;
        }
        if let Some(contract) = self.contract {
            write!(f, " against `{contract}`")?;
        }
        if let Some(example) = self.example {
            write!(f, " example `{example}`")?;
        }
        Ok(())
    }
}

/// What a proposal does to one record, as [`Operation::action`] names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    /// The proposal states a record its base lacks.
    Add,
    /// The proposal states the record differently from its base.
    Change,
    /// The base states a record the proposal withdraws.
    Retire,
}

impl Display for Action {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Add => "add",
            Self::Change => "change",
            Self::Retire => "retire",
        })
    }
}

/// One record a proposal adds, changes, or retires.
///
/// The record as the proposal holds it is the assignment's, under the same
/// id; a change and a retirement carry the record as the base holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Operation {
    /// The proposal states a record its base lacks.
    Add {
        /// The record's id, `REQ-NNN`, `ADR-NNN`, or `CON-NNN`.
        id: String,
    },
    /// The proposal states the record differently from its base.
    Change {
        /// The record as the base holds it.
        old: Item,
    },
    /// The base states a record the proposal withdraws.
    Retire {
        /// The record as the base holds it.
        old: Item,
    },
}

impl Operation {
    /// Returns the id of the record the operation names, `REQ-NNN`, `ADR-NNN`, or `CON-NNN`.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Add { id } => id,
            Self::Change { old } | Self::Retire { old } => old.id(),
        }
    }

    /// Returns what the proposal does to the record.
    #[must_use]
    pub const fn action(&self) -> Action {
        match self {
            Self::Add { .. } => Action::Add,
            Self::Change { .. } => Action::Change,
            Self::Retire { .. } => Action::Retire,
        }
    }

    /// Returns the record as the base holds it, `None` for an addition.
    #[must_use]
    pub const fn old(&self) -> Option<&Item> {
        match self {
            Self::Add { .. } => None,
            Self::Change { old } | Self::Retire { old } => Some(old),
        }
    }
}

/// A requirement, a decision, or a contract, as one side of a proposal holds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Item {
    /// A requirement of the specification.
    Requirement(Requirement),
    /// A decision of the design.
    Decision(Decision),
    /// A contract of the specification.
    Contract(Contract),
}

impl Item {
    /// Returns the record's id, `REQ-NNN`, `ADR-NNN`, or `CON-NNN`.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Requirement(requirement) => &requirement.id,
            Self::Decision(decision) => &decision.id,
            Self::Contract(contract) => &contract.id,
        }
    }
}

/// Metadata declared by a target adapter.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct TargetMetadata {
    /// The minimum compatible Emery version, if the adapter declares one.
    pub emery_version: Option<String>,
}
