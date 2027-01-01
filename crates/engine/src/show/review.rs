//! Projects a saved change request and its resolution as the review `emery show change` prints.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use anyhow::Context as _;
use omnia_sdk::Error;
use serde_json::{Value, json};

use super::ShowOutput;
use crate::blueprint::Blueprint;
use crate::change::{Entry, Planned, Resolved, State};

impl ShowOutput {
    // The review of change `entry` as `resolved` resolves it, under the
    // proposal ID, listing `milestones` where a plan divides it.
    pub(crate) fn review(
        entry: &Entry, resolved: &Resolved, milestones: Option<&[Planned]>,
    ) -> Result<Self, Error> {
        let review = Review {
            entry,
            resolved,
            milestones,
        };
        Ok(Self {
            body: review.to_string(),
            revision: resolved.proposal.clone(),
            document: review.document()?,
        })
    }
}

struct Review<'a> {
    entry: &'a Entry,
    resolved: &'a Resolved,
    milestones: Option<&'a [Planned]>,
}

impl Review<'_> {
    fn moved(&self) -> bool {
        self.entry.request.authored_at != self.resolved.base
    }

    // The commit that delivered a completed change.
    fn delivered(&self) -> Option<&str> {
        match &self.entry.state {
            State::Completed(delivery) => Some(&delivery.commit),
            State::Open | State::Abandoned => None,
        }
    }

    // The proposed requirements no recorded example names.
    fn unproven(&self) -> Vec<String> {
        let proposed = &self.resolved.proposed;
        let examples = proposed.contracts().iter().filter(|contract| contract.is_example());
        proposed
            .unproven(examples.flat_map(|example| example.requirements.iter().map(String::as_str)))
    }

    // The review as typed JSON: the request, the resolution, a completed
    // change's delivery commit, and the three proposed documents.
    fn document(&self) -> Result<Value, Error> {
        let (request, resolved) = (&self.entry.request, self.resolved);
        let proposed = &resolved.proposed;
        let changes = resolved.changes.detailed();
        let mut document = json!({
            "change": self.entry.id,
            "state": self.entry.state.to_string(),
            "target": request.target,
            "title": request.title,
            "intent": request.intent,
            "authored-at": request.authored_at,
            "base": resolved.base,
            "proposal": resolved.proposal,
            "moved": self.moved(),
            "already-applied": resolved.applied,
            "changes": serde_json::to_value(&changes).context("the change list does not serialise")?,
            "affected": resolved.changes.affected(),
            "unproven": self.unproven(),
            "numbered": resolved.numbered,
            "intervening": resolved.intervening,
            "work-items": request.work_items,
            "citations": request.citations,
            "spec": serde_json::to_value(proposed.spec()).context("the proposed spec does not serialise")?,
            "design": serde_json::to_value(proposed.design()).context("the proposed design does not serialise")?,
            "contracts": serde_json::to_value(proposed.contract_document()).context("the proposed contracts do not serialise")?,
        });
        if let Some(commit) = self.delivered() {
            document["commit"] = json!(commit);
        }
        if let Some(of) = self.entry.milestone_of {
            document["milestone-of"] = json!(of);
        }
        if let Some(milestones) = self.milestones {
            document["milestones"] =
                serde_json::to_value(milestones).context("the milestones do not serialise")?;
        }
        Ok(document)
    }

    // `# Change <n>: <title>`, the intent and each work item.
    fn write_request(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let request = &self.entry.request;
        let numbered = &self.resolved.numbered;
        write!(f, "# Change {}: {}\n\n", self.entry.id, request.title)?;
        if let Some(of) = self.entry.milestone_of {
            writeln!(f, "A milestone of change {of}, reviewed, approved and built on its own.\n")?;
        }
        writeln!(f, "{}", request.intent)?;
        f.write_str("\n## Work items\n\n")?;
        for item in &request.work_items {
            let records = item.records.iter().map(|id| named(id, numbered));
            writeln!(f, "- `{}` {}: {}", item.id, item.title, joined(records))?;
        }
        Ok(())
    }

    // Where a plan divides the change, each milestone in delivery order.
    fn write_milestones(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let Some(milestones) = self.milestones else { return Ok(()) };
        write!(
            f,
            "\n## Milestones\n\nThe `[plan]` table divides this change into {} milestones, \
             delivered in order. The proposal below is still the whole change.\n\n",
            milestones.len()
        )?;
        for (number, milestone) in (1..).zip(milestones) {
            writeln!(
                f,
                "{number}. {}: adds {}, {} and {}",
                milestone.records.join(", "),
                counted(milestone.requirements, "requirement"),
                counted(milestone.scenarios, "scenario"),
                counted(milestone.examples, "recorded example")
            )?;
        }
        Ok(())
    }

    // For a completed change, the commit that delivered it.
    fn write_delivery(&self, f: &mut Formatter<'_>, commit: &str) -> fmt::Result {
        write!(
            f,
            "\n## Delivered\n\nCommit `{commit}` delivered this proposal, built over `{}`. The \
             change is completed, so it is never built again.\n",
            self.resolved.base
        )
    }

    // Once the target has moved, that the proposal needs a fresh review, and
    // which operations no longer change anything.
    fn write_base(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if !self.moved() {
            return Ok(());
        }
        let applied = &self.resolved.applied;
        write!(
            f,
            "\n## The base moved\n\nThe change was authored at `{}`, and what is current is now \
             `{}`. The proposal ID binds the new base, so review and approve it again.\n\n",
            self.entry.request.authored_at, self.resolved.base
        )?;
        if applied.is_empty() {
            return f.write_str("Every operation the change makes still applies.\n");
        }
        writeln!(
            f,
            "These operations change nothing, since what is current holds them already: {}.",
            joined(applied.0.iter().map(ToString::to_string))
        )
    }

    // The records Git added since the request was authored, beside the
    // request's own additions.
    fn write_additions(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let resolved = self.resolved;
        if resolved.intervening.is_empty() {
            return Ok(());
        }
        f.write_str(
            "\n## Additions to compare\n\nGit added these records after the change was authored. \
             They are never matched to the change's additions. If one describes the same \
             behaviour as an addition, author the change again over the current \
             specification.\n\nAdded in Git:\n\n",
        )?;
        for id in &resolved.intervening {
            self.write_item(f, id, id)?;
        }
        f.write_str("\nAdded by this change:\n\n")?;
        if resolved.numbered.is_empty() {
            f.write_str("- none\n")?;
        }
        for (placeholder, id) in &resolved.numbered {
            self.write_item(f, &format!("{id} ({placeholder})"), id)?;
        }
        Ok(())
    }

    // `# Affected behaviours`, where a contract edit reaches any requirement.
    fn write_affected(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let affected = self.resolved.changes.affected();
        if affected.is_empty() {
            return Ok(());
        }
        f.write_str(
            "# Affected behaviours\n\nA contract edit reaches these requirements, edited or not. \
             Verify each against the proposed contracts.\n\n",
        )?;
        for id in affected {
            self.write_item(f, id, id)?;
        }
        f.write_str("\n")
    }

    // One line naming the unproven requirements, where there are any.
    fn write_unproven(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let unproven = self.unproven();
        if unproven.is_empty() {
            return Ok(());
        }
        writeln!(f, "Unproven requirements, with no recorded example: {}\n", unproven.join(", "))
    }

    // One list item: `label`, and what the record `id` is about, read from
    // the proposal or else from what is current.
    fn write_item(&self, f: &mut Formatter<'_>, label: &str, id: &str) -> fmt::Result {
        let (proposed, current) = (&self.resolved.proposed, &self.resolved.current);
        match headline(proposed, id).or_else(|| headline(current, id)) {
            Some(headline) => writeln!(f, "- {label}: {headline}"),
            None => writeln!(f, "- {label}"),
        }
    }
}

impl Display for Review<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let (request, resolved) = (&self.entry.request, self.resolved);
        let proposed = &resolved.proposed;
        write!(
            f,
            "---\nchange: {}\nstate: {}\nproposal: {}\ntarget: {}\nauthored-at: {}\nbase: {}\n",
            self.entry.id,
            self.entry.state,
            resolved.proposal,
            request.target,
            request.authored_at,
            resolved.base
        )?;
        if let Some(commit) = self.delivered() {
            writeln!(f, "commit: {commit}")?;
        }
        if let Some(of) = self.entry.milestone_of {
            writeln!(f, "milestone-of: {of}")?;
        }
        f.write_str("---\n\n")?;
        self.write_request(f)?;
        self.write_milestones(f)?;

        // a completed change shows its delivery; the rest guide an approval
        if let Some(commit) = self.delivered() {
            self.write_delivery(f, commit)?;
        } else {
            self.write_base(f)?;
            self.write_additions(f)?;
        }
        write!(f, "\n{}\n", resolved.changes.detailed())?;
        self.write_affected(f)?;
        self.write_unproven(f)?;
        write!(f, "{}\n{}\n{}", proposed.spec(), proposed.design(), proposed.contract_document())
    }
}

// A record the request names, with the permanent ID a placeholder took.
fn named(id: &str, numbered: &BTreeMap<String, String>) -> String {
    numbered.get(id).map_or_else(|| id.to_owned(), |permanent| format!("{permanent} ({id})"))
}

// A requirement's subject, a decision's title or a contract's name.
fn headline<'a>(blueprint: &'a Blueprint, id: &str) -> Option<&'a str> {
    let requirement = blueprint.requirements().iter().find(|r| r.id == id).map(|r| &r.subject);
    let decision = || blueprint.decisions().iter().find(|d| d.id == id).map(|d| &d.title);
    let contract = || blueprint.contracts().iter().find(|c| c.id == id).map(|c| &c.name);
    requirement.or_else(decision).or_else(contract).map(String::as_str)
}

// `count` of `noun`, as in `1 scenario` or `0 scenarios`.
fn counted(count: usize, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}

fn joined(items: impl Iterator<Item = String>) -> String {
    items.collect::<Vec<_>>().join(", ")
}
