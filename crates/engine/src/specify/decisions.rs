//! Matches decision evidence to records, then resolves the choices for each record by rank.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::bound::{FILE, INLINE};
use emery_adapter::source::{Claim, ClaimKind};
use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::brief::{Brief, Review};
use crate::id::{AdrId, ReqId};
use crate::pair::{Decision, Design};
use crate::revision::Cited;
use crate::specify::Extract;
use crate::specify::facts::Fact;
use crate::store::Citations;

#[derive(Clone, Copy)]
struct Support<'a> {
    extract: &'a Extract,
    claim: &'a Claim,
    // What the decision holds of the data the claim binds, when it binds any.
    fact: Option<&'a Fact>,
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
    withdrawals: BTreeMap<AdrId, Vec<Support<'a>>>,
    pub unresolved: Vec<String>,
}

impl<'a> Intents<'a> {
    pub fn of(extracts: &'a [Extract], design: &Design) -> Result<Self, Error> {
        let mut intents = Self {
            claims: Vec::new(),
            withdrawals: BTreeMap::new(),
            unresolved: Vec::new(),
        };
        let mut unmatched = Vec::new();
        for extract in extracts {
            for (position, claim) in extract.evidence.claims.iter().enumerate() {
                let support = Support {
                    extract,
                    claim,
                    fact: extract.facts.get(&position),
                };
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
                    [name] => match name.parse::<AdrId>() {
                        Ok(id) if design.decisions.iter().any(|d| d.id == id) => {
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

    pub fn brief<'b>(
        &'b self, design: &'b Design, requirements: &'b [Listed],
    ) -> Option<DecisionBrief<'b>> {
        (!self.claims.is_empty()).then_some(DecisionBrief {
            claims: &self.claims,
            standing: &design.decisions,
            requirements,
        })
    }

    // A reference a winning claim binds must find its file in the target
    // base `target`.
    #[expect(clippy::too_many_arguments, reason = "the one call drafts the design whole")]
    pub fn assemble(
        self, base: &Design, edits: Vec<DecisionDraft>, retired: &BTreeMap<ReqId, Vec<Cited>>,
        used: Option<AdrId>, target: Option<&str>, citations: &mut Citations,
        unresolved: &mut Vec<String>,
    ) -> Result<Design, Error> {
        let mut choices: BTreeMap<AdrId, Vec<Choice<'_>>> = self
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
        let mut free = AdrId::free_after(base.decisions.iter().map(|d| d.id).chain(used));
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
            let standing = edit
                .id
                .as_ref()
                .and_then(|id| base.decisions.iter().find(|d| d.id.to_string() == *id));
            let id = match standing {
                Some(d) => d.id,
                None => {
                    free.next().ok_or_else(|| server_error!("the decision ids are exhausted"))?
                }
            };
            let record = Some(edit.apply(id, standing)?);
            let candidates = choices.entry(id).or_default();
            if let Some(agree) = candidates.iter_mut().find(|c| c.record == record) {
                agree.support.extend(support);
            } else {
                candidates.push(Choice { record, support });
            }
        }

        let mut decisions = Vec::new();
        let existing: BTreeSet<_> = base.decisions.iter().map(|d| d.id).collect();
        let added: Vec<_> = choices.keys().copied().filter(|id| !existing.contains(id)).collect();
        for (id, standing) in base
            .decisions
            .iter()
            .map(|d| (d.id, Some(d)))
            .chain(added.into_iter().map(|id| (id, None)))
        {
            let (mut record, mut sources) = match choices.remove(&id) {
                None => (standing.cloned(), Vec::new()),
                Some(candidates) => {
                    let Some(winner) = Choice::resolve(id, candidates, target, unresolved) else {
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
            if let Some(decision) = &mut record {
                let had_links = !decision.requirements.is_empty();
                decision.requirements.retain(|id| !retired.contains_key(id));
                for reason in standing
                    .into_iter()
                    .flat_map(|d| &d.requirements)
                    .filter_map(|id| retired.get(id))
                    .flatten()
                {
                    if !sources.contains(reason) {
                        sources.push(reason.clone());
                    }
                }
                if had_links && decision.requirements.is_empty() {
                    record = None;
                }
            }
            decisions.extend(record);
            if !sources.is_empty() {
                citations.insert(id.to_string(), sources);
            }
        }
        Ok(Design {
            emery: base.emery,
            decisions,
        })
    }
}

// A withdrawal and an explicit choice (including keeping what stands) compete on equal terms.
struct Choice<'a> {
    record: Option<Decision>,
    support: Vec<Support<'a>>,
}

impl Choice<'_> {
    fn resolve(
        id: AdrId, choices: Vec<Self>, target: Option<&str>, unresolved: &mut Vec<String>,
    ) -> Option<Self> {
        let top = choices.iter().flat_map(|c| &c.support).map(|s| s.extract.rank).min()?;
        let mut winners =
            choices.into_iter().filter(|c| c.support.iter().any(|s| s.extract.rank == top));
        let mut first = winners.next()?;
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

        // a winner binding data no record can hold leaves the decision unresolved
        let winning = first
            .support
            .iter()
            .filter(|s| s.extract.rank == top)
            .filter_map(|s| Some((s.extract.source.as_str(), s.fact?)));
        if let Some(record) = &mut first.record {
            match Fact::resolve(winning, target) {
                Ok(Some(data)) => data.append_to(&mut record.decision),
                Ok(None) => {}
                Err(reason) => {
                    unresolved
                        .push(format!("{id} binds data its readers cannot be given: {reason}"));
                    return None;
                }
            }
        }
        Some(first)
    }
}

pub struct Listed {
    pub id: ReqId,
    pub subject: String,
    pub statement: String,
}

pub struct DecisionBrief<'a> {
    claims: &'a [Support<'a>],
    standing: &'a [Decision],
    requirements: &'a [Listed],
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
        let requirements: Vec<_> = self.requirements.iter().map(|r| r.id).collect();
        let links = Self::at(schema, "/$defs/DecisionDraft/properties/requirements")?;
        if requirements.is_empty() {
            links.insert("maxItems".to_owned(), json!(0));
        } else {
            links.insert("items".to_owned(), json!({"enum": requirements}));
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
            match &draft.id {
                Some(id) if !self.standing.iter().any(|d| d.id.to_string() == *id) => review.note(
                    format_args!("{label} is not a standing decision; omit `id` for a new one"),
                ),
                None => {
                    if draft.title.is_none() || draft.context.is_none() {
                        review.note(format_args!("{label} needs a `title` and a `context`"));
                    }
                    if draft.requirements.is_none() {
                        review.note(format_args!("{label} needs `requirements`"));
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
            if draft.decision.contains(INLINE) || draft.decision.contains(FILE) {
                review.note(format_args!(
                    "{label} `decision` carries a bound-data block; leave bound data out, since \
                     the engine appends it"
                ));
            }
            let mut linked = BTreeSet::new();
            for req in draft.requirements.iter().flatten() {
                if !self.requirements.iter().any(|r| r.id.to_string() == *req) {
                    review.note(format_args!(
                        "{label} governs `{req}`, which the proposed specification does not state"
                    ));
                } else if !linked.insert(req) {
                    review.note(format_args!("{label} names `{req}` twice"));
                }
            }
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
        for (i, Support { extract, claim, fact }) in self.claims.iter().enumerate() {
            let bound = if fact.is_some() {
                " — binds data, which the engine appends after the decision"
            } else {
                ""
            };
            writeln!(
                f,
                "- {i}: `{}` {} — {}{bound}",
                extract.source,
                claim.path.as_deref().unwrap_or("-"),
                claim.decision().unwrap_or_default()
            )?;
        }
        f.write_str("\n## Standing decisions\n\n")?;
        for decision in self.standing {
            writeln!(f, "{decision}")?;
        }
        f.write_str("\n## Requirements of the proposed specification\n\n")?;
        for listed in self.requirements {
            writeln!(f, "- {} `{}` — {}", listed.id, listed.subject, listed.statement)?;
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
    requirements: Option<Vec<String>>,
}

impl DecisionDraft {
    fn indices(&self, count: usize) -> Vec<usize> {
        if self.claims.is_empty() && count == 1 { vec![0] } else { self.claims.clone() }
    }

    fn apply(self, id: AdrId, standing: Option<&Decision>) -> Result<Decision, Error> {
        let text = |value: Option<String>, base: Option<&str>| {
            value.map_or_else(|| base.unwrap_or_default().to_owned(), |s| s.trim().to_owned())
        };
        let requirements = match self.requirements {
            None => standing.map_or_else(Vec::new, |d| d.requirements.clone()),
            Some(ids) => {
                ids.iter().map(|r| r.parse::<ReqId>()).collect::<Result<_, _>>().map_err(|e| {
                    server_error!("accepted decision {id} links an invalid requirement: {e}")
                })?
            }
        };
        Ok(Decision {
            id,
            title: text(self.title, standing.map(|d| d.title.as_str())),
            context: text(self.context, standing.map(|d| d.context.as_str())),
            decision: self.decision.trim().to_owned(),
            requirements,
        })
    }
}
