//! Binds and checks change requests, the `emery:change` records of edits to one target's specification.
//!
//! A [`Request`] carries only the records a change affects, each whole on
//! each side. Its additions, changes and retirements are derived from the
//! two sides by kind and ID, never stored.
//!
//! - [`Request::check`] holds a request to the rules its records' docs state,
//!   with no Git commit or store to consult.
//! - [`Request::digest`] identifies the typed request, whatever store held
//!   it.
//! - [`run`] drafts a request from configured sources or refines one, and
//!   opens, refines, reads, lists and abandons a target's changes in a
//!   change store, as `emery change` does.
//! - [`review`](crate::show::review) resolves a saved request against what
//!   is current for its target, as a complete proposal.
//!
//! In JSON, each field is named as in the WIT, and a record with an unknown
//! field is refused.

mod author;
mod lifecycle;
mod resolve;
mod store;

mod generated {
    #![allow(
        missing_docs,
        unsafe_code,
        clippy::pedantic,
        clippy::nursery,
        reason = "wit-bindgen generated bindings are not hand-maintained; the generated code cannot carry this workspace's lint posture"
    )]

    wit_bindgen::generate!({
        // `emery:spec` first, so the request's `use` of it resolves
        path: ["../../wit/spec", "../../wit/change"],
        world: "emery:change/imports",
        generate_all,
        // one Rust type stands for each specification record, in the engine
        // and every adapter
        with: {
            "emery:spec/types@0.1.0": emery_adapter::spec,
        },
        additional_derives: [PartialEq, Eq, serde::Serialize, serde::Deserialize],
        additional_type_attributes: {
            "emery:change/types@0.1.0/citation": [#[serde(rename_all = "kebab-case", deny_unknown_fields)]],
            "emery:change/types@0.1.0/work-item": [#[serde(rename_all = "kebab-case", deny_unknown_fields)]],
            "emery:change/types@0.1.0/request": [#[serde(rename_all = "kebab-case", deny_unknown_fields)]],
        },
    });
}

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error as StdError;
use std::fmt::{self, Display, Formatter};

use anyhow::Context as _;
use emery_adapter::is_kebab;
use emery_adapter::spec::{Contract, Decision, Requirement, Specification};
use omnia_sdk::Error;
use sha2::{Digest as _, Sha256};

pub use self::generated::emery::change::types::{
    Citation, RecordId, Request, WorkItem, WorkItemId,
};
pub use self::lifecycle::{Action, ChangeOutput, Command, SPECIFICATION_LEAK, Saved, run};
pub use self::resolve::CHANGE_REQUEST;
pub(crate) use self::resolve::{Resolved, identify};
pub use self::store::{
    Access, Delivery, Destination, Entry, Event, Failure, Id, Intervening, Page, Size, State,
    Store, StoreRef, Summary, Unit, Version, Visibility,
};
pub(crate) use self::store::{Named, OVERWRITTEN, UNCERTAIN, still_open};
use crate::blueprint::{self, Record};
use crate::id::{is_placeholder, numbered_id};

/// Opens the description of the refusal to refine a change request whose edits no longer apply to the current specification.
///
/// [`run`] raises it with code `proposal-unresolved`, so a caller can key a
/// recovery hint on it.
pub const NO_LONGER_APPLIES: &str = "the request no longer applies to the current specification";

/// One side of a change request: the records before the change, or after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The originals, `base`.
    Base,
    /// The replacements and additions, `proposed`.
    Proposed,
}

impl Display for Side {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Base => "base",
            Self::Proposed => "proposed",
        })
    }
}

/// Why a change request fails its [check](Request::check).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The target's name is not kebab-case.
    Target(String),
    /// `authored-at` is not a full commit ID.
    AuthoredAt(String),
    /// A record ID is neither permanent nor a placeholder of its kind, or a placeholder stands in `base`.
    BadId {
        /// The side holding the ID.
        side: Side,
        /// The ID.
        id: String,
    },
    /// One side holds a record ID more than once.
    Duplicate {
        /// The side holding the ID.
        side: Side,
        /// The ID.
        id: String,
    },
    /// A record breaks a rule a specification holds it to.
    ///
    /// This includes a contract naming a requirement that is not a
    /// permanent ID or an addition the request makes.
    Record(String),
    /// A contract in `proposed` names a requirement the request retires.
    Retired {
        /// The contract.
        contract: String,
        /// The requirement it names.
        requirement: String,
    },
    /// `proposed` holds a permanent ID that `base` lacks, so no original stands behind it.
    NoOriginal(String),
    /// Both sides hold the record identically, so the request does not change it.
    Unchanged(String),
    /// The request holds no work item.
    NoWorkItem,
    /// Two work items share an ID.
    DuplicateItem(String),
    /// A work item names a record neither side holds.
    UnknownRecord {
        /// The work item.
        item: String,
        /// The record it names.
        record: String,
    },
    /// A citation names a record neither side holds.
    UnknownCitation {
        /// The cited claim, as `<source>:<claim>`.
        claim: String,
        /// The record it names.
        record: String,
    },
    /// A work item depends on one the request lacks.
    UnknownItem {
        /// The work item.
        item: String,
        /// The dependency it names.
        dependency: String,
    },
    /// A work item depends on itself, directly or through other items.
    Cycle(String),
}

impl Display for Refusal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Target(target) => write!(f, "target `{target}` is not kebab-case"),
            Self::AuthoredAt(commit) => {
                write!(f, "`authored-at` `{commit}` is not a full commit ID")
            }
            Self::BadId { side: Side::Base, id } => {
                write!(f, "`base` holds `{id}`, which is no permanent ID of its kind")
            }
            Self::BadId {
                side: Side::Proposed,
                id,
            } => write!(
                f,
                "`proposed` holds `{id}`, which is no permanent ID or placeholder of its kind"
            ),
            Self::Duplicate { side, id } => write!(f, "`{side}` holds `{id}` more than once"),
            Self::Record(reason) => f.write_str(reason),
            Self::Retired {
                contract,
                requirement,
            } => write!(f, "`{contract}` names `{requirement}`, which the request retires"),
            Self::NoOriginal(id) => write!(f, "`proposed` holds `{id}`, which `base` lacks"),
            Self::Unchanged(id) => write!(f, "`base` and `proposed` hold `{id}` identically"),
            Self::NoWorkItem => f.write_str("the request holds no work item"),
            Self::DuplicateItem(item) => write!(f, "work item `{item}` occurs more than once"),
            Self::UnknownRecord { item, record } => {
                write!(f, "work item `{item}` names `{record}`, which the request does not hold")
            }
            Self::UnknownCitation { claim, record } => {
                write!(
                    f,
                    "claim `{claim}` is cited for `{record}`, which the request does not hold"
                )
            }
            Self::UnknownItem { item, dependency } => {
                write!(f, "work item `{item}` depends on unknown work item `{dependency}`")
            }
            Self::Cycle(item) => write!(f, "work item `{item}` depends on itself"),
        }
    }
}

impl StdError for Refusal {}

impl Request {
    /// Checks the request on its own and returns the operations no work item names.
    ///
    /// A request passes when:
    ///
    /// - its target is kebab-case and `authored-at` is a full commit ID;
    /// - each side holds a record ID once, `base` only permanent IDs, and
    ///   `proposed` permanent IDs `base` also holds or placeholders of their
    ///   kind;
    /// - each record keeps the rules a specification holds it to, and no
    ///   record stands identically on both sides;
    /// - a contract names permanent requirement IDs or additions in
    ///   `proposed`, and a contract in `proposed` names no requirement the
    ///   request retires;
    /// - it has a work item, work item IDs are distinct, and every
    ///   dependency names another item without a cycle;
    /// - each work item and citation names a record the request holds.
    ///
    /// Several work items may name one record. An operation no item names is
    /// returned, not refused. Whether a permanent ID or an original matches
    /// Git is not checked here.
    ///
    /// # Errors
    ///
    /// Returns the [`Refusal`] for the first rule the request breaks.
    pub fn check(&self) -> Result<blueprint::Summary, Refusal> {
        // the target and the commit
        if !is_kebab(&self.target) {
            return Err(Refusal::Target(self.target.clone()));
        }
        if !is_commit(&self.authored_at) {
            return Err(Refusal::AuthoredAt(self.authored_at.clone()));
        }

        // the records
        let base = ids(Side::Base, &self.base)?;
        let proposed = ids(Side::Proposed, &self.proposed)?;
        originals(&self.base.requirements, &self.proposed.requirements)?;
        originals(&self.base.decisions, &self.proposed.decisions)?;
        originals(&self.base.contracts, &self.proposed.contracts)?;
        validate(Side::Base, &self.base, &base, &proposed)?;
        validate(Side::Proposed, &self.proposed, &base, &proposed)?;

        // the work items and citations
        let known = |id: &str| base.contains(id) || proposed.contains(id);
        if self.work_items.is_empty() {
            return Err(Refusal::NoWorkItem);
        }
        let mut items = BTreeMap::new();
        for item in &self.work_items {
            if items.insert(item.id.as_str(), item.depends_on.as_slice()).is_some() {
                return Err(Refusal::DuplicateItem(item.id.clone()));
            }
            if let Some(record) = item.records.iter().find(|id| !known(id)) {
                return Err(Refusal::UnknownRecord {
                    item: item.id.clone(),
                    record: record.clone(),
                });
            }
        }
        for item in &self.work_items {
            if let Some(dependency) =
                item.depends_on.iter().find(|id| !items.contains_key(id.as_str()))
            {
                return Err(Refusal::UnknownItem {
                    item: item.id.clone(),
                    dependency: dependency.clone(),
                });
            }
        }
        if let Some(item) = cycle(&items) {
            return Err(Refusal::Cycle(item.to_owned()));
        }
        if let Some(citation) = self.citations.iter().find(|citation| !known(&citation.record_id)) {
            return Err(Refusal::UnknownCitation {
                claim: format!("{}:{}", citation.source, citation.claim),
                record: citation.record_id.clone(),
            });
        }

        // what no work item names
        let named: BTreeSet<&str> = self
            .work_items
            .iter()
            .flat_map(|item| item.records.iter().map(String::as_str))
            .collect();
        let operations = self.changes().0;
        Ok(blueprint::Summary(
            operations.into_iter().filter(|change| !named.contains(change.id.as_str())).collect(),
        ))
    }

    /// Returns the change list the request makes: each record it adds, changes or retires, by ID.
    #[must_use]
    pub fn changes(&self) -> blueprint::Summary {
        blueprint::Summary::between(&self.base, &self.proposed)
    }

    /// Returns the request's digest, which identifies the typed request whatever store held it.
    ///
    /// The [`Request`] docs state its encoding. It is not a proposal ID.
    ///
    /// # Errors
    ///
    /// Returns a server error if the request does not serialise.
    pub fn digest(&self) -> Result<String, Error> {
        let json = serde_json::to_vec(self).context("serialising the change request")?;
        let mut hasher = Sha256::new();
        hasher.update(b"emery change\n");
        hasher.update(&json);
        Ok(hex::encode(hasher.finalize()))
    }
}

// A full object ID: SHA-1 or SHA-256, in lowercase hex.
fn is_commit(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

// The record IDs one side holds, every kind in one set, since each kind's
// prefix sets its IDs apart.
fn ids(side: Side, records: &Specification) -> Result<BTreeSet<&str>, Refusal> {
    let requirements = records.requirements.iter().map(|r| (r.id.as_str(), Requirement::PREFIX));
    let decisions = records.decisions.iter().map(|d| (d.id.as_str(), Decision::PREFIX));
    let contracts = records.contracts.iter().map(|c| (c.id.as_str(), Contract::PREFIX));
    let mut seen = BTreeSet::new();
    for (id, prefix) in requirements.chain(decisions).chain(contracts) {
        let placeholder = side == Side::Proposed && is_placeholder(id, prefix);
        if numbered_id(id, prefix).is_err() && !placeholder {
            return Err(Refusal::BadId {
                side,
                id: id.to_owned(),
            });
        }
        if !seen.insert(id) {
            return Err(Refusal::Duplicate {
                side,
                id: id.to_owned(),
            });
        }
    }
    Ok(seen)
}

// Each record of one side held to a specification's rules. A contract may
// name a permanent requirement ID, or on the proposed side an addition the
// request makes. On the proposed side it may not name a requirement only
// `base` holds, since the request retires it.
fn validate(
    side: Side, records: &Specification, base: &BTreeSet<&str>, proposed: &BTreeSet<&str>,
) -> Result<(), Refusal> {
    let refused = |refusal: blueprint::Refusal| Refusal::Record(refusal.to_string());
    for requirement in &records.requirements {
        blueprint::validate_requirement(requirement).map_err(refused)?;
    }
    for decision in &records.decisions {
        blueprint::validate_decision(decision).map_err(refused)?;
    }
    let known = |id: &str| {
        numbered_id(id, Requirement::PREFIX).is_ok()
            || (side == Side::Proposed
                && is_placeholder(id, Requirement::PREFIX)
                && proposed.contains(id))
    };
    let retired = |id: &str| side == Side::Proposed && base.contains(id) && !proposed.contains(id);
    for contract in &records.contracts {
        blueprint::validate_contract(contract, known).map_err(refused)?;
        if let Some(requirement) = contract.requirements.iter().find(|id| retired(id)) {
            return Err(Refusal::Retired {
                contract: contract.id.clone(),
                requirement: requirement.clone(),
            });
        }
    }
    Ok(())
}

// Each permanent record of one kind in `proposed` stands beside a different
// original in `base`.
fn originals<R: Record>(base: &[R], proposed: &[R]) -> Result<(), Refusal> {
    for record in proposed {
        let id = record.id();
        match base.iter().find(|original| original.id() == id) {
            None if !is_placeholder(id, R::PREFIX) => {
                return Err(Refusal::NoOriginal(id.to_owned()));
            }
            Some(original) if original == record => return Err(Refusal::Unchanged(id.to_owned())),
            _ => {}
        }
    }
    Ok(())
}

// An item on a dependency cycle, if any. Every dependency names an item. The
// search keeps its own stack, so a long chain cannot exhaust the guest's.
fn cycle<'a>(items: &BTreeMap<&'a str, &'a [String]>) -> Option<&'a str> {
    let dependencies = |item: &str| items.get(item).copied().unwrap_or_default().iter();
    let mut done = BTreeSet::new();
    for &root in items.keys() {
        if done.contains(root) {
            continue;
        }
        // each item on the path beside the dependencies it has yet to visit
        let mut path = vec![(root, dependencies(root))];
        let mut on_path = BTreeSet::from([root]);
        while let Some((item, next)) = path.last_mut() {
            let item = *item;
            match next.next().map(String::as_str) {
                Some(dependency) if on_path.contains(dependency) => return Some(dependency),
                Some(dependency) if done.contains(dependency) => {}
                Some(dependency) => {
                    on_path.insert(dependency);
                    path.push((dependency, dependencies(dependency)));
                }
                None => {
                    on_path.remove(item);
                    done.insert(item);
                    path.pop();
                }
            }
        }
    }
    None
}
