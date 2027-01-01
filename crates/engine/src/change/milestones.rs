//! Divides a change request too large to build at once into milestones, as a [`Plan`] directs.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use emery_adapter::is_kebab;
use emery_adapter::spec::{Contract, Requirement, Specification};
use omnia_sdk::{Error, server_error};
use serde::{Deserialize, Deserializer, Serialize};

use super::resolve::{Resolved, apply};
use super::{Id, Request, WorkItem};
use crate::blueprint::{Blueprint, Record};
use crate::id::{self, is_placeholder};

/// How a change too large to build at once is divided into milestones.
///
/// A milestone is one of the ordered steps a change would be delivered in.
/// [`review`](crate::show::review) lists them for an open change that edits
/// more requirements than [`budget`](Self::budget), and
/// [`Action::Milestone`](super::Action::Milestone) opens the first as a
/// change of its own:
///
/// - each stem joins the current milestone when all its requirements fit,
///   and otherwise starts the next one;
/// - a stem with more requirements than `budget` fills milestones of
///   `budget` in the change's order;
/// - every decision, and each contract that names no requirement of the
///   change, goes with the first milestone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Plan {
    /// The most requirements one milestone adds, changes or retires.
    pub budget: NonZeroU32,
    /// The stems milestones take first, in this order, each lowercase kebab-case.
    ///
    /// Every other stem follows in the order the change holds it, and a stem
    /// the change does not hold is skipped.
    #[serde(default, deserialize_with = "stems")]
    pub order: Vec<String>,
}

fn stems<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    let order = Vec::<String>::deserialize(deserializer)?;
    if let Some(stem) = order.iter().find(|stem| !is_kebab(stem)) {
        return Err(serde::de::Error::custom(format!(
            "`order` entry `{stem}` is not a lowercase kebab-case stem"
        )));
    }
    Ok(order)
}

// One milestone: the records it holds, as the request names them, and how
// many requirements, scenarios and recorded examples it adds.
#[derive(Debug, Serialize)]
pub struct Planned {
    pub records: Vec<String>,
    pub requirements: usize,
    pub scenarios: usize,
    pub examples: usize,
}

impl Request {
    // The milestones `plan` divides the request into, `None` when it edits
    // no more requirements than the budget. Each milestone's cumulative
    // specification over `resolved` is held to a specification's rules, and
    // one that breaks them is a server error naming the milestone.
    pub(crate) fn milestones(
        &self, plan: &Plan, resolved: &Resolved,
    ) -> Result<Option<Vec<Planned>>, Error> {
        let Some(cut) = Cut::new(self, plan) else { return Ok(None) };

        // each milestone's records, held to a specification's rules with
        // the milestones before it
        let numbered = self.numbered_scenarios(&resolved.used, resolved.current.requirements())?;
        let applied: BTreeSet<&str> =
            resolved.applied.0.iter().map(|change| change.id.as_str()).collect();
        let mut milestones = Vec::with_capacity(cut.count);
        for k in 0..cut.count {
            let refused = |refusals: &[String]| {
                server_error!(
                    "the `[plan]` table cuts milestone {} of the change for target `{}` into a \
                     specification that breaks its rules: {}",
                    k + 1,
                    self.target,
                    refusals.join("; ")
                )
            };
            let (base, proposed) = cut.through(k, &numbered, &applied, &refused)?;
            apply(&resolved.current, &resolved.used, &resolved.base, &base, &proposed, refused)?;
            milestones.push(cut.milestone(k));
        }
        Ok(Some(milestones))
    }

    // The request that opens the first milestone `plan` divides the request
    // into over `resolved`, `None` when it divides nothing. It holds every
    // record that milestone lists as the request holds it, an edit Git
    // already holds included, a definition naming only the requirements
    // delivered by then unless Git already holds it whole, authored at
    // `resolved`'s base, with one work item naming every record and the
    // citations of those records. Its title names the milestone's stems in
    // delivery order. `change` is the request's number, for the work item.
    pub(crate) fn first_milestone(
        &self, change: Id, plan: &Plan, resolved: &Resolved,
    ) -> Result<Option<Self>, Error> {
        if self.milestones(plan, resolved)?.is_none() {
            return Ok(None);
        }
        let Some(cut) = Cut::new(self, plan) else { return Ok(None) };
        let refused = |refusals: &[String]| {
            server_error!("the first milestone of change {change} breaks: {}", refusals.join("; "))
        };
        let (base, mut proposed) =
            cut.through(0, &self.proposed.requirements, &BTreeSet::new(), &refused)?;

        // a contract Git already holds as the request replaces it, whole,
        // since narrowing it would edit a record Git does not hold
        let applied: BTreeSet<&str> =
            resolved.applied.0.iter().map(|change| change.id.as_str()).collect();
        for contract in proposed.contracts.iter_mut().filter(|c| applied.contains(c.id.as_str())) {
            if let Some(whole) = self.proposed.contracts.iter().find(|c| c.id == contract.id) {
                contract.clone_from(whole);
            }
        }

        // the stems, as the cut places each requirement
        let mut stems: Vec<&str> = Vec::new();
        for &(id, _) in cut.walk.iter().filter(|&&(_, at)| at == 0) {
            let sides = self.proposed.requirements.iter().chain(&self.base.requirements);
            let subject = sides.filter(|r| r.id == id).map(|r| r.subject.as_str()).next();
            let stem = subject.map_or("", id::stem);
            if !stems.contains(&stem) {
                stems.push(stem);
            }
        }

        // the records, each named once: what the milestone proposes, then
        // what it retires
        let mut records: Vec<String> = Vec::new();
        for side in [&proposed, &base] {
            let ids = side.requirements.iter().map(|r| &r.id);
            let ids = ids.chain(side.decisions.iter().map(|d| &d.id));
            for id in ids.chain(side.contracts.iter().map(|c| &c.id)) {
                if !records.contains(id) {
                    records.push(id.clone());
                }
            }
        }

        let title = format!("{}: {}", self.title, stems.join(", "));
        let citations =
            self.citations.iter().filter(|c| records.contains(&c.record_id)).cloned().collect();
        Ok(Some(Self {
            target: self.target.clone(),
            authored_at: resolved.base.clone(),
            intent: self.intent.clone(),
            work_items: vec![WorkItem {
                id: "item-1".to_owned(),
                title: title.clone(),
                description: format!("The first milestone of change {change}."),
                records,
            }],
            title,
            base,
            proposed,
            citations,
        }))
    }
}

impl Request {
    // The records the request holds that `milestone`, a completed change
    // opened from it, delivered, by ID: each addition the milestone adds
    // under the same placeholder and headline, and each edit or retirement
    // whose original the milestone holds byte for byte.
    pub(crate) fn delivered_by(&self, milestone: &Self) -> BTreeSet<String> {
        let (ours, theirs) = (self, milestone);
        let mut records = BTreeSet::new();
        delivered(
            &mut records,
            (&ours.base.requirements, &ours.proposed.requirements),
            (&theirs.base.requirements, &theirs.proposed.requirements),
        );
        delivered(
            &mut records,
            (&ours.base.decisions, &ours.proposed.decisions),
            (&theirs.base.decisions, &theirs.proposed.decisions),
        );
        delivered(
            &mut records,
            (&ours.base.contracts, &ours.proposed.contracts),
            (&theirs.base.contracts, &theirs.proposed.contracts),
        );
        records
    }

    // Takes `delivered`, the records a milestone delivered of the request,
    // out of it, over `current`, what the current commit holds. `numbered`
    // gives the permanent ID each of the milestone's placeholders took.
    //
    // - A delivered definition the current commit holds as a definition
    //   stays as that record, widened to each requirement the request gives
    //   it, unless it names them all already. A contract delivered as an
    //   example, or in place of one, leaves, as an example names one
    //   requirement.
    // - Every other reference to a delivered placeholder names its
    //   permanent ID, a contract naming each requirement once.
    // - A record both sides then hold alike goes, and so does a work item's
    //   or citation's reference to a record that left, and a work item left
    //   naming none.
    pub(crate) fn carry(
        &mut self, delivered: &BTreeSet<String>, numbered: &BTreeMap<String, String>,
        current: &Blueprint,
    ) {
        let renamed = |id: &str| {
            let permanent = delivered.contains(id).then(|| numbered.get(id)).flatten();
            permanent.map_or_else(|| id.to_owned(), Clone::clone)
        };

        // each delivered contract Git holds, widened to what the request
        // gives it
        let mut widened = Vec::new();
        let definitions = self.proposed.contracts.iter().filter(|c| !c.is_example());
        for wanted in definitions.filter(|c| delivered.contains(&c.id)) {
            let held = current.contracts().iter().find(|c| c.id == renamed(&wanted.id));
            let Some(held) = held.filter(|held| !held.is_example()) else {
                continue;
            };
            let mut wide = held.clone();
            for requirement in wanted.requirements.iter().map(|id| renamed(id)) {
                if !wide.requirements.contains(&requirement) {
                    wide.requirements.push(requirement);
                }
            }
            if wide != *held {
                widened.push((held.clone(), wide));
            }
        }

        // the delivered records gone, the widened contracts in their place
        let kept = |id: &String| !delivered.contains(id);
        for side in [&mut self.base, &mut self.proposed] {
            side.requirements.retain(|r| kept(&r.id));
            side.decisions.retain(|d| kept(&d.id));
            side.contracts.retain(|c| kept(&c.id));
        }
        for (held, wide) in widened {
            self.base.contracts.push(held);
            self.proposed.contracts.push(wide);
        }
        for contract in &mut self.proposed.contracts {
            let mut named: Vec<String> = Vec::with_capacity(contract.requirements.len());
            for requirement in contract.requirements.iter().map(|id| renamed(id)) {
                if !named.contains(&requirement) {
                    named.push(requirement);
                }
            }
            contract.requirements = named;
        }
        unchanged(&mut self.base.requirements, &mut self.proposed.requirements);
        unchanged(&mut self.base.decisions, &mut self.proposed.decisions);
        unchanged(&mut self.base.contracts, &mut self.proposed.contracts);

        // the work items and citations, of what the request still holds
        let held = self.held();
        for item in &mut self.work_items {
            let records = item.records.iter().map(|id| renamed(id));
            item.records = records.filter(|id| held.contains(id)).collect();
        }
        self.work_items.retain(|item| !item.records.is_empty());
        for citation in &mut self.citations {
            citation.record_id = renamed(&citation.record_id);
        }
        self.citations.retain(|citation| held.contains(&citation.record_id));
    }
}

// Adds to `records` each record of one kind that a request holds as
// `base` and `proposed`, and that a milestone holding the originals `held`
// and the replacements and additions `adds` delivered.
fn delivered<R: Record>(
    records: &mut BTreeSet<String>, (base, proposed): (&[R], &[R]), (held, adds): (&[R], &[R]),
) {
    let added = proposed.iter().filter(|record| {
        is_placeholder(record.id(), R::PREFIX)
            && adds.iter().any(|a| a.id() == record.id() && a.headline() == record.headline())
    });
    let edited = base.iter().filter(|original| held.contains(original));
    records.extend(added.chain(edited).map(|record| record.id().to_owned()));
}

// Drops each record both sides hold alike.
fn unchanged<R: Record>(base: &mut Vec<R>, proposed: &mut Vec<R>) {
    let alike: BTreeSet<String> =
        base.iter().filter(|r| proposed.contains(r)).map(|r| r.id().to_owned()).collect();
    base.retain(|r| !alike.contains(r.id()));
    proposed.retain(|r| !alike.contains(r.id()));
}

// What a contract a request holds is by one milestone.
#[derive(PartialEq)]
enum Step {
    // As it stands before the change.
    Standing,
    Retired,
    // Replaced, naming the requirements delivered by then.
    Replaced(Contract),
}

// The milestone each requirement operation of a request falls in.
struct Cut<'a> {
    request: &'a Request,
    // each requirement the request adds, changes or retires, in delivery
    // order, with its milestone
    walk: Vec<(&'a str, usize)>,
    count: usize,
}

impl<'a> Cut<'a> {
    fn new(request: &'a Request, plan: &Plan) -> Option<Self> {
        // the requirement operations: each proposed requirement, then each
        // retirement, by the stem of its subject
        let proposed = &request.proposed.requirements;
        let retired =
            request.base.requirements.iter().filter(|r| !proposed.iter().any(|p| p.id == r.id));
        let operations: Vec<(&str, &str)> = proposed
            .iter()
            .chain(retired)
            .map(|requirement| (requirement.id.as_str(), id::stem(&requirement.subject)))
            .collect();
        let budget = usize::try_from(plan.budget.get()).unwrap_or(usize::MAX);
        if operations.len() <= budget {
            return None;
        }

        // the stems `order` names, then every other by its first operation
        let mut stems: Vec<&str> = Vec::new();
        let named = plan.order.iter().map(String::as_str);
        for stem in named.chain(operations.iter().map(|&(_, stem)| stem)) {
            if !stems.contains(&stem) && operations.iter().any(|&(_, held)| held == stem) {
                stems.push(stem);
            }
        }

        // each stem whole where it fits in what is left, else from the next
        // milestone, `budget` at a time
        let (mut walk, mut count, mut room) = (Vec::with_capacity(operations.len()), 0, 0);
        for stem in stems {
            let under: Vec<&str> =
                operations.iter().filter(|&&(_, held)| held == stem).map(|&(id, _)| id).collect();
            if under.len() > room {
                (count, room) = (count + 1, budget);
            }
            for id in under {
                if room == 0 {
                    (count, room) = (count + 1, budget);
                }
                walk.push((id, count - 1));
                room -= 1;
            }
        }
        Some(Self { request, walk, count })
    }

    // The milestone a requirement of the request falls in.
    fn of(&self, requirement: &str) -> Option<usize> {
        self.walk.iter().find(|&&(id, _)| id == requirement).map(|&(_, k)| k)
    }

    // Whether the request retires a requirement.
    fn retires(&self, requirement: &str) -> bool {
        let held = |side: &[Requirement]| side.iter().any(|r| r.id == requirement);
        held(&self.request.base.requirements) && !held(&self.request.proposed.requirements)
    }

    // The contracts the request holds by ID, each original beside its
    // replacement, replacements first in the request's order.
    fn contracts(&self) -> Vec<(&'a str, Option<&'a Contract>, Option<&'a Contract>)> {
        let (base, proposed) = (&self.request.base.contracts, &self.request.proposed.contracts);
        let original = |id: &str| base.iter().find(|c| c.id == id);
        let replaced = proposed.iter().map(|c| (c.id.as_str(), original(&c.id), Some(c)));
        let retired = base
            .iter()
            .filter(|c| !proposed.iter().any(|p| p.id == c.id))
            .map(|c| (c.id.as_str(), Some(c), None));
        replaced.chain(retired).collect()
    }

    // What a contract the request holds is by milestone `k`. A contract goes
    // with the first milestone holding a requirement its original or
    // replacement names, else the first. It names each requirement its
    // original names or the change leaves alone, and each other only from
    // the milestone that holds it. A replacement left naming none of a
    // nonempty list stands as its original while every requirement the
    // original names stands, and is refused once one retires, since an
    // empty list is system-wide.
    fn contract(
        &self, k: usize, original: Option<&Contract>, replacement: Option<&Contract>,
    ) -> Result<Step, String> {
        let named = original.into_iter().chain(replacement).flat_map(|c| &c.requirements);
        let first = named.filter_map(|id| self.of(id)).min().unwrap_or(0);
        if k < first {
            return Ok(Step::Standing);
        }
        let Some(replacement) = replacement else { return Ok(Step::Retired) };
        let covered = |id: &String| original.is_some_and(|c| c.requirements.contains(id));
        let delivered = |id: &String| covered(id) || self.of(id).is_none_or(|at| at <= k);
        let mut narrowed = replacement.clone();
        narrowed.requirements.retain(delivered);
        if narrowed.requirements.is_empty() && !replacement.requirements.is_empty() {
            let retired = |id: &String| self.retires(id) && self.of(id).is_some_and(|at| at <= k);
            if original.is_some_and(|c| !c.requirements.iter().any(retired)) {
                return Ok(Step::Standing);
            }
            return Err(format!(
                "`{}` would name no requirement delivered by then",
                replacement.id
            ));
        }
        if original == Some(&narrowed) {
            return Ok(Step::Standing);
        }
        Ok(Step::Replaced(narrowed))
    }

    // The records of milestones one to `k + 1` together, as a request's two
    // sides, leaving out each operation `applied` names, which changes
    // nothing. `numbered` is the request's proposed requirements with their
    // scenarios numbered.
    fn through(
        &self, k: usize, numbered: &[Requirement], applied: &BTreeSet<&str>,
        refused: &impl Fn(&[String]) -> Error,
    ) -> Result<(Specification, Specification), Error> {
        let request = self.request;
        let held = |id: &str| !applied.contains(id);
        let due = |id: &str| held(id) && self.of(id).is_some_and(|at| at <= k);
        let mut base = Specification {
            requirements: request
                .base
                .requirements
                .iter()
                .filter(|r| due(&r.id))
                .cloned()
                .collect(),
            decisions: request.base.decisions.iter().filter(|d| held(&d.id)).cloned().collect(),
            contracts: Vec::new(),
        };
        let mut proposed = Specification {
            requirements: numbered.iter().filter(|r| due(&r.id)).cloned().collect(),
            decisions: request.proposed.decisions.iter().filter(|d| held(&d.id)).cloned().collect(),
            contracts: Vec::new(),
        };
        for (id, original, replacement) in self.contracts() {
            if !held(id) {
                continue;
            }
            match self.contract(k, original, replacement).map_err(|why| refused(&[why]))? {
                Step::Standing => continue,
                Step::Retired => {}
                Step::Replaced(after) => proposed.contracts.push(after),
            }
            base.contracts.extend(original.cloned());
        }
        Ok((base, proposed))
    }

    // Milestone `k`: each record it changes, and what it adds. A contract is
    // listed in each milestone that changes it, so a widened one again.
    fn milestone(&self, k: usize) -> Planned {
        let request = self.request;
        let mut milestone = Planned {
            records: Vec::new(),
            requirements: 0,
            scenarios: 0,
            examples: 0,
        };

        // the requirements, in delivery order
        for &(id, _) in self.walk.iter().filter(|&&(_, at)| at == k) {
            milestone.records.push(id.to_owned());
            let Some(requirement) = request.proposed.requirements.iter().find(|r| r.id == id)
            else {
                continue;
            };
            let original = request.base.requirements.iter().find(|r| r.id == id);
            if original.is_none() {
                milestone.requirements += 1;
            }
            let held = |scenario: &str| {
                original.is_some_and(|o| o.scenarios.iter().any(|held| held.id == scenario))
            };
            milestone.scenarios += requirement.scenarios.iter().filter(|s| !held(&s.id)).count();
        }

        // every decision, in the first
        if k == 0 {
            let (base, proposed) = (&request.base.decisions, &request.proposed.decisions);
            let retired = base.iter().filter(|d| !proposed.iter().any(|p| p.id == d.id));
            milestone.records.extend(proposed.iter().chain(retired).map(|d| d.id.clone()));
        }

        // each contract this milestone changes
        for (id, original, replacement) in self.contracts() {
            let at = |k| self.contract(k, original, replacement).unwrap_or(Step::Standing);
            let (before, now) = (k.checked_sub(1).map_or(Step::Standing, at), at(k));
            if now == Step::Standing || before == now {
                continue;
            }
            milestone.records.push(id.to_owned());
            let added = before == Step::Standing && original.is_none();
            if added && replacement.is_some_and(Contract::is_example) {
                milestone.examples += 1;
            }
        }
        milestone
    }
}
