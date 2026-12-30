use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use omnia_test::host::{Scratch, scratch};

use crate::real::Git;

pub type Refs = BTreeMap<String, Vec<String>>;

// The order-export fixture's code and documents, each of `replaced` in
// place of the fixture's file at its path.
pub fn order_export(replaced: &[(&str, Vec<u8>)]) -> Vec<(&'static str, Vec<u8>)> {
    let current = Path::new(env!("CARGO_MANIFEST_DIR")).join("design/order-export/current");
    ["exports.mjs", "exports.test.mjs", "spec/spec.json", "spec/design.json", "spec/contracts.json"]
        .into_iter()
        .map(|file| {
            let bytes = replaced.iter().find(|(path, _)| *path == file).map_or_else(
                || fs::read(current.join(file)).expect("read seed fixture"),
                |(_, bytes)| bytes.clone(),
            );
            (file, bytes)
        })
        .collect()
}

pub struct Repo {
    pub project: Scratch,
    pub git: Git,
    pub seed: String,
    origin: Scratch,
    head_log: String,
}

impl Repo {
    // The order-export project from its fixture, whose `emery.toml` names
    // the target `target`, with the inputs of the first change beside it.
    pub fn new(target: &str) -> Self {
        let repo = Self::seeded(target, &order_export(&[]));
        repo.project.write(".scratch/changes/first.toml", include_str!("changes/first.toml"));
        repo.project.write(".scratch/changes/note.md", include_str!("changes/note.md"));
        repo
    }

    // A project seeded with `files` alone, each a path and its bytes, whose
    // `emery.toml` names the target `target` and an `intent` source.
    pub fn seeded(target: &str, files: &[(&str, Vec<u8>)]) -> Self {
        let project = scratch();
        for (file, bytes) in files {
            project.write(file, bytes);
        }
        project.write(".gitignore", "/.emery/\n/.scratch/\n");
        project.write(
            "emery.toml",
            format!(
                "[[source]]\nadapter = \"acme:intent@0.1.0\"\n\n\
                 [target]\nname = \"{target}\"\nadapter = \"acme:builder@0.1.0\"\nrepository = \".\"\n"
            ),
        );
        let git = Git::new();
        let at = project.path();
        git.run(at, &["init", "--quiet"]);
        git.run(at, &["config", "core.logAllRefUpdates", "always"]);
        let seed = git.commit(at, "Order export before either amendment");
        let head_log = git.run(at, &["reflog", "show", "HEAD"]);

        let origin = scratch();
        let remote = origin.path().to_str().expect("scratch path is UTF-8");
        git.run(at, &["clone", "--quiet", "--bare", ".", remote]);
        git.run(at, &["remote", "add", "origin", remote]);
        Self {
            project,
            git,
            seed,
            origin,
            head_log,
        }
    }

    pub fn run(&self, args: &[&str]) -> String {
        self.git.run(self.project.path(), args)
    }

    pub fn unchanged_checkout(&self) {
        assert_eq!(self.run(&["symbolic-ref", "HEAD"]), "refs/heads/main");
        assert_eq!(self.run(&["rev-parse", "HEAD"]), self.seed);
        assert_eq!(self.run(&["reflog", "show", "HEAD"]), self.head_log, "no checkout switch");
        assert_eq!(self.run(&["status", "--porcelain", "--untracked-files=all"]), "");
        assert_eq!(
            self.git
                .run(self.origin.path(), &["for-each-ref", "--format=%(refname) %(objectname)"]),
            format!("refs/heads/main {}", self.seed),
            "the remote must not change"
        );
    }

    // Include the tip separately: a tag can have no reflog.
    pub fn refs(&self) -> Refs {
        self.run(&["for-each-ref", "--format=%(refname) %(objectname)"])
            .lines()
            .map(|row| {
                let (name, tip) = row.split_once(' ').expect("ref and object name");
                let mut history = vec![tip.to_owned()];
                history.extend(
                    self.run(&["reflog", "show", "--format=%H", name]).lines().map(str::to_owned),
                );
                (name.to_owned(), history)
            })
            .collect()
    }

    pub fn file(&self, commit: &str, path: &str) -> Vec<u8> {
        let output = self.git.output(self.project.path(), &["show", &format!("{commit}:{path}")]);
        assert!(output.status.success(), "missing {commit}:{path}");
        output.stdout
    }

    pub fn names_commit(&self, word: &str, commit: &str) -> bool {
        if word.len() < 4 || !commit.starts_with(word) {
            return false;
        }
        let resolved = self.git.output(self.project.path(), &["rev-parse", "--verify", word]);
        resolved.status.success() && String::from_utf8_lossy(&resolved.stdout).trim() == commit
    }

    // The tip of `branch`, or `None` while it is absent.
    pub fn tip(&self, branch: &str) -> Option<String> {
        let name = format!("refs/heads/{branch}");
        let output = self.git.output(self.project.path(), &["rev-parse", "--verify", &name]);
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    pub fn shows_commit(&self, stdout: &str, commit: &str) -> bool {
        stdout
            .split_whitespace()
            .any(|w| self.names_commit(w.trim_matches(['`', '(', ')', ':', ',', '.']), commit))
    }
}
