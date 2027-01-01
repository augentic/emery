//! Opens, refines, reads, lists and abandons one target's change requests in a change store.

use std::collections::{BTreeMap, BTreeSet};

use omnia_sdk::{Error, server_error};
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

use super::author::{Additions, AuthorInput, AuthorOutput, author, examples};
use super::{Access, Entry, Id, Named, Plan, Request, State, StoreRef, Summary, still_open};
use crate::build::delivered;
use crate::current::{Base, Current};
use crate::sources::{RepositorySource, SourceConfig};
use crate::vcs::{BuildRepo, TargetRef};
use crate::{blueprint, document, secrets, target_required};

/// What `emery change` asks of one target's changes in a change store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Command {
    /// What to do.
    pub action: Action,
    /// The change store, and the confirmation of a remote one's destination.
    pub store: StoreRef,
    /// The target the changes are for; a run naming none is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
}

/// One action [`run`] takes on a target's changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    /// Authors a change from `sources`: opens a new one, or refines `change`.
    Author {
        /// The open change to refine; `None` opens a new one.
        change: Option<Id>,
        /// The sources, in declaration order.
        sources: Vec<SourceConfig>,
    },
    /// Reconciles only the edits of an open change that no longer apply.
    Reconcile {
        /// The open change.
        change: Id,
        /// The sources restating the conflicting edits to keep.
        sources: Vec<SourceConfig>,
    },
    /// Adds the recorded examples `files` list to an open change, with no source and no model turn.
    AddExamples {
        /// The open change.
        change: Id,
        /// The files, in the order named.
        files: Vec<ExampleFile>,
    },
    /// Opens the next milestone `plan` divides an open change into, as a new change.
    Milestone {
        /// The open change.
        change: Id,
        /// How the change is divided; none divides no change.
        plan: Option<Plan>,
    },
    /// Reads one change whole, in any state, without resolving it.
    Read(Id),
    /// Lists the target's open changes.
    List,
    /// Abandons one open change at the version this run reads.
    Abandon(Id),
}

/// One file of recorded examples an operator names for [`Action::AddExamples`].
///
/// The text is a nonempty JSON array. Each entry gives `requirement`, `name`,
/// `description` and `example`, an `emery-example/1` object kept as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ExampleFile {
    /// The path the operator named the file by, which the change's work item cites.
    pub path: String,
    /// The file's text.
    pub text: String,
}

/// What [`run`] did, tagged by `outcome` in JSON.
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "kebab-case", rename_all_fields = "kebab-case")]
pub enum ChangeOutput {
    /// A new change was saved under its own number.
    Opened(Saved),
    /// An open change was saved at a new version.
    Refined(Saved),
    /// The sources change nothing, so nothing was saved.
    Unchanged {
        /// The target.
        target: String,
        /// The change the run would have refined, if any.
        #[serde(skip_serializing_if = "Option::is_none")]
        change: Option<Id>,
        /// The sources read from a repository.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        repositories: Vec<RepositorySource>,
    },
    /// One change, read whole.
    Read {
        /// The change's number.
        change: Id,
        /// The version read.
        version: String,
        /// The change's state, a completed one with what delivered it.
        ///
        /// JSON spells it as `state` (`open`, `completed` or `abandoned`)
        /// and, for a completed change, `delivery`.
        #[serde(flatten, serialize_with = "state_fields")]
        state: State,
        /// The engine's digest of the request.
        digest: String,
        /// The change this one was opened from as a milestone, if any.
        #[serde(skip_serializing_if = "Option::is_none")]
        milestone_of: Option<Id>,
        /// Each change opened from this one as a milestone, in number order.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        milestones: Vec<Opened>,
        /// The request.
        request: Box<Request>,
    },
    /// A milestone opened from the change is still open, so nothing was saved.
    MilestoneOpen {
        /// The target.
        target: String,
        /// The change the milestones were opened from.
        change: Id,
        /// Each open milestone, in number order.
        milestones: Vec<Opened>,
    },
    /// The change is not divided, so no milestone was opened: it is its own last milestone.
    MilestoneLast {
        /// The target.
        target: String,
        /// The change, reviewed and built under its own number.
        change: Id,
        /// Each completed milestone the run first carried the change forward past, in number order.
        carried: Vec<Id>,
        /// Additions in Git since the carried change's previous authoring commit that no carried milestone delivered, by ID.
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        added_in_git: BTreeMap<String, String>,
        /// The carried change's additions to compare with those in Git, by placeholder.
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        added_by_change: BTreeMap<String, String>,
    },
    /// The target's open changes, in number order.
    Listed {
        /// The target.
        target: String,
        /// Each open change.
        changes: Vec<Summary>,
    },
    /// A change was abandoned; Git is unchanged.
    Abandoned {
        /// The target.
        target: String,
        /// The change abandoned.
        change: Id,
    },
}

/// A change opened from another as a milestone, in the state the run read.
#[derive(Debug, Serialize)]
pub struct Opened {
    /// The milestone's number.
    pub change: Id,
    /// Its state: `open`, `completed` or `abandoned` in JSON.
    #[serde(serialize_with = "state_name")]
    pub state: State,
}

/// A change an authoring run saved.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Saved {
    /// The change's number, which stays the same through edits and abandonment.
    pub change: Id,
    /// For a milestone this run opened, the change it was opened from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone_of: Option<Id>,
    /// For a milestone this run opened, each completed milestone the larger change was first carried past.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub carried: Vec<Id>,
    /// The version saved, which the next write must observe.
    pub version: String,
    /// The target.
    pub target: String,
    /// The commit the change was opened or last reconciled against.
    pub authored_at: String,
    /// Each record the run added, changed or retired against what it refined.
    pub changes: blueprint::Summary,
    /// Conflicting edits dropped by reconciliation, by record ID.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
    /// Additions in Git since the previous authoring commit, by ID, on reconciliation or a carry.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub added_in_git: BTreeMap<String, String>,
    /// The request's additions to compare with those in Git, by placeholder.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub added_by_change: BTreeMap<String, String>,
    /// Each operation of the change no work item names.
    pub uncovered: blueprint::Summary,
    /// The sources read from a repository.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<RepositorySource>,
}

/// Takes one [`Action`] on the changes a change store holds for the target `command` names.
///
/// - Authoring reads the change it refines, refusing one that is not open,
///   then drafts the request as below and saves the result: a new change
///   under its own number, or the refined change over the version the run
///   read. Sources that change nothing save nothing. Another change is never
///   read or written.
/// - Adding examples reads the change, refuses one that is not open, and
///   saves it at a new version with each entry of its files added as
///   [described below](#adding-examples).
/// - Opening a milestone reads the change, refuses one that is not open,
///   carries it forward past each delivered milestone, and saves a new
///   change holding its next milestone, as
///   [described below](#opening-a-milestone).
/// - Reading returns one change whole, its state, version and digest
///   included, whatever its state, and resolves nothing against Git. It
///   names the change it was opened from as a milestone, and each milestone
///   opened from it, with its state.
/// - Listing returns every open change for the target, across the store's
///   pages.
/// - Abandoning reads the change, refuses one that is not open, and
///   abandons the version read. It builds nothing and writes no Git.
///
/// # Authoring
///
/// The source list is checked first, then the target, before any adapter
/// loads. What is current for the target is the tip of its result branch,
/// `emery/<target>`, where it exists, else the commit the repository stands
/// at: a system specification. A new target, one whose engine-managed
/// repository is absent or has no commit, is first given its repository and
/// a first commit holding an empty specification, which a run that then
/// fails leaves standing. The refined request's edits are applied to what is
/// current, and claims are matched to the result as
/// [`sources`](crate::sources) describes.
///
/// [`Action::Reconcile`] applies only the earlier edits whose originals
/// still match. An edit Git already holds is not a conflict. Sources may
/// change only the conflicting records. Omission drops a conflicting edit.
/// A successful conditional save lists intervening additions beside the
/// request's own and moves `authored-at` to the current commit.
///
/// A source read from a repository is checked out at its revision after the
/// adapters load, each repository fetched or cloned once however many
/// sources name it, and its working copy is removed once every source has
/// answered. Sources are extracted concurrently, and the first failure
/// among them ends the run.
///
/// - A record the run leaves alone keeps the request's edit, or is
///   untouched.
/// - A requirement, decision or contract the run adds takes a placeholder
///   above the request's highest of its kind (`REQ-NEW-1`), and keeps it on
///   a later refinement.
/// - `base` holds each changed or retired record as the current
///   specification holds it, and `proposed` each replacement and addition.
///   A record the result holds as the current specification does is in
///   neither.
/// - The run's words are each source's inline text, or `name: path` for a
///   path. They become a new request's title (their first line) and intent,
///   and a work item naming the records the run changed.
/// - A work item's reference to a record that leaves the request is
///   dropped, and an item left naming none goes.
/// - Citations explain the records the request holds, each run adding its
///   own.
///
/// An ordinary refinement keeps `authored-at`. Both kinds keep the title and intent.
/// Reordering records alone is no change.
///
/// # Adding examples
///
/// [`Action::AddExamples`] runs no source and no model turn. The change is
/// applied to what is current as an ordinary refinement applies it, which
/// refuses an original that no longer matches, and is refused as an
/// authoring run is for its target and checkout. Each entry of each
/// [`ExampleFile`] is then added as a contract under a placeholder above the
/// change's own (`CON-NEW-1`), naming its one requirement, with content one
/// `emery-example/1` fence holding the entry's `example` byte for byte.
/// The requirement is one the current specification holds or one the change
/// adds, and the change may not retire it. One work item names the added
/// contracts: `item-N` above the change's highest, titled `example: <path>`
/// for the first file, with one such line per file as its description. No
/// citation is added. Every other part of the change stays as saved,
/// `authored-at` included.
///
/// # Opening a milestone
///
/// [`Action::Milestone`] runs no source and no model turn. When a milestone
/// opened from the change is open, it saves nothing and returns
/// [`ChangeOutput::MilestoneOpen`], naming each.
///
/// Otherwise the change is first carried forward past each completed
/// milestone opened from it, or from one of its milestones, whose records
/// it still holds, in number order:
///
/// - a milestone delivered a record when it adds the record's placeholder
///   with the same subject, title or name, or holds the same original, byte
///   for byte;
/// - its delivery is proven from Git as [`review`](crate::show::review)
///   proves a completed change's;
/// - each record it delivered leaves the change, and each remaining
///   reference to a delivered placeholder names its permanent ID;
/// - a delivered definition contract the current commit holds stays as
///   that record, widened to name each requirement the change gives it;
/// - a work item's or citation's reference to a record that left goes, and
///   a work item left naming none;
/// - `authored-at` moves to the current commit, and the change is saved
///   over the version the run read, once it resolves against what is
///   current.
///
/// The change is then resolved against what is current, as
/// [`review`](crate::show::review) resolves it, and cut as the review lists
/// its milestones. When it is not divided, nothing is opened and
/// [`ChangeOutput::MilestoneLast`] names it. Otherwise its first milestone
/// is saved as a new change opened from it, in one create:
///
/// - its target and intent are the change's, and its title the change's
///   followed by the milestone's stems;
/// - `authored-at` is the commit resolved against;
/// - it holds the milestone's records as the change holds them, each
///   addition under the change's placeholder, and a contract naming only
///   the requirements the milestone holds or what is current holds;
/// - one work item, `item-1`, names every record, and the citations are
///   those of its records.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code
///   `build-target-required` when no target names the repository; with code
///   `change-closed` when a refinement, abandonment or milestone names a
///   completed or abandoned change; with code `secret-detected` when the
///   request an authoring run would save carries a credential, so nothing
///   is saved,
///   the description holding [`SPECIFICATION_LEAK`] when only the
///   originals Git holds carry it;
///   when the change is for another target, or the store refuses the
///   request. An authoring run is also refused:
///   - an empty source list, with code `change-source-required`;
///   - reconciliation on a store without conditional updates, with code
///     `change-reconcile-unsupported`;
///   - a project checkout with no commit, with code `checkout-uncommitted`;
///   - the repository's head holding commits the result branch lacks, with
///     code `checkout-ahead`, or neither holding the other, with code
///     `checkout-diverged`;
///   - a result branch Git made at a new target's first commit, its
///     repository's initial branch spelled `emery/<target>`;
///   - code with no `spec/`, with code `target-unmanaged`;
///   - a missing document, with code `spec-incomplete`;
///   - an invalid document, record or link, an unknown field among them,
///     with code `spec-malformed`;
///   - unexpected entries under `spec/`, with code `spec-ambiguous`;
///   - an original the refined request holds differs from the current record
///     of its ID, or a contract names a requirement the result lacks, each
///     named, with code `proposal-unresolved`, the description opening with
///     [`NO_LONGER_APPLIES`](crate::change::NO_LONGER_APPLIES);
///   - a `retire` matching no standing requirement, decision or contract,
///     with code `retire-unmatched`;
///   - sources tied at the top rank that disagree, a top-ranked
///     definition's covered requirement claim that names no requirement of
///     the result or several, a claim that could revise or withdraw two
///     standing records, a scenario no claim evidences an outcome for, a
///     retirement of a requirement a proposed contract names, or a
///     withdrawal naming a contract beside another record or a decision or
///     contract beside a behaviour it names by no record id, each named,
///     with code `proposal-unresolved`;
///   - a target whose name is not kebab-case;
///   - a malformed or repeated source name, or one named `baseline`;
///   - a workspace path outside the project, or outside the repository a
///     source names;
///   - a repository source with inline text in place of a path;
///   - two digests on one adapter, or two adapters naming one guest — two
///     versions of one package;
///   - an adapter that is not a source adapter ([`Axis::Source`](crate::Axis));
///   - a release the store lacks whose namespace the deployment routes
///     nowhere, a pre-compiled artifact, or an adapter that resolves to other
///     bytes than its digest pin, with code `refused`;
///   - an incompatible adapter, with code `unsupported-version`;
///   - a source that refuses its input;
///   - a new target whose sources contribute no requirement claim;
///   - a synthesis answer that cannot be accepted;
///   - the run leaves the request no record to change, or no work item.
///
///   Opening a milestone is also refused when the store keeps no
///   milestones; when the delivery of a milestone the change is carried
///   forward past cannot be confirmed, naming it and its commit; when every
///   record of the change, or every record a work item names, was
///   delivered, naming `--abandon`; as an authoring run is refused for its
///   checkout; and as a review of the change is refused.
///
///   Adding examples is also refused with code `proposal-unresolved`, the
///   description opening with [`EXAMPLES_UNRESOLVED`], when a file is not a
///   nonempty JSON array of entries, an entry is not an object or holds an
///   unknown field or a malformed example, or names a requirement neither
///   current nor added by the change, or one it retires, every entry at
///   fault named.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] when the store holds no change
///   of that number, and with code `revision-not-found` when a repository,
///   or the revision a source reads it at, does not exist, or when the
///   repository no longer holds the refined request's `authored-at` commit,
///   or the current commit does not descend from it, or when the result
///   branch does not reach the commit that delivered a milestone the change
///   is carried forward past; and with code `spec-not-generated` when a
///   milestone's target has no commit.
/// - Returns [`omnia_sdk::ErrorKind::Conflict`] with code `change-moved` when
///   the change moved after the run read it; the newer version stands.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when the store cannot be
///   opened, read or written; when evidence has
///   [`Evidence::findings`](emery_adapter::source::Evidence::findings); when
///   the `[plan]` table cuts a milestone that breaks a specification's
///   rules; or when serialisation or version control fails. A new target's first
///   commit that Git refuses, that holds nothing, or that would hold
///   anything but the three documents is one, naming the repository and
///   each path before any adapter loads.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when an adapter, its
///   acquisition, the model, or a repository's remote fails upstream.
///
/// A loader's or a source's error keeps its own class and code.
pub async fn run(command: Command) -> Result<ChangeOutput, Error> {
    let Command {
        action,
        store,
        target,
    } = command;
    let required = |target: Option<TargetRef>| target.ok_or_else(target_required);
    match action {
        Action::Author { change, sources } => saved(&store, target, change, sources, false).await,
        Action::Reconcile { change, sources } => {
            saved(&store, target, Some(change), sources, true).await
        }
        Action::AddExamples { change, files } => {
            exemplified(&store, required(target)?, change, &files).await
        }
        Action::Milestone { change, plan } => {
            milestone(&store, required(target)?, change, plan.as_ref()).await
        }
        Action::Read(id) => read(&store, required(target)?, id).await,
        Action::List => {
            let target = required(target)?;
            Ok(ChangeOutput::Listed {
                changes: Named::open(&store, Access::Read).await?.list(&target.name).await?,
                target: target.name,
            })
        }
        Action::Abandon(id) => abandoned(&store, required(target)?, id).await,
    }
}

async fn read(store: &StoreRef, target: TargetRef, id: Id) -> Result<ChangeOutput, Error> {
    let store = Named::open(store, Access::Read).await?;
    let entry = store.read(id).await?;
    for_target(&entry, &target)?;
    let milestones = store.milestones(id).await?;
    Ok(ChangeOutput::Read {
        change: entry.id,
        version: entry.version,
        state: entry.state,
        digest: entry.digest,
        milestone_of: entry.milestone_of,
        milestones: milestones.into_iter().map(Opened::from).collect(),
        request: Box::new(entry.request),
    })
}

impl From<super::Milestone> for Opened {
    fn from(milestone: super::Milestone) -> Self {
        Self {
            change: milestone.id,
            state: milestone.state,
        }
    }
}

// Opens the next milestone of change `id` as `plan` divides it, once the
// change is carried forward past each completed milestone. An open one is
// named, and nothing is saved.
async fn milestone(
    store: &StoreRef, target: TargetRef, id: Id, plan: Option<&Plan>,
) -> Result<ChangeOutput, Error> {
    // what is current, read first so a target no change may edit is
    // refused before the store
    let repo = target.repo()?;
    let current = Current::resolve(&repo, &target.name).await?;
    current.modifiable()?;
    current.unclaimed(&repo).await?;

    let named = Named::open(store, editing(store)).await?;
    let mut entry = named.read(id).await?;
    for_target(&entry, &target)?;
    still_open(&entry, "divided into milestones")?;

    // an open milestone opened from it
    let open: Vec<Opened> = named
        .milestones(id)
        .await?
        .into_iter()
        .filter(|m| m.state == State::Open)
        .map(Opened::from)
        .collect();
    if !open.is_empty() {
        return Ok(ChangeOutput::MilestoneOpen {
            target: target.name,
            change: id,
            milestones: open,
        });
    }

    // the change carried forward, resolved before it is saved
    let (request, carried, additions) =
        carried(&named, &store.name, &repo, &current, &entry).await?;
    let resolved = request.over(&repo, &current).await?;
    if !carried.is_empty() {
        leak_free(&request)?;
        entry = named.update(&entry, request).await?;
        tracing::info!(change = id, ?carried, target = %target.name, "carried forward");
    }

    // its first milestone, or none once it is undivided
    let first = match plan {
        Some(plan) => entry.request.first_milestone(id, plan, &resolved)?,
        None => None,
    };
    let Some(request) = first else {
        return Ok(ChangeOutput::MilestoneLast {
            target: target.name,
            change: id,
            carried,
            added_in_git: additions.git,
            added_by_change: additions.change,
        });
    };
    leak_free(&request)?;
    let authored_at = request.authored_at.clone();
    let changes = request.changes();
    let saved = named.create(request, Some(id)).await?;
    tracing::info!(change = saved.id, milestone_of = id, target = %target.name, "milestone opened");
    Ok(ChangeOutput::Opened(Saved {
        change: saved.id,
        milestone_of: Some(id),
        carried,
        version: saved.version,
        target: target.name,
        authored_at,
        changes,
        dropped: Vec::new(),
        added_in_git: additions.git,
        added_by_change: additions.change,
        uncovered: blueprint::Summary(Vec::new()),
        repositories: Vec::new(),
    }))
}

// Change `entry`'s request carried forward past each completed milestone
// opened from it whose records it still holds, authored at the current
// commit, with those milestones in number order and the records Git added
// since the request's previous authoring commit that none of them
// delivered. Each is first proven delivered from Git. A request no
// milestone delivered anything of is returned as saved, with none.
async fn carried(
    named: &Named, store: &str, repo: &BuildRepo, current: &Current, entry: &Entry,
) -> Result<(Request, Vec<Id>, Additions), Error> {
    let id = entry.id;
    let mut request = entry.request.clone();
    let mut carried = Vec::new();
    let mut delivered_ids = BTreeSet::new();
    for milestone in named.completed_milestones(id).await? {
        let records = request.delivered_by(&milestone.request);
        let State::Completed(delivery) = &milestone.state else { continue };
        if records.is_empty() {
            continue;
        }
        milestone.request.matches(&current.target)?;
        let resolved = delivered(repo, current, store, &milestone, delivery).await?;
        let Base::Blueprint { blueprint, .. } = &current.base else {
            return Err(current.not_generated());
        };
        request.carry(&records, &resolved.numbered, blueprint);
        let left = resolved.numbered.into_iter().filter(|(added, _)| records.contains(added));
        delivered_ids.extend(left.map(|(_, permanent)| permanent));
        carried.push(milestone.id);
    }
    if carried.is_empty() {
        return Ok((request, carried, Additions::default()));
    }

    // what is left, authored at the current commit
    let milestones = comma_separated(&carried);
    if request.held().is_empty() {
        return Err(omnia_sdk::bad_request!(
            "milestones {milestones} delivered every record change {id} holds, so nothing was \
             saved; abandon it with `emery change {id} --abandon`"
        ));
    }
    if request.work_items.is_empty() {
        return Err(omnia_sdk::bad_request!(
            "once milestones {milestones} are delivered, no work item of change {id} names what \
             it still holds, so nothing was saved; abandon it with `emery change {id} --abandon` \
             and open a new change with `emery change`"
        ));
    }

    // the records Git added since the previous authoring commit, which a
    // review stops listing once it moves
    let Base::Blueprint { blueprint, .. } = &current.base else {
        return Err(current.not_generated());
    };
    let authored = request.authored(repo).await?;
    let additions = Additions::between(blueprint, &authored, &request.proposed, &delivered_ids);
    request.authored_at = current.commit.clone().ok_or_else(|| current.not_generated())?;
    request
        .check()
        .map_err(|refusal| server_error!("the carried change {id} is invalid: {refusal}"))?;
    Ok((request, carried, additions))
}

// `ids` as `1, 2`.
fn comma_separated(ids: &[Id]) -> String {
    ids.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")
}

async fn abandoned(store: &StoreRef, target: TargetRef, id: Id) -> Result<ChangeOutput, Error> {
    let store = Named::open(store, editing(store)).await?;
    let entry = store.read(id).await?;
    for_target(&entry, &target)?;
    still_open(&entry, "abandoned")?;
    store.abandon(&entry).await?;
    tracing::info!(change = id, target = %target.name, "abandoned");
    Ok(ChangeOutput::Abandoned {
        target: target.name,
        change: id,
    })
}

// Authors change `change`, or a new one, from `sources`, and saves it. The
// store is opened for editing before authoring, so a destination the
// operator has not confirmed is refused before any source runs; opening
// writes nothing. A new change's sources are checked before its target, as
// `author` checks them. The request is held to the secret gate whole before
// any store keeps it: a remote store's history cannot forget a write.
async fn saved(
    store: &StoreRef, target: Option<TargetRef>, change: Option<Id>, sources: Vec<SourceConfig>,
    reconcile: bool,
) -> Result<ChangeOutput, Error> {
    let opened = match (change, &target) {
        (Some(_), None) => return Err(target_required()),
        (None, None) => None,
        (change, Some(target)) => {
            let store = Named::open(store, editing(store)).await?;
            if reconcile {
                store.require_conditional_update()?;
            }
            let refined = match change {
                Some(id) => {
                    let entry = store.read(id).await?;
                    for_target(&entry, target)?;
                    still_open(&entry, "refined")?;
                    Some(entry)
                }
                None => None,
            };
            Some((store, refined))
        }
    };
    let AuthorOutput {
        request,
        changes,
        dropped,
        additions,
        uncovered,
        repositories,
    } = author(AuthorInput {
        sources,
        reconcile,
        target: target.clone(),
        request: opened
            .as_ref()
            .and_then(|(_, entry)| entry.as_ref())
            .map(|entry| entry.request.clone()),
    })
    .await?;
    let (Some(target), Some((store, refined))) = (target, opened) else {
        return Err(target_required());
    };
    let Some(request) = request else {
        return Ok(ChangeOutput::Unchanged {
            target: target.name,
            change,
            repositories,
        });
    };

    leak_free(&request)?;
    let authored_at = request.authored_at.clone();
    let (entry, opened) = match refined {
        Some(entry) => (store.update(&entry, request).await?, false),
        None => (store.create(request, None).await?, true),
    };
    tracing::info!(change = entry.id, target = %target.name, opened, "saved");
    let saved = Saved {
        change: entry.id,
        milestone_of: None,
        carried: Vec::new(),
        version: entry.version,
        target: target.name,
        authored_at,
        changes,
        dropped,
        added_in_git: additions.git,
        added_by_change: additions.change,
        uncovered,
        repositories,
    };
    Ok(if opened { ChangeOutput::Opened(saved) } else { ChangeOutput::Refined(saved) })
}

// Adds the examples `files` list to change `id` and saves it over the
// version read, held to the secret gate as an authored request is.
async fn exemplified(
    store: &StoreRef, target: TargetRef, id: Id, files: &[ExampleFile],
) -> Result<ChangeOutput, Error> {
    let store = Named::open(store, editing(store)).await?;
    let entry = store.read(id).await?;
    for_target(&entry, &target)?;
    still_open(&entry, "refined")?;
    let mut request = entry.request.clone();
    let (changes, uncovered) = examples::add(&mut request, &target, files).await?;

    leak_free(&request)?;
    let authored_at = request.authored_at.clone();
    let entry = store.update(&entry, request).await?;
    tracing::info!(change = entry.id, target = %target.name, "examples added");
    Ok(ChangeOutput::Refined(Saved {
        change: entry.id,
        milestone_of: None,
        carried: Vec::new(),
        version: entry.version,
        target: target.name,
        authored_at,
        changes,
        dropped: Vec::new(),
        added_in_git: BTreeMap::new(),
        added_by_change: BTreeMap::new(),
        uncovered,
        repositories: Vec::new(),
    }))
}

/// The words a `proposal-unresolved` refusal from [`run`] opens with when example files are at fault.
///
/// A caller can key a recovery hint that sends the operator to the files
/// rather than the sources.
pub const EXAMPLES_UNRESOLVED: &str = "the example files leave the change unresolved";

/// The words a `secret-detected` refusal from [`run`] holds when only the records Git holds carry the credential.
///
/// No source can clear it: the request copies each original whole from the
/// target's specification. A caller can key a recovery hint that sends the
/// operator to the specification rather than the sources.
pub const SPECIFICATION_LEAK: &str = "the target's specification already carries a credential";

// Refuses a request that carries a credential in any part a store keeps,
// naming each part without the credential: records by side and ID, work
// items and citations by position. When only `base` records carry one, the
// credential came from Git, not the run, so the refusal says so.
fn leak_free(request: &Request) -> Result<(), Error> {
    let mut leaks = Vec::new();
    let mut scan = |part: String, bytes: &[u8]| {
        if let Some(credential) = secrets::carried(bytes) {
            leaks.push(format!("- {part}: {credential}"));
        }
    };

    // the author's words
    scan("title".to_owned(), request.title.as_bytes());
    scan("intent".to_owned(), request.intent.as_bytes());

    // the records, each whole, on both sides
    for (side, records) in [("base", &request.base), ("proposed", &request.proposed)] {
        for requirement in &records.requirements {
            scan(format!("{side} {}", requirement.id), &encoded(requirement)?);
        }
        for decision in &records.decisions {
            scan(format!("{side} {}", decision.id), &encoded(decision)?);
        }
        for contract in &records.contracts {
            scan(format!("{side} {}", contract.id), &encoded(contract)?);
        }
    }

    // the work items and citations
    for (n, item) in (1..).zip(&request.work_items) {
        scan(format!("work item {n}"), &encoded(item)?);
    }
    for (n, citation) in (1..).zip(&request.citations) {
        scan(format!("citation {n}"), &encoded(citation)?);
    }

    if leaks.is_empty() {
        return Ok(());
    }
    let listed = leaks.join("\n");
    let description = if leaks.iter().all(|leak| leak.starts_with("- base ")) {
        format!(
            "{SPECIFICATION_LEAK} in the records this change edits, so nothing was saved:\n{listed}"
        )
    } else {
        format!("the change request carries a credential, so nothing was saved:\n{listed}")
    };
    Err(Error::bad_request("secret-detected", description))
}

// One part of a request laid out as a specification document is, one field
// a line, so the gate reads its line breaks as the build's gate reads them.
fn encoded(part: &impl Serialize) -> Result<Vec<u8>, Error> {
    Ok(document::canonical(part, "the change request")?.into_bytes())
}

// Edit access, with the confirmation of a remote destination the run carries.
fn editing(store: &StoreRef) -> Access {
    Access::Edit(store.confirmation.clone())
}

// `state` as its JSON fields: its name, and a completed change's delivery.
fn state_fields<S: Serializer>(state: &State, serializer: S) -> Result<S::Ok, S::Error> {
    let mut fields = serializer.serialize_map(None)?;
    fields.serialize_entry("state", &state.to_string())?;
    if let State::Completed(delivery) = state {
        fields.serialize_entry("delivery", delivery)?;
    }
    fields.end()
}

fn state_name<S: Serializer>(state: &State, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(state)
}

// Refuses a change another target's run names: each target's changes are
// its own, though one store may hold several targets'.
fn for_target(entry: &Entry, target: &TargetRef) -> Result<(), Error> {
    if entry.request.target == target.name {
        return Ok(());
    }
    Err(omnia_sdk::bad_request!(
        "change {} is for target `{}`, not `{}`",
        entry.id,
        entry.request.target,
        target.name
    ))
}
