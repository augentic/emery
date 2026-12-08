//! Renders an assignment for the build and verify briefs: each operation
//! with the record as the base held it, the records kept, then the proposed
//! pair whole as reference.

use std::fmt::{self, Display, Formatter};

use emery_adapter::Trigger;
use emery_adapter::target::{Assignment, Decision, Item, Operation, Requirement};

use crate::quoted;

// The sentence naming the commit a build's lent tree sits on.
pub fn base(assignment: &Assignment) -> impl Display + '_ {
    fmt::from_fn(move |f| match &assignment.base {
        Some(commit) => write!(
            f,
            "The tree sits on commit `{commit}`, the commit the proposal was drafted over."
        ),
        None => f.write_str("The target is new: the tree sits on no commit yet."),
    })
}

// The sentence naming the commit a verification's lent tree sits on: the
// candidate the engine committed over the base.
pub fn candidate(assignment: &Assignment) -> impl Display + '_ {
    fmt::from_fn(move |f| match &assignment.base {
        Some(commit) => write!(
            f,
            "The tree sits on the candidate commit the engine made over `{commit}`, the commit \
             the proposal was drafted over: the build's changes and the proposed pair under \
             `spec/`."
        ),
        None => f.write_str(
            "The target is new: the tree sits on the candidate commit the engine made as its \
             first, holding the build's files and the proposed pair under `spec/`.",
        ),
    })
}

// The sentence naming what the verification must check, one per record or
// scenario of one.
pub fn judged(assignment: &Assignment) -> impl Display + '_ {
    fmt::from_fn(move |f| {
        let judged = assignment.judged();
        if judged.is_empty() {
            return f.write_str("The assignment names nothing a check must judge.");
        }
        let listed: Vec<String> = judged.iter().map(ToString::to_string).collect();
        write!(f, "Each of these needs at least one check: {}.", listed.join(", "))
    })
}

// The operations, the kept records, and the proposed pair, under `##`
// headings.
pub fn work(assignment: &Assignment) -> impl Display + '_ {
    fmt::from_fn(move |f| {
        f.write_str("## Operations\n\n")?;
        if assignment.operations.is_empty() {
            f.write_str("The proposal adds, changes, and retires nothing.")?;
        }
        for (position, operation) in assignment.operations.iter().enumerate() {
            if position > 0 {
                f.write_str("\n\n")?;
            }
            write!(f, "{}", Section(operation))?;
        }
        if !assignment.keep.is_empty() {
            write!(
                f,
                "\n\n## Kept records\n\nThe proposal leaves these as the base held them, and this \
                 is the target's first build, so they must stand in the tree, and the \
                 verification judges each kept requirement too: {}. Keep them as they stand.",
                quoted(&assignment.keep)
            )?;
        }
        f.write_str(
            "\n\n## Proposed specification\n\nThe whole specification the proposal makes current, \
             for reference; the operations above are the work.",
        )?;
        for requirement in &assignment.requirements {
            write!(f, "\n\n{}", Record(requirement, 3))?;
        }
        f.write_str(
            "\n\n## Proposed design\n\nThe whole design the proposal makes current, for \
             reference.",
        )?;
        if assignment.decisions.is_empty() {
            f.write_str(" It holds no decision.")?;
        }
        for decision in &assignment.decisions {
            write!(f, "\n\n{}", Record(decision, 3))?;
        }
        Ok(())
    })
}

// One operation under its `###` heading.
struct Section<'a>(&'a Operation);

impl Display for Section<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let id = self.0.id();
        let document = if id.starts_with("ADR-") { "design" } else { "specification" };
        let old = match self.0 {
            Operation::Add { .. } => {
                return write!(
                    f,
                    "### Add `{id}`\n\nThe proposal adds it, as the proposed {document} below \
                     states it."
                );
            }
            Operation::Change { old } => {
                write!(
                    f,
                    "### Change `{id}`\n\nThe proposal changes it to what the proposed {document} \
                     below states. Where the new record supersedes the old, so do its code and \
                     tests. The base held it as:"
                )?;
                old
            }
            Operation::Retire { old } => {
                write!(
                    f,
                    "### Retire `{id}`\n\nThe proposal retires it: what it states must be gone, and \
                     nothing another record still needs goes with it. The base held it as:"
                )?;
                old
            }
        };
        match old {
            Item::Requirement(requirement) => write!(f, "\n\n{}", Record(requirement, 4)),
            Item::Decision(decision) => write!(f, "\n\n{}", Record(decision, 4)),
        }
    }
}

// A record under a heading of the given level, its parts one level below.
struct Record<'a, R>(&'a R, usize);

impl Display for Record<'_, Requirement> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Self(requirement, level) = self;
        let heading = "#".repeat(*level);
        write!(f, "{heading} {}: {}", requirement.id, requirement.subject)?;
        match &requirement.trigger {
            Some(Trigger::Http(route)) => write!(f, "\n\nRoute: {route}")?,
            Some(Trigger::Message(name)) => write!(f, "\n\nMessage: {name}")?,
            None => {}
        }
        write!(f, "\n\n{}", requirement.statement)?;
        for (number, scenario) in (1..).zip(&requirement.scenarios) {
            write!(f, "\n\nScenario {number}")?;
            for line in &scenario.given {
                write!(f, "\n- **GIVEN** {line}")?;
            }
            write!(f, "\n- **WHEN** {}\n- **THEN** {}", scenario.when, scenario.then)?;
        }
        Ok(())
    }
}

impl Display for Record<'_, Decision> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Self(decision, level) = self;
        let heading = "#".repeat(*level);
        write!(f, "{heading} {}: {}", decision.id, decision.title)?;
        if decision.requirements.is_empty() {
            f.write_str("\n\nRequirements: none; it is cross-cutting")?;
        } else {
            write!(f, "\n\nRequirements: {}", decision.requirements.join(", "))?;
        }
        write!(f, "\n\nContext: {}\n\nDecision: {}", decision.context, decision.decision)
    }
}
