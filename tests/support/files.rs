//! Revision trees and working-copy fixtures on the project scratch mount.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use emery_engine::EntryKind;
use omnia_test::host::Scratch;

type BytesSnapshot = BTreeMap<String, Vec<u8>>;

// The directory every read of a commit claims its copy beneath.
const READS_DIR: &str = ".emery/vcs/reads";

// The copy the first read of what is current claims.
pub const REVISION: &str = "./.emery/vcs/reads/revision.1";

// The copy the first read of an earlier commit claims.
pub const HISTORY: &str = "./.emery/vcs/reads/history.1";

// The fixture a read copy is staged under: its stem, whatever `n` the run
// claims, so a fixture is laid where the run reads and never occupies a
// claim itself.
fn staged(at: &str) -> Option<String> {
    let rest = at.strip_prefix("./").unwrap_or(at).strip_prefix(READS_DIR)?.strip_prefix('/')?;
    let (stem, n) = rest.split('/').next()?.rsplit_once('.')?;
    n.parse::<u32>().ok()?;
    Some(format!("./{READS_DIR}/{stem}"))
}

fn key(at: &str) -> String {
    staged(at).unwrap_or_else(|| at.to_owned())
}

type Preserved = BTreeMap<String, BTreeMap<String, Vec<u8>>>;

#[derive(Clone, Debug, Default)]
pub struct Files {
    project: Option<PathBuf>,
    before_revision: Arc<Mutex<BytesSnapshot>>,
    before_project: Arc<Mutex<BytesSnapshot>>,
    preserved: Arc<Mutex<Preserved>>,
    // directories a staged read copy holds, by stem
    directories: Arc<Mutex<BTreeMap<String, Vec<String>>>>,
    committed: Arc<Mutex<BTreeMap<String, BytesSnapshot>>>,
}

impl Files {
    pub fn bind(&mut self, project: &Scratch) {
        self.project = Some(project.path().to_path_buf());
    }

    pub fn mark_run_start(&self) {
        self.before_revision.lock().expect("before revision").clone_from(&self.snapshot_reads());
        self.before_project.lock().expect("before project").clone_from(&self.snapshot_project());
    }

    pub fn writes(&self) -> Vec<(String, String)> {
        let before = self.before_revision.lock().expect("before revision");
        let after = self.snapshot_reads();
        after
            .into_iter()
            .filter(|(path, bytes)| before.get(path) != Some(bytes))
            .map(|(path, _)| (format!("./{READS_DIR}"), path))
            .collect()
    }

    pub fn worktree_writes(&self) -> Vec<(String, String, Vec<u8>)> {
        let before = self.before_project.lock().expect("before project");
        let after = self.snapshot_project();
        after
            .into_iter()
            .filter(|(path, bytes)| before.get(path) != Some(bytes))
            .filter(|(path, _)| !path.starts_with(READS_DIR))
            .filter_map(|(path, bytes)| {
                working_copy_at(&path).map(|at| {
                    let path = strip_working_path(&path, &at);
                    (at, path, bytes)
                })
            })
            .collect()
    }

    // Lays a directory at `path` so a credential read answers as neither file nor link.
    pub fn unreadable(&self, at: &str, path: &str) {
        self.remove(at, path);
        if let Some(stem) = staged(at) {
            self.directories
                .lock()
                .expect("directories")
                .entry(stem)
                .or_default()
                .push(path.to_owned());
            return;
        }
        self.ensure_working_copy(at);
        let dir = self.resolve(at, path);
        std::fs::create_dir_all(&dir).expect("unreadable directory");
    }

    pub fn remove(&self, at: &str, path: &str) {
        if let Some(paths) = self.preserved.lock().expect("preserved").get_mut(&key(at)) {
            paths.remove(path);
        }
        let file = self.resolve(at, path);
        let _ = std::fs::remove_file(&file);
    }

    pub fn purge(&self, at: &str) {
        let root = self.project.as_ref().expect("project bound");
        let at = at.strip_prefix("./").unwrap_or(at);
        let dir = root.join(at);
        let _ = std::fs::remove_dir_all(&dir);
    }

    pub fn holds(&self, at: &str, path: &str, content: &str) {
        self.holds_bytes(at, path, content.as_bytes());
    }

    pub fn holds_bytes(&self, at: &str, path: &str, content: &[u8]) {
        self.preserved
            .lock()
            .expect("preserved")
            .entry(key(at))
            .or_default()
            .insert(path.to_owned(), content.to_vec());
        if staged(at).is_some() {
            return;
        }
        self.ensure_working_copy(at);
        let file = self.resolve(at, path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).expect("mkdir working copy path");
        }
        std::fs::write(file, content).expect("write working copy file");
    }

    pub fn commit(&self, at: &str, revision: &str) {
        if let Some(stem) = staged(at) {
            let held = self.preserved.lock().expect("preserved").get(&stem).cloned();
            self.committed
                .lock()
                .expect("committed")
                .insert(revision.to_owned(), held.unwrap_or_default());
            return;
        }
        let root = self.resolve(at, "");
        let mut snapshot = BytesSnapshot::new();
        walk_snapshot(&root, &root, &mut snapshot);
        self.committed.lock().expect("committed").insert(revision.to_owned(), snapshot);
    }

    pub fn checkout_files(&self, revision: &str, files: Vec<(String, Vec<u8>)>) {
        self.committed
            .lock()
            .expect("committed")
            .insert(revision.to_owned(), files.into_iter().collect());
    }

    // Whether a scripted commit left `revision`.
    pub fn committed(&self, revision: &str) -> bool {
        self.committed.lock().expect("committed").contains_key(revision)
    }

    pub fn checkout(&self, at: &str, revision: &str) {
        let key = key(at);
        let paths = self
            .committed
            .lock()
            .expect("committed")
            .get(revision)
            .cloned()
            .or_else(|| self.preserved.lock().expect("preserved").get(&key).cloned());
        let directories = self.directories.lock().expect("directories").get(&key).cloned();
        if paths.is_none() && directories.is_none() {
            return;
        }
        self.ensure_working_copy(at);
        for path in directories.unwrap_or_default() {
            std::fs::create_dir_all(self.resolve(at, &path)).expect("unreadable directory");
        }
        for (path, content) in paths.unwrap_or_default() {
            let file = self.resolve(at, &path);
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent).expect("mkdir working copy path");
            }
            std::fs::write(file, content).expect("replant working copy file");
        }
    }

    pub fn lists(&self, at: &str, path: &str, entries: &[(&str, EntryKind)]) {
        self.ensure_working_copy(at);
        let base = self.resolve(at, path);
        std::fs::create_dir_all(&base).expect("mkdir for listing");
        for (name, kind) in entries {
            let entry = base.join(name);
            match kind {
                EntryKind::Directory => {
                    std::fs::create_dir_all(&entry).expect("mkdir entry");
                }
                EntryKind::File => {
                    if let Some(parent) = entry.parent() {
                        std::fs::create_dir_all(parent).expect("mkdir file parent");
                    }
                    if !entry.exists() {
                        std::fs::write(&entry, b"").expect("touch file");
                    }
                }
                EntryKind::Link => {
                    if let Some(parent) = entry.parent() {
                        std::fs::create_dir_all(parent).expect("mkdir link parent");
                    }
                    #[cfg(unix)]
                    {
                        let _ = std::fs::remove_file(&entry);
                        std::os::unix::fs::symlink("orders.rs", &entry).expect("symlink");
                    }
                    #[cfg(not(unix))]
                    {
                        std::fs::write(&entry, b"orders.rs").expect("link stand-in");
                    }
                }
            }
        }
    }

    // Whether anything stands at the working copy `at`.
    pub fn stands(&self, at: &str) -> bool {
        self.resolve(at, "").exists()
    }

    pub fn read_at(&self, working_copy: &str, path: &str) -> Vec<u8> {
        let file = self.resolve(working_copy, path);
        std::fs::read(&file)
            .unwrap_or_else(|err| panic!("read `{path}` under `{working_copy}`: {err}"))
    }

    fn resolve(&self, at: &str, path: &str) -> PathBuf {
        let root = self.project.as_ref().expect("project bound");
        let at = at.strip_prefix("./").unwrap_or(at);
        root.join(at).join(path)
    }

    fn ensure_working_copy(&self, at: &str) {
        let root = self.project.as_ref().expect("project bound");
        let at = at.strip_prefix("./").unwrap_or(at);
        std::fs::create_dir_all(root.join(at)).expect("mkdir working copy");
    }

    fn snapshot_reads(&self) -> BytesSnapshot {
        let root = self.project.as_ref().expect("project bound").join(READS_DIR);
        let mut snap = BytesSnapshot::new();
        walk_snapshot(&root, &root, &mut snap);
        snap
    }

    fn snapshot_project(&self) -> BytesSnapshot {
        let root = self.project.as_ref().expect("project bound");
        let mut snap = BytesSnapshot::new();
        walk_snapshot(root, root, &mut snap);
        snap
    }
}

fn walk_snapshot(base: &Path, at: &Path, snap: &mut BytesSnapshot) {
    if !at.exists() {
        return;
    }
    let meta = std::fs::symlink_metadata(at).expect("metadata");
    if meta.file_type().is_file() {
        let rel = at.strip_prefix(base).expect("under project").display().to_string();
        let bytes = std::fs::read(at).expect("read file");
        snap.insert(rel, bytes);
        return;
    }
    if meta.file_type().is_dir() {
        for entry in std::fs::read_dir(at).expect("read dir") {
            let entry = entry.expect("dir entry");
            walk_snapshot(base, &entry.path(), snap);
        }
    }
}

fn working_copy_at(rel: &str) -> Option<String> {
    if let Some(suffix) = rel.strip_prefix(".emery/vcs/worktrees/") {
        let tree = suffix.split('/').next()?;
        return Some(format!("./.emery/vcs/worktrees/{tree}"));
    }
    None
}

fn strip_working_path(rel: &str, at: &str) -> String {
    let prefix = at.strip_prefix("./").unwrap_or(at);
    rel.strip_prefix(prefix).and_then(|rest| rest.strip_prefix('/')).unwrap_or(rel).to_owned()
}
