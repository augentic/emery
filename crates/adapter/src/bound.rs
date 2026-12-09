//! Encodes and reads the bound-data block a record's text ends with.
//!
//! The engine appends at most one block to a requirement's statement or a
//! decision, after a blank line. The block's marker carries its version, so
//! ordinary prose that happens to start a paragraph with `Bound data:` or
//! `Bound file:` is never read as one.
//!
//! - [`Bound::Inline`] states the data whole, under its size and SHA-256.
//! - [`Bound::File`] names a file of the target tree by its [`Pin`].
//!
//! # Examples
//!
//! ```
//! use emery_adapter::bound::Bound;
//!
//! let block = Bound::Inline {
//!     origin: "`zones.csv` of the project",
//!     data: "EC1A,A\n",
//! };
//! let record = format!("Charge each delivery its zone.\n\n{block}");
//!
//! let (text, read) = Bound::split(&record)?;
//! assert_eq!(text, "Charge each delivery its zone.");
//! assert_eq!(read, Some(block));
//!
//! // prose that only looks like a block is the record's own text
//! let prose = "Show the details.\n\nBound file: the name the reader sees.";
//! assert_eq!(Bound::split(prose)?, (prose, None));
//! # Ok::<(), emery_adapter::bound::BadBound>(())
//! ```

use std::fmt::{self, Display, Formatter};
use std::io::{self, BufRead, BufReader, Read};

use sha2::{Digest as _, Sha256};

use crate::beneath;

/// The marker that opens a [`Bound::Inline`] block.
pub const INLINE: &str = "Bound data (v1):";
/// The marker that opens a [`Bound::File`] block.
pub const FILE: &str = "Bound file (v1):";

const IN_TREE: &str = " in the target tree, ";
const SIZED: &str = " bytes, sha256 `";
const USE_ONLY: &str = ". Use only the file matching this digest.";

/// A file a record binds by its size and SHA-256, at a path relative to the target tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    /// The file, relative to the tree root, as [`beneath`] spells it.
    pub path: String,
    /// The file's length in bytes.
    pub bytes: u64,
    /// The lowercase hex SHA-256 of the file's bytes.
    pub digest: String,
}

impl Pin {
    /// Returns the pin of the bytes `reader` yields, read to its end without buffering them whole.
    ///
    /// # Errors
    ///
    /// Returns the error `reader` answered.
    pub fn read(path: String, reader: impl Read) -> io::Result<Self> {
        let mut reader = BufReader::new(reader);
        let mut hash = Sha256::new();
        let mut bytes = 0;
        loop {
            let chunk = reader.fill_buf()?;
            let n = chunk.len();
            if n == 0 {
                break;
            }
            hash.update(chunk);
            bytes += n as u64;
            reader.consume(n);
        }
        Ok(Self {
            path,
            bytes,
            digest: hex::encode(hash.finalize()),
        })
    }

    /// Returns whether `other` names bytes of the same length and digest, wherever they stand.
    #[must_use]
    pub fn agrees(&self, other: &Self) -> bool {
        self.bytes == other.bytes && self.digest == other.digest
    }
}

impl Display for Pin {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "`{}`{IN_TREE}{}{SIZED}{}`", self.path, self.bytes, self.digest)
    }
}

/// The bound-data block a record's text ends with.
///
/// It displays as the block alone, with no separator before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bound<'a> {
    /// Data the record states whole.
    Inline {
        /// Where the engine read the data.
        origin: &'a str,
        /// The data, byte for byte.
        data: &'a str,
    },
    /// A file of the target tree that must match its [`Pin`].
    File {
        /// The file the build and verification read.
        pin: Pin,
        /// Where the engine read the data.
        origin: &'a str,
    },
}

impl<'a> Bound<'a> {
    /// Splits `text` into the record's own text and the block it ends with.
    ///
    /// The block starts at the first blank line followed by [`INLINE`] or
    /// [`FILE`], and must run to the end of `text`. A record with no
    /// such line binds nothing and is returned whole.
    ///
    /// # Errors
    ///
    /// Returns [`BadBound`] when a marker opens a block that is not one the
    /// engine writes: its header, fence, size, or digest does not hold, or
    /// text follows it.
    pub fn split(text: &'a str) -> Result<(&'a str, Option<Self>), BadBound> {
        let opened = [INLINE, FILE]
            .into_iter()
            .filter_map(|marker| text.find(&format!("\n\n{marker}")))
            .min();
        let Some(at) = opened else {
            return Ok((text, None));
        };
        let block = &text[at + 2..];
        let bound = if block.starts_with(INLINE) { inline(block) } else { file(block) };
        Ok((&text[..at], Some(bound?)))
    }
}

impl Display for Bound<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inline { origin, data } => {
                let digest = hex::encode(Sha256::digest(data.as_bytes()));
                let longest = data.split(|ch| ch != '`').map(str::len).max().unwrap_or(0);
                let fence = "`".repeat(longest.max(2) + 1);
                let close = if data.ends_with('\n') { "" } else { "\n" };
                write!(
                    f,
                    "{INLINE} {origin}, {}{SIZED}{digest}`:\n\n{fence}\n{data}{close}{fence}",
                    data.len()
                )
            }
            Self::File { pin, origin } => {
                write!(f, "{FILE} {pin}.\n\nSource: {origin}{USE_ONLY}")
            }
        }
    }
}

// `<marker> <origin>, <n> bytes, sha256 `<hex>`:`, a blank line, then the
// data fenced whole: exactly `n` bytes, and a newline before the closing
// fence only where the data does not end in one.
fn inline(block: &str) -> Result<Bound<'_>, BadBound> {
    let (header, fenced) = block.split_once("\n\n").ok_or(BadBound::Header)?;
    let sized = header
        .strip_prefix(INLINE)
        .and_then(|rest| rest.strip_prefix(' '))
        .and_then(|rest| rest.strip_suffix("`:"))
        .ok_or(BadBound::Header)?;
    let (sized, digest) = sized.rsplit_once(SIZED).ok_or(BadBound::Header)?;
    let (origin, size) = sized.rsplit_once(", ").ok_or(BadBound::Header)?;
    let size: usize = size.parse().map_err(|_unsized| BadBound::Header)?;
    let (fence, body) = fenced.split_once('\n').ok_or(BadBound::Fence)?;
    if fence.len() < 3 || !fence.bytes().all(|byte| byte == b'`') {
        return Err(BadBound::Fence);
    }
    let data = body.get(..size).ok_or(BadBound::Size)?;
    let rest = &body[size..];
    let rest = if data.ends_with('\n') { Some(rest) } else { rest.strip_prefix('\n') };
    if rest != Some(fence) {
        return Err(BadBound::Fence);
    }
    if !is_digest(digest) || hex::encode(Sha256::digest(data.as_bytes())) != digest {
        return Err(BadBound::Digest);
    }
    Ok(Bound::Inline { origin, data })
}

// `<marker> `<path>` in the target tree, <n> bytes, sha256 `<hex>`.`, a
// blank line, then `Source: <origin>. Use only the file matching this digest.`
fn file(block: &str) -> Result<Bound<'_>, BadBound> {
    let (header, source) = block.split_once("\n\n").ok_or(BadBound::Header)?;
    let named = header
        .strip_prefix(FILE)
        .and_then(|rest| rest.strip_prefix(" `"))
        .and_then(|rest| rest.strip_suffix("`."))
        .ok_or(BadBound::Header)?;
    let (path, sized) = named.split_once(&format!("`{IN_TREE}")).ok_or(BadBound::Header)?;
    let (size, digest) = sized.split_once(SIZED).ok_or(BadBound::Header)?;
    let origin = source
        .strip_prefix("Source: ")
        .and_then(|rest| rest.strip_suffix(USE_ONLY))
        .ok_or(BadBound::Source)?;
    if !is_digest(digest) {
        return Err(BadBound::Digest);
    }
    let pin = Pin {
        path: beneath(path).map_err(|_escapes| BadBound::Path)?,
        bytes: size.parse().map_err(|_unsized| BadBound::Header)?,
        digest: digest.to_owned(),
    };
    if pin.path != path {
        return Err(BadBound::Path);
    }
    Ok(Bound::File { pin, origin })
}

fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The rule a block opened by [`INLINE`] or [`FILE`] breaks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BadBound {
    /// The header line is not the one the engine writes.
    Header,
    /// The data is not fenced whole, or text follows the closing fence.
    Fence,
    /// The data is shorter than its header's size, or the size splits a character.
    Size,
    /// The SHA-256 is not 64 lowercase hex digits, or does not match the inline data.
    Digest,
    /// The file's path is not a plain root-relative path.
    Path,
    /// The source line after a file reference is missing or followed by text.
    Source,
}

impl Display for BadBound {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Header => "its header is not one the engine writes",
            Self::Fence => "its data is not fenced whole, or text follows the block",
            Self::Size => "its data is shorter than the size its header states",
            Self::Digest => "its SHA-256 does not hold",
            Self::Path => "its file is not a plain path relative to the tree",
            Self::Source => "its source line is missing, or text follows the block",
        })
    }
}

impl std::error::Error for BadBound {}
