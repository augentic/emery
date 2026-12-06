//! Reads documents from what is current for a target, or from the proposal staged for it.
//!
//! [`show`] returns the selected document as Markdown and structured JSON,
//! together with the identifier of what it was read from. What is current
//! is read from the target's result branch, a grammar 11 pair or a grammar
//! 10 revision; the proposal from the engine's own storage, by target.

use std::fmt::{self, Display, Formatter};
use std::num::NonZeroUsize;

use anyhow::Context as _;
use omnia_sdk::{Error, bad_request, server_error};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use strum::{AsRefStr, EnumString, VariantArray};

use crate::adapter::AdapterRef;
pub use crate::build::{BudgetSource, ScheduledSlice};
use crate::current::{Base, Current};
use crate::pair::{self, Changes, Pair};
use crate::revision::{self, Document, ID, REQUIREMENTS, Revision, TYPES};
pub use crate::revision::{SliceId, Waves};
use crate::store::{self, Proposal};
use crate::vcs::TargetRef;

/// Returns one document of what is current for a target, or the proposal staged for it.
///
/// What is current for [`ShowInput::target`] is the tip of the target's
/// result branch where it exists, else the commit the repository stands at,
/// whatever the checkout holds beyond it. The spec and design of a grammar
/// 11 pair are shown as well as a grammar 10 revision's; the plan and
/// schedule are a grammar 10 revision's alone. The
/// [`Amendment`](Artifact::Amendment) reads the proposal `specify` staged for
/// the target and compares it by record id with the pair at the commit it
/// was drafted over, however the result branch has moved since; a proposal
/// for a new target is compared with an empty pair. The
/// [`Schedule`](Artifact::Schedule) cuts the
/// current revision's plan into slices under [`ShowInput::budget`], the
/// target adapter's metadata, or
/// [`DEFAULT_BUDGET`](crate::build::DEFAULT_BUDGET), with no model turn.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code `spec-not-generated` when the
///   target holds no specification, naming a proposal staged for it where
///   one stands, with code `nothing-staged` when the amendment is asked
///   for and no proposal is staged for the target, and with code
///   `revision-not-found` when the target repository no longer holds the
///   commit the proposal was drafted over, naming that commit.
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] with code `build-target-required` when
///   no target names the repository, when the plan or the schedule is asked
///   of a grammar 11 pair, and the refusals of what the target holds that
///   [`specify`](crate::specify::specify) names otherwise.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when storage, validation, or serialisation
///   fails, a staged document rewritten beneath the engine among them.
pub async fn show(input: ShowInput) -> Result<ShowOutput, Error> {
    match input.artifact {
        Artifact::Amendment => {
            let target = input.required_target()?;
            let proposal = store::proposal(&target.name)
                .await?
                .ok_or_else(|| store::nothing_staged(&target.name))?;
            tracing::debug!(proposal = %proposal.id, "proposal read");
            let base = baseline(target, &proposal).await?;
            ShowOutput::proposal(&proposal, &Changes::between(&base, &proposal.pair))
        }
        Artifact::Spec => match input.read().await? {
            Read::Revision(id, revision) => ShowOutput::new(&revision.spec, id),
            Read::Pair(commit, pair) => ShowOutput::pair(&pair.spec, commit),
        },
        Artifact::Design => match input.read().await? {
            Read::Revision(id, revision) => ShowOutput::new(&revision.design, id),
            Read::Pair(commit, pair) => ShowOutput::pair(&pair.design, commit),
        },
        Artifact::Plan => {
            let (id, revision) = input.revision().await?;
            ShowOutput::new(&revision.plan, id)
        }
        Artifact::Schedule => {
            let (id, revision) = input.revision().await?;
            let (budget, source) = BudgetSource::resolve_with(
                input.budget,
                input.budget_source,
                input.adapter.as_ref(),
                input.digest.as_deref(),
            )
            .await?;
            let schedule = Schedule::new(&revision, budget, source);
            ShowOutput::new(&schedule, id)
        }
    }
}

/// Selects the document returned by [`show`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct ShowInput {
    /// The artifact projected as Markdown and structured JSON.
    pub artifact: Artifact,
    /// The target the document is read for; a run naming none is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
    /// The maximum number of requirements per build slice for the [`Schedule`](Artifact::Schedule).
    ///
    /// `None` falls back to the target adapter's metadata default, or
    /// [`DEFAULT_BUDGET`](crate::build::DEFAULT_BUDGET).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<NonZeroUsize>,
    /// Where [`budget`](Self::budget) was set (`--budget` or `[target] budget`).
    ///
    /// Defaults to [`BudgetSource::Flag`] when [`budget`](Self::budget) is set
    /// and `budget_source` is `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_source: Option<BudgetSource>,
    /// The target adapter whose metadata supplies the default budget when [`budget`](Self::budget) is `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<AdapterRef>,
    /// The `sha256:` digest the target adapter's component must resolve to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

impl ShowInput {
    /// Selects `artifact` for `target`.
    #[must_use]
    pub const fn new(artifact: Artifact, target: Option<TargetRef>) -> Self {
        Self {
            artifact,
            target,
            budget: None,
            budget_source: None,
            adapter: None,
            digest: None,
        }
    }

    fn required_target(&self) -> Result<&TargetRef, Error> {
        self.target.as_ref().ok_or_else(|| store::target_required("`emery show`"))
    }

    // The revision a plan or a schedule is read from, with its id.
    async fn revision(&self) -> Result<(String, Revision), Error> {
        match self.read().await? {
            Read::Revision(id, revision) => Ok((id, revision)),
            Read::Pair(commit, _) => Err(bad_request!(
                "commit `{commit}` holds a grammar 11 specification pair, which has no {}; `emery \
                 show spec` and `emery show design` read it",
                self.artifact.as_ref()
            )),
        }
    }

    // What is current for `self.target`.
    async fn read(&self) -> Result<Read, Error> {
        let repo = self.required_target()?.repo()?;
        let current = Current::resolve(&repo, &self.required_target()?.name).await?;
        let read = match &current.base {
            Base::Legacy(legacy) => Read::Revision(legacy.id.clone(), legacy.revision.clone()),
            Base::Pair(pair) => {
                Read::Pair(current.commit.clone().unwrap_or_default(), pair.clone())
            }
            Base::Unmanaged => return Err(current.unmanaged()),
            Base::New => return Err(store::not_generated(&current).await),
        };
        tracing::debug!(artifact = self.artifact.as_ref(), "documents read");
        Ok(read)
    }
}

/// Marks the description of a failure to read the commit a staged proposal was drafted over.
///
/// [`show`] raises it for the [`Amendment`](Artifact::Amendment) when the
/// target repository no longer holds that commit, under code
/// `revision-not-found`, and a caller can key its recovery hint on it.
pub const PROPOSAL_BASE: &str = "was drafted over commit";

// The pair `proposal` was drafted over: an empty one for a new target, else
// what its base commit holds. A commit's tree never changes, so the review
// reads the same base the drafting did, and never the result branch's tip.
async fn baseline(target: &TargetRef, proposal: &Proposal) -> Result<Pair, Error> {
    let Some(commit) = proposal.binding.commit() else {
        return Ok(Pair::empty());
    };
    let unread = |why: &str| {
        format!(
            "proposal `{}` {PROPOSAL_BASE} `{commit}`, which cannot be read: {why}",
            proposal.id
        )
    };
    match Base::at(&target.repo()?, commit)
        .await
        .map_err(|error| crate::describe(&error, unread))?
    {
        Base::Pair(pair) => Ok(pair),
        Base::New | Base::Unmanaged | Base::Legacy(_) => Err(server_error!(
            "proposal `{}` {PROPOSAL_BASE} `{commit}`, which holds no grammar 11 pair",
            proposal.id
        )),
    }
}

// What `show` reads documents from: a grammar 10 revision with its id, or a
// grammar 11 pair with the commit it was read at.
enum Read {
    Revision(String, Revision),
    Pair(String, Pair),
}

/// A document available from a specification revision, or the staged amendment.
///
/// String parsing, [`AsRef::as_ref`], and Serde use the lowercase names `spec`,
/// `design`, `plan`, `schedule`, and `amendment`.
///
/// # Examples
///
/// ```
/// use emery_engine::show::Artifact;
///
/// let artifact: Artifact = "spec".parse()?;
/// assert_eq!(artifact, Artifact::Spec);
/// assert_eq!(Artifact::Design.as_ref(), "design");
/// assert_eq!(Artifact::Plan.as_ref(), "plan");
/// assert_eq!(Artifact::Schedule.as_ref(), "schedule");
/// assert_eq!(Artifact::Amendment.as_ref(), "amendment");
/// # Ok::<(), strum::ParseError>(())
/// ```
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, AsRefStr, EnumString, VariantArray,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Artifact {
    /// The behavioural specification, rendered as `spec.md`.
    Spec,
    /// The rebuild design, rendered as `design.md`.
    Design,
    /// The build plan, rendered as `plan.md`.
    Plan,
    /// The build schedule, rendered as `schedule.md`.
    Schedule,
    /// The proposal staged for the target, not its current specification.
    Amendment,
}

const SLICE_HEADING: &str = "## Slice:";
const PART_KEY: &str = "Part:";
const WAVE_KEY: &str = "Wave:";
const OVER_BUDGET_KEY: &str = "Over budget:";

/// The build schedule projected by [`show`] for [`Artifact::Schedule`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Schedule {
    /// The requirement budget per slice the schedule was cut under.
    pub budget: usize,
    /// Where [`budget`](Self::budget) came from.
    pub source: BudgetSource,
    /// Every slice of the schedule, in schedule order.
    pub slices: Vec<ScheduledSlice>,
    /// The schedule's slices grouped into the sets ready to build at once.
    pub waves: Waves<SliceId>,
    /// The slices whose requirements exceed [`budget`](Self::budget), in schedule order.
    pub over_budget: Vec<SliceId>,
}

impl Schedule {
    fn new(revision: &Revision, budget: NonZeroUsize, source: BudgetSource) -> Self {
        let schedule = crate::build::Schedule::for_revision(revision, budget);
        let waves = schedule.waves();
        let over_budget = schedule.over_budget().map(|slice| slice.id).collect();
        Self {
            budget: budget.get(),
            source,
            slices: schedule.into_slices(),
            waves,
            over_budget,
        }
    }
}

impl Document for Schedule {
    const NAME: &'static str = "schedule";
}

impl Display for Schedule {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "# Schedule\n\nBudget: {} ({})", self.budget, self.source.as_ref())?;
        if !self.waves.is_empty() {
            write!(f, "\nWaves: {}", self.waves)?;
        }
        if !self.over_budget.is_empty() {
            f.write_str("\n")?;
            revision::write_list(f, OVER_BUDGET_KEY, &self.over_budget)?;
        }
        for slice in &self.slices {
            write!(f, "\n\n{SLICE_HEADING} {}", slice.name)?;
            if slice.count > 1 {
                write!(f, " ({}/{})", slice.index, slice.count)?;
            }
            let wave = self.waves.wave_of(&slice.id).unwrap_or(0);
            write!(
                f,
                "\n\n{ID} {}\n{PART_KEY} {} ({}/{})\n{WAVE_KEY} {wave}\n",
                slice.id, slice.part, slice.index, slice.count
            )?;
            revision::write_list(f, REQUIREMENTS, &slice.requirements)?;
            if !slice.types.is_empty() {
                f.write_str("\n")?;
                revision::write_list(f, TYPES, &slice.types)?;
            }
            if slice.over_budget {
                write!(f, "\n{OVER_BUDGET_KEY} true")?;
            }
        }
        f.write_str("\n")
    }
}

/// A rendered document and its structured representation.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct ShowOutput {
    /// The identifier of what was read: the current grammar 10 revision, the
    /// commit a grammar 11 pair was read at, or the staged proposal.
    pub revision: String,
    /// The Markdown projection, including revision front matter.
    pub body: String,
    /// The typed document serialised as JSON.
    pub document: Value,
}

impl ShowOutput {
    // The store wrote the document under this derive, so a failure here is
    // the engine's own defect.
    fn new<D: Document>(document: &D, revision: String) -> Result<Self, Error> {
        let value = serde_json::to_value(document)
            .with_context(|| format!("`{}` does not serialise", D::NAME))?;
        Ok(Self {
            body: document.to_markdown(&revision),
            revision,
            document: value,
        })
    }

    // The proposal staged for a target: front matter naming it, the target,
    // and the commit it was drafted over, then `changes`, then both proposed
    // documents whole. The JSON carries the same typed, and the claims that
    // explain each record `changes` lists.
    fn proposal(proposal: &Proposal, changes: &Changes) -> Result<Self, Error> {
        let binding = &proposal.binding;
        let document = json!({
            "target": binding.target(),
            "base": { "commit": binding.commit(), "result": binding.result() },
            "changes": serde_json::to_value(changes).context("the change list does not serialise")?,
            "spec": serde_json::to_value(&proposal.pair.spec).context("the proposed spec does not serialise")?,
            "design": serde_json::to_value(&proposal.pair.design).context("the proposed design does not serialise")?,
            "citations": proposal.citations,
        });
        let commit = binding.commit().unwrap_or("none");
        Ok(Self {
            body: format!(
                "---\nemery: {}\nproposal: {}\ntarget: {}\nbase: {commit}\n---\n\n{changes}\n{}\n{}",
                pair::EMERY,
                proposal.id,
                binding.target(),
                proposal.pair.spec,
                proposal.pair.design
            ),
            revision: proposal.id.clone(),
            document,
        })
    }

    // A document of a grammar 11 pair, read at `commit`.
    fn pair<D: Serialize + Display>(document: &D, commit: String) -> Result<Self, Error> {
        let value = serde_json::to_value(document).context("a pair document does not serialise")?;
        Ok(Self {
            body: format!("---\nemery: {}\ncommit: {commit}\n---\n\n{document}", pair::EMERY),
            revision: commit,
            document: value,
        })
    }
}
