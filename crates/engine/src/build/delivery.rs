//! Finds a change's delivery on its target's result branch, proves it from Git, and finishes the change without building again.
//!
//! A candidate's message is its receipt: trailers naming the proposal, the
//! change store, the change and the digest of the change's version built.
//! A receipt proves nothing alone. A commit delivers a change only when it is
//! reachable from the result branch and the proposal ID recomputed from its
//! first parent and its `spec/` is the one its receipt names.

use omnia_sdk::{Error, bad_request};
use serde_json::json;

use super::{BuildInput, BuildOutput, DELIVERED_AS, Publication, complete, naming, published};
use crate::change::{Delivery, Entry, Id, Named, Resolved, State, identify};
use crate::current::{Base, Current};
use crate::show::DELIVERY_LOST;
use crate::vcs::{BuildRepo, SPECIFICATION};

// The trailers a candidate's message carries: what it delivers.
pub struct Receipt {
    pub proposal: String,
    pub store: String,
    pub change: Id,
    // The digest of the change's version built.
    pub request: String,
}

impl Receipt {
    // The candidate's whole message; a repair's carries its attempt last.
    pub fn message(&self, repairing: bool) -> String {
        let Self {
            proposal,
            store,
            change,
            request,
        } = self;
        let attempt = if repairing { "\nEmery-Attempt: 2" } else { "" };
        format!(
            "Build proposal {proposal}\n\nEmery-Proposal: {proposal}\nEmery-Store: {store}\n\
             Emery-Change: {change}\nEmery-Request: {request}{attempt}"
        )
    }

    // The receipt `message` carries; `None` unless its last paragraph is a
    // trailer block, every line `Key: value`, naming all four trailers.
    // Receipt lines quoted in the body, or beside prose, are no receipt.
    fn parse(message: &str) -> Option<Self> {
        let trailers = message.trim_end().rsplit("\n\n").next()?;
        let is_trailer = |line: &str| {
            line.split_once(": ")
                .is_some_and(|(key, _)| !key.is_empty() && !key.contains(char::is_whitespace))
        };
        if !trailers.lines().all(is_trailer) {
            return None;
        }
        let trailer = |name: &str| {
            let prefix = format!("{name}: ");
            trailers.lines().find_map(|line| line.strip_prefix(&prefix).map(str::to_owned))
        };
        Some(Self {
            proposal: trailer("Emery-Proposal")?,
            store: trailer("Emery-Store")?,
            change: trailer("Emery-Change")?.parse().ok()?,
            request: trailer("Emery-Request")?,
        })
    }
}

// Whether a commit's first parent and `spec/` resolve to the proposal its
// receipt or delivery names.
pub enum Proof {
    // The base it was built over: its first parent.
    Proven(String),
    // Why it does not, as a clause.
    Unproven(String),
}

impl Proof {
    // Whether `delivery`, change `id`'s in the store named `store`, carries
    // the receipt of what the store records and resolves to its proposal;
    // `None` when the result branch does not reach its commit.
    pub async fn recorded(
        repo: &BuildRepo, current: &Current, store: &str, id: Id, delivery: &Delivery,
    ) -> Result<Option<Self>, Error> {
        let commit = delivery.commit.as_str();
        let Some(tip) = &current.result else {
            return Ok(None);
        };
        let logged = repo.history(tip).await?.into_iter().find(|logged| logged.id == commit);
        let Some(logged) = logged else {
            // `history` leaves out a root the branch reaches, which carries
            // no receipt
            if repo.holds(commit).await? && repo.descends(commit, tip).await? {
                return Ok(Some(Self::Unproven("it has no parent".to_owned())));
            }
            return Ok(None);
        };
        let proof = match Receipt::parse(&logged.message) {
            Some(receipt)
                if receipt.store == store
                    && receipt.change == id
                    && receipt.proposal == delivery.proposal
                    && receipt.request == delivery.digest =>
            {
                Self::of(repo, &current.target, commit, &delivery.proposal).await?
            }
            _ => Self::Unproven("its message carries no receipt of that delivery".to_owned()),
        };
        Ok(Some(proof))
    }

    async fn of(
        repo: &BuildRepo, target: &str, commit: &str, proposal: &str,
    ) -> Result<Self, Error> {
        let Some(base) = repo.parent(commit).await? else {
            return Ok(Self::Unproven("it has no parent".to_owned()));
        };
        let Base::Blueprint { documents, .. } = Base::at(repo, commit).await? else {
            return Ok(Self::Unproven(format!(
                "its `{SPECIFICATION}/` holds no system specification"
            )));
        };
        let resolved = identify(target, &base, &documents);
        if resolved != proposal {
            return Ok(Self::Unproven(format!(
                "its parent and `{SPECIFICATION}/` resolve to proposal `{resolved}`, not the \
                 `{proposal}` it delivers"
            )));
        }
        Ok(Self::Proven(base))
    }
}

// Completed change `entry`, kept in the store named `store`, resolved
// against the base its `delivery` was built on, once Git proves it: the
// result branch of `current` reaches the commit, whose receipt and first
// parent resolve to the proposal the store records.
pub async fn delivered(
    repo: &BuildRepo, current: &Current, store: &str, entry: &Entry, delivery: &Delivery,
) -> Result<Resolved, Error> {
    let (id, commit, proposal) = (entry.id, &delivery.commit, &delivery.proposal);
    let unconfirmed = |why: &str| {
        bad_request!(
            "change {id} is completed by commit `{commit}`, but {why}, so that delivery cannot be \
             confirmed"
        )
    };
    let base = match Proof::recorded(repo, current, store, id, delivery).await? {
        Some(Proof::Proven(base)) => base,
        Some(Proof::Unproven(why)) => return Err(unconfirmed(&why)),
        None => {
            return Err(Error::not_found(
                "revision-not-found",
                format!(
                    "change {id} was completed as proposal `{proposal}` by commit `{commit}`, \
                     which result branch `{}` of `{}` {DELIVERY_LOST}",
                    current.branch,
                    repo.path()
                ),
            ));
        }
    };
    let resolved = entry.request.at(repo, &base).await?;
    if resolved.proposal != *proposal {
        return Err(unconfirmed(&format!(
            "the change resolves over its parent `{base}` to proposal `{}`, not `{proposal}`",
            resolved.proposal
        )));
    }
    Ok(resolved)
}

// What a build of `entry`, the version this run read, does with a delivery
// of it: `None` when the result branch holds none to act on, so the build
// proceeds; the report of a delivery the run finishes; or a refusal.
pub async fn resume(
    repo: &BuildRepo, current: &Current, store: &Named, entry: &Entry, input: &BuildInput,
) -> Result<Option<BuildOutput>, Error> {
    let resumed = Resumed {
        repo,
        current,
        entry,
        input,
    };
    match &entry.state {
        State::Abandoned => Ok(None),
        State::Completed(delivery) => resumed.completed(delivery).await.map(Some),
        State::Open => resumed.open(store).await,
    }
}

struct Resumed<'a> {
    repo: &'a BuildRepo,
    current: &'a Current,
    entry: &'a Entry,
    input: &'a BuildInput,
}

impl Resumed<'_> {
    // A completed change reports the delivery it records, once Git proves
    // it, and is never written again.
    async fn completed(&self, delivery: &Delivery) -> Result<BuildOutput, Error> {
        let (id, commit) = (self.entry.id, delivery.commit.as_str());
        if delivery.proposal != self.input.proposal {
            return Err(self.stale(&delivery.proposal, commit));
        }

        let proof =
            Proof::recorded(self.repo, self.current, &self.input.store.name, id, delivery).await?;
        let why = match proof {
            Some(Proof::Proven(base)) => return Ok(self.report(base, commit)),
            Some(Proof::Unproven(why)) => why,
            None => format!("result branch `{}` does not hold it", self.current.branch),
        };
        Err(Error::bad_request(
            "change-closed",
            format!(
                "change {id} is completed by commit `{commit}`, but {why}, so that delivery \
                 cannot be confirmed; open a new change instead"
            ),
        ))
    }

    // An open change finishes the delivery its version built, or refuses an
    // approval that would claim a delivery of it another way.
    async fn open(&self, store: &Named) -> Result<Option<BuildOutput>, Error> {
        let Some(tip) = &self.current.result else {
            return Ok(None);
        };
        let (id, branch) = (self.entry.id, &self.current.branch);

        // the delivery of the version this run read, else an earlier
        // version's the approval names
        let receipts: Vec<(String, Receipt)> = self
            .repo
            .history(tip)
            .await?
            .into_iter()
            .filter_map(|logged| {
                let receipt = Receipt::parse(&logged.message)?;
                (receipt.store == self.input.store.name && receipt.change == id)
                    .then_some((logged.id, receipt))
            })
            .collect();
        let delivered =
            receipts.iter().find(|(_, receipt)| receipt.request == self.entry.digest).or_else(
                || receipts.iter().find(|(_, receipt)| receipt.proposal == self.input.proposal),
            );
        let Some((commit, receipt)) = delivered else {
            return Ok(None);
        };

        // proven from Git, then held to this version and approval
        let base = match Proof::of(self.repo, &self.input.name, commit, &receipt.proposal).await? {
            Proof::Proven(base) => base,
            Proof::Unproven(why) => {
                return Err(bad_request!(
                    "commit `{commit}` on result branch `{branch}` carries the receipt of change \
                     {id} as proposal `{}`, but {why}, so whether the change was delivered \
                     cannot be established; nothing was built",
                    receipt.proposal
                ));
            }
        };
        let at = self.repo.path();
        if receipt.request != self.entry.digest {
            let moved = Error::conflict(
                "change-moved",
                format!(
                    "{}, but change {id} was edited after that version was built, so it was not \
                     completed; the newer version stands",
                    published(commit, branch)
                ),
            );
            return Err(naming(moved, &at, Some(commit), None));
        }
        if receipt.proposal != self.input.proposal {
            return Err(self.stale(&receipt.proposal, commit));
        }

        // the completion alone
        let delivered = Delivery {
            id,
            digest: self.entry.digest.clone(),
            proposal: receipt.proposal.clone(),
            commit: commit.clone(),
        };
        complete(store, self.entry, delivered, branch)
            .await
            .map_err(|error| naming(error, &at, Some(commit), None))?;
        Ok(Some(self.report(base, commit)))
    }

    // The refusal of an approval other than the `delivered` proposal that
    // `commit` delivers.
    fn stale(&self, delivered: &str, commit: &str) -> Error {
        Error::bad_request(
            "proposal-stale",
            format!(
                "change {} {DELIVERED_AS} `{delivered}` in commit `{commit}`, not the approved \
                 proposal `{}`; nothing was built or completed",
                self.entry.id, self.input.proposal
            ),
        )
        .with_detail(json!({
            "proposal": self.input.proposal,
            "delivered": delivered,
            "commit": commit,
        }))
    }

    fn report(&self, base: String, commit: &str) -> BuildOutput {
        BuildOutput {
            change: self.entry.id,
            proposal: self.input.proposal.clone(),
            target: self.input.name.clone(),
            repository: self.repo.path(),
            branch: self.current.branch.clone(),
            base,
            result: commit.to_owned(),
            publication: Publication::AlreadyPublished,
        }
    }
}
