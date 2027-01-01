//! A change store over one GitHub repository's issues.

use std::sync::Arc;

use emery_change_host::store::{
    Access, Delivery, Entry, Failure, Id, Milestone, Page, Request, State, Summary,
};
use emery_change_host::{Answer, Backend};
use omnia_wasi_keyvalue::Bucket;

use crate::api::{Fault, Github, Repository};
use crate::body::Payload;
use crate::history::{self, Expected, Issue, Outcome};
use crate::journal::{Journal, Pending};

/// A change store over the issues of one GitHub repository, opened for one run.
pub struct Store {
    github: Github,
    journal: Journal,
    owner: String,
    name: String,
    // the repository as resolved when the store opened, and confirmed when writable
    repository: Repository,
    writes: Writes,
}

// What a run opened the store to write.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writes {
    Nothing,
    // create, refine and abandon
    Edits,
    // complete
    Deliveries,
}

// What one write does to an open change.
enum Change {
    Refine(Box<Request>, String),
    Abandon,
    Complete(Delivery),
}

// What the newest issues hold of one request's creation.
enum Created {
    None,
    One(u64),
    Several,
}

impl Store {
    /// Opens the store over the repository `destination` names, `owner/repository`.
    ///
    /// Reading needs no confirmation. With [`Access::Edit`], the store
    /// creates, refines and abandons changes; with [`Access::Deliver`], it
    /// completes them. Either writes only when the confirmation is the
    /// resolved destination's, and checks the repository again before each
    /// write. `journal` keeps the writes that have not settled.
    ///
    /// # Errors
    ///
    /// - [`Failure::Invalid`] for a destination that is not `owner/repository`.
    /// - [`Failure::Denied`] without a credential, or for a repository the
    ///   credential cannot see.
    /// - [`Failure::Unconfirmed`] for edit or deliver access without the
    ///   destination's confirmation.
    /// - [`Failure::Unavailable`] when GitHub cannot answer.
    pub async fn open(
        github: Github, journal: Arc<dyn Bucket>, destination: &str, access: Access,
    ) -> Result<Self, Failure> {
        let part = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        };
        let Some((owner, name)) =
            destination.split_once('/').filter(|(owner, name)| part(owner) && part(name))
        else {
            return Err(Failure::Invalid(format!(
                "`{destination}` is not a repository as `owner/repository`"
            )));
        };
        let (writes, confirmation) = match access {
            Access::Read => (Writes::Nothing, None),
            Access::Edit(confirmation) => (Writes::Edits, Some(confirmation)),
            Access::Deliver(confirmation) => (Writes::Deliveries, Some(confirmation)),
        };
        let repository = github.resolve(owner, name).await?.repository;
        let destination = repository.destination();
        if let Some(confirmation) = confirmation
            && confirmation.as_deref() != Some(destination.confirmation.as_str())
        {
            return Err(Failure::Unconfirmed(destination));
        }
        Ok(Self {
            journal: Journal::new(journal, &repository.id),
            github,
            owner: owner.to_owned(),
            name: name.to_owned(),
            repository,
            writes,
        })
    }

    async fn issue(&self, id: Id) -> Result<(Repository, Option<Issue>), Failure> {
        // GitHub numbers issues with a 32-bit integer
        if id == 0 || id > i32::MAX.unsigned_abs().into() {
            return Err(Failure::NotFound);
        }
        self.github.issue(&self.owner, &self.name, id).await
    }

    async fn read(&self, id: Id) -> Result<Entry, Failure> {
        let (_, issue) = self.issue(id).await?;
        entry(&issue.ok_or(Failure::NotFound)?)
    }

    async fn list(&self, target: &str, cursor: Option<&str>, limit: u32) -> Result<Page, Failure> {
        if limit == 0 {
            return Err(Failure::Invalid("page size must be positive".into()));
        }
        // a cursor resumes after a change, within the page that held it
        let (mut after, mut page) = match cursor {
            None => (0, None),
            Some(cursor) => cursor
                .split_once(':')
                .filter(|(name, _)| *name == target)
                .and_then(|(_, rest)| rest.split_once(':'))
                .and_then(|(number, page)| {
                    let number = number.parse::<Id>().ok()?;
                    Some((number, (!page.is_empty()).then(|| page.to_owned())))
                })
                .ok_or_else(|| Failure::Invalid("invalid change cursor".into()))?,
        };
        let mut changes = Vec::<Summary>::new();
        loop {
            let listed = self.github.issues(&self.owner, &self.name, page.as_deref()).await?;
            let floor = after;
            for issue in listed.nodes.into_iter().filter(|issue| issue.number > floor) {
                // an issue whose payload cannot be read is no change to list;
                // reading it by number reports it incomplete
                let Some(Ok(payload)) = Payload::parse(&issue.body) else { continue };
                if payload.request.target != target || payload.state != State::Open {
                    continue;
                }
                if changes.len() == limit as usize {
                    let next = format!("{target}:{after}:{}", page.unwrap_or_default());
                    return Ok(Page {
                        changes,
                        next: Some(next),
                    });
                }
                after = issue.number;
                changes.push(Summary {
                    id: issue.number,
                    version: issue.version(),
                    title: payload.request.title,
                });
            }
            match listed.next {
                Some(next) => page = Some(next),
                None => return Ok(Page { changes, next: None }),
            }
        }
    }

    fn writable(&self, writes: Writes) -> Result<(), Failure> {
        if self.writes == writes { Ok(()) } else { Err(Failure::Denied) }
    }

    // Refuses a repository renamed, replaced or made visible to others since
    // the operator confirmed it.
    fn same(&self, repository: &Repository) -> Result<(), Failure> {
        if *repository == self.repository {
            return Ok(());
        }
        Err(Failure::Unconfirmed(repository.destination()))
    }

    // Settles each write the journal holds from what GitHub shows of it,
    // answering the issue a lost creation of the request with digest
    // `retrying` made, if one did. A lost creation of another request stays
    // in the journal for that request's retry. An edit that landed over
    // another, or that the history still cannot show, refuses this write and
    // is reported once, so a later write proceeds from a fresh read.
    async fn settle(&self, retrying: Option<&str>) -> Result<Option<Id>, Failure> {
        let mut landed = None;
        for (key, pending) in self.journal.pending().await? {
            let refused = match pending {
                Pending::Create { latest, digest } => {
                    if retrying != Some(digest.as_str()) {
                        continue;
                    }
                    match self.created(latest, &digest).await? {
                        Created::Several => Some(Failure::Uncertain(None)),
                        Created::One(number) => {
                            landed = Some(number);
                            None
                        }
                        Created::None => None,
                    }
                }
                Pending::Edit {
                    issue,
                    expected,
                    body,
                    doing,
                } => {
                    let (_, now) = self.issue(issue).await?;
                    match now.map_or(Outcome::Missing, |now| now.judge(&expected, &body, doing)) {
                        Outcome::Unclear => Some(Failure::Uncertain(Some(issue))),
                        Outcome::Over(intervening) => Some(Failure::Overwritten(intervening)),
                        Outcome::Landed(_) | Outcome::Missing => None,
                    }
                }
            };
            self.journal.clear(&key).await?;
            if let Some(failure) = refused {
                return Err(failure);
            }
        }
        Ok(landed)
    }

    // The issues numbered above `latest` that GitHub created holding the
    // request with `digest`, whatever has been saved over them since. An
    // issue whose history no longer holds its created body may be one.
    async fn created(&self, latest: Id, digest: &str) -> Result<Created, Failure> {
        let mut found = Vec::new();
        let mut page = None;
        loop {
            let listed = self.github.recent(&self.owner, &self.name, page.as_deref()).await?;
            let mut older = false;
            for issue in listed.nodes {
                if issue.number <= latest {
                    older = true;
                    continue;
                }
                let Some(created) = issue.created else {
                    return Ok(Created::Several);
                };
                if let Some(Ok(payload)) = Payload::parse(&created)
                    && payload.previous.is_none()
                    && payload.state == State::Open
                    && payload.digest == digest
                {
                    found.push(issue.number);
                }
            }
            match listed.next {
                Some(next) if !older => page = Some(next),
                _ => break,
            }
        }
        Ok(match found[..] {
            [] => Created::None,
            [number] => Created::One(number),
            _ => Created::Several,
        })
    }

    async fn create(&self, request: Request, digest: String) -> Result<Entry, Failure> {
        self.writable(Writes::Edits)?;
        let body = Payload {
            previous: None,
            state: State::Open,
            request: request.clone(),
            digest: digest.clone(),
        }
        .render()?;
        // an earlier creation of this very request that landed is this one
        if let Some(number) = self.settle(Some(&digest)).await? {
            return self.read(number).await;
        }

        let resolved = self.github.resolve(&self.owner, &self.name).await?;
        self.same(&resolved.repository)?;
        let pending = Pending::Create {
            latest: resolved.latest,
            digest: digest.clone(),
        };
        let key = self.journal.record(&pending).await?;
        let number = match self.github.create(&self.repository.id, &request.title, &body).await {
            Ok(number) => number,
            Err(Fault::Refused(failure)) => {
                self.journal.clear(&key).await?;
                return Err(failure);
            }
            Err(Fault::Lost) => match self.created(resolved.latest, &digest).await {
                Ok(Created::One(number)) => number,
                _ => return Err(Failure::Uncertain(None)),
            },
        };

        // read back: the issue as created must hold the body sent
        let Ok((_, Some(issue))) = self.issue(number).await else {
            return Err(Failure::Uncertain(None));
        };
        let Outcome::Landed(version) = issue.created(&body) else {
            return Err(Failure::Uncertain(None));
        };
        self.journal.clear(&key).await?;
        Ok(Entry {
            id: number,
            version,
            state: State::Open,
            request,
            digest,
            milestone_of: None,
        })
    }

    // Writes `change` over the open change `id` at the version `expected`.
    async fn edit(&self, id: Id, expected: &str, change: Change) -> Result<Entry, Failure> {
        self.writable(match change {
            Change::Refine(..) | Change::Abandon => Writes::Edits,
            Change::Complete(_) => Writes::Deliveries,
        })?;
        self.settle(None).await?;
        let (repository, issue) = self.issue(id).await?;
        self.same(&repository)?;
        let issue = issue.ok_or(Failure::NotFound)?;
        let current = entry(&issue)?;
        if let (Change::Complete(built), State::Completed(delivery)) = (&change, &current.state) {
            if delivery != built || current.digest != built.digest {
                return Err(Failure::Conflict);
            }
            return completed(&issue, current, expected);
        }
        if current.version != expected || current.state != State::Open {
            return Err(Failure::Conflict);
        }
        let (state, request, digest) = match change {
            Change::Refine(request, _) if request.target != current.request.target => {
                return Err(Failure::Conflict);
            }
            Change::Refine(request, digest) => (State::Open, *request, digest),
            Change::Abandon => (State::Abandoned, current.request, current.digest),
            Change::Complete(built) if built.digest != current.digest => {
                return Err(Failure::Conflict);
            }
            Change::Complete(built) => (State::Completed(built), current.request, current.digest),
        };
        // abandonment and completion change the state, so their bodies need
        // no previous version to differ, and stay within the size an open
        // one checked
        let close = state != State::Open;
        let body = Payload {
            previous: (!close).then(|| expected.to_owned()),
            state: state.clone(),
            request: request.clone(),
            digest: digest.clone(),
        }
        .render()?;

        let doing = Expected {
            renamed: request.title != issue.title,
            closed: close && issue.state == history::State::Open,
        };
        let intended = history::digest(&body);
        let pending = Pending::Edit {
            issue: id,
            expected: expected.to_owned(),
            body: intended.clone(),
            doing,
        };
        let key = self.journal.record(&pending).await?;
        if let Err(Fault::Refused(failure)) =
            self.github.update(&issue.id, &request.title, &body, close).await
        {
            self.journal.clear(&key).await?;
            return Err(failure);
        }

        // whether the reply came or was lost, the history decides
        let Ok((_, Some(now))) = self.issue(id).await else {
            return Err(Failure::Uncertain(Some(id)));
        };
        match now.judge(expected, &intended, doing) {
            Outcome::Landed(version) => {
                self.journal.clear(&key).await?;
                Ok(Entry {
                    id,
                    version,
                    state,
                    request,
                    digest,
                    milestone_of: None,
                })
            }
            Outcome::Over(intervening) => {
                self.journal.clear(&key).await?;
                Err(Failure::Overwritten(intervening))
            }
            Outcome::Missing | Outcome::Unclear => Err(Failure::Uncertain(Some(id))),
        }
    }
}

// The answer to completing `current` again with the delivery it records, at
// the version `expected`: the version that completion left, or the one it
// directly followed, writes nothing; any other conflicts.
fn completed(issue: &Issue, current: Entry, expected: &str) -> Result<Entry, Failure> {
    if current.version == expected {
        return Ok(current);
    }
    let body = Payload {
        previous: None,
        state: current.state.clone(),
        request: current.request.clone(),
        digest: current.digest.clone(),
    }
    .render()?;
    // the completion restored the request's title if it found another, so
    // a title that stands as the request's may carry that rename
    let doing = Expected {
        renamed: issue.title == current.request.title,
        closed: true,
    };
    match issue.judge(expected, &history::digest(&body), doing) {
        Outcome::Landed(version) if version == current.version => Ok(current),
        _ => Err(Failure::Conflict),
    }
}

// The change `issue` keeps, at the version it was read at.
fn entry(issue: &Issue) -> Result<Entry, Failure> {
    let payload = Payload::parse(&issue.body).ok_or(Failure::NotFound)??;
    if !issue.consistent() {
        return Err(Failure::Incomplete);
    }
    Ok(Entry {
        id: issue.number,
        version: issue.version(),
        state: payload.state,
        request: payload.request,
        digest: payload.digest,
        milestone_of: None,
    })
}

// Why the store refuses to open a milestone.
const NO_MILESTONES: &str = "the github store keeps no milestones yet; open milestones of a \
     change kept in the `local` store";

impl Backend for Store {
    fn conditional_update(&self) -> bool {
        false
    }

    // The store keeps no milestones yet, so it refuses a link before any
    // write and lists none.
    fn create(
        &self, request: Request, digest: String, milestone_of: Option<Id>,
    ) -> Answer<'_, Entry> {
        if milestone_of.is_some() {
            return Box::pin(std::future::ready(Err(Failure::Invalid(NO_MILESTONES.into()))));
        }
        Box::pin(self.create(request, digest))
    }

    fn read(&self, id: Id) -> Answer<'_, Entry> {
        Box::pin(self.read(id))
    }

    fn milestones(&self, _id: Id) -> Answer<'_, Vec<Milestone>> {
        Box::pin(std::future::ready(Ok(Vec::new())))
    }

    fn list<'a>(
        &'a self, target: &'a str, cursor: Option<&'a str>, limit: u32,
    ) -> Answer<'a, Page> {
        Box::pin(self.list(target, cursor, limit))
    }

    fn update<'a>(
        &'a self, id: Id, expected: &'a str, request: Request, digest: String,
    ) -> Answer<'a, Entry> {
        Box::pin(self.edit(id, expected, Change::Refine(Box::new(request), digest)))
    }

    fn abandon<'a>(&'a self, id: Id, expected: &'a str) -> Answer<'a, ()> {
        Box::pin(async move { self.edit(id, expected, Change::Abandon).await.map(drop) })
    }

    fn complete<'a>(&'a self, built: Delivery, expected: &'a str) -> Answer<'a, ()> {
        Box::pin(async move {
            let id = built.id;
            self.edit(id, expected, Change::Complete(built)).await.map(drop)
        })
    }
}
