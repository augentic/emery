use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use omnia_test::host::{Scratch, scratch};

use crate::real::Git;

pub type Refs = BTreeMap<String, Vec<String>>;

pub struct Repo {
    pub project: Scratch,
    pub git: Git,
    pub seed: String,
    origin: Scratch,
    head_log: String,
}

impl Repo {
    pub fn new() -> Self {
        let project = scratch();
        let current = Path::new(env!("CARGO_MANIFEST_DIR")).join("design/order-export/current");
        for file in ["exports.mjs", "exports.test.mjs", "spec/spec.json", "spec/design.json"] {
            project.write(file, fs::read(current.join(file)).expect("read seed fixture"));
        }
        project.write(".gitignore", "/.emery/\n/.scratch/\n");
        project.write(
            "emery.toml",
            "[[source]]\nadapter = \"acme:intent@0.1.0\"\n\n\
             [target]\nname = \"orders\"\nadapter = \"acme:builder@0.1.0\"\nrepository = \".\"\n",
        );
        let git = Git::new();
        let at = project.path();
        git.run(at, &["init", "--quiet"]);
        git.run(at, &["config", "core.logAllRefUpdates", "always"]);
        let seed = git.seal(at, "Order export before either amendment");
        let head_log = git.run(at, &["reflog", "show", "HEAD"]);

        let origin = scratch();
        let remote = origin.path().to_str().expect("scratch path is UTF-8");
        git.run(at, &["clone", "--quiet", "--bare", ".", remote]);
        git.run(at, &["remote", "add", "origin", remote]);
        project.write(".scratch/changes/first.toml", include_str!("changes/first.toml"));
        project.write(".scratch/changes/note.md", include_str!("changes/note.md"));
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

    fn names_commit(&self, word: &str, commit: &str) -> bool {
        if word.len() < 4 || !commit.starts_with(word) {
            return false;
        }
        let resolved = self.git.output(self.project.path(), &["rev-parse", "--verify", word]);
        resolved.status.success() && String::from_utf8_lossy(&resolved.stdout).trim() == commit
    }

    // The candidate commit a build's output names after the word
    // `candidate`, resolved whole in the target repository.
    pub fn candidate(&self, output: &str) -> String {
        let words: Vec<&str> = output.split_whitespace().collect();
        let named = words.windows(2).find(|pair| pair[0] == "candidate").map_or_else(
            || panic!("the output names no candidate: {output}"),
            |pair| pair[1].trim_matches(['`', ',', '.']),
        );
        self.run(&["rev-parse", "--verify", &format!("{named}^{{commit}}")])
    }

    pub fn shows_commit(&self, stdout: &str, commit: &str) -> bool {
        stdout
            .split_whitespace()
            .any(|w| self.names_commit(w.trim_matches(['`', '(', ')', ':', ',', '.']), commit))
    }

    // The checkout is the target (`.`). Validate the printed operands,
    // never execute a command supplied by the guest.
    pub fn receipt(&self, stdout: &str, name: &str, base: &str, tip: &str) {
        let branch = name.strip_prefix("refs/heads/").expect("a local result branch");
        assert!(
            stdout
                .split_whitespace()
                .map(|w| w.trim_matches('`'))
                .any(|w| w == branch || w == name),
            "missing the published ref {name}: {stdout}"
        );
        for line in stdout.lines() {
            let words: Vec<_> = line
                .split_whitespace()
                .map(|w| w.trim_matches('`'))
                .skip_while(|w| *w != "git")
                .collect();
            if let ["git", "diff", from, to] | ["git", "-C", "." | "./", "diff", from, to] =
                words.as_slice()
                && self.names_commit(from, base)
                && self.names_commit(to, tip)
            {
                return;
            }
        }
        panic!("missing a git diff of {base} to {tip} in the target repository: {stdout}");
    }

    pub fn published(
        &self, before: &Refs, base: &str, established: Option<&str>,
    ) -> (String, String) {
        let mut after = self.refs();
        let names: Vec<_> =
            after.keys().filter(|name| before.get(*name) != after.get(*name)).cloned().collect();
        let [name] = names.as_slice() else { panic!("expected one published ref, got {names:?}") };
        let history = after.remove(name).expect("changed ref");
        let mut rest = before.clone();
        let old = rest.remove(name);
        assert_eq!(after, rest, "no other ref created, updated or deleted");
        assert_eq!(old.as_ref().map(|_| name.as_str()), established, "same result ref");
        let result = &history[0];
        assert_eq!(history[1], *result, "publication recorded in Git");
        assert_eq!(
            &history[2..],
            old.as_ref().map_or(&[][..], |entries| &entries[1..]),
            "published once"
        );
        assert_eq!(
            self.run(&["show", "-s", "--format=%P", result]),
            base,
            "one child of the verified base"
        );
        (name.clone(), result.clone())
    }
}
