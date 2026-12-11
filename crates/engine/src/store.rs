//! Holds each target's staged proposal in the engine's own storage.
//!
//! A target has one slot, keyed `staged.<target>`, and a run counter beside
//! it, keyed `staged-run.<target>`. The slot holds the record of the latest
//! run to claim the target:
//!
//! - `drafting`: the run has not finished. A run that fails or is
//!   interrupted leaves its claim standing.
//! - `unchanged`: the run found that its sources change nothing.
//! - `ready`: the run staged a proposal, naming it and the target as
//!   `specify` read it. Its documents stand under `<id>/<run>/` in the
//!   `staged` container.
//!
//! Only a `ready` record is eligible, so nothing an earlier run staged
//! survives a later run's claim.
//!
//! - [`claim`] takes the slot for a run before it drafts anything, under the
//!   next run number, and refuses when a later run has claimed already.
//! - [`Claim::stage`] and [`Claim::unchanged`] finish a run, each a
//!   conditional write over the claim's exact revision, so a run a later one
//!   superseded changes nothing.
//! - [`proposal`] reads one back whole, its documents held to its id, so a
//!   document rewritten beneath the engine is refused rather than served.
//! - [`Eligible`] holds a staged proposal to what is current for its target,
//!   the rule [`build`](crate::build) and [`roadmap`](crate::roadmap) share.
//!
//! Another target's slot is never read or written.

use std::collections::BTreeMap;

use anyhow::Context;
use omnia_sdk::keyvalue::{Bucket, Entry, Precondition, Revision};
use omnia_sdk::{Error, blobstore, keyvalue, server_error};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::current::Current;
use crate::pair::{Companion, Pair};
use crate::revision::Cited;
use crate::vcs::BuildRepo;

/// The state-store key every target's staged record is kept under, as `staged.<target>`.
pub const STAGED_KEY: &str = "staged";

/// The state-store key every target's run counter is kept under, as `staged-run.<target>`.
pub const RUN_KEY: &str = "staged-run";

/// The blob container holding each staged proposal's documents under `<id>/<run>/`.
pub const STAGED_CONTAINER: &str = "staged";

// The explanation kept beside a proposal: the claims behind each record it
// adds, changes, or retires, by record id. A citation explains; it binds
// nothing.
pub type Citations = BTreeMap<String, Vec<Cited>>;

const CITATIONS: &str = "citations.json";

// How many times a claim or a read starts over when another run wrote the
// slot in between. Each retry follows another run's write, and a run writes
// the slot at most twice, so a few suffice.
const ATTEMPTS: usize = 4;

// The key a target's record is kept under. A target's name is kebab-case,
// so the key is a portable one.
fn slot(target: &str) -> String {
    format!("{STAGED_KEY}.{target}")
}

fn counter(target: &str) -> String {
    format!("{RUN_KEY}.{target}")
}

// Where one run's document of proposal `id` is kept. Two runs proposing the
// same pair share an id, never a path.
fn key(id: &str, run: u64, name: &str) -> String {
    format!("{id}/{run}/{name}")
}

fn names() -> [String; 3] {
    [Companion::Spec.to_string(), Companion::Design.to_string(), CITATIONS.to_owned()]
}

// The target a proposal was drafted for, as `Current` read it then: the
// commit read, and where the result branch stood, `None` before it existed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Binding {
    target: String,
    commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<String>,
}

impl Binding {
    // `None` while the target has no commit to bind a proposal to.
    pub fn of(current: &Current) -> Option<Self> {
        Some(Self {
            target: current.target.clone(),
            commit: current.commit.clone()?,
            result: current.result.clone(),
        })
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn commit(&self) -> &str {
        &self.commit
    }

    pub fn result(&self) -> Option<&str> {
        self.result.as_deref()
    }

    // Where the target stood when read: its commit and its result branch.
    pub fn standing(&self, branch: &str) -> String {
        standing(Some(&self.commit), self.result(), branch)
    }
}

// Where a target stands: its commit, and its result branch.
fn standing(commit: Option<&str>, result: Option<&str>, branch: &str) -> String {
    let commit = commit.map_or_else(|| "no commit".to_owned(), |commit| format!("`{commit}`"));
    let result = result.map_or_else(|| "absent".to_owned(), |tip| format!("at `{tip}`"));
    format!("{commit}, `{branch}` {result}")
}

// A binding as an earlier grammar wrote it for a new target: no commit.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Unbound {
    #[serde(rename = "target")]
    _target: String,
    #[serde(default, rename = "result")]
    _result: Option<String>,
}

// The record at a target's slot: the latest run to claim the target, and
// how that run stands.
#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case", rename_all_fields = "kebab-case")]
enum Record {
    Drafting { run: u64 },
    Unchanged { run: u64 },
    Ready { run: u64, id: String, binding: Binding },
}

impl Record {
    const fn run(&self) -> u64 {
        match self {
            Self::Drafting { run } | Self::Unchanged { run } | Self::Ready { run, .. } => *run,
        }
    }

    // Two earlier slot formats are ineligible, but unlike a malformed
    // record they are no storage error: one had no run to own its
    // documents, and one bound a new target's proposal to no commit.
    fn decode(entry: &Entry) -> serde_json::Result<Option<Self>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "kebab-case")]
        enum State {
            Ready,
        }
        #[derive(Deserialize)]
        #[serde(untagged, deny_unknown_fields)]
        enum Stored {
            Numbered(Record),
            Unnumbered {
                #[serde(rename = "id")]
                _id: String,
                #[serde(rename = "binding")]
                _binding: Binding,
            },
            Unbound {
                #[serde(default, rename = "state")]
                _state: Option<State>,
                #[serde(default, rename = "run")]
                _run: Option<u64>,
                #[serde(rename = "id")]
                _id: String,
                #[serde(rename = "binding")]
                _binding: Unbound,
            },
        }
        Ok(match serde_json::from_slice(&entry.value)? {
            Stored::Numbered(record) => Some(record),
            Stored::Unnumbered { .. } | Stored::Unbound { .. } => None,
        })
    }

    // A record that does not decode names no run, so any claim replaces it.
    fn prior(entry: &Entry) -> Option<Self> {
        Self::decode(entry)
            .inspect_err(|error| tracing::warn!(%error, "the staged record did not decode"))
            .unwrap_or_default()
    }
}

// The proposal a target's slot names, read back whole.
pub struct Proposal {
    pub id: String,
    pub binding: Binding,
    pub pair: Pair,
    // The bytes the proposal ID authenticates, not a reserialization of `pair`.
    pub documents: [(Companion, Vec<u8>); 2],
    pub citations: Citations,
}

// A proposal's id: a digest over the target, the commit it was drafted
// over, and both documents as stored, each framed by its length.
fn identify(binding: &Binding, spec: &[u8], design: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"emery proposal\n");
    for field in [binding.target.as_bytes(), binding.commit.as_bytes(), spec, design] {
        hasher.update(field.len().to_string().as_bytes());
        hasher.update(b"\n");
        hasher.update(field);
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

// One run's claim on a target's slot, held until the run finishes.
pub struct Claim {
    target: String,
    run: u64,
    revision: Revision,
}

// Claims `target`'s slot for a new run under the target's next run number,
// so no proposal staged before is eligible, and prunes the documents the
// slot named.
//
// # Errors
//
// - `proposal-superseded` when a later run has claimed the target already.
// - A server error when storage fails, or other runs keep changing the
//   slot. Nothing is drafted either way.
pub async fn claim(target: &str) -> Result<Claim, Error> {
    let bucket = keyvalue::default().await?;
    let key = slot(target);
    let run = bucket
        .add(&counter(target), 1, None)
        .await
        .map_err(|error| server_error!("numbering a run of target `{target}`: {error}"))?;
    let run = u64::try_from(run)
        .map_err(|_negative| server_error!("the run counter of target `{target}` is negative"))?;

    for _ in 0..ATTEMPTS {
        let entry = bucket.get(key.clone()).await.map_err(|error| {
            server_error!("reading the staged proposal of target `{target}`: {error}")
        })?;
        let prior = entry.as_ref().and_then(Record::prior);
        if let Some(prior) = &prior
            && prior.run() >= run
        {
            return Err(superseded(target, run, Some(prior.run())));
        }
        let when = entry
            .as_ref()
            .map_or(Precondition::Absent, |entry| Precondition::Matches(entry.revision.clone()));
        let written = bucket
            .set_json_if(&key, &Record::Drafting { run }, None, when)
            .await
            .map_err(|error| server_error!("claiming target `{target}`: {error}"))?;
        let Ok(revision) = written else { continue };

        if let Some(Record::Ready { run, id, .. }) = &prior {
            prune(id, *run).await;
            tracing::info!(target, "the staged proposal is no longer eligible");
        }
        tracing::info!(target, run, "claimed");
        return Ok(Claim {
            target: target.to_owned(),
            run,
            revision,
        });
    }
    Err(server_error!(
        "claiming target `{target}`: other writers kept changing its staged proposal, so nothing \
         was drafted"
    ))
}

impl Claim {
    // Stages `pair` for the target `binding` names: both documents and the
    // citations written under this run, then the record set over the claim.
    // Returns the proposal's id.
    //
    // # Errors
    //
    // `proposal-superseded` when a later run claimed the target, and a
    // server error when storage fails.
    pub async fn stage(
        self, binding: Binding, pair: &Pair, citations: &Citations,
    ) -> Result<String, Error> {
        let [(_, spec), (_, design)] = pair.documents()?;
        let id = identify(&binding, spec.as_bytes(), design.as_bytes());
        let cited = serde_json::to_string_pretty(citations).context("serialising the citations")?;

        let container = if blobstore::exists(STAGED_CONTAINER).await? {
            blobstore::open(STAGED_CONTAINER).await?
        } else {
            blobstore::create(STAGED_CONTAINER).await?
        };
        for (name, body) in names().iter().zip([spec.as_str(), design.as_str(), cited.as_str()]) {
            container
                .write(&key(&id, self.run, name), body.as_bytes())
                .await
                .context("writing a staged proposal document")?;
        }

        let record = Record::Ready {
            run: self.run,
            id: id.clone(),
            binding,
        };
        if let Err(error) = self.finish(&record).await {
            prune(&id, self.run).await;
            return Err(error);
        }
        tracing::info!(target = %self.target, proposal = %id, run = self.run, "staged");
        Ok(id)
    }

    // Records that the run's sources change nothing.
    //
    // # Errors
    //
    // As [`stage`](Self::stage).
    pub async fn unchanged(self) -> Result<(), Error> {
        self.finish(&Record::Unchanged { run: self.run }).await
    }

    async fn finish(&self, record: &Record) -> Result<(), Error> {
        let target = &self.target;
        let written = keyvalue::default()
            .await?
            .set_json_if(&slot(target), record, None, Precondition::Matches(self.revision.clone()))
            .await
            .context("recording the staged proposal")?;
        written.map(drop).map_err(|conflict| {
            let later =
                conflict.current.as_ref().and_then(Record::prior).map(|record| record.run());
            superseded(target, self.run, later)
        })
    }
}

// The `proposal-superseded` refusal of run `run`, which the run `later`
// overtook where its record names one.
fn superseded(target: &str, run: u64, later: Option<u64>) -> Error {
    let by = later
        .filter(|later| *later > run)
        .map_or_else(|| "a later run".to_owned(), |later| format!("run {later}"));
    Error::conflict(
        "proposal-superseded",
        format!(
            "run {run} of `emery specify` for target `{target}` was superseded by {by}, which \
             claimed the target after it; this run staged nothing"
        ),
    )
}

// A document that will not delete stays as an inert orphan no record
// names, so the failure is logged rather than raised.
async fn prune(id: &str, run: u64) {
    let Ok(container) = blobstore::open(STAGED_CONTAINER).await else { return };
    for name in names() {
        if let Err(error) = container.remove(&key(id, run, &name)).await {
            tracing::warn!(%id, run, name, %error, "a cleared proposal's document could not be pruned");
        }
    }
}

// The record at `target`'s slot with its revision, `None` when no run has
// claimed the target under a run number.
async fn record(bucket: &Bucket, target: &str) -> Result<Option<(Record, Revision)>, Error> {
    let Some(entry) = bucket.get(slot(target)).await.map_err(|error| {
        server_error!("reading the staged proposal of target `{target}`: {error}")
    })?
    else {
        return Ok(None);
    };
    let record = Record::decode(&entry).context("decoding the staged proposal")?;
    Ok(record.map(|record| (record, entry.revision)))
}

// The id of the proposal staged for `target`, `None` when nothing is.
pub async fn proposal_id(target: &str) -> Result<Option<String>, Error> {
    let bucket = keyvalue::default().await?;
    Ok(match record(&bucket, target).await? {
        Some((Record::Ready { id, .. }, _)) => Some(id),
        _ => None,
    })
}

// The proposal staged for `target`, read back whole. A later run that
// claims the target while it is read is read again, never served in part.
//
// # Errors
//
// - `nothing-staged` when no proposal is eligible, naming the run that
//   claimed the target last where one did.
// - A server error when storage fails, a document is missing, or the
//   documents no longer read as the pair the id names.
pub async fn proposal(target: &str) -> Result<Proposal, Error> {
    let bucket = keyvalue::default().await?;
    for _ in 0..ATTEMPTS {
        let Some((record, revision)) = record(&bucket, target).await? else {
            return Err(nothing_staged(target, None));
        };
        let Record::Ready { run, id, binding } = record else {
            return Err(nothing_staged(target, Some(&record)));
        };

        let container = blobstore::open(STAGED_CONTAINER).await.map_err(|error| {
            server_error!("opening the documents of staged proposal `{id}`: {error}")
        })?;
        let mut bodies = Vec::new();
        for name in names() {
            let read = container
                .read(&key(&id, run, &name))
                .await
                .context("reading a staged proposal document")?;
            let Some(bytes) = read else {
                // pruned beneath this read by a later claim, or missing
                let now = bucket.get(slot(target)).await.map_err(|error| {
                    server_error!("reading the staged proposal of target `{target}`: {error}")
                })?;
                if now.is_some_and(|entry| entry.revision == revision) {
                    return Err(server_error!("staged proposal `{id}` does not contain `{name}`"));
                }
                break;
            };
            bodies.push(bytes.to_vec());
        }
        let Ok([spec, design, cited]) = <[Vec<u8>; 3]>::try_from(bodies) else { continue };
        return assemble(id, binding, spec, design, &cited);
    }
    Err(server_error!(
        "reading the staged proposal of target `{target}`: other runs kept changing it"
    ))
}

fn assemble(
    id: String, binding: Binding, spec: Vec<u8>, design: Vec<u8>, cited: &[u8],
) -> Result<Proposal, Error> {
    if identify(&binding, &spec, &design) != id {
        return Err(server_error!(
            "staged proposal `{id}` does not hold the documents its id names"
        ));
    }
    let pair = Pair::read(Some(&spec), Some(&design))
        .map_err(|refusal| server_error!("staged proposal `{id}`: {refusal}"))?
        .ok_or_else(|| server_error!("staged proposal `{id}` holds no pair"))?;
    let citations = serde_json::from_slice(cited).context("decoding the staged citations")?;
    Ok(Proposal {
        id,
        binding,
        pair,
        documents: [(Companion::Spec, spec), (Companion::Design, design)],
        citations,
    })
}

// The proposal staged for a target, held to what is current for it: the
// rule `build` and the roadmap review apply before they act on a proposal.
pub struct Eligible {
    pub current: Current,
    pub standing: Standing,
    pub proposal: Proposal,
}

pub enum Standing {
    Pending(Pair),
    Published(String),
}

impl Eligible {
    // Reads what is current for `target` in `repo`, then the proposal staged
    // for it. They must match the proposal's binding or identify its
    // published result. Nothing is created.
    //
    // # Errors
    //
    // - What `Current::resolve`, `Current::modifiable`, `Current::pair`, and
    //   `Current::unclaimed` refuse, and a project checkout with no commit
    //   (`base-not-sealed`), before the slot is read.
    // - `nothing-staged` when no proposal is staged for `target`.
    // - `proposal-stale` when the proposal was drafted over another commit
    //   or result-branch standing than what is current, a repository that
    //   no longer holds a commit among them.
    // - A server error when storage fails or the staged documents no longer
    //   read as the pair the proposal's id names.
    pub async fn resolve(repo: &BuildRepo, target: &str) -> Result<Self, Error> {
        let current = Current::resolve(repo, target).await?;
        current.modifiable()?;
        let base = current.pair()?.cloned();
        if base.is_none() {
            repo.kept()?;
        }
        current.unclaimed(repo).await?;
        let proposal = proposal(target).await?;
        let standing = if let Some(base) = base
            && Binding::of(&current).as_ref() == Some(&proposal.binding)
        {
            Standing::Pending(base)
        } else if let Some(tip) = &current.result
            && current.target == proposal.binding.target()
            && let crate::current::Base::Pair { spec, design, .. } = &current.base
            && *spec == proposal.documents[0].1
            && *design == proposal.documents[1].1
            && repo.parent(tip).await?.as_deref() == Some(proposal.binding.commit())
        {
            Standing::Published(tip.clone())
        } else {
            return Err(stale(&proposal, &current));
        };
        Ok(Self {
            current,
            standing,
            proposal,
        })
    }

    // Roadmap can only act on a proposal that has not been published.
    pub fn pending(self) -> Result<(Current, Pair, Proposal), Error> {
        match self.standing {
            Standing::Pending(base) => Ok((self.current, base, self.proposal)),
            Standing::Published(_) => Err(stale(&self.proposal, &self.current)),
        }
    }
}

// The `proposal-stale` refusal: the proposal was drafted over another
// standing of the target than what is current.
fn stale(proposal: &Proposal, current: &Current) -> Error {
    let branch = &current.branch;
    Error::bad_request(
        "proposal-stale",
        format!(
            "proposal `{}` was drafted over {}, but target `{}` now stands at {}; it is no longer \
             eligible",
            proposal.id,
            proposal.binding.standing(branch),
            current.target,
            standing(current.commit.as_deref(), current.result.as_deref(), branch),
        ),
    )
}

// The `spec-not-generated` refusal of a verb that reads the current
// revision, saying why `current` holds none and naming the proposal staged
// for the target where one stands and is not built.
pub async fn not_generated(current: &Current) -> Error {
    let mut clauses = vec![format!(
        "no specification revision is current for target `{}`: {}",
        current.target,
        current.absence()
    )];
    match proposal_id(&current.target).await {
        Ok(Some(id)) => clauses.push(format!("proposal `{id}` is staged and not built")),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "the staged record is unreadable"),
    }
    Error::not_found("spec-not-generated", clauses.join("; "))
}

/// Returns the `build-target-required` refusal for `verb` when no `[target]` names a repository.
#[must_use]
pub fn target_required(verb: &str) -> Error {
    Error::bad_request(
        "build-target-required",
        format!(
            "the specification has no repository to live in: {verb} needs a `[target]` table \
             naming one"
        ),
    )
}

// The `nothing-staged` refusal of a verb that reads `target`'s proposal,
// naming the run that claimed the target last where `latest` records one.
fn nothing_staged(target: &str, latest: Option<&Record>) -> Error {
    let why = match latest {
        Some(Record::Drafting { run }) => format!(
            ": run {run} of `emery specify` claimed the target and has not finished, or stopped \
             before it staged one"
        ),
        Some(Record::Unchanged { run }) => {
            format!(": run {run} of `emery specify` found that its sources change nothing")
        }
        Some(Record::Ready { .. }) | None => String::new(),
    };
    Error::not_found("nothing-staged", format!("no proposal is staged for target `{target}`{why}"))
}
