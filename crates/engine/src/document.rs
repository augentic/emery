//! Holds the layout every specification document shares, and the one shape every stored JSON document is read in.
//!
//! Git holds canonical JSON. Markdown is a projection of it, opened by the
//! same line keys in every document.

use std::fmt::{self, Display, Formatter};

use anyhow::Context;
use omnia_sdk::Error;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

// Line keys reserved for engine-generated Markdown.
pub const ID: &str = "ID:";
pub const HEADING: &str = "### Requirement:";

// Line prefixes a drafted paragraph may not open with: `#`, so no draft line
// reads as a heading, and the engine's own line key, so none passes as an id.
pub const RESERVED: &[&str] = &["#", ID];

// Git documents use declaration order, pretty printing and one final newline.
pub fn canonical(document: &impl Serialize, name: impl Display) -> Result<String, Error> {
    let text = pretty(document).with_context(|| format!("`{name}` does not serialise"))?;
    Ok(text)
}

// Holds `bytes` to what `canonical` writes of `document`, or names the first
// line that differs.
pub fn laid_out(document: &impl Serialize, bytes: &[u8]) -> Result<(), String> {
    let written = pretty(document).map_err(|error| error.to_string())?;
    let written = written.as_bytes();
    if written == bytes {
        return Ok(());
    }
    let at = written.iter().zip(bytes).take_while(|(written, read)| written == read).count();
    let line = bytes[..at].split(|&byte| byte == b'\n').count();
    Err(format!("line {line} is not laid out as Emery writes it"))
}

fn pretty(document: &impl Serialize) -> serde_json::Result<String> {
    let mut text = serde_json::to_string_pretty(document)?;
    text.push('\n');
    Ok(text)
}

// Reads `bytes` as `T` only in the one shape `T` writes back, or says why
// not. Serde reads a record from a JSON array of its fields in order, and a
// JSON value keeps only the last of two fields of one name. So the typed
// read is of the bytes themselves, which refuses a repeated field, and what
// it writes back must equal the JSON it came from, which refuses any other
// shape.
pub fn exact<T: DeserializeOwned + Serialize>(bytes: &[u8]) -> Result<T, String> {
    let found: Value = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    if !found.is_object() {
        return Err("not a JSON object".to_owned());
    }
    let typed: T = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    let written = serde_json::to_value(&typed).map_err(|error| error.to_string())?;
    if written != found {
        return Err("every record must be a JSON object of named fields".to_owned());
    }
    Ok(typed)
}

// A `# title` document: the preamble paragraphs, then each block, with one
// trailing newline.
pub fn write(
    f: &mut Formatter<'_>, title: &str, preamble: &[String],
    blocks: impl IntoIterator<Item = impl Display>,
) -> fmt::Result {
    write!(f, "# {title}")?;
    for paragraph in preamble {
        write!(f, "\n\n{paragraph}")?;
    }
    for block in blocks {
        write!(f, "\n\n{block}")?;
    }
    f.write_str("\n")
}
