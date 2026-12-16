//! Projects the three documents of a specification, and each record of one, as Markdown.

use std::fmt::{self, Display, Formatter};

use emery_adapter::spec::{Contract, Decision, Requirement};

use super::{Contracts, Design, Requirements};
use crate::document::{self, HEADING, ID};

impl Display for Requirements {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let blocks = self.requirements.iter().map(|r| fmt::from_fn(move |f| requirement(f, r)));
        document::write(f, "Specification", &[], blocks)
    }
}

impl Display for Design {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let blocks = self.decisions.iter().map(|d| fmt::from_fn(move |f| decision(f, d, 2)));
        document::write(f, "Design", &[], blocks)
    }
}

impl Display for Contracts {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let blocks = self.contracts.iter().map(|c| fmt::from_fn(move |f| contract(f, c, 2)));
        document::write(f, "Contracts", &[], blocks)
    }
}

// A requirement under its `### Requirement:` heading, each scenario at `####`.
pub fn requirement(f: &mut Formatter<'_>, requirement: &Requirement) -> fmt::Result {
    write!(
        f,
        "{HEADING} {}\n\n{ID} {}\n\n{}",
        requirement.subject, requirement.id, requirement.statement
    )?;
    for scenario in &requirement.scenarios {
        write!(f, "\n\n#### {}: {}\n", scenario.id, scenario.name)?;
        for condition in &scenario.given {
            write!(f, "\n- **GIVEN** {condition}")?;
        }
        write!(f, "\n- **WHEN** {}", scenario.when)?;
        for outcome in &scenario.then {
            write!(f, "\n- **THEN** {outcome}")?;
        }
    }
    Ok(())
}

// A decision under a heading at `level`, its sections one level below.
pub fn decision(f: &mut Formatter<'_>, decision: &Decision, level: usize) -> fmt::Result {
    let (heading, section) = ("#".repeat(level), "#".repeat(level + 1));
    write!(
        f,
        "{heading} {}: {}\n\n{section} Context\n\n{}\n\n{section} Decision\n\n{}",
        decision.id, decision.title, decision.context, decision.decision
    )?;
    if !decision.consequences.is_empty() {
        write!(f, "\n\n{section} Consequences\n")?;
        for line in &decision.consequences {
            write!(f, "\n- {line}")?;
        }
    }
    Ok(())
}

// A contract under a heading at `level`: what it defines, the requirements it
// applies to, and its definition as written.
pub fn contract(f: &mut Formatter<'_>, contract: &Contract, level: usize) -> fmt::Result {
    let (heading, section) = ("#".repeat(level), "#".repeat(level + 1));
    write!(f, "{heading} {}: {}\n\n{}\n\n", contract.id, contract.name, contract.description)?;
    if contract.requirements.is_empty() {
        f.write_str("Applies to: every requirement")?;
    } else {
        write!(f, "Applies to: {}", contract.requirements.join(", "))?;
    }
    write!(f, "\n\n{section} Definition\n\n{}", contract.content)
}
