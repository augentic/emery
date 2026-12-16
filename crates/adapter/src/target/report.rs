//! Defines the build report and its validation rules.
//!
//! A [`Report`] names what a build covered and wrote. [`Report::findings`] is
//! the report gate: it holds `covered` to the assignment's obligations and
//! every `written` path beneath the workspace root. A report is never a
//! verdict.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::beneath;
use crate::target::Assignment;

/// What a build reports beyond the tree it wrote.
///
/// Unknown fields are rejected during deserialisation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[schemars(title = "Emery build report")]
pub struct Report {
    /// The ids of the assignment's records the build satisfied, each an
    /// operation's or a kept record's.
    pub covered: Vec<String>,
    /// The files written or changed, as `/`-separated paths relative to the
    /// workspace root.
    pub written: Vec<String>,
}

impl Report {
    /// Returns every rule the report breaks against `assignment`, one line each.
    ///
    /// An empty result means the report passes the gate: every `covered` id
    /// is one of the assignment's [`obligations`](Assignment::obligations),
    /// named once, and every `written` path is one [`beneath`] the workspace
    /// root, naming its file once.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::spec::Specification;
    /// use emery_adapter::target::{Assignment, Operation, Report};
    ///
    /// let assignment = Assignment {
    ///     proposal: "5e1f".into(),
    ///     base: "1a2b3c4d".into(),
    ///     operations: vec![Operation::Add { id: "REQ-001".into() }],
    ///     keep: Vec::new(),
    ///     specification: Specification::default(),
    /// };
    /// let report: Report = serde_json::from_str(
    ///     r#"{ "covered": ["REQ-001", "REQ-002"], "written": ["src/orders.rs", "../x"] }"#,
    /// )?;
    ///
    /// // A covered id the assignment does not hold, and a path above the root.
    /// assert_eq!(report.findings(&assignment).len(), 2);
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    #[must_use]
    pub fn findings(&self, assignment: &Assignment) -> Vec<String> {
        let mut findings = Vec::new();

        // covered ids: the assignment's, each once
        let ids: Vec<&str> = assignment.obligations().collect();
        let mut seen = BTreeSet::new();
        for id in &self.covered {
            if !ids.contains(&id.as_str()) {
                findings.push(format!(
                    "- covered `{id}` is not one of the assignment's records; they are {}",
                    ids.join(", ")
                ));
            } else if !seen.insert(id) {
                findings.push(format!("- covered `{id}` is listed twice"));
            }
        }

        // written paths: beneath the root, each file once however spelled
        let mut seen = BTreeSet::new();
        for path in &self.written {
            match beneath(path) {
                Ok(file) => {
                    if !seen.insert(file) {
                        findings.push(format!("- written `{path}` is listed twice"));
                    }
                }
                Err(bad) => findings.push(format!("- written `{path}` {bad}")),
            }
        }

        findings
    }

    /// Returns whether the report covers the requirement `id`.
    #[must_use]
    pub fn covers(&self, id: &str) -> bool {
        self.covered.iter().any(|covered| covered == id)
    }

    /// Returns the obligations of `assignment` the report does not cover, in the assignment's order.
    #[must_use]
    pub fn uncovered<'a>(&self, assignment: &'a Assignment) -> Vec<&'a str> {
        assignment.obligations().filter(|id| !self.covers(id)).collect()
    }
}
