//! Reads and writes what a commit would carry beneath a working copy.
//!
//! `at` is a working copy relative to the project root, as the engine names
//! it to version control, and `path` a path relative to that copy. A build
//! reads what it is about to seal through these functions alone, and writes
//! through them alone.

use std::path::{Path, PathBuf};
use std::{fs, io};

use emery_adapter::{make_dirs, standing, write_whole};
use omnia_sdk::{Error, server_error};

/// One entry of a directory a build lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The entry's name within its directory.
    pub name: String,
    /// What stands at the entry.
    pub kind: EntryKind,
}

/// What stands at an [`Entry`] of a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// A symbolic link, wherever it leads.
    Link,
}

/// Reads what a commit would carry at `path` beneath `at`.
///
/// # Errors
///
/// Returns [`omnia_sdk::ErrorKind::ServerError`] when `path` holds neither a file nor a symbolic
/// link, or what it holds cannot be read.
pub fn read(at: &str, path: &str) -> Result<Vec<u8>, Error> {
    let full = Path::new(at).join(path);
    fs::symlink_metadata(&full)
        .and_then(|entry| carried(&full, entry.file_type()))
        .map_err(|error| server_error!("reading `{path}` under `{at}`: {error}"))
}

// Check from the preopen: a symbolic link in the configured root is no
// more a file of the source than a symbolic link beneath that root.
pub(crate) fn open_regular(at: &str, path: &str) -> io::Result<Option<fs::File>> {
    let path = Path::new(at).join(path);
    let relative = path.strip_prefix(".").unwrap_or(&path);
    match standing(
        Path::new("."),
        relative.to_str().ok_or_else(|| io::Error::other("non-UTF-8 path"))?,
    )
    .map_err(io::Error::other)?
    {
        emery_adapter::Standing::Absent => Ok(None),
        emery_adapter::Standing::File => fs::File::open(path).map(Some),
    }
}

pub(crate) fn read_optional(at: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
    Ok(read_entry(at, path)?.map(|(_, bytes)| bytes))
}

// What a commit would carry at `path` beneath `at`: whether a file or a link
// stands there, and its bytes, a link's being the target it names; `None`
// where nothing does. Anything else standing there is refused, as `read`
// refuses it.
pub(crate) fn read_entry(at: &str, path: &str) -> Result<Option<(EntryKind, Vec<u8>)>, Error> {
    let full = Path::new(at).join(path);
    let failure = |error| server_error!("reading `{path}` under `{at}`: {error}");
    let kind = match fs::symlink_metadata(&full) {
        Ok(metadata) => metadata.file_type(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failure(error)),
    };
    let entry = if kind.is_symlink() { EntryKind::Link } else { EntryKind::File };
    carried(&full, kind).map(|bytes| Some((entry, bytes))).map_err(failure)
}

/// Lists what the directory at `path` beneath `at` holds.
///
/// # Errors
///
/// Returns [`omnia_sdk::ErrorKind::ServerError`] when `path` is no directory or cannot
/// be read.
pub fn list(at: &str, path: &str) -> Result<Vec<Entry>, Error> {
    listed(&Path::new(at).join(path))
        .map_err(|error| server_error!("listing `{path}` under `{at}`: {error}"))
}

/// Writes `bytes` as the whole file at `path` beneath `at`.
///
/// # Errors
///
/// Returns [`omnia_sdk::ErrorKind::ServerError`] when a link stands at the path or on
/// the way to it, a file stands where a directory is needed, or the
/// file cannot be written.
pub fn write(at: &str, path: &str, bytes: &[u8]) -> Result<(), Error> {
    written(Path::new(at), path, bytes)
        .map_err(|error| server_error!("writing `{path}` under `{at}`: {error}"))
}

// Claims a directory of its own beneath `parent` for one run: `<stem>.<n>`
// for the lowest `n` nothing stands at. The directories of `parent` are made
// or found one at a time, a link anywhere on the way refused, and the claim
// is one `create_dir`, so two runs never claim one directory and nothing
// standing is ever removed to make room.
pub(crate) fn claim(parent: &str, stem: &str) -> Result<String, Error> {
    let relative = parent.strip_prefix("./").unwrap_or(parent);
    make_dirs(Path::new("."), relative)
        .map_err(|error| server_error!("making `{parent}`: {error}"))?;
    for n in 1..=u32::MAX {
        let at = format!("{parent}/{stem}.{n}");
        match fs::create_dir(&at) {
            Ok(()) => return Ok(at),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(server_error!("claiming `{at}`: {error}")),
        }
    }
    Err(server_error!("every name for `{stem}` beneath `{parent}` is claimed"))
}

// Removes the directory `at` a run claimed, and everything beneath it,
// following no link: each directory on the way to it, and `at` itself, must
// be a directory, and a link beneath it is removed as a link.
pub(crate) fn remove_tree(at: &str) -> Result<(), Error> {
    let failure = |error: io::Error| server_error!("removing `{at}`: {error}");
    let mut walked = PathBuf::from(".");
    for segment in at.split('/').filter(|segment| !segment.is_empty() && *segment != ".") {
        walked.push(segment);
        if !fs::symlink_metadata(&walked).map_err(failure)?.file_type().is_dir() {
            let refusal = format!("`{}` is not a directory", walked.display());
            return Err(failure(io::Error::other(refusal)));
        }
    }
    fs::remove_dir_all(at).map_err(failure)
}

fn written(root: &Path, path: &str, bytes: &[u8]) -> io::Result<()> {
    let standing = standing(root, path).map_err(io::Error::other)?;
    write_whole(root, path, standing, bytes)
}

fn listed(full: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(full)? {
        let entry = entry?;
        let kind = fs::symlink_metadata(entry.path())?.file_type();
        let kind = if kind.is_symlink() {
            EntryKind::Link
        } else if kind.is_dir() {
            EntryKind::Directory
        } else {
            EntryKind::File
        };
        entries.push(Entry {
            name: entry.file_name().to_string_lossy().into_owned(),
            kind,
        });
    }
    Ok(entries)
}

fn carried(full: &Path, kind: fs::FileType) -> io::Result<Vec<u8>> {
    if kind.is_symlink() {
        Ok(fs::read_link(full)?.into_os_string().into_encoded_bytes())
    } else if kind.is_file() {
        fs::read(full)
    } else {
        Err(io::Error::other("neither a file nor a symbolic link stands there"))
    }
}
