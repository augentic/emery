//! Traces which published issues a breakdown revision affects, and why.
//!
//! The trace compares what Emery last applied to each issue (its binding's
//! record effects and fingerprints) with the revision's items and the
//! staged proposal's records, through an index from record ids to the items
//! that name them on either side. It reads storage only: no GitHub call, no
//! model turn, and no write.
//!
//! A record a binding named as an addition is provisional: another proposal
//! can give its id to different content. Unless the base now holds the
//! record exactly as it was published, such an issue is separated: it is
//! left as it is, and the new work is published as other items.

use std::fmt::{self, Display, Formatter};

use omnia_sdk::Error;
use serde::Serialize;

use super::breakdown::{Effect, Item, RecordStamp, Stamps};
use super::projection::{Applied, Binding};
use super::publish::{described, render};
use super::saved::{Head, Stored};
use super::{Pin, Pinned, pin};
use crate::github::Issue;
use crate::revision::ItemId;
use crate::vcs::TargetRef;

/// The published issues a breakdown revision affects, and the items it would add.
///
/// Serialises as the `revision` traced, the staged `proposal` it was
/// drafted for, the revision last `published` where one was, one entry per
/// item Emery started to publish in `issues`, and the standing items it
/// never started to publish in `create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Trace {
    revision: String,
    proposal: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    published: Option<String>,
    issues: Vec<Traced>,
    create: Vec<ItemId>,
}

impl Trace {
    pub(crate) fn issues(&self) -> &[Traced] {
        &self.issues
    }

    // The issues that need the operator's attention: each with a finding,
    // or an action other than `unchanged`.
    pub(crate) fn affected(&self) -> impl Iterator<Item = &Traced> {
        self.issues
            .iter()
            .filter(|traced| !traced.findings.is_empty() || traced.action != Action::Unchanged)
    }

    // The items whose issues are separated, so the revision never writes
    // them.
    pub(crate) fn separated(&self) -> impl Iterator<Item = ItemId> {
        self.issues
            .iter()
            .filter(|traced| traced.action == Action::Separated)
            .map(|traced| traced.item)
    }
}

/// One item's issue, as far as Emery published it, what the revision would do with it, and why it needs attention.
///
/// Serialises as the `item`, its `issue` (`id`, `url`) where known, the
/// `proposal` it was last published from, its `action`, and its
/// `findings`. An issue is affected when it has a finding or its action
/// is not `unchanged`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Traced {
    item: ItemId,
    #[serde(skip_serializing_if = "Option::is_none")]
    issue: Option<Issue>,
    proposal: String,
    action: Action,
    findings: Vec<Finding>,
}

/// What a breakdown revision would do with a published issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Action {
    /// The item stands, and its managed title or body would change.
    Update,
    /// The item stands, and its managed title and body would read the same.
    Unchanged,
    /// A record id the issue was published with now names other work, so the issue is left as it is and that work is published as other items; its binding is kept and nothing is planned for it.
    Separated,
    /// The item is flagged or gone, so the issue is potentially redundant; its binding is kept and nothing is planned for it.
    ReportOnly,
    /// The item's create may have landed with its issue not yet found; publishing resumes it, and nothing else is planned for it.
    Pending,
}

/// One reason a published issue needs attention.
///
/// Serialises with `kind` naming the variant, beside its fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum Finding {
    /// The revision no longer holds the item.
    Dropped,
    /// A refinement flagged the item as no longer standing alone.
    Flagged {
        /// Why the item was flagged.
        reason: String,
    },
    /// The record reads differently from what was published, a scenario's change included.
    Changed {
        /// The record's id.
        record: String,
    },
    /// The staged proposal withdraws the record.
    Withdrawn {
        /// The record's id.
        record: String,
    },
    /// No item of the revision can name the record any more.
    Absent {
        /// The record's id.
        record: String,
    },
    /// The record's id names different content, and the record as published never became current.
    Replacement {
        /// The record's id.
        record: String,
    },
    /// The item no longer names the record, and these other items now do.
    Moved {
        /// The record's id.
        record: String,
        /// The items that name it now, each with its issue where known.
        to: Vec<Holder>,
    },
    /// The item no longer names the record, and no other item does.
    Unlinked {
        /// The record's id.
        record: String,
    },
    /// The item now names the record, which these other issues named when published.
    Linked {
        /// The record's id.
        record: String,
        /// The items that named it, each with its issue where known.
        from: Vec<Holder>,
    },
}

impl Traced {
    pub(crate) const fn item(&self) -> ItemId {
        self.item
    }

    pub(crate) const fn action(&self) -> Action {
        self.action
    }
}

/// A work item, with its issue where one is known.
///
/// Serialises as `item` and, where known, `issue`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Holder {
    item: ItemId,
    #[serde(skip_serializing_if = "Option::is_none")]
    issue: Option<Issue>,
}

// A saved revision, the proposal it was drafted for, and what its roadmap
// last published: everything a trace compares, read once.
pub struct Tracer {
    pin: Pin,
    revision: Stored,
    stamps: Stamps,
    applied: Option<Applied>,
}

impl Tracer {
    // Reads what a trace of `target`'s roadmap at `revision` compares.
    // Refusals are as `roadmap::trace` documents.
    pub async fn open(target: TargetRef, revision: &str) -> Result<Self, Error> {
        let pinned = pin(target).await?;
        let name = pinned.pin.target.name.clone();
        let stored = Head::read(&name).await?.require(revision)?.clone();
        stored.drafted_for(&pinned)?;
        let applied = Applied::read(&name).await?;
        Self::new(pinned, stored, applied)
    }

    // Compares `revision`, drafted for `pinned`, with `applied`, what its
    // roadmap last published.
    //
    // # Errors
    //
    // A server error when a record does not serialise.
    pub fn new(pinned: Pinned, revision: Stored, applied: Option<Applied>) -> Result<Self, Error> {
        Ok(Self {
            stamps: Stamps::of(&pinned)?,
            pin: pinned.into_pin(),
            revision,
            applied,
        })
    }

    pub const fn pin(&self) -> &Pin {
        &self.pin
    }

    pub const fn revision(&self) -> &Stored {
        &self.revision
    }

    // What the staged proposal stands on.
    pub const fn stamps(&self) -> &Stamps {
        &self.stamps
    }

    // Each published issue, what the revision would do with it and why, and
    // the items to create.
    pub fn trace(&self) -> Trace {
        let issues = self
            .applied
            .iter()
            .flat_map(|applied| applied.items.iter().map(|binding| self.traced(applied, binding)))
            .collect();
        let create = self
            .standing()
            .filter(|item| self.binding(item.id()).is_none())
            .map(Item::id)
            .collect();
        Trace {
            revision: self.revision.id.clone(),
            proposal: self.pin.proposal().to_owned(),
            published: self.applied.as_ref().map(|applied| applied.revision.clone()),
            issues,
            create,
        }
    }

    fn target(&self) -> &str {
        &self.pin.target().name
    }

    fn bindings(&self) -> &[Binding] {
        self.applied.as_ref().map_or(&[], |applied| &applied.items)
    }

    // The revision's items that stand as work.
    fn standing(&self) -> impl Iterator<Item = &Item> {
        self.revision.breakdown.items().iter().filter(|item| !item.is_flagged())
    }

    fn binding(&self, item: ItemId) -> Option<&Binding> {
        self.bindings().iter().find(|binding| binding.item == item)
    }

    fn holder(&self, item: ItemId) -> Holder {
        Holder::new(item, self.binding(item).and_then(|binding| binding.issue.clone()))
    }

    // The trace of `binding`, one of `applied`'s.
    fn traced(&self, applied: &Applied, binding: &Binding) -> Traced {
        let item = self.revision.breakdown.item(binding.item);
        let stands = item.filter(|item| !item.is_flagged());
        let mut findings = Vec::new();
        match item.map(Item::flag) {
            None => findings.push(Finding::Dropped),
            Some(Some(reason)) => findings.push(Finding::Flagged {
                reason: reason.to_owned(),
            }),
            Some(None) => {}
        }
        let names = |id: &str| stands.is_some_and(|item| item.names(id));

        // the records it was published with: their content, then their link
        let replaced: Vec<&str> = binding.replaced(&self.stamps).collect();
        for (id, published) in &binding.content.records {
            findings.extend(self.content(id, published, replaced.contains(&id.as_str())));
            if !names(id) {
                let to: Vec<Holder> = self
                    .standing()
                    .filter(|other| other.id() != binding.item && other.names(id))
                    .map(|other| self.holder(other.id()))
                    .collect();
                let record = id.clone();
                findings.push(if to.is_empty() {
                    Finding::Unlinked { record }
                } else {
                    Finding::Moved { record, to }
                });
            }
        }

        // the records it names now and was not published with
        for reference in stands.map_or(&[][..], Item::records) {
            let id = reference.id();
            if binding.content.records.contains_key(id) {
                continue;
            }
            let from = self
                .bindings()
                .iter()
                .filter(|other| {
                    other.item != binding.item && other.content.records.contains_key(id)
                })
                .map(|other| self.holder(other.item))
                .collect();
            findings.push(Finding::Linked {
                record: id.to_owned(),
                from,
            });
        }

        let action = match stands {
            _ if binding.issue.is_none() => Action::Pending,
            _ if !replaced.is_empty() => Action::Separated,
            None => Action::ReportOnly,
            Some(item) => {
                let body = render(item, &applied.project, self.target());
                if binding.content.reads(item.title(), &body) {
                    Action::Unchanged
                } else {
                    Action::Update
                }
            }
        };
        Traced {
            item: binding.item,
            issue: binding.issue.clone(),
            proposal: binding.content.proposal.clone(),
            action,
            findings,
        }
    }

    // How the record `id` reads now against how it was published, where it
    // differs. `replaced` says whether its id now names other work.
    fn content(&self, id: &str, published: &RecordStamp, replaced: bool) -> Option<Finding> {
        let record = id.to_owned();
        let Some(now) = self.stamps.record(id) else {
            return Some(Finding::Absent { record });
        };
        if replaced {
            Some(Finding::Replacement { record })
        } else if now.effect == Effect::Retire && published.effect != Effect::Retire {
            Some(Finding::Withdrawn { record })
        } else {
            (now.fingerprint != published.fingerprint).then_some(Finding::Changed { record })
        }
    }
}

impl Holder {
    pub(crate) const fn new(item: ItemId, issue: Option<Issue>) -> Self {
        Self { item, issue }
    }
}

// `item `ITEM-001` (https://…)`, the address where known.
impl Display for Holder {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        described(self.item, self.issue.as_ref()).fmt(f)
    }
}

// `item `ITEM-001` (https://…) report-only: flagged (why); withdrawn REQ-001`.
impl Display for Traced {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", described(self.item, self.issue.as_ref()), self.action)?;
        for (position, finding) in self.findings.iter().enumerate() {
            f.write_str(if position == 0 { ": " } else { "; " })?;
            write!(f, "{finding}")?;
        }
        Ok(())
    }
}

// Each holder, comma-separated.
fn holders(holders: &[Holder]) -> impl Display {
    fmt::from_fn(move |f| {
        for (position, holder) in holders.iter().enumerate() {
            if position > 0 {
                f.write_str(", ")?;
            }
            holder.fmt(f)?;
        }
        Ok(())
    })
}

impl Display for Finding {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dropped => f.write_str("dropped from the breakdown"),
            Self::Flagged { reason } => write!(f, "flagged ({reason})"),
            Self::Changed { record } => write!(f, "changed {record}"),
            Self::Withdrawn { record } => write!(f, "withdrawn {record}"),
            Self::Absent { record } => write!(f, "{record} no longer exists"),
            Self::Replacement { record } => {
                write!(f, "{record} now names other work, published apart")
            }
            Self::Moved { record, to } => write!(f, "{record} moved to {}", holders(to)),
            Self::Unlinked { record } => write!(f, "{record} no longer named by any item"),
            Self::Linked { record, from } => {
                write!(f, "now names {record}")?;
                if !from.is_empty() {
                    write!(f, ", which {} named", holders(from))?;
                }
                Ok(())
            }
        }
    }
}
