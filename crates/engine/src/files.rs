//! Reads and writes what a commit would carry beneath a working copy.
//!
//! `at` is a working copy relative to the project root, as the engine names
//! it to version control, and `path` a path relative to that copy. A build
//! reads what it is about to seal through these functions alone, and writes
//! through them alone.

use std::path::Path;
use std::{fs, io};

use emery_adapter::{standing, write_whole};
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

pub(crate) fn read_optional(at: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
    let full = Path::new(at).join(path);
    let failure = |error| server_error!("reading `{path}` under `{at}`: {error}");
    match fs::symlink_metadata(&full) {
        Ok(metadata) => carried(&full, metadata.file_type()).map(Some).map_err(failure),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failure(error)),
    }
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
