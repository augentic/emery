//! Matches contract evidence to records, then resolves each contract's definition by rank.
//!
//! A contract claim states an exact definition a source requires: its
//! content, copied byte for byte, and the requirement claims it covers. The
//! model tells only which standing contract a claim states, if any, and
//! what each claim names and describes it. Code resolves the requirements a
//! claim covers and ranks the definitions stated for each contract,
//! comparing them by bytes. The winning definition's top-ranked claims
//! decide the name and description, which the answer gives once per rank.
//!
//! A `retire` claim whose statement names a contract (`CON-NNN`) withdraws
//! it. Code matches it by that id, and it competes with the definitions
//! stated for the contract by rank. A contract never retires by silence, or
//! because the requirements it names retire.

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
use crate::Rank;
use crate::brief::{Brief, Review};
use crate::id::{self, ConId, Key, ReqId};
use crate::sources::{Citations, Extract};

// The run's contract claims, in source order, and the withdrawals naming
// each standing contract.
pub struct Definitions<'a> {
    claims: Vec<Support<'a>>,
    withdrawals: BTreeMap<Key<ConId>, Vec<Support<'a>>>,
    pub unresolved: Vec<String>,
}

impl<'a> Definitions<'a> {
    // A withdrawal naming a decision is the decisions' to match, even beside
    // a contract, and one whose wording names no record plainly is the
    // grouping's to refuse.
    pub fn of(extracts: &'a [Extract], standing: &[Contract]) -> Result<Self, Error> {
        let mut definitions = Self {
            claims: Vec::new(),
            withdrawals: BTreeMap::new(),
            unresolved: Vec::new(),
        };
        let mut unmatched = Vec::new();
        for extract in extracts {
            for claim in &extract.evidence.claims {
                let support = Support { extract, claim };
                if claim.kind == ClaimKind::Contract {
                    definitions.claims.push(support);
                    continue;
                }
                let Ok(named) = claim.withdrawn_records() else { continue };
                let withdraws = |prefix: &str| named.iter().any(|name| name.starts_with(prefix));
                if !withdraws("CON-") || withdraws("ADR-") {
                    continue;
                }
                let cited = support.cited();
                match named.as_slice() {
                    [name] => match standing.iter().find(|contract| contract.id == *name) {
                        Some(contract) => definitions
                            .withdrawals
                            .entry(id::held(&contract.id)?)
                            .or_default()
                            .push(support),
                        None => unmatched
                            .push(format!("`{}` from `{}` ({name})", cited.claim, cited.source)),
                    },
                    _ => definitions.unresolved.push(format!(
                        "`{}` from `{}` withdraws {}; one withdrawal names one contract",
                        cited.claim,
                        cited.source,
                        named.join(", ")
                    )),
                }
            }
        }
        if !unmatched.is_empty() {
            let what =
                if unmatched.len() > 1 { "withdraw contracts" } else { "withdraws a contract" };
            return Err(Error::bad_request(
                "retire-unmatched",
                format!(
                    "retire {} {what} the current specification does not hold",
                    unmatched.join(", ")
                ),
            ));
        }
        Ok(definitions)
    }

    pub fn brief<'b>(&'b self, standing: &'b [Contract]) -> Option<ContractBrief<'b>> {
        (!self.claims.is_empty()).then_some(ContractBrief {
            claims: &self.claims,
            standing,
        })
    }

    // Each standing contract in place, a revised one under its id and a
    // withdrawn one gone, then each new contract under a placeholder above
    // those `base` holds. A claim whose scope `coverage` cannot resolve, and
    // a contract whose top-ranked choices differ, are added to `unresolved`.
    pub fn assemble(
        self, base: &[Contract], drafts: Vec<ContractDraft>, coverage: &Coverage,
        citations: &mut Citations, unresolved: &mut Vec<String>,
    ) -> Result<Vec<Contract>, Error> {
        let Self {
            claims, withdrawals, ..
        } = self;
        let held: Vec<(Key<ConId>, &Contract)> = base
            .iter()
            .map(|contract| Ok((id::held(&contract.id)?, contract)))
            .collect::<Result<_, Error>>()?;
        let mut free = id::placeholders(held.iter().map(|(id, _)| *id));

        // the choices stated for each contract, its withdrawals first
        let mut stated: BTreeMap<Key<ConId>, Stated<'_>> = withdrawals
            .into_iter()
            .map(|(id, support)| {
                let withdrawn = Choice {
                    record: None,
                    support,
                };
                (
                    id,
                    Stated {
                        choices: vec![withdrawn],
                        named: Vec::new(),
                    },
                )
            })
            .collect();
        for draft in drafts {
            let standing =
                draft.id.as_ref().and_then(|id| held.iter().find(|(_, c)| c.id == *id)).copied();
            let id = match standing {
                Some((id, _)) => id,
                None => {
                    free.next().ok_or_else(|| server_error!("the contract ids are exhausted"))?
                }
            };
            let placed = draft
                .claims
                .iter()
                .map(|placement| {
                    let support = claims.get(placement.claim).copied().ok_or_else(|| {
                        server_error!("accepted contract names unknown claim {}", placement.claim)
                    })?;
                    Ok((support, placement.naming(standing.map(|(_, contract)| contract))))
                })
                .collect::<Result<Vec<_>, Error>>()?;

            // a claim below the top rank, a withdrawal's included, loses
            // whatever it covers, so only a top-ranked claim's scope gap leaves
            // the run unresolved
            let Stated { choices, named } = stated.entry(id).or_default();
            let top = placed
                .iter()
                .map(|(support, _)| support.extract.rank)
                .chain(choices.iter().flat_map(|c| &c.support).map(|s| s.extract.rank))
                .min();
            for (support, naming) in placed {
                let mut outranked = Vec::new();
                let gaps = if Some(support.extract.rank) == top {
                    &mut *unresolved
                } else {
                    &mut outranked
                };
                let Some(record) = Definition::of(support, coverage, gaps)? else {
                    continue;
                };
                named.push((support, naming));
                let record = Some(record);
                if let Some(agree) = choices.iter_mut().find(|c| c.record == record) {
                    agree.support.push(support);
                } else {
                    choices.push(Choice {
                        record,
                        support: vec![support],
                    });
                }
            }
        }

        let mut contracts = Vec::with_capacity(base.len() + stated.len());
        let existing: BTreeSet<Key<ConId>> = held.iter().map(|(id, _)| *id).collect();
        let added: Vec<_> = stated.keys().copied().filter(|id| !existing.contains(id)).collect();
        let standing = held.iter().map(|&(id, contract)| (id, Some(contract)));
        for (id, standing) in standing.chain(added.into_iter().map(|id| (id, None))) {
            let Some(Stated { choices, named }) = stated.remove(&id) else {
                contracts.extend(standing.cloned());
                continue;
            };
            let Some(Choice { record, support }) = Choice::resolve(id, choices, unresolved) else {
                contracts.extend(standing.cloned());
                continue;
            };
            let Some(definition) = record else {
                citations.insert(id.to_string(), support.into_iter().map(Support::cited).collect());
                continue;
            };
            let Some(naming) = Naming::resolve(&support, named) else {
                contracts.extend(standing.cloned());
                continue;
            };
            let record = definition.contract(id, naming, standing)?;
            unresolved.extend(misrecorded(&record, &support));
            if Some(&record) != standing {
                citations.insert(id.to_string(), support.into_iter().map(Support::cited).collect());
            }
            contracts.push(record);
        }
        Ok(contracts)
    }
}

// Why `record`, reserved for a recorded example, is none, naming the claims
// in `support` that state it; `None` for an example or a definition.
fn misrecorded(record: &Contract, support: &[Support<'_>]) -> Option<String> {
    let malformed = record.example().err()?;
    let stated: Vec<String> = support
        .iter()
        .map(|support| {
            let cited = support.cited();
            format!("`{}` from `{}`", cited.claim, cited.source)
        })
        .collect();
    Some(format!("{malformed}, as {} states it", stated.join(", ")))
}

// The choices stated for one contract, `None` withdrawing it and agreeing
// claims together, and what each definition's claim names it.
#[derive(Default)]
struct Stated<'a> {
    choices: Vec<Choice<'a, Option<Definition>>>,
    named: Vec<(Support<'a>, Naming)>,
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

    // The contract this definition makes under `id` and `naming`. A standing
    // contract keeps the order of its requirements where the definition
    // leaves them as they stand.
    fn contract(
        self, id: Key<ConId>, naming: Naming, standing: Option<&Contract>,
    ) -> Result<Contract, Error> {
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
            name: naming.name,
            description: naming.description,
            requirements,
            content: self.content,
        })
    }
}

// What one claim names and describes a contract, each the standing
// contract's where the claim leaves it out or repeats it.
#[derive(PartialEq, Eq)]
struct Naming {
    name: String,
    description: String,
}

impl Naming {
    // The naming of the top-ranked claims among `winner`, the winning
    // definition's. The answer gives the claims of one rank one naming, so
    // any of them serves.
    fn resolve(winner: &[Support<'_>], named: Vec<(Support<'_>, Self)>) -> Option<Self> {
        let top = winner.iter().map(|support| support.extract.rank).min()?;
        named.into_iter().find(|(support, _)| support.extract.rank == top).map(|(_, naming)| naming)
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
                _ => {}
            }
            if draft.claims.is_empty() {
                review.note(format_args!("{label} names no supporting contract claim"));
            }
            for Placement {
                claim: index,
                name,
                description,
            } in &draft.claims
            {
                if *index >= self.claims.len() || !attributed.insert(*index) {
                    review.note(format_args!(
                        "{label}: contract claim {index} is unknown or already placed"
                    ));
                }
                if draft.id.is_none() && (name.is_none() || description.is_none()) {
                    review.note(format_args!(
                        "{label}: contract claim {index} needs a `name` and a `description`"
                    ));
                }
                if let Some(name) = name {
                    review.line(name, format_args!("{label} claim {index} `name`"));
                }
                if let Some(description) = description {
                    review.paragraph(
                        description,
                        format_args!("{label} claim {index} `description`"),
                    );
                }
            }

            // claims at one rank name the contract once: no claim carries a
            // name, so a difference there is the answer's wording, not the
            // sources'
            let standing =
                draft.id.as_ref().and_then(|id| self.standing.iter().find(|c| c.id == *id));
            let mut by_rank: BTreeMap<Rank, (usize, Naming)> = BTreeMap::new();
            for placement in &draft.claims {
                let Some(support) = self.claims.get(placement.claim) else { continue };
                let naming = placement.naming(standing);
                match by_rank.get(&support.extract.rank) {
                    Some((first, agreed)) if *agreed != naming => review.note(format_args!(
                        "{label}: contract claims {first} and {} are of one rank but named or \
                         described differently; give claims of one rank the same `name` and \
                         `description`",
                        placement.claim
                    )),
                    Some(_) => {}
                    None => {
                        by_rank.insert(support.extract.rank, (placement.claim, naming));
                    }
                }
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
                "### Claim {i}: `{}` from `{}` (rank {}) {}\n\n{}\n\nCovers: {covers}\n\nDefinition:\n",
                claim.id.as_deref().unwrap_or("-"),
                extract.source,
                extract.rank,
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
    /// Every claim stating this obligation, each with what its source names it.
    claims: Vec<Placement>,
    /// The standing contract the claims state, `CON-NNN`; absent for a new obligation.
    id: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Placement {
    /// The index of a claim stating this obligation.
    claim: usize,
    /// The contract's name as this claim's source gives it; required for a new contract, else only where the source renames it.
    name: Option<String>,
    /// What the definition defines, as this claim's source describes it; required for a new contract, else only where the source changes it.
    description: Option<String>,
}

impl Placement {
    // What this claim names and describes the contract, each the
    // `standing` contract's bytes where the claim leaves it out or repeats
    // it, so a repeat agrees with an omission.
    fn naming(&self, standing: Option<&Contract>) -> Naming {
        let text = |value: Option<&str>, base: Option<&str>| match (value.map(str::trim), base) {
            (Some(given), Some(base)) if given != base.trim() => given.to_owned(),
            (Some(given), None) => given.to_owned(),
            (_, base) => base.unwrap_or_default().to_owned(),
        };
        Naming {
            name: text(self.name.as_deref(), standing.map(|c| c.name.as_str())),
            description: text(
                self.description.as_deref(),
                standing.map(|c| c.description.as_str()),
            ),
        }
    }
}
