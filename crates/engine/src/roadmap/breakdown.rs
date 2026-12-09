//! Drafts a typed work breakdown of a pinned proposal and holds it to the records it names.
//!
//! A [`Ledger`] lists every record a breakdown may name: each one the
//! proposal adds, changes, or retires, and each one it keeps unchanged. The
//! [`BreakdownBrief`] asks the model to group that change list into
//! outcomes. The engine checks each item's references, allocates its id, and
//! derives which changes no item covers.

use std::collections::BTreeSet;
use std::fmt::{self, Display, Formatter};

use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::saved::Stored;
use super::{Pin, Pinned};
use crate::brief::{Brief, Review};
use crate::pair::{Decision, Operation, Pair, Requirement, Summary};
use crate::revision::ItemId;

// The stored shape of a breakdown revision. A change to it moves this
// stamp, and a revision under another is refused on load.
pub const VERSION: u32 = 1;

// What a proposal does to a record a breakdown item names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Effect {
    Add,
    Change,
    Retire,
    // The proposal keeps the record as its base states it, so an item
    // naming it must preserve it.
    Keep,
}

impl Effect {
    // Whether the proposal adds, changes, or retires the record, so an item
    // naming it delivers work rather than preserving a constraint.
    const fn is_change(self) -> bool {
        !matches!(self, Self::Keep)
    }
}

impl From<Operation> for Effect {
    fn from(operation: Operation) -> Self {
        match operation {
            Operation::Add => Self::Add,
            Operation::Change => Self::Change,
            Operation::Retire => Self::Retire,
        }
    }
}

// One record a breakdown item names, with what the pinned proposal does to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Reference {
    id: String,
    effect: Effect,
}

// One outcome of a breakdown: what to deliver, when it is done, and the
// records it answers to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Item {
    id: ItemId,
    title: String,
    outcome: String,
    done_when: Vec<String>,
    records: Vec<Reference>,
}

// A breakdown of one pinned proposal for one roadmap lineage of its
// target, as a revision stores it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Breakdown {
    version: u32,
    lineage: String,
    pin: Pin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    changes: Summary,
    items: Vec<Item>,
}

// An accepted item before the engine numbers it.
pub struct Accepted {
    title: String,
    outcome: String,
    done_when: Vec<String>,
    records: Vec<Reference>,
}

impl Accepted {
    fn numbered(self, id: ItemId) -> Item {
        Item {
            id,
            title: self.title,
            outcome: self.outcome,
            done_when: self.done_when,
            records: self.records,
        }
    }
}

/// The changes of a pinned proposal its breakdown's items name, and those none does.
///
/// Serialises as `covered` and `uncovered`, each in the change list's order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Coverage {
    covered: Summary,
    uncovered: Summary,
}

impl Coverage {
    /// Returns the changes some item names.
    #[must_use]
    pub const fn covered(&self) -> &Summary {
        &self.covered
    }

    /// Returns the changes no item names.
    #[must_use]
    pub const fn uncovered(&self) -> &Summary {
        &self.uncovered
    }
}

impl Breakdown {
    // The breakdown the `accepted` items make of `pinned`, each numbered
    // above every item `parent` held so no id names two outcomes.
    pub fn new(
        pinned: &Pinned, lineage: &str, parent: Option<&Stored>, accepted: Vec<Accepted>,
    ) -> Result<Self, Error> {
        let used =
            parent.into_iter().flat_map(|prior| prior.breakdown.items.iter().map(|item| item.id));
        let mut free = ItemId::free_after(used);
        let items = accepted
            .into_iter()
            .map(|accepted| {
                let id = free.next().ok_or_else(|| server_error!("the item ids are exhausted"))?;
                Ok(accepted.numbered(id))
            })
            .collect::<Result<_, Error>>()?;
        Ok(Self {
            version: VERSION,
            lineage: lineage.to_owned(),
            pin: pinned.pin.clone(),
            parent: parent.map(|prior| prior.id.clone()),
            changes: pinned.summary(),
            items,
        })
    }

    // Whether the breakdown was drafted for `target`'s roadmap `lineage`.
    pub fn belongs_to(&self, target: &str, lineage: &str) -> bool {
        self.pin.target().name == target && self.lineage == lineage
    }

    pub fn coverage(&self) -> Coverage {
        let named: BTreeSet<&str> = self
            .items
            .iter()
            .flat_map(|item| &item.records)
            .filter(|reference| reference.effect.is_change())
            .map(|reference| reference.id.as_str())
            .collect();
        let (covered, uncovered) =
            self.changes.0.iter().cloned().partition(|change| named.contains(change.id.as_str()));
        Coverage {
            covered: Summary(covered),
            uncovered: Summary(uncovered),
        }
    }
}

// A record as one side of the proposal states it.
#[derive(Clone, Copy)]
enum Record<'a> {
    Requirement(&'a Requirement),
    Decision(&'a Decision),
}

impl Display for Record<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Requirement(requirement) => {
                write!(f, "`{}`: {}", requirement.subject, requirement.statement)?;
                for scenario in &requirement.scenarios {
                    f.write_str("\n    - ")?;
                    if !scenario.given.is_empty() {
                        write!(f, "given {}, ", scenario.given.join("; "))?;
                    }
                    write!(f, "when {}, then {}", scenario.when, scenario.then)?;
                }
                Ok(())
            }
            Self::Decision(decision) => {
                write!(f, "{}: {}", decision.title, decision.decision)?;
                if decision.requirements.is_empty() {
                    f.write_str(" (applies across every requirement)")
                } else {
                    let governed: Vec<String> =
                        decision.requirements.iter().map(ToString::to_string).collect();
                    write!(f, " (governs {})", governed.join(", "))
                }
            }
        }
    }
}

// One record a breakdown may name: what the proposal does to it, and the
// record as the base and the proposal state it.
struct Fact<'a> {
    id: String,
    effect: Effect,
    old: Option<Record<'a>>,
    new: Option<Record<'a>>,
}

// Every record a breakdown of a pinned proposal may name: the change list
// first, in its order, then each record the proposal keeps unchanged,
// requirements before decisions.
struct Ledger<'a> {
    facts: Vec<Fact<'a>>,
}

impl<'a> Record<'a> {
    // Every record `pair` states, requirements before decisions, each with
    // its id.
    fn all(pair: &'a Pair) -> impl Iterator<Item = (String, Self)> {
        let requirements =
            pair.spec.requirements.iter().map(|r| (r.id.to_string(), Self::Requirement(r)));
        let decisions = pair.design.decisions.iter().map(|d| (d.id.to_string(), Self::Decision(d)));
        requirements.chain(decisions)
    }

    fn find(pair: &'a Pair, id: &str) -> Option<Self> {
        Self::all(pair).find(|(known, _)| known == id).map(|(_, record)| record)
    }
}

impl<'a> Ledger<'a> {
    fn of(pinned: &'a Pinned) -> Self {
        let (base, proposed) = (&pinned.base, &pinned.proposed);
        let summary = pinned.summary();
        let edited = summary.0.iter().map(|change| Fact {
            id: change.id.clone(),
            effect: change.operation.into(),
            old: Record::find(base, &change.id),
            new: Record::find(proposed, &change.id),
        });
        let kept =
            Record::all(proposed).filter(|(id, _)| !summary.names(id)).map(|(id, record)| Fact {
                id,
                effect: Effect::Keep,
                old: Some(record),
                new: Some(record),
            });
        Self {
            facts: edited.chain(kept).collect(),
        }
    }

    fn effect(&self, id: &str) -> Option<Effect> {
        self.facts.iter().find(|fact| fact.id == id).map(|fact| fact.effect)
    }

    fn changes(&self) -> impl Iterator<Item = &Fact<'a>> {
        self.facts.iter().filter(|fact| fact.effect.is_change())
    }

    fn kept(&self) -> impl Iterator<Item = &Fact<'a>> {
        self.facts.iter().filter(|fact| !fact.effect.is_change())
    }
}

// The typed question for a first breakdown of a pinned proposal.
pub struct BreakdownBrief<'a> {
    ledger: Ledger<'a>,
}

impl<'a> BreakdownBrief<'a> {
    pub fn new(pinned: &'a Pinned) -> Self {
        Self {
            ledger: Ledger::of(pinned),
        }
    }
}

impl Brief for BreakdownBrief<'_> {
    type Answer = BreakdownAnswer;
    type Output = Vec<Accepted>;

    const NAME: &'static str = "breakdown-draft";
    const PROSE: &'static [&'static str] = &["breakdown.md"];

    fn tighten(&self, schema: &mut Value) -> Result<(), Error> {
        Self::at(schema, "/properties/items")?.insert("minItems".to_owned(), json!(1));
        let ids: Vec<&str> = self.ledger.facts.iter().map(|fact| fact.id.as_str()).collect();
        let records = Self::at(schema, "/$defs/ItemDraft/properties/records")?;
        records.insert("minItems".to_owned(), json!(1));
        records.insert("items".to_owned(), json!({ "enum": ids }));
        Self::at(schema, "/$defs/ItemDraft/properties/done_when")?
            .insert("minItems".to_owned(), json!(1));
        Ok(())
    }

    fn verify(&self, answer: &BreakdownAnswer, review: &mut Review) {
        if answer.items.is_empty() {
            review.note("the breakdown proposes no item");
        }
        for (number, item) in (1..).zip(&answer.items) {
            let label = format!("item {number}");
            review.line(&item.title, format_args!("{label} `title`"));
            review.paragraph(&item.outcome, format_args!("{label} `outcome`"));
            if item.done_when.is_empty() {
                review.note(format_args!("{label} states no `done_when` condition"));
            }
            for condition in &item.done_when {
                review.line(condition, format_args!("{label} `done_when`"));
            }

            let mut named = BTreeSet::new();
            let mut changes = 0;
            for record in &item.records {
                match self.ledger.effect(record) {
                    None => review.note(format_args!(
                        "{label} names `{record}`, which the proposed pair does not state and \
                         the proposal does not retire"
                    )),
                    Some(_) if !named.insert(record) => {
                        review.note(format_args!("{label} names `{record}` twice"));
                    }
                    Some(effect) if effect.is_change() => changes += 1,
                    Some(_) => {}
                }
            }
            if changes == 0 {
                review.note(format_args!(
                    "{label} names no record the proposal adds, changes, or retires; an \
                     unchanged record constrains an item but is no work of its own"
                ));
            }
        }
    }

    fn into_output(self, answer: BreakdownAnswer) -> Result<Vec<Accepted>, Error> {
        answer
            .items
            .into_iter()
            .map(|draft| {
                let records = draft
                    .records
                    .into_iter()
                    .map(|id| {
                        let effect = self.ledger.effect(&id).ok_or_else(|| {
                            server_error!("an accepted item names unknown record `{id}`")
                        })?;
                        Ok(Reference { id, effect })
                    })
                    .collect::<Result<_, Error>>()?;
                Ok(Accepted {
                    title: draft.title.trim().to_owned(),
                    outcome: draft.outcome.trim().to_owned(),
                    done_when: draft.done_when.iter().map(|line| line.trim().to_owned()).collect(),
                    records,
                })
            })
            .collect()
    }
}

impl Display for BreakdownBrief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("## Changes\n")?;
        for fact in self.ledger.changes() {
            write!(f, "\n- {} ({})", fact.id, fact.effect)?;
            match (fact.old, fact.new) {
                (Some(old), Some(new)) => write!(f, "\n  - before: {old}\n  - after: {new}")?,
                (Some(old), None) => write!(f, "\n  - as the base states it: {old}")?,
                (None, Some(new)) => write!(f, "\n  - as proposed: {new}")?,
                (None, None) => {}
            }
        }
        f.write_str("\n\n## Unchanged records\n")?;
        let mut kept = self.ledger.kept().peekable();
        if kept.peek().is_none() {
            f.write_str("\n(none)")?;
        }
        for fact in kept {
            if let Some(record) = fact.new {
                write!(f, "\n- {}: {record}", fact.id)?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Emery work breakdown")]
pub struct BreakdownAnswer {
    /// The work items, each one outcome a reviewer can call done.
    items: Vec<ItemDraft>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ItemDraft {
    /// A one-line title naming the outcome.
    title: String,
    /// What the item delivers, as a paragraph.
    outcome: String,
    /// The conditions that show the item is done, one line each.
    done_when: Vec<String>,
    /// The ids of the records the item answers to: the changes it delivers and the unchanged records it must preserve.
    records: Vec<String>,
}
