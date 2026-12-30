//! Resolves what is current for a target: its result branch, and what the commit it names holds.
//!
//! Every target has one result branch, `emery/<target>`, in its repository.
//! Once the branch exists its tip is current, wherever the checkout stands;
//! before it does, the commit the repository stands at is. [`Current`] reads
//! that commit's `spec/` alone and sorts it into a [`Base`]:
//!
//! - nothing to read, for a repository that is absent or has no commit, which
//!   [`Current::start`] gives its first commit;
//! - code with no `spec/`;
//! - a system specification.
//!
//! Anything else under `spec/` is refused, each refusal naming the commit.
//! No cache or saved change decides what is current.

use omnia_sdk::{Error, bad_request};

use crate::blueprint::{Blueprint, DOCUMENTS, Documents, Refusal};
use crate::files::{self, Entry, EntryKind};
use crate::vcs::{self, BuildRepo, SPECIFICATION, WorkingCopy};

// What is current for one target, read once by every verb that reads or
// changes it.
pub struct Current {
    pub target: String,
    // `emery/<target>`, the branch a passing build moves.
    pub branch: String,
    // The branch's tip; `None` before the branch exists, on first use.
    pub result: Option<String>,
    // The commit the repository stands at: the project checkout's head, a
    // clone's default branch, or a created repository's head.
    pub head: Option<String>,
    // The commit `base` was read at: the tip, else the head.
    pub commit: Option<String>,
    pub base: Base,
    checkout: Checkout,
    head_name: &'static str,
    repository: String,
}

// What the commit a target resolves to holds, read from its tree alone.
pub enum Base {
    // The repository is absent or has no commit.
    New,
    // The commit holds no `spec/`.
    Unmanaged,
    // The specification, and the bytes of each document as committed.
    Blueprint { blueprint: Blueprint, documents: Documents<Vec<u8>> },
}

// Where the repository's head stands against the result branch.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Checkout {
    // At the tip, behind it, or no branch yet: the tip is current.
    Behind,
    // Holding commits the tip lacks, the tip among its ancestors.
    Ahead,
    // Neither holds the other.
    Diverged,
}

impl Current {
    // Reads what is current for `target` in `repo`: the result branch's tip
    // where the branch exists, else the repository's head, and what its
    // `spec/` holds. Each refusal names the commit.
    pub async fn resolve(repo: &BuildRepo, target: &str) -> Result<Self, Error> {
        let branch = format!("emery/{target}");
        let (head, result) = repo.refs(&branch).await?;
        let mut current = Self {
            target: target.to_owned(),
            branch,
            result,
            head,
            commit: None,
            base: Base::New,
            checkout: Checkout::Behind,
            head_name: repo.head_name(),
            repository: repo.path(),
        };
        // the branch's tip, against the head
        current.checkout = match (&current.head, &current.result) {
            (Some(head), Some(tip)) if head != tip && !repo.descends(head, tip).await? => {
                if repo.descends(tip, head).await? { Checkout::Ahead } else { Checkout::Diverged }
            }
            _ => Checkout::Behind,
        };
        let Some(commit) = current.result.as_ref().or(current.head.as_ref()).cloned() else {
            return Ok(current);
        };

        // what is current is the base a proposal keeps byte for byte, so it
        // stands as Emery writes it; a past commit is read in any layout
        current.base = Base::at(repo, &commit).await?;
        if let Base::Blueprint { blueprint, documents } = &current.base {
            blueprint
                .laid_out(documents.each_ref().map(Vec::as_slice))
                .map_err(|refusal| refused(&refusal, &commit))?;
        }
        current.commit = Some(commit);
        tracing::info!(
            target = %current.target,
            branch = %current.branch,
            result = current.result.as_deref().unwrap_or("none"),
            commit = current.commit.as_deref().unwrap_or("none"),
            base = current.base.noun(),
            "resolved"
        );
        Ok(current)
    }

    // Refuses a run that would change the target while the repository's
    // head holds commits the result branch lacks: `checkout-ahead` when the
    // tip is among its ancestors, `checkout-diverged` otherwise.
    pub fn modifiable(&self) -> Result<(), Error> {
        let (Some(head), Some(tip)) = (&self.head, &self.result) else {
            return Ok(());
        };
        let (code, relation) = match self.checkout {
            Checkout::Behind => return Ok(()),
            Checkout::Ahead => ("checkout-ahead", "holds commits it lacks"),
            Checkout::Diverged => ("checkout-diverged", "has diverged from it"),
        };
        Err(Error::bad_request(
            code,
            format!(
                "`{}` of `{}` is at `{head}`, which {relation}: result branch `{}` is at `{tip}`; \
                 nothing was changed",
                self.head_name, self.repository, self.branch
            ),
        ))
    }

    // The specification the target holds, `None` while its repository is
    // absent or has no commit. Refuses `target-unmanaged` for code with no
    // specification.
    pub fn blueprint(&self) -> Result<Option<&Blueprint>, Error> {
        match &self.base {
            Base::New => Ok(None),
            Base::Blueprint { blueprint, .. } => Ok(Some(blueprint)),
            Base::Unmanaged => Err(self.unmanaged()),
        }
    }

    // What a proposal for `target` starts from: what `resolve` reads, once a
    // new target's repository has its first commit, an empty specification. Only a
    // repository the engine keeps is started. Refuses, for what it returns,
    // what `resolve`, `modifiable` and `unclaimed` refuse, and a project
    // checkout with no commit (`checkout-uncommitted`).
    pub async fn start(repo: &BuildRepo, target: &str) -> Result<Self, Error> {
        let mut current = Self::resolve(repo, target).await?;
        if current.commit.is_none() {
            repo.init().await?;
            current = Self::resolve(repo, target).await?;
        }
        current.modifiable()?;
        current.unclaimed(repo).await?;
        Ok(current)
    }

    // Refuses a result branch Git made, not a build: in a repository the
    // engine keeps, the branch standing at a commit with no parent holding
    // the empty specification. That is a first commit made on an initial branch Git
    // spelled `emery/<target>` (`init.defaultBranch`), and no build makes a
    // root commit, so the target would no longer read as new.
    pub async fn unclaimed(&self, repo: &BuildRepo) -> Result<(), Error> {
        let Some(tip) = &self.result else { return Ok(()) };
        let empty = self.holds_empty();
        if !repo.is_kept() || !empty || repo.parent(tip).await?.is_some() {
            return Ok(());
        }
        Err(bad_request!(
            "result branch `{}` of `{}` stands at `{tip}`, the repository's first commit: Git \
             named the repository's initial branch `{}`, as `init.defaultBranch` does, so the \
             first commit made the result branch and no build did; run `git -C {} branch -m {} \
             main`, then run again",
            self.branch,
            self.repository,
            self.branch,
            self.repository,
            self.branch
        ))
    }

    // Whether the target is new: a repository the engine keeps, with no
    // result branch, whose commit holds the empty specification `start`
    // gave it. A proposal for it states its first requirements, and its
    // first build has the adapter initialise the tree. A specification
    // emptied by retirement, or committed empty by hand, is not new.
    pub fn is_new(&self, repo: &BuildRepo) -> bool {
        self.result.is_none() && repo.is_kept() && self.holds_empty()
    }

    fn holds_empty(&self) -> bool {
        matches!(&self.base, Base::Blueprint { blueprint, .. } if *blueprint == Blueprint::empty())
    }

    // `spec-not-generated`: the target's repository is absent or has no
    // commit, so no specification is current for it.
    pub fn not_generated(&self) -> Error {
        Error::not_found(
            "spec-not-generated",
            format!(
                "no specification is current for target `{}`: `{}` has no commit",
                self.target, self.repository
            ),
        )
    }

    // `target-unmanaged`: code with no specification, so the target is not new and
    // there is no specification to read or start from.
    pub fn unmanaged(&self) -> Error {
        Error::bad_request(
            "target-unmanaged",
            format!(
                "{} holds code and no `{SPECIFICATION}/` specification, so the target is not new \
                 and has no specification to start from",
                self.located()
            ),
        )
    }

    // Where the commit read stands, for a refusal's description.
    fn located(&self) -> String {
        let commit = self.commit.as_deref().unwrap_or("none");
        match &self.result {
            Some(_) => format!("result branch `{}` at `{commit}`", self.branch),
            None => format!(
                "commit `{commit}`, `{}` of `{}` (result branch `{}` absent),",
                self.head_name, self.repository, self.branch
            ),
        }
    }
}

impl Base {
    // What `commit` of `repo` holds under `spec/`, read in a working copy
    // claimed for this read alone and removed once read, whatever any branch
    // names now. Refuses what `classify` refuses.
    pub async fn at(repo: &BuildRepo, commit: &str) -> Result<Self, Error> {
        let copy = WorkingCopy::read(&repo.path(), "revision", commit).await?;
        let base = classify(copy.path(), commit);
        vcs::settled(base, copy.remove().await)
    }

    const fn noun(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Unmanaged => "unmanaged",
            Self::Blueprint { .. } => "system specification",
        }
    }
}

// Sorts what the working copy at `at`, cut at `commit`, holds under `spec/`.
fn classify(at: &str, commit: &str) -> Result<Base, Error> {
    let root = files::list(at, ".")?;
    let Some(entry) = root.into_iter().find(|entry| entry.name == SPECIFICATION) else {
        return Ok(Base::Unmanaged);
    };
    if entry.kind != EntryKind::Directory {
        return Err(ambiguous(format!(
            "`{SPECIFICATION}` at commit `{commit}` is {}, where the specification directory goes",
            kind_noun(entry.kind)
        )));
    }
    let mut entries = files::list(at, SPECIFICATION)?;
    entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));

    // each document, where a file stands at its name
    let document = |name: &str| -> Result<Option<Vec<u8>>, Error> {
        match entries.iter().find(|entry| entry.name == name) {
            None => Ok(None),
            Some(Entry {
                kind: EntryKind::File,
                ..
            }) => files::read(at, &path(name)).map(Some),
            Some(entry) => Err(ambiguous(format!(
                "`{}` at commit `{commit}` is {}, where a document goes",
                path(name),
                kind_noun(entry.kind)
            ))),
        }
    };
    let documents = Documents::try_from_fn(document)?;
    let others: Vec<&Entry> =
        entries.iter().filter(|entry| !DOCUMENTS.contains(&entry.name.as_str())).collect();
    let read = Blueprint::read(documents.each_ref().map(Option::as_deref))
        .map_err(|refusal| refused(&refusal, commit))?;
    match (read, others.as_slice()) {
        (Some(blueprint), []) => Ok(Base::Blueprint {
            blueprint,
            documents: documents.map(Option::unwrap_or_default),
        }),
        (None, []) => Ok(Base::Unmanaged),
        (Some(_), others) => Err(ambiguous(format!(
            "`{SPECIFICATION}/` at commit `{commit}` holds {} beside the system specification, \
             and nothing but its three documents stands there",
            listed(others)
        ))),
        (None, others) => Err(ambiguous(format!(
            "`{SPECIFICATION}/` at commit `{commit}` holds {} and no system specification",
            listed(others)
        ))),
    }
}

fn refused(refusal: &Refusal, commit: &str) -> Error {
    Error::bad_request(
        refusal.code(),
        format!("`{SPECIFICATION}/` at commit `{commit}`: {refusal}"),
    )
}

fn ambiguous(description: String) -> Error {
    Error::bad_request("spec-ambiguous", description)
}

// The path a document's file lives at in the repository.
fn path(file: &str) -> String {
    format!("{SPECIFICATION}/{file}")
}

fn entry_name(entry: &Entry) -> String {
    match entry.kind {
        EntryKind::File => entry.name.clone(),
        EntryKind::Directory => format!("{}/", entry.name),
        EntryKind::Link => format!("{} (a symbolic link)", entry.name),
    }
}

fn listed(entries: &[&Entry]) -> String {
    entries.iter().map(|entry| format!("`{}`", entry_name(entry))).collect::<Vec<_>>().join(", ")
}

const fn kind_noun(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::File => "a file",
        EntryKind::Directory => "a directory",
        EntryKind::Link => "a symbolic link",
    }
}
