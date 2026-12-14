//! Keeps each lineage's publishing state: what Emery has written to GitHub for it, and what it is about to.
//!
//! One state document per target and lineage, keyed
//! `<PROJECTION_KEY>.<target>.<lineage>`, binds the lineage to one project
//! and issue repository by node id and holds one [`Binding`] per work item
//! Emery started to publish. A binding moves through its [`Phase`]s only
//! forward, and each move is saved before the GitHub write it announces.
//! A binding holds the [`Content`] Emery last applied to its issue, and,
//! while an update of it may be in flight, the content that update sends.
//!
//! Every save is conditional on the state as this run last read or wrote
//! it, so a second writer is caught at its next save. That is no lease
//! across a GitHub call: publishing stays one writer per lineage.

use std::collections::BTreeMap;

use omnia_sdk::keyvalue::Precondition;
use omnia_sdk::{Error, conflict, keyvalue, server_error};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::breakdown::RecordStamp;
use super::destination::ResolvedDestination;
use crate::github::Issue;
use crate::revision::ItemId;

/// The state-store key every lineage's publishing state is kept under, as `roadmap-projection.<target>.<lineage>`.
pub const PROJECTION_KEY: &str = "roadmap-projection";

/// The phrase the refusal to publish a lineage anywhere but the destination it published to carries.
pub const LINEAGE_MOVED: &str = "a lineage never moves to another destination";

fn key(target: &str, lineage: &str) -> String {
    format!("{PROJECTION_KEY}.{target}.{lineage}")
}

// What Emery last applied for a lineage, read without a destination: the
// project its markers name by node id, the revision last published, and
// each item's binding.
pub struct Applied {
    pub project: String,
    pub revision: String,
    pub items: Vec<Binding>,
}

impl Applied {
    // The publishing state of `target`'s `lineage`, if any is stored.
    //
    // # Errors
    //
    // A server error when storage fails, or the state is stored under
    // another version, does not decode, or names another lineage.
    pub async fn read(target: &str, lineage: &str) -> Result<Option<Self>, Error> {
        let state = State::read(&key(target, lineage), target, lineage).await?;
        Ok(state.map(|(state, _)| Self {
            project: state.project,
            revision: state.revision,
            items: state.items,
        }))
    }
}

// How far an item's publication got. Each phase is saved before the write
// it names is sent. An update of a published issue is announced by the
// binding's `update`, not by a phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Phase {
    // The issue may have been created; its identity is not known yet.
    PendingCreate,
    // The issue exists; it may not be on the project yet.
    PendingMembership,
    // The issue exists and its card is on the project.
    Published,
}

// What an item's issue says, with the proposal and the records it was
// rendered from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Content {
    pub proposal: String,
    pub title: String,
    pub body: String,
    // Each record the item names, by id, with what the proposal did to it
    // and its digest.
    pub records: BTreeMap<String, RecordStamp>,
}

impl Content {
    // Whether the issue's managed fields, its title and body, read `title`
    // and `body`. Line endings and trailing newlines do not count: GitHub's
    // web editor saves a body with `\r\n`.
    pub fn reads(&self, title: &str, body: &str) -> bool {
        fn text(body: &str) -> String {
            body.replace("\r\n", "\n").trim_end_matches('\n').to_owned()
        }
        self.title == title && text(&self.body) == text(body)
    }
}

// One work item's issue, as Emery last wrote it or is about to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Binding {
    pub item: ItemId,
    pub phase: Phase,
    // What the issue says, as created or last updated.
    pub content: Content,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<Issue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_item: Option<String>,
    // The content an update of the published issue sends, saved before it
    // is sent and cleared once its outcome is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<Content>,
}

impl Binding {
    // Records `content` as applied, with no update in flight.
    pub fn apply(&mut self, content: Content) {
        self.content = content;
        self.update = None;
    }
}

// A lineage's publishing state as stored: the destination it is bound to
// by node id, the breakdown revision whose writes it last saved, and each
// item's binding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct State {
    version: u32,
    target: String,
    lineage: String,
    project: String,
    repository: String,
    revision: String,
    items: Vec<Binding>,
}

impl State {
    // The shape of a stored publishing state.
    const VERSION: u32 = 3;

    // The state stored under `key` for `target`'s `lineage`, if any, and
    // the version it was read at.
    //
    // # Errors
    //
    // A server error when storage fails, or the state is stored under
    // another version, does not decode, or names another lineage.
    async fn read(key: &str, target: &str, lineage: &str) -> Result<Option<(Self, String)>, Error> {
        let entry =
            keyvalue::default().await?.get_json_entry::<Value>(key).await.map_err(|error| {
                server_error!("reading the publishing state of `{target}`/`{lineage}`: {error}")
            })?;
        let Some((value, stored_at)) = entry else {
            return Ok(None);
        };

        // the version before the shape, so another version is named as such
        if value["version"] != Self::VERSION {
            return Err(server_error!(
                "the publishing state of `{target}`/`{lineage}` is stored under version {}; this \
                 reads {}",
                value["version"],
                Self::VERSION
            ));
        }
        let state: Self = serde_json::from_value(value).map_err(|error| {
            server_error!("decoding the publishing state of `{target}`/`{lineage}`: {error}")
        })?;
        if (state.target.as_str(), state.lineage.as_str()) != (target, lineage) {
            return Err(server_error!(
                "the publishing state of `{target}`/`{lineage}` names `{}`/`{}`",
                state.target,
                state.lineage
            ));
        }
        Ok(Some((state, stored_at)))
    }

    // Requires the state to bind the project and issue repository with node
    // ids `project` and `repository`.
    //
    // # Errors
    //
    // A `conflict` carrying `LINEAGE_MOVED` otherwise.
    fn require_destination(&self, project: &str, repository: &str) -> Result<(), Error> {
        if (self.project.as_str(), self.repository.as_str()) == (project, repository) {
            return Ok(());
        }
        Err(conflict!(
            "target `{}`, lineage `{}`, publishes to project `{}` and repository `{}` by node \
             id, not to project `{project}` and repository `{repository}`; {LINEAGE_MOVED}",
            self.target,
            self.lineage,
            self.project,
            self.repository
        ))
    }

    fn binding(&self, item: ItemId) -> Option<&Binding> {
        self.items.iter().find(|binding| binding.item == item)
    }

    // Replaces the binding of `binding`'s item, or adds it.
    fn bind(&mut self, binding: Binding) {
        match self.items.iter_mut().find(|known| known.item == binding.item) {
            Some(known) => *known = binding,
            None => self.items.push(binding),
        }
    }
}

// A lineage's publishing state as this run last read or saved it, the
// revision each of its saves records, and the precondition its next save
// holds to.
pub struct Journal {
    key: String,
    state: State,
    revision: String,
    when: Precondition,
}

// Requires `target`'s `lineage`, where it published before, to have
// published to the project and issue repository with node ids `project`
// and `repository`. A lineage that never published may go anywhere.
//
// # Errors
//
// - A `conflict` carrying `LINEAGE_MOVED` otherwise.
// - A server error when the state does not read.
pub async fn require_destination(
    target: &str, lineage: &str, project: &str, repository: &str,
) -> Result<(), Error> {
    match State::read(&key(target, lineage), target, lineage).await? {
        Some((state, _)) => state.require_destination(project, repository),
        None => Ok(()),
    }
}

impl Journal {
    // Opens the publishing state of `destination`'s lineage to publish
    // breakdown revision `revision`: the state stored, or a new one.
    //
    // # Errors
    //
    // - A `conflict` when the state binds another project or issue
    //   repository.
    // - A server error when storage fails, or the state is stored under
    //   another version, does not decode, or names another lineage.
    pub async fn open(destination: &ResolvedDestination, revision: &str) -> Result<Self, Error> {
        let (target, lineage) = (destination.target(), destination.lineage());
        let (project, repository) = (&destination.project().id, &destination.repository().id);
        let key = key(target, lineage);
        let Some((state, stored_at)) = State::read(&key, target, lineage).await? else {
            let state = State {
                version: State::VERSION,
                target: target.to_owned(),
                lineage: lineage.to_owned(),
                project: project.clone(),
                repository: repository.clone(),
                revision: revision.to_owned(),
                items: Vec::new(),
            };
            return Ok(Self {
                key,
                state,
                revision: revision.to_owned(),
                when: Precondition::Absent,
            });
        };

        state.require_destination(project, repository)?;
        Ok(Self {
            key,
            state,
            revision: revision.to_owned(),
            when: Precondition::Matches(stored_at),
        })
    }

    // What the lineage's stored state applied, once one is stored.
    pub fn applied(&self) -> Option<Applied> {
        (!self.is_new()).then(|| Applied {
            project: self.state.project.clone(),
            revision: self.state.revision.clone(),
            items: self.state.items.clone(),
        })
    }

    // Whether no publishing state is stored for the lineage yet.
    pub const fn is_new(&self) -> bool {
        matches!(self.when, Precondition::Absent)
    }

    pub fn binding(&self, item: ItemId) -> Option<&Binding> {
        self.state.binding(item)
    }

    pub fn bindings(&self) -> &[Binding] {
        &self.state.items
    }

    // Saves `binding` in place of its item's binding, or beside the others.
    //
    // # Errors
    //
    // As `save`.
    pub async fn bind(&mut self, binding: Binding) -> Result<(), Error> {
        let mut state = self.state.clone();
        state.bind(binding);
        self.save(state).await
    }

    // Saves the state without `item`'s binding.
    //
    // # Errors
    //
    // As `save`.
    pub async fn unbind(&mut self, item: ItemId) -> Result<(), Error> {
        let mut state = self.state.clone();
        state.items.retain(|binding| binding.item != item);
        self.save(state).await
    }

    // Saves `state`, as written by this run's revision, over the state as
    // this run last read or saved it.
    //
    // # Errors
    //
    // - A `conflict` when another writer changed the state since; nothing
    //   is saved.
    // - A server error when storage fails.
    async fn save(&mut self, mut state: State) -> Result<(), Error> {
        self.revision.clone_into(&mut state.revision);
        let written = keyvalue::default()
            .await?
            .set_json_if(&self.key, &state, None, self.when.clone())
            .await
            .map_err(|error| {
                server_error!("saving the publishing state `{}`: {error}", self.key)
            })?;
        let stored_at = written.map_err(|_conflict| {
            conflict!(
                "the publishing state `{}` changed while this run published; another run is \
                 publishing the same lineage, and only one may",
                self.key
            )
        })?;
        self.state = state;
        self.when = Precondition::Matches(stored_at);
        Ok(())
    }
}
