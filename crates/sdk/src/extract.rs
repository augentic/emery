//! Mines source seams and combines their claims.
//!
//! An adapter divides its input into [seams](crate#vocabulary). [`extract`]
//! settles every seam against the input, puts each to the model as one gated
//! turn, and returns one evidence document in seam order. Turns run largest
//! first with a bounded number pending, and a turn that fails upstream is put
//! once more.

use std::borrow::Cow;
use std::cell::LazyCell;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};
use std::path::Path;

use emery_adapter::source::{Anchor, Claim, ClaimKind, Evidence, SourceContent, SourceInput};
use emery_adapter::{Standing, is_kebab, standing};
use emery_lexicon::Lexicon;
use emery_prose::Doc;
use futures::FutureExt as _;
use futures::stream::{self, StreamExt as _};
use omnia_sdk::model::Question;
use omnia_sdk::{Error, ErrorKind, bad_request, server_error};

use crate::{CLAIMS, Context, EXTRACT, RUNTIME, beneath, prompt, push_unique, quoted, reference};

/// The most turns one [`extract`] call holds pending at once.
///
/// The cap is on the turns in flight, not on how finely a survey cuts. A seam
/// past this many waits for a slot, and a small seam fills the slot a large
/// one leaves as soon as it answers.
pub const CONCURRENT: usize = 4;

/// The most bytes of a seam's files that [`extract`] inlines into its turn whole.
///
/// A [`Seam`]'s `files` are inlined into the brief in order, with each line
/// numbered, for as long as they fit within this budget together. The first
/// file that exceeds the budget or is not UTF-8 text, and every file after
/// it, is listed by path instead.
pub const INLINE_BYTES: u64 = 64 * 1024;

// How many of a seam's anchors in a claim's file a finding names.
const NEAREST: usize = 16;

/// Mines each seam and combines accepted claims into one [`Evidence`] document.
///
/// `docs` must contain `extract.md`. It becomes the system prompt for every
/// request, with the shared `claims.md` of [`RUNTIME`] appended, so each turn
/// carries the id grammar and the gate without a `read_doc` call for them.
/// The model receives the adapter identifier, source name, the seam's `text`,
/// its `files` or the whole input, its `stems`, and access to the remaining
/// embedded references.
///
/// Responses are checked with [`Evidence::findings`] and held to the seam:
///
/// - A `path` must name a regular file under the lent root, within the seam's
///   `files` when it names any, with a line range the file holds.
/// - On an inline value, no claim may carry a `path`.
/// - A `requirement`, `criterion`, or `retire` id must lead with one of the
///   seam's `stems` when it has them.
/// - A `requirement`, `criterion`, or `retire` must name no technology of the
///   seam's `lexicon` in its id or its body.
/// - A `requirement`'s `path` must overlap one of the seam's `anchors` when
///   it has them.
/// - A `contract`'s `content` must occur verbatim in the cited lines or
///   inline value, including whitespace. A `\r\n` line ending may be
///   copied as `\n`, as an inlined file shows it. On a workspace
///   it must cite a readable UTF-8 file.
///
/// Rejected responses may be corrected until the host's round limit is
/// reached.
///
/// Up to [`CONCURRENT`] requests run concurrently, largest first. A seam
/// naming files is sized by their count, while one over the whole input has
/// no known size and goes before them. Ties keep seam order. A request that
/// fails upstream in the model or a tool transport is retried once. Refusals
/// and exhausted time budgets are not retried. All requests are awaited, and
/// claims retain the order of `seams`.
///
/// When several seams fail, the returned error describes each failure and
/// carries the class and code of the first failed seam.
///
/// # Errors
///
/// - Returns [`ErrorKind::BadRequest`] when `seams` is empty, a seam's file path
///   is invalid, the model rejects the request, or no valid response is
///   produced within the available rounds or the backend's time budget.
/// - Returns [`ErrorKind::ServerError`] when a seam names files or anchors over an
///   inline value, a stem is not kebab-case, an anchor is outside the `path`
///   grammar, or `docs` does not contain `extract.md`.
/// - Returns [`ErrorKind::BadGateway`] when a model tool or transport fails on
///   the retried request too.
pub async fn extract(ctx: &Context, docs: &[Doc], seams: &[Seam]) -> Result<Evidence, Error> {
    mine(ctx, docs, seams, &[]).await
}

// Mines `seams` as `extract` does, each `requirement` held to the surfaces
// whose `endpoint` claims own the lines it cites.
pub async fn mine(
    ctx: &Context, docs: &[Doc], seams: &[Seam], endpoints: &[Claim],
) -> Result<Evidence, Error> {
    let source = &ctx.input.name;
    if seams.is_empty() {
        return Err(bad_request!("`{source}`: nothing to extract"));
    }

    // settle every seam and the system before the first turn is spent
    let owners: Vec<Owner> = endpoints.iter().filter_map(Owner::of).collect();
    let plans = seams
        .iter()
        .map(|seam| Plan::of(seam, &ctx.input, &owners))
        .collect::<Result<Vec<_>, _>>()?;
    let system = format!("{}\n\n---\n\n{}", prompt(docs, EXTRACT)?, prompt(RUNTIME, CLAIMS)?);

    // one gated turn per seam, largest first, at most CONCURRENT pending
    let mut order: Vec<_> = plans.iter().enumerate().collect();
    order.sort_by_key(|(_, plan)| plan.size().map(Reverse));
    let outcomes = stream::iter(order)
        .map(|(index, plan)| {
            turn(&system, ctx, docs, index, plan).map(move |outcome| (index, outcome))
        })
        .buffer_unordered(CONCURRENT)
        .collect()
        .await;

    // join the accepted claims in seam order
    join(source, outcomes)
}

/// A portion of a source assigned to one model request.
///
/// An adapter's survey chooses one or more seams before any call is made; see
/// the [vocabulary](crate#vocabulary). Each field narrows the turn and an
/// empty one leaves it open, so [`Seam::whole`] is the input as it stands:
///
/// - `text` leads the turn. Its first non-blank line is the seam's `label` on
///   the events [`extract`] logs for it, so lead with what the seam covers
///   and put standing instructions after.
/// - `files` are the files mined beneath a workspace root, relative to it.
///   Empty mines the whole lend. They keep their order, deduplicated, and the
///   leading ones are inlined into the turn whole for as long as they fit
///   within [`INLINE_BYTES`] together. A claim's `path` must name one of
///   them.
/// - `stems` are the first dotted segments the seam's `requirement`,
///   `criterion`, and `retire` ids must lead with, each lowercase kebab-case.
///   Empty leaves the ids to the model.
/// - `anchors` are the lines a `requirement` may anchor at, each in the
///   `path` grammar relative to the workspace root. A `requirement` whose
///   `path` overlaps none of them is refused with the nearest anchors in its
///   file named. Empty leaves the anchors to the model.
/// - `lexicon` is the technology the seam's claims are held against, either
///   [`Lexicon::from_packages`] over the packages the seam's modules import
///   or the fixed names by default. A `requirement`, `criterion`, or `retire`
///   whose id or statement names one is refused.
///
/// # Examples
///
/// ```
/// use emery_sdk::{Lexicon, Seam};
///
/// let brief = Seam::whole();
/// let module = Seam::files(["src/orders.ts", "src/lib/pricing.ts"]);
/// let anchored = Seam::anchors(["src/orders.ts#L4-L9"]);
/// let surface = Seam {
///     text: "Surface `POST /orders` — entry `src/routes.ts` — stem `orders`.".to_owned(),
///     files: vec!["src/routes.ts".to_owned(), "src/lib/pricing.ts".to_owned()],
///     stems: vec!["orders".to_owned()],
///     anchors: vec!["src/routes.ts#L6-L9".to_owned(), "src/lib/pricing.ts#L12".to_owned()],
///     lexicon: Lexicon::from_packages(["@azure/keyvault-secrets"]),
/// };
/// # let _ = (brief, module, anchored, surface);
/// ```
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Seam {
    /// The seam's instructions leading the turn, or empty for none.
    pub text: String,
    /// The files mined relative to the workspace root, or empty for the whole lend.
    pub files: Vec<String>,
    /// The stems the seam's `requirement`, `criterion`, and `retire` ids lead with, or empty for any.
    pub stems: Vec<String>,
    /// The lines a `requirement` anchors at in the `path` grammar, or empty for any.
    pub anchors: Vec<String>,
    /// The technology the seam's claims are held against, or the fixed names by default.
    pub lexicon: Lexicon,
}

impl Seam {
    /// Returns the seam over the complete workspace or inline value.
    #[must_use]
    pub fn whole() -> Self {
        Self::default()
    }

    /// Returns the seam over `files` beneath the workspace root, with no text and no stems.
    #[must_use]
    pub fn files(files: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            files: files.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// Returns the seam over the whole input led by `text`.
    #[must_use]
    pub fn note(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// Returns the seam over the whole workspace whose `requirement`s anchor at
    /// `anchors`, each in the `path` grammar.
    #[must_use]
    pub fn anchors(anchors: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            anchors: anchors.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }
}

// A seam settled against the input before any turn is spent. The lend carries
// the root, so no plan names it.
#[derive(Debug)]
struct Plan<'a> {
    text: &'a str,
    stems: Vec<&'a str>,
    lend: Lend<'a>,
    anchors: Vec<Anchored>,
    lexicon: &'a Lexicon,
    owners: &'a [Owner<'a>],
}

impl<'a> Plan<'a> {
    // Files over an inline value, or a malformed stem, is the adapter's own
    // defect, so `server_error`; the rest is the operator's input.
    fn of(seam: &'a Seam, input: &'a SourceInput, owners: &'a [Owner<'a>]) -> Result<Self, Error> {
        let source = &input.name;

        // the stems
        let mut stems: Vec<&str> = seam.stems.iter().map(String::as_str).collect();
        if let Some(stem) = stems.iter().find(|stem| !is_kebab(stem)) {
            return Err(server_error!(
                "`{source}`: a seam's stem `{stem}` is not lowercase kebab-case"
            ));
        }
        stems.sort_unstable();
        stems.dedup();

        // the lend
        let lend = match (&input.content, seam.files.is_empty()) {
            (SourceContent::Workspace(_), true) => Lend::Tree,
            (SourceContent::Workspace(root), false) => {
                Lend::Files(Scope::settle(source, root, &seam.files)?)
            }
            (SourceContent::Value(value), true) => Lend::Value(value),
            (SourceContent::Value(_), false) => {
                return Err(server_error!(
                    "`{source}`: a seam names files, but the source is an inline value with no \
                     tree to lend"
                ));
            }
        };

        // the anchors
        if matches!(lend, Lend::Value(_)) && !seam.anchors.is_empty() {
            return Err(server_error!(
                "`{source}`: a seam names anchors, but the source is an inline value with no tree \
                 to anchor in"
            ));
        }
        let mut anchors = Vec::with_capacity(seam.anchors.len());
        for anchor in &seam.anchors {
            let parsed = Anchor::parse(anchor).map_err(|reason| {
                server_error!("`{source}`: a seam's anchor `{anchor}` {reason}")
            })?;
            let path = beneath(parsed.path).unwrap_or_else(|_| parsed.path.to_owned());
            anchors.push(Anchored {
                path,
                lines: parsed.lines,
            });
        }

        Ok(Self {
            text: &seam.text,
            stems,
            lend,
            anchors,
            lexicon: &seam.lexicon,
            owners,
        })
    }

    const fn size(&self) -> Option<usize> {
        match &self.lend {
            Lend::Files(scope) => Some(scope.files.len()),
            Lend::Tree | Lend::Value(_) => None,
        }
    }

    fn label(&self) -> String {
        const WIDTH: usize = 72;
        if let Some(line) = self.text.lines().find(|line| !line.trim().is_empty()) {
            return match line.char_indices().nth(WIDTH) {
                Some((cut, _)) => format!("{}…", &line[..cut]),
                None => line.to_owned(),
            };
        }
        match &self.lend {
            Lend::Files(scope) => match scope.files.as_slice() {
                [only] => only.clone(),
                [first, rest @ ..] => format!("{first} (+{})", rest.len()),
                [] => String::new(),
            },
            Lend::Tree => "tree".to_owned(),
            Lend::Value(_) => "value".to_owned(),
        }
    }

    // The rules the claim gate cannot hold an answer to alone: a `path` within
    // the lend and the seam's files, with lines the file holds, an id under
    // the seam's stems and naming no technology, a `requirement`, `criterion`,
    // or behaviour's `retire` stated by role, a `requirement` at one of the
    // seam's anchors and under a holding endpoint's stem if any, and a
    // `contract` copied from what the source holds.
    fn findings(&self, content: &SourceContent, evidence: &Evidence) -> Vec<String> {
        let mut findings = Vec::new();
        let mut files: BTreeMap<String, Vec<Citation<'_>>> = BTreeMap::new();
        for (index, claim) in evidence.claims.iter().enumerate() {
            // the stem and the technology
            if claim.kind.is_subject() {
                if !self.stems.is_empty()
                    && let Some(id) = claim.id.as_deref()
                {
                    let stem = stem(id);
                    if !self.stems.contains(&stem) {
                        findings.push(format!(
                            "- claim {index}: id `{id}` leads with `{stem}`, not a stem of this \
                             seam ({})",
                            quoted(&self.stems)
                        ));
                    }
                }
                findings.extend(self.technology(index, claim));
            }

            // definitions without a path
            if claim.kind == ClaimKind::Contract && claim.path.is_none() {
                match content {
                    SourceContent::Value(value) => findings.extend(copied(index, claim, value)),
                    SourceContent::Workspace(_) => findings.push(format!(
                        "- claim {index}: `contract` `{}` cites no `path`; anchor it at the lines \
                         its `content` is copied from",
                        claim.id.as_deref().unwrap_or("<unnamed>")
                    )),
                }
            }

            // the anchor: a malformed one is the gate's finding already
            let Some(Ok(anchor)) = claim.anchor() else { continue };
            let cited = claim.path.as_deref().unwrap_or_default();
            if matches!(content, SourceContent::Value(_)) {
                findings.push(format!(
                    "- claim {index}: path `{cited}` cites a file, but the source is an \
                     inline value with no tree lent"
                ));
                continue;
            }
            let path = beneath(anchor.path).unwrap_or_else(|_| anchor.path.to_owned());
            if let Lend::Files(scope) = &self.lend
                && !scope.files.contains(&path)
            {
                findings.push(format!(
                    "- claim {index}: path `{cited}` is outside this seam; anchor within the \
                     files it mines"
                ));
                continue;
            }

            files.entry(path).or_default().push(Citation {
                index,
                claim,
                cited: anchor,
            });
        }

        // check all citations against the same bytes, one file at a time
        if let SourceContent::Workspace(root) = content {
            for (path, citations) in files {
                let bytes = read_file(root, &path);
                findings.extend(self.file_findings(&path, &citations, bytes.as_deref()));
            }
        }
        findings
    }

    fn file_findings(
        &self, path: &str, citations: &[Citation<'_>], bytes: Option<&[u8]>,
    ) -> Vec<String> {
        let Some(bytes) = bytes else {
            return citations
                .iter()
                .map(|Citation { index, cited, .. }| {
                    format!(
                        "- claim {index}: path `{cited}` names no regular file under the lent tree"
                    )
                })
                .collect();
        };
        let mut findings = Vec::new();
        let total = count_lines(bytes);
        let text = LazyCell::new(|| str::from_utf8(bytes));
        for Citation { index, claim, cited } in citations {
            if let Some((_, end)) = cited.lines
                && end > total
            {
                findings.push(format!(
                    "- claim {index}: path `{cited}` cites line {end}, but `{path}` has \
                     {total} lines"
                ));
                continue;
            }

            // a definition copied from the lines it cites
            if claim.kind == ClaimKind::Contract {
                match *text {
                    Ok(body) => findings.extend(copied(*index, claim, lines_of(body, cited.lines))),
                    Err(_) => findings.push(format!(
                        "- claim {index}: path `{cited}` is not UTF-8; cite a text file to verify `content`"
                    )),
                }
            }

            // a registration owned by another stem offers no substitute anchor
            if claim.kind != ClaimKind::Requirement {
                continue;
            }
            if let Some(finding) = self.owned(*index, claim, path, cited) {
                findings.push(finding);
                continue;
            }

            // a requirement at one of the seam's anchors, the nearest in its
            // file named so one correction can land
            if !self.anchors.is_empty()
                && !self.anchors.iter().any(|at| at.overlaps(path, cited.lines))
            {
                let nearest = self.nearest(path, cited.lines);
                if nearest.is_empty() {
                    findings.push(format!(
                        "- claim {index}: path `{cited}` is at none of the lines this seam names \
                         for a `requirement`, and it names none in `{path}`; anchor it in a file \
                         where its behaviour starts, or leave it out"
                    ));
                } else {
                    findings.push(format!(
                        "- claim {index}: path `{cited}` is at none of the lines this seam names \
                         for a `requirement`; in `{path}` it names {}; anchor it at the one where \
                         its behaviour starts, or leave it out",
                        nearest.join(", ")
                    ));
                }
            }
        }
        findings
    }

    // A `requirement` citing lines wholly within registrations no surface of
    // its own stem shares is theirs to state, so it names them and no other
    // anchor to move to.
    fn owned(&self, index: usize, claim: &Claim, path: &str, cited: &Anchor<'_>) -> Option<String> {
        let id = claim.id.as_deref()?;
        let stem = stem(id);
        let holders: Vec<&Owner> =
            self.owners.iter().filter(|owner| owner.holds(path, cited.lines)).collect();
        if holders.is_empty() || holders.iter().any(|owner| owner.stem == stem) {
            return None;
        }
        let named: Vec<String> =
            holders.iter().map(|owner| format!("`{}` at `{}`", owner.id, owner.cited)).collect();
        Some(format!(
            "- claim {index}: path `{cited}` lies wholly within the registration of {}, whose own \
             claims state what it does; anchor `{id}` where its own behaviour is decided, or \
             leave it out",
            named.join(" and ")
        ))
    }

    // A `requirement`, `criterion`, or `retire` whose id or body names a
    // technology; every name is listed so one correction lands.
    fn technology(&self, index: usize, claim: &Claim) -> Vec<String> {
        let mut findings = Vec::new();
        if let Some(id) = claim.id.as_deref() {
            let named = self.lexicon.names(id);
            if !named.is_empty() {
                findings.push(format!(
                    "- claim {index}: id `{id}` names the technology {}; name the surface and the \
                     behaviour for the role they play, and carry the technology in a `call` or \
                     `excerpt`",
                    quoted(&named)
                ));
            }
        }
        // a decision's withdrawal names what the decision chose, which is the
        // design's to name
        if !claim.withdrawn_decisions().is_empty() {
            return findings;
        }
        for key in claim.kind.required_extras() {
            let Some(value) = claim.extras.get(*key) else { continue };
            let text = value.as_str().map_or_else(|| Cow::Owned(value.to_string()), Cow::Borrowed);
            let named = self.lexicon.names(&text);
            if !named.is_empty() {
                findings.push(format!(
                    "- claim {index}: `{key}` names the technology {}; state what the system does \
                     by the role the technology plays, and carry the technology in a `call` or \
                     `excerpt`",
                    quoted(&named)
                ));
            }
        }
        findings
    }

    // The seam's anchors in `path` nearest to `lines` — up to `NEAREST`, in
    // file order — each as `L<n>` or `L<n>-L<n>`.
    fn nearest(&self, path: &str, lines: Option<(u64, u64)>) -> Vec<String> {
        let mut spans: Vec<(u64, u64)> =
            self.anchors.iter().filter(|at| at.path == path).filter_map(|at| at.lines).collect();
        spans.sort_unstable();
        spans.dedup();
        if let Some((from, to)) = lines
            && spans.len() > NEAREST
        {
            let distance = |&(start, end): &(u64, u64)| {
                if end < from { from - end } else { start.saturating_sub(to) }
            };
            spans.sort_by_key(distance);
            spans.truncate(NEAREST);
            spans.sort_unstable();
        } else {
            spans.truncate(NEAREST);
        }
        spans
            .into_iter()
            .map(
                |(start, end)| {
                    if start == end { format!("L{start}") } else { format!("L{start}-L{end}") }
                },
            )
            .collect()
    }
}

// One line span a `requirement` may anchor at, root-relative; no lines is
// the whole file.
#[derive(Debug)]
struct Anchored {
    path: String,
    lines: Option<(u64, u64)>,
}

impl Anchored {
    // Whether a claim's anchor at `path` over `lines` shares a line with this
    // one. A whole-file span here covers every line of its file; a claim
    // citing a whole file against listed lines cites none of them.
    fn overlaps(&self, path: &str, lines: Option<(u64, u64)>) -> bool {
        self.path == path
            && match (self.lines, lines) {
                (None, _) => true,
                (Some(_), None) => false,
                (Some((start, end)), Some((from, to))) => from <= end && start <= to,
            }
    }
}

// The lines an `endpoint` claim says its surface registers, root-relative,
// and the stem the surface's id leads with.
#[derive(Debug)]
struct Owner<'a> {
    id: &'a str,
    stem: &'a str,
    path: String,
    lines: (u64, u64),
    cited: Anchor<'a>,
}

impl<'a> Owner<'a> {
    fn of(claim: &'a Claim) -> Option<Self> {
        let id = claim.id.as_deref()?;
        let cited = claim.anchor()?.ok()?;
        Some(Self {
            id,
            stem: stem(id),
            path: beneath(cited.path).ok()?,
            lines: cited.lines?,
            cited,
        })
    }

    // Whether a citation at `path` over `lines` lies wholly within these
    // lines; a whole-file citation does not.
    fn holds(&self, path: &str, lines: Option<(u64, u64)>) -> bool {
        let (start, end) = self.lines;
        self.path == path && lines.is_some_and(|(from, to)| start <= from && to <= end)
    }
}

// What the turn is put over: the lent tree, files settled beneath it, or the
// inline value itself.
#[derive(Debug)]
enum Lend<'a> {
    Tree,
    Files(Scope),
    Value(&'a str),
}

struct Citation<'a> {
    index: usize,
    claim: &'a Claim,
    cited: Anchor<'a>,
}

fn stem(id: &str) -> &str {
    id.split('.').next().unwrap_or(id)
}

// Blank or missing content is the claim gate's finding.
fn copied(index: usize, claim: &Claim, held: &str) -> Option<String> {
    let content = claim.content()?;
    if content.trim().is_empty()
        || held.contains(content)
        || held.replace("\r\n", "\n").contains(content)
    {
        return None;
    }
    Some(format!(
        "- claim {index}: `contract` `{}` `content` is not in the source as written; copy the \
         definition verbatim from the lines its `path` cites, never restate it",
        claim.id.as_deref().unwrap_or("<unnamed>")
    ))
}

// The range is already within the file. Keep the original line terminators.
fn lines_of(body: &str, lines: Option<(u64, u64)>) -> &str {
    let Some((start, end)) = lines else { return body };
    let mut from = 0;
    let mut to = 0;
    for (number, line) in (1..=end).zip(body.split_inclusive('\n')) {
        if number == start {
            from = to;
        }
        to += line.len();
    }
    &body[from..to]
}

fn read_file(root: &str, path: &str) -> Option<Vec<u8>> {
    let root = Path::new(root);
    if !matches!(standing(root, path), Ok(Standing::File)) {
        return None;
    }
    std::fs::read(root.join(path)).ok()
}

pub fn line_count(root: &str, path: &str) -> Option<u64> {
    read_file(root, path).as_deref().map(count_lines)
}

// A trailing newline closes the last line rather than opening another.
fn count_lines(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.split_inclusive(|&byte| byte == b'\n').count()).unwrap_or(u64::MAX)
}

// The files a seam is held to, root-relative in the adapter's order, and the
// bodies of the leading ones that fit within `INLINE_BYTES` together.
#[derive(Debug)]
struct Scope {
    files: Vec<String>,
    inlined: Vec<String>,
}

impl Scope {
    fn settle(source: &str, root: &str, named: &[String]) -> Result<Self, Error> {
        let mut files: Vec<String> = Vec::with_capacity(named.len());
        for path in named {
            let file =
                beneath(path).map_err(|reason| bad_request!("`{source}`: `{path}` {reason}"))?;
            push_unique(&mut files, file);
        }

        let inlined = inline(root, &files);
        Ok(Self { files, inlined })
    }

    const fn inlined(&self) -> Inlined<'_> {
        Inlined {
            files: self.files.as_slice(),
            bodies: self.inlined.as_slice(),
        }
    }

    // The files past the inlined ones.
    fn listed(&self) -> &[String] {
        &self.files[self.inlined.len()..]
    }
}

// The bodies of the leading files of `files`, in order, for as long as each
// is a UTF-8 regular file and they fit within `INLINE_BYTES` together; the
// first that is not, or does not, ends the run and is listed with the rest.
pub fn inline(root: &str, files: &[String]) -> Vec<String> {
    let root = Path::new(root);
    let mut total = 0u64;
    let mut inlined = Vec::new();

    for file in files {
        if !matches!(standing(root, file), Ok(Standing::File)) {
            break;
        }
        let path = root.join(file);
        let Ok(meta) = path.symlink_metadata() else { break };
        let Some(sum) = total.checked_add(meta.len()) else { break };
        if sum > INLINE_BYTES {
            break;
        }
        let Ok(body) = std::fs::read_to_string(path) else { break };
        total = sum;
        inlined.push(body);
    }

    inlined
}

// The files of a scope whole: a heading per file, then its lines in a fence
// no run of backticks inside can close, each led by its number.
pub struct Inlined<'a> {
    pub files: &'a [String],
    pub bodies: &'a [String],
}

impl Display for Inlined<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (position, (file, body)) in self.files.iter().zip(self.bodies).enumerate() {
            if position > 0 {
                f.write_str("\n\n")?;
            }
            let lines: Vec<&str> = body.lines().collect();
            let width = lines.len().max(1).to_string().len();
            let fence = "`".repeat(longest_run(body).max(2) + 1);
            let count = match lines.len() {
                1 => "1 line".to_owned(),
                n => format!("{n} lines"),
            };
            writeln!(f, "### `{file}` ({count})\n\n{fence}")?;
            for (number, line) in (1..).zip(&lines) {
                writeln!(f, "{number:>width$}|{line}")?;
            }
            f.write_str(&fence)?;
        }
        Ok(())
    }
}

fn longest_run(body: &str) -> usize {
    let mut longest = 0;
    let mut run = 0;
    for c in body.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    longest
}

// The turn is one of several in flight, so its events and its question name
// the seam: the events for the run's log, the question for a backend's
// per-completion telemetry. A failure's description is `join`'s to report
// once, so the event carries the class alone.
#[tracing::instrument(skip_all, fields(source = %ctx.input.name, seam = index))]
async fn turn(
    system: &str, ctx: &Context, docs: &[Doc], index: usize, plan: &Plan<'_>,
) -> Result<Evidence, Error> {
    let source = &ctx.input.name;
    let mut question = Question::<Evidence>::new(&format!("evidence-{source}-{index}"))
        .system(system)
        .tools(reference::tools());
    if let SourceContent::Workspace(root) = &ctx.input.content {
        question = question.workspace(root);
    }

    let brief = Brief {
        adapter_id: &ctx.adapter_id,
        source,
        plan,
    };

    let ask = || async {
        question
            .ask(
                brief.to_string(),
                Some(reference::serve(docs, RUNTIME, source, Some(index))),
                |answer| {
                    let mut findings = answer.findings();
                    findings.extend(plan.findings(&ctx.input.content, answer));
                    if findings.is_empty() {
                        return Ok(());
                    }
                    tracing::debug!(%source, seam = index, ?findings, "candidate rejected");
                    Err(findings)
                },
            )
            .await?
            .map_err(Error::from)
    };

    let label = plan.label();
    tracing::info!(%source, seam = index, label, files = plan.size(), "mining");

    let outcome = match ask().await {
        Err(error) if error.kind() == ErrorKind::BadGateway => {
            tracing::warn!(
                %source,
                seam = index,
                label,
                %error,
                "failed upstream; putting the turn once more"
            );
            ask().await
        }
        outcome => outcome,
    };

    match &outcome {
        Ok(evidence) => {
            tracing::info!(%source, seam = index, label, claims = evidence.claims.len(), "mined");
            if tracing::enabled!(tracing::Level::TRACE) {
                let json = serde_json::to_string(evidence).unwrap_or_default();
                tracing::trace!(%source, seam = index, evidence = %json, "accepted");
            }
        }
        Err(error) => {
            tracing::warn!(%source, seam = index, label, code = %error.code(), "failed");
        }
    }

    outcome
}

// The user turn of one seam.
struct Brief<'a> {
    adapter_id: &'a str,
    source: &'a str,
    plan: &'a Plan<'a>,
}

impl Display for Brief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Extract the claim set of the source `{source}` bound to adapter `{id}`.\n\n",
            id = self.adapter_id,
            source = self.source,
        )?;

        // the adapter's text
        if !self.plan.text.is_empty() {
            f.write_str(self.plan.text)?;
            f.write_str("\n\n")?;
        }

        // the lend
        match &self.plan.lend {
            Lend::Files(scope) if scope.inlined.is_empty() => {
                f.write_str(
                    "`$SOURCE_DIR` is the bound source tree, lent read-only: the root of every \
                     file you can read. Mine these files beneath it and nothing else:\n",
                )?;
                for file in &scope.files {
                    write!(f, "\n- `{file}`")?;
                }
            }
            Lend::Files(scope) if scope.listed().is_empty() => {
                f.write_str(
                    "`$SOURCE_DIR` is the bound source tree, lent read-only: the root every \
                     `path` is relative to. Mine these files beneath it and nothing else. Each is \
                     laid out here whole, every line led by its number, so cite `#L<n>` from the \
                     numbers shown rather than reading it again:\n\n",
                )?;
                scope.inlined().fmt(f)?;
            }
            Lend::Files(scope) => {
                let (inlined, those) = match scope.inlined.len() {
                    1 => ("The first is".to_owned(), "it"),
                    n => (format!("The first {n} are"), "them"),
                };
                write!(
                    f,
                    "`$SOURCE_DIR` is the bound source tree, lent read-only: the root every \
                     `path` is relative to. Mine these files beneath it and nothing else. \
                     {inlined} laid out here whole, every line led by its number, so cite \
                     `#L<n>` from the numbers shown rather than reading {those} again; the rest \
                     are listed after {those}, to read from `$SOURCE_DIR` as the seam reaches \
                     them:\n\n"
                )?;
                scope.inlined().fmt(f)?;
                f.write_str("\n\nThe rest of this seam's files:\n")?;
                for file in scope.listed() {
                    write!(f, "\n- `{file}`")?;
                }
            }
            Lend::Tree => f.write_str(
                "`$SOURCE_DIR` is the bound source tree, lent read-only: the root of every file \
                 you can read, and the root every `path` is relative to. Walk it as the prompt \
                 describes.",
            )?,
            Lend::Value(value) => write!(
                f,
                "The bound seam is this inline value; no `$SOURCE_DIR` is lent:\n\n{value}"
            )?,
        }

        // the stems
        match self.plan.stems.as_slice() {
            [] => {}
            [stem] => write!(
                f,
                "\n\nLead every `requirement`, `criterion`, and `retire` id with the stem \
                 `{stem}` as its first dotted segment; an id under another stem is refused."
            )?,
            stems => {
                write!(
                    f,
                    "\n\nLead every `requirement`, `criterion`, and `retire` id with one of the \
                     stems {} as its first dotted segment; an id under another stem is refused.",
                    quoted(stems)
                )?;
            }
        }

        // the anchors
        if !self.plan.anchors.is_empty() {
            f.write_str(
                "\n\nA `requirement` anchors at one of the lines the text above lists — where its \
                 behaviour starts; one anchored at any other line is refused.",
            )?;
        }

        // the anchor rule
        f.write_str(match &self.plan.lend {
            Lend::Files(_) => {
                "\n\nAnchor every `path` relative to `$SOURCE_DIR`, within these files. Nothing \
                 outside it is reachable; extract mines only this source."
            }
            Lend::Tree => {
                "\n\nAnchor every `path` relative to `$SOURCE_DIR`. Nothing outside it is \
                 reachable; extract mines only this source."
            }
            Lend::Value(_) => "\n\nNothing else is reachable; extract mines only this source.",
        })?;

        f.write_str(
            "\n\nThe claim rules (`claims.md`) are already in the system prompt; the prompt's \
             further references are available through this call's `read_doc` tool (`list_docs` \
             enumerates them); load referenced bodies on demand.\n\n\
             Answer with one JSON object matching the gated claims schema. The caller persists \
             the document; do not write it yourself.",
        )
    }
}

fn join(
    source: &str, outcomes: BTreeMap<usize, Result<Evidence, Error>>,
) -> Result<Evidence, Error> {
    let count = outcomes.len();
    let mut claims = Vec::new();
    let mut failed = Vec::new();
    for (index, outcome) in outcomes {
        match outcome {
            Ok(evidence) => claims.extend(evidence.claims),
            Err(error) => failed.push((index, error)),
        }
    }

    match failed.as_slice() {
        [] => Ok(Evidence { claims }),
        [(_, only)] if count == 1 => Err(only.clone()),
        [(_, first), ..] => {
            let report: Vec<String> = failed
                .iter()
                .map(|(index, error)| format!("- seam {index}: {}", error.description()))
                .collect();
            Err(described(
                first,
                format!(
                    "`{source}`: {} of {count} seams failed:\n{}",
                    failed.len(),
                    report.join("\n")
                ),
            ))
        }
    }
}

// `error` with `description` in place of its own; the class and code carry.
fn described(error: &Error, description: String) -> Error {
    Error::new(error.kind(), error.code(), description)
}
