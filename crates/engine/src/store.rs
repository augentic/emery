//! Persists revisions: the staged item in the engine's storage, the current revision on the target's result branch.
//!
//! A candidate stands in the engine's own storage: `stage` writes a revision
//! for review and `stage_amendment` an amendment, `staged` and
//! `staged_amendment` read each back, and a seal clears the item it consumed.
//! The slot holds one at a time: a revision never stages over an amendment,
//! which awaits its own seal or another `amend`, and an amendment never
//! stages over a revision candidate, which awaits `apply`. Each staged item
//! is bound to the target it was drafted for, as [`Current`] read it then.
//! `commit` seals a `Sealing` on the target's result branch — a candidate
//! bootstrapping a new target, or an amendment's three documents over the
//! base it was prepared against — once the binding still holds. Content is
//! checked against its identifier when read, so a document rewritten beneath
//! the engine is refused rather than served.

use anyhow::Context;
use omnia_sdk::blobstore::{self, Container};
use omnia_sdk::keyvalue::types::{Precondition, Revision as StoreRevision};
use omnia_sdk::{Error, keyvalue, server_error};
use serde::{Deserialize, Serialize};

use crate::current::{Base, Current};
use crate::revision::{Amendment, Design, Diff, Document as _, Documents, Plan, Revision, Spec};
use crate::vcs::{BuildRepo, REVISION, RevisionMessage, SPECIFICATION, Summary, WorkingCopy};
use crate::{files, secrets};

// What the default key-value bucket last held at a key, for a conditional write.
struct KeyEntry {
    value: Option<Vec<u8>>,
    revision: Option<StoreRevision>,
}

impl KeyEntry {
    const fn empty() -> Self {
        Self {
            value: None,
            revision: None,
        }
    }

    async fn staged() -> Self {
        let entry = match keyvalue::default().await {
            Ok(bucket) => bucket.get(STAGED_KEY.to_owned()).await.map_err(Error::from),
            Err(error) => Err(error),
        };
        match entry {
            Ok(Some(entry)) => Self {
                value: Some(entry.value),
                revision: Some(entry.revision),
            },
            Ok(None) => Self::empty(),
            Err(error) => {
                tracing::warn!(%error, "the staged record is unreadable");
                Self::empty()
            }
        }
    }

    fn bytes(&self) -> Option<&[u8]> {
        self.value.as_deref()
    }

    fn precondition(&self) -> Precondition {
        self.revision
            .as_ref()
            .map_or(Precondition::Absent, |revision| Precondition::Matches(revision.clone()))
    }
}

async fn open_staged() -> Result<Container, Error> {
    if blobstore::exists(STAGED_CONTAINER).await? {
        blobstore::open(STAGED_CONTAINER).await
    } else {
        blobstore::create(STAGED_CONTAINER).await
    }
}

/// The state-store key containing the staged candidate record.
pub const STAGED_KEY: &str = "staged";

/// The blob container containing the staged candidate's documents under `<id>/`.
pub const STAGED_CONTAINER: &str = "staged";

/// What kind of candidate is staged for `emery apply` to seal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum StagedKind {
    /// A whole revision, drafted from the sources alone.
    Revision,
    /// A change against the current revision, prepared on a base.
    Amendment,
}

impl StagedKind {
    // The documents a candidate of this kind is stored as under its id.
    const fn documents(self) -> &'static [&'static str] {
        match self {
            Self::Revision => &Revision::DOCUMENTS,
            Self::Amendment => &[Amendment::NAME],
        }
    }

    const fn noun(self) -> &'static str {
        match self {
            Self::Revision => "candidate",
            Self::Amendment => "amendment",
        }
    }
}

// The target a staged item was drafted for, as `Current` read it then: the
// commit read, and where the result branch stood, `None` before it existed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Binding {
    target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<String>,
}

impl Binding {
    pub fn of(current: &Current) -> Self {
        Self {
            target: current.target.clone(),
            commit: current.commit.clone(),
            result: current.result.clone(),
        }
    }

    // `proposal-stale` unless `current` reads the target the item was
    // drafted for as it stood then, so an item is never sealed over a
    // target that moved, or onto another target.
    fn holds(&self, current: &Current, kind: StagedKind, id: &str) -> Result<(), Error> {
        if *self == Self::of(current) {
            return Ok(());
        }
        Err(self.stale(current, kind, id))
    }

    // Whether the item was drafted for the target `current` reads.
    fn names(&self, current: &Current) -> bool {
        self.target == current.target
    }

    // Whether the item was drafted for the target `current` reads while it
    // was new, with no commit and no result branch.
    fn new_for(&self, current: &Current) -> bool {
        self.names(current) && self.commit.is_none() && self.result.is_none()
    }

    fn stale(&self, current: &Current, kind: StagedKind, id: &str) -> Error {
        let now = Self::of(current);
        Error::bad_request(
            "proposal-stale",
            format!(
                "{} `{id}` was drafted for {}, and the target now stands as {}",
                kind.noun(),
                self.standing(),
                now.standing()
            ),
        )
    }

    fn standing(&self) -> String {
        let commit = self
            .commit
            .as_deref()
            .map_or_else(|| "with no commit".to_owned(), |commit| format!("at commit `{commit}`"));
        let result = self
            .result
            .as_deref()
            .map_or_else(|| "no result branch".to_owned(), |tip| format!("result `{tip}`"));
        format!("target `{}` {commit}, {result}", self.target)
    }
}

// The staged record at `STAGED_KEY`.
#[derive(Serialize, Deserialize)]
struct Slot {
    id: String,
    kind: StagedKind,
    // `None` for a candidate a run naming no target staged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    binding: Option<Binding>,
}

impl Slot {
    // Fails closed on bytes that decode as no record.
    async fn read() -> Result<Option<Self>, Error> {
        Ok(Self::versioned().await?.map(|(slot, _)| slot))
    }

    async fn versioned() -> Result<Option<(Self, StoreRevision)>, Error> {
        let bucket = keyvalue::default().await?;
        let Some(entry) =
            bucket.get(STAGED_KEY.to_owned()).await.context("getting the staged record")?
        else {
            return Ok(None);
        };
        Ok(Some((Self::decode(&entry.value)?, entry.revision)))
    }

    fn decode(raw: &[u8]) -> Result<Self, Error> {
        Ok(serde_json::from_slice(raw).context("decoding the staged record")?)
    }

    fn from_entry(entry: &KeyEntry) -> Option<Self> {
        entry.bytes().and_then(|raw| Self::decode(raw).ok())
    }

    fn no_amendment(entry: &KeyEntry) -> Result<(), Error> {
        match Self::from_entry(entry) {
            Some(slot) if slot.kind == StagedKind::Amendment => Err(amendment_pending(&slot.id)),
            Some(_) | None => Ok(()),
        }
    }

    fn no_candidate(entry: &KeyEntry) -> Result<(), Error> {
        match Self::from_entry(entry) {
            Some(slot) if slot.kind == StagedKind::Revision => Err(candidate_pending(&slot.id)),
            Some(_) | None => Ok(()),
        }
    }

    // Swaps this record into the slot over `entry`, the key as it was read,
    // and prunes the candidate it displaced, bytes that decode as no record
    // naming none.
    async fn swap(self, entry: &KeyEntry) -> Result<(), Error> {
        let bucket = keyvalue::default().await?;
        bucket
            .set_json_if(STAGED_KEY, &self, None, entry.precondition())
            .await
            .context("swapping the staged record")?
            .map_err(|_conflict| {
                server_error!("swapping the staged record: another writer changed the entry first")
            })?;
        if let Some(slot) = Self::from_entry(entry).filter(|slot| slot.id != self.id) {
            prune(&slot.id, slot.kind).await;
        }
        Ok(())
    }

    async fn sealing(&self, current: &Current, repo: &BuildRepo) -> Result<Sealing, Error> {
        match self.kind {
            StagedKind::Revision => {
                let staged = Staged::read(self.id.clone(), self.binding.clone()).await?;
                Sealing::candidate(staged, current, repo).await
            }
            StagedKind::Amendment => {
                let staged = StagedAmendment::read(self.id.clone(), self.binding.clone()).await?;
                Sealing::amendment(staged, current)
            }
        }
    }

    // Claim an untargeted draft only after its destination passed validation,
    // but before writing Git. A retry can then distinguish its own seal from
    // an unrelated repository holding an identical revision.
    async fn bind(
        &mut self, current: &Current, version: StoreRevision,
    ) -> Result<StoreRevision, Error> {
        if self.binding.is_some() {
            return Ok(version);
        }
        self.binding = Some(Binding::of(current));
        keyvalue::default()
            .await?
            .set_json_if(STAGED_KEY, self, None, Precondition::Matches(version))
            .await
            .context("binding the staged item")?
            .map_err(|_conflict| {
                server_error!(
                    "the staged item changed before it could be bound; nothing was sealed"
                )
            })
    }

    async fn clear(&self, version: StoreRevision) -> Result<(), Error> {
        let bucket = keyvalue::default().await?;
        if bucket
            .delete(STAGED_KEY.to_owned(), Some(version))
            .await
            .context("clearing the sealed item")?
            .is_ok()
        {
            prune(&self.id, self.kind).await;
        }
        Ok(())
    }
}

// A document that will not delete stays as an inert orphan, so the failure
// is logged rather than raised.
async fn prune(id: &str, kind: StagedKind) {
    let Ok(container) = open_staged().await else { return };
    for name in kind.documents() {
        if let Err(error) = container.remove(&key(id, name)).await {
            tracing::warn!(%id, name, %error, "a displaced candidate document could not be pruned");
        }
    }
}

fn key(id: &str, name: &str) -> String {
    format!("{id}/{name}.json")
}

// The revision candidate `stage` left for `apply`, read back whole, with
// the target it was drafted for.
pub struct Staged {
    pub id: String,
    pub revision: Revision,
    binding: Option<Binding>,
}

impl Staged {
    async fn read(id: String, binding: Option<Binding>) -> Result<Self, Error> {
        let spec = document(&id, Spec::NAME).await?;
        let design = document(&id, Design::NAME).await?;
        let plan = document(&id, Plan::NAME).await?;
        let revision = Revision::read(&id, &spec, &design, &plan)?;
        Ok(Self {
            id,
            revision,
            binding,
        })
    }
}

async fn document(id: &str, name: &str) -> Result<Vec<u8>, Error> {
    let container = open_staged().await?;
    let object = key(id, name);
    let Some(bytes) = container.read(&object).await.context("reading staged candidate document")?
    else {
        return Err(server_error!("staged candidate `{id}` does not contain `{name}`"));
    };
    Ok(bytes.to_vec())
}

// The amendment `stage_amendment` left for review, read back whole, with
// the target it was prepared for.
pub struct StagedAmendment {
    pub id: String,
    pub amendment: Amendment,
    binding: Option<Binding>,
}

impl StagedAmendment {
    async fn read(id: String, binding: Option<Binding>) -> Result<Self, Error> {
        let body = document(&id, Amendment::NAME).await?;
        let amendment = Amendment::read(&id, &body)?;
        Ok(Self {
            id,
            amendment,
            binding,
        })
    }
}

// What a seal writes: the three documents as a revision, the revision it
// records as its parent, the commit it lands over, and, for an amendment,
// what it changed against that parent.
struct Sealing {
    revision: Revision,
    parent: Option<String>,
    over: Option<String>,
    summary: Option<Summary>,
}

impl Sealing {
    // A candidate bootstrapping the target `current` reads as new, sealed
    // with no parent as the result branch's first commit. Refused where it
    // was drafted for another target or the target has moved since, and
    // where the target is not new. A target already holding the candidate
    // seals nothing more, only for the target it was drafted for:
    // - at the tip of the result branch, the branch stays where it stands;
    // - at the head with no result branch, only where the head is a seal of
    //   it interrupted before the branch moved, and the branch moves there.
    //   That is a root commit of the created repository: only a seal
    //   commits in that checkout, and only over no commit, so no other head
    //   holding the same documents is adopted.
    async fn candidate(staged: Staged, current: &Current, repo: &BuildRepo) -> Result<Self, Error> {
        if let Some(binding) = &staged.binding
            && binding.new_for(current)
            && repo.is_created()
            && let Base::Legacy(legacy) = &current.base
            && legacy.id == staged.id
            && (current.result.is_some() || repo.is_root(&legacy.commit).await?)
        {
            return Ok(Self {
                revision: staged.revision,
                parent: None,
                over: Some(legacy.commit.clone()),
                summary: None,
            });
        }
        if let Some(binding) = &staged.binding {
            binding.holds(current, StagedKind::Revision, &staged.id)?;
        }
        current.bootstrap(repo)?;
        Ok(Self {
            revision: staged.revision,
            parent: None,
            over: current.commit.clone(),
            summary: None,
        })
    }

    // An amendment's three documents over the base it was prepared
    // against, that base its parent and the commit it was read at the one it
    // lands over, the counts by class and the parts changed its summary.
    // `proposal-stale` unless `current` reads the target as the amendment
    // was prepared against, that base current at that commit, so a
    // revision sealed since is never displaced by a change prepared against
    // the one before it. A result branch whose tip already holds the
    // amended revision, as a seal interrupted after its branch moved leaves
    // it, seals nothing more and stays where it stands. A head holding it
    // with no result branch is no seal of this amendment's, which commits
    // in a working copy of its own.
    fn amendment(staged: StagedAmendment, current: &Current) -> Result<Self, Error> {
        let StagedAmendment {
            id,
            amendment,
            binding,
        } = staged;
        let summary = Summary::of(&amendment);
        let revision = Revision {
            spec: amendment.spec,
            design: amendment.design,
            plan: amendment.plan,
        };
        let base = amendment.base;
        if let Base::Legacy(legacy) = &current.base
            && legacy.id == revision.documents()?.0
            && current.result.is_some()
            && binding.as_ref().is_some_and(|binding| {
                binding.names(current) && binding.commit.as_ref() == Some(&base.commit)
            })
        {
            return Ok(Self {
                revision,
                parent: Some(base.revision),
                over: Some(legacy.commit.clone()),
                summary: Some(summary),
            });
        }
        if let Some(binding) = &binding {
            binding.holds(current, StagedKind::Amendment, &id)?;
        }
        let at_base = matches!(
            &current.base,
            Base::Legacy(legacy) if (&legacy.id, &legacy.commit) == (&base.revision, &base.commit)
        );
        if !at_base {
            let now = match &current.base {
                Base::Legacy(legacy) => {
                    format!("holds revision `{}` at commit `{}`", legacy.id, legacy.commit)
                }
                Base::New | Base::Unmanaged | Base::Pair(_) => "holds no revision".to_owned(),
            };
            return Err(Error::bad_request(
                "proposal-stale",
                format!(
                    "amendment `{id}` was prepared against revision `{}` at commit `{}`, and the \
                     target now {now}",
                    base.revision, base.commit
                ),
            ));
        }
        Ok(Self {
            revision,
            parent: Some(base.revision),
            over: Some(base.commit),
            summary: Some(summary),
        })
    }
}

// What `commit` sealed: the revision's id, the id it displaced, the commit
// and result branch it stands on, and the diff against the displaced
// revision.
pub struct Sealed {
    pub kind: StagedKind,
    pub amendment: Option<String>,
    pub id: String,
    pub parent: Option<String>,
    pub commit: String,
    pub branch: String,
    pub diff: Option<Diff>,
}

// Stages `revision` as the candidate for `emery apply`, bound to the target
// it was drafted for, replacing any revision staged before it: every
// document written under the candidate's id, the staged record swapped by
// compare-and-swap, and the candidate it displaced pruned. A staged
// amendment is never displaced: it is `amendment-pending`, read before any
// document is written.
pub async fn stage(revision: &Revision, binding: Option<Binding>) -> Result<String, Error> {
    let entry = KeyEntry::staged().await;
    Slot::no_amendment(&entry)?;

    let (id, documents) = revision.documents()?;
    let bodies = documents.each_ref().map(|(name, body)| (*name, body.as_str()));
    put(&id, &bodies).await?;
    Slot {
        id: id.clone(),
        kind: StagedKind::Revision,
        binding,
    }
    .swap(&entry)
    .await?;
    Ok(id)
}

// Stages `amendment` for review, bound to the target it was prepared for,
// replacing any amendment staged before it: the document written under the
// amendment's id, the staged record swapped by compare-and-swap, and the
// amendment it displaced pruned. A staged revision candidate is never
// displaced: it is `amendment-pending`, read before any document is
// written.
pub async fn stage_amendment(amendment: &Amendment, binding: Binding) -> Result<String, Error> {
    let entry = KeyEntry::staged().await;
    Slot::no_candidate(&entry)?;

    let body = amendment.to_json()?;
    let id = Amendment::identify(body.as_bytes());
    put(&id, &[(Amendment::NAME, body.as_str())]).await?;
    Slot {
        id: id.clone(),
        kind: StagedKind::Amendment,
        binding: Some(binding),
    }
    .swap(&entry)
    .await?;
    Ok(id)
}

// Writes `documents` under `id` in the staged container, creating it on the first stage.
async fn put(id: &str, documents: &[(&str, &str)]) -> Result<(), Error> {
    let container = open_staged().await?;
    for (name, body) in documents {
        container
            .write(&key(id, name), body.as_bytes())
            .await
            .context("writing staged candidate document")?;
    }
    Ok(())
}

// The staged item's id and kind, whatever stands, or `None` when nothing is staged.
pub async fn staged_record() -> Result<Option<(String, StagedKind)>, Error> {
    Ok(Slot::read().await?.map(|slot| (slot.id, slot.kind)))
}

// The staged revision candidate whole, or `None` when nothing is staged:
// `amendment-pending` when an amendment stands in the slot instead, read
// no further.
pub async fn staged() -> Result<Option<Staged>, Error> {
    match Slot::read().await? {
        Some(Slot {
            id,
            kind: StagedKind::Revision,
            binding,
        }) => Staged::read(id, binding).await.map(Some),
        Some(Slot {
            id,
            kind: StagedKind::Amendment,
            ..
        }) => Err(amendment_pending(&id)),
        None => Ok(None),
    }
}

// The staged amendment whole, or `None` when nothing is staged or a
// revision candidate stands in the slot, read no further.
pub async fn staged_amendment() -> Result<Option<StagedAmendment>, Error> {
    match Slot::read().await? {
        Some(Slot {
            id,
            kind: StagedKind::Amendment,
            binding,
        }) => StagedAmendment::read(id, binding).await.map(Some),
        Some(Slot {
            kind: StagedKind::Revision,
            ..
        })
        | None => Ok(None),
    }
}

// Refuses `amendment-pending` when an amendment is staged, so a verb that
// stages a revision refuses before it spends a turn on one. Reads the slot
// as `stage` does: a record that does not decode is corruption the stage
// swaps over, never a refusal.
pub async fn no_amendment() -> Result<(), Error> {
    Slot::no_amendment(&KeyEntry::staged().await)
}

// Refuses `amendment-pending` when a revision candidate is staged, so a verb
// that stages an amendment refuses before it spends a turn on one; the slot
// is read as `no_amendment` reads it.
pub async fn no_candidate() -> Result<(), Error> {
    Slot::no_candidate(&KeyEntry::staged().await)
}

// Seals the staged item in `repo` over what `current` read: the three documents
// written under `spec/` in a working copy cut at the commit the sealing
// lands over, else, for a repository the engine creates, in the repository
// created now as its root commit, only while it still has none; what they
// changed held to the secret gate and sealed under a `RevisionMessage`
// carrying the sealing's parent and summary; the result branch moved to the
// commit; the staged item cleared; the copy removed.
pub async fn commit(repo: &BuildRepo, current: &Current) -> Result<Sealed, Error> {
    let (mut slot, version) = Slot::versioned().await?.ok_or_else(nothing_staged)?;
    let sealing = slot.sealing(current, repo).await?;
    let version = slot.bind(current, version).await?;
    let (id, documents) = sealing.revision.documents()?;
    let diff = match &current.base {
        Base::Legacy(legacy) => Some(legacy.diff(&sealing.revision)),
        Base::New | Base::Unmanaged | Base::Pair(_) => None,
    };
    let message = RevisionMessage {
        revision: id,
        parent: sealing.parent,
        base: sealing.over,
        summary: sealing.summary,
    };

    // the tree the seal lands over
    let (copy, cut) = if let Some(at) = message.base.as_deref() {
        (WorkingCopy::cut(&repo.path(), REVISION, at).await?, true)
    } else {
        repo.require_root_seal()?;
        repo.init().await?;

        // HACK: the capability cannot commit only while a repository has
        // no commit, so the head is read again just before the root seal
        // lands in the checkout
        if let Some(head) = repo.head().await? {
            return Err(Error::bad_request(
                "proposal-stale",
                format!(
                    "`{}` stands at commit `{head}`, though this run read it with no commit; \
                     nothing was sealed",
                    repo.path()
                ),
            ));
        }
        (WorkingCopy::checkout(&repo.path()), false)
    };

    let sealed = seal_copy(&documents, &message, &copy).await;
    if cut {
        copy.remove().await?;
    }
    let commit = sealed?;

    // the result branch, from where this run read it, then the item the
    // seal consumed
    repo.move_branch(&current.branch, &commit, current.result.as_deref()).await?;
    slot.clear(version).await?;
    Ok(Sealed {
        kind: slot.kind,
        amendment: (slot.kind == StagedKind::Amendment).then_some(slot.id),
        branch: current.branch.clone(),
        id: message.revision,
        parent: message.parent,
        commit,
        diff,
    })
}

// Writes `documents` into `copy` and seals them under `message`; answers
// the commit `copy` was cut at when nothing changed.
async fn seal_copy(
    documents: &Documents, message: &RevisionMessage, copy: &WorkingCopy,
) -> Result<String, Error> {
    let at = copy.path();
    let over = message.base.as_deref();
    for (name, body) in documents {
        files::write(at, &format!("{SPECIFICATION}/{name}.json"), body.as_bytes())?;
    }

    // what changed, held to the secret gate and sealed
    let pending = copy.pending().await?;
    let leaks = secrets::findings(at, &pending)?;
    if !leaks.is_empty() {
        return Err(secrets::refusal("the seal", &leaks));
    }
    match (copy.commit(&message.to_string()).await?, over) {
        (Some(commit), _) => Ok(commit),
        (None, Some(over)) => {
            tracing::info!(
                revision = %message.revision,
                commit = over,
                "the repository already holds the revision"
            );
            Ok(over.to_owned())
        }
        (None, None) => Err(server_error!("sealing the specification made no root commit")),
    }
}

// The `spec-not-generated` refusal of a verb that reads the current
// revision, saying why `current` holds none and naming the staged item
// where one stands and is not sealed.
pub async fn not_generated(current: &Current) -> Error {
    let mut clauses = vec![format!(
        "no specification revision is current for target `{}`: {}",
        current.target,
        current.absence()
    )];
    match Slot::read().await {
        Ok(Some(Slot { id, kind, .. })) => {
            clauses.push(format!("{} `{id}` is staged and not sealed", kind.noun()));
        }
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

// The `nothing-staged` refusal of a verb that reads the staged candidate.
pub fn nothing_staged() -> Error {
    Error::not_found("nothing-staged", "no candidate is staged")
}

// The `nothing-staged` refusal of a verb that reads the staged amendment,
// which a staged revision candidate does not satisfy.
pub fn no_amendment_staged() -> Error {
    Error::not_found("nothing-staged", "no amendment is staged")
}

// The `amendment-pending` refusal of a verb that reads or stages a revision
// candidate while an amendment stands in the slot.
pub fn amendment_pending(id: &str) -> Error {
    Error::bad_request(
        "amendment-pending",
        format!("amendment `{id}` is staged in place of a revision candidate"),
    )
}

// The `amendment-pending` refusal of a verb that stages an amendment while a
// revision candidate stands in the slot, awaiting its seal.
pub fn candidate_pending(id: &str) -> Error {
    Error::bad_request(
        "amendment-pending",
        format!("candidate `{id}` is staged and not sealed, where the amendment would go"),
    )
}
