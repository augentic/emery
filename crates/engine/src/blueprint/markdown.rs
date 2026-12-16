//! Projects grammar 12 requirements and decisions as Markdown.

use std::fmt::{self, Display, Formatter};

use super::{Decision, Design, Requirement, Requirements, Scenario};
use crate::document::{self, HEADING, ID};

// One shared record projected as a Markdown block. The records are
// `emery_adapter`'s, so the engine projects them through its own type.
struct Block<'a, T>(&'a T);

impl Display for Requirements {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        document::write(f, "Specification", &[], self.requirements.iter().map(Block))
    }
}

impl Display for Block<'_, Requirement> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Self(requirement) = self;
        write!(
            f,
            "{HEADING} {}\n\n{ID} {}\n\n{}",
            requirement.subject, requirement.id, requirement.statement
        )?;
        for scenario in &requirement.scenarios {
            write!(f, "\n\n{}", Block(scenario))?;
        }
        Ok(())
    }
}

impl Display for Block<'_, Scenario> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Self(scenario) = self;
        writeln!(f, "#### {}: {}", scenario.id, scenario.name)?;
        for condition in &scenario.given {
            write!(f, "\n- **GIVEN** {condition}")?;
        }
        write!(f, "\n- **WHEN** {}", scenario.when)?;
        for outcome in &scenario.then {
            write!(f, "\n- **THEN** {outcome}")?;
        }
        Ok(())
    }
}

impl Display for Design {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        document::write(f, "Design", &[], self.decisions.iter().map(Block))
    }
}

impl Display for Block<'_, Decision> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Self(decision) = self;
        write!(
            f,
            "## {}: {}\n\n### Context\n\n{}\n\n### Decision\n\n{}",
            decision.id, decision.title, decision.context, decision.decision
        )?;
        if !decision.consequences.is_empty() {
            write!(f, "\n\n### Consequences\n")?;
            for line in &decision.consequences {
                write!(f, "\n- {line}")?;
            }
        }
        Ok(())
    }
}
