//! Traces which published issues a breakdown revision affects, and holds a carry across an ambiguous replacement to the operator's confirmation.
//!
//! The trace compares what Emery last applied to each issue (its binding's
//! record effects and fingerprints) with the revision's items and the
//! staged proposal's records, through an index from record ids to the items
//! that name them on either side. It reads storage only: no GitHub call, no
//! model turn, and no write.
//!
//! A record a binding named as an addition is provisional: another proposal
//! can give its id to different content. Carrying the binding across such a
//! reference needs the operator's confirmation, unless the base now holds
//! the record exactly as it was published. Each confirmation is a digest
//! bound to the new proposal, kept under
//! `<CARRY_KEY>.<target>.<lineage>`.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use emery_adapter::is_kebab;
use omnia_sdk::keyvalue::Precondition;
use omnia_sdk::{Error, bad_request, conflict, keyvalue, server_error};
use serde::{Deserialize, Serialize};

use super::breakdown::{Effect, Item, Ledger, RecordStamp};
use super::projection::{Applied, Binding};
use super::publish::{CONFLICT, described, digest, render};
use super::saved::{Head, Stored};
use super::{Pin, Pinned, UNCONFIRMED_CARRY, pin};
use crate::github::Issue;
use crate::revision::ItemId;
use crate::vcs::TargetRef;

/// The state-store key every lineage's replacement confirmations are kept under, as `roadmap-carry.<target>.<lineage>`.
pub const CARRY_KEY: &str = "roadmap-carry";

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

    // Requires no issue to wait for the operator's confirmation of a carry
    // across a replacement, since a publication would leave it behind.
    //
    // # Errors
    //
    // A `conflict` with code `issue-conflict` otherwise, naming each issue
    // and the confirmation it waits for; nothing is written.
    pub(crate) fn require_confirmed(&self) -> Result<(), Error> {
        let waiting: Vec<String> = self
            .issues
            .iter()
            .flat_map(|traced| {
                traced.findings.iter().filter_map(move |finding| match finding {
                    Finding::Replacement {
                        record,
                        confirmation: Some(confirmation),
                        confirmed: false,
                    } => Some(format!(
                        "{} is carried across {UNCONFIRMED_CARRY} `{record}`, which waits for \
                         confirmation `{confirmation}`",
                        described(traced.item, traced.issue.as_ref())
                    )),
                    _ => None,
                })
            })
            .collect();
        if waiting.is_empty() {
            return Ok(());
        }
        Err(Error::conflict(
            CONFLICT,
            format!(
                "{}. The operator has not confirmed {}, so Emery wrote nothing: confirm each \
                 carry the record's history supports, or refine the breakdown, then publish again",
                waiting.join("; "),
                if waiting.len() == 1 { "it" } else { "them" },
            ),
        ))
    }

    // Whether `confirmation` confirms a carry across a replacement this
    // trace gives, confirmed or not.
    fn gives(&self, confirmation: &str) -> bool {
        self.issues.iter().flat_map(|traced| &traced.findings).any(|finding| {
            matches!(
                finding,
                Finding::Replacement { confirmation: Some(given), .. } if given == confirmation
            )
        })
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
    /// The item stands across a replacement candidate the operator has not confirmed; nothing is planned for it.
    Confirm,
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
        /// The digest that confirms carrying the issue across it, where the item still names it.
        #[serde(skip_serializing_if = "Option::is_none")]
        confirmation: Option<String>,
        /// Whether the operator confirmed that carry for the staged proposal.
        confirmed: bool,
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

// A saved revision, the proposal it was drafted for, and what its lineage
// last published: everything a trace compares, read once.
pub struct Tracer {
    pin: Pin,
    revision: Stored,
    // every record the revision may name, as the staged proposal states it
    records: BTreeMap<String, RecordStamp>,
    // the digest of every record the proposal's base states
    base: BTreeMap<String, String>,
    applied: Option<Applied>,
    confirmations: Confirmations,
}

impl Tracer {
    // Reads what a trace of `target`'s roadmap `lineage` at `revision`
    // compares. Refusals are as `roadmap::trace` documents.
    pub async fn open(target: TargetRef, lineage: &str, revision: &str) -> Result<Self, Error> {
        if !is_kebab(lineage) {
            return Err(bad_request!("lineage `{lineage}` is not a kebab-case name"));
        }
        let pinned = pin(target).await?;
        let name = pinned.pin.target.name.clone();
        let stored = Head::read(&name, lineage).await?.require(revision)?.clone();
        stored.drafted_for(&pinned)?;
        let applied = Applied::read(&name, lineage).await?;
        Self::new(pinned, stored, applied).await
    }

    // Compares `revision`, drafted for `pinned`, with `applied`, what its
    // lineage last published.
    //
    // # Errors
    //
    // A server error when a record does not serialise, storage fails, or the
    // confirmations do not read.
    pub async fn new(
        pinned: Pinned, revision: Stored, applied: Option<Applied>,
    ) -> Result<Self, Error> {
        let ledger = Ledger::of(&pinned);
        let (records, base) = (ledger.records()?, ledger.base_fingerprints()?);
        let confirmations =
            Confirmations::read(&pinned.pin.target.name, revision.breakdown.lineage()).await?;
        Ok(Self {
            pin: pinned.into_pin(),
            revision,
            records,
            base,
            applied,
            confirmations,
        })
    }

    pub const fn pin(&self) -> &Pin {
        &self.pin
    }

    pub const fn revision(&self) -> &Stored {
        &self.revision
    }

    // The record `id` as the staged proposal stands on it.
    pub fn stamp(&self, id: &str) -> Option<&RecordStamp> {
        self.records.get(id)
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

    // Stores the operator's `confirmation` of a carry the trace gives.
    // Refusals are as `roadmap::confirm` documents.
    pub async fn confirm(&mut self, confirmation: &str) -> Result<(), Error> {
        let trace = self.trace();
        // a carry confirmed for this proposal stands once its issue is
        // published across it, when no trace gives it any more
        if self.confirmations.holds_for(confirmation, &trace.proposal) {
            return Ok(());
        }
        if !trace.gives(confirmation) {
            return Err(bad_request!(
                "`{confirmation}` confirms no replacement candidate of proposal `{}`; trace the \
                 breakdown again and confirm a confirmation it gives",
                trace.proposal
            ));
        }
        self.confirmations.store(confirmation, &trace.proposal).await
    }

    fn target(&self) -> &str {
        &self.pin.target().name
    }

    fn lineage(&self) -> &str {
        self.revision.breakdown.lineage()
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
        Holder {
            item,
            issue: self.binding(item).and_then(|binding| binding.issue.clone()),
        }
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
        for (id, published) in &binding.content.records {
            findings.extend(self.content(binding, id, published, names(id)));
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
            None => Action::ReportOnly,
            Some(_) if findings.iter().any(Finding::is_unconfirmed) => Action::Confirm,
            Some(item) => {
                let body = render(item, &applied.project, self.target(), self.lineage());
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

    // How the record `id` reads now against how `binding` published it,
    // where it differs. `carried` says whether the item still names it.
    fn content(
        &self, binding: &Binding, id: &str, published: &RecordStamp, carried: bool,
    ) -> Option<Finding> {
        let record = id.to_owned();
        let Some(now) = self.records.get(id) else {
            return Some(Finding::Absent { record });
        };

        // a provisional id is continuous only once the record as published
        // stands in the base; a staged or built candidate is no evidence,
        // and a withdrawal of other content under the id is no continuity
        let proposal = self.pin.proposal();
        let differs = now.fingerprint != published.fingerprint;
        let provisional = published.effect == Effect::Add && binding.content.proposal != proposal;
        let current = self.base.get(id) == Some(&published.fingerprint);
        if !(differs && provisional && !current) {
            return if now.effect == Effect::Retire && published.effect != Effect::Retire {
                Some(Finding::Withdrawn { record })
            } else {
                differs.then_some(Finding::Changed { record })
            };
        }
        let confirmation = carried.then(|| {
            let issue = binding.issue.as_ref().map_or("", |issue| issue.id.as_str());
            digest(
                "replacement",
                &[
                    self.target(),
                    self.lineage(),
                    &binding.item.to_string(),
                    issue,
                    &binding.content.proposal,
                    proposal,
                    id,
                    &published.fingerprint,
                    &now.fingerprint,
                ],
            )
        });
        let confirmed =
            confirmation.as_deref().is_some_and(|digest| self.confirmations.holds(digest));
        Some(Finding::Replacement {
            record,
            confirmation,
            confirmed,
        })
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
            Self::Replacement {
                record,
                confirmation,
                confirmed,
            } => {
                write!(f, "{record} may be a replacement")?;
                match (confirmation, confirmed) {
                    (_, true) => f.write_str(", carry confirmed"),
                    (Some(confirmation), false) => write!(f, ", confirm with `{confirmation}`"),
                    (None, false) => Ok(()),
                }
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

impl Finding {
    // Whether the finding is a carry across a replacement the operator has
    // not confirmed.
    const fn is_unconfirmed(&self) -> bool {
        matches!(
            self,
            Self::Replacement {
                confirmation: Some(_),
                confirmed: false,
                ..
            }
        )
    }
}

// The value at a lineage's carry key: each confirmation, by digest, with
// the proposal it was given for.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Document {
    version: u32,
    confirmations: BTreeMap<String, String>,
}

impl Document {
    const VERSION: u32 = 1;
}

// A lineage's replacement confirmations as read, by digest with the
// proposal each was given for, and the precondition a write over them
// holds to.
struct Confirmations {
    key: String,
    given: BTreeMap<String, String>,
    when: Precondition,
}

impl Confirmations {
    // # Errors
    //
    // A server error when storage fails, or the confirmations are stored
    // under another version or do not decode.
    async fn read(target: &str, lineage: &str) -> Result<Self, Error> {
        let key = format!("{CARRY_KEY}.{target}.{lineage}");
        let entry = keyvalue::default()
            .await?
            .get_json_entry::<serde_json::Value>(&key)
            .await
            .map_err(|error| server_error!("reading the confirmations `{key}`: {error}"))?;
        let Some((value, stored_at)) = entry else {
            return Ok(Self {
                key,
                given: BTreeMap::new(),
                when: Precondition::Absent,
            });
        };
        if value["version"] != Document::VERSION {
            return Err(server_error!(
                "the confirmations `{key}` are stored under version {}; this reads {}",
                value["version"],
                Document::VERSION
            ));
        }
        let document: Document = serde_json::from_value(value)
            .map_err(|error| server_error!("decoding the confirmations `{key}`: {error}"))?;
        Ok(Self {
            key,
            given: document.confirmations,
            when: Precondition::Matches(stored_at),
        })
    }

    fn holds(&self, confirmation: &str) -> bool {
        self.given.contains_key(confirmation)
    }

    fn holds_for(&self, confirmation: &str, proposal: &str) -> bool {
        self.given.get(confirmation).is_some_and(|given_for| given_for == proposal)
    }

    // Stores `confirmation`, given for `proposal`, beside the others given
    // for it; those given for another proposal are dropped.
    //
    // # Errors
    //
    // - A `conflict` when another run changed the confirmations since they
    //   were read.
    // - A server error when storage fails.
    async fn store(&mut self, confirmation: &str, proposal: &str) -> Result<(), Error> {
        let mut given = self.given.clone();
        given.retain(|_, given_for| given_for == proposal);
        given.insert(confirmation.to_owned(), proposal.to_owned());
        if given == self.given {
            return Ok(());
        }

        let document = Document {
            version: Document::VERSION,
            confirmations: given,
        };
        let written = keyvalue::default()
            .await?
            .set_json_if(&self.key, &document, None, self.when.clone())
            .await
            .map_err(|error| server_error!("saving the confirmations `{}`: {error}", self.key))?;
        let stored_at = written.map_err(|_conflict| {
            conflict!("the confirmations `{}` changed while this run confirmed one", self.key)
        })?;
        tracing::info!(key = %self.key, "replacement confirmed");
        self.given = document.confirmations;
        self.when = Precondition::Matches(stored_at);
        Ok(())
    }
}
