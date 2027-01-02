//! Drafts the scenarios of the requirements a run adds or changes.
//!
//! The engine settles each requirement's id, subject, and statement; the
//! model drafts its observable scenarios, in chunks of at most
//! [`SPEC_CHUNK`] requirements, held against the run's technology
//! [`Lexicon`]. The engine numbers the scenarios: a replaced scenario keeps
//! its id, and a new one takes the next above the highest its requirement
//! holds. A requirement the run leaves alone is never listed, so its
//! scenarios stand as the base states them. A scenario a withdrawal
//! addresses is listed as withdrawn, and the claim a replacement of it
//! cites is kept for the rank contest [`Withdrawn`] decides.

mod defaults;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use defaults::Stated;
use emery_adapter::source::{CLAIM_ID_REGEX, Claim, ClaimKind};
use emery_adapter::spec::Scenario;
use emery_lexicon::Lexicon;
use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief::{Brief, Review};
use crate::id::{self, Key, ReqId, ScnId};
use crate::sources::basis::{Basis, Contributor};
use crate::sources::scenarios::Withdrawn;
use crate::sources::sections::{self, BasesSection};
use crate::sources::{Cited, Extract, shape};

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
    withdrawn: &'a Withdrawn<'a>,
}

// One requirement's drafted scenarios, and the claim each replacement of a
// standing scenario cites, by that scenario's id.
pub struct Redraft {
    pub scenarios: Vec<Scenario>,
    pub restated: BTreeMap<String, Cited>,
}

impl<'a> SpecBrief<'a> {
    // The names no scenario line may hold: the fixed names, and the packages
    // the run's `call` claims spell.
    fn lexicon(extracts: &[Extract]) -> Lexicon {
        Lexicon::from_packages(sections::packages(extracts).into_keys())
    }

    // Returns the briefs `bases` are drafted under, in requirement order:
    // one per chunk of at most `SPEC_CHUNK` requirements, grouped by stem —
    // a stem past the cap split, smaller ones merged up to it. Every chunk
    // holds its draft to one `Lexicon`: the fixed names, and the packages
    // the run's `call` claims spell. An empty slice yields no brief and
    // spends no turn.
    #[must_use]
    pub fn chunked(
        extracts: &'a [Extract], bases: &'a [Basis<'a>], bootstrap: bool,
        withdrawn: &'a Withdrawn<'a>,
    ) -> Vec<Self> {
        let lexicon = Self::lexicon(extracts);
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
                withdrawn,
            })
            .collect()
    }

    // Each default a claim states must be shown by a scenario that stands
    // once the draft applies: a drafted one, or a standing one the draft
    // does not supersede and no withdrawal addresses. Whether a withdrawal
    // wins is decided after the draft, so one it addresses never counts here.
    fn defaults(&self, draft: &Draft, basis: &Basis<'_>, review: &mut Review) {
        let superseded: BTreeSet<&str> = draft
            .scenarios
            .iter()
            .filter_map(|scenario| Some(scenario.replaces.as_ref()?.scenario.as_str()))
            .collect();
        let withdrawn: BTreeSet<String> =
            self.withdrawn.of_requirement(basis.id).map(|(id, _)| id.to_string()).collect();
        let standing = basis
            .scenarios
            .iter()
            .filter(|standing| {
                !superseded.contains(standing.id.as_str()) && !withdrawn.contains(&standing.id)
            })
            .map(example);
        let drafted = draft.scenarios.iter().filter(|scenario| {
            scenario.replaces.is_some()
                || !basis.scenarios.iter().any(|standing| example(standing) == scenario.example())
        });
        let examples: Vec<Example<'_>> =
            standing.chain(drafted.map(DraftScenario::example)).collect();
        for gap in unshown(self.extracts, &self.lexicon, basis, &examples) {
            review.gap(gap);
        }
    }

    // An addition repeating a standing scenario adds nothing. Where a
    // withdrawal addresses that scenario and no replacement answers it, the
    // addition would only be lost with it, so the draft restates it through
    // `replaces`, which the withdrawal's rank contest decides, or leaves it
    // out.
    fn withdrawn_repeats(&self, draft: &Draft, basis: &Basis<'_>, review: &mut Review) {
        let superseded: BTreeSet<&str> = draft
            .scenarios
            .iter()
            .filter_map(|scenario| Some(scenario.replaces.as_ref()?.scenario.as_str()))
            .collect();
        for (id, _) in self.withdrawn.of_requirement(basis.id) {
            let id = id.to_string();
            let Some(standing) = basis.scenarios.iter().find(|standing| standing.id == id) else {
                continue;
            };
            let repeated = draft.scenarios.iter().any(|scenario| {
                scenario.replaces.is_none() && scenario.example() == example(standing)
            });
            if repeated && !superseded.contains(id.as_str()) {
                review.note(format_args!(
                    "`{}`: an added scenario repeats `{id}`, which a source withdraws; restate \
                     it with `replaces` citing the claim that states it, or leave it out",
                    draft.subject
                ));
            }
        }
    }
}

// The gap for each default a claim of `basis` states that none of
// `examples` shows.
fn unshown(
    extracts: &[Extract], lexicon: &Lexicon, basis: &Basis<'_>, examples: &[Example<'_>],
) -> Vec<String> {
    let defaults = Stated::of(extracts, lexicon, basis);
    defaults
        .iter()
        .filter(|stated| {
            !examples.iter().any(|(given, when, then)| stated.shown(&defaults, given, when, then))
        })
        .map(|stated| {
            format!(
                "`{}` ({}): {} states a default of `{stated}` for an input left out, and no \
                 scenario shows it; add one whose conditions leave that input out and whose \
                 outcome names the input with `{stated}`",
                basis.subject, basis.id, stated.by
            )
        })
        .collect()
}

// The gap for each default a claim of `basis` states that none of the
// requirement's resolved `scenarios` shows.
pub fn unshown_defaults(
    extracts: &[Extract], basis: &Basis<'_>, scenarios: &[Scenario],
) -> Vec<String> {
    let examples: Vec<Example<'_>> = scenarios.iter().map(example).collect();
    unshown(extracts, &SpecBrief::lexicon(extracts), basis, &examples)
}

impl Brief for SpecBrief<'_> {
    type Answer = SpecAnswer;
    type Output = Vec<(Key<ReqId>, Redraft)>;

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
        Self::at(schema, "/$defs/DraftScenario/properties/then")?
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
            self.defaults(draft, basis, review);
            self.withdrawn_repeats(draft, basis, review);
        }

        // requirements no draft covers
        for basis in self.bases.iter().filter(|basis| !seen.contains(basis.subject)) {
            review.note(format_args!("requirement `{}` is not drafted", basis.subject));
        }
    }

    // Replacements apply first, each keeping the standing scenario's id.
    // Additions follow in the order drafted, each taking the next id above
    // the highest its requirement holds, and one stating an example the
    // requirement already states adds nothing. So the answer's order never
    // decides what stands, and an id is never given to two examples of one
    // requirement.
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
                let held: Vec<ScnId> = scenarios
                    .iter()
                    .map(|scenario| id::held(&scenario.id))
                    .collect::<Result<_, _>>()?;
                let mut free = ScnId::free_after(held);

                // the standing scenarios a source supersedes
                let mut additions = Vec::new();
                let mut restated = BTreeMap::new();
                for update in updates {
                    let Some(replacement) = update.replaces.as_ref() else {
                        additions.push(update);
                        continue;
                    };
                    let replaced = replacement.scenario.clone();
                    restated.insert(
                        replaced.clone(),
                        Cited {
                            source: replacement.source.clone(),
                            claim: replacement.claim.clone(),
                            path: None,
                        },
                    );
                    let old =
                        scenarios.iter_mut().find(|scenario| scenario.id == replaced).ok_or_else(
                            || server_error!("{} has no standing scenario `{replaced}`", basis.id),
                        )?;
                    *old = update.into_scenario(replaced);
                }

                // the new examples
                for update in additions {
                    let mut scenario = update.into_scenario(String::new());
                    if scenarios.iter().any(|standing| example(standing) == example(&scenario)) {
                        continue;
                    }
                    let id = free.next().ok_or_else(|| {
                        server_error!("the scenario ids of {} are exhausted", basis.id)
                    })?;
                    scenario.id = id.to_string();
                    scenarios.push(scenario);
                }
                Ok((basis.id, Redraft { scenarios, restated }))
            })
            .collect()
    }
}

// What two scenarios are compared by: their conditions, action, and
// outcomes, each line trimmed, whatever their names.
type Example<'s> = (Vec<&'s str>, &'s str, Vec<&'s str>);

fn example(scenario: &Scenario) -> Example<'_> {
    lines(&scenario.given, &scenario.when, &scenario.then)
}

fn lines<'s>(given: &'s [String], when: &'s str, then: &'s [String]) -> Example<'s> {
    let trimmed = |lines: &'s [String]| lines.iter().map(|line| line.trim()).collect();
    (trimmed(given), when.trim(), trimmed(then))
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
        )?;

        // the standing scenarios a source withdraws by address
        let withdrawn: Vec<_> = self
            .bases
            .iter()
            .flat_map(|basis| {
                self.withdrawn.of_requirement(basis.id).map(|(s, by)| (basis.id, s, by))
            })
            .collect();
        if withdrawn.is_empty() {
            return Ok(());
        }
        f.write_str(
            "\n## Withdrawn scenarios\n\nA source withdraws each standing scenario below. Replace \
             one only where a claim restates that example itself; otherwise leave it out of \
             the draft.\n\n",
        )?;
        for (requirement, scenario, by) in withdrawn {
            let named: Vec<String> = by.iter().map(ToString::to_string).collect();
            writeln!(f, "- `{requirement}/{scenario}` — withdrawn by {}", named.join("; "))?;
        }
        Ok(())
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
                    .chain(basis.criteria.iter().map(|criterion| id::stem(&criterion.claim)))
            })
            .collect();
        let files = extracts
            .iter()
            .flat_map(|extract| &extract.evidence.claims)
            .filter(|claim| claim.kind == ClaimKind::Requirement)
            .filter(|claim| claim.id.as_deref().is_some_and(|id| stems.contains(id::stem(id))))
            .filter_map(|claim| claim.path.as_deref())
            .map(shape::file)
            .collect();
        Self { stems, files }
    }

    fn keeps(&self, claim: &Claim) -> bool {
        claim.id.as_deref().map_or_else(
            || claim.path.as_deref().is_none_or(|path| self.files.contains(shape::file(path))),
            |id| self.stems.contains(id::stem(id)),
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

/// One named, observable scenario: its conditions, the action, and its outcomes, each one line.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DraftScenario {
    /// The standing scenario and the source claim that supersedes it. Omit for an addition.
    #[serde(default)]
    replaces: Option<Replacement>,
    /// A descriptive name for the example, for a person to read.
    pub name: String,
    /// The conditions the scenario starts from, none or more.
    #[serde(default)]
    pub given: Vec<String>,
    /// The event or input that starts the scenario.
    pub when: String,
    /// What the scenario observes once it has run, one or more, or `[unknown]` where no claim evidences it.
    pub then: Vec<String>,
}

impl DraftScenario {
    fn example(&self) -> Example<'_> {
        lines(&self.given, &self.when, &self.then)
    }

    fn into_scenario(self, id: String) -> Scenario {
        let lines = |lines: Vec<String>| lines.iter().map(|line| line.trim().to_owned()).collect();
        Scenario {
            id,
            name: self.name.trim().to_owned(),
            given: lines(self.given),
            when: self.when.trim().to_owned(),
            then: lines(self.then),
        }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Replacement {
    /// The standing scenario's id, `SCN-NNN`.
    scenario: String,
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

// Whether an outcome states no evidenced outcome.
pub fn unknown(outcome: &str) -> bool {
    normalised(outcome) == UNKNOWN
}

impl Draft {
    // Whether the replacement at `position` states the example of a
    // replacement drafted before it, or of a standing scenario no
    // replacement supersedes. Either would leave one example under two ids.
    fn repeats(&self, position: usize, superseded: &BTreeSet<&str>, basis: &Basis<'_>) -> bool {
        let drafted = self.scenarios[position].example();
        self.scenarios[..position]
            .iter()
            .any(|earlier| earlier.replaces.is_some() && earlier.example() == drafted)
            || basis.scenarios.iter().any(|standing| {
                !superseded.contains(standing.id.as_str()) && example(standing) == drafted
            })
    }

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

        let superseded: BTreeSet<&str> = self
            .scenarios
            .iter()
            .filter_map(|scenario| Some(scenario.replaces.as_ref()?.scenario.as_str()))
            .collect();
        let mut replaced = BTreeSet::new();
        for (position, scenario) in self.scenarios.iter().enumerate() {
            if let Some(replacement) = &scenario.replaces {
                let slot = replacement.scenario.as_str();
                if !basis.scenarios.iter().any(|standing| standing.id == slot)
                    || !replaced.insert(slot)
                {
                    review.note(format_args!(
                        "{label}: scenario `{slot}` is not a distinct standing scenario"
                    ));
                }
                if !replacement.supported(basis) {
                    review.note(format_args!("{label}: scenario `{slot}` needs a winning claim or covering criterion for its replacement"));
                }
                if self.repeats(position, &superseded, basis) {
                    review.note(format_args!(
                        "{label}: the replacement of scenario `{slot}` states an example another \
                         scenario of the requirement states; state each example once"
                    ));
                }
            }
            if scenario.then.is_empty() {
                review.note(format_args!("{label} scenario `then` states no outcome"));
            }
            let lines = std::iter::once(("name", scenario.name.as_str()))
                .chain(scenario.given.iter().map(|line| ("given", line.as_str())))
                .chain([("when", scenario.when.as_str())])
                .chain(scenario.then.iter().map(|line| ("then", line.as_str())));
            for (field, text) in lines {
                review.line(text, format_args!("{label} scenario `{field}`"));
                review.technology(lexicon, text, format_args!("{label} scenario `{field}`"));
            }

            if statements.contains(&normalised(&scenario.when)) {
                review.note(format_args!(
                    "{label} scenario `when` restates the requirement; state the trigger"
                ));
            }
            if scenario.then.iter().any(|outcome| statements.contains(&normalised(outcome))) {
                review.note(format_args!(
                    "{label} scenario `then` restates the requirement; state the outcome the \
                     scenario observes"
                ));
            }
            if scenario.then.iter().any(|outcome| unknown(outcome)) && basis.covered() {
                review.note(format_args!(
                    "{label} scenario `then` is `{UNKNOWN}` but a criterion covers the \
                     requirement; state the evidenced outcome"
                ));
            }
        }
    }
}
