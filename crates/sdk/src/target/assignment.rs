//! Renders an assignment for the build and verify briefs: each operation
//! with the record as the base held it, the records kept, then the proposed
//! specification whole as reference.

use std::fmt::{self, Display, Formatter};

use emery_adapter::spec::{Contract, Decision, Requirement};
use emery_adapter::target::{Assignment, Item, Judged, Operation};

use crate::quoted;

// The sentence naming the commit a build's lent tree sits on.
pub fn base(assignment: &Assignment) -> impl Display + '_ {
    fmt::from_fn(move |f| {
        write!(
            f,
            "The tree sits on commit `{}`, the commit the proposal was drafted over.",
            assignment.base
        )
    })
}

// The sentence naming the commit a verification's lent tree sits on: the
// candidate the engine committed over the base.
pub fn candidate(assignment: &Assignment) -> impl Display + '_ {
    fmt::from_fn(move |f| {
        write!(
            f,
            "The tree sits on the candidate commit the engine made over `{}`, the commit the \
             proposal was drafted over: the build's changes and the proposed specification \
             under `spec/`.",
            assignment.base
        )
    })
}

// The sentence naming what the verification must check, one per record or
// scenario of one.
pub fn judged<'a>(judged: &'a [Judged<'_>]) -> impl Display + 'a {
    fmt::from_fn(move |f| {
        if judged.is_empty() {
            return f.write_str("The assignment names nothing a check must judge.");
        }
        let listed: Vec<String> = judged.iter().map(ToString::to_string).collect();
        write!(f, "Each of these needs at least one check: {}.", listed.join(", "))
    })
}

// The operations, the kept records, and the proposed specification, under
// `##` headings.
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
                "\n\n## Kept records\n\nThe proposal leaves these as the base held them, and they \
                 must stand in the tree, and the verification judges each kept requirement too, \
                 and each kept decision where the proposal edits a definition: {}. Keep them as \
                 they stand.",
                quoted(&assignment.keep)
            )?;
        }
        f.write_str(
            "\n\n## Proposed specification\n\nThe whole specification the proposal makes current, \
             for reference; the operations above are the work.",
        )?;
        let specification = &assignment.specification;
        for requirement in &specification.requirements {
            write!(f, "\n\n{}", Record(requirement, 3))?;
        }
        f.write_str(
            "\n\n## Proposed design\n\nThe whole design the proposal makes current, for \
             reference: decisions the build respects.",
        )?;
        if specification.decisions.is_empty() {
            f.write_str(" It holds no decision.")?;
        }
        for decision in &specification.decisions {
            write!(f, "\n\n{}", Record(decision, 3))?;
        }
        f.write_str(
            "\n\n## Proposed contracts\n\nThe definitions the implementation honours and the \
             recorded examples verification replays, each with its requirements, for reference.",
        )?;
        if specification.contracts.is_empty() {
            f.write_str(" It holds no contract.")?;
        }
        for contract in &specification.contracts {
            write!(f, "\n\n{}", Record(contract, 3))?;
        }
        Ok(())
    })
}

// One operation under its `###` heading.
struct Section<'a>(&'a Operation);

impl Display for Section<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let id = self.0.id();
        let document = match id.split_once('-').map(|(prefix, _)| prefix) {
            Some("ADR") => "design",
            Some("CON") => "contracts",
            _ => "specification",
        };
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
            Item::Contract(contract) => write!(f, "\n\n{}", Record(contract, 4)),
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
        write!(f, "\n\n{}", requirement.statement)?;
        for scenario in &requirement.scenarios {
            write!(f, "\n\nScenario `{}`: {}", scenario.id, scenario.name)?;
            for line in &scenario.given {
                write!(f, "\n- **GIVEN** {line}")?;
            }
            write!(f, "\n- **WHEN** {}", scenario.when)?;
            for outcome in &scenario.then {
                write!(f, "\n- **THEN** {outcome}")?;
            }
        }
        Ok(())
    }
}

impl Display for Record<'_, Decision> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Self(decision, level) = self;
        let heading = "#".repeat(*level);
        write!(f, "{heading} {}: {}", decision.id, decision.title)?;
        write!(f, "\n\nContext: {}\n\nDecision: {}", decision.context, decision.decision)?;
        if !decision.consequences.is_empty() {
            f.write_str("\n\nConsequences:")?;
            for line in &decision.consequences {
                write!(f, "\n- {line}")?;
            }
        }
        Ok(())
    }
}

impl Display for Record<'_, Contract> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Self(contract, level) = self;
        let heading = "#".repeat(*level);
        write!(f, "{heading} {}: {}\n\n{}", contract.id, contract.name, contract.description)?;
        if contract.is_example() {
            return write!(
                f,
                "\n\nA recorded example of {}, verbatim:\n\n{}",
                contract.requirements.join(", "),
                contract.content
            );
        }
        if contract.requirements.is_empty() {
            f.write_str("\n\nApplies to: every requirement; it is system-wide")?;
        } else {
            write!(f, "\n\nApplies to: {}", contract.requirements.join(", "))?;
        }
        write!(f, "\n\nDefinition, verbatim:\n\n{}", contract.content)
    }
}
