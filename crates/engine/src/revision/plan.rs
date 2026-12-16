//! Defines the typed data and Markdown rendering for `plan.md`.
//!
//! A [`Plan`] contains introductory paragraphs and ordered [`Part`] records.
//! Each part is a subset of the specification that can be built on its own,
//! with the design types it owns and uses and the parts built before it.

use std::fmt::{self, Display, Formatter};

use serde::{Deserialize, Serialize};

use crate::document::{self, ID};
use crate::id::{PartId, ReqId};
use crate::revision;

pub const REQUIREMENTS: &str = "Requirements:";
pub const TYPES: &str = "Types:";
pub const USES: &str = "Uses:";
pub const DEPENDS_ON: &str = "Depends on:";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub emery: u32,
    // The revision this one amends, or `None` when drafted from sources alone.
    pub parent: Option<String>,
    pub preamble: Vec<String>,
    pub parts: Vec<Part>,
}

impl revision::Document for Plan {
    const NAME: &'static str = "plan";
}

impl Display for Plan {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        document::write(f, "Plan", &self.preamble, &self.parts)
    }
}

const HEADING: &str = "## Part:";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Part {
    pub id: PartId,
    // Unique within the plan.
    pub name: String,
    pub requirements: Vec<ReqId>,
    // In the design's order.
    pub types: Vec<String>,
    // In the design's order.
    pub uses: Vec<String>,
    // Acyclic, in id order.
    pub depends_on: Vec<PartId>,
    pub brief: Vec<String>,
}

impl Part {
    // Writes the lists and the brief: everything after the `ID:` line, with
    // no trailing newline, so a projection under another heading renders
    // the part as `plan.md` does.
    pub fn write_lists(&self, f: &mut Formatter<'_>) -> fmt::Result {
        document::write_list(f, REQUIREMENTS, &self.requirements)?;

        // ownership, uses, and order, where there is any
        if !self.types.is_empty() {
            f.write_str("\n")?;
            document::write_list(f, TYPES, &self.types)?;
        }
        if !self.uses.is_empty() {
            f.write_str("\n")?;
            document::write_list(f, USES, &self.uses)?;
        }
        if !self.depends_on.is_empty() {
            f.write_str("\n")?;
            document::write_list(f, DEPENDS_ON, &self.depends_on)?;
        }

        // brief
        for paragraph in &self.brief {
            write!(f, "\n\n{paragraph}")?;
        }
        Ok(())
    }
}

impl Display for Part {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{HEADING} {}\n\n{ID} {}\n", self.name, self.id)?;
        self.write_lists(f)
    }
}
