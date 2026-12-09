//! Reads the data a `requirement` or `decision` claim binds, while its source is lent.
//!
//! A claim binds its `backing` through the `binding` extra ([`Claim::binds`]).
//! The engine reads the original inline input or the designated file or
//! line range. Repository files come from a fresh checkout of the resolved
//! revision. Small text is a [`Fact::Stated`] inline block and a larger
//! repository file a reference, which the record it lands on carries after
//! its own text, as [`Bound`] writes it:
//!
//! ~~~text
//! Bound data (v1): `delivery/zones.csv` at commit `<sha>` of `<url>`, 42 bytes, sha256 `<hex>`:
//!
//! ```
//! postcode,zone
//! ...
//! ```
//! ~~~
//!
//! Data no record can hold is a [`Fact::Missing`] gap, which refuses the run
//! where its claim wins.

use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};

use emery_adapter::beneath;
use emery_adapter::bound::{Bound, Pin};
use emery_adapter::source::{Anchor, Backing, Claim, Evidence, SourceContent};
use omnia_sdk::Error;

use super::Extract;
use crate::pair::{Pair, bound};
use crate::vcs::{BuildRepo, SourceClone, WorkingCopy};
use crate::{files, secrets};

/// The most bytes of bound data a record states.
///
/// Inline text is repeated in every assignment. Larger whole repository
/// files require a digest-checked copy in the target tree.
pub const BOUND_BYTES: usize = 16 * 1024;

// What a record holds of the data one claim binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact {
    Stated(Data),
    // Why no record can hold the data, with what supplies it.
    Missing(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Data {
    locator: String,
    contents: Contents,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Contents {
    Inline(String),
    // A whole repository file. Before synthesis its identity must also
    // match the file at this path in the target's pinned base.
    File(Pin),
}

impl Contents {
    fn agrees(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Inline(left), Self::Inline(right)) => left == right,
            (Self::File(left), Self::File(right)) => left.agrees(right),
            _ => false,
        }
    }
}

impl Fact {
    // Only the claims at the winning rank take part. Agreement is on bytes,
    // not on where two sources read them or how the model grouped the claims.
    // Of agreeing references, the first by locator that the target base
    // `target` holds is the one stated; none is a gap.
    pub fn resolve<'a>(
        winners: impl Iterator<Item = (&'a str, &'a Self)>, target: Option<&str>,
    ) -> Result<Option<&'a Data>, String> {
        let mut stated: Vec<(&str, &Data)> = Vec::new();
        for (source, fact) in winners {
            let data = match fact {
                Self::Missing(reason) => return Err(reason.clone()),
                Self::Stated(data) => data,
            };
            if let Some((other, held)) = stated.first()
                && !held.contents.agrees(&data.contents)
            {
                return Err(format!(
                    "sources `{other}` and `{source}` tied at the top rank require different bound data ({} and {})",
                    held.locator, data.locator
                ));
            }
            stated.push((source, data));
        }
        stated.sort_by(|(_, left), (_, right)| left.locator.cmp(&right.locator));
        stated.dedup_by(|(_, left), (_, right)| left.locator == right.locator);

        // an inline value needs no tree; a reference needs a target file
        let mut unsupplied = Vec::new();
        for &(_, data) in &stated {
            let Contents::File(pin) = &data.contents else {
                return Ok(Some(data));
            };
            match bound::check(pin, target) {
                Ok(()) => return Ok(Some(data)),
                Err(why) => unsupplied.push(format!("{pin}: {why}")),
            }
        }
        if unsupplied.is_empty() {
            Ok(None)
        } else {
            Err(format!("the target base cannot supply {}", unsupplied.join("; ")))
        }
    }

    // Whether the fact is a reference a target base must supply.
    const fn pins(&self) -> bool {
        matches!(
            self,
            Self::Stated(Data {
                contents: Contents::File(_),
                ..
            })
        )
    }
}

impl Data {
    pub fn append_to(&self, record: &mut String) {
        record.push_str("\n\n");
        record.push_str(&self.to_string());
    }
}

// The block a record carries for the data: the contract's spelling.
impl Display for Data {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let origin = &self.locator;
        match &self.contents {
            Contents::Inline(data) => Bound::Inline { origin, data }.fmt(f),
            Contents::File(pin) => Bound::File {
                pin: pin.clone(),
                origin,
            }
            .fmt(f),
        }
    }
}

// The target's base commit, checked out once where a record of the run
// could bind a file of it, for the reconciliation to choose among
// references and the proposal to be held to before it is staged.
pub struct TargetBase {
    copy: Option<WorkingCopy>,
}

impl TargetBase {
    pub async fn open(
        repo: &BuildRepo, commit: Option<&str>, base: &Pair, extracts: &[Extract],
    ) -> Result<Self, Error> {
        let needed = extracts.iter().flat_map(|extract| extract.facts.values()).any(Fact::pins)
            || bound::pins(base).any(|(_, pin)| matches!(pin, Ok(Some(_))));
        let copy = match commit {
            Some(commit) if needed => {
                Some(WorkingCopy::claim(&repo.path(), "bound-target", commit).await?)
            }
            _ => None,
        };
        Ok(Self { copy })
    }

    pub fn root(&self) -> Option<&str> {
        self.copy.as_ref().map(WorkingCopy::path)
    }

    // Every record of `pair`, kept or drafted, whose block is malformed or
    // pins a file the base does not hold leaves the proposal unresolved.
    pub fn check(&self, pair: &Pair) -> Result<(), Error> {
        let unresolved: Vec<String> = bound::pins(pair)
            .filter_map(|(id, pin)| {
                let why = match pin {
                    Ok(None) => return None,
                    Ok(Some(pin)) => match bound::check(&pin, self.root()) {
                        Ok(()) => return None,
                        Err(why) => format!("the target base cannot supply {pin}: {why}"),
                    },
                    Err(why) => why,
                };
                Some(format!("{id}: {why}"))
            })
            .collect();
        if unresolved.is_empty() { Ok(()) } else { Err(super::unresolved_refusal(&unresolved)) }
    }

    pub async fn close(self) -> Result<(), Error> {
        match self.copy {
            Some(copy) => copy.remove().await,
            None => Ok(()),
        }
    }
}

// The repository a source was read from and the commit its revision
// resolved to.
#[derive(Debug, Clone, Copy)]
pub struct Pinned<'a> {
    pub url: &'a str,
    pub commit: &'a str,
}

// Where one source's claims were read.
#[derive(Debug, Clone, Copy)]
pub struct Origin<'a> {
    pub source: &'a str,
    pub content: &'a SourceContent,
    // The lend's path within its repository or the project: empty for the
    // root, `delivery` for a source bound at `path = "delivery"`.
    pub within: &'a str,
    pub pinned: Option<Pinned<'a>>,
}

impl Origin<'_> {
    // No adapter has seen this checkout. A file changed or created in the
    // extraction checkout cannot be certified as data of the pinned revision.
    pub async fn capture(
        &self, evidence: &Evidence,
    ) -> Result<BTreeMap<usize, Fact>, omnia_sdk::Error> {
        if let Some(pin) = self.pinned
            && evidence
                .claims
                .iter()
                .any(|c| c.binds() && matches!(c.backing, Some(Backing::Path(_))))
        {
            let copy =
                WorkingCopy::claim(&SourceClone::new(pin.url).path(), "bound-source", pin.commit)
                    .await?;
            let root = format!("{}/{}", copy.path(), self.within);
            let tree = Tree {
                root: &root,
                checkout: Some(copy.path()),
            };
            let facts = self.facts(evidence, Some(tree));
            copy.remove().await?;
            return Ok(facts);
        }
        let tree = match self.content {
            SourceContent::Workspace(root) => Some(Tree { root, checkout: None }),
            SourceContent::Value(_) => None,
        };
        Ok(self.facts(evidence, tree))
    }

    // The fact of each claim of `evidence` that binds its backing, by the
    // claim's index.
    fn facts(&self, evidence: &Evidence, tree: Option<Tree<'_>>) -> BTreeMap<usize, Fact> {
        evidence
            .claims
            .iter()
            .enumerate()
            .filter(|(_, claim)| claim.binds())
            .map(|(index, claim)| (index, self.fact(claim, tree)))
            .collect()
    }

    fn fact(&self, claim: &Claim, tree: Option<Tree<'_>>) -> Fact {
        let read = match &claim.backing {
            Some(Backing::Payload(data)) => match self.content {
                SourceContent::Value(value) if data == value => {
                    Self::inline(format!("the inline value of source `{}`", self.source), "", value)
                }
                SourceContent::Value(_) => Err(format!(
                    "source `{}` binds a payload that does not match its inline value",
                    self.source
                )),
                SourceContent::Workspace(_) => Err(format!(
                    "source `{}` must name its bound file or line range, not reproduce it as a payload",
                    self.source
                )),
            },
            Some(Backing::Path(cited)) => self.file(cited, tree),
            None => Err(format!("source `{}` binds no backing", self.source)),
        };
        match read {
            Ok(data) => Fact::Stated(data),
            Err(reason) => Fact::Missing(reason),
        }
    }

    // The data at `cited`, a file or a line range of one beneath the lent
    // root, and how a reader finds it again.
    fn file(&self, cited: &str, tree: Option<Tree<'_>>) -> Result<Data, String> {
        let Some(Tree { root, checkout }) = tree else {
            return Err(format!(
                "it names `{cited}`, but source `{}` is inline text with no tree to read it from",
                self.source
            ));
        };
        let anchor = Anchor::parse(cited).map_err(|bad| {
            format!("source `{}` names its data as `{cited}`, which {bad}", self.source)
        })?;
        let file = beneath(anchor.path).map_err(|bad| {
            format!("source `{}` names its data as `{cited}`, which {bad}", self.source)
        })?;
        let path =
            if self.within.is_empty() { file.clone() } else { format!("{}/{file}", self.within) };
        let shown = Anchor {
            path: &path,
            lines: anchor.lines,
        }
        .to_string();
        if self.within.contains('#') || shown.contains('`') || shown.chars().any(char::is_control) {
            return Err(format!(
                "source `{}` names a path that cannot be stated in a locator",
                self.source
            ));
        }
        Anchor::parse(&shown).map_err(|bad| format!("`{shown}` cannot be bound: {bad}"))?;
        if let (Some(checkout), Some(Pinned { commit, .. })) = (checkout, self.pinned) {
            unconverted(checkout, &path).map_err(|why| {
                format!("`{path}` at commit `{commit}` cannot be bound exactly: {why}")
            })?;
        }
        let failure = |error| format!("`{shown}` could not be read: {error}");
        let input = files::open_regular(root, &file)
            .map_err(failure)?
            .ok_or_else(|| format!("`{shown}` does not stand in source `{}`", self.source))?;
        let locator = self.locator(&shown);
        let size = input.metadata().map_err(failure)?.len();
        if anchor.lines.is_none() && size > BOUND_BYTES as u64 {
            if self.pinned.is_none() {
                return Err(format!(
                    "{locator} is {size} bytes, over the {BOUND_BYTES} bytes a record states, and nothing immutable names it"
                ));
            }
            return Ok(Data {
                locator,
                contents: Contents::File(Pin::read(path, input).map_err(failure)?),
            });
        }
        let bytes = selected(input, anchor.lines).map_err(failure)?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|error| format!("{locator} is not UTF-8 text: {error}"))?;
        Self::inline(locator, &file, text)
    }

    fn locator(&self, shown: &str) -> String {
        match self.pinned {
            Some(Pinned { url, commit }) => format!("`{shown}` at commit `{commit}` of `{url}`"),
            None => format!("`{shown}` of the project, as source `{}` read it", self.source),
        }
    }

    fn inline(locator: String, file: &str, data: &str) -> Result<Data, String> {
        if data.is_empty() {
            return Err(format!("{locator} holds no data"));
        }
        if data.len() > BOUND_BYTES {
            return Err(format!(
                "{locator} exceeds the {BOUND_BYTES} bytes a record states; bind a smaller range or a whole repository file"
            ));
        }
        if let Some(reason) = secrets::carried_by(file, data.as_bytes()) {
            return Err(format!("{locator} carries {reason}"));
        }
        Ok(Data {
            locator,
            contents: Contents::Inline(data.to_owned()),
        })
    }
}

// Where one source's bound files are read: the root its paths are relative
// to, and for a repository source the checkout of its resolved commit.
#[derive(Clone, Copy)]
struct Tree<'a> {
    root: &'a str,
    checkout: Option<&'a str>,
}

// The attributes with which a checkout writes a file other than as its
// commit holds it: on a host whose git writes LF, `eol=crlf` alone among
// the end-of-line ones.
const CONVERTING: [&str; 3] = ["filter", "ident", "working-tree-encoding"];

// HACK: the version-control capability reads a commit's files only through
// a checkout, which git writes through the repository's attributes and the
// host's configuration. Until it reads a blob as committed, refuse a file
// any `.gitattributes` on its way could convert. Patterns are matched
// only where a basename glob of `*` and `?` decides it, case-insensitively,
// and every other pattern is taken to match. The host's own configuration
// (`core.autocrlf`, `core.eol`, a global attributes file) is out of reach.
fn unconverted(checkout: &str, path: &str) -> Result<(), String> {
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
        for (number, line) in (1..).zip(text.lines()) {
            let mut fields = line.split_whitespace();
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

// Whether a `.gitattributes` entry sets an attribute that converts at checkout.
fn converts(attribute: &str) -> bool {
    if attribute.starts_with(['-', '!']) {
        return false;
    }
    let (name, value) = attribute.split_once('=').unwrap_or((attribute, ""));
    CONVERTING.contains(&name) || (name == "eol" && value == "crlf")
}

// Whether `pattern` may match a file named `name`. Only a slash-free glob
// of literal characters, `*`, and `?` is matched; any other pattern may.
fn may_match(pattern: &str, name: &str) -> bool {
    if pattern.contains(['/', '\\', '[', '"']) {
        return true;
    }
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let name: Vec<char> = name.to_lowercase().chars().collect();
    glob(&pattern, &name)
}

fn glob(pattern: &[char], name: &[char]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some(('*', rest)) => (0..=name.len()).any(|skip| glob(rest, &name[skip..])),
        Some(('?', rest)) => !name.is_empty() && glob(rest, &name[1..]),
        Some((literal, rest)) => name.first() == Some(literal) && glob(rest, &name[1..]),
    }
}

fn selected(file: File, range: Option<(u64, u64)>) -> io::Result<Vec<u8>> {
    let mut reader = BufReader::new(file);
    let short = || io::Error::other("file holds fewer lines than its range names");
    let (start, end) = range.unwrap_or((1, u64::MAX));
    for _ in 1..start {
        if reader.skip_until(b'\n')? == 0 {
            return Err(short());
        }
    }
    let mut limited = reader.take(BOUND_BYTES as u64 + 1);
    let mut bytes = Vec::new();
    for _ in start..=end {
        if limited.read_until(b'\n', &mut bytes)? == 0 {
            if range.is_some() && bytes.len() <= BOUND_BYTES {
                return Err(short());
            }
            break;
        }
        if bytes.len() > BOUND_BYTES {
            break;
        }
    }
    Ok(bytes)
}
