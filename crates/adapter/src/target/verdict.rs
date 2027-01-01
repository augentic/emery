//! Defines the verification verdict, its gate, and the rule that decides it.
//!
//! A [`Verdict`] is one [`Check`] per check a verification ran or meant to
//! run, each naming the record it judges and how it ended. It carries no
//! pass of its own:
//!
//! - [`Verdict::findings`] is the verdict gate: each check names one of the
//!   assignment's records, a scenario that record holds, and contracts that
//!   apply to it, by their ids, or replays one recorded example of the
//!   requirement it names and nothing else.
//! - [`Verdict::unmet`] decides it: a check that did not pass, a replay a
//!   model read rather than code observed, and a record the assignment
//!   needs judged that no check judges, each keep it from passing, except an
//!   [`Unsupported`](Status::Unsupported) check of a contract that names
//!   what it cannot check and its consumers' checks prove.
//!   [`Verdict::failures`] answers the same reasons typed, as a repair build
//!   is handed them.
//!
//! Each check says who decided it, the adapter's code or a model
//! ([`Provenance`]). That records who decided, not proof that a command ran.

use std::fmt::{self, Display};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::spec::{ContractId, ScenarioId};
use crate::target::{Assignment, Item, Judged, Operation};

/// What a verification of the tree found: one result per check.
///
/// Unknown fields are rejected during deserialisation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[schemars(title = "Emery verification verdict")]
pub struct Verdict {
    /// Every check the verification ran, or meant to run and did not.
    pub checks: Vec<Check>,
}

/// One check a verification ran, or meant to run, against one record.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Check {
    /// What the check is, for a person to read.
    pub name: String,
    /// The id of the record it judges, `REQ-NNN`, `ADR-NNN`, or `CON-NNN`.
    pub obligation: String,
    /// The id of the scenario of that requirement it exercises, `SCN-NNN`,
    /// absent when it exercises none in particular. A retired requirement's
    /// scenarios are its old record's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<ScenarioId>,
    /// The ids of the contracts, `CON-NNN`, the check shows the requirement
    /// it judges honours; empty when it shows none. A recorded example is
    /// never one: its replay names it as [`example`](Self::example).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contracts: Vec<ContractId>,
    /// The id of the recorded example, `CON-NNN`, the check replays against
    /// the requirement it judges; absent for any other check.
    ///
    /// A replay names no scenario and no contracts. It judges only that
    /// example's replay, and no other check judges it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<ContractId>,
    /// The command run.
    pub command: String,
    /// How the check ended, as its run showed: `skipped` where it did not
    /// run, `unsupported` where it could not judge the definition.
    pub status: Status,
    /// Who decided the check: the adapter's code, or a model's reading.
    pub provenance: Provenance,
    /// The tail of the command's output.
    pub output: String,
}

/// Who decided a check.
///
/// It records who decided, not proof that a command ran: the host runs an
/// adapter's commands, and the adapter's code records what they answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Provenance {
    /// The adapter's code decided it, from a rule or what a command answered.
    Code,
    /// A model decided it, by reading the tree.
    ///
    /// A replay a model decided fails the verdict: see [`Verdict::failures`].
    Model,
}

impl Check {
    /// Returns the record, or scenario of one, the check judges, naming no contract.
    #[must_use]
    pub fn judged(&self) -> Judged<'_> {
        Judged {
            id: &self.obligation,
            scenario: self.scenario.as_deref(),
            contract: None,
            example: self.example.as_deref(),
        }
    }

    /// Returns whether the check judges `required`, whatever its status.
    ///
    /// It judges the record `required` names, and the scenario and contract
    /// where `required` names them. A replay judges its example's replay
    /// alone, and only a replay of that example judges one.
    #[must_use]
    pub fn judges(&self, required: &Judged<'_>) -> bool {
        self.obligation == required.id
            && self.example.as_deref() == required.example
            && required.scenario.is_none_or(|scenario| self.scenario.as_deref() == Some(scenario))
            && required
                .contract
                .is_none_or(|contract| self.contracts.iter().any(|id| id == contract))
    }

    // A replay a model decided, which no status makes stand.
    fn is_read_replay(&self) -> bool {
        self.example.is_some() && self.provenance == Provenance::Model
    }
}

/// One reason a verdict does not pass its assignment.
///
/// [`Verdict::failures`] answers them, and a repair build is handed them on
/// [`Task::Build`](crate::target::Task::Build).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Failure {
    /// A check that did not pass, as the verification answered it.
    Check(Check),
    /// A record the assignment needs judged, or one scenario of it, that no check judged.
    Unjudged {
        /// The id of the record, `REQ-NNN`, `ADR-NNN`, or `CON-NNN`.
        obligation: String,
        /// The id of the scenario of that requirement, `SCN-NNN`, absent for the record as a whole.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scenario: Option<ScenarioId>,
        /// The id of the contract, `CON-NNN`, the check had to name, absent where none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        contract: Option<ContractId>,
        /// The id of the recorded example, `CON-NNN`, the check had to replay, absent where none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        example: Option<ContractId>,
    },
}

impl Failure {
    /// Returns the record, or scenario of one, the failure is about.
    #[must_use]
    pub fn judged(&self) -> Judged<'_> {
        match self {
            Self::Check(check) => check.judged(),
            Self::Unjudged {
                obligation,
                scenario,
                contract,
                example,
            } => Judged {
                id: obligation,
                scenario: scenario.as_deref(),
                contract: contract.as_deref(),
                example: example.as_deref(),
            },
        }
    }

    /// Returns the failure as one line for a person to read, a record `assignment` keeps marked `(kept)`.
    ///
    /// It reads as one of:
    ///
    /// - `` `REQ-002` scenario `SCN-002`: `count` failed: expected 2 ``
    /// - `` `REQ-001` scenario `SCN-001` against `CON-001`: `price` failed: expected 525 ``
    /// - `` `REQ-002` example `CON-003`: `count two` failed: expected 2 ``
    /// - `` `REQ-002` example `CON-003`: `count two` is a model's reading, not a replay code observed ``
    /// - `` `REQ-002` example `CON-003`: `count two` was skipped: no broker is reachable ``
    /// - `` `REQ-002` scenario `SCN-002`: `count` was skipped ``
    /// - `` `CON-001`: `tariff` is unsupported: tables are not parsed ``
    /// - `` `CON-001`: `tariff` is unsupported and names nothing it cannot check ``
    /// - `` `REQ-001` scenario `SCN-001` against `CON-001` has no check ``
    /// - `` `REQ-002` example `CON-003` has no check ``
    /// - `` `ADR-001` has no check ``
    #[must_use]
    pub fn describe<'a>(&'a self, assignment: &'a Assignment) -> impl Display + 'a {
        fmt::from_fn(move |f| {
            let judged = self.judged();
            write!(f, "{judged}")?;
            if let Self::Check(check) = self
                && !check.contracts.is_empty()
            {
                let cited: Vec<String> =
                    check.contracts.iter().map(|id| format!("`{id}`")).collect();
                write!(f, " against {}", cited.join(", "))?;
            }
            if assignment.keep.iter().any(|kept| kept == judged.id) {
                f.write_str(" (kept)")?;
            }
            match self {
                Self::Check(check) if check.is_read_replay() => {
                    write!(f, ": `{}` is a model's reading, not a replay code observed", check.name)
                }
                Self::Check(check) => {
                    let ended = match check.status {
                        Status::Skipped => "was skipped",
                        Status::Unsupported => "is unsupported",
                        Status::Passed | Status::Failed => "failed",
                    };
                    write!(f, ": `{}` {ended}", check.name)?;
                    match check.output.trim() {
                        "" if check.status == Status::Unsupported => {
                            f.write_str(" and names nothing it cannot check")
                        }
                        "" => Ok(()),
                        output => write!(f, ": {output}"),
                    }
                }
                Self::Unjudged { .. } => f.write_str(" has no check"),
            }
        })
    }
}

/// How one check ended, as its run showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// The check ran and passed.
    Passed,
    /// The check ran and failed.
    Failed,
    /// The check did not run.
    Skipped,
    /// The check could not judge the definition, as its output names.
    ///
    /// It fails the verdict unless its output names what it cannot check and
    /// it judges a contract the proposal adds or changes whose consumers'
    /// checks prove it: see [`Verdict::failures`].
    Unsupported,
}

impl Verdict {
    /// Returns every rule the verdict breaks against `assignment`, one line each.
    ///
    /// An empty result means the verdict passes the gate: every check names
    /// a command and one of the assignment's
    /// [`obligations`](Assignment::obligations), a check naming a scenario
    /// names one that requirement holds by its id, and each contract a check
    /// names applies to the requirement it judges.
    ///
    /// A recorded [`example`](Assignment::example) is never a check's
    /// `obligation` and never among its `contracts`. A check naming one as
    /// [`example`](Check::example) judges the requirement that example
    /// names, and names no scenario and no contracts.
    ///
    /// The gate says nothing of whether the verdict passes;
    /// [`unmet`](Self::unmet) does.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::spec::Specification;
    /// use emery_adapter::target::{Assignment, Operation, Verdict};
    ///
    /// let assignment = Assignment {
    ///     proposal: "5e1f".into(),
    ///     base: "1a2b3c4d".into(),
    ///     operations: vec![Operation::Add { id: "ADR-001".into() }],
    ///     keep: Vec::new(),
    ///     specification: Specification::default(),
    /// };
    /// let verdict: Verdict = serde_json::from_str(
    ///     r#"{ "checks": [{ "name": "count", "obligation": "REQ-009", "command": "npm test",
    ///          "status": "passed", "provenance": "model", "output": "ok" }] }"#,
    /// )?;
    ///
    /// // The check judges a record the assignment does not hold.
    /// assert_eq!(verdict.findings(&assignment).len(), 1);
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    #[must_use]
    pub fn findings(&self, assignment: &Assignment) -> Vec<String> {
        let ids: Vec<&str> = assignment.obligations().collect();
        let mut findings = Vec::new();
        for (index, check) in self.checks.iter().enumerate() {
            let label = if check.name.trim().is_empty() {
                format!("check {}", index + 1)
            } else {
                format!("check `{}`", check.name)
            };
            if check.name.trim().is_empty() {
                findings.push(format!("- {label} has no `name`"));
            }
            if check.command.trim().is_empty() {
                findings.push(format!("- {label} names no `command`"));
            }
            if !ids.contains(&check.obligation.as_str()) {
                findings.push(format!(
                    "- {label} judges `{}`, which is not one of the assignment's records; they are \
                     {}",
                    check.obligation,
                    ids.join(", ")
                ));
                continue;
            }
            if assignment.example(&check.obligation).is_some()
                || matches!(
                    assignment.operation(&check.obligation),
                    Some(Operation::Retire { old: Item::Contract(old) }) if old.is_example()
                )
            {
                findings.push(format!(
                    "- {label} judges recorded example `{}` as a record; a replay names the \
                     requirement as `obligation` and the example as `example`",
                    check.obligation
                ));
                continue;
            }
            if let Some(example) = &check.example {
                findings.extend(replay_findings(assignment, check, &label, example));
                continue;
            }
            for contract in &check.contracts {
                if assignment.example(contract).is_some() {
                    findings.push(format!(
                        "- {label} names recorded example `{contract}` in `contracts`; only its \
                         replay names it, as `example`"
                    ));
                } else if assignment.contract(contract).is_none() {
                    findings.push(format!(
                        "- {label} names contract `{contract}`, which the proposal does not hold"
                    ));
                } else if !assignment.applies(contract, &check.obligation) {
                    findings.push(format!(
                        "- {label} names contract `{contract}`, which does not apply to `{}`",
                        check.obligation
                    ));
                }
            }
            let Some(scenario) = &check.scenario else { continue };
            match assignment.scenarios(&check.obligation) {
                None => findings.push(format!(
                    "- {label} names scenario `{scenario}`, but `{}` is no requirement and has none",
                    check.obligation
                )),
                Some(scenarios) if !scenarios.iter().any(|held| &held.id == scenario) => {
                    let held: Vec<String> =
                        scenarios.iter().map(|held| format!("`{}`", held.id)).collect();
                    findings.push(format!(
                        "- {label} names scenario `{scenario}`, which `{}` does not hold; it holds \
                         {}",
                        check.obligation,
                        if held.is_empty() { "none".to_owned() } else { held.join(", ") }
                    ));
                }
                Some(_) => {}
            }
        }
        findings
    }

    /// Returns why the verdict does not pass `assignment`, one line each; empty when it passes.
    ///
    /// The verdict passes only when every check passed, every replay is
    /// one the adapter's code decided, and each of the assignment's
    /// [`judged`](Assignment::judged) records has a check, one naming the
    /// contract where it names one. A check of a contract may instead be
    /// [`Status::Unsupported`]: see [`failures`](Self::failures).
    /// Each line is one of [`failures`](Self::failures), in its order, as
    /// [`Failure::describe`] reads it, so a record the assignment keeps is
    /// marked `(kept)`.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::spec::{Decision, Specification};
    /// use emery_adapter::target::{Assignment, Operation, Verdict};
    ///
    /// let assignment = Assignment {
    ///     proposal: "5e1f".into(),
    ///     base: "1a2b3c4d".into(),
    ///     operations: vec![Operation::Add { id: "ADR-001".into() }],
    ///     keep: Vec::new(),
    ///     specification: Specification {
    ///         decisions: vec![Decision {
    ///             id: "ADR-001".into(),
    ///             title: "Count as an integer".into(),
    ///             context: "The export reports how many orders it holds.".into(),
    ///             decision: "Return an integer `orderCount` beside `orders`.".into(),
    ///             consequences: Vec::new(),
    ///         }],
    ///         ..Specification::default()
    ///     },
    /// };
    ///
    /// // No check judges the decision the proposal adds.
    /// assert_eq!(Verdict::default().unmet(&assignment), ["- `ADR-001` has no check"]);
    /// ```
    #[must_use]
    pub fn unmet(&self, assignment: &Assignment) -> Vec<String> {
        self.failures(assignment)
            .iter()
            .map(|failure| format!("- {}", failure.describe(assignment)))
            .collect()
    }

    /// Returns each reason the verdict does not pass `assignment`; empty when it passes.
    ///
    /// Each check that did not pass, in the verdict's order, then each of
    /// the assignment's [`judged`](Assignment::judged) records no check
    /// judged, in the assignment's order.
    ///
    /// A replay a model decided ([`Provenance::Model`]) is a failure
    /// whatever its status: a replay counts only as the adapter's code
    /// observed it.
    ///
    /// An [`Unsupported`](Status::Unsupported) check of a contract is no
    /// failure where its output names what it cannot check, and the assignment
    /// judges at least one scenario against that contract and each has a
    /// passing check naming it: the definition is proven through the
    /// behaviour it governs.
    #[must_use]
    pub fn failures(&self, assignment: &Assignment) -> Vec<Failure> {
        let judged = assignment.judged();
        let proven = |contract: &str| {
            let mut against =
                judged.iter().filter(|required| required.contract == Some(contract)).peekable();
            against.peek().is_some()
                && against.all(|required| {
                    self.checks
                        .iter()
                        .any(|check| check.status == Status::Passed && check.judges(required))
                })
        };

        // what ran and did not pass
        let mut failures: Vec<Failure> = self
            .checks
            .iter()
            .filter(|check| match check.status {
                _ if check.is_read_replay() => true,
                Status::Passed => false,
                Status::Unsupported => check.output.trim().is_empty() || !proven(&check.obligation),
                Status::Failed | Status::Skipped => true,
            })
            .cloned()
            .map(Failure::Check)
            .collect();

        // what the assignment needs judged and nothing judged
        for required in &judged {
            if !self.checks.iter().any(|check| check.judges(required)) {
                failures.push(Failure::Unjudged {
                    obligation: required.id.to_owned(),
                    scenario: required.scenario.map(ToOwned::to_owned),
                    contract: required.contract.map(ToOwned::to_owned),
                    example: required.example.map(ToOwned::to_owned),
                });
            }
        }
        failures
    }
}

// Why a check naming `example` is no replay of it: the example is one the
// proposal holds, of the requirement the check judges, and the check names
// nothing else.
fn replay_findings(
    assignment: &Assignment, check: &Check, label: &str, example: &str,
) -> Vec<String> {
    let mut findings = Vec::new();
    match assignment.example(example) {
        None => findings.push(format!(
            "- {label} replays `{example}`, which is not one of the proposal's recorded examples"
        )),
        Some(held) if !held.requirements.iter().any(|id| id == &check.obligation) => {
            findings.push(format!(
                "- {label} replays `{example}` against `{}`, but that example is of {}",
                check.obligation,
                held.requirements.iter().map(|id| format!("`{id}`")).collect::<Vec<_>>().join(", ")
            ));
        }
        Some(_) => {}
    }
    if let Some(scenario) = &check.scenario {
        findings.push(format!(
            "- {label} replays `{example}` and names scenario `{scenario}`; a replay names none"
        ));
    }
    if !check.contracts.is_empty() {
        findings.push(format!(
            "- {label} replays `{example}` and names `contracts`; a replay names none"
        ));
    }
    findings
}
