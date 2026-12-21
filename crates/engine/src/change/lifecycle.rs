//! Opens, refines, reads, lists and abandons one target's change requests in a change store.

use omnia_sdk::Error;
use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};

use super::{
    Access, AuthorInput, AuthorOutput, Entry, Id, Named, Request, State, StoreRef, Summary, author,
    still_open,
};
use crate::sources::{RepositorySource, SourceConfig};
use crate::vcs::TargetRef;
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
    /// Reads one change whole, in any state, without resolving it.
    Read(Id),
    /// Lists the target's open changes.
    List,
    /// Abandons one open change at the version this run reads.
    Abandon(Id),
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
        /// The request.
        request: Box<Request>,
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

/// A change an authoring run saved.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Saved {
    /// The change's number, which stays the same through edits and abandonment.
    pub change: Id,
    /// The version saved, which the next write must observe.
    pub version: String,
    /// The target.
    pub target: String,
    /// The commit the change was first reconciled against.
    pub authored_at: String,
    /// Each record the run added, changed or retired against what it refined.
    pub changes: blueprint::Summary,
    /// Each operation of the change no work item names.
    pub uncovered: blueprint::Summary,
    /// The sources read from a repository.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<RepositorySource>,
}

/// Takes one [`Action`] on the changes a change store holds for the target `command` names.
///
/// - Authoring reads the change it refines, refusing one that is not open,
///   then authors as [`author`] does and saves the result: a new change under
///   its own number, or the refined change over the version the run read.
///   Sources that change nothing save nothing. Another change is never read
///   or written.
/// - Reading returns one change whole, its state, version and digest
///   included, whatever its state, and resolves nothing against Git.
/// - Listing returns every open change for the target, across the store's
///   pages.
/// - Abandoning reads the change, refuses one that is not open, and
///   abandons the version read. It builds nothing and writes no Git.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code
///   `build-target-required` when no target names the repository; with code
///   `change-closed` when a refinement or abandonment names a completed or
///   abandoned change; with code `secret-detected` when the request an
///   authoring run would save carries a credential, so nothing is saved,
///   the description holding [`SPECIFICATION_LEAK`] when only the
///   originals Git holds carry it;
///   when the change is for another target, or the store refuses the
///   request; and each refusal [`author`] makes.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] when the store holds no change
///   of that number, and each error of that class [`author`] returns.
/// - Returns [`omnia_sdk::ErrorKind::Conflict`] with code `change-moved` when
///   the change moved after the run read it; the newer version stands.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when the store cannot be
///   opened, read or written, and each error of that class or
///   [`omnia_sdk::ErrorKind::BadGateway`] [`author`] returns.
pub async fn run(command: Command) -> Result<ChangeOutput, Error> {
    let Command {
        action,
        store,
        target,
    } = command;
    let required =
        |target: Option<TargetRef>| target.ok_or_else(|| target_required("`emery change`"));
    match action {
        Action::Author { change, sources } => saved(&store, target, change, sources).await,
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
    let entry = Named::open(store, Access::Read).await?.read(id).await?;
    for_target(&entry, &target)?;
    Ok(ChangeOutput::Read {
        change: entry.id,
        version: entry.version,
        state: entry.state,
        digest: entry.digest,
        request: Box::new(entry.request),
    })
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
) -> Result<ChangeOutput, Error> {
    let opened = match (change, &target) {
        (Some(_), None) => return Err(target_required("`emery change`")),
        (None, None) => None,
        (change, Some(target)) => {
            let store = Named::open(store, editing(store)).await?;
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
        uncovered,
        repositories,
    } = author(AuthorInput {
        sources,
        target: target.clone(),
        request: opened
            .as_ref()
            .and_then(|(_, entry)| entry.as_ref())
            .map(|entry| entry.request.clone()),
    })
    .await?;
    let (Some(target), Some((store, refined))) = (target, opened) else {
        return Err(target_required("`emery change`"));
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
        None => (store.create(request).await?, true),
    };
    tracing::info!(change = entry.id, target = %target.name, opened, "saved");
    let saved = Saved {
        change: entry.id,
        version: entry.version,
        target: target.name,
        authored_at,
        changes,
        uncovered,
        repositories,
    };
    Ok(if opened { ChangeOutput::Opened(saved) } else { ChangeOutput::Refined(saved) })
}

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
    for (n, note) in (1..).zip(&request.notes) {
        scan(format!("note {n}"), note.as_bytes());
    }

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
