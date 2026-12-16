//! Projects grammar 12 requirements and decisions as Markdown.

use std::fmt::{self, Display, Formatter};

use super::{Decision, Design, Requirement, Requirements, Scenario};
use crate::document::{self, HEADING, ID};

impl Display for Requirements {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        document::write(f, "Specification", &[], &self.requirements)
    }
}

impl Display for Requirement {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{HEADING} {}\n\n{ID} {}\n\n{}", self.subject, self.id, self.statement)?;
        for scenario in &self.scenarios {
            write!(f, "\n\n{scenario}")?;
        }
        Ok(())
    }
}

impl Display for Scenario {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        writeln!(f, "#### {}: {}", self.id, self.name)?;
        for condition in &self.given {
            write!(f, "\n- **GIVEN** {condition}")?;
        }
        write!(f, "\n- **WHEN** {}", self.when)?;
        for outcome in &self.then {
            write!(f, "\n- **THEN** {outcome}")?;
        }
        Ok(())
    }
}

impl Display for Design {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        document::write(f, "Design", &[], &self.decisions)
    }
}

impl Display for Decision {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "## {}: {}\n\n### Context\n\n{}\n\n### Decision\n\n{}",
            self.id, self.title, self.context, self.decision
        )?;
        if !self.consequences.is_empty() {
            write!(f, "\n\n### Consequences\n")?;
            for line in &self.consequences {
                write!(f, "\n- {line}")?;
            }
        }
        Ok(())
    }
}
