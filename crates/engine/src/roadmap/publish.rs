//! Publishes a saved breakdown revision as new GitHub issues on the lineage's project, resuming safely after an interruption.
//!
//! Each item that stands as work becomes one issue, created once and put on
//! the project. Its title is the item's title; its body states the outcome,
//! the **Done when** conditions, the **Emery references**, and a hidden
//! marker naming the project, target, lineage, and item.
//!
//! Before each write, the [`Journal`] saves what is about to happen. A run
//! that stopped resumes from what it saved:
//!
//! - An issue whose create may have landed is found again only when exactly
//!   one issue in the repository carries its marker. Anything else stops the
//!   run with `publish-uncertain`; a create is never sent twice.
//! - An issue whose card may be missing reads the project first, and is put
//!   on it only when no card stands. An archived card stops the run.
//!
//! A lineage this workspace holds no state for is checked for issues already
//! carrying its markers before anything is written (`projection-missing`).

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use omnia_sdk::{Error, server_error};
use serde::Serialize;
use sha2::{Digest as _, Sha256};

use super::breakdown::{Breakdown, Effect, Item, Ledger, RecordStamp};
use super::destination::{Authorized, CreateFailure};
use super::projection::{Binding, Journal, Phase};
use super::saved::Head;
use super::{Pin, Pinned};
use crate::github::{Found, Issue};
use crate::pair::Summary;
use crate::revision::ItemId;

// The code of a stop whose outcome on GitHub is not known.
const UNCERTAIN: &str = "publish-uncertain";

// The code of a first publication over a lineage that may be published
// already.
const MISSING: &str = "projection-missing";

/// The outcome of a publication: each item's issue and card, where they stand.
///
/// Serialises as the `revision` published, the `project` board's address,
/// the issue `repository`, one entry per item that stands as work in
/// `items`, the `flagged` items left unpublished, and the `uncovered`
/// changes no item names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct Published {
    revision: String,
    project: String,
    repository: String,
    items: Vec<Publication>,
    flagged: Vec<ItemId>,
    uncovered: Summary,
}

impl Published {
    /// Returns each item's publication, in the breakdown's order.
    #[must_use]
    pub fn items(&self) -> &[Publication] {
        &self.items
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
    /// The issue exists and its card is on the project.
    Published,
    /// The issue may have been created; its identity is not known yet.
    PendingCreate,
    /// The issue exists; its card may not be on the project yet.
    PendingMembership,
    /// Nothing of the item was written.
    Unattempted,
}

impl From<Phase> for Progress {
    fn from(phase: Phase) -> Self {
        match phase {
            Phase::PendingCreate => Self::PendingCreate,
            Phase::PendingMembership => Self::PendingMembership,
            Phase::Published => Self::Published,
        }
    }
}

// The hidden line that identifies an item's issue, and the two words
// GitHub search finds it by: one hex digest for the lineage and one for
// the item, each scoped to the project and target too, since a lineage's
// name is unique only within its target.
struct Marker {
    lineage_word: String,
    item_word: String,
}

impl Marker {
    const VERSION: u32 = 1;

    fn new(project: &str, target: &str, lineage: &str, item: ItemId) -> Self {
        Self {
            lineage_word: Self::lineage_word(project, target, lineage),
            item_word: digest("item", &[project, target, lineage, &item.to_string()]),
        }
    }

    // The word every marker of the lineage carries.
    fn lineage_word(project: &str, target: &str, lineage: &str) -> String {
        digest("lineage", &[project, target, lineage])
    }

    // The start every marker carrying `lineage_word` shares.
    fn lineage_prefix(lineage_word: &str) -> String {
        format!("<!-- emery-roadmap v{} lineage {lineage_word} ", Self::VERSION)
    }

    fn line(&self) -> String {
        format!("{}item {} -->", Self::lineage_prefix(&self.lineage_word), self.item_word)
    }
}

// A digest over `parts`, scoped to `kind`.
pub fn digest(kind: &str, parts: &[&str]) -> String {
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
pub fn render(item: &Item, project: &str, target: &str, lineage: &str) -> String {
    let marker = Marker::new(project, target, lineage, item.id());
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
         item `{id}` of roadmap `{lineage}` for Emery target `{target}`.\n\n{marker}\n",
        outcome = item.outcome(),
        conditions = conditions.join("\n"),
        references = references.join("\n"),
        id = item.id(),
        marker = marker.line(),
    )
}

// One run of a publication: the pin and revision it is held to, the
// breakdown it publishes, and the state it saves as it goes.
pub struct Publisher {
    pin: Pin,
    revision: String,
    breakdown: Breakdown,
    // every record an item may name, by id
    records: BTreeMap<String, RecordStamp>,
    authorized: Authorized,
    journal: Journal,
}

impl Publisher {
    // # Errors
    //
    // As `Journal::open`, and a server error when a record does not
    // serialise.
    pub async fn open(
        pinned: Pinned, revision: &str, breakdown: Breakdown, authorized: Authorized,
    ) -> Result<Self, Error> {
        let records = Ledger::of(&pinned).records()?;
        let journal = Journal::open(&authorized, revision).await?;
        Ok(Self {
            pin: pinned.into_pin(),
            revision: revision.to_owned(),
            breakdown,
            records,
            authorized,
            journal,
        })
    }

    // Publishes every item that stands as work, in the breakdown's order.
    // A stop names how far each item got.
    pub async fn run(mut self) -> Result<Published, Error> {
        if self.journal.is_new() {
            self.require_unclaimed().await?;
        }
        let items: Vec<Item> =
            self.breakdown.items().iter().filter(|item| !item.is_flagged()).cloned().collect();
        for item in &items {
            if let Err(error) = self.publish_item(item).await {
                return Err(self.stopped(&error, item.id()));
            }
        }
        Ok(self.report())
    }

    // Requires no issue of the repository to carry a marker of the lineage
    // already, since this workspace holds no state for it.
    async fn require_unclaimed(&self) -> Result<(), Error> {
        let (target, lineage) = (self.authorized.target(), self.authorized.lineage());
        let word = Marker::lineage_word(&self.authorized.project().id, target, lineage);
        let prefix = Marker::lineage_prefix(&word);
        let matches = self.authorized.find_issues(&word).await?;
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

    // Takes `item` from the phase its binding saved to published.
    async fn publish_item(&mut self, item: &Item) -> Result<(), Error> {
        match self.journal.binding(item.id()).map(|binding| binding.phase) {
            Some(Phase::Published) => Ok(()),
            None => {
                self.recheck().await?;
                self.create(item).await?;
                self.add(item.id()).await
            }
            Some(Phase::PendingCreate) => {
                self.recheck().await?;
                self.recover(item.id()).await?;
                self.resume_add(item.id()).await
            }
            Some(Phase::PendingMembership) => {
                self.recheck().await?;
                self.resume_add(item.id()).await
            }
        }
    }

    // Requires the pinned proposal to stay staged and the revision to stay
    // the lineage's head.
    async fn recheck(&self) -> Result<(), Error> {
        self.pin.recheck().await?;
        let (target, lineage) = (self.authorized.target(), self.authorized.lineage());
        Head::read(target, lineage).await?.require(&self.revision)?;
        Ok(())
    }

    async fn create(&mut self, item: &Item) -> Result<(), Error> {
        let title = item.title().to_owned();
        let (target, lineage) = (self.authorized.target(), self.authorized.lineage());
        let body = render(item, &self.authorized.project().id, target, lineage);
        let records = item
            .records()
            .iter()
            .map(|reference| {
                let id = reference.id();
                let stamp = self.records.get(id).cloned().ok_or_else(|| {
                    server_error!(
                        "item `{}` names record `{id}`, which the proposal lacks",
                        item.id()
                    )
                })?;
                Ok((id.to_owned(), stamp))
            })
            .collect::<Result<_, Error>>()?;
        let mut binding = Binding {
            item: item.id(),
            phase: Phase::PendingCreate,
            proposal: self.pin.proposal().to_owned(),
            title,
            body,
            records,
            issue: None,
            project_item: None,
        };
        // a check that fails before the intent is saved leaves nothing pending
        let prepared =
            self.authorized.prepare_issue(binding.title.clone(), binding.body.clone()).await?;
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
        let matches = self.authorized.find_issues(&marker.item_word).await.map_err(|error| {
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
        let project_item = self.authorized.ensure_membership(&issue.id).await?;
        self.mark_published(item, project_item).await
    }

    // Puts the issue of `item` on the project unless a card stands for it
    // already; an archived card stops.
    async fn resume_add(&mut self, item: ItemId) -> Result<(), Error> {
        let issue = self.issue(item)?;
        match self.authorized.project_item(&issue.id).await? {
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
        found.repository_id == self.authorized.repository().id && found.body.contains(marker)
    }

    fn marker(&self, item: ItemId) -> Marker {
        let authorized = &self.authorized;
        Marker::new(&authorized.project().id, authorized.target(), authorized.lineage(), item)
    }

    fn binding(&self, item: ItemId) -> Result<Binding, Error> {
        self.journal
            .binding(item)
            .cloned()
            .ok_or_else(|| server_error!("item `{item}` has no publishing state saved"))
    }

    fn issue(&self, item: ItemId) -> Result<Issue, Error> {
        self.binding(item)?.issue.ok_or_else(|| {
            server_error!("item `{item}` awaits its project card with no issue saved")
        })
    }

    // The refusal of a first publication: the lineage may already be
    // published, for the reason `why`.
    fn projection_missing(&self, why: &str) -> Error {
        let (target, lineage) = (self.authorized.target(), self.authorized.lineage());
        Error::conflict(
            MISSING,
            format!(
                "this workspace holds no publishing state for target `{target}`, lineage \
                 `{lineage}`, but {why}, so Emery writes nothing: publish from the workspace that \
                 holds that state, or restore its saved state here"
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
                self.authorized.repository().name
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
        let (flagged, standing): (Vec<&Item>, Vec<&Item>) =
            self.breakdown.items().iter().partition(|item| item.is_flagged());
        let items = standing
            .into_iter()
            .map(|item| {
                let binding = self.journal.binding(item.id());
                Publication {
                    id: item.id(),
                    title: item.title().to_owned(),
                    progress: binding.map_or(Progress::Unattempted, |binding| binding.phase.into()),
                    issue: binding.and_then(|binding| binding.issue.clone()),
                    project_item: binding.and_then(|binding| binding.project_item.clone()),
                }
            })
            .collect();
        Published {
            revision: self.revision.clone(),
            project: self.authorized.project().url.clone(),
            repository: self.authorized.repository().name.clone(),
            items,
            flagged: flagged.into_iter().map(Item::id).collect(),
            uncovered: self.breakdown.coverage().uncovered().clone(),
        }
    }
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
