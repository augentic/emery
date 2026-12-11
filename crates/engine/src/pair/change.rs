//! Compares a proposed pair with the pair it was drafted over, record by record.
//!
//! Requirements are matched by [`ReqId`] and decisions by [`AdrId`]:
//!
//! - a record only the proposal holds is added;
//! - one both hold differently is changed;
//! - one only the baseline holds is retired.
//!
//! Each carries the whole record as each side holds it. A record both hold
//! equal is no change, and neither is the order the records stand in.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use emery_adapter::target::{self, Item};
use serde::ser::{SerializeSeq as _, Serializer};
use serde::{Deserialize, Serialize};

use super::{Decision, Pair, Requirement};
use crate::revision::{AdrId, ReqId};

/// What a proposal does to one requirement or decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Operation {
    /// The proposal states a record its baseline lacks.
    Add,
    /// The proposal and its baseline state the record differently.
    Change,
    /// The baseline states a record the proposal lacks.
    Retire,
}

/// One record a proposal adds, changes, or retires, named by its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Change {
    /// What the proposal does to the record.
    pub operation: Operation,
    /// The record's id: `REQ-NNN` for a requirement, `ADR-NNN` for a decision.
    pub id: String,
}

impl Display for Change {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.operation, self.id)
    }
}

/// Every record a proposal adds, changes, or retires: requirements, then decisions, each in id order.
///
/// It displays as one line, such as `3 changes: retire REQ-001, change
/// REQ-002, change ADR-001`, or `0 changes`, and serialises as the list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Summary(pub Vec<Change>);

impl Summary {
    /// Returns whether the summary lists no change.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns whether the proposal adds, changes, or retires the record `id` names.
    #[must_use]
    pub fn names(&self, id: &str) -> bool {
        self.0.iter().any(|change| change.id == id)
    }
}

impl Display for Summary {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let count = self.0.len();
        write!(f, "{count} change{}", if count == 1 { "" } else { "s" })?;
        for (position, change) in self.0.iter().enumerate() {
            f.write_str(if position == 0 { ": " } else { ", " })?;
            write!(f, "{change}")?;
        }
        Ok(())
    }
}

// The records a proposal adds, changes, or retires against the pair it was
// drafted over. It is derived from the two pairs whenever it is needed and
// never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    requirements: Vec<Edit<Requirement>>,
    decisions: Vec<Edit<Decision>>,
}

impl Changes {
    pub fn between(base: &Pair, proposed: &Pair) -> Self {
        Self {
            requirements: compare(&base.spec.requirements, &proposed.spec.requirements),
            decisions: compare(&base.design.decisions, &proposed.design.decisions),
        }
    }

    pub fn summary(&self) -> Summary {
        Summary(
            self.requirements
                .iter()
                .map(Edit::change)
                .chain(self.decisions.iter().map(Edit::change))
                .collect(),
        )
    }

    // The same list as a target adapter is assigned it, each change and
    // retirement carrying the record as the base held it.
    pub fn operations(&self) -> Vec<target::Operation> {
        self.requirements
            .iter()
            .map(|edit| edit.operation(|old| Item::Requirement(old.into())))
            .chain(
                self.decisions.iter().map(|edit| edit.operation(|old| Item::Decision(old.into()))),
            )
            .collect()
    }
}

// One entry per edit, requirements first, each `{ operation, id, old, new }`
// with the side an add or a retire lacks omitted.
impl Serialize for Changes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut list =
            serializer.serialize_seq(Some(self.requirements.len() + self.decisions.len()))?;
        for edit in &self.requirements {
            list.serialize_element(edit)?;
        }
        for edit in &self.decisions {
            list.serialize_element(edit)?;
        }
        list.end()
    }
}

// `# Changes` and the summary line, then one `##` section per edit, with one
// trailing newline.
impl Display for Changes {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "# Changes\n\n{}", self.summary())?;
        for edit in &self.requirements {
            write!(f, "\n\n{edit}")?;
        }
        for edit in &self.decisions {
            write!(f, "\n\n{edit}")?;
        }
        f.write_str("\n")
    }
}

// A record a pair document holds under a stable id.
trait Record: Clone + PartialEq + Serialize {
    type Id: Copy + Ord + Display;

    fn id(&self) -> Self::Id;

    // The record as a section beneath an edit's `##` heading: its own
    // heading at `###`, its parts below it.
    fn write_nested(&self, f: &mut Formatter<'_>) -> fmt::Result;
}

impl Record for Requirement {
    type Id = ReqId;

    fn id(&self) -> ReqId {
        self.id
    }

    // a requirement's projection already opens at `###`, as `show spec` has it
    fn write_nested(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

impl Record for Decision {
    type Id = AdrId;

    fn id(&self) -> AdrId {
        self.id
    }

    fn write_nested(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.nested())
    }
}

// What a proposal does to one record, with the whole record as each side
// holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Edit<R> {
    Add { new: R },
    Change { old: R, new: R },
    Retire { old: R },
}

impl<R: Record> Edit<R> {
    fn operation(&self, item: impl Fn(&R) -> Item) -> target::Operation {
        match self {
            Self::Add { new } => target::Operation::Add {
                id: new.id().to_string(),
            },
            Self::Change { old, .. } => target::Operation::Change { old: item(old) },
            Self::Retire { old } => target::Operation::Retire { old: item(old) },
        }
    }

    fn change(&self) -> Change {
        let (operation, record) = match self {
            Self::Add { new } => (Operation::Add, new),
            Self::Change { new, .. } => (Operation::Change, new),
            Self::Retire { old } => (Operation::Retire, old),
        };
        Change {
            operation,
            id: record.id().to_string(),
        }
    }
}

impl<R: Record> Serialize for Edit<R> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (old, new) = match self {
            Self::Add { new } => (None, Some(new)),
            Self::Change { old, new } => (Some(old), Some(new)),
            Self::Retire { old } => (Some(old), None),
        };
        Entry {
            change: self.change(),
            old,
            new,
        }
        .serialize(serializer)
    }
}

impl<R: Record> Display for Edit<R> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Add { new } => {
                write!(f, "## Add {}\n\n", new.id())?;
                new.write_nested(f)
            }
            Self::Change { old, new } => {
                write!(f, "## Change {}\n\n**Before**\n\n", new.id())?;
                old.write_nested(f)?;
                f.write_str("\n\n**After**\n\n")?;
                new.write_nested(f)
            }
            Self::Retire { old } => {
                write!(f, "## Retire {}\n\n", old.id())?;
                old.write_nested(f)
            }
        }
    }
}

#[derive(Serialize)]
struct Entry<'a, R> {
    #[serde(flatten)]
    change: Change,
    #[serde(skip_serializing_if = "Option::is_none")]
    old: Option<&'a R>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new: Option<&'a R>,
}

// Each record of either side matched by its id, in id order. A valid pair
// holds each id once per document.
fn compare<R: Record>(base: &[R], proposed: &[R]) -> Vec<Edit<R>> {
    let mut sides: BTreeMap<R::Id, (Option<&R>, Option<&R>)> = BTreeMap::new();
    for record in base {
        sides.entry(record.id()).or_default().0 = Some(record);
    }
    for record in proposed {
        sides.entry(record.id()).or_default().1 = Some(record);
    }
    sides
        .into_values()
        .filter_map(|sides| match sides {
            (None, Some(new)) => Some(Edit::Add { new: new.clone() }),
            (Some(old), None) => Some(Edit::Retire { old: old.clone() }),
            (Some(old), Some(new)) if old != new => Some(Edit::Change {
                old: old.clone(),
                new: new.clone(),
            }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::Changes;
    use crate::pair::Pair;

    const CURRENT_SPEC: &[u8] =
        include_bytes!("../../../../design/order-export/current/spec/spec.json");
    const CURRENT_DESIGN: &[u8] =
        include_bytes!("../../../../design/order-export/current/spec/design.json");

    // `specify` carries records in the baseline's order, so a reorder alone
    // never reaches the CLI; the comparison must still read it as no change.
    #[test]
    fn reordered() {
        let mut base =
            Pair::read(Some(CURRENT_SPEC), Some(CURRENT_DESIGN)).expect("reads").expect("a pair");
        let mut second = base.design.decisions[0].clone();
        second.id = "ADR-002".parse().expect("decision id");
        second.requirements.clear();
        base.design.decisions.push(second);

        let mut proposed = base.clone();
        proposed.spec.requirements.reverse();
        proposed.design.decisions.reverse();

        assert_ne!(proposed, base, "the documents differ in order");
        let summary = Changes::between(&base, &proposed).summary();
        assert!(summary.0.is_empty(), "{summary:?}");
        assert_eq!(summary.to_string(), "0 changes");
    }
}
