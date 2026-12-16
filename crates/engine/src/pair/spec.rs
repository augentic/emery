//! Defines the grammar 11 specification: behaviour a caller can rely on.
//!
//! A [`Spec`] holds [`Requirement`]s, each with a stable id, a subject, one
//! statement, the observable [`Scenario`]s that show it, and the trigger
//! that reaches it where one is known.

use std::fmt::{self, Display, Formatter};

use emery_adapter::Trigger;
use serde::{Deserialize, Serialize};

use super::{Refusal, filled, trigger_reason};
use crate::document::{self, HEADING, ID};
use crate::id::ReqId;
use crate::revision::{MESSAGE, ROUTE};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    pub emery: u32,
    pub requirements: Vec<Requirement>,
}

impl Display for Spec {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        document::write(f, "Specification", &[], &self.requirements)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    pub id: ReqId,
    pub subject: String,
    pub statement: String,
    // Absent from the document when no source binds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<Trigger>,
    pub scenarios: Vec<Scenario>,
}

impl Requirement {
    pub fn validate(&self) -> Result<(), Refusal> {
        filled(&self.subject, self.id, "subject")?;
        filled(&self.statement, self.id, "statement")?;
        if let Some(reason) = self.trigger.as_ref().and_then(trigger_reason) {
            return Err(Refusal::BadTrigger {
                requirement: self.id,
                reason,
            });
        }
        if self.scenarios.is_empty() {
            return Err(Refusal::NoScenario(self.id));
        }
        for scenario in &self.scenarios {
            for line in &scenario.given {
                filled(line, self.id, "given")?;
            }
            filled(&scenario.when, self.id, "when")?;
            filled(&scenario.then, self.id, "then")?;
        }
        Ok(())
    }
}

impl Display for Requirement {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{HEADING} {}\n\n{ID} {}", self.subject, self.id)?;
        match &self.trigger {
            Some(Trigger::Http(route)) => write!(f, "\n{ROUTE} {route}")?,
            Some(Trigger::Message(name)) => write!(f, "\n{MESSAGE} {name}")?,
            None => {}
        }
        write!(f, "\n\n{}", self.statement)?;
        for (number, scenario) in (1..).zip(&self.scenarios) {
            write!(f, "\n\n#### Scenario {number}\n{scenario}")?;
        }
        Ok(())
    }
}

impl From<&Requirement> for emery_adapter::target::Requirement {
    fn from(requirement: &Requirement) -> Self {
        Self {
            id: requirement.id.to_string(),
            subject: requirement.subject.clone(),
            statement: requirement.statement.clone(),
            trigger: requirement.trigger.clone(),
            scenarios: requirement
                .scenarios
                .iter()
                .map(|scenario| emery_adapter::target::Scenario {
                    given: scenario.given.clone(),
                    when: scenario.when.clone(),
                    then: scenario.then.clone(),
                })
                .collect(),
        }
    }
}

// An observable scenario: its conditions, the action, and the outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub given: Vec<String>,
    pub when: String,
    pub then: String,
}

impl Display for Scenario {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for line in &self.given {
            write!(f, "\n- **GIVEN** {line}")?;
        }
        write!(f, "\n- **WHEN** {}\n- **THEN** {}", self.when, self.then)
    }
}
