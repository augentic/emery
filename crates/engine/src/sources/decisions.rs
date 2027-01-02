//! Matches decision evidence to records, then resolves the choices for each record by rank.
//!
//! A decision stands alone: it names no requirement, so retiring a
//! requirement retires no decision. A clarified decision keeps its id and
//! the consequences it stands with. A superseded one is retired, and its
//! replacement, like any new decision, takes the next id and states no
//! consequence, since no source names them.
//!
//! The stored columns a code source's queries name are decision evidence
//! too, one claim per table and source, and a draft they support keeps
//! every one.

mod tables;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::source::{Claim, ClaimKind};
use emery_adapter::spec::Decision;
use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

pub use self::tables::Observed;
use self::tables::Stored;
use crate::brief::{Brief, Review};
use crate::id::{self, AdrId, Key};
use crate::sources::{Citations, Cited, Extract};

// One claim of the run and the source that stated it.
#[derive(Clone, Copy)]
pub struct Support<'a> {
    pub extract: &'a Extract,
    pub claim: &'a Claim,
}

impl Support<'_> {
    pub fn cited(self) -> Cited {
        Cited {
            source: self.extract.source.clone(),
            claim: self.claim.id.clone().unwrap_or_else(|| "-".to_owned()),
            path: self.claim.path.clone(),
        }
    }
}

impl Display for Support<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let said = match self.claim.kind {
            ClaimKind::Contract => format!(
                "`{}` defines {:?} for {}",
                self.claim.id.as_deref().unwrap_or("-"),
                self.claim.content().unwrap_or_default(),
                self.claim.requirements().map_or_else(
                    || "[unknown]".to_owned(),
                    |ids| if ids.is_empty() {
                        "every requirement".to_owned()
                    } else {
                        ids.join(", ")
                    }
                )
            ),
            _ => self
                .claim
                .decision()
                .or_else(|| self.claim.criterion())
                .map_or_else(|| self.claim.statement(), str::to_owned),
        };
        write!(
            f,
            "{} ({}, rank {}): {said}",
            self.extract.source, self.extract.kind, self.extract.rank
        )
    }
}

pub struct Intents<'a> {
    claims: Vec<Support<'a>>,
    // the stored columns each claim reads, by the claim's index
    stored: Vec<Option<&'a Stored>>,
    observed: &'a [Observed<'a>],
    withdrawals: BTreeMap<Key<AdrId>, Vec<Support<'a>>>,
    pub unresolved: Vec<String>,
}

impl<'a> Intents<'a> {
    pub fn of(
        extracts: &'a [Extract], observed: &'a [Observed<'a>], design: &[Decision],
    ) -> Result<Self, Error> {
        let mut intents = Self {
            claims: Vec::new(),
            stored: Vec::new(),
            observed,
            withdrawals: BTreeMap::new(),
            unresolved: Vec::new(),
        };
        let mut unmatched = Vec::new();
        for extract in extracts {
            for claim in &extract.evidence.claims {
                let support = Support { extract, claim };
                if claim.kind == ClaimKind::Decision {
                    intents.claims.push(support);
                    continue;
                }
                let Ok(named) = claim.withdrawn_records() else { continue };
                if !named.iter().any(|name| name.starts_with("ADR-")) {
                    continue;
                }
                let cited = support.cited();
                match named.as_slice() {
                    [name] => match name.parse::<Key<AdrId>>() {
                        Ok(id) if design.iter().any(|d| d.id == *name) => {
                            intents.withdrawals.entry(id).or_default().push(support);
                        }
                        _ => unmatched
                            .push(format!("`{}` from `{}` ({name})", cited.claim, cited.source)),
                    },
                    _ => intents.unresolved.push(format!(
                        "`{}` from `{}` withdraws {}; one withdrawal names one decision",
                        cited.claim,
                        cited.source,
                        named.join(", ")
                    )),
                }
            }
        }
        intents.stored = vec![None; intents.claims.len()];
        for o in observed {
            intents.claims.push(Support {
                extract: o.extract,
                claim: &o.claim,
            });
            intents.stored.push(Some(&o.stored));
        }
        if !unmatched.is_empty() {
            let what =
                if unmatched.len() > 1 { "withdraw decisions" } else { "withdraws a decision" };
            return Err(Error::bad_request(
                "retire-unmatched",
                format!("retire {} {what} the current design does not hold", unmatched.join(", ")),
            ));
        }
        Ok(intents)
    }

    pub fn brief<'b>(&'b self, design: &'b [Decision]) -> Option<DecisionBrief<'b>> {
        (!self.claims.is_empty()).then_some(DecisionBrief {
            claims: &self.claims,
            stored: &self.stored,
            standing: design,
        })
    }

    // New decisions take placeholders above those `base` holds, a winning
    // supersession's replacement after them.
    pub fn assemble(
        self, base: &[Decision], edits: Vec<DecisionDraft>, citations: &mut Citations,
        unresolved: &mut Vec<String>,
    ) -> Result<Vec<Decision>, Error> {
        let observed = self.observed;
        let mut choices: BTreeMap<Key<AdrId>, Vec<Choice<'_, Fate>>> = self
            .withdrawals
            .into_iter()
            .map(|(id, support)| {
                (
                    id,
                    vec![Choice {
                        record: Fate::Withdrawn,
                        support,
                    }],
                )
            })
            .collect();
        let held: Vec<(Key<AdrId>, &Decision)> = base
            .iter()
            .map(|decision| Ok((id::held(&decision.id)?, decision)))
            .collect::<Result<_, Error>>()?;
        let mut free = id::placeholders(held.iter().map(|(id, _)| *id));
        for edit in edits {
            let support =
                edit.indices(self.claims.len())
                    .iter()
                    .map(|&i| {
                        self.claims.get(i).copied().ok_or_else(|| {
                            server_error!("accepted decision names unknown claim {i}")
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
            let find = |id: &Option<String>| {
                id.as_ref().and_then(|id| held.iter().find(|(_, d)| d.id == *id)).copied()
            };
            let (standing, superseded) = (find(&edit.id), find(&edit.supersedes));
            let (id, record) = match (standing, superseded) {
                (Some((id, decision)), _) => (id, Fate::Stands(edit.apply(id, Some(decision)))),
                (None, Some((id, _))) => (id, Fate::Superseded(edit.apply(id, None))),
                (None, None) => {
                    let id = free
                        .next()
                        .ok_or_else(|| server_error!("the decision ids are exhausted"))?;
                    (id, Fate::Stands(edit.apply(id, None)))
                }
            };
            let candidates = choices.entry(id).or_default();
            if let Some(agree) = candidates.iter_mut().find(|c| c.record == record) {
                agree.support.extend(support);
            } else {
                candidates.push(Choice { record, support });
            }
        }

        let mut decisions = Vec::new();
        let mut replacements = Vec::new();
        let existing: BTreeSet<Key<AdrId>> = held.iter().map(|(id, _)| *id).collect();
        let added: Vec<_> = choices.keys().copied().filter(|id| !existing.contains(id)).collect();
        let standing = held.iter().map(|&(id, decision)| (id, Some(decision)));
        for (id, standing) in standing.chain(added.into_iter().map(|id| (id, None))) {
            let (record, sources) = match choices.remove(&id) {
                None => (standing.cloned(), Vec::new()),
                Some(candidates) => {
                    let (verdicts, offered) = Fate::split(candidates);
                    let Some(winner) = Choice::resolve(id, verdicts, unresolved) else {
                        continue;
                    };

                    // a retirement that wins takes the replacement that wins
                    // among the supersessions alone
                    if winner.record.is_none() && !offered.is_empty() {
                        let what = format!("the replacement of {id}");
                        replacements.extend(Choice::resolve(what, offered, unresolved));
                    }
                    let changed = winner.record.as_ref() != standing;
                    (
                        winner.record,
                        if changed {
                            winner.support.into_iter().flat_map(|s| cited(observed, s)).collect()
                        } else {
                            Vec::new()
                        },
                    )
                }
            };
            decisions.extend(record);
            if !sources.is_empty() {
                citations.insert(id.to_string(), sources);
            }
        }

        // each replacement of a superseded decision, numbered once it won
        for Choice {
            record: mut replacement,
            support,
        } in replacements
        {
            let id = free.next().ok_or_else(|| server_error!("the decision ids are exhausted"))?;
            replacement.id = id.to_string();
            citations.insert(
                replacement.id.clone(),
                support.into_iter().flat_map(|s| cited(observed, s)).collect(),
            );
            decisions.push(replacement);
        }
        Ok(decisions)
    }
}

// What explains `support`: each call an observed table gathers, else the
// claim itself.
fn cited(observed: &[Observed<'_>], support: Support<'_>) -> Vec<Cited> {
    observed
        .iter()
        .find(|o| std::ptr::eq(&raw const o.claim, support.claim))
        .map_or_else(|| vec![support.cited()], |o| o.cited.clone())
}

// What a choice leaves of one standing decision. A supersession's
// replacement carries the superseded id until it wins and is numbered.
#[derive(PartialEq)]
enum Fate {
    Withdrawn,
    Stands(Decision),
    Superseded(Decision),
}

impl Fate {
    // What the choices for one standing decision say of it, `None` retiring
    // it, and apart from that the replacements its supersessions offer. A
    // withdrawal and a supersession agree on the retirement; the
    // replacements compete among themselves alone.
    fn split<'a>(
        choices: Vec<Choice<'a, Self>>,
    ) -> (Vec<Choice<'a, Option<Decision>>>, Vec<Choice<'a, Decision>>) {
        let mut verdicts: Vec<Choice<'a, Option<Decision>>> = Vec::new();
        let mut offered = Vec::new();
        for Choice { record, support } in choices {
            let verdict = match record {
                Self::Withdrawn => None,
                Self::Stands(decision) => Some(decision),
                Self::Superseded(replacement) => {
                    offered.push(Choice {
                        record: replacement,
                        support: support.clone(),
                    });
                    None
                }
            };
            if let Some(agree) = verdicts.iter_mut().find(|c| c.record == verdict) {
                agree.support.extend(support);
            } else {
                verdicts.push(Choice {
                    record: verdict,
                    support,
                });
            }
        }
        (verdicts, offered)
    }
}

// One record a set of agreeing claims chooses for an id. A withdrawal and
// an explicit choice (including keeping what stands) compete on equal terms.
pub struct Choice<'a, R> {
    pub record: R,
    pub support: Vec<Support<'a>>,
}

impl<R> Choice<'_, R> {
    // The one choice alone at the top rank. Two there are a conflict, added
    // to `unresolved` naming `id` and each top-ranked claim.
    pub fn resolve(
        id: impl Display, choices: Vec<Self>, unresolved: &mut Vec<String>,
    ) -> Option<Self> {
        let top = choices.iter().flat_map(|c| &c.support).map(|s| s.extract.rank).min()?;
        let mut winners =
            choices.into_iter().filter(|c| c.support.iter().any(|s| s.extract.rank == top));
        let first = winners.next()?;
        if let Some(other) = winners.next() {
            let reasons: Vec<_> = [first, other]
                .into_iter()
                .chain(winners)
                .flat_map(|c| c.support)
                .filter(|s| s.extract.rank == top)
                .map(|s| s.to_string())
                .collect();
            unresolved.push(format!(
                "{id} is in conflict between sources tied at the top rank: {}",
                reasons.join(" | ")
            ));
            return None;
        }

        Some(first)
    }
}

pub struct DecisionBrief<'a> {
    claims: &'a [Support<'a>],
    stored: &'a [Option<&'a Stored>],
    standing: &'a [Decision],
}

impl Brief for DecisionBrief<'_> {
    type Answer = DecisionAnswer;
    type Output = Vec<DecisionDraft>;

    const NAME: &'static str = "decision-draft";
    const PROSE: &'static [&'static str] = &["decisions.md", "authority.md"];

    fn tighten(&self, schema: &mut Value) -> Result<(), Error> {
        let ids: Vec<Value> =
            self.standing.iter().map(|decision| json!(decision.id)).chain([Value::Null]).collect();
        for property in ["id", "supersedes"] {
            Self::at(schema, &format!("/$defs/DecisionDraft/properties/{property}"))?
                .insert("enum".to_owned(), Value::Array(ids.clone()));
        }
        Ok(())
    }

    fn verify(&self, answer: &DecisionAnswer, review: &mut Review) {
        let mut attributed = BTreeSet::new();
        for (position, draft) in answer.decisions.iter().enumerate() {
            let label = draft
                .id
                .as_deref()
                .map_or_else(|| format!("new decision {position}"), |id| format!("`{id}`"));
            match &draft.supersedes {
                Some(_) if draft.id.is_some() => review.note(format_args!(
                    "{label} gives both `id` and `supersedes`; give `id` to clarify a standing \
                     decision, or `supersedes` for a new decision that replaces it"
                )),
                Some(id) if !self.standing.iter().any(|d| d.id == *id) => review.note(
                    format_args!("{label} supersedes `{id}`, which is not a standing decision"),
                ),
                _ => {}
            }
            match &draft.id {
                Some(id) if !self.standing.iter().any(|d| d.id == *id) => review.note(
                    format_args!("{label} is not a standing decision; omit `id` for a new one"),
                ),
                None => {
                    if draft.title.is_none() || draft.context.is_none() {
                        review.note(format_args!("{label} needs a `title` and a `context`"));
                    }
                }
                Some(_) => {}
            }
            let indices = draft.indices(self.claims.len());
            if indices.is_empty() {
                review.note(format_args!("{label} names no supporting decision claim"));
            }
            for &index in &indices {
                if index >= self.claims.len() || !attributed.insert(index) {
                    review.note(format_args!(
                        "{label}: decision claim {index} is unknown or already placed"
                    ));
                }
            }
            if let Some(title) = &draft.title {
                review.line(title, format_args!("{label} `title`"));
            }
            if let Some(context) = &draft.context {
                review.paragraph(context, format_args!("{label} `context`"));
            }
            review.paragraph(&draft.decision, format_args!("{label} `decision`"));
            self.verify_stored(draft, &indices, &label, review);
        }
        for (i, support) in self.claims.iter().enumerate().filter(|(i, _)| !attributed.contains(i))
        {
            review.gap(format!("decision claim {i} was not matched: {support}"));
        }
    }

    fn into_output(self, answer: DecisionAnswer) -> Result<Vec<DecisionDraft>, Error> {
        Ok(answer.decisions)
    }
}

impl DecisionBrief<'_> {
    // A draft its claims' queries support spells every stored column they
    // read. One they alone support also keeps each column the standing
    // decision it clarifies spells that way, and adds none the standing
    // decision does not name in backticks, however it words them.
    fn verify_stored(
        &self, draft: &DecisionDraft, indices: &[usize], label: &str, review: &mut Review,
    ) {
        let stored: Vec<&Stored> = indices.iter().filter_map(|&i| *self.stored.get(i)?).collect();
        if stored.is_empty() {
            return;
        }
        let mut required = Stored::default();
        for read in &stored {
            required.merge(read);
        }
        let alone = stored.len() == indices.len();
        let standing = draft.id.as_ref().and_then(|id| self.standing.iter().find(|d| d.id == *id));
        let standing = standing.filter(|_| alone).map_or("", |d| d.decision.as_str());
        required.merge(&Stored::spelled(standing));
        let named: BTreeSet<&str> = standing.split('`').skip(1).step_by(2).collect();
        let drafted = Stored::spelled(&draft.decision);
        if let Some(missing) = required.without(&drafted) {
            review.note(format_args!(
                "{label} `decision` leaves out stored columns its claims' queries or the \
                 standing decision name: {missing}; spell each as `table` (`column`, …)"
            ));
        }
        let added = drafted.without(&required).and_then(|added| added.except(&named));
        if alone && let Some(added) = added {
            review.note(format_args!(
                "{label} `decision` names stored columns no claim's query or standing decision \
                 names: {added}; name only the columns its claims read"
            ));
        }
    }
}

impl Display for DecisionBrief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str("## Decision claims\n\n")?;
        for (i, Support { extract, claim }) in self.claims.iter().enumerate() {
            writeln!(
                f,
                "- {i}: `{}` {} — {}",
                extract.source,
                claim.path.as_deref().unwrap_or("-"),
                claim.decision().unwrap_or_default()
            )?;
        }
        f.write_str("\n## Standing decisions\n\n")?;
        for decision in self.standing {
            writeln!(
                f,
                "## {}: {}\n\n### Context\n\n{}\n\n### Decision\n\n{}\n",
                decision.id, decision.title, decision.context, decision.decision
            )?;
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Emery decision draft")]
pub struct DecisionAnswer {
    /// One choice per agreeing set of decision claims, including choices to retain what stands.
    pub decisions: Vec<DecisionDraft>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionDraft {
    /// Indices of the claims supporting this choice. Optional for a single listed claim.
    #[serde(default)]
    claims: Vec<usize>,
    /// The standing decision clarified, `ADR-NNN`; absent for a new decision.
    id: Option<String>,
    /// The standing decision a new one replaces, `ADR-NNN`, which the engine retires.
    #[serde(default)]
    supersedes: Option<String>,
    title: Option<String>,
    context: Option<String>,
    decision: String,
}

impl DecisionDraft {
    fn indices(&self, count: usize) -> Vec<usize> {
        if self.claims.is_empty() && count == 1 { vec![0] } else { self.claims.clone() }
    }

    // The standing decision's consequences stand with it; a new one,
    // replacement included, states none.
    fn apply(self, id: Key<AdrId>, standing: Option<&Decision>) -> Decision {
        let text = |value: Option<String>, base: Option<&str>| {
            value.map_or_else(|| base.unwrap_or_default().to_owned(), |s| s.trim().to_owned())
        };
        Decision {
            id: id.to_string(),
            title: text(self.title, standing.map(|d| d.title.as_str())),
            context: text(self.context, standing.map(|d| d.context.as_str())),
            decision: self.decision.trim().to_owned(),
            consequences: standing.map_or_else(Vec::new, |d| d.consequences.clone()),
        }
    }
}
