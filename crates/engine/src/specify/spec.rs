//! Drafts the scenarios of the requirements a run adds or changes.
//!
//! The engine settles each requirement's id, subject, statement, and
//! trigger; the model drafts its observable scenarios, in chunks of at most
//! [`SPEC_CHUNK`] requirements, held against the run's technology
//! [`Lexicon`]. A requirement the run leaves alone is never listed, so its
//! scenarios stand as the base states them.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::source::{CLAIM_ID_REGEX, Claim, ClaimKind};
use emery_lexicon::Lexicon;
use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief::{Brief, Review};
use crate::pair::Scenario;
use crate::revision::{self, ReqId};
use crate::specify::basis::{Basis, Contributor};
use crate::specify::sections::{self, BasesSection};
use crate::specify::{Extract, shape};

/// How many requirements one `spec-draft` turn drafts at most.
///
/// A larger run is drafted in chunks, each stem kept whole where it fits
/// and smaller stems merged up to the cap, so a refused candidate costs one
/// chunk's regeneration rather than the whole draft's.
pub const SPEC_CHUNK: usize = 25;

// The outcome a scenario states where no claim evidences one: a gap the
// engine reports rather than a guess.
pub const UNKNOWN: &str = "[unknown]";

// A typed question for the scenarios of one chunk of the drafted
// requirements, beside the claims under the chunk's stems.
pub struct SpecBrief<'a> {
    extracts: &'a [Extract],
    bases: Vec<&'a Basis<'a>>,
    // Whether the run bootstraps a target, so every requirement is new.
    bootstrap: bool,
    lexicon: Lexicon,
}

impl<'a> SpecBrief<'a> {
    // Returns the briefs `bases` are drafted under, in requirement order:
    // one per chunk of at most `SPEC_CHUNK` requirements, grouped by stem —
    // a stem past the cap split, smaller ones merged up to it. Every chunk
    // holds its draft to one `Lexicon`: the fixed names, and the packages
    // the run's `call` claims spell. An empty slice yields no brief and
    // spends no turn.
    #[must_use]
    pub fn chunked(extracts: &'a [Extract], bases: &'a [Basis<'a>], bootstrap: bool) -> Vec<Self> {
        let lexicon = Lexicon::from_packages(sections::packages(extracts).into_keys());
        let mut stems: Vec<(&str, Vec<&'a Basis<'a>>)> = Vec::new();
        for basis in bases {
            let stem = basis.stem();
            match stems.iter_mut().find(|(known, _)| *known == stem) {
                Some((_, under)) => under.push(basis),
                None => stems.push((stem, vec![basis])),
            }
        }

        let mut chunks: Vec<Vec<&'a Basis<'a>>> = Vec::new();
        let mut current: Vec<&'a Basis<'a>> = Vec::new();
        for (_, under) in stems {
            if under.len() > SPEC_CHUNK {
                if !current.is_empty() {
                    chunks.push(std::mem::take(&mut current));
                }
                chunks.extend(under.chunks(SPEC_CHUNK).map(<[_]>::to_vec));
                continue;
            }
            if current.len() + under.len() > SPEC_CHUNK {
                chunks.push(std::mem::take(&mut current));
            }
            current.extend(under);
        }
        if !current.is_empty() {
            chunks.push(current);
        }

        chunks
            .into_iter()
            .map(|bases| Self {
                extracts,
                bases,
                bootstrap,
                lexicon: lexicon.clone(),
            })
            .collect()
    }
}

impl Brief for SpecBrief<'_> {
    type Answer = SpecAnswer;
    type Output = Vec<(ReqId, Vec<Scenario>)>;

    const NAME: &'static str = "spec-draft";
    const PROSE: &'static [&'static str] = &["scenarios.md", "authority.md"];

    fn tighten(&self, schema: &mut Value) -> Result<(), Error> {
        let count = self.bases.len();
        let requirements = Self::at(schema, "/properties/requirements")?;
        requirements.insert("minItems".to_owned(), json!(count));
        requirements.insert("maxItems".to_owned(), json!(count));
        let subjects = json!(self.bases.iter().map(|basis| &basis.subject).collect::<Vec<_>>());
        Self::at(schema, "/$defs/Draft/properties/subject")?.insert("enum".to_owned(), subjects);
        Self::at(schema, "/$defs/Draft/properties/scenarios")?
            .insert("minItems".to_owned(), json!(1));
        Ok(())
    }

    fn verify(&self, answer: &SpecAnswer, review: &mut Review) {
        let by_subject: BTreeMap<&str, &Basis<'_>> =
            self.bases.iter().map(|basis| (basis.subject, *basis)).collect();
        let mut seen = BTreeSet::new();
        for draft in &answer.requirements {
            let subject = draft.subject.as_str();
            if !seen.insert(subject) {
                review.note(format_args!("`{subject}` is drafted more than once"));
                continue;
            }
            let Some(basis) = by_subject.get(subject) else {
                review.note(format_args!("`{subject}` is not a requirement"));
                continue;
            };
            draft.verify(basis, &self.lexicon, review);
        }

        // requirements no draft covers
        for basis in self.bases.iter().filter(|basis| !seen.contains(basis.subject)) {
            review.note(format_args!("requirement `{}` is not drafted", basis.subject));
        }
    }

    fn into_output(self, answer: SpecAnswer) -> Result<Self::Output, Error> {
        let mut drafts: BTreeMap<String, Vec<DraftScenario>> =
            answer.requirements.into_iter().map(|draft| (draft.subject, draft.scenarios)).collect();
        self.bases
            .iter()
            .map(|basis| {
                let updates = drafts.remove(basis.subject).ok_or_else(|| {
                    server_error!("requirement `{}` was accepted without a draft", basis.subject)
                })?;
                let mut scenarios = basis.scenarios.to_vec();
                for update in updates {
                    if let Some(slot) = update.replaces.as_ref().map(|r| r.scenario) {
                        let old =
                            slot.checked_sub(1).and_then(|i| scenarios.get_mut(i)).ok_or_else(
                                || server_error!("{} has no standing scenario {slot}", basis.id),
                            )?;
                        *old = update.into();
                    } else {
                        let scenario = update.into();
                        if !scenarios.contains(&scenario) {
                            scenarios.push(scenario);
                        }
                    }
                }
                Ok((basis.id, scenarios))
            })
            .collect()
    }
}

impl Display for SpecBrief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if self.bootstrap {
            f.write_str(
                "Draft the scenarios of the requirements below, which the specification states \
                 for the first time. ",
            )?;
        } else {
            f.write_str(
                "Draft the scenarios of the requirements below, each one the change sources add \
                 to the current specification or revise in it, drafted whole. The \
                 specification's other requirements stand as they are and are not listed. ",
            )?;
        }
        f.write_str(
            "The claims listed are the ones under this chunk's stems and the detail anchored \
             beside them.\n\n",
        )?;
        let scope = Scope::of(self.extracts, &self.bases);
        sections::claims(f, self.extracts, |claim| scope.keeps(claim))?;

        write!(
            f,
            "\n## Requirements (draft one entry per subject)\n\n{bases}",
            bases = BasesSection(&self.bases)
        )
    }
}

// The claims one chunk is drafted from: every claim whose id leads with one
// of the chunk's stems — its requirements, the criteria and examples under
// them — and every unidentified claim anchored in a file one of those
// requirement claims is anchored in, the detail beside them. A criterion
// that covers a requirement is in scope under its own stem, since the claim
// it reached the requirement through may have been left out of the basis.
struct Scope<'a> {
    stems: BTreeSet<&'a str>,
    files: BTreeSet<&'a str>,
}

impl<'a> Scope<'a> {
    fn of(extracts: &'a [Extract], bases: &[&'a Basis<'a>]) -> Self {
        let stems: BTreeSet<&str> = bases
            .iter()
            .copied()
            .flat_map(|basis| {
                std::iter::once(basis.stem())
                    .chain(basis.classes.iter().flatten().map(Contributor::stem))
                    .chain(basis.criteria.iter().map(|criterion| revision::stem(&criterion.claim)))
            })
            .collect();
        let files = extracts
            .iter()
            .flat_map(|extract| &extract.evidence.claims)
            .filter(|claim| claim.kind == ClaimKind::Requirement)
            .filter(|claim| {
                claim.id.as_deref().is_some_and(|id| stems.contains(revision::stem(id)))
            })
            .filter_map(|claim| claim.path.as_deref())
            .map(shape::file)
            .collect();
        Self { stems, files }
    }

    fn keeps(&self, claim: &Claim) -> bool {
        claim.id.as_deref().map_or_else(
            || claim.path.as_deref().is_none_or(|path| self.files.contains(shape::file(path))),
            |id| self.stems.contains(revision::stem(id)),
        )
    }
}

/// The scenarios one turn drafts.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Emery spec draft")]
pub struct SpecAnswer {
    /// One draft per requirement subject, in any order.
    pub requirements: Vec<Draft>,
}

/// The drafted scenarios of one requirement.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    /// The requirement subject exactly as supplied by the engine.
    #[schemars(regex(pattern = CLAIM_ID_REGEX))]
    pub subject: String,
    /// At least one scenario.
    pub scenarios: Vec<DraftScenario>,
}

/// One observable scenario: its conditions, the action, and the outcome, each one line.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftScenario {
    /// The standing obligation and the source claim that supersedes it. Omit for an addition.
    #[serde(default)]
    replaces: Option<Replacement>,
    /// The conditions the scenario starts from, none or more.
    #[serde(default)]
    pub given: Vec<String>,
    /// The event or input that starts the scenario.
    pub when: String,
    /// What the scenario observes once it has run, or `[unknown]` where no claim evidences it.
    pub then: String,
}

impl From<DraftScenario> for Scenario {
    fn from(draft: DraftScenario) -> Self {
        Self {
            given: draft.given.iter().map(|line| line.trim().to_owned()).collect(),
            when: draft.when.trim().to_owned(),
            then: draft.then.trim().to_owned(),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Replacement {
    /// The standing scenario's number, from one.
    scenario: usize,
    /// The name of the source that supersedes the standing obligation.
    source: String,
    /// Its winning requirement claim or covering criterion.
    claim: String,
}

impl Replacement {
    fn supported(&self, basis: &Basis<'_>) -> bool {
        basis.criteria.iter().any(|c| c.source == self.source && c.claim == self.claim)
            || basis.classes[0]
                .iter()
                .any(|c| c.record.is_none() && c.source == self.source && c.id == self.claim)
    }
}

// Whitespace collapsed, trailing punctuation dropped, lowercased: the shape
// two lines are compared in.
fn normalised(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', '!', '?', ';', ':', ','])
        .to_lowercase()
}

// Whether `then` states no evidenced outcome.
pub fn unknown(then: &str) -> bool {
    normalised(then) == UNKNOWN
}

impl Draft {
    fn verify(&self, basis: &Basis<'_>, lexicon: &Lexicon, review: &mut Review) {
        let label = format!("`{}`", self.subject);
        if self.scenarios.is_empty() {
            review.gap(format!(
                "{label} ({}): no scenario outcome is evidenced; bind a source that states one",
                basis.id
            ));
        }

        // the requirement's own statements, which no scenario line may restate
        let statements: BTreeSet<String> =
            basis.classes.iter().flatten().map(|member| normalised(&member.statement)).collect();

        let mut replaced = BTreeSet::new();
        for scenario in &self.scenarios {
            if let Some(replacement) = &scenario.replaces {
                let slot = replacement.scenario;
                if !(1..=basis.scenarios.len()).contains(&slot) || !replaced.insert(slot) {
                    review.note(format_args!(
                        "{label}: scenario {slot} is not a distinct standing scenario"
                    ));
                }
                if !replacement.supported(basis) {
                    review.note(format_args!("{label}: scenario {slot} needs a winning claim or covering criterion for its replacement"));
                }
            }
            let lines = scenario
                .given
                .iter()
                .map(|line| ("given", line.as_str()))
                .chain([("when", scenario.when.as_str()), ("then", scenario.then.as_str())]);
            for (field, text) in lines {
                review.line(text, format_args!("{label} scenario `{field}`"));
                review.technology(lexicon, text, format_args!("{label} scenario `{field}`"));
            }

            if statements.contains(&normalised(&scenario.when)) {
                review.note(format_args!(
                    "{label} scenario `when` restates the requirement; state the trigger"
                ));
            }
            if statements.contains(&normalised(&scenario.then)) {
                review.note(format_args!(
                    "{label} scenario `then` restates the requirement; state the outcome the \
                     scenario observes"
                ));
            }
            if unknown(&scenario.then) && basis.covered() {
                review.note(format_args!(
                    "{label} scenario `then` is `{UNKNOWN}` but a criterion covers the \
                     requirement; state the evidenced outcome"
                ));
            }
        }
    }
}
