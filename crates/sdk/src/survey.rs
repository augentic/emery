//! Model-assisted surface discovery and seam cutting for source adapters.
//!
//! [`seams`] surveys a parsed [`code::Tree`] through the adapter's
//! [`code::Recogniser`], asking the model to anchor each surface and deriving
//! stems, closures, and [`Survey`] seams from the accepted anchors.
//! [`surfaces`] runs the surface-discovery turn alone over adapter-supplied
//! [`Facts`].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::is_kebab;
use emery_adapter::source::{Anchor, BadAnchor, Claim, ClaimKind, Evidence, SourceContent};
use emery_lexicon::Lexicon;
use emery_prose::Doc;
use omnia_sdk::model::Question;
use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use self::code::{Recogniser, Tree};
use self::locator::SurfaceLocator;
use crate::extract::{Inlined, Seam, inline, line_count};
use crate::{Context, RUNTIME, SURVEY, beneath, prompt, push_unique, quoted, reference, unique};

pub mod code;
mod cut;
mod dialect;
mod locator;
pub mod resolve;
pub mod route;
mod skeleton;
pub mod tests;

pub use self::dialect::{Annotations, ClassSyntax, Dialect};
pub use self::skeleton::{TABLE_BYTES, types};

/// A span of lines within one file, 1-based and inclusive.
///
/// The default holds no line. [`Display`] renders the span as prose, with an
/// en dash; [`Lines::anchor`] renders it in the claim `path` grammar. The
/// span an [`Anchor`] cites converts into one, a line past `u32::MAX`
/// saturating.
///
/// # Examples
///
/// ```
/// use emery_sdk::survey::Lines;
///
/// let span = Lines { start: 3, end: 5 };
/// assert!(span.holds(4));
/// assert!(span.contains(Lines { start: 4, end: 5 }));
/// assert_eq!(span.first(), Lines::at(3));
/// assert_eq!(span.anchor(), "L3-L5");
/// assert_eq!(span.to_string(), "L3–L5");
/// assert_eq!(Lines::from((7, 7)).anchor(), "L7");
/// ```
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub struct Lines {
    /// The first line of the span.
    pub start: u32,
    /// The last line of the span, no earlier than the first.
    pub end: u32,
}

impl Lines {
    /// Returns a one-line span at `line`.
    #[must_use]
    pub const fn at(line: u32) -> Self {
        Self {
            start: line,
            end: line,
        }
    }

    /// Returns the one-line span at [`start`](Self::start).
    #[must_use]
    pub const fn first(self) -> Self {
        Self::at(self.start)
    }

    /// Returns whether `other` lies wholly within this span.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }

    /// Returns whether `line` lies within this span.
    #[must_use]
    pub const fn holds(self, line: u32) -> bool {
        self.start <= line && line <= self.end
    }

    /// Returns the span in the claim anchor grammar: `L3`, or `L3-L5`.
    #[must_use]
    pub fn anchor(self) -> String {
        if self.start == self.end {
            format!("L{}", self.start)
        } else {
            format!("L{}-L{}", self.start, self.end)
        }
    }
}

impl From<(u64, u64)> for Lines {
    fn from((start, end): (u64, u64)) -> Self {
        let line = |cited: u64| u32::try_from(cited).unwrap_or(u32::MAX);
        Self {
            start: line(start),
            end: line(end),
        }
    }
}

impl Display for Lines {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if self.start == self.end {
            write!(f, "L{}", self.start)
        } else {
            write!(f, "L{}–L{}", self.start, self.end)
        }
    }
}

/// What an adapter's code read of a tree, for the model to name its surfaces from.
///
/// The model is told how to read what code found, never how to find it: the
/// adapter lists every production module, renders what locates the surfaces
/// among them as `text`, and names the files worth inlining into the turn whole.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Facts<'a> {
    /// Every production module of the tree, root-relative; an anchor names one of these.
    pub modules: &'a [String],
    /// What the adapter's code read: the manifest, the bootstrap, the registration sites.
    pub text: &'a str,
    /// The files inlined into the turn whole, in order, for as long as they
    /// fit within [`INLINE_BYTES`](crate::INLINE_BYTES) together; the rest are left to the lend.
    pub files: &'a [String],
}

/// Returns the surfaces the model names in a workspace source.
///
/// `docs` must contain `survey.md`, which becomes the system prompt. The turn
/// carries the adapter's `facts`, lends the tree read-only, and offers the
/// embedded references through the reference tools.
///
/// Each answered surface is held to the tree before it is returned:
///
/// - Its `anchor` must parse under the claim `path` grammar, name one of
///   `facts.modules`, and cite lines the file holds.
/// - Its `stem` must be lowercase kebab-case and name no technology of the
///   fixed [`Lexicon`], since every id under it leads with it.
/// - Its `name` must be non-empty and unique.
/// - Each `unreached` module must be one of `facts.modules` and no surface's
///   entry.
///
/// `check` then holds the answer to what the adapter alone can know and
/// returns its own findings, empty for none. Every finding is returned to the
/// model together for one correction round, until the host's round limit is
/// reached.
///
/// Every anchor and `unreached` path is normalised root-relative, as
/// `facts.modules` spells them, before `check` sees it and in the returned
/// [`Inventory`]. Paths outside the grammar or escaping the root are left as
/// answered for the finding that names them.
///
/// # Errors
///
/// - Returns [`ErrorKind::BadRequest`](crate::ErrorKind::BadRequest) when the model rejects the request or no
///   valid answer is produced within the available rounds or the backend's
///   time budget.
/// - Returns [`ErrorKind::ServerError`](crate::ErrorKind::ServerError) when `docs` does not contain `survey.md`
///   or the source is an inline value with no tree to survey.
/// - Returns [`ErrorKind::BadGateway`](crate::ErrorKind::BadGateway) when a model tool or transport fails.
pub async fn surfaces(
    ctx: &Context, docs: &[Doc], facts: &Facts<'_>,
    mut check: impl FnMut(&Inventory) -> Vec<String> + Send,
) -> Result<Inventory, Error> {
    let source = &ctx.input.name;
    let SourceContent::Workspace(root) = &ctx.input.content else {
        return Err(server_error!(
            "`{source}`: a survey by model needs a workspace input, not an inline value"
        ));
    };
    let question = Question::<Inventory>::new(&format!("survey-{source}"))
        .system(prompt(docs, SURVEY)?)
        .tools(reference::tools())
        .workspace(root);
    let inlined = inline(root, facts.files);
    let brief = Brief {
        adapter_id: &ctx.adapter_id,
        source,
        facts,
        inlined: &inlined,
    };

    tracing::info!(%source, modules = facts.modules.len(), "surveying by model");
    let inventory = question
        .ask(brief.to_string(), Some(reference::serve(docs, RUNTIME, source, None)), |answer| {
            // the gate and the adapter's check read one spelling of every path
            let answer = answer.normalised();
            let mut findings = answer.findings(root, facts.modules);
            findings.extend(check(&answer));
            if findings.is_empty() {
                return Ok(());
            }
            tracing::debug!(%source, ?findings, "candidate rejected");
            Err(findings)
        })
        .await?
        .map_err(Error::from)?
        .normalised();

    tracing::info!(
        %source,
        surfaces = inventory.surfaces.len(),
        unreached = inventory.unreached.len(),
        "surveyed by model"
    );
    if tracing::enabled!(tracing::Level::DEBUG) {
        let named: Vec<String> = inventory
            .surfaces
            .iter()
            .map(|surface| format!("{} @ {} as {}", surface.name, surface.anchor, surface.stem))
            .collect();
        tracing::debug!(%source, ?named, "the model's surfaces");
    }

    Ok(inventory)
}

// The user turn of the survey. The lend carries the root, so the brief never
// names it.
struct Brief<'a> {
    adapter_id: &'a str,
    source: &'a str,
    facts: &'a Facts<'a>,
    inlined: &'a [String],
}

impl Display for Brief<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Survey the source `{source}` bound to adapter `{id}` before it is mined.\n\n",
            id = self.adapter_id,
            source = self.source,
        )?;

        // the adapter's facts
        if !self.facts.text.trim().is_empty() {
            f.write_str(self.facts.text.trim_end())?;
            f.write_str("\n\n")?;
        }

        // the modules
        f.write_str(
            "`$SOURCE_DIR` is the bound source tree, lent read-only: the root every `anchor` is \
             relative to. The production modules this adapter mines are these, and no other \
             file is a module:\n",
        )?;
        for module in self.facts.modules {
            write!(f, "\n- `{module}`")?;
        }

        // the inlined files
        if !self.inlined.is_empty() {
            let (these, them) = match self.inlined.len() {
                1 => ("This file is", "it"),
                _ => ("These files are", "them"),
            };
            write!(
                f,
                "\n\n{these} laid out here whole, every line led by its number, so cite `#L<n>` \
                 from the numbers shown rather than reading {them} again:\n\n"
            )?;
            Inlined {
                files: self.facts.files,
                bodies: self.inlined,
            }
            .fmt(f)?;
        }

        f.write_str(
            "\n\nName each surface the source exposes as the prompt describes: what a caller \
             outside the source does through it; its `anchor` — the module of the list above \
             where it is registered or declared, and the lines of that registration or \
             declaration, as `<path>#L<n>-L<n>`; and the `stem` its `requirement` and \
             `criterion` ids lead with, lowercase kebab-case, under the prompt's convention. \
             Several surfaces may anchor in one module. List under `unreached` each module of \
             the list no surface reaches — dead code, or a module you cannot place — rather than \
             inventing a surface for it. When the tree declares no surface, answer none.\n\n\
             Nothing outside `$SOURCE_DIR` is reachable. The caller derives what each surface \
             reaches from the anchor you name — follow nothing, group nothing, and extract \
             nothing yourself.\n\n\
             The prompt's references are available through this call's `read_doc` tool \
             (`list_docs` enumerates them); load referenced bodies on demand.\n\n\
             Answer with one JSON object matching the survey schema.",
        )
    }
}

/// The seams of a surveyed source, and the claims its code states by itself.
///
/// [`seams`] returns one for a parsed workspace tree and [`Survey::value`]
/// for an inline value; [`Survey::extract`] mines the seams and joins the
/// `type` and `endpoint` claims to the evidence through [`Survey::join`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Survey {
    /// One seam per cut, each carrying its brief, files, stems, and anchors.
    pub seams: Vec<Seam>,
    /// The `type` claims the modules the seams reach declare, for
    /// [`Survey::join`] to put in place of the model's.
    pub types: Vec<Claim>,
    /// The `endpoint` claims of the surfaces with a trigger, one each
    /// through [`Surface::endpoint`](code::Surface::endpoint), for
    /// [`Survey::join`] to put in place of the model's.
    pub endpoints: Vec<Claim>,
}

impl Survey {
    /// Returns the survey of an inline value parsed as `module`.
    ///
    /// One seam over the whole input, with no survey turn, the `type`
    /// claims `module` declares, unanchored, and no `endpoint`, since no
    /// surface was named to carry a trigger.
    #[must_use]
    pub fn value(dialect: &Dialect, module: &code::Module) -> Self {
        Self {
            seams: vec![Seam::whole()],
            types: types(dialect, [module], false),
            endpoints: Vec::new(),
        }
    }

    /// Mines this survey's seams and returns the evidence with its own claims joined.
    ///
    /// The checks of [`extract`](crate::extract) apply to every seam.
    /// [`Survey::join`] replaces the model's `type` and `endpoint` claims
    /// with this survey's.
    ///
    /// A `requirement` citing lines wholly inside an endpoint's registration
    /// goes back for correction unless at least one endpoint containing
    /// those lines shares its stem.
    ///
    /// # Errors
    ///
    /// As for [`extract`](crate::extract):
    ///
    /// - [`ErrorKind::BadRequest`](crate::ErrorKind::BadRequest) for invalid
    ///   input, a refused request or exhausted corrections or time budget.
    /// - [`ErrorKind::ServerError`](crate::ErrorKind::ServerError) for an
    ///   invalid seam configuration or missing prompt.
    /// - [`ErrorKind::BadGateway`](crate::ErrorKind::BadGateway) for a model
    ///   tool or transport failure that persists after retry.
    pub async fn extract(self, ctx: &Context, docs: &[Doc]) -> Result<Evidence, Error> {
        let evidence = crate::extract::mine(ctx, docs, &self.seams, &self.endpoints).await?;
        Ok(self.join(evidence))
    }

    /// Returns `evidence` with this survey's `type` and `endpoint` claims in
    /// place of the model's.
    ///
    /// The declarations and the triggers are the code's to state: every
    /// `type` and `endpoint` claim the model answered is dropped, logged at
    /// DEBUG, and the parsed ones follow the claims kept, the endpoints
    /// after the types, each in its order. A `contract` the model answered
    /// is kept, since only the source can state one.
    #[must_use]
    pub fn join(self, mut evidence: Evidence) -> Evidence {
        let answered = evidence.claims.len();
        evidence
            .claims
            .retain(|claim| !matches!(claim.kind, ClaimKind::Type | ClaimKind::Endpoint));
        let dropped = answered - evidence.claims.len();
        if dropped > 0 {
            tracing::debug!(
                dropped,
                "type and endpoint claims the model answered give way to the code's"
            );
        }
        evidence.claims.extend(self.types);
        evidence.claims.extend(self.endpoints);
        evidence
    }
}

/// Returns the seams of a parsed workspace tree, its surfaces named by the model.
///
/// One survey turn is put through [`surfaces`] under `docs`'s `survey.md`,
/// carrying the facts the tree holds:
///
/// - the manifest and the bootstrap
/// - every call that hands a function to a package
/// - every function, method, and class under a package's decorator
/// - what the entry modules export and the packages imported
///
/// Every module where the facts locate a surface must be reached by a named
/// surface or listed in `unreached`. Each accepted anchor is read by the
/// tree's [`Recogniser`] for the stem, the ids, the methods, and the closure
/// the code spells there.
///
/// The seams are cut from the surfaces:
///
/// - A tree within [`INLINE_BYTES`](crate::INLINE_BYTES) or of one module becomes one seam over
///   every module, held to every stem its surfaces carry.
/// - A larger tree becomes one seam per stem over the modules its surfaces
///   reach, widened with [`Tree::widening`](code::Tree::widening) where an
///   import cannot be followed.
/// - A tree with no named surface is cut mechanically into one seam within
///   the budget, or one per top-level directory past it.
///
/// Each seam includes the data files its modules name, the workspace tests
/// importing its modules, and a `lexicon` built with [`Lexicon::from_packages`].
/// The returned [`Survey`] also holds the [`types`] of the reached modules
/// and the `endpoint` claims of surfaces with a trigger.
///
/// # Errors
///
/// - Returns [`ErrorKind::BadRequest`](crate::ErrorKind::BadRequest) when the model rejects the request or no
///   valid answer is produced within the available rounds or the backend's
///   time budget.
/// - Returns [`ErrorKind::ServerError`](crate::ErrorKind::ServerError) when `docs` does not contain `survey.md`
///   or the source is an inline value with no tree to survey.
/// - Returns [`ErrorKind::BadGateway`](crate::ErrorKind::BadGateway) when a model tool or transport fails.
pub async fn seams<R: Recogniser>(
    ctx: &Context, docs: &[Doc], tree: &Tree<R>,
) -> Result<Survey, Error> {
    let source = &ctx.input.name;
    let locator = SurfaceLocator::new(tree);
    let modules: Vec<String> = tree.modules.keys().cloned().collect();
    let text = locator.facts();
    let files = locator.inlined();

    // trace the facts for a host reading them without a turn
    if tracing::enabled!(tracing::Level::TRACE) {
        let json = serde_json::Value::String(text.clone()).to_string();
        tracing::trace!(%source, facts = %json, "survey facts");
    }
    let facts = Facts {
        modules: &modules,
        text: &text,
        files: &files,
    };

    let inventory = surfaces(ctx, docs, &facts, |answer| locator.check(answer)).await?;

    let surfaces = locator.build(&inventory);
    let restemmed: Vec<String> = inventory
        .surfaces
        .iter()
        .filter_map(|named| {
            let built = surfaces.iter().find(|surface| surface.name == named.name)?;
            (built.stem != named.stem)
                .then(|| format!("`{}`: `{}` for `{}`", named.name, built.stem, named.stem))
        })
        .collect();
    if !restemmed.is_empty() {
        tracing::debug!(
            %source,
            ?restemmed,
            "stems the code spells at the anchors, in place of the survey's"
        );
    }

    // log the modules under no surface
    let covered: BTreeSet<&str> =
        surfaces.iter().flat_map(|surface| surface.closure.iter().map(String::as_str)).collect();
    let unplaced: Vec<&String> =
        tree.modules.keys().filter(|path| !covered.contains(path.as_str())).collect();
    tracing::info!(%source, surfaces = surfaces.len(), unplaced = unplaced.len(), "placed by model");
    tracing::debug!(%source, ?unplaced, "modules under no surface");
    logged(source, "surveyed", &surfaces);

    let seams = cut::seams(tree, &surfaces);
    let reached = unique(seams.iter().flat_map(|seam| seam.files.iter().map(String::as_str)));
    let types = types(
        tree.dialect,
        reached.iter().filter_map(|path| tree.modules.get(*path)).map(|module| &**module),
        true,
    );
    let endpoints: Vec<Claim> = surfaces.iter().filter_map(code::Surface::endpoint).collect();
    tracing::debug!(%source, endpoints = endpoints.len(), "surfaces with a trigger");

    Ok(Survey {
        seams,
        types,
        endpoints,
    })
}

fn logged(source: &str, what: &str, surfaces: &[code::Surface]) {
    if !tracing::enabled!(tracing::Level::TRACE) {
        return;
    }
    let listed: Vec<serde_json::Value> = surfaces
        .iter()
        .map(|surface| {
            serde_json::json!({
                "name": surface.name,
                "entry": surface.entry,
                "stem": surface.stem,
                "lines": surface.lines.anchor(),
                "ids": surface.ids,
            })
        })
        .collect();
    let json = serde_json::Value::Array(listed).to_string();
    tracing::trace!(%source, surfaces = %json, "{what}");
}

/// The surfaces the model names in a source, and the modules none reaches.
///
/// An empty inventory is a valid answer: the tree declares no surface.
#[derive(Clone, Debug, Default, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
#[schemars(title = "Emery survey answer")]
pub struct Inventory {
    /// The surfaces in the order the model names them.
    pub surfaces: Vec<Surface>,
    /// The production modules no surface reaches, each root-relative, or
    /// empty for none.
    #[serde(default)]
    pub unreached: Vec<String>,
}

impl Inventory {
    // Every anchor and unreached path spelled root-relative, as the tree
    // spells its modules; one outside the grammar or escaping the root is
    // left as answered, for `findings` to name.
    fn normalised(&self) -> Self {
        let anchor = |spelled: &str| {
            let respelled = || {
                let anchor = Anchor::parse(spelled).ok()?;
                let path = beneath(anchor.path).ok()?;
                Some(
                    Anchor {
                        path: &path,
                        ..anchor
                    }
                    .to_string(),
                )
            };
            respelled().unwrap_or_else(|| spelled.to_owned())
        };

        let surfaces = self
            .surfaces
            .iter()
            .map(|surface| Surface {
                anchor: anchor(&surface.anchor),
                ..surface.clone()
            })
            .collect();
        let unreached = self
            .unreached
            .iter()
            .map(|path| beneath(path).unwrap_or_else(|_| path.clone()))
            .collect();

        Self { surfaces, unreached }
    }

    // What the tree alone can hold a normalised answer to: each anchor a
    // module of the list with lines its file holds, each stem in the grammar
    // and naming no technology, each name once, each unreached module of the
    // list and no surface's entry. A file's lines are counted once however
    // many anchors cite it.
    fn findings(&self, root: &str, modules: &[String]) -> Vec<String> {
        let mut findings = Vec::new();
        let mut names = BTreeSet::new();
        let mut entries = BTreeSet::new();
        let mut lines: BTreeMap<&str, Option<u64>> = BTreeMap::new();
        let lexicon = Lexicon::default();
        for (index, surface) in self.surfaces.iter().enumerate() {
            let label = if surface.name.trim().is_empty() {
                findings.push(format!("- surface {index}: has no name"));
                format!("surface {index}")
            } else {
                if !names.insert(surface.name.as_str()) {
                    findings.push(format!("- surface `{}` is listed twice", surface.name));
                }
                format!("surface `{}`", surface.name)
            };

            match Anchor::parse(&surface.anchor) {
                Err(reason) => {
                    findings.push(format!("- {label}: anchor `{}` {reason}", surface.anchor));
                }
                Ok(Anchor { path, lines: cited }) => {
                    let held = modules
                        .iter()
                        .any(|module| module == path)
                        .then(|| *lines.entry(path).or_insert_with(|| line_count(root, path)));
                    match (held, cited) {
                        (None, _) => findings.push(format!(
                            "- {label}: anchor `{}` names no module of this source; anchor within \
                             the modules listed",
                            surface.anchor
                        )),
                        (Some(None), _) => findings.push(format!(
                            "- {label}: anchor `{}` names no regular file under the lent tree",
                            surface.anchor
                        )),
                        (Some(Some(total)), Some((_, end))) if end > total => {
                            findings.push(format!(
                                "- {label}: anchor `{}` cites line {end}, but `{path}` has {total} \
                                 lines",
                                surface.anchor
                            ));
                        }
                        _ => {
                            entries.insert(path);
                        }
                    }
                }
            }

            if !is_kebab(&surface.stem) {
                findings.push(format!(
                    "- {label}: stem `{}` is not lowercase kebab-case",
                    surface.stem
                ));
            }
            let technology = lexicon.names(&surface.stem);
            if !technology.is_empty() {
                findings.push(format!(
                    "- {label}: stem `{}` names the technology {}; name it for what the surface \
                     handles or does, since every id under it leads with it",
                    surface.stem,
                    quoted(&technology)
                ));
            }
        }

        for path in &self.unreached {
            if !modules.contains(path) {
                findings.push(format!("- unreached `{path}` names no module of this source"));
            } else if entries.contains(path.as_str()) {
                findings.push(format!(
                    "- unreached `{path}` is a surface's entry; a module is one or the other"
                ));
            }
        }

        findings
    }
}

/// One surface the model names: what a caller does, where, and under which stem.
#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Surface {
    /// What a caller outside the source does through the surface, such as
    /// `POST /orders`, `import command`, or `orders consumer`.
    pub name: String,
    /// Where the surface is registered or declared in the claim `path`
    /// grammar, such as `src/routes/orders.ts#L12-L40` or the module path
    /// alone for the whole file.
    pub anchor: String,
    /// The stem every `requirement` and `criterion` of the surface leads
    /// with, in lowercase kebab-case.
    pub stem: String,
}

impl Surface {
    /// Parses the surface's `anchor` under the claim `path` grammar.
    ///
    /// # Errors
    ///
    /// Returns [`BadAnchor`] when the anchor is outside the grammar, which an
    /// accepted inventory's never is.
    pub fn anchor(&self) -> Result<Anchor<'_>, BadAnchor> {
        Anchor::parse(&self.anchor)
    }
}

// Each key's values together, the keys in first-occurrence order.
fn grouped<K: PartialEq, V>(items: impl IntoIterator<Item = (K, V)>) -> Vec<(K, Vec<V>)> {
    let mut groups: Vec<(K, Vec<V>)> = Vec::new();
    for (key, value) in items {
        match groups.iter_mut().find(|(known, _)| *known == key) {
            Some((_, values)) => values.push(value),
            None => groups.push((key, vec![value])),
        }
    }
    groups
}
