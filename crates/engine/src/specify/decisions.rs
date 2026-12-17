//! Matches decision evidence to records, then resolves the choices for each record by rank.
//!
//! A decision stands alone: it names no requirement, so retiring a
//! requirement retires no decision. A revised decision keeps the
//! consequences it stands with; a new one states none, since no source
//! names them yet.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::source::{Claim, ClaimKind};
use emery_adapter::spec::Decision;
use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief::{Brief, Review};
use crate::id::{self, AdrId, Key, Numbering};
use crate::specify::Extract;
use crate::store::{Citations, Cited};

#[derive(Clone, Copy)]
struct Support<'a> {
    extract: &'a Extract,
    claim: &'a Claim,
}

impl Support<'_> {
    fn cited(self) -> Cited {
        Cited {
            source: self.extract.source.clone(),
            claim: self.claim.id.clone().unwrap_or_else(|| "-".to_owned()),
            path: self.claim.path.clone(),
        }
    }
}

impl Display for Support<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({}, rank {}): {}",
            self.extract.source,
            self.extract.kind,
            self.extract.rank,
            self.claim.decision().map_or_else(|| self.claim.statement(), str::to_owned)
        )
    }
}

pub struct Intents<'a> {
    claims: Vec<Support<'a>>,
    withdrawals: BTreeMap<Key<AdrId>, Vec<Support<'a>>>,
    pub unresolved: Vec<String>,
}

impl<'a> Intents<'a> {
    pub fn of(extracts: &'a [Extract], design: &[Decision]) -> Result<Self, Error> {
        let mut intents = Self {
            claims: Vec::new(),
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
            standing: design,
        })
    }

    // New decisions take the keys `numbering` frees beside those `base`
    // holds.
    pub fn assemble(
        self, base: &[Decision], edits: Vec<DecisionDraft>, numbering: Numbering<AdrId>,
        citations: &mut Citations, unresolved: &mut Vec<String>,
    ) -> Result<Vec<Decision>, Error> {
        let mut choices: BTreeMap<Key<AdrId>, Vec<Choice<'_>>> = self
            .withdrawals
            .into_iter()
            .map(|(id, support)| {
                (
                    id,
                    vec![Choice {
                        record: None,
                        support,
                    }],
                )
            })
            .collect();
        let held: Vec<(Key<AdrId>, &Decision)> = base
            .iter()
            .map(|decision| Ok((id::held(&decision.id)?, decision)))
            .collect::<Result<_, Error>>()?;
        let mut free = numbering.free(held.iter().map(|(id, _)| *id));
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
            let standing =
                edit.id.as_ref().and_then(|id| held.iter().find(|(_, d)| d.id == *id)).copied();
            let id = match standing {
                Some((id, _)) => id,
                None => {
                    free.next().ok_or_else(|| server_error!("the decision ids are exhausted"))?
                }
            };
            let record = Some(edit.apply(id, standing.map(|(_, d)| d)));
            let candidates = choices.entry(id).or_default();
            if let Some(agree) = candidates.iter_mut().find(|c| c.record == record) {
                agree.support.extend(support);
            } else {
                candidates.push(Choice { record, support });
            }
        }

        let mut decisions = Vec::new();
        let existing: BTreeSet<Key<AdrId>> = held.iter().map(|(id, _)| *id).collect();
        let added: Vec<_> = choices.keys().copied().filter(|id| !existing.contains(id)).collect();
        let standing = held.iter().map(|&(id, decision)| (id, Some(decision)));
        for (id, standing) in standing.chain(added.into_iter().map(|id| (id, None))) {
            let (record, sources) = match choices.remove(&id) {
                None => (standing.cloned(), Vec::new()),
                Some(candidates) => {
                    let Some(winner) = Choice::resolve(id, candidates, unresolved) else {
                        continue;
                    };
                    let changed = winner.record.as_ref() != standing;
                    (
                        winner.record,
                        if changed {
                            winner.support.into_iter().map(Support::cited).collect()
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
        Ok(decisions)
    }
}

// A withdrawal and an explicit choice (including keeping what stands) compete on equal terms.
struct Choice<'a> {
    record: Option<Decision>,
    support: Vec<Support<'a>>,
}

impl Choice<'_> {
    fn resolve(id: Key<AdrId>, choices: Vec<Self>, unresolved: &mut Vec<String>) -> Option<Self> {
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
    standing: &'a [Decision],
}

impl Brief for DecisionBrief<'_> {
    type Answer = DecisionAnswer;
    type Output = Vec<DecisionDraft>;

    const NAME: &'static str = "decision-draft";
    const PROSE: &'static [&'static str] = &["decisions.md", "authority.md"];

    fn tighten(&self, schema: &mut Value) -> Result<(), Error> {
        let ids =
            self.standing.iter().map(|decision| json!(decision.id)).chain([Value::Null]).collect();
        Self::at(schema, "/$defs/DecisionDraft/properties/id")?
            .insert("enum".to_owned(), Value::Array(ids));
        Ok(())
    }

    fn verify(&self, answer: &DecisionAnswer, review: &mut Review) {
        let mut attributed = BTreeSet::new();
        for (position, draft) in answer.decisions.iter().enumerate() {
            let label = draft
                .id
                .as_deref()
                .map_or_else(|| format!("new decision {position}"), |id| format!("`{id}`"));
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
            for index in indices {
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
    /// The standing decision revised, `ADR-NNN`; absent for a new decision.
    id: Option<String>,
    title: Option<String>,
    context: Option<String>,
    decision: String,
}

impl DecisionDraft {
    fn indices(&self, count: usize) -> Vec<usize> {
        if self.claims.is_empty() && count == 1 { vec![0] } else { self.claims.clone() }
    }

    // The standing decision's consequences stand with it; a new one states
    // none.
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
