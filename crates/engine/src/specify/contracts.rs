//! Matches contract evidence to records, then resolves each contract's definition by rank.
//!
//! A contract claim states an exact definition a source requires: its
//! content, copied byte for byte, and the requirement claims it covers. The
//! model tells only which standing contract a claim states, if any, and
//! names a new one. Code resolves the requirements a claim covers and ranks
//! the definitions stated for each contract, comparing them by bytes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::source::ClaimKind;
use emery_adapter::spec::{Contract, Requirement};
use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use super::decisions::{Choice, Support};
use super::reconcile;
use crate::brief::{Brief, Review};
use crate::id::{self, ConId, Key, Numbering, ReqId};
use crate::specify::Extract;
use crate::store::Citations;

// The run's contract claims, in source order.
pub struct Definitions<'a> {
    claims: Vec<Support<'a>>,
}

impl<'a> Definitions<'a> {
    pub fn of(extracts: &'a [Extract]) -> Self {
        let claims = extracts
            .iter()
            .flat_map(|extract| {
                extract
                    .evidence
                    .claims
                    .iter()
                    .filter(|claim| claim.kind == ClaimKind::Contract)
                    .map(move |claim| Support { extract, claim })
            })
            .collect();
        Self { claims }
    }

    pub fn brief<'b>(&'b self, standing: &'b [Contract]) -> Option<ContractBrief<'b>> {
        (!self.claims.is_empty()).then_some(ContractBrief {
            claims: &self.claims,
            standing,
        })
    }

    // Each standing contract in place, a revised one under its id, then each
    // new contract under the keys `numbering` frees beside those `base`
    // holds. A claim whose scope `coverage` cannot resolve, and a contract
    // whose top-ranked definitions differ, are added to `unresolved`.
    pub fn assemble(
        self, base: &[Contract], drafts: Vec<ContractDraft>, coverage: &Coverage,
        numbering: Numbering<ConId>, citations: &mut Citations, unresolved: &mut Vec<String>,
    ) -> Result<Vec<Contract>, Error> {
        let held: Vec<(Key<ConId>, &Contract)> = base
            .iter()
            .map(|contract| Ok((id::held(&contract.id)?, contract)))
            .collect::<Result<_, Error>>()?;
        let mut free = numbering.free(held.iter().map(|(id, _)| *id));

        // the definitions stated for each contract, agreeing claims together
        let mut stated: BTreeMap<Key<ConId>, (ContractDraft, Vec<Choice<'_, Definition>>)> =
            BTreeMap::new();
        for draft in drafts {
            let standing = draft.id.as_ref().and_then(|id| held.iter().find(|(_, c)| c.id == *id));
            let id = match standing {
                Some((id, _)) => *id,
                None => {
                    free.next().ok_or_else(|| server_error!("the contract ids are exhausted"))?
                }
            };
            let supports = draft
                .indices(self.claims.len())
                .into_iter()
                .map(|index| {
                    self.claims.get(index).copied().ok_or_else(|| {
                        server_error!("accepted contract names unknown claim {index}")
                    })
                })
                .collect::<Result<Vec<_>, Error>>()?;

            // a claim below the top rank loses whatever it covers, so only a
            // top-ranked claim's scope gap leaves the run unresolved
            let top = supports.iter().map(|support| support.extract.rank).min();
            let mut choices: Vec<Choice<'_, Definition>> = Vec::new();
            for support in supports {
                let mut outranked = Vec::new();
                let gaps = if Some(support.extract.rank) == top {
                    &mut *unresolved
                } else {
                    &mut outranked
                };
                let Some(record) = Definition::of(support, coverage, gaps)? else {
                    continue;
                };
                if let Some(agree) = choices.iter_mut().find(|c| c.record == record) {
                    agree.support.push(support);
                } else {
                    choices.push(Choice {
                        record,
                        support: vec![support],
                    });
                }
            }
            stated.insert(id, (draft, choices));
        }

        let mut contracts = Vec::with_capacity(base.len() + stated.len());
        let existing: BTreeSet<Key<ConId>> = held.iter().map(|(id, _)| *id).collect();
        let added: Vec<_> = stated.keys().copied().filter(|id| !existing.contains(id)).collect();
        let standing = held.iter().map(|&(id, contract)| (id, Some(contract)));
        for (id, standing) in standing.chain(added.into_iter().map(|id| (id, None))) {
            let Some((draft, choices)) = stated.remove(&id) else {
                contracts.extend(standing.cloned());
                continue;
            };
            let Some(winner) = Choice::resolve(id, choices, unresolved) else {
                contracts.extend(standing.cloned());
                continue;
            };
            let record = winner.record.contract(id, draft, standing)?;
            if Some(&record) != standing {
                citations.insert(
                    id.to_string(),
                    winner.support.into_iter().map(Support::cited).collect(),
                );
            }
            contracts.push(record);
        }
        Ok(contracts)
    }
}

// What one claim requires: the content byte for byte, and the requirements
// it covers, empty for a system-wide definition.
#[derive(PartialEq, Eq)]
struct Definition {
    content: String,
    requirements: BTreeSet<Key<ReqId>>,
}

impl Definition {
    // `None` when a requirement claim id the claim covers resolves to no
    // requirement of the proposal, or to several, each added to
    // `unresolved`.
    fn of(
        support: Support<'_>, coverage: &Coverage, unresolved: &mut Vec<String>,
    ) -> Result<Option<Self>, Error> {
        let cited = support.cited();
        let (Some(content), Some(covers)) = (support.claim.content(), support.claim.requirements())
        else {
            return Err(server_error!(
                "`{}` from `{}` is a contract without its `content` or `requirements`",
                cited.claim,
                cited.source
            ));
        };
        let mut requirements = BTreeSet::new();
        let mut resolved = true;
        for subject in covers {
            match coverage.resolve(subject).as_slice() {
                [one] => {
                    requirements.insert(*one);
                }
                candidates => {
                    resolved = false;
                    let which = if candidates.is_empty() {
                        "no requirement of the proposal".to_owned()
                    } else {
                        let listed: Vec<String> =
                            candidates.iter().map(|id| format!("`{id}`")).collect();
                        format!("each of {}", listed.join(", "))
                    };
                    unresolved.push(format!(
                        "`{}` from `{}` covers `{subject}`, which names {which}; name the \
                         requirement claim the definition applies to",
                        cited.claim, cited.source
                    ));
                }
            }
        }
        Ok(resolved.then(|| Self {
            content: content.to_owned(),
            requirements,
        }))
    }

    // The contract this definition makes under `id`. A standing contract
    // keeps its name, description and the order of its requirements where
    // the draft and the definition leave them as they stand.
    fn contract(
        self, id: Key<ConId>, draft: ContractDraft, standing: Option<&Contract>,
    ) -> Result<Contract, Error> {
        let text = |value: Option<String>, base: Option<&str>| {
            value.map_or_else(|| base.unwrap_or_default().to_owned(), |s| s.trim().to_owned())
        };
        let held: Option<BTreeSet<Key<ReqId>>> = standing
            .map(|contract| contract.requirements.iter().map(|id| id::held(id)).collect())
            .transpose()?;
        let requirements = match standing {
            Some(contract) if held.as_ref() == Some(&self.requirements) => {
                contract.requirements.clone()
            }
            _ => self.requirements.iter().map(ToString::to_string).collect(),
        };
        Ok(Contract {
            id: id.to_string(),
            name: text(draft.name, standing.map(|c| c.name.as_str())),
            description: text(draft.description, standing.map(|c| c.description.as_str())),
            requirements,
            content: self.content,
        })
    }
}

// The requirements of the proposal a contract claim's requirement claim ids
// resolve to.
pub struct Coverage {
    // The requirements each requirement claim of the run states.
    by_claim: BTreeMap<String, BTreeSet<Key<ReqId>>>,
    // The requirements of the proposal under each subject.
    by_subject: BTreeMap<String, BTreeSet<Key<ReqId>>>,
}

impl Coverage {
    pub fn of(
        changes: &[reconcile::Change<'_>], requirements: &[Requirement],
    ) -> Result<Self, Error> {
        let mut by_claim: BTreeMap<String, BTreeSet<Key<ReqId>>> = BTreeMap::new();
        for change in changes {
            for claim in &change.stated {
                by_claim.entry((*claim).to_owned()).or_default().insert(change.id);
            }
        }
        let mut by_subject: BTreeMap<String, BTreeSet<Key<ReqId>>> = BTreeMap::new();
        for requirement in requirements {
            by_subject
                .entry(requirement.subject.clone())
                .or_default()
                .insert(id::held(&requirement.id)?);
        }
        Ok(Self { by_claim, by_subject })
    }

    // The requirements `subject` names: those a requirement claim of that
    // id states, else those of the proposal under that subject.
    fn resolve(&self, subject: &str) -> Vec<Key<ReqId>> {
        self.by_claim
            .get(subject)
            .or_else(|| self.by_subject.get(subject))
            .map_or_default(|ids| ids.iter().copied().collect())
    }
}

pub struct ContractBrief<'a> {
    claims: &'a [Support<'a>],
    standing: &'a [Contract],
}

impl Brief for ContractBrief<'_> {
    type Answer = ContractAnswer;
    type Output = Vec<ContractDraft>;

    const NAME: &'static str = "contract-draft";
    const PROSE: &'static [&'static str] = &["contracts.md"];

    fn tighten(&self, schema: &mut Value) -> Result<(), Error> {
        let ids =
            self.standing.iter().map(|contract| json!(contract.id)).chain([Value::Null]).collect();
        Self::at(schema, "/$defs/ContractDraft/properties/id")?
            .insert("enum".to_owned(), Value::Array(ids));
        Ok(())
    }

    fn verify(&self, answer: &ContractAnswer, review: &mut Review) {
        let mut attributed = BTreeSet::new();
        let mut named = BTreeSet::new();
        for (position, draft) in answer.contracts.iter().enumerate() {
            let label = draft
                .id
                .as_deref()
                .map_or_else(|| format!("new contract {position}"), |id| format!("`{id}`"));
            match &draft.id {
                Some(id) if !self.standing.iter().any(|c| c.id == *id) => review.note(
                    format_args!("{label} is not a standing contract; omit `id` for a new one"),
                ),
                Some(id) if !named.insert(id.as_str()) => review.note(format_args!(
                    "{label} is given twice; put every claim stating it in one entry"
                )),
                Some(_) => {}
                None => {
                    if draft.name.is_none() || draft.description.is_none() {
                        review.note(format_args!("{label} needs a `name` and a `description`"));
                    }
                }
            }
            let indices = draft.indices(self.claims.len());
            if indices.is_empty() {
                review.note(format_args!("{label} names no supporting contract claim"));
            }
            for index in indices {
                if index >= self.claims.len() || !attributed.insert(index) {
                    review.note(format_args!(
                        "{label}: contract claim {index} is unknown or already placed"
                    ));
                }
            }
            if let Some(name) = &draft.name {
                review.line(name, format_args!("{label} `name`"));
            }
            if let Some(description) = &draft.description {
                review.paragraph(description, format_args!("{label} `description`"));
            }
        }
        for (i, support) in self.claims.iter().enumerate().filter(|(i, _)| !attributed.contains(i))
        {
            review.gap(format!("contract claim {i} was not matched: {support}"));
        }
    }

    fn into_output(self, answer: ContractAnswer) -> Result<Vec<ContractDraft>, Error> {
        Ok(answer.contracts)
    }
}

impl Display for ContractBrief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let quoted = |f: &mut Formatter<'_>, content: &str| -> fmt::Result {
            for line in content.lines() {
                writeln!(f, "> {line}")?;
            }
            Ok(())
        };
        f.write_str("## Contract claims\n\n")?;
        for (i, Support { extract, claim }) in self.claims.iter().enumerate() {
            let covers = claim.requirements().unwrap_or_default();
            let covers = if covers.is_empty() {
                "every requirement".to_owned()
            } else {
                covers.iter().map(|id| format!("`{id}`")).collect::<Vec<_>>().join(", ")
            };
            writeln!(
                f,
                "### Claim {i}: `{}` from `{}` {}\n\n{}\n\nCovers: {covers}\n\nDefinition:\n",
                claim.id.as_deref().unwrap_or("-"),
                extract.source,
                claim.path.as_deref().unwrap_or("-"),
                claim.synopsis.as_deref().unwrap_or("[unknown]"),
            )?;
            quoted(f, claim.content().unwrap_or_default())?;
            f.write_str("\n")?;
        }
        f.write_str("## Standing contracts\n\n")?;
        for contract in self.standing {
            let covers = if contract.requirements.is_empty() {
                "every requirement".to_owned()
            } else {
                contract.requirements.join(", ")
            };
            writeln!(
                f,
                "### {}: {}\n\n{}\n\nApplies to: {covers}\n\nDefinition:\n",
                contract.id, contract.name, contract.description
            )?;
            quoted(f, &contract.content)?;
            f.write_str("\n")?;
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Emery contract draft")]
pub struct ContractAnswer {
    /// One entry per obligation the contract claims state, with every claim that states it.
    contracts: Vec<ContractDraft>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContractDraft {
    /// Indices of the claims stating this obligation. Optional for a single listed claim.
    #[serde(default)]
    claims: Vec<usize>,
    /// The standing contract the claims state, `CON-NNN`; absent for a new obligation.
    id: Option<String>,
    /// The contract's name; required for a new contract, else only where the sources rename it.
    name: Option<String>,
    /// What the definition defines; required for a new contract, else only where it changes.
    description: Option<String>,
}

impl ContractDraft {
    fn indices(&self, count: usize) -> Vec<usize> {
        if self.claims.is_empty() && count == 1 { vec![0] } else { self.claims.clone() }
    }
}
