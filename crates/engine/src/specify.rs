//! Proposes the next specification and design for a target from configured sources.
//!
//! [`specify`] resolves what is current for the target, extracts claims from
//! each source adapter, and reconciles them against the target's system
//! specification record by record under authority rank. It drafts only what
//! the sources touch, carries every other requirement, decision and contract
//! through byte for byte, and stages the three complete documents for the
//! target. A new target's repository is started with a first commit holding
//! an empty specification.

mod basis;
mod decisions;
mod reconcile;
mod sections;
mod shape;
mod spec;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use emery_adapter::is_kebab;
pub use emery_adapter::source::SourceContent;
use emery_adapter::source::{
    self as source_adapter, ClaimKind, Evidence, SourceInput, SourceKind, SourceMetadata,
};
use emery_adapter::spec::{Contract, Requirement, Scenario, Specification};
use futures::future;
use omnia_sdk::{Error, bad_request, server_error};
use serde::{Deserialize, Serialize};

use self::basis::BASELINE;
pub(crate) use self::basis::GroupingBrief;
#[cfg(test)]
pub(crate) use self::decisions::DecisionBrief;
use self::decisions::Intents;
use self::reconcile::{ChangeSet, Class};
pub use self::spec::SPEC_CHUNK;
pub(crate) use self::spec::SpecBrief;
use crate::adapter::{AdapterRef, Loaded, SourceAdapters};
use crate::blueprint::{Blueprint, Changes};
pub use crate::blueprint::{Change, Operation, Summary};
use crate::brief::Brief;
use crate::current::Current;
use crate::id::{AdrId, Key, Numbering};
pub use crate::id::{BadId, ReqId};
use crate::store::{self, Binding, Citations, Cited};
use crate::vcs::{SourceClone, TargetRef, WorkingCopy};
use crate::{Rank, preopen_path, vcs};

/// Proposes the next system specification for the target `input` names, staging it for that target.
///
/// The source list is checked first, then the target, before any adapter
/// loads. What is current for the target is the tip of its result branch,
/// `emery/<target>`, where it exists, else the commit the repository stands
/// at: a system specification. A new target, one whose engine-managed
/// repository is absent or has no commit, is first given its repository and
/// a first commit holding an empty specification, which a run that then
/// fails leaves standing. The target's earlier proposal is then cleared, so a run that
/// fails, stops, or changes nothing leaves none eligible; another target's
/// proposal is untouched.
///
/// A source read from a repository is checked out at its revision after the
/// adapters load, each repository fetched or cloned once however many
/// sources name it, and its working copy is removed once every source has
/// answered. Sources are extracted concurrently, and the first failure
/// among them ends the run.
///
/// Claims are matched to the requirements and decisions of the specification
/// by record, every source ranked above it:
///
/// - a requirement, decision, or contract no claim touches is carried
///   through byte for byte, and every contract is;
/// - a requirement whose claims say what it states keeps its subject and
///   statement byte for byte;
/// - any other matched requirement keeps its id, its statement and subject
///   taken from the claims and its scenarios drafted anew, a revised
///   scenario keeping its id;
/// - a claim matching none is added under an id above every id the target's
///   history ever held;
/// - a `retire` withdraws the requirement it matches, or the decision its
///   statement names (`ADR-NNN`). Decisions name no requirement, so none
///   retires with one.
///
/// An `endpoint` or `type` claim is evidence of what a source does and binds
/// nothing. A `contract` claim states a definition the replacement must
/// honour, which no run authors yet, so the run is refused before any
/// synthesis turn rather than drop it.
///
/// Silence retires nothing, except under a behaviour source configured with
/// `scope = "whole"`, for the stems its requirement claims cover. The
/// proposed specification is validated and compared with the base by
/// record id. When it adds, changes, or retires a record, it is staged
/// whole, all three documents written even when one is unchanged, bound to
/// the target and the commit it was drafted over. Otherwise nothing is
/// staged: reordering records alone is no change. [`SpecifyOutput::changes`]
/// names each operation either way.
///
/// # Errors
///
/// - Returns [`omnia_sdk::ErrorKind::BadRequest`] when the run is refused:
///   - an empty source list, with code `specify-source-required`;
///   - no target, with code `build-target-required`;
///   - a project checkout with no commit, with code `base-not-sealed`;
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
///   - a `retire` matching no standing requirement or decision, with code
///     `retire-unmatched`;
///   - a `contract` claim, sources tied at the top rank that disagree, a
///     claim that could revise or withdraw two standing records, a scenario
///     no claim evidences an outcome for, a retirement of a requirement a
///     contract names, or a withdrawal naming a contract, each named, with
///     code `proposal-unresolved`;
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
///   - a synthesis answer that cannot be accepted.
/// - Returns [`omnia_sdk::ErrorKind::NotFound`] with code `revision-not-found` when a
///   repository, or the revision a source reads it at, does not exist.
/// - Returns [`omnia_sdk::ErrorKind::ServerError`] when evidence has [`Evidence::findings`],
///   or serialisation, storage, or version control fails, the target's
///   earlier proposal among them: nothing is drafted when it cannot be
///   cleared. A new target's first commit that Git refuses, that holds
///   nothing, or that would hold anything but the three documents is one,
///   naming the repository and each path before any adapter loads.
/// - Returns [`omnia_sdk::ErrorKind::BadGateway`] when an adapter, its acquisition, the
///   model, or a repository's remote fails upstream.
///
/// A loader's or a source's error keeps its own class and code.
pub async fn specify(input: SpecifyInput) -> Result<SpecifyOutput, Error> {
    let bound = Bound::all(input.sources)?;
    let target = input.target.ok_or_else(|| store::target_required("`emery specify`"))?;

    // what is current for the target, read before any load so a target no
    // proposal may start from is refused unspent
    let repo = target.repo()?;
    let current = Current::start(&repo, &target.name).await?;
    let (Some(base), Some(binding)) = (current.blueprint()?, Binding::of(&current)) else {
        return Err(server_error!("`{}` has no commit after it was started", repo.path()));
    };

    // all arguments and the base are valid: claim the target, so even a
    // failed history read supersedes the old proposal
    let claim = store::claim(&target.name).await?;
    let used = repo.used(binding.commit()).await?;
    let Extracted {
        extracts,
        repositories,
    } = Bound::extract_all(&bound).await?;

    // the proposal
    let bootstrap = current.is_new(&repo);
    let Drafted {
        proposed,
        mut citations,
    } = draft(
        &base.clone().into_specification(),
        bootstrap,
        &extracts,
        Numbering::Permanent(used.requirement),
        Numbering::Permanent(used.decision),
    )
    .await?;
    let blueprint =
        Blueprint::new(proposed.requirements, proposed.decisions, proposed.contracts)
            .map_err(|refusal| server_error!("the proposed specification is invalid: {refusal}"))?;

    // a citation explains a record the proposal changes, and no other: a
    // redraft can reproduce its base
    let changes = Changes::between(base, &blueprint).summary();
    citations.retain(|id, _| changes.names(id));
    let proposal = if changes.0.is_empty() {
        tracing::info!(target = %target.name, "the sources change nothing; nothing is staged");
        claim.unchanged().await?;
        None
    } else {
        Some(claim.stage(binding.clone(), &blueprint, &citations).await?)
    };
    Ok(SpecifyOutput {
        target: target.name,
        branch: current.branch.clone(),
        base: binding.commit().to_owned(),
        result: binding.result().map(str::to_owned),
        proposal,
        changes,
        repositories,
    })
}

// The proposed records and what explains each record they touched.
pub(crate) struct Drafted {
    pub(crate) proposed: Specification,
    pub(crate) citations: Citations,
}

// Drafts the records `extracts` propose over `base`, adding requirements
// and decisions under the keys `requirements` and `decisions` number. The
// scenario and decision turns run together; a refusal names everything
// unresolved at once. Every contract stands as `base` holds it.
pub(crate) async fn draft(
    base: &Specification, bootstrap: bool, extracts: &[Extract], requirements: Numbering<ReqId>,
    decisions: Numbering<AdrId>,
) -> Result<Drafted, Error> {
    let mut intents = Intents::of(extracts, &base.decisions)?;

    // the requirements, each claim matched to what it lands on
    let grouping = GroupingBrief::new(extracts, (!bootstrap).then_some(&base.requirements))?;
    let bases = grouping.derive().await?;
    let mut change_set = ChangeSet::derive(&base.requirements, bases, requirements)?;
    change_set.retire_by_scope(extracts);
    let ChangeSet {
        changes,
        drafted,
        mut unresolved,
    } = change_set;
    unresolved.append(&mut intents.unresolved);

    // the scenarios and the decisions, drafted together
    let drafted_by_id: BTreeMap<Key<ReqId>, &basis::Basis<'_>> =
        drafted.iter().map(|basis| (basis.id, basis)).collect();
    let chunks = SpecBrief::chunked(extracts, &drafted, bootstrap);
    let brief = intents.brief(&base.decisions);
    let (drafts, edits) =
        future::try_join(future::try_join_all(chunks.into_iter().map(Brief::judge)), async {
            match brief {
                Some(brief) => brief.judge().await,
                None => Ok(Vec::new()),
            }
        })
        .await?;
    let Proposed {
        requirements: proposed,
        retired,
        mut citations,
    } = Proposed::of(
        &changes,
        &drafted_by_id,
        drafts.into_iter().flatten().collect(),
        &mut unresolved,
    )?;

    // the design, then the contracts as they stand, none naming a
    // requirement the change retires
    let decisions =
        intents.assemble(&base.decisions, edits, decisions, &mut citations, &mut unresolved)?;
    unresolved.extend(orphaned(&base.contracts, &retired)?);
    if !unresolved.is_empty() {
        return Err(unresolved_refusal(&unresolved));
    }

    Ok(Drafted {
        proposed: Specification {
            requirements: proposed,
            decisions,
            contracts: base.contracts.clone(),
        },
        citations,
    })
}

// Each `contract` claim of the run, named with its source and the
// requirement claims it covers. A run authors no contract, so dropping one
// would lose an obligation unseen.
fn definitions(extracts: &[Extract]) -> Result<Vec<String>, Error> {
    let mut gaps = Vec::new();
    for extract in extracts {
        for claim in &extract.evidence.claims {
            if claim.kind != ClaimKind::Contract {
                continue;
            }
            let (Some(id), Some(ids)) = (&claim.id, claim.requirements()) else {
                return Err(server_error!(
                    "`{}` returned a contract without a valid `id` or `requirements`",
                    extract.source
                ));
            };
            let covered = match ids.as_slice() {
                [] => "every requirement".to_owned(),
                ids => format!("`{}`", ids.join("`, `")),
            };
            gaps.push(format!(
                "`{id}` from `{}` requires an exact definition for {covered}, which Emery cannot \
                 author as a contract yet",
                extract.source
            ));
        }
    }
    Ok(gaps)
}

// A contract names the requirements it applies to, and a run edits no
// contract, so a requirement a contract names cannot retire: dropping the
// link would widen the contract unseen. Each such retirement is a gap the
// operator resolves.
fn orphaned(
    contracts: &[Contract], retired: &BTreeMap<Key<ReqId>, Vec<Cited>>,
) -> Result<Vec<String>, Error> {
    let mut gaps = Vec::new();
    for contract in contracts {
        for id in &contract.requirements {
            let Some(cited) = retired.get(&crate::id::held(id)?) else {
                continue;
            };
            let by: Vec<String> = cited.iter().map(ToString::to_string).collect();
            gaps.push(format!(
                "`{}` ({}) names `{id}`, which {} retires; amend or retire the contract first",
                contract.id,
                contract.name,
                by.join(", ")
            ));
        }
    }
    Ok(gaps)
}

// The proposed specification's requirements in document order, the
// requirements the change retires, and what explains each record it
// touched.
struct Proposed {
    requirements: Vec<Requirement>,
    retired: BTreeMap<Key<ReqId>, Vec<Cited>>,
    citations: Citations,
}

impl Proposed {
    // Every kept requirement is the base's, byte for byte; every drafted one
    // takes the scenarios `drafts` hold under its id. A scenario stating no
    // evidenced outcome is a gap, added to `unresolved`.
    fn of(
        changes: &[reconcile::Change<'_>], drafted: &BTreeMap<Key<ReqId>, &basis::Basis<'_>>,
        mut drafts: BTreeMap<Key<ReqId>, Vec<Scenario>>, unresolved: &mut Vec<String>,
    ) -> Result<Self, Error> {
        let mut proposed = Self {
            requirements: Vec::with_capacity(changes.len()),
            retired: BTreeMap::new(),
            citations: Citations::new(),
        };
        for change in changes {
            match change.class {
                Class::Kept => {
                    let requirement = change.base.ok_or_else(|| {
                        server_error!("kept requirement {} has no base", change.id)
                    })?;
                    proposed.requirements.push(requirement.clone());
                }
                Class::Retired => {
                    proposed.retired.insert(change.id, change.sources.clone());
                    proposed.citations.insert(change.id.to_string(), change.sources.clone());
                }
                Class::Added | Class::Changed => {
                    let basis = drafted.get(&change.id).ok_or_else(|| {
                        server_error!("requirement {} was not drafted", change.id)
                    })?;
                    let scenarios = drafts.remove(&change.id).ok_or_else(|| {
                        server_error!("requirement {} has no scenarios", change.id)
                    })?;
                    for scenario in &scenarios {
                        if scenario.then.iter().any(|outcome| spec::unknown(outcome)) {
                            unresolved.push(format!(
                                "`{}` ({}): scenario `{}` states no outcome a source \
                                 evidences; bind a source that states it",
                                basis.subject, change.id, scenario.id
                            ));
                        }
                    }
                    let statement = basis.statement().ok_or_else(|| {
                        server_error!("requirement {} was drafted with no statement", change.id)
                    })?;
                    proposed.requirements.push(Requirement {
                        id: change.id.to_string(),
                        subject: basis.subject.to_owned(),
                        statement: statement.to_owned(),
                        scenarios,
                    });
                    proposed.citations.insert(change.id.to_string(), change.sources.clone());
                }
            }
        }
        Ok(proposed)
    }
}

// The `proposal-unresolved` refusal, naming everything the operator must
// resolve at a source before the run is put again.
pub(crate) fn unresolved_refusal(unresolved: &[String]) -> Error {
    let listed: Vec<String> = unresolved.iter().map(|item| format!("- {item}")).collect();
    Error::bad_request(
        "proposal-unresolved",
        format!(
            "the sources leave the proposal unresolved, so nothing was staged or saved:\n{}",
            listed.join("\n")
        ),
    )
}

/// The sources one run proposes from, and the target it proposes for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct SpecifyInput {
    /// Sources in declaration order, which reconciliation preserves for
    /// stable requirement numbering.
    pub sources: Vec<SourceConfig>,
    /// The target whose repository the specification lives in; a run
    /// naming none is refused.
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
    /// Returns whether `value` is spelled as a source [`name`](Self::name).
    ///
    /// A name is lowercase kebab-case, which no [`AdapterRef`] is.
    #[must_use]
    pub fn is_name(value: &str) -> bool {
        is_kebab(value)
    }

    // The one place an operator root meets the guest preopen.
    fn into_bound(self) -> Result<Bound, Error> {
        let Self {
            name,
            adapter,
            content,
            mut repository,
            digest,
            rank,
            scope,
        } = self;
        if !Self::is_name(&name) {
            return Err(bad_request!("source `{name}` is not a kebab-case name"));
        }
        if let Some(repository) = &mut repository {
            repository.prepare_identity(&name)?;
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
                let Ok(within_repository) = preopen_path(&relative) else {
                    return Err(bad_request!(
                        "source `{name}`: path `{relative}` must lie within the repository"
                    ));
                };
                let checkout = vcs::source_checkout(&name);
                let root = if within_repository == Path::new(".") {
                    checkout
                } else {
                    format!("{checkout}/{}", within_repository.display())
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
/// Read against an existing specification alone: a new target is drafted from what its
/// sources state whatever their scope.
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

impl SourceRepository {
    // The locator becomes part of the target's specification, not just an
    // address the VCS capability dials. Git saves the latter as remote.origin.url,
    // so discard a potential HTTP token before either sees it.
    fn prepare_identity(&mut self, source: &str) -> Result<(), Error> {
        let url = self.url.trim();
        let refusal = || {
            bad_request!(
                "source `{source}` needs a repository identity without credentials, query, fragment, or markup"
            )
        };
        if url.contains(['?', '#', '`', '\\']) || url.chars().any(char::is_control) {
            return Err(refusal());
        }
        if let Some((scheme, rest)) = url.split_once("://") {
            let authority = rest.split('/').next().unwrap_or_default();
            if let Some((user, host)) = authority.rsplit_once('@') {
                if host.is_empty() || user.contains([':', '@']) {
                    return Err(refusal());
                }
                if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
                    self.url = format!("{scheme}://{host}{}", &rest[authority.len()..]);
                    tracing::warn!(%source, "ignoring the HTTP repository login; configure Git credentials on the host if this source requires authentication");
                } else if !["ssh", "git+ssh", "ssh+git"]
                    .iter()
                    .any(|s| scheme.eq_ignore_ascii_case(s))
                {
                    return Err(refusal());
                }
            }
        }
        Ok(())
    }
}

/// What a successful [`specify`] proposed.
#[derive(Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub struct SpecifyOutput {
    /// The target the proposal is for.
    pub target: String,
    /// The target's result branch, `emery/<target>`.
    pub branch: String,
    /// The commit the proposal was drafted over: for a new target, the
    /// first commit the run gave its repository.
    pub base: String,
    /// Where the result branch stood; absent before it exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// The id of the staged proposal; absent when the sources change nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proposal: Option<String>,
    /// Each record the proposal adds, changes, or retires against the base; empty when nothing is staged.
    pub changes: Summary,
    /// The sources read from a repository, in declaration order, each at the
    /// commit its revision resolved to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<RepositorySource>,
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
    // Binds every source, refusing a malformed or repeated name, one named
    // `baseline`, and adapter references no run can load together, before
    // anything loads.
    pub(crate) fn all(sources: Vec<SourceConfig>) -> Result<Vec<Self>, Error> {
        if sources.is_empty() {
            return Err(Error::bad_request("specify-source-required", "no sources"));
        }

        let mut names = BTreeSet::new();
        let mut bound = Vec::with_capacity(sources.len());
        for source in sources {
            let entry = source.into_bound()?;
            if entry.input.name == BASELINE {
                return Err(bad_request!(
                    "source `{BASELINE}` is the current specification's own name; name the \
                     source otherwise"
                ));
            }
            if !names.insert(entry.input.name.clone()) {
                return Err(bad_request!("source `{}` appears twice", entry.input.name));
            }
            bound.push(entry);
        }
        Self::adapters(&bound)?;

        Ok(bound)
    }

    fn adapters(bound: &[Self]) -> Result<SourceAdapters<'_>, Error> {
        SourceAdapters::new(bound.iter().map(|source| (&source.adapter, source.digest.as_deref())))
    }

    // The name the run binds the source under.
    fn name(&self) -> &str {
        &self.input.name
    }

    // Loads every source's adapter, reads each repository source in a
    // working copy that lasts the extraction, and extracts every source at
    // once; the first failure ends the run and the copies go whether or not
    // extraction succeeded. A `contract` claim is then refused, since no run
    // authors a contract yet.
    pub(crate) async fn extract_all(bound: &[Self]) -> Result<Extracted, Error> {
        let loaded = Self::adapters(bound)?.load().await?;
        let checkouts = Checkouts::prepare(bound).await?;
        let extracted =
            future::try_join_all(bound.iter().map(|source| source.extract(&loaded))).await;
        let removed = checkouts.remove().await;
        let extracts = extracted?;
        let repositories = removed?;

        let definitions = definitions(&extracts)?;
        if !definitions.is_empty() {
            return Err(unresolved_refusal(&definitions));
        }
        Ok(Extracted {
            extracts,
            repositories,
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
// with; a source read whole retires what it falls silent on.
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
