//! Generates specification candidates from configured sources.
//!
//! [`specify`] extracts claims from each source adapter, reconciles
//! requirements by authority rank, synthesises the specification, design, and
//! build plan, and stages them as one content-addressed candidate for
//! [`apply`](crate::apply::apply) to seal, or seals it in the same run.

mod basis;
mod design;
mod plan;
mod sections;
mod shape;
mod spec;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use emery_adapter::is_kebab;
pub use emery_adapter::source::SourceContent;
use emery_adapter::source::{
    self as source_adapter, Evidence, SourceInput, SourceKind, SourceMetadata,
};
use futures::future;
use omnia_sdk::{Error, bad_request, server_error};
use serde::{Deserialize, Serialize};

pub(crate) use self::basis::{BASELINE, Basis, Contributor, GroupingBrief};
pub(crate) use self::design::{DesignAmend, DesignBrief};
pub(crate) use self::plan::{Draft, Floors, Open, PartAmend, PartBrief, Types};
pub use self::spec::SPEC_CHUNK;
pub(crate) use self::spec::SpecBrief;
use crate::adapter::{self, AdapterRef, Loaded};
pub use crate::apply::ApplyOutput;
use crate::brief::Brief;
use crate::current::Current;
use crate::revision::Revision;
pub use crate::revision::{
    BadId, Changed, DesignDiff, Diff, Entry, PartEntry, PartId, PlanDiff, ReqId, Retired, Role,
    SectionKind, SpecDiff, Waves,
};
use crate::store::Binding;
use crate::vcs::{SourceClone, TargetRef, WorkingCopy};
use crate::{Rank, apply, preopen_path, store, vcs};

/// Generates and stages a specification candidate from `input`, sealing it when asked.
///
/// The source list is checked before any adapter loads. A source read from a
/// repository is checked out at its revision after the adapters load, each
/// repository fetched or cloned once however many sources name it, and its
/// working copy is removed once every source has answered, whether or not
/// extraction succeeded. Sources are extracted concurrently, and the first
/// failure among them ends the run.
///
/// The drafted revision is staged as the candidate `emery apply` seals,
/// replacing any revision staged before it; a staged amendment is never
/// replaced, and the run is refused before any adapter loads while one
/// stands. Where [`SpecifyInput::target`] names the repository the
/// specification lives in, what is current for the target is resolved
/// before any adapter loads: the tip of its result branch,
/// `emery/<target>`, where it exists, else the commit the repository stands
/// at. A draft from the sources alone bootstraps a new target only, one
/// whose engine-managed repository is absent or has no commit, and the candidate is bound
/// to it as it stood; any other target is refused there. A run naming no
/// target reads no repository. Under [`SpecifyInput::apply`] the candidate
/// is staged first and sealed in the same run, only while the target still
/// stands as it was read, so a seal that fails leaves it staged.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when the run is refused:
///   - an empty source list, with code `specify-source-required`;
///   - an amendment standing staged, with code `amendment-pending`;
///   - a project checkout with no commit to seal over, with code `base-not-sealed`;
///   - the repository's head holding commits the result branch lacks, with
///     code `checkout-ahead`, or neither holding the other, with code
///     `checkout-diverged`;
///   - a target that is not new: code with no `spec/` pair, with code
///     `target-unmanaged`; grammar 10 documents, with code `spec-legacy`;
///     one document of the pair alone, with code `spec-incomplete`; a pair
///     under another grammar or two, with code `spec-unsupported`; a pair
///     that does not read or whose records or links break its rules, with
///     code `spec-malformed`; anything beside the pair under `spec/`, with
///     code `spec-ambiguous`; and a valid grammar 11 pair, which a draft
///     from the sources alone would replace;
///   - [`SpecifyInput::apply`] with no target, with code
///     `build-target-required`;
///   - a target whose name is not kebab-case;
///   - a malformed or repeated source name;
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
///   - sources that between them contribute no requirement claim;
///   - a synthesis or slicing answer that cannot be accepted.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code `revision-not-found` when a
///   repository, or the revision a source reads it at, does not exist.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when evidence has [`Evidence::findings`],
///   or serialisation, storage, or version control fails.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when an adapter, its acquisition, the
///   model, or a repository's remote fails upstream.
/// - Returns what [`apply`](crate::apply::apply) fails with reading the
///   target's repository, before any adapter loads, and sealing the
///   candidate under [`SpecifyInput::apply`], the candidate left staged.
///
/// A loader's or a source's error keeps its own class and code.
pub async fn specify(input: SpecifyInput) -> Result<SpecifyOutput, Error> {
    let bound = Bound::all(input.sources)?;
    store::no_amendment().await?;

    // what is current for the target, read before any load so a target the
    // draft may not bootstrap is refused unspent, and the candidate is bound
    // to what was read
    let located = match &input.target {
        Some(target) => {
            let repo = target.repo()?;
            let current = Current::resolve(&repo, &target.name).await?;
            current.modifiable()?;
            current.bootstrap(&repo)?;
            Some((repo, current))
        }
        None if input.apply => return Err(store::target_required("`emery specify --apply`")),
        None => None,
    };

    let Extracted {
        extracts,
        repositories,
    } = Bound::extract_all(&bound).await?;

    let bases = GroupingBrief::new(&extracts).derive().await?;
    let chunks = SpecBrief::chunked(&extracts, &bases);

    // the slicing owns the design's data types alone, so it follows the design
    let (drafts, (design, plan)) =
        future::try_join(future::try_join_all(chunks.into_iter().map(Brief::judge)), async {
            let design = DesignBrief::new(&extracts, &bases).judge().await?;
            let plan = PartBrief::new(&bases, Types::of(&design)).derive().await?;
            Ok::<_, Error>((design, plan))
        })
        .await?;
    let spec = SpecBrief::assemble(drafts);
    let waves = plan.waves();

    // the candidate staged for review, bound to the target it was drafted
    // for; sealed in the same run when asked
    let candidate = Revision { spec, design, plan };
    let binding = located.as_ref().map(|(_, current)| Binding::of(current));
    let revision = store::stage(&candidate, binding).await?;
    tracing::info!(candidate = %revision, parts = candidate.plan.parts.len(), "staged");
    let applied = match (input.apply, located) {
        (true, Some((repo, current))) => Some(apply::seal(&repo, &current.target).await?),
        _ => None,
    };

    Ok(SpecifyOutput {
        revision,
        waves,
        repositories,
        staged: applied.is_none(),
        applied,
    })
}

/// The sources used to generate one candidate, and whether to seal it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct SpecifyInput {
    /// Sources in declaration order, which reconciliation preserves for
    /// stable requirement numbering.
    pub sources: Vec<SourceConfig>,
    /// Whether to seal the staged candidate as the current revision in the
    /// same run, as [`apply`](crate::apply::apply) would.
    #[serde(default)]
    pub apply: bool,
    /// The target whose repository the specification lives in.
    ///
    /// Held to a new target where given, and required under
    /// [`apply`](Self::apply).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetRef>,
}

/// Configuration for one source used by [`specify`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct SourceConfig {
    /// The kebab-case name the specification cites this source by.
    ///
    /// The caller's own name for the source, or the adapter's
    /// ([`AdapterRef::name`]) when the caller gives none.
    pub name: String,
    /// The adapter that extracts the source.
    pub adapter: AdapterRef,
    /// A workspace path or inline text read by the adapter.
    ///
    /// A path is relative to the project root, or to the clone when
    /// [`repository`](Self::repository) is set; `.` identifies the root.
    pub content: SourceContent,
    /// The repository the source is read from, at a revision.
    ///
    /// `None` reads the project tree. Set, the source's path is a working
    /// copy of the repository at the revision, cut for the run and removed
    /// after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<SourceRepository>,
    /// The `sha256:` digest the adapter's component must resolve to.
    ///
    /// The run passes it on the load, and the loader holds the resolved
    /// bytes to it, stored or fetched. `None` trusts whatever the load
    /// resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// The authority rank the source is reconciled under.
    ///
    /// `None` ranks the source by its adapter's kind ([`Rank::from`]): intent
    /// `1`, documentation `2`, behaviour `3`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<Rank>,
    /// Whether the source states a change alone or its subject whole.
    #[serde(default)]
    pub scope: Scope,
}

impl SourceConfig {
    // The one place an operator root meets the guest preopen.
    fn into_bound(self) -> Result<Bound, Error> {
        let Self {
            name,
            adapter,
            content,
            repository,
            digest,
            rank,
            scope,
        } = self;
        if !is_kebab(&name) {
            return Err(bad_request!("source `{name}` is not a kebab-case name"));
        }

        // spell a lent root beneath the `.` mount: the project root or the
        // source's working copy itself, or `<root>/<path>`
        let content = match (content, &repository) {
            (SourceContent::Workspace(relative), None) => {
                let relative = preopen_path(&relative)?.display().to_string();
                let root = if relative == "." { relative } else { format!("./{relative}") };
                SourceContent::Workspace(root)
            }
            (SourceContent::Workspace(relative), Some(_)) => {
                let Ok(within) = preopen_path(&relative) else {
                    return Err(bad_request!(
                        "source `{name}`: path `{relative}` must lie within the repository"
                    ));
                };
                let checkout = vcs::source_checkout(&name);
                let root = if within == Path::new(".") {
                    checkout
                } else {
                    format!("{checkout}/{}", within.display())
                };
                SourceContent::Workspace(root)
            }
            (value @ SourceContent::Value(_), None) => value,
            (SourceContent::Value(_), Some(_)) => {
                return Err(bad_request!(
                    "source `{name}` names a repository beside inline text; a repository is \
                     read at a path"
                ));
            }
        };

        Ok(Bound {
            adapter,
            digest,
            repository,
            rank,
            scope,
            input: SourceInput { name, content },
        })
    }
}

/// How much of its subject a [`SourceConfig`] states.
///
/// Read by [`amend`](crate::amend::amend) alone: a `specify` drafts from
/// what its sources state whatever their scope.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Scope {
    /// The source states only what changes, and behaviour it is silent on stands.
    #[default]
    Delta,
    /// The source states its subject's behaviour whole.
    ///
    /// A behaviour source read whole retires every standing requirement
    /// under a stem its requirement claims cover that no claim of the change
    /// touches. A prose source's scope is ignored.
    Whole,
}

/// A repository a source is read from, at a revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct SourceRepository {
    /// The URL the repository is cloned from.
    pub url: String,
    /// The label, tag, or commit the source is read at, resolved each run.
    pub revision: String,
}

/// The candidate staged by a successful [`specify`] operation.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct SpecifyOutput {
    /// The content identifier of the staged candidate.
    pub revision: String,
    /// The candidate plan's parts grouped into the sets ready to build at once.
    pub waves: Waves,
    /// The sources read from a repository, in declaration order, each at the
    /// commit its revision resolved to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<RepositorySource>,
    /// Whether the candidate stands staged for `emery apply`: `false` once
    /// the run sealed it under [`SpecifyInput::apply`].
    pub staged: bool,
    /// What the run sealed under [`SpecifyInput::apply`]; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied: Option<ApplyOutput>,
}

/// A source read from a repository, at the commit its revision resolved to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct RepositorySource {
    /// The source's name.
    pub source: String,
    /// The repository's URL, as the run named it.
    pub repository: String,
    /// The revision the run named.
    pub revision: String,
    /// The commit the revision resolved to, which the source was read at.
    pub commit: String,
}

// A source as a run binds it: checked, its input prepared, and ready to
// extract once its adapter is loaded.
pub(crate) struct Bound {
    adapter: AdapterRef,
    digest: Option<String>,
    repository: Option<SourceRepository>,
    rank: Option<Rank>,
    scope: Scope,
    input: SourceInput,
}

impl Bound {
    pub(crate) fn all(sources: Vec<SourceConfig>) -> Result<Vec<Self>, Error> {
        if sources.is_empty() {
            return Err(Error::bad_request("specify-source-required", "no sources"));
        }

        let mut names = BTreeSet::new();
        let mut bound = Vec::with_capacity(sources.len());
        for source in sources {
            let entry = source.into_bound()?;
            if !names.insert(entry.input.name.clone()) {
                return Err(bad_request!("source `{}` appears twice", entry.input.name));
            }
            bound.push(entry);
        }

        Ok(bound)
    }

    // The name the run binds the source under.
    pub(crate) fn name(&self) -> &str {
        &self.input.name
    }

    // Loads every source's adapter, reads each repository source in a
    // working copy that lasts the extraction, and extracts every source at
    // once; the first failure ends the run and the copies go whether or not
    // extraction succeeded.
    pub(crate) async fn extract_all(bound: &[Self]) -> Result<Extracted, Error> {
        let loaded =
            &adapter::load(bound.iter().map(|source| (&source.adapter, source.digest.as_deref())))
                .await?;
        let checkouts = Checkouts::prepare(bound).await?;
        let extracted =
            future::try_join_all(bound.iter().map(|source| source.extract(loaded))).await;
        let removed = checkouts.remove().await;
        Ok(Extracted {
            extracts: extracted?,
            repositories: removed?,
        })
    }

    #[tracing::instrument(skip_all, fields(source = %self.input.name, adapter = %self.adapter))]
    async fn extract(
        &self, loaded: &BTreeMap<AdapterRef, Loaded<SourceMetadata>>,
    ) -> Result<Extract, Error> {
        let source = &self.input.name;
        let adapter = &self.adapter;

        let Loaded { id, metadata } = loaded
            .get(adapter)
            .ok_or_else(|| server_error!("adapter `{adapter}` was not loaded"))?;
        let kind = metadata.kind;
        let rank = self.rank.unwrap_or_else(|| Rank::from(kind));
        tracing::info!(%source, adapter = %id, %kind, %rank, "extracting");
        let evidence = source_adapter::extract(id, &self.input).await?;

        let findings = evidence.findings();
        if !findings.is_empty() {
            return Err(server_error!(
                "`{source}` returned invalid claims:\n{}",
                findings.join("\n")
            ));
        }
        tracing::info!(
            %source,
            claims = evidence.claims.len(),
            kinds = shape::kinds(&evidence),
            stems = shape::stems(&evidence),
            "extracted"
        );

        Ok(Extract {
            source: source.clone(),
            kind,
            rank,
            scope: self.scope,
            evidence,
        })
    }
}

// What the run extracted from `bound`: every source's evidence in
// declaration order, and the repository sources read.
pub(crate) struct Extracted {
    pub(crate) extracts: Vec<Extract>,
    pub(crate) repositories: Vec<RepositorySource>,
}

// What one source answered, under the kind, rank, and scope the run read it
// with; `specify` reads nothing of the scope, which `amend` retires by.
#[derive(Debug)]
pub(crate) struct Extract {
    pub(crate) source: String,
    pub(crate) kind: SourceKind,
    pub(crate) rank: Rank,
    pub(crate) scope: Scope,
    pub(crate) evidence: Evidence,
}

// The working copies the repository sources are read in, one per source,
// cut before extraction and removed after it.
struct Checkouts {
    copies: Vec<WorkingCopy>,
    read: Vec<RepositorySource>,
}

impl Checkouts {
    async fn prepare(bound: &[Bound]) -> Result<Self, Error> {
        let mut ensured = BTreeSet::new();
        let mut copies = Vec::new();
        let mut read = Vec::new();
        for source in bound {
            let Some(repository) = &source.repository else { continue };
            let name = source.name();
            let repo = SourceClone::new(&repository.url);
            let path = repo.path();
            if ensured.insert(path.clone()) {
                repo.ensure().await?;
            }
            let commit = repo.resolve(&repository.revision).await?;
            let at = vcs::source_checkout(name);
            copies.push(WorkingCopy::cut(&path, &at, &commit).await?);
            tracing::info!(
                source = %name,
                repository = %repo.url(),
                revision = %repository.revision,
                %commit,
                "checked out"
            );
            read.push(RepositorySource {
                source: name.to_owned(),
                repository: repo.url().to_owned(),
                revision: repository.revision.clone(),
                commit,
            });
        }
        Ok(Self { copies, read })
    }

    async fn remove(self) -> Result<Vec<RepositorySource>, Error> {
        for copy in self.copies {
            copy.remove().await?;
        }
        Ok(self.read)
    }
}
