//! Script protocol for the scripted source and target adapter guests.
//!
//! The host writes `state.json` under the `script` mount before each engine
//! run; guests read it without modifying it and record dispatches and queue
//! consumption as separate files beneath per-purpose subdirectories.

use std::collections::{BTreeMap, BTreeSet};

use emery_adapter::source::{Backing, Claim, ClaimKind, Evidence, SourceInput};
use emery_adapter::target::{Assignment, Check, Failure, Outcome, Report, Status, Task, Verdict};
use omnia_sdk::{Error, ErrorKind};
use serde::{Deserialize, Serialize};

/// Combined script staged for both adapter guests.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct CombinedScript {
    /// Source-side script.
    pub source: SourceScriptState,
    /// Target-side script.
    pub target: TargetScriptState,
}

/// Directory beneath the workspace mount (`.`) holding script state and call logs.
pub const MOUNT: &str = ".emery/script";

/// Relative path of the immutable script state file beneath [`MOUNT`].
pub const STATE: &str = "state.json";
/// Directory holding one JSON file per recorded adapter dispatch beneath [`MOUNT`].
pub const CALLS_DIR: &str = "calls";
/// Directory holding build failure-queue slot markers beneath [`MOUNT`].
pub const FAILURES_DIR: &str = "failures";
/// Directory holding verify-queue slot markers beneath [`MOUNT`].
pub const VERIFIES_DIR: &str = "verifies";
/// Directory guests mark so parallel barriers can rendezvous.
pub const ARRIVED: &str = "arrived";
/// Relative path of the zone target's script beneath [`MOUNT`]; absent builds the bound table as it stands.
pub const ZONES: &str = "zones.json";
/// The file the zone target builds its lookup into, at the workspace root.
pub const LOOKUP: &str = "zones.json";

/// What the zone target builds in place of the bound table, staged under [`ZONES`].
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ZoneScript {
    /// Zones the build answers in place of the bound table's, by postcode.
    #[serde(default)]
    pub overrides: BTreeMap<String, String>,
    /// Replace the target's table as well as its lookup, to challenge the verification oracle.
    #[serde(default)]
    pub replace_table: bool,
    /// Commit LF rows and request CRLF on checkout for the candidate's table.
    #[serde(default)]
    pub convert_table: bool,
}

/// Returns the data a record's text states in its inline bound-data block, `None` where it states none.
#[must_use]
pub fn bound_data(text: &str) -> Option<&str> {
    match emery_adapter::bound::Bound::split(text) {
        Ok((_, Some(emery_adapter::bound::Bound::Inline { data, .. }))) => Some(data),
        _ => None,
    }
}

/// Returns the zone each postcode of a `postcode,zone` table names, its header row passed over.
#[must_use]
pub fn zone_rows(data: &str) -> BTreeMap<String, String> {
    data.lines()
        .skip(1)
        .filter_map(|line| line.split_once(','))
        .map(|(postcode, zone)| (postcode.trim().to_owned(), zone.trim().to_owned()))
        .collect()
}

/// Maps a source identifier onto a filesystem-safe path component.
#[must_use]
pub fn sanitise_id(id: &str) -> String {
    id.chars()
        .map(
            |ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') { ch } else { '_' }
            },
        )
        .collect()
}

/// One rendezvous barrier: every `expected` source id must arrive before any proceeds.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct RendezvousScript {
    /// Ids that must all be dispatched before any waiting dispatch continues.
    pub expected: BTreeSet<String>,
}

/// One extract outcome for JSON script state.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum EvidenceScript {
    /// Successful evidence.
    Ok(Evidence),
    /// Classified refusal or failure.
    Err(ScriptError),
}

/// One build report outcome for JSON script state.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ReportScript {
    /// Successful report.
    Ok(Report),
    /// Classified failure.
    Err(ScriptError),
}

/// One verify outcome for JSON script state.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum VerdictScript {
    /// Passing or failing verdict.
    Ok(Verdict),
    /// A complete verdict with only this assigned check replaced.
    FailCheck(Check),
    /// Classified failure.
    Err(ScriptError),
}

/// Source adapter script the host stages before a run.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct SourceScriptState {
    /// Extract outcomes keyed by source name (`SourceInput::name`).
    #[serde(default)]
    pub evidence: BTreeMap<String, EvidenceScript>,
    /// Source names whose `extract` never completes.
    #[serde(default)]
    pub held: BTreeSet<String>,
    /// Optional parallel-dispatch barrier.
    #[serde(default)]
    pub rendezvous: Option<RendezvousScript>,
}

/// Target adapter script the host stages before a run.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct TargetScriptState {
    /// Files a successful build dispatch writes inside its lent workspace.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub writes: BTreeMap<String, String>,
    /// Files a verify dispatch writes inside its lent workspace, as a
    /// verifier that changes what it judges would.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub verify_writes: BTreeMap<String, String>,
    /// The build's outcome; `None` reports every obligation covered.
    #[serde(default)]
    pub report: Option<ReportScript>,
    /// Failures queued for the build, one consumed per attempt before its
    /// report; `None` lets that attempt report.
    #[serde(default)]
    pub failures: Vec<Option<ScriptError>>,
    /// Verify outcomes, one consumed per attempt; past the end, a verdict
    /// passing every check the assignment needs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub verdicts: Vec<VerdictScript>,
}

/// Serialisable mirror of [`ErrorKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ErrorKindWire {
    /// [`ErrorKind::BadRequest`].
    BadRequest,
    /// [`ErrorKind::NotFound`].
    NotFound,
    /// [`ErrorKind::Conflict`].
    Conflict,
    /// [`ErrorKind::ServerError`].
    ServerError,
    /// [`ErrorKind::BadGateway`].
    BadGateway,
}

impl From<ErrorKind> for ErrorKindWire {
    fn from(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::BadRequest => Self::BadRequest,
            ErrorKind::NotFound => Self::NotFound,
            ErrorKind::Conflict => Self::Conflict,
            ErrorKind::BadGateway => Self::BadGateway,
            _ => Self::ServerError,
        }
    }
}

impl From<ErrorKindWire> for ErrorKind {
    fn from(kind: ErrorKindWire) -> Self {
        match kind {
            ErrorKindWire::BadRequest => Self::BadRequest,
            ErrorKindWire::NotFound => Self::NotFound,
            ErrorKindWire::Conflict => Self::Conflict,
            ErrorKindWire::ServerError => Self::ServerError,
            ErrorKindWire::BadGateway => Self::BadGateway,
        }
    }
}

/// Classified error carried across JSON test boundaries.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ScriptError {
    /// Omnia error class.
    pub kind: ErrorKindWire,
    /// Recovery code.
    pub code: String,
    /// Human-readable description.
    pub description: String,
}

impl From<&Error> for ScriptError {
    fn from(error: &Error) -> Self {
        Self {
            kind: error.kind().into(),
            code: error.code().to_owned(),
            description: error.description().to_owned(),
        }
    }
}

impl From<ScriptError> for Error {
    fn from(script: ScriptError) -> Self {
        Self::new(script.kind.into(), script.code, script.description)
    }
}

/// One recorded adapter dispatch.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "axis", rename_all = "lowercase")]
pub enum ScriptCall {
    /// A source `extract` dispatch.
    SourceExtract {
        /// Adapter guest id.
        id: String,
        /// The input the engine passed.
        input: SourceInput,
    },
    /// A target `run` dispatch for initialisation.
    TargetInit {
        /// Adapter guest id.
        id: String,
        /// Workspace root path.
        workspace: String,
    },
    /// A target `run` dispatch for a build.
    TargetBuild {
        /// Adapter guest id.
        id: String,
        /// Workspace root path.
        workspace: String,
        /// The assignment the engine put.
        assignment: Box<Assignment>,
        /// The previous attempt's failures the engine handed a repair.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        failures: Vec<Failure>,
        /// Each file the tree held when the build was dispatched, sorted, `.git` aside.
        #[serde(default)]
        held: Vec<String>,
    },
    /// A target `run` dispatch for verification.
    TargetVerify {
        /// Adapter guest id.
        id: String,
        /// Workspace root path.
        workspace: String,
        /// The assignment the engine put.
        assignment: Box<Assignment>,
    },
}

impl SourceScriptState {
    /// Resolves the scripted extraction outcome for source `name`.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] converted from [`ScriptError`] when the script refuses `name`.
    pub fn extract(&self, name: &str) -> Result<Evidence, Error> {
        match self.evidence.get(name) {
            Some(EvidenceScript::Ok(evidence)) => Ok(evidence.clone()),
            Some(EvidenceScript::Err(err)) => Err(err.clone().into()),
            None => Ok(Self::default_evidence()),
        }
    }

    /// Default evidence when nothing is scripted for a source name.
    #[must_use]
    pub fn default_evidence() -> Evidence {
        Evidence {
            claims: vec![
                Claim::new(ClaimKind::Requirement)
                    .with_id("greeting.behaviour")
                    .with_backing(Backing::Payload(
                        "GET /greeting returns the static string 'hello'.".to_owned(),
                    ))
                    .with_extra("statement", "GET /greeting returns the static string 'hello'."),
            ],
        }
    }
}

impl TargetScriptState {
    /// Resolves the `attempt`-th dispatch of `task` against this immutable script.
    ///
    /// # Errors
    ///
    /// Returns [`Error`] converted from [`ScriptError`] when the script refuses `task`.
    pub fn run_at(&self, task: &Task, attempt: usize) -> Result<Outcome, Error> {
        match task {
            Task::Init => Ok(Outcome::Initialised),
            Task::Build { assignment, .. } => {
                if let Some(Some(err)) = self.failures.get(attempt) {
                    return Err(err.clone().into());
                }
                let outcome = self.report.clone().unwrap_or_else(|| {
                    ReportScript::Ok(Report {
                        covered: assignment.obligations().map(str::to_owned).collect(),
                        written: Vec::new(),
                    })
                });
                match outcome {
                    ReportScript::Ok(report) => Ok(Outcome::Built(report)),
                    ReportScript::Err(err) => Err(err.into()),
                }
            }
            Task::Verify(assignment) => {
                let outcome = self
                    .verdicts
                    .get(attempt)
                    .cloned()
                    .unwrap_or_else(|| VerdictScript::Ok(passing(assignment)));
                match outcome {
                    VerdictScript::Ok(verdict) => Ok(Outcome::Verified(verdict)),
                    VerdictScript::FailCheck(failure) => {
                        let mut verdict = passing(assignment);
                        let check = verdict
                            .checks
                            .iter_mut()
                            .find(|check| {
                                check.obligation == failure.obligation
                                    && check.scenario == failure.scenario
                            })
                            .ok_or_else(|| {
                                omnia_sdk::server_error!(
                                    "no scripted check for `{}` scenario {:?}",
                                    failure.obligation,
                                    failure.scenario
                                )
                            })?;
                        *check = failure;
                        Ok(Outcome::Verified(verdict))
                    }
                    VerdictScript::Err(err) => Err(err.into()),
                }
            }
        }
    }
}

/// Returns a verdict with one passing check of each record or scenario `assignment` needs judged.
#[must_use]
pub fn passing(assignment: &Assignment) -> Verdict {
    Verdict {
        checks: assignment
            .judged()
            .into_iter()
            .map(|judged| Check {
                name: format!("scripted check of {judged}"),
                obligation: judged.id.to_owned(),
                scenario: judged.scenario,
                command: "scripted".to_owned(),
                status: Status::Passed,
                output: "ok".to_owned(),
            })
            .collect(),
    }
}
