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
/// and the requirements among the [`keep`](Self::keep) records
/// ([`judged`](Self::judged)).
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
    /// - A target's first build over an existing specification keeps every
    ///   record no operation names.
    /// - Any build keeps each untouched requirement a contract the proposal
    ///   edits applies to.
    ///
    /// The verification judges each kept requirement too.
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
    /// - each decision and each contract it adds or changes;
    /// - each kept requirement.
    #[must_use]
    pub fn judged(&self) -> Vec<Judged<'_>> {
        let whole = |id| Judged { id, scenario: None };
        let mut judged = Vec::new();
        for operation in &self.operations {
            let id = operation.id();
            match operation {
                Operation::Retire {
                    old: Item::Requirement(_),
                } => judged.push(whole(id)),
                Operation::Retire { .. } => {}
                Operation::Add { .. } | Operation::Change { .. } => match self.requirement(id) {
                    Some(requirement) if !requirement.scenarios.is_empty() => {
                        judged.extend(requirement.scenarios.iter().map(|scenario| Judged {
                            id,
                            scenario: Some(scenario.id.as_str()),
                        }));
                    }
                    Some(_) => judged.push(whole(id)),
                    None if self.decision(id).is_some() || self.contract(id).is_some() => {
                        judged.push(whole(id));
                    }
                    None => {}
                },
            }
        }
        for id in &self.keep {
            if self.requirement(id).is_some() {
                judged.push(whole(id));
            }
        }
        judged
    }
}

/// One record, or one scenario of a requirement, a verification must check.
///
/// It displays as `` `REQ-002` scenario `SCN-001` `` or `` `ADR-001` ``.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Judged<'a> {
    /// The record's id.
    pub id: &'a str,
    /// The id of the requirement's scenario, `SCN-NNN`, `None` for the record as a whole.
    pub scenario: Option<&'a str>,
}

impl Display for Judged<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self.scenario {
            Some(scenario) => write!(f, "`{}` scenario `{scenario}`", self.id),
            None => write!(f, "`{}`", self.id),
        }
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
