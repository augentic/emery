//! Scripted `omnia:vcs` backend recording version-control operations.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use omnia::Grants;
use omnia::futures::FutureExt;
use omnia_wasi_vcs::{
    Change, CloneOptions, Conflict, Entry, Error, FutureResult, LogEntry, Merged, Place,
    Precondition, Rule, VcsClient,
};

use super::files::Files;

// The commit every unscripted `head` answers.
pub const HEAD: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a0f9e8d7c6";

// The commit an unscripted commit whose message opens with `word` answers: a
// full commit ID, `word`'s bytes in hex padded with zeros.
pub fn committed_as(word: &str) -> String {
    format!("{:0<40}", hex::encode(word.as_bytes()))
}

type Queued<T> = BTreeMap<String, VecDeque<Result<T, Error>>>;

#[derive(Clone, Debug, Default)]
struct History(BTreeMap<String, (String, Vec<String>)>);

impl History {
    fn parents(&self, id: &str) -> &[String] {
        self.0.get(id).map_or(&[], |(_, parents)| parents.as_slice())
    }

    fn reaches(&self, tip: &str, base: &str) -> bool {
        let mut pending = vec![tip];
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if id == base {
                return true;
            }
            if seen.insert(id) {
                pending.extend(self.parents(id).iter().map(String::as_str));
            }
        }
        false
    }

    fn ancestor(&self, revision: &str) -> Option<String> {
        if let Some(id) = revision.strip_suffix("^{commit}") {
            return self.0.contains_key(id).then(|| id.to_owned());
        }
        if let Some((id, n)) = revision.rsplit_once('^') {
            let nth = if n.is_empty() { 1 } else { n.parse::<usize>().ok()? };
            return self.parents(id).get(nth.checked_sub(1)?).cloned();
        }
        let (mut id, n) = revision.rsplit_once('~')?;
        for _ in 0..n.parse::<usize>().ok()? {
            id = self.parents(id).first()?;
        }
        Some(id.to_owned())
    }

    fn log<'a>(&'a self, mut tip: &'a str, base: &str) -> Vec<LogEntry> {
        let mut entries = Vec::new();
        while !self.reaches(base, tip) {
            let Some((message, parents)) = self.0.get(tip) else { break };
            entries.push(entry(tip, message));
            let Some(first) = parents.first() else { break };
            tip = first;
        }
        entries
    }
}

#[derive(Clone, Debug, Default)]
pub struct Queue<T>(Arc<Mutex<Queued<T>>>);

impl<T> Queue<T> {
    pub fn script(&self, location: &str, answer: Result<T, Error>) {
        self.0.lock().expect("queue").entry(location.to_owned()).or_default().push_back(answer);
    }

    pub fn clear(&self, location: &str) {
        self.0.lock().expect("queue").remove(location);
    }

    fn take(&self, location: &str) -> Option<Result<T, Error>> {
        self.0.lock().expect("queue").get_mut(location).and_then(VecDeque::pop_front)
    }

    fn drained(&self) -> Vec<String> {
        let queues = self.0.lock().expect("queue");
        queues.iter().filter(|(_, left)| !left.is_empty()).map(|(at, _)| at.clone()).collect()
    }
}

#[derive(Debug, Default)]
struct Branches {
    owners: BTreeMap<String, String>,
    tips: BTreeMap<(String, String), String>,
}

impl Branches {
    fn key(&self, place: &str, name: String) -> (String, String) {
        (self.owners.get(place).cloned().unwrap_or_else(|| place.to_owned()), name)
    }
}

#[derive(Clone, Debug, Default)]
pub struct VcsScript {
    pub pending: Queue<Vec<Change>>,
    pub heads: Queue<String>,
    pub resolves: Queue<String>,
    pub labelleds: Queue<String>,
    pub descends: Queue<bool>,
    pub logs: Queue<Vec<LogEntry>>,
    pub reads: Queue<Option<Entry>>,
    pub commits: Queue<Option<String>>,
    pub fetches: Queue<()>,
    pub inits: Queue<()>,
    pub clones: Queue<()>,
    pub adds: Queue<()>,
    pub removes: Queue<()>,
    // A competing move just before the label precondition is tested:
    // `Some` sets the tip, `None` deletes the branch. No script leaves it alone.
    pub labels: Queue<Option<String>>,
    history: Arc<Mutex<BTreeMap<String, History>>>,
    pub calls: Arc<Mutex<Vec<String>>>,
    pub messages: Arc<Mutex<Vec<String>>>,
    cut: Arc<Mutex<BTreeMap<String, String>>>,
    // the commit each branch stands at, by repository and name, as the
    // engine last moved it or a scripted read last answered it
    branches: Arc<Mutex<Branches>>,
    project: Arc<Mutex<Option<PathBuf>>>,
    inited: Arc<Mutex<BTreeSet<String>>>,
    // the repositories `init` created that no commit has landed in, whose
    // head is unborn
    unborn: Arc<Mutex<BTreeSet<String>>>,
    files: Arc<Mutex<Option<Files>>>,
    // the first commit another run lands in a repository, by repository
    // and how often the head has been read unborn since
    beside: Arc<Mutex<BTreeMap<String, (Beside, usize)>>>,
}

// A first commit another run makes while this run starts the same
// repository. At the run's first read of the head, which answers unborn,
// the other run is `writing` into the repository's directory. At the run's
// next read its commit stands, with `parents` and a separate `checkout`.
#[derive(Clone, Debug, Default)]
pub struct Beside {
    pub commit: String,
    pub parents: Vec<String>,
    pub writing: Vec<(String, Vec<u8>)>,
    pub checkout: Vec<(String, Vec<u8>)>,
}

impl VcsScript {
    pub fn commit_with_parents(&self, repo: &str, commit: &LogEntry, parents: &[&str]) {
        let parents = parents.iter().map(|id| (*id).to_owned()).collect();
        self.history
            .lock()
            .expect("history")
            .entry(repo.to_owned())
            .or_default()
            .0
            .insert(commit.id.clone(), (commit.message.clone(), parents));
    }

    pub fn history(&self, repo: &str, tip: &str, base: &str, entries: &[LogEntry]) {
        let mut histories = self.history.lock().expect("history");
        let history = histories.entry(repo.to_owned()).or_default();
        let mut parent = base;
        for (i, commit) in entries.iter().enumerate().rev() {
            let id = if i == 0 { tip } else { &commit.id };
            history.0.insert(id.to_owned(), (commit.message.clone(), vec![parent.to_owned()]));
            parent = id;
        }
        drop(histories);
    }

    // Has another run start `repo` beside this one.
    pub fn started_beside(&self, repo: &str, beside: Beside) {
        self.beside.lock().expect("beside").insert(repo.to_owned(), (beside, 0));
    }

    // Lands the commit another run makes in `key`, when its time has come.
    fn land_beside(&self, key: &str) -> Option<String> {
        let mut besides = self.beside.lock().expect("beside");
        // the host's `open` reads the head before the engine does, so the
        // run's first read is two
        let (beside, unborn_reads) = besides.get_mut(key)?;
        *unborn_reads += 1;
        if *unborn_reads <= 2 {
            let writing = beside.writing.clone();
            drop(besides);
            if let Some(files) = self.files.lock().expect("files").as_ref() {
                for (path, bytes) in writing {
                    files.holds_bytes(key, &path, &bytes);
                }
            }
            return None;
        }
        let (beside, _) = besides.remove(key)?;
        drop(besides);
        let parents: Vec<&str> = beside.parents.iter().map(String::as_str).collect();
        self.commit_with_parents(key, &entry(&beside.commit, "Start target"), &parents);
        if let Some(files) = self.files.lock().expect("files").as_ref() {
            files.checkout_files(&beside.commit, beside.checkout);
        }
        self.unborn.lock().expect("unborn").remove(key);
        self.cut.lock().expect("cut").insert(key.to_owned(), beside.commit.clone());
        Some(beside.commit)
    }

    pub fn bind_project(&self, root: &Path) {
        *self.project.lock().expect("project") = Some(root.to_path_buf());
    }

    pub fn bind_files(&self, files: Files) {
        *self.files.lock().expect("files") = Some(files);
    }

    pub fn mark_ready(&self, repo: &str) {
        self.inited.lock().expect("inited").insert(repo.to_owned());
        if self.occupy(repo) {
            self.cut.lock().expect("cut").entry(repo.to_owned()).or_insert_with(|| HEAD.to_owned());
        }
    }

    // Lays down the directory `repo` lives at, so the host opens it and the
    // scripted heads answer what it holds; whether a project is bound.
    pub fn occupy(&self, repo: &str) -> bool {
        let root = self.project.lock().expect("project").clone();
        let Some(root) = root.as_ref() else {
            return false;
        };
        let rel = repo.strip_prefix("./").unwrap_or(repo);
        fs::create_dir_all(root.join(rel)).expect("created repository directory");
        true
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().expect("calls").clone()
    }

    pub fn branch(&self, repo: &str, name: &str) -> Option<String> {
        let branches = self.branches.lock().expect("branches");
        branches.tips.get(&branches.key(repo, name.to_owned())).cloned()
    }

    pub fn assert_subsequence(&self, expected: &[String], reason: &str) {
        assert_subsequence(&self.calls(), expected, reason);
    }

    pub fn messages(&self) -> Vec<String> {
        self.messages.lock().expect("messages").clone()
    }

    pub fn assert_exhausted(&self) {
        let left: Vec<String> = [
            ("pending", self.pending.drained()),
            ("head", self.heads.drained()),
            ("resolve", self.resolves.drained()),
            ("labelled", self.labelleds.drained()),
            ("descends", self.descends.drained()),
            ("log", self.logs.drained()),
            ("read", self.reads.drained()),
            ("commit", self.commits.drained()),
            ("fetch", self.fetches.drained()),
            ("init", self.inits.drained()),
            ("clone", self.clones.drained()),
            ("add", self.adds.drained()),
            ("remove", self.removes.drained()),
            ("label", self.labels.drained()),
        ]
        .into_iter()
        .flat_map(|(op, ats)| ats.into_iter().map(move |at| format!("{op} {at}")))
        .collect();
        assert!(left.is_empty(), "scripted answers never consumed: {left:?}");
    }

    fn record(&self, call: String) {
        self.calls.lock().expect("calls").push(call);
    }

    fn forget(&self, at: &str) {
        self.cut.lock().expect("cut").remove(at);
    }
}

impl VcsClient for VcsScript {
    fn read(
        &self, repo: Place, revision: String, path: String, _limit: u64,
    ) -> FutureResult<Option<Entry>> {
        let key = self.place_key(&repo);
        self.record(format!("read {key} {revision} {path}"));
        let answer = self.reads.take(&format!("{revision} {path}")).unwrap_or_else(|| {
            let bytes = self
                .files
                .lock()
                .expect("files")
                .as_ref()
                .expect("bound")
                .committed_file(&revision, &path);
            Ok(bytes.map(Entry::File))
        });
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn resolve(&self, repo: Place, revision: String) -> FutureResult<String> {
        let key = self.place_key(&repo);
        self.record(format!("resolve {key} {revision}"));
        let answer = if revision.contains(['~', '^']) {
            self.history
                .lock()
                .expect("history")
                .get(&key)
                .and_then(|history| history.ancestor(&revision))
                .ok_or(Error::NotFound(revision))
        } else {
            self.resolves.take(&key).unwrap_or_else(|| Ok(format!("{revision}-commit")))
        };
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn descends(&self, repo: Place, ancestor: String, descendant: String) -> FutureResult<bool> {
        let key = self.place_key(&repo);
        self.record(format!("descends {key} {ancestor} {descendant}"));
        let answer = self.descends.take(&key).unwrap_or_else(|| {
            Ok(ancestor == descendant
                || self
                    .history
                    .lock()
                    .expect("history")
                    .get(&key)
                    .is_some_and(|history| history.reaches(&descendant, &ancestor)))
        });
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn head(&self, at: Place) -> FutureResult<String> {
        let key = self.place_key(&at);
        self.record(format!("head {key}"));
        let inited = self.inited.lock().expect("inited").contains(&key);
        let unborn = self.unborn.lock().expect("unborn").contains(&key);
        if let Some(commit) = unborn.then(|| self.land_beside(&key)).flatten() {
            return async move { Ok(commit) }.boxed();
        }
        let answer = if unborn {
            self.heads.take(&key);
            Err(Error::NotFound("HEAD".to_owned()))
        } else if inited {
            match self.heads.take(&key) {
                Some(Ok(head)) => Ok(head),
                _ => Ok(self
                    .cut
                    .lock()
                    .expect("cut")
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| HEAD.to_owned())),
            }
        } else {
            self.heads.take(&key).unwrap_or_else(|| {
                let cut = self.cut.lock().expect("cut").get(&key).cloned();
                Ok(cut.unwrap_or_else(|| HEAD.to_owned()))
            })
        };
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn commit(&self, at: Place, message: String) -> FutureResult<Option<String>> {
        let key = self.place_key(&at);
        let first = message.lines().next().unwrap_or_default().to_owned();
        self.record(format!("commit {key} {first}"));
        self.messages.lock().expect("messages").push(message.clone());
        let answer = self.commits.take(&key).unwrap_or_else(|| {
            let word = first.split_whitespace().next().unwrap_or_default();
            Ok(Some(committed_as(word)))
        });
        if let Ok(Some(commit)) = &answer {
            if let Some(repo) = self.branches.lock().expect("branches").owners.get(&key)
                && let Some(parent) = self.cut.lock().expect("cut").get(&key)
            {
                self.commit_with_parents(repo, &entry(commit, &message), &[parent]);
            }
            if let Some(files) = self.files.lock().expect("files").as_ref() {
                files.commit(&key, commit);
            }
            if self.unborn.lock().expect("unborn").remove(&key) {
                self.commit_with_parents(&key, &entry(commit, &message), &[]);
                self.cut.lock().expect("cut").insert(key, commit.clone());
            } else {
                self.forget(&key);
            }
        }
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn merge(
        &self, at: Place, revision: String, _message: String, _policy: Vec<Rule>,
    ) -> FutureResult<Merged> {
        let key = self.place_key(&at);
        async move { panic!("the engine never merges, yet merged `{revision}` into `{key}`") }
            .boxed()
    }

    fn log(&self, repo: Place, revision: String, base: String) -> FutureResult<Vec<LogEntry>> {
        let key = self.place_key(&repo);
        self.record(format!("log {key} {revision} {base}"));
        let answer = self.logs.take(&format!("{key} {revision} {base}")).unwrap_or_else(|| {
            Ok(self
                .history
                .lock()
                .expect("history")
                .get(&key)
                .map_or_else(Vec::new, |history| history.log(&revision, &base)))
        });
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn init(&self, at: Place) -> FutureResult<()> {
        let key = self.place_key(&at);
        self.record(format!("init {key}"));
        let answer = self.inits.take(&key).unwrap_or(Ok(()));
        if answer.is_ok() {
            if !self.inited.lock().expect("inited").contains(&key) {
                self.unborn.lock().expect("unborn").insert(key.clone());
            }
            self.mark_ready(&key);
        }
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn add(&self, repo: Place, at: Place, revision: String) -> FutureResult<()> {
        let repo_key = self.place_key(&repo);
        let at_key = self.place_key(&at);
        self.record(format!("add {repo_key} {at_key} {revision}"));
        let answer = self.adds.take(&at_key).unwrap_or(Ok(()));
        if answer.is_ok() {
            // a claimed tree holds what its commit did, or what its fixture
            // stages; any other copy holds what a scripted commit left, where
            // one made its revision
            if let Some(files) = self.files.lock().expect("files").as_ref()
                && (claimed(&at_key) || files.committed(&revision))
            {
                files.checkout(&at_key, &revision);
            }
            self.cut.lock().expect("cut").insert(at_key.clone(), revision);
            self.branches.lock().expect("branches").owners.insert(at_key, repo_key);
        }
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn remove(&self, at: Place) -> FutureResult<()> {
        let key = self.place_key(&at);
        self.record(format!("remove {key}"));
        let answer = self.removes.take(&key).unwrap_or(Ok(()));
        self.forget(&key);
        if answer.is_ok() {
            self.branches.lock().expect("branches").owners.remove(&key);
        }
        if answer.is_ok()
            && claimed(&key)
            && let Some(files) = self.files.lock().expect("files").as_ref()
        {
            files.purge(&key);
        }
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn pending(&self, at: Place) -> FutureResult<Vec<Change>> {
        let key = self.place_key(&at);
        self.record(format!("pending {key}"));
        let answer = self.pending.take(&key).unwrap_or_else(|| Ok(Vec::new()));
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn clone_repo(
        &self, url: String, at: Place, options: CloneOptions, _grants: Arc<Grants>,
    ) -> FutureResult<()> {
        assert_eq!(options.depth, None, "a run clones whole: every label must resolve");
        let key = self.place_key(&at);
        self.record(format!("clone {url} {key}"));
        let answer = self.clones.take(&key).unwrap_or(Ok(()));
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn fetch(&self, repo: Place, remote: String, _grants: Arc<Grants>) -> FutureResult<()> {
        let key = self.place_key(&repo);
        self.record(format!("fetch {key} {remote}"));
        let answer = self.fetches.take(&key).unwrap_or(Ok(()));
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn label(
        &self, repo: Place, name: String, revision: String, when: Option<Precondition>,
    ) -> FutureResult<Result<(), Conflict>> {
        let key = self.place_key(&repo);
        let precondition = match &when {
            Some(Precondition::Absent) => "absent".to_owned(),
            Some(Precondition::Matches(tip)) => format!("matches({tip})"),
            None => "unconditional".to_owned(),
        };
        self.record(format!("label {key} {name} {revision} {precondition}"));
        let answer = self.labels.take(&key).transpose();
        let mut branches = self.branches.lock().expect("branches");
        let branch = branches.key(&key, name);
        let answer = answer.map(|competing| {
            if let Some(tip) = competing {
                match tip {
                    Some(tip) => branches.tips.insert(branch.clone(), tip),
                    None => branches.tips.remove(&branch),
                };
            }
            let current = branches.tips.get(&branch).cloned();
            if when.is_some_and(|when| !when.holds(current.as_deref())) {
                return Err(Conflict { current });
            }
            branches.tips.insert(branch, revision);
            Ok(())
        });
        drop(branches);
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn labelled(&self, repo: Place, name: String) -> FutureResult<String> {
        let key = self.place_key(&repo);
        self.record(format!("labelled {key} {name}"));
        let mut branches = self.branches.lock().expect("branches");
        let branch = branches.key(&key, name.clone());
        let answer = self
            .labelleds
            .take(&key)
            .unwrap_or_else(|| branches.tips.get(&branch).cloned().ok_or(Error::NotFound(name)));
        match &answer {
            Ok(tip) => branches.tips.insert(branch, tip.clone()),
            Err(_) => branches.tips.remove(&branch),
        };
        drop(branches);
        async move { answer.map_err(Into::into) }.boxed()
    }

    fn fetched(&self, repo: Place, remote: String, name: String) -> FutureResult<String> {
        let key = self.place_key(&repo);
        let call = format!("read `{remote}`'s `{name}` in `{key}`");
        async move { panic!("the engine never reads a remote's label, yet {call}") }.boxed()
    }

    fn push(
        &self, repo: Place, remote: String, label: String, _grants: Arc<Grants>,
    ) -> FutureResult<()> {
        let key = self.place_key(&repo);
        let call = format!("pushed `{label}` to `{remote}` from `{key}`");
        async move { panic!("the engine never pushes, yet {call}") }.boxed()
    }
}

// Whether `at` is a tree a run claims, which Git removes whole.
fn claimed(at: &str) -> bool {
    at.contains("/.emery/vcs/worktrees/") || at.contains("/.emery/vcs/reads/")
}

// A commit as `log` answers it.
pub fn entry(id: &str, message: &str) -> LogEntry {
    LogEntry {
        id: id.to_owned(),
        message: message.to_owned(),
    }
}

pub fn assert_subsequence(calls: &[String], expected: &[String], reason: &str) {
    let mut at = 0;
    for want in expected {
        while at < calls.len() && calls[at] != *want {
            at += 1;
        }
        assert!(at < calls.len(), "{reason}: missing `{want}` in {calls:?}");
        at += 1;
    }
}

impl VcsScript {
    fn place_key(&self, place: &Place) -> String {
        let path = place.path();
        let root = self.project.lock().expect("project").clone();
        let Some(root) = root.as_ref() else {
            return path.display().to_string();
        };
        let Ok(rel) = path.strip_prefix(root) else {
            return path.display().to_string();
        };
        if rel.as_os_str().is_empty() {
            return ".".to_owned();
        }
        format!("./{}", rel.display())
    }
}
