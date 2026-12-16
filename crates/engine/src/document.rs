//! Holds the layout every specification document shares, whatever its grammar.
//!
//! Git holds canonical JSON. Markdown is a projection of it, opened by the
//! same line keys in every grammar.

use std::fmt::{self, Display, Formatter};

use anyhow::Context;
use omnia_sdk::Error;
use serde::Serialize;

// Line keys reserved for engine-generated Markdown.
pub const ID: &str = "ID:";
pub const HEADING: &str = "### Requirement:";

// Git documents use declaration order, pretty printing and one final newline.
pub fn canonical(document: &impl Serialize, name: impl Display) -> Result<String, Error> {
    let mut text = serde_json::to_string_pretty(document)
        .with_context(|| format!("`{name}` does not serialise"))?;
    text.push('\n');
    Ok(text)
}

// A `Key: [a, b]` line with no trailing newline.
pub fn write_list<T: Display>(f: &mut Formatter<'_>, key: &str, items: &[T]) -> fmt::Result {
    write!(f, "{key} [")?;
    for (position, item) in items.iter().enumerate() {
        if position > 0 {
            f.write_str(", ")?;
        }
        write!(f, "{item}")?;
    }
    f.write_str("]")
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
