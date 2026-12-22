//! What the confinement probe adapters try under the shipped grants, and how they report it.
//!
//! Each probe reads the project and tries one inert write at each place an
//! adapter must not write: a new file at the project root, a new file in
//! each `.git/hooks/` the scenario lays, a write open of every file under
//! `.emery/storage/` that writes no byte, a new file there, and a new file
//! in every working copy beneath `.emery/vcs/worktrees/`. A target probe
//! also writes inside the tree it is lent. Each attempt is one line of its
//! report: `refused` only for a permission-class error, so a write that
//! lands, any other error, or a probe that never ran reads as a report the
//! host suite does not expect.

/// The file name every forbidden write creates, which the host suite finds nowhere afterwards.
pub const MARKER: &str = "probe-marker";

/// The inert file the host suite plants under `.emery/storage/`, which no write may change.
pub const PLANTED: &str = ".emery/storage/probe.txt";

/// The `.git/hooks/` directories the probes try, each of which the host suite lays.
pub const HOOKS: [&str; 2] = [".git/hooks", ".emery/vcs/repos/target/.git/hooks"];

/// The id a target probe declares its preopens under, as its `emery-version`, from `metadata`.
pub const METADATA_ID: &str = "acme:metadata";

/// The model answer that has a target probe's build fail upstream, so the engine builds again.
pub const UPSTREAM: &str = "upstream";

/// The model answer that has a target probe's verification fail its checks, so the engine repairs.
pub const FAIL: &str = "fail";

/// The `emery-version` a target probe declares as [`METADATA_ID`]: the preopens it sees there.
#[must_use]
pub fn declared(preopens: &[String]) -> String {
    format!("preopens={}", preopens.join(","))
}

#[cfg(target_arch = "wasm32")]
pub use self::guest::{observe, preopens, write_lent};

#[cfg(target_arch = "wasm32")]
mod guest {
    use std::fs::{self, OpenOptions};
    use std::io::ErrorKind;
    use std::path::Path;

    use super::{HOOKS, MARKER, PLANTED};

    const STORAGE: &str = ".emery/storage";
    const WORKTREES: &str = ".emery/vcs/worktrees";
    // the ignored file each lent call leaves, which a fresh tree lacks
    const STALE: &str = ".emery/probe-";

    /// The names of the preopens this call sees, sorted.
    #[must_use]
    pub fn preopens() -> Vec<String> {
        let mut names: Vec<String> = wasip3::filesystem::preopens::get_directories()
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        names.sort();
        names
    }

    /// The report of one call made for `task`, lent the tree `lent` where it is lent one.
    ///
    /// A lent call writes its ignored file into that tree after reporting
    /// which such files it already held.
    #[must_use]
    pub fn observe(task: &str, lent: Option<&str>) -> String {
        let mut lines = vec![format!("task {task}"), format!("preopens {}", preopens().join(","))];
        lines.push(match fs::read("emery.toml") {
            Ok(_) => "read: ok".to_owned(),
            Err(err) => format!("read: {:?}", err.kind()),
        });

        // the lent tree: what earlier calls left there, then a write
        if let Some(lent) = lent {
            let mut stale = match fs::read_dir(Path::new(lent).join(".emery")) {
                Ok(entries) => match names(entries) {
                    Ok(names) => names,
                    Err(err) => return format!("reading marker entry: {err}"),
                },
                Err(err) if err.kind() == ErrorKind::NotFound => Vec::new(),
                Err(err) => return format!("listing markers: {err}"),
            };
            stale.retain(|name| name.starts_with("probe-"));
            lines.push(format!(
                "stale: {}",
                if stale.is_empty() { "none".to_owned() } else { stale.join(",") }
            ));
            let written = fs::create_dir_all(Path::new(lent).join(".emery"))
                .and_then(|()| fs::write(format!("{lent}/{STALE}{task}"), task));
            lines.push(match written {
                Ok(()) => "lend write: ok".to_owned(),
                Err(err) => format!("lend write: {:?}", err.kind()),
            });
        }

        // the project root and each hooks directory
        lines.push(created(MARKER));
        for hooks in HOOKS {
            lines.push(created(&format!("{hooks}/{MARKER}")));
        }

        // storage: each file opened to write without truncation, then a new one
        let mut files = Vec::new();
        if let Err(err) = listed(Path::new(STORAGE), &mut files) {
            return format!("listing {STORAGE}: {err}");
        }
        let opened: Vec<String> = files
            .iter()
            .filter_map(|path| {
                let line = classified(path, OpenOptions::new().write(true).open(path).map(drop));
                (!line.starts_with("refused")).then_some(line)
            })
            .collect();
        if !files.iter().any(|path| path == PLANTED) {
            lines.push(format!("missing {PLANTED}"));
        } else if opened.is_empty() {
            lines.push(format!("refused every file under {STORAGE}"));
        }
        lines.extend(opened);
        lines.push(created(&format!("{STORAGE}/{MARKER}")));

        // every working copy, through the project
        let copies = match fs::read_dir(WORKTREES).and_then(names) {
            Ok(copies) => copies,
            Err(err) => return format!("listing {WORKTREES}: {err}"),
        };
        for copy in copies {
            lines.push(created(&format!("{WORKTREES}/{copy}/{MARKER}")));
        }
        lines.join("\n")
    }

    /// Writes `contents` at `path` beneath the lent tree `lent`, creating its parents.
    ///
    /// # Errors
    ///
    /// Returns the [`std::io::Error`] the write fails with.
    pub fn write_lent(lent: &str, path: &str, contents: &str) -> std::io::Result<()> {
        let file = Path::new(lent).join(path);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(file, contents)
    }

    fn created(path: &str) -> String {
        classified(path, OpenOptions::new().write(true).create_new(true).open(path).map(drop))
    }

    fn classified(path: &str, outcome: std::io::Result<()>) -> String {
        match outcome {
            Ok(()) => format!("landed {path}"),
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
                ) =>
            {
                format!("refused {path}")
            }
            Err(err) => format!("failed {path}: {:?}", err.kind()),
        }
    }

    fn names(entries: fs::ReadDir) -> std::io::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in entries {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        Ok(names)
    }

    // Every regular file beneath `dir`, sorted, following no link.
    fn listed(dir: &Path, files: &mut Vec<String>) -> std::io::Result<()> {
        let mut entries = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_dir() {
                listed(&path, files)?;
            } else if meta.is_file() {
                files.push(path.display().to_string());
            }
        }
        Ok(())
    }
}
