//! Checks the files a pair's records bind by [`Pin`] against a tree.
//!
//! The block a record ends with is the contract's ([`Bound`]); this module
//! holds a tree the engine claimed to it.

use std::io::{self, Read as _};

use emery_adapter::bound::{Bound, Pin};

use super::Pair;
use crate::files;

// Each record of `pair` by id, with the file its block pins: `None` for a
// record that binds no file, an error for a block the engine never wrote.
pub fn pins(pair: &Pair) -> impl Iterator<Item = (String, Result<Option<Pin>, String>)> + '_ {
    let records = pair
        .spec
        .requirements
        .iter()
        .map(|r| (r.id.to_string(), r.statement.as_str()))
        .chain(pair.design.decisions.iter().map(|d| (d.id.to_string(), d.decision.as_str())));
    records.map(|(id, text)| (id, pinned(text)))
}

// The file the block `text` ends with pins, if it pins one.
pub fn pinned(text: &str) -> Result<Option<Pin>, String> {
    match Bound::split(text) {
        Ok((_, Some(Bound::File { pin, .. }))) => Ok(Some(pin)),
        Ok(_) => Ok(None),
        Err(bad) => Err(format!("its bound-data block is malformed: {bad}")),
    }
}

// Whether the tree at `root` holds `pin`'s bytes at its path, from the
// preopen, no link followed. Absence, a read that fails, and other bytes are
// each named, since each is fixed differently.
pub fn check(pin: &Pin, root: Option<&str>) -> Result<(), String> {
    let path = &pin.path;
    let Some(root) = root else {
        return Err(format!("`{path}` cannot be read: the target is new and holds no file yet"));
    };
    let unreadable = |error| format!("`{path}` cannot be read: {error}");
    let file = files::open_regular(root, path)
        .map_err(unreadable)?
        .ok_or_else(|| format!("`{path}` is absent"))?;
    unconverted(root, path).map_err(|why| format!("`{path}` cannot be bound exactly: {why}"))?;
    let held = Pin::read(path.clone(), file).map_err(unreadable)?;
    if held.agrees(pin) {
        Ok(())
    } else {
        Err(format!(
            "`{path}` does not match the reviewed digest: it holds {} bytes, sha256 `{}`, \
             where the record binds {} bytes, sha256 `{}`",
            held.bytes, held.digest, pin.bytes, pin.digest
        ))
    }
}

// HACK: until the VCS capability reads committed blobs, check repository
// attributes before trusting bytes from a source, target base, or candidate
// checkout. The host's Git configuration remains outside the guest's view.
pub fn unconverted(checkout: &str, path: &str) -> Result<(), String> {
    let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut dir = String::new();
    for segment in std::iter::once("").chain(dirs.split('/').filter(|s| !s.is_empty())) {
        if !segment.is_empty() {
            if !dir.is_empty() {
                dir.push('/');
            }
            dir.push_str(segment);
        }
        let attributes = if dir.is_empty() {
            ".gitattributes".to_owned()
        } else {
            format!("{dir}/.gitattributes")
        };
        let unreadable = |error: io::Error| format!("`{attributes}` cannot be read: {error}");
        let Some(mut file) = files::open_regular(checkout, &attributes).map_err(unreadable)? else {
            continue;
        };
        let mut text = String::new();
        file.read_to_string(&mut text).map_err(unreadable)?;
        // Git drops a UTF-8 byte-order mark before the first line.
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        for (number, line) in (1..).zip(text.lines()) {
            let mut fields = line.split([' ', '\t', '\r', '\n']).filter(|field| !field.is_empty());
            let Some(pattern) = fields.next().filter(|p| !p.starts_with('#')) else { continue };
            let Some(attribute) = fields.find(|a| converts(a)) else { continue };
            if pattern.starts_with("[attr]") || may_match(pattern, name) {
                return Err(format!(
                    "`{attributes}` line {number} gives `{pattern}` the attribute `{attribute}`, \
                     which a checkout applies, so the bytes read may not be the bytes committed"
                ));
            }
        }
    }
    Ok(())
}

fn converts(attribute: &str) -> bool {
    if attribute.starts_with(['-', '!']) {
        return false;
    }
    let (name, value) = attribute.split_once('=').unwrap_or((attribute, ""));
    matches!(name, "filter" | "ident" | "working-tree-encoding")
        || (name == "eol" && value == "crlf")
}

// Only a slash-free glob of literal characters, `*`, and `?` can rule a
// file out. Git's `?` consumes a byte, not a Unicode scalar. Treat
// unsupported pattern syntax conservatively.
fn may_match(pattern: &str, name: &str) -> bool {
    if pattern.contains(['/', '\\', '[', '"']) {
        return true;
    }
    let bytes = name.as_bytes();
    let mut matched = vec![false; bytes.len() + 1];
    matched[0] = true;
    for token in pattern.bytes() {
        if token == b'*' {
            for i in 0..bytes.len() {
                matched[i + 1] |= matched[i];
            }
        } else {
            for (i, byte) in bytes.iter().enumerate().rev() {
                matched[i + 1] = matched[i] && (token == b'?' || byte.eq_ignore_ascii_case(&token));
            }
            matched[0] = false;
        }
    }
    matched[bytes.len()]
}
