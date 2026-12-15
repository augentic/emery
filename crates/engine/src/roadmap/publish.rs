//! Publishes a saved breakdown revision to the target roadmap's project: new issues for new items, and in-place updates of the issues that survive.
//!
//! Each item that stands as work has one issue, created once and put on
//! the project. Its title is the item's title; its body states the outcome,
//! the **Done when** conditions, the **Emery references**, and a hidden
//! marker naming the project, target, and item.
//!
//! An issue whose title or body the revision changes is updated in place,
//! and only those two fields, once it stands as Emery last applied it:
//! same title, same body, a card on the project and not archived. The
//! preflight reads every issue to update before any write, and each is
//! read again just before its update. An issue standing
//! otherwise stops the run with `issue-conflict`. Flagged and dropped
//! items' issues are neither read nor written, and neither is an issue a
//! reused record id separates from the work now published under that id.
//!
//! Before each write, the [`Journal`] saves what is about to happen. A run
//! that stopped resumes from what it saved:
//!
//! - An issue whose create may have landed is found again only when exactly
//!   one issue in the repository carries its marker. Anything else stops the
//!   run with `publish-uncertain`; a create is never sent twice.
//! - An issue whose card may be missing reads the project first, and is put
//!   on it only when no card stands. An archived card stops the run.
//! - An issue whose update may have landed is read: showing the update, it
//!   is applied; showing what Emery applied before, the update is sent
//!   again; showing anything else, the run stops with `issue-conflict`.
//!
//! A roadmap this workspace holds no state for is checked for issues already
//! carrying its markers before anything is written (`projection-missing`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use omnia_sdk::{Error, ErrorKind, server_error};
use serde::Serialize;
use sha2::{Digest as _, Sha256};

use super::breakdown::{Breakdown, Effect, Item};
use super::destination::{CreateFailure, ResolvedDestination};
use super::projection::{Binding, Content, Journal, Phase};
use super::saved::{Head, Stored};
use super::trace::{Action, Holder, Trace, Tracer};
use super::{LINEAGE, Pinned};
use crate::github::{Found, Issue, Observed, Repository};
use crate::pair::Summary;
use crate::revision::ItemId;

// The code of a stop whose outcome on GitHub is not known.
const UNCERTAIN: &str = "publish-uncertain";

// The code of a first publication over a roadmap that may be published
// already.
const MISSING: &str = "projection-missing";

// The code of a stop over an issue that does not stand as Emery last
// applied it.
const CONFLICT: &str = "issue-conflict";

// How the operator settles an issue conflict, since Emery overwrites no edit.
const RECONCILE: &str = "Emery never overwrites an edit made on GitHub or restores a card. \
                         Put the title, body, and card back as Emery last applied them, or \
                         refine the breakdown so the item is flagged and its issue left as it \
                         is, then publish again";

/// The outcome of a publication: each item's issue and card, where they stand.
///
/// Serialises as the `revision` published, the `project` board's address,
/// the issue `repository`, `public-issues` when that repository is public
/// whatever the board's visibility, one entry per item that stands as work
/// in `items`, the `flagged` items left unpublished, the issues left as
/// they are because a reused record id names other work now in
/// `separated`, and the `uncovered` changes no item names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Published {
    revision: String,
    project: String,
    repository: String,
    public_issues: bool,
    items: Vec<Publication>,
    flagged: Vec<ItemId>,
    separated: Vec<Separation>,
    uncovered: Summary,
}

impl Published {
    /// Returns the id of the breakdown revision published.
    #[must_use]
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// Returns the address of the project board the issues are on.
    #[must_use]
    pub fn project(&self) -> &str {
        &self.project
    }

    /// Returns the issue repository, as `owner/name`.
    #[must_use]
    pub fn repository(&self) -> &str {
        &self.repository
    }

    /// Returns whether anyone can read the issues, since their repository is public.
    #[must_use]
    pub const fn public_issues(&self) -> bool {
        self.public_issues
    }

    /// Returns each item's publication, in the breakdown's order.
    #[must_use]
    pub fn items(&self) -> &[Publication] {
        &self.items
    }

    /// Returns the flagged items, whose issues are left as they are.
    #[must_use]
    pub fn flagged(&self) -> &[ItemId] {
        &self.flagged
    }

    /// Returns each issue left as it is because a reused record id names other work, beside the items that publish that work.
    #[must_use]
    pub fn separated(&self) -> &[Separation] {
        &self.separated
    }

    /// Returns the changes of the proposal that no item names.
    #[must_use]
    pub const fn uncovered(&self) -> &Summary {
        &self.uncovered
    }
}

/// An issue Emery leaves as it is because a record id it was published with now names other work, beside the items that publish that work.
///
/// Serialises as the reused `record` id, the `original` item with its
/// issue, and the `new` items that name the record now, each with its
/// issue where known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Separation {
    record: String,
    original: Holder,
    #[serde(rename = "new")]
    new_work: Vec<Holder>,
}

impl Separation {
    /// Returns the reused record id.
    #[must_use]
    pub fn record(&self) -> &str {
        &self.record
    }

    /// Returns the item whose issue is left as it is, with that issue.
    #[must_use]
    pub const fn original(&self) -> &Holder {
        &self.original
    }

    /// Returns the items that name the record now, each with its issue where known.
    #[must_use]
    pub fn new_work(&self) -> &[Holder] {
        &self.new_work
    }
}

/// One item's issue and project card, as far as its publication got.
///
/// Serialises as the item's `id` and `title`, its `progress`, and the
/// `issue` (`id`, `url`) and `project-item` where known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Publication {
    id: ItemId,
    title: String,
    progress: Progress,
    #[serde(skip_serializing_if = "Option::is_none")]
    issue: Option<Issue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_item: Option<String>,
}

impl Publication {
    /// Returns how far the item's publication got.
    #[must_use]
    pub const fn progress(&self) -> Progress {
        self.progress
    }

    /// Returns the item's issue, once its identity is known.
    #[must_use]
    pub const fn issue(&self) -> Option<&Issue> {
        self.issue.as_ref()
    }
}

/// How far one item's publication got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Progress {
    /// The issue exists, its card is on the project, and it reads as the revision renders it.
    Published,
    /// The issue may have been created; its identity is not known yet.
    PendingCreate,
    /// The issue exists; its card may not be on the project yet.
    PendingMembership,
    /// An update of the issue's title and body may have landed; publishing again reads the issue to settle it.
    PendingUpdate,
    /// Nothing the revision needs was written for the item: its issue is not created, or not updated.
    Unattempted,
}

// The hidden line that identifies an item's issue, and the two words
// GitHub search finds it by: one hex digest for the target's roadmap and
// one for the item, each scoped to the project too.
struct Marker {
    roadmap_word: String,
    item_word: String,
}

impl Marker {
    const VERSION: u32 = 1;

    fn new(project: &str, target: &str, item: ItemId) -> Self {
        Self {
            roadmap_word: Self::roadmap_word(project, target),
            item_word: digest("item", &[project, target, LINEAGE, &item.to_string()]),
        }
    }

    // The word every marker of the target's roadmap carries. The digest's
    // kind and the marker text still say `lineage`, as published issues do.
    fn roadmap_word(project: &str, target: &str) -> String {
        digest("lineage", &[project, target, LINEAGE])
    }

    // The start every marker carrying `roadmap_word` shares.
    fn roadmap_prefix(roadmap_word: &str) -> String {
        format!("<!-- emery-roadmap v{} lineage {roadmap_word} ", Self::VERSION)
    }

    fn line(&self) -> String {
        format!("{}item {} -->", Self::roadmap_prefix(&self.roadmap_word), self.item_word)
    }
}

// A digest over `parts`, scoped to `kind`.
fn digest(kind: &str, parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("emery roadmap {kind}\n").as_bytes());
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update(b"\n");
    }
    hex::encode(hasher.finalize())
}

// The body `item`'s issue publishes with on the project with node id
// `project`: the outcome, the conditions, the records it names, and its
// marker.
pub fn render(item: &Item, project: &str, target: &str) -> String {
    let marker = Marker::new(project, target, item.id());
    let conditions: Vec<String> =
        item.done_when().iter().map(|condition| format!("- {condition}")).collect();
    let references: Vec<String> = item
        .records()
        .iter()
        .map(|reference| {
            let verb = match reference.effect() {
                Effect::Add => "Adds",
                Effect::Change => "Changes",
                Effect::Retire => "Withdraws",
                Effect::Keep => "Preserves",
            };
            format!("- {verb} `{}`", reference.id())
        })
        .collect();
    format!(
        "{outcome}\n\n## Done when\n\n{conditions}\n\n## Emery references\n\n{references}\n\nWork \
         item `{id}` for Emery target `{target}`.\n\n{marker}\n",
        outcome = item.outcome(),
        conditions = conditions.join("\n"),
        references = references.join("\n"),
        id = item.id(),
        marker = marker.line(),
    )
}

// Which content a read found an issue standing on: what Emery last
// applied to it, or the update a stopped run sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Matched {
    Applied,
    Update,
}

// Why an issue to update does not stand as Emery last left it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Drift {
    // It is no longer in the pinned repository, named here.
    Moved(String),
    // GitHub no longer finds it.
    Gone,
    // It has no card on the project.
    Unlisted,
    Archived,
    // Its title, body, or both read otherwise than what Emery applied,
    // and than the update in flight where there is one.
    Edited { title: bool, body: bool, in_flight: bool },
    // It shows an earlier update a stopped run sent, not what Emery
    // applied since.
    Reverted,
}

impl Display for Drift {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Moved(repository) => write!(f, "it is no longer in repository `{repository}`"),
            Self::Gone => f.write_str("GitHub no longer finds it"),
            Self::Unlisted => f.write_str("its card is no longer on the project"),
            Self::Archived => f.write_str("its card on the project is archived"),
            Self::Edited {
                title,
                body,
                in_flight,
            } => {
                let fields = match (title, body) {
                    (true, true) => "title and body",
                    (true, false) => "title",
                    _ => "body",
                };
                if *in_flight {
                    write!(
                        f,
                        "its {fields} matches neither what Emery last applied nor the update it \
                         sent"
                    )
                } else {
                    write!(f, "its {fields} changed since Emery last applied it")
                }
            }
            Self::Reverted => f.write_str("it shows an earlier update Emery sent instead"),
        }
    }
}

// One run of a publication: the trace of the revision it publishes, which
// holds the pin, the revision, and the records an item may name; the
// destination it writes to; and the state it saves as it goes.
pub struct Publisher {
    tracer: Tracer,
    destination: ResolvedDestination,
    journal: Journal,
}

impl Publisher {
    // # Errors
    //
    // As `Journal::open` and `Tracer::new`.
    pub async fn open(
        pinned: Pinned, revision: Stored, destination: ResolvedDestination,
    ) -> Result<Self, Error> {
        let journal = Journal::open(&destination, &revision.id).await?;
        let tracer = Tracer::new(pinned, revision, journal.applied())?;
        Ok(Self {
            tracer,
            destination,
            journal,
        })
    }

    // Publishes every item that stands as work, in the breakdown's order,
    // once every issue to update stands as Emery last left it, then resumes
    // the creates and adds a stopped run left pending for items that no
    // longer stand. An item whose issue is separated is skipped, so a
    // revision saved before it was separated never writes to it. A stop
    // names how far each item got.
    pub async fn run(mut self) -> Result<Published, Error> {
        if self.journal.is_new() {
            self.require_unclaimed().await?;
        }
        let trace = self.tracer.trace();
        let plan = self.preflight(&trace).await?;

        let separated: BTreeSet<ItemId> = trace.separated().collect();
        let items: Vec<Item> = self.standing().cloned().collect();
        for item in items.iter().filter(|item| !separated.contains(&item.id())) {
            let step = match plan.get(&item.id()) {
                Some(&matched) => self.update(item, matched).await,
                None => self.publish_item(item).await,
            };
            if let Err(error) = step {
                return Err(self.stopped(&error, item.id()));
            }
        }

        // pending writes of items flagged or dropped since
        let standing: Vec<ItemId> = items.iter().map(Item::id).collect();
        let stranded: Vec<ItemId> = self
            .journal
            .bindings()
            .iter()
            .filter(|binding| {
                binding.phase != Phase::Published && !standing.contains(&binding.item)
            })
            .map(|binding| binding.item)
            .collect();
        for item in stranded {
            if let Err(error) = self.resume(item).await {
                return Err(self.stopped(&error, item));
            }
        }
        Ok(self.report())
    }

    fn revision(&self) -> &str {
        &self.tracer.revision().id
    }

    const fn breakdown(&self) -> &Breakdown {
        &self.tracer.revision().breakdown
    }

    // The revision's items that stand as work.
    fn standing(&self) -> impl Iterator<Item = &Item> {
        self.breakdown().items().iter().filter(|item| !item.is_flagged())
    }

    // Requires no issue of the repository to carry a marker of the target's
    // roadmap already, since this workspace holds no state for it.
    async fn require_unclaimed(&self) -> Result<(), Error> {
        let word = Marker::roadmap_word(&self.destination.project().id, self.destination.target());
        let prefix = Marker::roadmap_prefix(&word);
        let matches = self.destination.find_issues(&word).await?;
        let claimed: Vec<&str> = matches
            .issues
            .iter()
            .filter(|found| self.holds_marker(found, &prefix))
            .map(|found| found.issue.url.as_str())
            .collect();
        match (claimed.is_empty(), matches.complete) {
            (true, true) => Ok(()),
            (true, false) => Err(self.projection_missing(
                "more issues match its marker than one search reads, so it cannot be shown \
                 unpublished",
            )),
            (false, _) => Err(self.projection_missing(&format!(
                "issues {} already carry its markers",
                claimed.join(", ")
            ))),
        }
    }

    // Reads every issue the run would update, or whose update a stopped run
    // sent, and requires each to stand on what Emery last applied or on
    // that update. Any other stops the run before its first write, naming
    // every such issue. Unchanged and report-only issues are not read.
    async fn preflight(&self, trace: &Trace) -> Result<BTreeMap<ItemId, Matched>, Error> {
        let mut plan = BTreeMap::new();
        let mut conflicts = Vec::new();
        for traced in trace.issues() {
            let Some(binding) = self.journal.binding(traced.item()) else {
                continue;
            };
            let (Some(issue), Phase::Published) = (&binding.issue, binding.phase) else {
                continue;
            };
            let read = match traced.action() {
                Action::Update => true,
                Action::Unchanged => binding.update.is_some(),
                Action::Separated | Action::ReportOnly | Action::Pending => false,
            };
            if !read {
                continue;
            }
            let observed = self.observe(issue).await?;
            match observed.ok_or(Drift::Gone).and_then(|observed| self.matched(binding, &observed))
            {
                Ok(matched) => {
                    plan.insert(binding.item, matched);
                }
                Err(drift) => {
                    conflicts.push(format!("{}: {drift}", described(binding.item, Some(issue))));
                }
            }
        }
        if conflicts.is_empty() {
            return Ok(plan);
        }
        Err(Error::conflict(
            CONFLICT,
            format!("{}, so Emery wrote nothing. {RECONCILE}", conflicts.join("; ")),
        ))
    }

    // Which content `observed`, `binding`'s issue, stands on, or why it
    // stands on neither.
    fn matched(&self, binding: &Binding, observed: &Observed) -> Result<Matched, Drift> {
        Self::require_in_place(observed, self.destination.repository())?;
        let (title, body) = (observed.title.as_str(), observed.body.as_str());
        if binding.content.reads(title, body) {
            return Ok(Matched::Applied);
        }
        if binding.update.as_ref().is_some_and(|update| update.reads(title, body)) {
            return Ok(Matched::Update);
        }
        Err(Drift::Edited {
            title: binding.content.title != title,
            body: !binding.content.reads(&binding.content.title, body),
            in_flight: binding.update.is_some(),
        })
    }

    // Requires `observed` to stand where Emery put it: in the pinned
    // repository, with a card on the project, not archived. A card the
    // operator added again in place of Emery's stands too.
    fn require_in_place(observed: &Observed, repository: &Repository) -> Result<(), Drift> {
        if observed.repository_id != repository.id {
            return Err(Drift::Moved(repository.name.clone()));
        }
        match &observed.card {
            None => Err(Drift::Unlisted),
            Some(card) if card.archived => Err(Drift::Archived),
            Some(_) => Ok(()),
        }
    }

    // The issue `issue` as it stands now, or `None` once GitHub no longer
    // finds it.
    async fn observe(&self, issue: &Issue) -> Result<Option<Observed>, Error> {
        match self.destination.read_issue(&issue.id).await {
            Ok(observed) => Ok(Some(observed)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    // Takes `item` from the phase its binding saved to published. A
    // published item no update is planned for keeps its issue as it reads,
    // and records the revision's proposal and records as applied.
    async fn publish_item(&mut self, item: &Item) -> Result<(), Error> {
        match self.journal.binding(item.id()).map(|binding| binding.phase) {
            Some(Phase::Published) => self.refresh(item).await,
            None => {
                self.recheck().await?;
                self.create(item).await?;
                self.add(item.id()).await
            }
            Some(_) => self.resume(item.id()).await,
        }
    }

    // Resumes the create or add a stopped run left pending for `item`.
    async fn resume(&mut self, item: ItemId) -> Result<(), Error> {
        self.recheck().await?;
        if self.binding(item)?.phase == Phase::PendingCreate {
            self.recover(item).await?;
        }
        self.resume_add(item).await
    }

    // Saves the revision's content as applied to `item`'s issue, which
    // already reads as the revision renders it, with no GitHub write.
    async fn refresh(&mut self, item: &Item) -> Result<(), Error> {
        let mut binding = self.binding(item.id())?;
        let desired = self.content(item)?;
        if binding.update.is_some()
            || binding.content == desired
            || !binding.content.reads(&desired.title, &desired.body)
        {
            return Ok(());
        }
        binding.apply(desired);
        self.journal.bind(binding).await
    }

    // Updates the title and body of `item`'s issue, which the preflight
    // found standing on `matched`, to what the revision renders. The issue
    // is read again just before the update is sent, and must still stand
    // on what Emery applied.
    async fn update(&mut self, item: &Item, matched: Matched) -> Result<(), Error> {
        let mut binding = self.binding(item.id())?;
        let issue = self.issue(item.id())?;

        // an update a stopped run sent, and the issue shows, is applied
        if matched == Matched::Update
            && let Some(landed) = binding.update.take()
        {
            binding.apply(landed);
            self.journal.bind(binding.clone()).await?;
        }
        let desired = self.content(item)?;
        if binding.content.reads(&desired.title, &desired.body) {
            if binding.update.is_some() || binding.content != desired {
                binding.apply(desired);
                self.journal.bind(binding).await?;
            }
            return Ok(());
        }

        // the checks and the read, then the intent, then the write
        self.recheck().await?;
        let prepared = self
            .destination
            .prepare_update(issue.id.clone(), desired.title.clone(), desired.body.clone())
            .await?;
        let observed = self.observe(&issue).await?;
        let drift = match observed.as_ref().map(|observed| self.matched(&binding, observed)) {
            Some(Ok(Matched::Applied)) => None,
            Some(Ok(Matched::Update)) => Some(Drift::Reverted),
            Some(Err(drift)) => Some(drift),
            None => Some(Drift::Gone),
        };
        if let Some(drift) = drift {
            return Err(Error::conflict(
                CONFLICT,
                format!(
                    "{}: {drift} just before Emery updated it, so Emery stopped. {RECONCILE}",
                    described(item.id(), Some(&issue))
                ),
            ));
        }

        // a card the operator added again is the issue's card from now on
        if let Some(Observed { card: Some(card), .. }) = observed {
            binding.project_item = Some(card.id);
        }
        binding.update = Some(desired.clone());
        self.journal.bind(binding.clone()).await?;

        prepared.send().await?;
        tracing::info!(item = %item.id(), url = %issue.url, "issue updated");
        binding.apply(desired);
        self.journal.bind(binding).await
    }

    // Requires the pinned proposal to stay staged and the revision to stay
    // the roadmap's head.
    async fn recheck(&self) -> Result<(), Error> {
        self.tracer.pin().recheck().await?;
        Head::read(self.destination.target()).await?.require(self.revision())?;
        Ok(())
    }

    // What `item`'s issue says under the revision, with the proposal and
    // the records it is rendered from.
    fn content(&self, item: &Item) -> Result<Content, Error> {
        let records = item
            .records()
            .iter()
            .map(|reference| {
                let id = reference.id();
                let stamp = self.tracer.stamps().record(id).cloned().ok_or_else(|| {
                    server_error!(
                        "item `{}` names record `{id}`, which the proposal lacks",
                        item.id()
                    )
                })?;
                Ok((id.to_owned(), stamp))
            })
            .collect::<Result<_, Error>>()?;
        Ok(Content {
            proposal: self.tracer.pin().proposal().to_owned(),
            title: item.title().to_owned(),
            body: render(item, &self.destination.project().id, self.destination.target()),
            records,
        })
    }

    async fn create(&mut self, item: &Item) -> Result<(), Error> {
        let mut binding = Binding {
            item: item.id(),
            phase: Phase::PendingCreate,
            content: self.content(item)?,
            issue: None,
            project_item: None,
            update: None,
        };
        // a check that fails before the intent is saved leaves nothing pending
        let content = &binding.content;
        let prepared =
            self.destination.prepare_issue(content.title.clone(), content.body.clone()).await?;
        self.journal.bind(binding.clone()).await?;

        match prepared.send().await {
            Ok(issue) => {
                tracing::info!(item = %item.id(), url = %issue.url, "issue created");
                binding.phase = Phase::PendingMembership;
                binding.issue = Some(issue);
                self.journal.bind(binding).await
            }
            Err(CreateFailure::Refused(error)) => {
                if let Err(unsaved) = self.journal.unbind(item.id()).await {
                    tracing::warn!(item = %item.id(), %unsaved, "a refused create stays pending");
                }
                Err(error)
            }
            Err(CreateFailure::Unknown(error)) => Err(error),
        }
    }

    // Finds the issue of a create whose answer was lost by its marker, and
    // binds it; anything short of one exact match stops.
    async fn recover(&mut self, item: ItemId) -> Result<(), Error> {
        let marker = self.marker(item);
        let line = marker.line();
        let matches = self.destination.find_issues(&marker.item_word).await.map_err(|error| {
            self.uncertain(item, &format!("searching for it failed: {}", error.description()))
        })?;
        let mut exact: Vec<Issue> = matches
            .issues
            .into_iter()
            .filter(|found| self.holds_marker(found, &line))
            .map(|found| found.issue)
            .collect();
        let issue = match (exact.len(), matches.complete) {
            (1, true) => exact.remove(0),
            (0, true) => {
                return Err(self.uncertain(item, "no issue carries its marker yet"));
            }
            (count @ 0..=1, false) => {
                return Err(self.uncertain(
                    item,
                    &format!(
                        "the search matched more issues than it could read, {count} of them \
                         carrying its marker"
                    ),
                ));
            }
            (count, _) => {
                let urls: Vec<&str> = exact.iter().map(|issue| issue.url.as_str()).collect();
                return Err(self.uncertain(
                    item,
                    &format!("{count} issues carry its marker: {}", urls.join(", ")),
                ));
            }
        };
        tracing::info!(%item, url = %issue.url, "issue recovered");
        let mut binding = self.binding(item)?;
        binding.phase = Phase::PendingMembership;
        binding.issue = Some(issue);
        self.journal.bind(binding).await
    }

    // Puts the issue of `item`, just created, on the project.
    async fn add(&mut self, item: ItemId) -> Result<(), Error> {
        let issue = self.issue(item)?;
        let project_item = self.destination.ensure_membership(&issue.id).await?;
        self.mark_published(item, project_item).await
    }

    // Puts the issue of `item` on the project unless a card stands for it
    // already; an archived card stops.
    async fn resume_add(&mut self, item: ItemId) -> Result<(), Error> {
        let issue = self.issue(item)?;
        match self.destination.project_item(&issue.id).await? {
            None => self.add(item).await,
            Some(card) if card.archived => Err(self.uncertain(
                item,
                &format!(
                    "issue {} has an archived card on the project, which Emery does not restore",
                    issue.url
                ),
            )),
            Some(card) => self.mark_published(item, card.id).await,
        }
    }

    // Saves `item` as published, its card `project_item`.
    async fn mark_published(&mut self, item: ItemId, project_item: String) -> Result<(), Error> {
        let mut binding = self.binding(item)?;
        binding.phase = Phase::Published;
        binding.project_item = Some(project_item);
        self.journal.bind(binding).await
    }

    // Whether `found` is an issue of the pinned repository whose body holds
    // `marker`.
    fn holds_marker(&self, found: &Found, marker: &str) -> bool {
        found.repository_id == self.destination.repository().id && found.body.contains(marker)
    }

    fn marker(&self, item: ItemId) -> Marker {
        let destination = &self.destination;
        Marker::new(&destination.project().id, destination.target(), item)
    }

    fn binding(&self, item: ItemId) -> Result<Binding, Error> {
        self.journal
            .binding(item)
            .cloned()
            .ok_or_else(|| server_error!("item `{item}` has no publishing state saved"))
    }

    fn issue(&self, item: ItemId) -> Result<Issue, Error> {
        self.binding(item)?.issue.ok_or_else(|| server_error!("item `{item}` has no issue saved"))
    }

    // The refusal of a first publication: the roadmap may already be
    // published, for the reason `why`.
    fn projection_missing(&self, why: &str) -> Error {
        let target = self.destination.target();
        Error::conflict(
            MISSING,
            format!(
                "this workspace holds no publishing state for target `{target}`, but {why}, so \
                 Emery writes nothing: publish from the workspace that holds that state, or \
                 restore its saved state here"
            ),
        )
    }

    fn uncertain(&self, item: ItemId, why: &str) -> Error {
        Error::conflict(
            UNCERTAIN,
            format!(
                "the issue of item `{item}` may have been created in repository `{}`, but {why}; \
                 Emery never creates it again without knowing. Check the repository, closed \
                 issues included, and publish the same revision again once the issue can be \
                 found",
                self.destination.repository().name
            ),
        )
    }

    // `error`, with how far each item got once publication stopped at `at`.
    fn stopped(&self, error: &Error, at: ItemId) -> Error {
        let items: Vec<String> = self.report().items.iter().map(Publication::to_string).collect();
        Error::new(
            error.kind(),
            error.code(),
            format!(
                "{}. Publishing stopped at item `{at}`: {}",
                error.description().trim_end_matches('.'),
                items.join("; ")
            ),
        )
    }

    fn report(&self) -> Published {
        let target = self.destination.target();
        let project = &self.destination.project().id;
        let (flagged, standing): (Vec<&Item>, Vec<&Item>) =
            self.breakdown().items().iter().partition(|item| item.is_flagged());
        let items = standing
            .into_iter()
            .map(|item| {
                let binding = self.journal.binding(item.id());
                let progress =
                    binding.map_or(Progress::Unattempted, |binding| match binding.phase {
                        Phase::PendingCreate => Progress::PendingCreate,
                        Phase::PendingMembership => Progress::PendingMembership,
                        Phase::Published if binding.update.is_some() => Progress::PendingUpdate,
                        Phase::Published
                            if binding
                                .content
                                .reads(item.title(), &render(item, project, target)) =>
                        {
                            Progress::Published
                        }
                        Phase::Published => Progress::Unattempted,
                    });
                Publication {
                    id: item.id(),
                    title: item.title().to_owned(),
                    progress,
                    issue: binding.and_then(|binding| binding.issue.clone()),
                    project_item: binding.and_then(|binding| binding.project_item.clone()),
                }
            })
            .collect();
        Published {
            revision: self.revision().to_owned(),
            project: self.destination.project().url.clone(),
            repository: self.destination.repository().name.clone(),
            public_issues: self.destination.public_issues(),
            items,
            flagged: flagged.into_iter().map(Item::id).collect(),
            separated: self.separations(),
            uncovered: self.breakdown().coverage().uncovered().clone(),
        }
    }

    // Each separated issue with a known address, by reused record, beside
    // the standing items that name the record now, as published so far.
    fn separations(&self) -> Vec<Separation> {
        let holder = |item: ItemId| {
            Holder::new(item, self.journal.binding(item).and_then(|binding| binding.issue.clone()))
        };
        self.journal
            .bindings()
            .iter()
            .filter(|binding| binding.issue.is_some())
            .flat_map(|binding| {
                binding.replaced(self.tracer.stamps()).map(move |record| Separation {
                    record: record.to_owned(),
                    original: holder(binding.item),
                    new_work: self
                        .standing()
                        .filter(|item| item.id() != binding.item && item.names(record))
                        .map(|item| holder(item.id()))
                        .collect(),
                })
            })
            .collect()
    }
}

// `item `ITEM-001` (https://…)`, the address where known.
pub fn described(item: ItemId, issue: Option<&Issue>) -> impl Display {
    fmt::from_fn(move |f| {
        write!(f, "item `{item}`")?;
        if let Some(issue) = issue {
            write!(f, " ({})", issue.url)?;
        }
        Ok(())
    })
}

// `ITEM-001 published (https://…)`, the address where known.
impl Display for Publication {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "`{}` {}", self.id, self.progress)?;
        if let Some(issue) = &self.issue {
            write!(f, " ({})", issue.url)?;
        }
        Ok(())
    }
}
