//! Defines the grammar 11 design: the decisions the code must respect.
//!
//! A [`Design`] holds architecture decision records, each a [`Decision`]
//! with a stable id, a title, the requirements it governs, its context, and
//! the choice a source made. It holds no rationale, alternatives, or survey
//! of the code.

use std::fmt::{self, Display, Formatter};

use serde::{Deserialize, Serialize};

use super::{Refusal, filled};
use crate::document;
use crate::id::{AdrId, ReqId};
use crate::revision::REQUIREMENTS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    pub emery: u32,
    pub decisions: Vec<Decision>,
}

impl Display for Design {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        document::write(f, "Design", &[], &self.decisions)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub id: AdrId,
    pub title: String,
    // The requirements the decision governs; none for a cross-cutting one.
    pub requirements: Vec<ReqId>,
    pub context: String,
    #[expect(clippy::struct_field_names, reason = "an ADR's own section name and JSON key")]
    pub decision: String,
}

impl Decision {
    pub fn validate(&self) -> Result<(), Refusal> {
        filled(&self.title, self.id, "title")?;
        filled(&self.context, self.id, "context")?;
        filled(&self.decision, self.id, "decision")
    }
}

impl Decision {
    // The decision one heading level below its place in a design, for a
    // section that holds it: `### ADR-NNN: title`, then `#### Context`.
    pub fn nested(&self) -> impl Display + '_ {
        fmt::from_fn(|f| self.write(f, 3))
    }

    fn write(&self, f: &mut Formatter<'_>, level: usize) -> fmt::Result {
        let (heading, section) = ("#".repeat(level), "#".repeat(level + 1));
        write!(f, "{heading} {}: {}\n\n", self.id, self.title)?;
        document::write_list(f, REQUIREMENTS, &self.requirements)?;
        write!(
            f,
            "\n\n{section} Context\n\n{}\n\n{section} Decision\n\n{}",
            self.context, self.decision
        )
    }
}

impl From<&Decision> for emery_adapter::target::Decision {
    fn from(decision: &Decision) -> Self {
        Self {
            id: decision.id.to_string(),
            title: decision.title.clone(),
            requirements: decision.requirements.iter().map(ToString::to_string).collect(),
            context: decision.context.clone(),
            decision: decision.decision.clone(),
        }
    }
}

impl Display for Decision {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.write(f, 2)
    }
}
