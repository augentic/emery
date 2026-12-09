//! Checks the files a pair's records bind by [`Pin`] against a tree.
//!
//! The block a record ends with is the contract's ([`Bound`]); this module
//! holds a tree the engine claimed to it.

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
