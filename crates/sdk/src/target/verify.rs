//! Verifies a candidate: the adapter's code decides what it can, code compares
//! each replay with its recorded example, and a model reads only the rest.

use std::fmt::{self, Display, Formatter};

use emery_adapter::spec::{Contract, ContractId, Example, Observed, ScenarioId};
use emery_adapter::target::{Assignment, Check, Judged, Provenance, Status, Verdict};
use emery_prose::Doc;
use omnia_sdk::model::Question;
use omnia_sdk::{Error, bad_request, server_error};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{VERIFY_TURN, VerifyContext, assignment, granted};
use crate::{VERIFY, prompt, reference};

/// One result for an ordinary obligation: a record, or a scenario of one, and how its check ended.
///
/// The adapter's code hands its own to [`Decided::check`], and a model
/// answers the obligations code left in the same shape. Neither says who
/// decided it or replays an example: [`verify`](fn@verify) records the
/// [`Provenance`] of each, and compares each replay in code.
///
/// Unknown fields are rejected during deserialisation.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Judgement {
    /// What the check is, for a person to read.
    pub name: String,
    /// The id of the record it judges, `REQ-NNN`, `ADR-NNN`, or `CON-NNN`.
    pub obligation: String,
    /// The id of the scenario of that requirement it exercises, `SCN-NNN`,
    /// absent when it exercises none in particular.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<ScenarioId>,
    /// The ids of the contracts, `CON-NNN`, the check shows the requirement
    /// it judges honours; empty when it shows none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contracts: Vec<ContractId>,
    /// The command run.
    pub command: String,
    /// How the check ended: `skipped` where it did not run, `unsupported`
    /// where it could not judge the definition.
    pub status: Status,
    /// The tail of the command's output.
    pub output: String,
}

impl Judgement {
    fn checked(self, provenance: Provenance) -> Check {
        Check {
            name: self.name,
            obligation: self.obligation,
            scenario: self.scenario,
            contracts: self.contracts,
            example: None,
            command: self.command,
            status: self.status,
            provenance,
            output: self.output,
        }
    }
}

/// One recorded example the verification must replay, read through [`Contract::example`].
///
/// [`VerifyContext::replays`] lists them. The adapter starts the candidate
/// from the example's `given` state, sends its `when`, and hands what
/// followed to [`Decided::observed`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replay<'a> {
    /// The id of the requirement the example is of, `REQ-NNN`.
    pub requirement: &'a str,
    /// The contract holding the example, whose id names it.
    pub contract: &'a Contract,
    /// The example.
    pub example: Example,
}

// Each replay `assignment` needs, in its order, with the example read where
// it is well formed.
pub fn replays(assignment: &Assignment) -> impl Iterator<Item = Replay<'_>> {
    assignment.judged().into_iter().filter_map(|judged| {
        let contract = assignment.example(judged.example?)?;
        let example = contract.example().ok().flatten()?;
        Some(Replay {
            requirement: judged.id,
            contract,
            example,
        })
    })
}

/// What the adapter's code decided before any model turn.
///
/// It holds a [`Judgement`] per ordinary obligation code decided, from a
/// rule or what a command answered, and what each replay observed.
/// [`verify`](fn@verify) marks each as the adapter code's
/// ([`Provenance::Code`]). A model reads only what it leaves.
///
/// # Examples
///
/// ```
/// use emery_sdk::spec::{Observed, Response};
/// use emery_sdk::target::{Decided, Judgement, Status};
///
/// let decided = Decided::new()
///     .check(Judgement {
///         name: "count two".into(),
///         obligation: "REQ-002".into(),
///         scenario: Some("SCN-001".into()),
///         contracts: Vec::new(),
///         command: "npm test".into(),
///         status: Status::Passed,
///         output: "ok".into(),
///     })
///     .observed(
///         "CON-001",
///         "GET /orders/export/json",
///         Observed {
///             response: Some(Response {
///                 status: 200,
///                 headers: Default::default(),
///                 body: Some(emery_sdk::serde_json::json!({"orderCount": 2})),
///             }),
///             ..Observed::default()
///         },
///     )
///     .skipped("CON-002", "replay not run", "no message broker is reachable");
/// # let _ = decided;
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decided {
    checks: Vec<Judgement>,
    replays: Vec<Replayed>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Replayed {
    example: String,
    command: String,
    observed: Result<Observed, String>,
}

impl Decided {
    /// Returns an empty decision: code decided nothing and observed no replay.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the result of an ordinary obligation the adapter's code decided.
    #[must_use]
    pub fn check(mut self, judgement: Judgement) -> Self {
        self.checks.push(judgement);
        self
    }

    /// Adds what followed the replay of the recorded example `example`, run as `command`.
    ///
    /// [`verify`](fn@verify) compares it with the example through
    /// [`Example::mismatches`]: the replay passes only where it matches.
    #[must_use]
    pub fn observed(
        mut self, example: impl Into<String>, command: impl Into<String>, observed: Observed,
    ) -> Self {
        self.replays.push(Replayed {
            example: example.into(),
            command: command.into(),
            observed: Ok(observed),
        });
        self
    }

    /// Adds a replay of `example` the adapter's code could not run, and why.
    ///
    /// The replay is `skipped`, which fails the verdict.
    #[must_use]
    pub fn skipped(
        mut self, example: impl Into<String>, command: impl Into<String>, reason: impl Into<String>,
    ) -> Self {
        self.replays.push(Replayed {
            example: example.into(),
            command: command.into(),
            observed: Err(reason.into()),
        });
        self
    }
}

// The model's answer: a result per ordinary obligation it was left, in the
// shape the adapter's code decides its own.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[schemars(title = "Emery verification reading")]
struct Reading {
    // Every check the model ran, or meant to run and did not.
    checks: Vec<Judgement>,
}

/// Verifies the tree of `ctx` against its assignment, without changing it: code first, then a model for the rest.
///
/// The verdict holds three kinds of check, each with its [`Provenance`]:
///
/// - each of `decided`'s [`Judgement`]s, the adapter code's;
/// - one replay of each recorded example the assignment
///   [`judged`](Assignment::judged) lists, the adapter code's too: what
///   `decided` observed compared with the example through
///   [`Example::mismatches`], `passed` where it matches and `failed` naming
///   each mismatch where it does not, `skipped` with the reason where code
///   could not run it, and `skipped` where `decided` holds nothing for it;
/// - a model's reading of each ordinary obligation no decided check
///   [`judges`](Check::judges), and nothing else.
///
/// Where code decides every ordinary obligation, no model turn is put. A
/// model is never asked for a replay, and never answers an obligation code
/// decided, a failed one included.
///
/// The model's turn runs under `docs`' `verify.md`. It lends
/// `ctx.workspace` with the [`Grant::union`](super::Grant::union) of `ctx`'s
/// [`grants`](VerifyContext::grants) so the model can run the prompt's
/// checks in its shell, and serves `docs` through `list_docs` and
/// `read_doc`. It carries no tool that writes the tree. The brief lists
/// only the obligations left to it, and asks for one [`Judgement`] per
/// check, a check that did not run reported as [`Status::Skipped`]. Each
/// answer is held to [`Verdict::findings`], and refused where a check
/// judges an obligation code decided, even in part, or a record every
/// obligation of which code decided; the findings go back for correction
/// until an answer passes or the round limit is reached. A further check of
/// one of the assignment's records, such as one it retires and lists no
/// obligation of, is kept as answered. A missing, failed, or skipped result is no
/// finding, and is the caller's to judge with [`Verdict::unmet`], since a
/// model asked for a result it did not report would be pushed to invent one.
///
/// `check` then reads the whole verdict once, beside the tree, for the
/// adapter's own rules (use `|_| Ok(Vec::new())` when it has none), with or
/// without a turn. What it finds is never put to the model, which could not
/// change the tree to answer it: any finding ends the call refused, one
/// line each.
///
/// # Errors
///
/// - Returns [`ErrorKind::BadRequest`](crate::ErrorKind::BadRequest) when the model rejects the request or
///   produces no valid answer within the round limit or time budget, or
///   when `check` answers any finding.
/// - Returns [`ErrorKind::ServerError`](crate::ErrorKind::ServerError) before any turn when `docs` lacks
///   `verify.md`, `ctx`'s [`grants`](VerifyContext::grants) have
///   [`findings`](super::Grant::findings), a decided check or replay breaks
///   [`Verdict::findings`], such as one naming no command, or `decided`
///   observes an example the assignment needs no replay of, or one example
///   twice.
/// - Returns [`ErrorKind::BadGateway`](crate::ErrorKind::BadGateway) when a model tool or transport fails.
/// - Returns the [`Error`] returned by `check`.
pub async fn verify(
    ctx: &VerifyContext, docs: &[Doc], decided: Decided,
    check: impl FnOnce(&Verdict) -> Result<Vec<String>, Error>,
) -> Result<Verdict, Error> {
    let assignment = &ctx.assignment;
    let question = granted(
        Question::<Reading>::new(VERIFY_TURN)
            .system(prompt(docs, VERIFY)?)
            .tools(reference::tools())
            .workspace(&ctx.workspace),
        &ctx.grants,
    )?;

    // what the adapter's code decided and observed, held to the gate before any turn
    let (replays, ordinary): (Vec<Judged<'_>>, Vec<Judged<'_>>) =
        assignment.judged().into_iter().partition(|required| required.example.is_some());
    let mut coded = Verdict {
        checks: decided
            .checks
            .into_iter()
            .map(|judgement| judgement.checked(Provenance::Code))
            .collect(),
    };
    let decided_checks = coded.checks.len();
    coded.checks.extend(replayed(assignment, &replays, decided.replays)?);
    let findings = coded.findings(assignment);
    if !findings.is_empty() {
        return Err(server_error!(
            "the adapter's decided checks break the verdict gate:\n{}",
            findings.join("\n")
        ));
    }

    // what code left to the model's reading
    let (settled, left): (Vec<Judged<'_>>, Vec<Judged<'_>>) =
        ordinary.into_iter().partition(|required| {
            coded.checks[..decided_checks].iter().any(|check| check.judges(required))
        });
    tracing::info!(
        proposal = %assignment.proposal,
        decided = decided_checks,
        replays = replays.len(),
        left = left.len(),
        "verifying"
    );

    let mut verdict = coded;
    if !left.is_empty() {
        let brief = Brief {
            adapter_id: &ctx.adapter_id,
            assignment,
            left: &left,
            decided: !settled.is_empty() || !replays.is_empty(),
        };
        let tools = reference::serve(docs, &[], VERIFY_TURN, None);
        let reading = question
            .ask(brief.to_string(), Some(tools), |answer| {
                let findings = reading_findings(assignment, answer, &left, &settled);
                if findings.is_empty() {
                    return Ok(());
                }
                tracing::debug!(?findings, "candidate rejected");
                Err(findings)
            })
            .await?
            .map_err(Error::from)?;
        verdict.checks.extend(
            reading.checks.into_iter().map(|judgement| judgement.checked(Provenance::Model)),
        );
    }

    // the adapter's own rules, over the whole verdict and the tree
    let refusals = check(&verdict)?;
    if !refusals.is_empty() {
        return Err(bad_request!(
            "the adapter's checks refuse the tree the verdict judged:\n{}",
            refusals.join("\n")
        ));
    }

    let unmet = verdict.unmet(assignment);
    tracing::info!(checks = verdict.checks.len(), unmet = unmet.len(), "verified");
    tracing::debug!(?unmet, "what the verdict leaves unmet");

    Ok(verdict)
}

// One check per replay in `needed`, in its order, each compared in code with
// what `replays` observed. An observation of no needed replay, or a second
// of one, is the adapter's defect.
fn replayed(
    assignment: &Assignment, needed: &[Judged<'_>], mut replays: Vec<Replayed>,
) -> Result<Vec<Check>, Error> {
    let mut defects = Vec::new();
    for (index, replay) in replays.iter().enumerate() {
        if !needed.iter().any(|required| required.example == Some(replay.example.as_str())) {
            defects.push(format!(
                "- `{}` is no recorded example the assignment needs replayed",
                replay.example
            ));
        } else if replays[..index].iter().any(|earlier| earlier.example == replay.example) {
            defects.push(format!("- `{}` is observed more than once", replay.example));
        }
    }
    if !defects.is_empty() {
        return Err(server_error!(
            "the adapter's replays break the verdict gate:\n{}",
            defects.join("\n")
        ));
    }

    let mut checks = Vec::new();
    for required in needed {
        let Some(id) = required.example else { continue };
        let contract = assignment.example(id);
        let name = contract.map_or_else(|| id.to_owned(), |contract| contract.name.clone());
        let taken =
            replays.iter().position(|replay| replay.example == id).map(|at| replays.remove(at));
        let (command, status, output) = match (taken, contract.map(Contract::example)) {
            (_, Some(Err(malformed))) => {
                ("not replayed".to_owned(), Status::Skipped, malformed.to_string())
            }
            (None, _) => (
                "not replayed".to_owned(),
                Status::Skipped,
                format!("the adapter's code observed no replay of `{id}`"),
            ),
            (Some(replay), example) => match (replay.observed, example) {
                (Err(reason), _) => (replay.command, Status::Skipped, reason),
                (Ok(observed), Some(Ok(Some(example)))) => {
                    let mismatches = example.mismatches(&observed);
                    if mismatches.is_empty() {
                        (replay.command, Status::Passed, "observed as recorded".to_owned())
                    } else {
                        (replay.command, Status::Failed, mismatches.join("; "))
                    }
                }
                (Ok(_), _) => (
                    replay.command,
                    Status::Skipped,
                    format!("`{id}` holds no recorded example to compare with"),
                ),
            },
        };
        checks.push(Check {
            name,
            obligation: required.id.to_owned(),
            scenario: None,
            contracts: Vec::new(),
            example: Some(id.to_owned()),
            command,
            status,
            provenance: Provenance::Code,
            output,
        });
    }
    Ok(checks)
}

// Why the model's answer is refused: the verdict gate, and each check that
// judges an obligation code decided, even in part, or names a record every
// obligation of which code decided. A check of a record with no obligation
// listed, such as a retired decision, stands as the gate alone would have
// it, so a failed one still fails the verdict.
fn reading_findings(
    assignment: &Assignment, answer: &Reading, left: &[Judged<'_>], settled: &[Judged<'_>],
) -> Vec<String> {
    let reading = Verdict {
        checks: answer
            .checks
            .iter()
            .cloned()
            .map(|judgement| judgement.checked(Provenance::Model))
            .collect(),
    };
    let mut findings = reading.findings(assignment);
    let ids: Vec<&str> = assignment.obligations().collect();
    for (index, check) in reading.checks.iter().enumerate() {
        if !ids.contains(&check.obligation.as_str())
            || assignment.example(&check.obligation).is_some()
        {
            continue;
        }
        let label = if check.name.trim().is_empty() {
            format!("check {}", index + 1)
        } else {
            format!("check `{}`", check.name)
        };
        if let Some(required) = settled.iter().find(|required| check.judges(required)) {
            findings.push(format!(
                "- {label} judges {required}, which the adapter's code decided; answer only the \
                 records listed"
            ));
        } else if settled.iter().any(|required| required.id == check.obligation)
            && !left.iter().any(|required| required.id == check.obligation)
        {
            findings.push(format!(
                "- {label} judges `{}`, which the adapter's code decided; answer only the \
                 records listed",
                check.obligation
            ));
        }
    }
    findings
}

// The user turn of a verification's reading. The lend carries the root, so
// the brief never names it.
struct Brief<'a> {
    adapter_id: &'a str,
    assignment: &'a Assignment,
    left: &'a [Judged<'a>],
    decided: bool,
}

impl Display for Brief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let assignment = self.assignment;
        write!(
            f,
            "Verify proposal `{proposal}`, bound to adapter `{adapter}`.\n\n\
             `$WORKSPACE` is a clean copy of the candidate commit, lent with the shell for the \
             checks to run in. {base} You cannot change it: this call has no tool that writes \
             it, and the engine refuses the verdict when any file the commit tracks differs \
             after this turn. What the checks write beyond those, such as build output, is \
             discarded with the tree. A needed repair is not yours to make: report the check as \
             failed.\n\n\
             Run the checks the prompt names, and probe each record below as its scenarios \
             state it. {}",
            assignment::judged(self.left),
            proposal = assignment.proposal,
            adapter = self.adapter_id,
            base = assignment::candidate(assignment),
        )?;
        if self.decided {
            f.write_str(
                " The adapter's code decided every other record the assignment needs judged, and \
                 replays its recorded examples: a check of any of those is refused, so answer \
                 only the records listed.",
            )?;
        }
        f.write_str("\n\n")?;
        if self.left.iter().any(|item| item.contract.is_some()) {
            f.write_str(
                "A scenario listed against a contract needs a check that names that contract in \
                 `contracts`, showing the scenario's behaviour honours the contract's definition. \
                 Take every expected value from the definition and the scenario, never from the \
                 code under test: a check of the definition alone, or one whose expectation is \
                 read back from the implementation, proves nothing. Where a scenario contradicts \
                 a contract, report its check `failed`, naming both in its `output`, and change \
                 neither. Where you cannot test a contract's definition itself, report that \
                 contract's check `unsupported`, naming in its `output` what you cannot check; it \
                 fails with a blank `output`, and stands only when every scenario listed against \
                 that contract has a passing check naming it.\n\n",
            )?;
        }
        write!(f, "{}\n\n", assignment::work(assignment))?;
        f.write_str(
            "The prompt's references are available through this call's `read_doc` tool \
             (`list_docs` enumerates them); load referenced bodies on demand.\n\n\
             Answer with one JSON object matching the reading schema: `checks` lists every check \
             you ran or meant to run. Each names the record it judges as `obligation`, the id \
             (`SCN-NNN`) of the `scenario` of that requirement it exercises where it exercises \
             one, never its position, the ids of the `contracts` it shows that requirement \
             honours, the `command` run, its `status`, and the tail of its `output`. `status` is \
             `passed` or `failed` as the command's own outcome showed, `unsupported` for a \
             contract's definition you cannot check, and `skipped` for a check you did not run; \
             a check you did not run is never `passed`. Report what ran rather than what the \
             tree should hold.",
        )
    }
}
