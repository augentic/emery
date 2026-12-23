//! Resolves the scenarios a run's `retire` claims address against the restatements a draft makes, by rank.
//!
//! A withdrawal naming `REQ-NNN/SCN-NNN` removes that scenario alone. It
//! competes only with a scenario draft's supported replacement of that same
//! scenario: a claim restating or keeping the parent requirement casts no
//! vote. The base ranks below every source, so a withdrawal no draft
//! answers wins, and a tie at the top rank is unresolved.

use std::collections::BTreeMap;

use emery_adapter::source::ClaimKind;
use emery_adapter::spec::{Requirement, Scenario};
use omnia_sdk::{Error, server_error};

use crate::id::{Key, ReqId, ScnId};
use crate::sources::basis::{self, Withdrawal};
use crate::sources::decisions::{Choice, Support};
use crate::sources::{Cited, Extract};

// Each scenario a run's `retire` claims address, by requirement, with the
// claims that withdraw it.
pub struct Withdrawn<'a> {
    extracts: &'a [Extract],
    by: BTreeMap<Key<ReqId>, BTreeMap<ScnId, Vec<Support<'a>>>>,
}

impl<'a> Withdrawn<'a> {
    // `base` is the specification the run reconciles over, `None` for a
    // bootstrap, where every withdrawal is unmatched.
    pub fn of(extracts: &'a [Extract], base: Option<&[Requirement]>) -> Result<Self, Error> {
        let mut by: BTreeMap<Key<ReqId>, BTreeMap<ScnId, Vec<Support<'a>>>> = BTreeMap::new();
        for extract in extracts {
            for claim in extract.evidence.claims.iter().filter(|c| c.kind == ClaimKind::Retire) {
                if let Withdrawal::Scenario(requirement, scenario) =
                    basis::withdrawal(extract, claim, base)?
                {
                    let support = Support { extract, claim };
                    by.entry(requirement).or_default().entry(scenario).or_default().push(support);
                }
            }
        }
        Ok(Self { extracts, by })
    }

    // The requirements a withdrawal touches, each once.
    pub fn parents(&self) -> impl Iterator<Item = Key<ReqId>> + '_ {
        self.by.keys().copied()
    }

    // The scenarios of `requirement` a withdrawal addresses, with its claims.
    pub fn of_requirement(
        &self, requirement: Key<ReqId>,
    ) -> impl Iterator<Item = (ScnId, &[Support<'a>])> {
        self.by
            .get(&requirement)
            .into_iter()
            .flatten()
            .map(|(scenario, support)| (*scenario, support.as_slice()))
    }

    // Removes each scenario of `requirement` whose withdrawal wins against
    // the claim `restated` names as superseding it, and returns the winning
    // withdrawals' citations, a claim withdrawing two scenarios cited twice.
    // A tie is added to `unresolved`, and the scenario stands.
    pub fn apply(
        &self, requirement: Key<ReqId>, scenarios: &mut Vec<Scenario>,
        restated: &BTreeMap<String, Cited>, unresolved: &mut Vec<String>,
    ) -> Result<Vec<Cited>, Error> {
        let mut cited = Vec::new();
        for (scenario, support) in self.of_requirement(requirement) {
            let id = scenario.to_string();
            let mut choices = vec![Choice {
                record: false,
                support: support.to_vec(),
            }];
            if let Some(by) = restated.get(&id) {
                choices.push(Choice {
                    record: true,
                    support: vec![self.support(by)?],
                });
            }
            let Some(winner) = Choice::resolve(format!("{requirement}/{id}"), choices, unresolved)
            else {
                continue;
            };
            if winner.record {
                tracing::info!(
                    %requirement,
                    scenario = %id,
                    "outranked: a higher-ranked claim restates the withdrawn scenario"
                );
                continue;
            }
            scenarios.retain(|standing| standing.id != id);
            cited.extend(winner.support.into_iter().map(Support::cited));
        }
        Ok(cited)
    }

    // The claim a draft cites for a replacement, which the draft's review
    // held to the requirement's winning claims and criteria.
    fn support(&self, cited: &Cited) -> Result<Support<'a>, Error> {
        self.extracts
            .iter()
            .filter(|extract| extract.source == cited.source)
            .flat_map(|extract| {
                extract
                    .evidence
                    .claims
                    .iter()
                    .filter(|claim| {
                        matches!(claim.kind, ClaimKind::Requirement | ClaimKind::Criterion)
                    })
                    .filter(|claim| claim.id.as_deref() == Some(cited.claim.as_str()))
                    .map(move |claim| Support { extract, claim })
            })
            .next()
            .ok_or_else(|| {
                server_error!("a replacement cites `{cited}`, which no claim of the run is")
            })
    }
}
