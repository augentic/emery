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
//! - a grammar 12 system specification;
//! - a grammar 11 pair;
//! - a grammar 10 revision.
//!
//! Anything else under `spec/` is refused, each refusal naming the commit.
//! No cache, label of a revision, or staged item decides what is current.

use omnia_sdk::{Error, bad_request};

use crate::blueprint::{Blueprint, DOCUMENTS, Documents};
use crate::files::{self, Entry, EntryKind};
use crate::pair::{Pair, Refusal};
use crate::revision::Revision;
use crate::vcs::{BuildRepo, REVISION, SPECIFICATION, WorkingCopy};

// The two documents of a pair, the only entries a pair's `spec/` holds.
const PAIR: [&str; 2] = ["design.json", "spec.json"];

// The three documents of a grammar 10 revision, in name order.
const LEGACY: [&str; 3] = ["design.json", "plan.json", "spec.json"];

// What is current for one target, read once by every verb that reads or
// changes it.
pub struct Current {
    pub target: String,
    // `emery/<target>`, the branch a seal and a build move.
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
    Blueprint(Blueprint),
    Pair { pair: Pair, spec: Vec<u8>, design: Vec<u8> },
    Legacy(Box<Legacy>),
}

// A grammar 10 revision as a commit holds it.
pub struct Legacy {
    pub id: String,
    pub revision: Revision,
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

        current.base = Base::at(repo, &commit).await?;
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

    // The grammar 11 pair the target holds, `None` while its repository is
    // absent or has no commit. Refuses `target-unmanaged` for code with no
    // pair, `spec-legacy` for grammar 10 and `spec-unsupported` for grammar 12.
    pub fn pair(&self) -> Result<Option<&Pair>, Error> {
        match &self.base {
            Base::New => Ok(None),
            Base::Pair { pair, .. } => Ok(Some(pair)),
            Base::Blueprint(_) => Err(Error::bad_request(
                "spec-unsupported",
                format!(
                    "{} holds a grammar 12 system specification, which is read-only",
                    self.located()
                ),
            )),
            Base::Unmanaged => Err(self.unmanaged()),
            Base::Legacy(legacy) => Err(Error::bad_request(
                "spec-legacy",
                format!(
                    "{} holds grammar 10 revision `{}`, which is never adopted as a grammar 11 \
                     pair: neither its seal nor any build of it shows its design constraints \
                     carried into one",
                    self.located(),
                    legacy.id
                ),
            )),
        }
    }

    // What a proposal for `target` starts from: what `resolve` reads, once a
    // new target's repository has its first commit, an empty pair. Only a
    // repository the engine keeps is started. Refuses, for what it returns,
    // what `resolve`, `modifiable` and `unclaimed` refuse, and a project
    // checkout with no commit (`base-not-sealed`).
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
    // the empty pair. That is a first commit made on an initial branch Git
    // spelled `emery/<target>` (`init.defaultBranch`), and no build makes a
    // root commit, so the target would no longer read as new.
    pub async fn unclaimed(&self, repo: &BuildRepo) -> Result<(), Error> {
        let Some(tip) = &self.result else { return Ok(()) };
        let empty = matches!(&self.base, Base::Pair { pair, .. } if *pair == Pair::empty());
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
    // result branch, whose commit holds the empty pair `start` gave it. A
    // proposal for it states its first requirements, and its first build
    // has the adapter initialise the tree. A pair emptied by retirement, or
    // committed empty by hand, is not new.
    pub fn is_new(&self, repo: &BuildRepo) -> bool {
        self.result.is_none()
            && repo.is_kept()
            && matches!(&self.base, Base::Pair { pair, .. } if *pair == Pair::empty())
    }

    // Why no revision is current for a target with no commit, for
    // `spec-not-generated`.
    pub fn absence(&self) -> String {
        format!("`{}` has no commit", self.repository)
    }

    // `target-unmanaged`: code with no pair, so the target is not new and
    // there is no specification to read or start from.
    pub fn unmanaged(&self) -> Error {
        Error::bad_request(
            "target-unmanaged",
            format!(
                "{} holds code and no `{SPECIFICATION}/` pair, so the target is not new and has \
                 no specification to start from",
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
    // What `commit` of `repo` holds under `spec/`, read in a working copy of
    // its own and removed once read, whatever any branch names now. Refuses
    // what `classify` refuses.
    pub async fn at(repo: &BuildRepo, commit: &str) -> Result<Self, Error> {
        let copy = WorkingCopy::cut(&repo.path(), REVISION, commit).await?;
        let base = classify(copy.path(), commit);
        copy.remove().await?;
        base
    }

    const fn noun(&self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Unmanaged => "unmanaged",
            Self::Blueprint(_) => "system specification",
            Self::Pair { .. } => "pair",
            Self::Legacy(_) => "legacy",
        }
    }
}

// Sorts what the working copy at `at`, cut at `commit`, holds under `spec/`.
// Without a grammar 12 stamp, a plan beside damaged or missing documents
// can still identify a hand-edited grammar 10 revision.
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
    let located = |why: &str| format!("`{SPECIFICATION}/` at commit `{commit}`: {why}");
    if let Some(blueprint) = Blueprint::read(&documents)
        .map_err(|refusal| Error::bad_request(refusal.code(), located(&refusal.to_string())))?
    {
        let others: Vec<_> =
            entries.iter().filter(|entry| !DOCUMENTS.contains(&entry.name.as_str())).collect();
        if !others.is_empty() {
            return Err(ambiguous(format!(
                "`{SPECIFICATION}/` at commit `{commit}` holds {} beside the grammar 12 system specification",
                listed(&others)
            )));
        }
        return Ok(Base::Blueprint(blueprint));
    }

    let Documents { spec, design, .. } = documents;
    let planned = entries.iter().any(|entry| entry.name == LEGACY[1]);
    match Pair::read(spec.as_deref(), design.as_deref()) {
        Err(Refusal::Legacy) => {
            Legacy::read(at, commit, &entries).map(|legacy| Base::Legacy(Box::new(legacy)))
        }
        Err(
            Refusal::Malformed { .. } | Refusal::MissingCompanion(_) | Refusal::MixedGrammar { .. },
        ) if planned => {
            Legacy::read(at, commit, &entries).map(|legacy| Base::Legacy(Box::new(legacy)))
        }
        Err(refusal) => Err(Error::bad_request(refusal.code(), located(&refusal.to_string()))),
        Ok(pair) => {
            let others: Vec<&Entry> =
                entries.iter().filter(|entry| !PAIR.contains(&entry.name.as_str())).collect();
            match (pair, others.as_slice()) {
                (Some(pair), []) => Ok(Base::Pair {
                    pair,
                    spec: spec.unwrap_or_default(),
                    design: design.unwrap_or_default(),
                }),
                (None, []) => Ok(Base::Unmanaged),
                (Some(_), others) => Err(ambiguous(format!(
                    "`{SPECIFICATION}/` at commit `{commit}` holds {} beside the grammar 11 \
                     pair, and nothing but `spec.json` and `design.json` stands there",
                    listed(others)
                ))),
                (None, others) => Err(ambiguous(format!(
                    "`{SPECIFICATION}/` at commit `{commit}` holds {} and no specification pair",
                    listed(others)
                ))),
            }
        }
    }
}

impl Legacy {
    // The three documents a seal writes whole, held to one revision: a tree
    // holding other entries, documents that read as no revision, or
    // documents that read as no one revision's were edited or merged by
    // hand, and are `spec-mismatch`.
    fn read(at: &str, commit: &str, entries: &[Entry]) -> Result<Self, Error> {
        let names: Vec<String> = entries.iter().map(entry_name).collect();
        if !names.iter().map(String::as_str).eq(LEGACY) {
            return Err(mismatch(format!(
                "`{SPECIFICATION}/` at commit `{commit}` holds {}, where the three documents of a \
                 grammar 10 revision should stand",
                listed(&entries.iter().collect::<Vec<_>>())
            )));
        }
        let [design, plan, spec] = LEGACY.map(|name| files::read(at, &path(name)));
        let (spec, design, plan) = (spec?, design?, plan?);
        let id = Revision::identify(&spec, &design, &plan);
        let revision = Revision::read(&id, &spec, &design, &plan)
            .map_err(|error| hand_merged(commit, "no revision", error.description()))?;
        let findings = revision.findings();
        if !findings.is_empty() {
            return Err(hand_merged(commit, "no one revision's", &findings.join("; ")));
        }
        Ok(Self { id, revision })
    }
}

// The refusal of grammar 10 documents edited or merged by hand.
fn hand_merged(commit: &str, what: &str, why: &str) -> Error {
    mismatch(format!(
        "`{SPECIFICATION}/` at commit `{commit}` holds documents that read as {what} ({why}), so \
         they were edited or merged by hand; a seal writes them whole"
    ))
}

fn mismatch(description: String) -> Error {
    Error::bad_request("spec-mismatch", description)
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
