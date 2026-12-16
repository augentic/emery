//! Drafts a typed work breakdown of a pinned proposal and holds it to the records it names.
//!
//! A [`Ledger`] lists every record a breakdown may name: each one the
//! proposal adds, changes, or retires, and each one it keeps unchanged. The
//! [`BreakdownBrief`] asks the model to group that change list into
//! outcomes, guided by any feedback the operator gave, or to ask the
//! operator instead when that feedback cannot be applied. The engine checks
//! each item's references, allocates its id, and derives which changes no
//! item covers. A refinement ([`refine`](super::refine)) builds its
//! revision from the same parts.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::spec::{Contract, Decision, Requirement};
use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use super::feedback::{Answered, Feedback, Question};
use super::projection::Binding;
use super::saved::Stored;
use super::{LINEAGE, Pin, Pinned};
use crate::blueprint::{Blueprint, Operation, Summary};
use crate::brief::{Brief, Review};
use crate::id::ItemId;

// The stored shape of a breakdown revision. A change to it moves this
// stamp, and a revision under another is refused on load.
pub const VERSION: u32 = 2;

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

// A record as a proposal stands on it: what the proposal does to the
// record, and a digest of the whole record as the proposal states it, or
// as the base did for a retirement. A change to any field, a scenario's
// included, changes the digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct RecordStamp {
    pub effect: Effect,
    pub fingerprint: String,
}

// What a pinned proposal stands on: its id, every record a breakdown may
// name as the proposal states it, and the digest of every record its base
// states. A published issue is compared against it.
pub struct Stamps {
    proposal: String,
    records: BTreeMap<String, RecordStamp>,
    base: BTreeMap<String, String>,
}

impl Stamps {
    // # Errors
    //
    // A server error when a record does not serialise.
    pub fn of(pinned: &Pinned) -> Result<Self, Error> {
        let ledger = Ledger::of(pinned);
        Ok(Self {
            proposal: pinned.pin.proposal().to_owned(),
            records: ledger.records()?,
            base: ledger.base_fingerprints()?,
        })
    }

    pub fn proposal(&self) -> &str {
        &self.proposal
    }

    // The record `id` as the proposal stands on it.
    pub fn record(&self, id: &str) -> Option<&RecordStamp> {
        self.records.get(id)
    }

    // Whether the base states the record `id` with the digest `fingerprint`.
    pub fn base_holds(&self, id: &str, fingerprint: &str) -> bool {
        self.base.get(id).is_some_and(|held| held == fingerprint)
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

impl Reference {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub const fn effect(&self) -> Effect {
        self.effect
    }
}

// One outcome of a breakdown: what to deliver, when it is done, and the
// records it answers to. A flagged item no longer stands as work of its
// own; it keeps its id and content for the operator to reconcile, and
// covers no change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Item {
    id: ItemId,
    title: String,
    outcome: String,
    done_when: Vec<String>,
    records: Vec<Reference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    flagged: Option<String>,
}

impl Item {
    pub const fn id(&self) -> ItemId {
        self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn outcome(&self) -> &str {
        &self.outcome
    }

    pub fn done_when(&self) -> &[String] {
        &self.done_when
    }

    pub fn records(&self) -> &[Reference] {
        &self.records
    }

    pub const fn is_flagged(&self) -> bool {
        self.flagged.is_some()
    }

    // Why a refinement flagged the item, if it did.
    pub fn flag(&self) -> Option<&str> {
        self.flagged.as_deref()
    }

    // Whether the item names the record `id`, whatever its effect.
    pub fn names(&self, id: &str) -> bool {
        self.records.iter().any(|reference| reference.id == id)
    }

    // The ids of the records the item adds, changes, or retires.
    pub fn changes(&self) -> impl Iterator<Item = &str> {
        self.records
            .iter()
            .filter(|reference| reference.effect.is_change())
            .map(|reference| reference.id.as_str())
    }

    pub fn flagged(mut self, reason: String) -> Self {
        self.flagged = Some(reason);
        self
    }
}

// A breakdown of one pinned proposal for its target's roadmap, as a
// revision stores it. `lineage` is always `LINEAGE`.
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
            flagged: None,
        }
    }
}

// One item of a breakdown being built: new work the engine numbers, an
// item of the parent kept under its id, or a parent's item as it stood,
// flagged.
pub enum Entry {
    New(Accepted),
    Kept(ItemId, Accepted),
    Flagged(Item),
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
    // The breakdown the `entries` make of `pinned`, in their order, given
    // the `bindings` of the issues its roadmap published.
    //
    // New work is numbered above every item `parent` held and every item
    // with a binding, so no id names two outcomes or another item's issue.
    // A kept item whose issue a reused record id separates is new work
    // too, so that issue is never written again.
    pub fn new(
        pinned: &Pinned, parent: Option<&Stored>, entries: Vec<Entry>, bindings: &[Binding],
    ) -> Result<Self, Error> {
        let stamps = Stamps::of(pinned)?;
        let separated: BTreeSet<ItemId> = bindings
            .iter()
            .filter(|binding| binding.is_separated(&stamps))
            .map(|binding| binding.item)
            .collect();

        let held = parent.into_iter().flat_map(|prior| prior.breakdown.items.iter().map(Item::id));
        let mut free = ItemId::free_after(held.chain(bindings.iter().map(|binding| binding.item)));
        let items = entries
            .into_iter()
            .map(|entry| match entry {
                Entry::Kept(id, accepted) if !separated.contains(&id) => Ok(accepted.numbered(id)),
                Entry::New(accepted) | Entry::Kept(_, accepted) => {
                    let id =
                        free.next().ok_or_else(|| server_error!("the item ids are exhausted"))?;
                    Ok(accepted.numbered(id))
                }
                Entry::Flagged(item) => Ok(item),
            })
            .collect::<Result<_, Error>>()?;
        Ok(Self {
            version: VERSION,
            lineage: LINEAGE.to_owned(),
            pin: pinned.pin.clone(),
            parent: parent.map(|prior| prior.id.clone()),
            changes: pinned.summary(),
            items,
        })
    }

    // Whether the breakdown was drafted for `target`'s roadmap.
    pub fn belongs_to(&self, target: &str) -> bool {
        self.pin.target().name == target && self.lineage == LINEAGE
    }

    pub const fn pin(&self) -> &Pin {
        &self.pin
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn item(&self, id: ItemId) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn coverage(&self) -> Coverage {
        let named: BTreeSet<&str> = self
            .items
            .iter()
            .filter(|item| item.flagged.is_none())
            .flat_map(Item::changes)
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
    Contract(&'a Contract),
}

// The record as the specification stores it, one JSON line. The change list
// compares whole records, so every field it compares reaches the model and
// no change reads the same before and after.
impl Display for Record<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let json = match self {
            Self::Requirement(requirement) => serde_json::to_string(requirement),
            Self::Decision(decision) => serde_json::to_string(decision),
            Self::Contract(contract) => serde_json::to_string(contract),
        };
        f.write_str(&json.map_err(|_unserialisable| fmt::Error)?)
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
pub struct Ledger<'a> {
    facts: Vec<Fact<'a>>,
}

impl<'a> Record<'a> {
    // Every record `blueprint` states, requirements, then decisions, then
    // contracts, each with its id.
    fn all(blueprint: &'a Blueprint) -> impl Iterator<Item = (String, Self)> {
        let requirements =
            blueprint.requirements().iter().map(|r| (r.id.clone(), Self::Requirement(r)));
        let decisions = blueprint.decisions().iter().map(|d| (d.id.clone(), Self::Decision(d)));
        let contracts = blueprint.contracts().iter().map(|c| (c.id.clone(), Self::Contract(c)));
        requirements.chain(decisions).chain(contracts)
    }

    fn find(blueprint: &'a Blueprint, id: &str) -> Option<Self> {
        Self::all(blueprint).find(|(known, _)| known == id).map(|(_, record)| record)
    }

    // A digest of the whole record, as the specification stores it.
    fn fingerprint(self, id: &str) -> Result<String, Error> {
        let bytes = match self {
            Self::Requirement(requirement) => serde_json::to_vec(requirement),
            Self::Decision(decision) => serde_json::to_vec(decision),
            Self::Contract(contract) => serde_json::to_vec(contract),
        }
        .map_err(|error| server_error!("serialising record `{id}`: {error}"))?;
        let mut hasher = Sha256::new();
        hasher.update(b"emery record\n");
        hasher.update(&bytes);
        Ok(hex::encode(hasher.finalize()))
    }
}

impl<'a> Ledger<'a> {
    pub fn of(pinned: &'a Pinned) -> Self {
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

    // Every record a breakdown may name, by id, with what the proposal does
    // to it and its digest.
    fn records(&self) -> Result<BTreeMap<String, RecordStamp>, Error> {
        self.facts
            .iter()
            .filter_map(|fact| fact.new.or(fact.old).map(|record| (fact, record)))
            .map(|(fact, record)| {
                let stamp = RecordStamp {
                    effect: fact.effect,
                    fingerprint: record.fingerprint(&fact.id)?,
                };
                Ok((fact.id.clone(), stamp))
            })
            .collect()
    }

    // The digest of every record the base states, by id.
    fn base_fingerprints(&self) -> Result<BTreeMap<String, String>, Error> {
        self.facts
            .iter()
            .filter_map(|fact| fact.old.map(|record| (&fact.id, record)))
            .map(|(id, record)| Ok((id.clone(), record.fingerprint(id)?)))
            .collect()
    }

    fn changes(&self) -> impl Iterator<Item = &Fact<'a>> {
        self.facts.iter().filter(|fact| fact.effect.is_change())
    }

    fn kept(&self) -> impl Iterator<Item = &Fact<'a>> {
        self.facts.iter().filter(|fact| !fact.effect.is_change())
    }

    pub fn ids(&self) -> Vec<&str> {
        self.facts.iter().map(|fact| fact.id.as_str()).collect()
    }

    // Records `draft`'s findings under `label`.
    pub fn check(&self, draft: &ItemDraft, label: &str, review: &mut Review) {
        review.line(&draft.title, format_args!("{label} `title`"));
        review.paragraph(&draft.outcome, format_args!("{label} `outcome`"));
        if draft.done_when.is_empty() {
            review.note(format_args!("{label} states no `done_when` condition"));
        }
        for condition in &draft.done_when {
            review.line(condition, format_args!("{label} `done_when`"));
        }

        let mut named = BTreeSet::new();
        let mut changes = false;
        for record in &draft.records {
            match self.effect(record) {
                None => review.note(format_args!(
                    "{label} names `{record}`, which the proposed specification does not state and the \
                     proposal does not retire"
                )),
                Some(_) if !named.insert(record) => {
                    review.note(format_args!("{label} names `{record}` twice"));
                }
                Some(effect) => changes |= effect.is_change(),
            }
        }
        if !changes {
            review.note(format_args!(
                "{label} names no record the proposal adds, changes, or retires; an unchanged \
                 record constrains an item but is no work of its own"
            ));
        }
    }

    // The item `draft` states, once `check` found nothing. Any id it
    // gives is the caller's to read first.
    pub fn accept(&self, draft: ItemDraft) -> Result<Accepted, Error> {
        let records = draft
            .records
            .into_iter()
            .map(|id| {
                let effect = self
                    .effect(&id)
                    .ok_or_else(|| server_error!("an accepted item names unknown record `{id}`"))?;
                Ok(Reference { id, effect })
            })
            .collect::<Result<_, Error>>()?;
        Ok(Accepted {
            title: draft.title.trim().to_owned(),
            outcome: draft.outcome.trim().to_owned(),
            done_when: draft.done_when.iter().map(|line| line.trim().to_owned()).collect(),
            records,
        })
    }
}

// The changes, each as both sides state it, then the unchanged records.
impl Display for Ledger<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("## Changes\n")?;
        for fact in self.changes() {
            write!(f, "\n- {} ({})", fact.id, fact.effect)?;
            match (fact.old, fact.new) {
                (Some(old), Some(new)) => write!(f, "\n  - before: {old}\n  - after: {new}")?,
                (Some(old), None) => write!(f, "\n  - as the base states it: {old}")?,
                (None, Some(new)) => write!(f, "\n  - as proposed: {new}")?,
                (None, None) => {}
            }
        }
        f.write_str("\n\n## Unchanged records\n")?;
        let mut kept = self.kept().peekable();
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

// The typed question for a first breakdown of a pinned proposal, guided by
// the operator's `feedback` when given. Only guided work may be answered
// with a question.
pub struct BreakdownBrief<'a> {
    ledger: Ledger<'a>,
    feedback: Option<&'a Feedback>,
}

impl<'a> BreakdownBrief<'a> {
    pub fn new(pinned: &'a Pinned, feedback: Option<&'a Feedback>) -> Self {
        Self {
            ledger: Ledger::of(pinned),
            feedback,
        }
    }
}

impl Brief for BreakdownBrief<'_> {
    type Answer = BreakdownAnswer;
    type Output = Answered;

    const NAME: &'static str = "breakdown-draft";
    const PROSE: &'static [&'static str] = &["breakdown.md", "feedback.md"];

    fn tighten(&self, schema: &mut Value) -> Result<(), Error> {
        if self.feedback.is_none() {
            Self::at(schema, "/properties/items")?.insert("minItems".to_owned(), json!(1));
            Self::at(schema, "/properties")?.remove("question");
        }
        let records = Self::at(schema, "/$defs/ItemDraft/properties/records")?;
        records.insert("minItems".to_owned(), json!(1));
        records.insert("items".to_owned(), json!({ "enum": self.ledger.ids() }));
        Self::at(schema, "/$defs/ItemDraft/properties/done_when")?
            .insert("minItems".to_owned(), json!(1));
        // a first draft keeps no item, so it is asked for none
        Self::at(schema, "/$defs/ItemDraft/properties")?.remove("id");
        Ok(())
    }

    fn verify(&self, answer: &BreakdownAnswer, review: &mut Review) {
        if let Some(question) = &answer.question {
            if self.feedback.is_none() {
                review.note("the request carries no feedback to ask about; give `items`");
            }
            question.check(!answer.items.is_empty(), review);
            return;
        }
        if answer.items.is_empty() {
            review.note("the breakdown proposes no item");
        }
        for (number, item) in (1..).zip(&answer.items) {
            let label = format!("item {number}");
            if let Some(id) = &item.id {
                review.note(format_args!("{label} gives the id `{id}`; the engine numbers items"));
            }
            self.ledger.check(item, &label, review);
        }
    }

    fn into_output(self, answer: BreakdownAnswer) -> Result<Answered, Error> {
        if let Some(question) = answer.question {
            return Ok(Answered::Asked(question.trimmed()));
        }
        let entries = answer
            .items
            .into_iter()
            .map(|item| self.ledger.accept(item).map(Entry::New))
            .collect::<Result<_, Error>>()?;
        Ok(Answered::Work(entries))
    }
}

// The records, then the feedback as the operator gave it, if any.
impl Display for BreakdownBrief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.ledger.fmt(f)?;
        if let Some(feedback) = self.feedback {
            write!(f, "\n\n## Feedback\n\n{feedback}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Emery work breakdown")]
pub struct BreakdownAnswer {
    /// The work items, each one outcome a reviewer can call done; empty when asking.
    #[serde(default)]
    items: Vec<ItemDraft>,
    /// A question for the operator in place of any work; absent when drafting.
    question: Option<Question>,
}

// One item as the model states it, in a first draft or a refinement.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ItemDraft {
    /// The breakdown's item this one keeps, `ITEM-NNN`; absent for new work.
    pub id: Option<String>,
    /// A one-line title naming the outcome.
    title: String,
    /// What the item delivers, as a paragraph.
    outcome: String,
    /// The conditions that show the item is done, one line each.
    done_when: Vec<String>,
    /// The ids of the records the item answers to: the changes it delivers and the unchanged records it must preserve.
    records: Vec<String>,
}

impl ItemDraft {
    // Whether the item names the record `id`.
    pub fn names(&self, id: &str) -> bool {
        self.records.iter().any(|record| record == id)
    }
}
