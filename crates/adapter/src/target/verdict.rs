//! Defines the verification verdict, its gate, and the rule that decides it.
//!
//! A [`Verdict`] is one [`Check`] per check a verification ran or meant to
//! run, each naming the record it judges and how it ended. It carries no
//! pass of its own:
//!
//! - [`Verdict::findings`] is the verdict gate: each check names one of the
//!   assignment's records, and a scenario that record holds.
//! - [`Verdict::unmet`] decides it: a failed or skipped check, and a record
//!   the assignment needs judged that no check judges, each keep it from
//!   passing.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::target::{Assignment, Judged};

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
    /// The id of the record it judges, `REQ-NNN` or `ADR-NNN`.
    pub obligation: String,
    /// The 1-based scenario of that requirement it exercises, absent when it
    /// exercises none in particular. A retired requirement's scenarios are
    /// its old record's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<u32>,
    /// The command run.
    pub command: String,
    /// How the check ended, as its run showed: `skipped` where it did not run.
    pub status: Status,
    /// The tail of the command's output.
    pub output: String,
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
}

impl Verdict {
    /// Returns every rule the verdict breaks against `assignment`, one line each.
    ///
    /// An empty result means the verdict passes the gate: every check names
    /// a command and one of the assignment's
    /// [`obligations`](Assignment::obligations), and a check naming a
    /// scenario names one that requirement holds. The gate says nothing of
    /// whether the verdict passes; [`unmet`](Self::unmet) does.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::target::{Assignment, Operation, Verdict};
    ///
    /// let assignment = Assignment {
    ///     proposal: "5e1f".into(),
    ///     base: "1a2b3c4d".into(),
    ///     operations: vec![Operation::Add { id: "ADR-001".into() }],
    ///     keep: Vec::new(),
    ///     requirements: Vec::new(),
    ///     decisions: Vec::new(),
    /// };
    /// let verdict: Verdict = serde_json::from_str(
    ///     r#"{ "checks": [{ "name": "count", "obligation": "REQ-009", "command": "npm test",
    ///          "status": "passed", "output": "ok" }] }"#,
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
            let Some(scenario) = check.scenario else { continue };
            match assignment.scenarios(&check.obligation) {
                None => findings.push(format!(
                    "- {label} names scenario {scenario}, but `{}` is a decision and has none",
                    check.obligation
                )),
                Some(scenarios)
                    if scenario == 0
                        || usize::try_from(scenario).map_or(true, |n| n > scenarios.len()) =>
                {
                    findings.push(format!(
                        "- {label} names scenario {scenario}, but `{}` holds {} numbered from 1",
                        check.obligation,
                        scenarios.len()
                    ));
                }
                Some(_) => {}
            }
        }
        findings
    }

    /// Returns why the verdict does not pass `assignment`, one line each; empty when it passes.
    ///
    /// The verdict passes only when no check failed or was skipped, and each
    /// of the assignment's [`judged`](Assignment::judged) records has a
    /// check. A line about a record the assignment keeps marks it `(kept)`.
    ///
    /// A check's word that it passed is all the verdict holds; the engine
    /// trusts no other field of it.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::target::{Assignment, Decision, Operation, Verdict};
    ///
    /// let assignment = Assignment {
    ///     proposal: "5e1f".into(),
    ///     base: "1a2b3c4d".into(),
    ///     operations: vec![Operation::Add { id: "ADR-001".into() }],
    ///     keep: Vec::new(),
    ///     requirements: Vec::new(),
    ///     decisions: vec![Decision {
    ///         id: "ADR-001".into(),
    ///         title: "Count as an integer".into(),
    ///         requirements: Vec::new(),
    ///         context: "The export reports how many orders it holds.".into(),
    ///         decision: "Return an integer `orderCount` beside `orders`.".into(),
    ///     }],
    /// };
    ///
    /// // No check judges the decision the proposal adds.
    /// assert_eq!(Verdict::default().unmet(&assignment), ["- `ADR-001` has no check"]);
    /// ```
    #[must_use]
    pub fn unmet(&self, assignment: &Assignment) -> Vec<String> {
        let mut unmet = Vec::new();
        let label = |judged: Judged<'_>| {
            if assignment.keep.iter().any(|id| id == judged.id) {
                format!("{judged} (kept)")
            } else {
                judged.to_string()
            }
        };

        // what ran and did not pass
        for check in &self.checks {
            let at = label(Judged {
                id: &check.obligation,
                scenario: check.scenario,
            });
            match check.status {
                Status::Passed => {}
                Status::Failed => {
                    let output = check.output.trim();
                    let tail =
                        if output.is_empty() { String::new() } else { format!(": {output}") };
                    unmet.push(format!("- {at}: `{}` failed{tail}", check.name));
                }
                Status::Skipped => unmet.push(format!("- {at}: `{}` was skipped", check.name)),
            }
        }

        // what the assignment needs judged and nothing judged
        for required in assignment.judged() {
            let judged = self.checks.iter().any(|check| {
                check.obligation == required.id
                    && (required.scenario.is_none() || check.scenario == required.scenario)
            });
            if !judged {
                unmet.push(format!("- {} has no check", label(required)));
            }
        }
        unmet
    }
}
