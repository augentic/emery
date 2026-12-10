//! Refines a saved breakdown from the operator's feedback, keeping the id of every item that survives.
//!
//! The [`RefineBrief`] gives the model the pinned proposal's records, the
//! breakdown that stands, and the feedback. The model keeps, revises,
//! splits, merges, or flags the items, or asks the operator instead. The
//! engine holds every item of the breakdown to exactly one account, numbers
//! only new work, and refuses an id moved to an outcome that shares none of
//! its changes. A breakdown drafted for an earlier proposal of the target
//! is refined against the proposal staged now, and a kept id must share a
//! record it named before.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Pinned;
use super::breakdown::{Entry, Item, ItemDraft, Ledger, Reference};
use super::saved::Stored;
use crate::brief::{Brief, Review};
use crate::revision::ItemId;

/// What a refinement's question needs of the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Ask {
    /// The feedback cannot be grounded in the records, so the operator clarifies it.
    Clarify,
    /// The feedback changes what a requirement or decision obliges, so it goes through `specify`.
    Specify,
}

/// A question a refinement puts to the operator in place of a revision.
///
/// Serialises as `ask` and `text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// Whether the operator clarifies the feedback, or takes the change through `specify`.
    ask: Ask,
    /// The question, as a paragraph.
    text: String,
}

impl Question {
    /// Returns what the question needs of the operator.
    #[must_use]
    pub const fn ask(&self) -> Ask {
        self.ask
    }

    /// Returns the question's text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }
}

// What the model made of the feedback: the breakdown's next items, or a
// question for the operator in place of any revision.
pub enum Refinement {
    Revised(Vec<Entry>),
    Asked(Question),
}

// The typed question for a refinement of the breakdown `prior` from the
// operator's `feedback`.
pub struct RefineBrief<'a> {
    ledger: Ledger<'a>,
    prior: &'a Stored,
    feedback: &'a str,
    // whether `prior` was drafted for another proposal, or over another
    // target standing, than the one pinned
    carried: bool,
}

impl<'a> RefineBrief<'a> {
    pub fn new(pinned: &'a Pinned, prior: &'a Stored, feedback: &'a str) -> Self {
        Self {
            ledger: Ledger::of(pinned),
            prior,
            feedback,
            carried: prior.breakdown.pin() != pinned.pin(),
        }
    }

    fn prior_ids(&self) -> Vec<String> {
        self.prior.breakdown.items().iter().map(|item| item.id().to_string()).collect()
    }
}

impl Brief for RefineBrief<'_> {
    type Answer = RefineAnswer;
    type Output = Refinement;

    const NAME: &'static str = "breakdown-refine";
    const PROSE: &'static [&'static str] = &["refine.md"];

    fn tighten(&self, schema: &mut Value) -> Result<(), Error> {
        let ids = self.prior_ids();
        let kept = ids.iter().map(|id| json!(id)).chain([Value::Null]).collect();
        Self::at(schema, "/$defs/ItemDraft/properties/id")?
            .insert("enum".to_owned(), Value::Array(kept));
        let records = Self::at(schema, "/$defs/ItemDraft/properties/records")?;
        records.insert("minItems".to_owned(), json!(1));
        records.insert("items".to_owned(), json!({ "enum": self.ledger.ids() }));
        Self::at(schema, "/$defs/ItemDraft/properties/done_when")?
            .insert("minItems".to_owned(), json!(1));
        Self::at(schema, "/$defs/Flag/properties/id")?.insert("enum".to_owned(), json!(ids));
        Ok(())
    }

    fn verify(&self, answer: &RefineAnswer, review: &mut Review) {
        if let Some(question) = &answer.question {
            if !answer.items.is_empty() || !answer.flagged.is_empty() {
                review.note(
                    "the answer both asks a question and revises the breakdown; give one or the \
                     other",
                );
            }
            review.paragraph(&question.text, "`question` `text`");
            return;
        }

        let prior: BTreeMap<String, &Item> =
            self.prior.breakdown.items().iter().map(|item| (item.id().to_string(), item)).collect();
        let mut accounted: BTreeMap<&str, usize> = BTreeMap::new();
        let unknown = |label: &str, id: &str, review: &mut Review| {
            review.note(format_args!(
                "{label} gives `{id}`, which the breakdown does not hold; leave `id` out for new \
                 work"
            ));
        };

        for (number, item) in (1..).zip(&answer.items) {
            let label = format!("item {number}");
            let changes = self.ledger.check(item, &label, review);
            let Some(id) = &item.id else { continue };
            let Some(before) = prior.get(id) else {
                unknown(&label, id, review);
                continue;
            };
            *accounted.entry(id.as_str()).or_default() += 1;

            // a kept id shares a change with what it named; across proposals
            // the changes may differ, so it shares a record instead
            let (what, named): (&str, Vec<&str>) = if self.carried {
                ("records", before.records().iter().map(Reference::id).collect())
            } else {
                ("changes", before.changes().collect())
            };
            let shares = |record: &&str| {
                if self.carried { item.names(record) } else { changes.contains(record) }
            };
            if !named.iter().any(shares) {
                let named: Vec<String> = named.iter().map(|record| format!("`{record}`")).collect();
                review.note(format_args!(
                    "{label} keeps `{id}` but names none of the {what} it named before ({}); an \
                     id never moves to another outcome, so leave `id` out for new work",
                    named.join(", ")
                ));
            }
        }
        for (number, flag) in (1..).zip(&answer.flagged) {
            let label = format!("flagged item {number}");
            review.line(&flag.reason, format_args!("{label} `reason`"));
            if prior.contains_key(&flag.id) {
                *accounted.entry(flag.id.as_str()).or_default() += 1;
            } else {
                unknown(&label, &flag.id, review);
            }
        }
        for id in prior.keys() {
            match accounted.get(id.as_str()) {
                None => review.note(format_args!(
                    "`{id}` is not accounted for: keep it in `items` or list it in `flagged`"
                )),
                Some(1) => {}
                Some(count) => review.note(format_args!(
                    "`{id}` is given {count} times; exactly one item keeps an id, and the rest \
                     of a split is new work"
                )),
            }
        }
    }

    fn into_output(self, answer: RefineAnswer) -> Result<Refinement, Error> {
        if let Some(Question { ask, text }) = answer.question {
            let text = text.trim().to_owned();
            return Ok(Refinement::Asked(Question { ask, text }));
        }
        let parse = |id: &str| {
            id.parse::<ItemId>()
                .map_err(|error| server_error!("an accepted item gives an invalid id: {error}"))
        };
        let mut entries = answer
            .items
            .into_iter()
            .map(|mut item| {
                let kept = item.id.take().as_deref().map(parse).transpose()?;
                let accepted = self.ledger.accept(item)?;
                Ok(match kept {
                    None => Entry::New(accepted),
                    Some(id) => Entry::Kept(id, accepted),
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        for Flag { id, reason } in answer.flagged {
            let id = parse(&id)?;
            let item = self
                .prior
                .breakdown
                .item(id)
                .ok_or_else(|| server_error!("a flagged item `{id}` is not the breakdown's"))?;
            entries.push(Entry::Flagged(item.clone().flagged(reason.trim().to_owned())));
        }
        Ok(Refinement::Revised(entries))
    }
}

// The records as a draft sees them, then the breakdown that stands, one
// item per JSON line, then the feedback as the operator gave it.
impl Display for RefineBrief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.ledger.fmt(f)?;
        write!(f, "\n\n## Breakdown\n\nRevision `{}`", self.prior.id)?;
        if self.carried {
            write!(
                f,
                ", drafted for proposal `{}`, an earlier proposal than the one the changes list",
                self.prior.breakdown.pin().proposal()
            )?;
        }
        f.write_str(":\n")?;
        for item in self.prior.breakdown.items() {
            let json = serde_json::to_string(item).map_err(|_unserialisable| fmt::Error)?;
            write!(f, "\n- {json}")?;
        }
        write!(f, "\n\n## Feedback\n\n{}", self.feedback.trim())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Emery breakdown refinement")]
pub struct RefineAnswer {
    /// The items that stand as work once the feedback is applied, each one outcome; empty when asking.
    #[serde(default)]
    items: Vec<ItemDraft>,
    /// The breakdown's items that no longer stand as work of their own; empty when asking.
    #[serde(default)]
    flagged: Vec<Flag>,
    /// A question for the operator in place of any revision; absent when revising.
    question: Option<Question>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Flag {
    /// The breakdown's item, `ITEM-NNN`, that no longer stands as work of its own.
    id: String,
    /// Why it no longer stands alone, such as the item that now covers its changes.
    reason: String,
}
