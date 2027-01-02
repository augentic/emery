//! Reads configured sources and reconciles their claims against a specification, record by record.
//!
//! Authoring a change ([`change::run`](crate::change::run)) binds each
//! [`SourceConfig`], extracts its claims through its source adapter, and
//! drafts the records the claims propose. Claims are matched to the
//! requirements, decisions and contracts of the specification by record,
//! every source ranked above it:
//!
//! - a requirement, decision, or contract no claim touches is carried
//!   through byte for byte;
//! - a requirement whose claims say what it states keeps its subject and
//!   statement byte for byte;
//! - any other matched requirement keeps its id, its statement and subject
//!   taken from the claims and its scenarios drafted anew, a revised
//!   scenario keeping its id;
//! - a claim matching none is added;
//! - a `retire` withdraws the requirement it matches, the scenario
//!   (`REQ-NNN/SCN-NNN`) its statement addresses, or the decision
//!   (`ADR-NNN`) or contract (`CON-NNN`) its statement names. A scenario
//!   goes alone unless a higher-ranked claim restates it. Decisions name
//!   no requirement, so none retires with one, and a contract retires only
//!   when withdrawn, never with the requirements it names;
//! - a `decision` claim clarifies a standing decision under its id, keeping
//!   its consequences, or states a new one, which may supersede a standing
//!   decision: the old one retires and the new one is added, with no
//!   consequence;
//! - a `contract` claim states a definition the replacement must honour. It
//!   revises the standing contract it states under that contract's id, or
//!   adds one. Its content is copied byte for byte, and its scope is the
//!   requirements its requirement claim ids name, `[]` being system-wide. Its
//!   name and description are those the top-ranked claims behind that content
//!   give, or the standing contract's.
//!
//! A behaviour source's `call` claim whose query names stored columns is
//! evidence for a decision: code reads each table and the columns it
//! names, and the decision a draft makes of them keeps every one.
//! Reconciliation reads none.
//!
//! An `endpoint` or `type` claim is evidence of what a source does and binds
//! nothing. Silence retires nothing, except under a behaviour source
//! configured with [`Scope::Whole`], for the stems its requirement claims
//! cover.

mod basis;
mod contracts;
mod decisions;
mod reconcile;
mod scenarios;
mod sections;
mod shape;
mod spec;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::is_kebab;
pub use emery_adapter::source::SourceContent;
use emery_adapter::source::{
    self as source_adapter, ClaimKind, Evidence, SourceInput, SourceKind, SourceMetadata,
};
use emery_adapter::spec::{Contract, Requirement, Specification};
use futures::future;
use omnia_sdk::{Error, bad_request, server_error};
use serde::{Deserialize, Serialize};

use self::basis::BASELINE;
pub(crate) use self::basis::GroupingBrief;
#[cfg(test)]
pub(crate) use self::contracts::ContractBrief;
use self::contracts::{Coverage, Definitions};
#[cfg(test)]
pub(crate) use self::decisions::DecisionBrief;
use self::decisions::{Intents, Observed};
use self::reconcile::{ChangeSet, Class};
use self::scenarios::Withdrawn;
use self::spec::Redraft;
pub use self::spec::SPEC_CHUNK;
pub(crate) use self::spec::SpecBrief;
use crate::adapter::{AdapterRef, Loaded, SourceAdapters};
use crate::blueprint::Record;
pub use crate::blueprint::{Change, Operation, Summary};
use crate::brief::Brief;
use crate::id::Key;
pub use crate::id::{BadId, ReqId};
use crate::vcs::{SourceClone, WorkingCopy};
use crate::{Rank, preopen_path, vcs};

// The explanation kept beside drafted records: the claims behind each record
// a draft adds, changes, or retires, by record id. A citation explains; it
// binds nothing.
pub(crate) type Citations = BTreeMap<String, Vec<Cited>>;

// A claim cited by a record a draft touches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cited {
    // The name of the source the claim was extracted from.
    pub source: String,
    // The claim id within that source.
    pub claim: String,
    // Where in the source the claim anchors, in the claim `path` grammar
    // (`src/orders.ts#L12-L34`), when the claim carries one.
    pub path: Option<String>,
}

impl Display for Cited {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.source, self.claim)
    }
}

// The proposed records and what explains each record they touched.
pub(crate) struct Drafted {
    pub(crate) proposed: Specification,
    pub(crate) citations: Citations,
}

/// Opens a `proposal-unresolved` refusal of edits outside the records being reconciled.
pub const OUTSIDE_CONFLICTS: &str = "reconciliation only changes conflicting records";

// Drafts the records `extracts` propose over `all`, adding requirements,
// decisions and contracts under placeholders. The scenario, decision and
// contract turns run together; a refusal names everything unresolved at
// once.
pub(crate) async fn draft(
    all: &Specification, bootstrap: bool, extracts: &[Extract],
    conflicts: Option<&BTreeSet<String>>,
) -> Result<Drafted, Error> {
    let selected = conflicts.map(|ids| conflicting(all, extracts, ids)).transpose()?;
    let base = selected.as_ref().unwrap_or(all);
    let observed = if conflicts.is_none() { Observed::all(extracts) } else { Vec::new() };
    let mut intents = Intents::of(extracts, &observed, &base.decisions)?;
    let mut definitions = Definitions::of(extracts, &base.contracts)?;

    // the requirements, each claim matched to what it lands on
    let standing = (!bootstrap).then_some(base.requirements.as_slice());
    let grouping = GroupingBrief::new(extracts, standing)?;
    let withdrawn = Withdrawn::of(extracts, standing)?;
    let bases = grouping.derive().await?;
    let mut change_set = ChangeSet::derive(&base.requirements, bases)?;
    change_set.touch(withdrawn.parents());
    if conflicts.is_none() {
        change_set.retire_by_scope(extracts);
    } else {
        let added: Vec<_> = change_set
            .changes
            .iter()
            .filter(|change| change.class == Class::Added)
            .flat_map(|change| change.stated.iter().copied())
            .collect();
        if !added.is_empty() {
            return Err(outside(&added));
        }
    }
    let ChangeSet {
        changes,
        drafted,
        mut unresolved,
    } = change_set;
    unresolved.append(&mut intents.unresolved);
    unresolved.append(&mut definitions.unresolved);

    // the scenarios, the decisions and the contracts, drafted together
    let drafted_by_id: BTreeMap<Key<ReqId>, &basis::Basis<'_>> =
        drafted.iter().map(|basis| (basis.id, basis)).collect();
    let chunks = SpecBrief::chunked(extracts, &drafted, bootstrap, &withdrawn);
    let decision_brief = intents.brief(&base.decisions);
    let contract_brief = definitions.brief(&base.contracts);
    let (drafts, edits, statements) = future::try_join3(
        future::try_join_all(chunks.into_iter().map(Brief::judge)),
        judged(decision_brief),
        judged(contract_brief),
    )
    .await?;
    let Proposed {
        requirements: proposed,
        retired,
        mut citations,
    } = Proposed::of(
        extracts,
        &changes,
        &drafted_by_id,
        drafts.into_iter().flatten().collect(),
        &withdrawn,
        &mut unresolved,
    )?;

    // the design, then the contracts, none naming a requirement the change
    // retires
    let decisions = intents.assemble(&base.decisions, edits, &mut citations, &mut unresolved)?;
    let proposed = combined(&all.requirements, proposed, conflicts)?;
    let coverage = Coverage::of(&changes, &proposed)?;
    let contracts = definitions.assemble(
        &base.contracts,
        statements,
        &coverage,
        &mut citations,
        &mut unresolved,
    )?;
    let contracts = combined(&all.contracts, contracts, conflicts)?;
    let decisions = combined(&all.decisions, decisions, conflicts)?;
    unresolved.extend(orphaned(&contracts, &retired)?);
    if !unresolved.is_empty() {
        return Err(unresolved_refusal(&unresolved));
    }

    Ok(Drafted {
        proposed: Specification {
            requirements: proposed,
            decisions,
            contracts,
        },
        citations,
    })
}

// Only the conflicting records may enter a model turn. An explicit
// withdrawal or a known subject outside that set is not a new claim.
fn conflicting(
    all: &Specification, extracts: &[Extract], ids: &BTreeSet<String>,
) -> Result<Specification, Error> {
    let mut selected = all.clone();
    selected.requirements.retain(|r| ids.contains(&r.id));
    selected.decisions.retain(|r| ids.contains(&r.id));
    selected.contracts.retain(|r| ids.contains(&r.id));
    let mut other = BTreeSet::new();
    for claim in extracts.iter().flat_map(|extract| &extract.evidence.claims) {
        let Ok(addressed) = claim.withdrawn_records() else { continue };
        if !addressed.is_empty() {
            for name in addressed {
                let id = name.split_once('/').map_or(name.as_str(), |(id, _)| id);
                if !ids.contains(id) {
                    other.insert(id.to_owned());
                }
            }
            continue;
        }
        let no_target = match claim.kind {
            ClaimKind::Decision => selected.decisions.is_empty(),
            ClaimKind::Contract => selected.contracts.is_empty(),
            ClaimKind::Requirement => selected.requirements.is_empty(),
            _ => false,
        };
        let subject = match claim.kind {
            ClaimKind::Requirement | ClaimKind::Retire => claim.id.as_deref(),
            ClaimKind::Criterion => claim.id.as_deref().and_then(|id| {
                basis::owner(id, all.requirements.iter().map(|r| r.subject.as_str()))
            }),
            _ => None,
        };
        let mut known = false;
        for record in &all.requirements {
            if Some(record.subject.as_str()) == subject && !ids.contains(&record.id) {
                other.insert(record.id.clone());
                known = true;
            }
        }
        if no_target && !known {
            other.insert(claim.id.clone().unwrap_or_else(|| claim.kind.to_string()));
        }
    }
    if !other.is_empty() {
        return Err(outside(&other.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    Ok(selected)
}

// Put untouched records back in document order before checking links and
// resolving contract coverage. A draft cannot add work in reconciliation.
fn combined<R: Record>(
    all: &[R], drafted: Vec<R>, conflicts: Option<&BTreeSet<String>>,
) -> Result<Vec<R>, Error> {
    let Some(ids) = conflicts else { return Ok(drafted) };
    let extras: Vec<_> = drafted.iter().filter(|r| !ids.contains(r.id())).map(Record::id).collect();
    if !extras.is_empty() {
        return Err(outside(&extras));
    }
    Ok(all
        .iter()
        .filter_map(|record| {
            if ids.contains(record.id()) {
                drafted.iter().find(|r| r.id() == record.id())
            } else {
                Some(record)
            }
        })
        .cloned()
        .collect())
}

fn outside(records: &[&str]) -> Error {
    Error::bad_request(
        "proposal-unresolved",
        format!("{OUTSIDE_CONFLICTS}; outside this set: {}", records.join(", ")),
    )
}

async fn judged<B: Brief>(brief: Option<B>) -> Result<B::Output, Error>
where
    B::Output: Default,
{
    match brief {
        Some(brief) => brief.judge().await,
        None => Ok(B::Output::default()),
    }
}

// A contract names the requirements it applies to, so a requirement a
// proposed contract names cannot retire: dropping the link would widen the
// contract unseen. Each such retirement is a gap the operator resolves by
// stating the contract without it, or by withdrawing the contract.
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
                "`{}` ({}) names `{id}`, which {} retires; state the contract without it, or \
                 withdraw the contract",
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
    // takes the scenarios `drafts` hold under its id; one only a scenario
    // withdrawal changes is the base's but for its scenarios. Each
    // withdrawal that wins then removes its scenario. A scenario stating no
    // evidenced outcome, a stated default no remaining scenario shows, and a
    // requirement left with no scenario are gaps, added to `unresolved`.
    fn of(
        extracts: &[Extract], changes: &[reconcile::Change<'_>],
        drafted: &BTreeMap<Key<ReqId>, &basis::Basis<'_>>,
        mut drafts: BTreeMap<Key<ReqId>, Redraft>, withdrawn: &Withdrawn<'_>,
        unresolved: &mut Vec<String>,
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
                Class::Changed if !drafted.contains_key(&change.id) => {
                    let mut requirement = change.base.cloned().ok_or_else(|| {
                        server_error!("changed requirement {} has no base", change.id)
                    })?;
                    let no = BTreeMap::new();
                    let cited =
                        withdrawn.apply(change.id, &mut requirement.scenarios, &no, unresolved)?;
                    proposed.push(
                        requirement,
                        change.sources.iter().cloned().chain(cited),
                        unresolved,
                    );
                }
                Class::Added | Class::Changed => {
                    let basis = drafted.get(&change.id).ok_or_else(|| {
                        server_error!("requirement {} was not drafted", change.id)
                    })?;
                    let Redraft {
                        mut scenarios,
                        restated,
                    } = drafts.remove(&change.id).ok_or_else(|| {
                        server_error!("requirement {} has no scenarios", change.id)
                    })?;
                    let cited =
                        withdrawn.apply(change.id, &mut scenarios, &restated, unresolved)?;
                    for scenario in &scenarios {
                        if scenario.then.iter().any(|outcome| spec::unknown(outcome)) {
                            unresolved.push(format!(
                                "`{}` ({}): scenario `{}` states no outcome a source \
                                 evidences; bind a source that states it",
                                basis.subject, change.id, scenario.id
                            ));
                        }
                    }
                    unresolved.extend(spec::unshown_defaults(extracts, basis, &scenarios));
                    let statement = basis.statement().ok_or_else(|| {
                        server_error!("requirement {} was drafted with no statement", change.id)
                    })?;
                    let requirement = Requirement {
                        id: change.id.to_string(),
                        subject: basis.subject.to_owned(),
                        statement: statement.to_owned(),
                        scenarios,
                    };
                    proposed.push(
                        requirement,
                        change.sources.iter().cloned().chain(cited),
                        unresolved,
                    );
                }
            }
        }
        Ok(proposed)
    }

    // Adds `requirement`, cited by `sources` each once; a requirement left
    // with no scenario is a gap, since a requirement keeps at least one.
    fn push(
        &mut self, requirement: Requirement, sources: impl Iterator<Item = Cited>,
        unresolved: &mut Vec<String>,
    ) {
        if requirement.scenarios.is_empty() {
            unresolved.push(format!(
                "`{}` ({}): the withdrawals leave it no scenario, and a requirement keeps at least \
                 one; withdraw the requirement, or state a scenario it keeps",
                requirement.subject, requirement.id
            ));
        }
        let mut cited: Vec<Cited> = Vec::new();
        for source in sources {
            if !cited.contains(&source) {
                cited.push(source);
            }
        }
        self.citations.insert(requirement.id.clone(), cited);
        self.requirements.push(requirement);
    }
}

// The `proposal-unresolved` refusal, naming everything the operator must
// resolve at a source before the run is put again.
pub(crate) fn unresolved_refusal(unresolved: &[String]) -> Error {
    let listed: Vec<String> = unresolved.iter().map(|item| format!("- {item}")).collect();
    Error::bad_request(
        "proposal-unresolved",
        format!(
            "the sources leave the proposal unresolved, so nothing was saved:\n{}",
            listed.join("\n")
        ),
    )
}

/// Configuration for one source a change is authored from.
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

        // spell a lent root beneath the `.` mount: the project root, or
        // `./<path>`; a repository source's path stays relative to the copy
        // it is read in, which is claimed only once the run reads it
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
                SourceContent::Workspace(within_repository.display().to_string())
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
// extract once its adapter is loaded. A repository source's input names a
// path within its repository, lent once its copy is claimed.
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
            return Err(Error::bad_request("change-source-required", "no sources"));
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
    // extraction succeeded.
    pub(crate) async fn extract_all(bound: &[Self]) -> Result<Extracted, Error> {
        let loaded = Self::adapters(bound)?.load().await?;
        let checkouts = Checkouts::prepare(bound).await?;
        let extracted = future::try_join_all(
            bound.iter().map(|source| source.extract(&loaded, checkouts.lent(source))),
        )
        .await;
        let (repositories, removed) = checkouts.remove().await;
        Ok(Extracted {
            extracts: vcs::settled(extracted, removed)?,
            repositories,
        })
    }

    #[tracing::instrument(skip_all, fields(source = %self.input.name, adapter = %self.adapter))]
    async fn extract(
        &self, loaded: &BTreeMap<AdapterRef, Loaded<SourceMetadata>>, input: Cow<'_, SourceInput>,
    ) -> Result<Extract, Error> {
        let source = &self.input.name;
        let adapter = &self.adapter;

        let Loaded { id, metadata } = loaded
            .get(adapter)
            .ok_or_else(|| server_error!("adapter `{adapter}` was not loaded"))?;
        let kind = metadata.kind;
        let rank = self.rank.unwrap_or_else(|| Rank::from(kind));
        tracing::info!(%source, adapter = %id, %kind, %rank, "extracting");
        let evidence = source_adapter::extract(id, &input).await?;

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

// The working copies the repository sources are read in, one claimed per
// source by its name, cut before extraction and removed after it.
#[derive(Default)]
struct Checkouts {
    copies: Vec<(RepositorySource, WorkingCopy)>,
}

impl Checkouts {
    // Claims every repository source's copy; a failure removes the copies
    // claimed before it.
    async fn prepare(bound: &[Bound]) -> Result<Self, Error> {
        let mut checkouts = Self::default();
        match checkouts.claim_all(bound).await {
            Ok(()) => Ok(checkouts),
            Err(error) => vcs::settled(Err(error), checkouts.remove().await.1),
        }
    }

    async fn claim_all(&mut self, bound: &[Bound]) -> Result<(), Error> {
        let mut ensured = BTreeSet::new();
        for source in bound {
            let Some(repository) = &source.repository else { continue };
            let name = source.name();
            let repo = SourceClone::new(&repository.url);
            let path = repo.path();
            if ensured.insert(path.clone()) {
                repo.ensure().await?;
            }
            let commit = repo.resolve(&repository.revision).await?;
            let copy = WorkingCopy::read(&path, &format!("source-{name}"), &commit).await?;
            tracing::info!(
                source = %name,
                repository = %repo.url(),
                revision = %repository.revision,
                %commit,
                at = %copy.path(),
                "checked out"
            );
            let read = RepositorySource {
                source: name.to_owned(),
                repository: repo.url().to_owned(),
                revision: repository.revision.clone(),
                commit,
            };
            self.copies.push((read, copy));
        }
        Ok(())
    }

    // The repository sources read, and the removal of every copy, each
    // attempted.
    async fn remove(self) -> (Vec<RepositorySource>, Result<(), Error>) {
        let (read, copies) = self.copies.into_iter().unzip();
        (read, WorkingCopy::remove_all(copies).await)
    }

    // The input `source` is lent: a repository source's path joined onto
    // the copy claimed for it, any other's as bound.
    fn lent<'a>(&self, source: &'a Bound) -> Cow<'a, SourceInput> {
        let copy = self.copies.iter().find(|(read, _)| read.source == source.name());
        let (Some((_, copy)), SourceContent::Workspace(within)) = (copy, &source.input.content)
        else {
            return Cow::Borrowed(&source.input);
        };
        let root = if within == "." {
            copy.path().to_owned()
        } else {
            format!("{}/{within}", copy.path())
        };
        Cow::Owned(SourceInput::workspace(source.name(), root))
    }
}
