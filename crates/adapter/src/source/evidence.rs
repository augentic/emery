//! Defines evidence documents, claims, and their validation rules.
//!
//! An [`Evidence`] document contains [`Claim`]s from the closed [`ClaimKind`]
//! taxonomy. The adapter declares the document's [`SourceKind`] separately,
//! so evidence cannot assign its own authority.
//!
//! [`Evidence::findings`] implements the
//! [claim gate](crate#vocabulary). It validates claim identifiers, the
//! fields required by each claim kind, and the grammar of `path` anchors.

use std::collections::BTreeSet;
use std::fmt::{self, Display, Formatter};

use fluent_uri::Iri;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{BadMessage, BadPath, BadRoute, BadTrigger, Trigger, beneath, is_kebab};

/// The regular expression for dotted, kebab-case claim identifiers.
///
/// The derived schema for [`Claim::id`] carries it as a `pattern`, and the
/// claim gate enforces it again in code.
pub const CLAIM_ID_REGEX: &str = "^[a-z0-9]+(-[a-z0-9]+)*(\\.[a-z0-9]+(-[a-z0-9]+)*)*$";

// Keep a slash inside the word so a malformed address cannot name its parent.
fn withdrawal_words(clause: &str) -> Vec<&str> {
    clause
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '/' | '\'' | '’')))
        .filter(|word| !word.is_empty())
        .collect()
}

// A numbered id (`REQ-001`) or a change request's placeholder (`REQ-NEW-1`).
// The engine decides whether a record holds it.
fn record_id(word: &str) -> bool {
    ["ADR-", "CON-", "REQ-"]
        .into_iter()
        .find_map(|prefix| word.strip_prefix(prefix))
        .map(|rest| rest.strip_prefix("NEW-").unwrap_or(rest))
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

// A requirement's scenario, `REQ-002/SCN-003`, its requirement numbered or a
// placeholder. The engine decides whether a record holds it.
fn scenario_address(word: &str) -> bool {
    word.split_once('/').is_some_and(|(requirement, scenario)| {
        requirement.starts_with("REQ-") && record_id(requirement) && scenario_id(scenario)
    })
}

fn scenario_id(word: &str) -> bool {
    word.strip_prefix("SCN-")
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

// Whether the two words after a record withdraw it (`is retired`).
fn passive(pair: Option<&[&str]>) -> bool {
    pair.is_some_and(|pair| {
        matches!(pair[0].to_ascii_lowercase().as_str(), "is" | "was")
            && matches!(
                pair[1].to_ascii_lowercase().as_str(),
                "retired" | "withdrawn" | "removed" | "deprecated" | "dropped"
            )
    })
}

// A record or scenario an explanation cites, read whole: a scenario with the
// requirement its address, a following `of` or `in REQ-NNN`, or a split
// `REQ-NNN / SCN-NNN` names.
struct Cited<'w> {
    end: usize,
    scenario: bool,
    parent: Option<&'w str>,
}

impl<'w> Cited<'w> {
    fn at(words: &[&'w str], at: usize) -> Option<Self> {
        let word = words[at];
        let requirement = |offset: usize| {
            words.get(at + offset).copied().filter(|w| w.starts_with("REQ-") && record_id(w))
        };
        let scenario = |end, parent| Self {
            end,
            scenario: true,
            parent,
        };
        if scenario_address(word) {
            return Some(scenario(at, word.split_once('/').map(|(parent, _)| parent)));
        }
        if scenario_id(word) {
            let qualified = words
                .get(at + 1)
                .is_some_and(|w| matches!(w.to_ascii_lowercase().as_str(), "of" | "in"));
            let parent = requirement(2).filter(|_| qualified);
            return Some(scenario(if parent.is_some() { at + 2 } else { at }, parent));
        }
        if !record_id(word) {
            return None;
        }
        let split =
            words.get(at + 1) == Some(&"/") && words.get(at + 2).is_some_and(|w| scenario_id(w));
        let parent = requirement(0).filter(|_| split);
        Some(Self {
            end: if parent.is_some() { at + 2 } else { at },
            scenario: parent.is_some(),
            parent,
        })
    }
}

fn conjunction(word: &str) -> bool {
    matches!(word, "and" | "or" | "and/or")
}

fn addressed(word: &str) -> bool {
    record_id(word) || scenario_address(word)
}

// A word that reads as a scenario reference or joins record ids with `/`
// but is no scenario address: never read as the requirement it may name.
fn malformed_reference(word: &str) -> bool {
    let scenario = |part: &str| part.get(..4).is_some_and(|lead| lead.eq_ignore_ascii_case("scn-"));
    let joined =
        word.contains('/') && word.split('/').any(|part| record_id(part) || scenario(part));
    (scenario(word) || joined) && !scenario_address(word)
}

// One withdrawal verb's directive within a clause: whether it has named a
// record, and whether it leads the clause rather than joining a verb before
// it with `and` or `or`.
#[derive(Clone, Copy)]
struct Directive {
    named: bool,
    leads: bool,
}

impl Directive {
    // Only a directive leading its clause withdraws something on its own; a
    // joined verb may sit inside a description of the record.
    const fn unnamed(self) -> bool {
        self.leads && !self.named
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Object {
    Unknown,
    Direct,
    Described,
    Reference,
    // Explaining an explicit withdrawal, and whether it has cited a scenario.
    Explanation { listed: bool },
    // After a conjunction joins more to an explanation (see `Object::cite`).
    Joined { listed: bool },
}

impl Object {
    // Only a clause explaining an explicit withdrawal can cite a scenario
    // without targeting it. A keep or exception can contradict the withdrawal.
    // A reference word inside an explanation keeps the scenarios it listed.
    const fn reference(self, explicit: bool) -> Self {
        match self {
            Self::Explanation { listed } | Self::Joined { listed } => Self::Explanation { listed },
            Self::Reference => Self::Reference,
            _ if explicit => Self::Explanation { listed: false },
            _ => Self::Reference,
        }
    }

    const fn explains(self) -> bool {
        matches!(self, Self::Explanation { .. })
    }

    // The state once an explanation cites `cited`, or `None` where it may be
    // a second withdrawal. After a conjunction it is one when `next` withdraws
    // it, when the claim withdraws a scenario, when it is a scenario of a
    // requirement the claim withdraws, or when it is a scenario that continues
    // no list of cited scenarios.
    fn cite(self, cited: &Cited<'_>, named: &[String], next: Option<&[&str]>) -> Option<Self> {
        match self {
            Self::Explanation { listed } => Some(Self::Explanation {
                listed: listed || cited.scenario,
            }),
            Self::Joined { listed } => {
                let target = passive(next)
                    || (cited.scenario && !listed)
                    || named.iter().any(|id| id.contains('/') || cited.parent == Some(id.as_str()));
                (!target).then_some(Self::Joined {
                    listed: listed || cited.scenario,
                })
            }
            _ => None,
        }
    }

    const fn join(self) -> Self {
        match self {
            Self::Explanation { listed } => Self::Joined { listed },
            other => other,
        }
    }
}

/// A parsed `path` anchor: the file a claim cites and the lines within it.
///
/// The grammar is `<path>`, `<path>#L<n>`, or `<path>#L<start>-L<end>`,
/// with the path relative to the source root and the lines 1-indexed.
///
/// # Examples
///
/// ```
/// use emery_adapter::source::Anchor;
///
/// let anchor = Anchor::parse("src/orders.ts#L12-L34")?;
/// assert_eq!(anchor.path, "src/orders.ts");
/// assert_eq!(anchor.lines, Some((12, 34)));
/// assert_eq!(anchor.to_string(), "src/orders.ts#L12-L34");
///
/// assert!(Anchor::parse("../secret.ts").is_err());
/// assert!(Anchor::parse("src/orders.ts#L34-L12").is_err());
/// # Ok::<(), emery_adapter::source::BadAnchor>(())
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Anchor<'a> {
    /// The cited file, relative to the source root.
    pub path: &'a str,
    /// The cited line range, inclusive, when the anchor names one.
    pub lines: Option<(u64, u64)>,
}

impl<'a> Anchor<'a> {
    /// Parses `anchor` under the grammar of the claim rules.
    ///
    /// # Errors
    ///
    /// Returns [`BadAnchor`] describing the first rule the anchor breaks: a
    /// path [`beneath`] refuses, a fragment outside the grammar, or a range
    /// that ends before it starts.
    pub fn parse(anchor: &'a str) -> Result<Self, BadAnchor> {
        let (path, fragment) = match anchor.split_once('#') {
            Some((path, fragment)) => (path, Some(fragment)),
            None => (anchor, None),
        };
        beneath(path)?;
        Ok(Self {
            path,
            lines: fragment.map(lines).transpose()?,
        })
    }
}

// The anchor in the grammar `parse` reads: one line as `#L<n>`, never as a
// range of one.
impl Display for Anchor<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.path)?;
        match self.lines {
            None => Ok(()),
            Some((start, end)) if start == end => write!(f, "#L{start}"),
            Some((start, end)) => write!(f, "#L{start}-L{end}"),
        }
    }
}

// The fragment after `#`: `L<n>` or `L<start>-L<end>`, each a positive
// decimal with no sign, padding, or whitespace, the end not before the start.
fn lines(fragment: &str) -> Result<(u64, u64), BadAnchor> {
    let number = |text: &str| -> Option<u64> {
        let digits = text.strip_prefix('L')?;
        (!digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit()))
            .then(|| digits.parse().ok())
            .flatten()
    };
    let (start, end) = match fragment.split_once('-') {
        Some((start, end)) => number(start).zip(number(end)),
        None => number(fragment).map(|line| (line, line)),
    }
    .ok_or(BadAnchor::Grammar)?;
    if end < start {
        return Err(BadAnchor::Reversed { start, end });
    }
    Ok((start, end))
}

/// The rule a `path` anchor breaks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BadAnchor {
    /// The path breaks a rule of [`beneath`].
    Path(BadPath),
    /// The fragment is not `#L<n>` or `#L<start>-L<end>`.
    Grammar,
    /// The range ends before it starts.
    Reversed {
        /// The first cited line.
        start: u64,
        /// The last cited line, before the first.
        end: u64,
    },
}

impl From<BadPath> for BadAnchor {
    fn from(bad: BadPath) -> Self {
        Self::Path(bad)
    }
}

impl Display for BadAnchor {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Path(bad) => bad.fmt(f),
            Self::Grammar => f.write_str("is not `<path>`, `<path>#L<n>`, or `<path>#L<n>-L<n>`"),
            Self::Reversed { start, end } => {
                write!(f, "ends at line {end}, before it starts at line {start}")
            }
        }
    }
}

/// Why the records a `retire` claim withdraws are unclear.
///
/// [`Claim::withdrawn_records`] returns it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UnclearWithdrawal {
    /// The statement mentions this record without making it the object of a withdrawal.
    Mention(String),
    /// The statement withdraws these records, a decision, contract or scenario among them, and in a clause of its own something it names by no record ID.
    Mixed(Vec<String>),
    /// The statement names this scenario or record reference outside the `REQ-NNN/SCN-NNN` grammar.
    Malformed(String),
}

impl Display for UnclearWithdrawal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mention(id) => write!(f, "mentions {id} without identifying what is withdrawn"),
            Self::Mixed(ids) => write!(
                f,
                "withdraws {} and, in another directive, something it names by no record ID; \
                 name one record per withdrawal",
                ids.join(", ")
            ),
            Self::Malformed(reference) => write!(
                f,
                "names `{reference}`, which is neither a record ID nor a scenario address \
                 (`REQ-NNN/SCN-NNN`)"
            ),
        }
    }
}

impl std::error::Error for UnclearWithdrawal {}

impl std::error::Error for BadAnchor {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Path(bad) => Some(bad),
            Self::Grammar | Self::Reversed { .. } => None,
        }
    }
}

/// A collection of claims extracted from one source.
///
/// The source kind is declared in adapter metadata and is not part of this
/// document. Unknown document fields are rejected during deserialisation, and
/// a document serialises back to the JSON it was answered as, with absent
/// optional fields omitted and a malformed `synopsis` dropped
/// (see [`Claim`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
#[schemars(title = "Emery evidence answer")]
pub struct Evidence {
    /// The claims in source extraction order.
    pub claims: Vec<Claim>,
}

impl Evidence {
    /// Returns every rule the document's claims break, one line each.
    ///
    /// Findings come in claim order and name the claim by its index. An empty
    /// result means the document passes the claim gate:
    ///
    /// - every id is in the grammar;
    /// - every required extra is present and no refused extra is carried;
    /// - every `path` parses as an [`Anchor`];
    /// - every `endpoint` carries exactly one `route` or `message` extra
    ///   that parses as a [`Trigger`];
    /// - every `contract`'s `content` is non-blank text that is more than a
    ///   URL, and its `requirements` list distinct claim ids;
    /// - every `requirement`'s `keep-only`, where it carries one, is a
    ///   boolean.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::source::Evidence;
    ///
    /// let evidence: Evidence = serde_json::from_str(
    ///     r#"{ "claims": [{ "kind": "requirement", "id": "Orders", "path": "../x.ts" }] }"#,
    /// )?;
    ///
    /// // A malformed id, a requirement without its `statement` extra, and a
    /// // path that escapes the source root.
    /// assert_eq!(evidence.findings().len(), 3);
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    #[must_use]
    pub fn findings(&self) -> Vec<String> {
        self.claims.iter().enumerate().flat_map(|(index, claim)| claim.findings(index)).collect()
    }
}

/// The authority class assigned to an adapter's evidence.
///
/// The derived ordering sorts highest authority first:
/// [`SourceKind::Intent`] outranks [`SourceKind::Documentation`], which
/// outranks [`SourceKind::Behaviour`].
#[derive(
    Clone,
    Copy,
    Debug,
    Serialize,
    Deserialize,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    JsonSchema,
    strum::Display,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum SourceKind {
    /// Directives supplied by an operator.
    Intent,
    /// Written specifications and documentation.
    Documentation,
    /// Behaviour extracted from an implementation.
    Behaviour,
}

/// A typed statement extracted from a source.
///
/// Fields common to every claim are represented directly. Kind-specific
/// fields are collected in [`Claim::extras`]. A malformed `synopsis` value is
/// treated as absent rather than rejecting the document.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub struct Claim {
    /// The taxonomy variant controlling the claim's required fields.
    pub kind: ClaimKind,
    /// A stable dotted, kebab-case identifier.
    ///
    /// See [`ClaimKind::requires_id`] for the kinds that require one.
    #[schemars(regex(pattern = CLAIM_ID_REGEX))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The source location as `<path>`, `<path>#L<n>`, or
    /// `<path>#L<n>-L<n>`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// An optional one-line summary.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub synopsis: Option<String>,
    /// Additional fields specific to the claim's [`ClaimKind`].
    ///
    /// [`ClaimKind::required_extras`] and [`ClaimKind::refused_extras`] list
    /// the fields the claim gate requires and refuses.
    #[serde(flatten)]
    pub extras: serde_json::Map<String, serde_json::Value>,
}

impl Claim {
    /// The extra a `call` names what it reaches in, as `<package>:<member>`.
    pub const CALLEE: &'static str = "callee";
    /// The extra a `contract` carries its definition in, verbatim.
    pub const CONTENT: &'static str = "content";
    /// The extra a `criterion` states its condition in.
    pub const CRITERION: &'static str = "criterion";
    /// The extra a `decision` carries its directive in.
    pub const DECISION: &'static str = "decision";
    /// The extra that marks a `requirement` as saying only that a behaviour stays.
    ///
    /// A boolean. `true` marks the claim; `false` or absence leaves it an
    /// ordinary requirement. See [`keeps_only`](Self::keeps_only).
    pub const KEEP_ONLY: &'static str = "keep-only";
    /// The extra an `endpoint` carries its inbound message's name in.
    pub const MESSAGE: &'static str = "message";
    /// The extra a `type` carries its declared identifier in.
    pub const NAME: &'static str = "name";
    /// The extra an `example` carries the digest of its capture in.
    pub const REPLAY_DIGEST: &'static str = "replay-digest";
    /// The extra a `contract` lists the requirement claim ids it applies to in.
    pub const REQUIREMENTS: &'static str = "requirements";
    /// The extra an `endpoint` carries its route in, as `METHOD /path`.
    pub const ROUTE: &'static str = "route";
    /// The extra a `type` carries its declaration in.
    pub const SIGNATURE: &'static str = "signature";
    /// The extra a `requirement` or `retire` states its behaviour or withdrawal in.
    pub const STATEMENT: &'static str = "statement";

    /// Returns a claim of `kind` carrying nothing else.
    ///
    /// The common fields are set through [`with_id`](Self::with_id),
    /// [`at`](Self::at), and [`with_synopsis`](Self::with_synopsis), and an
    /// extra through
    /// [`with_extra`](Self::with_extra).
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::source::{Claim, ClaimKind};
    ///
    /// let claim = Claim::new(ClaimKind::Requirement)
    ///     .with_id("orders.create")
    ///     .at("src/orders.ts#L12")
    ///     .with_extra(Claim::STATEMENT, "Creates an order.");
    ///
    /// assert_eq!(claim.id.as_deref(), Some("orders.create"));
    /// assert_eq!(claim.statement(), "Creates an order.");
    /// ```
    #[must_use]
    pub fn new(kind: ClaimKind) -> Self {
        Self {
            kind,
            id: None,
            path: None,
            synopsis: None,
            extras: serde_json::Map::new(),
        }
    }

    /// Returns a `type` claim declaring `name` with `signature`.
    ///
    /// The claim carries [`NAME`](Self::NAME) and
    /// [`SIGNATURE`](Self::SIGNATURE) and nothing else.
    #[must_use]
    pub fn type_decl(name: &str, signature: &str) -> Self {
        Self::new(ClaimKind::Type)
            .with_extra(Self::NAME, name)
            .with_extra(Self::SIGNATURE, signature)
    }

    /// Returns an `endpoint` claim reached through `trigger`.
    ///
    /// The claim carries the extra of the trigger's kind,
    /// [`ROUTE`](Self::ROUTE) or [`MESSAGE`](Self::MESSAGE), spelled as
    /// [`Trigger`] displays it, so [`trigger`](Self::trigger) reads it back.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::Trigger;
    /// use emery_adapter::source::Claim;
    ///
    /// let trigger = Trigger::http("post /orders/:id/pay")?;
    /// let claim = Claim::endpoint(&trigger).with_id("orders");
    ///
    /// assert_eq!(claim.extra(Claim::ROUTE), Some("POST /orders/{id}/pay"));
    /// assert_eq!(claim.trigger(), Some(Ok(trigger)));
    /// # Ok::<(), emery_adapter::BadRoute>(())
    /// ```
    #[must_use]
    pub fn endpoint(trigger: &Trigger) -> Self {
        let key = match trigger {
            Trigger::Http(_) => Self::ROUTE,
            Trigger::Message(_) => Self::MESSAGE,
        };
        Self::new(ClaimKind::Endpoint).with_extra(key, trigger.to_string())
    }

    /// Returns the claim with its `id` set.
    #[must_use]
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Returns the claim anchored at `path`, in the grammar of [`Anchor`].
    #[must_use]
    pub fn at(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// Returns the claim with its `synopsis` set.
    #[must_use]
    pub fn with_synopsis(mut self, synopsis: impl Into<String>) -> Self {
        self.synopsis = Some(synopsis.into());
        self
    }

    /// Returns the claim with the extra `key` set to `value`.
    #[must_use]
    pub fn with_extra(
        mut self, key: impl Into<String>, value: impl Into<serde_json::Value>,
    ) -> Self {
        self.extras.insert(key.into(), value.into());
        self
    }

    /// Returns the extra `key` as text.
    ///
    /// `None` when the claim carries no such extra, or one that is not a
    /// string.
    #[must_use]
    pub fn extra(&self, key: &str) -> Option<&str> {
        self.extras.get(key)?.as_str()
    }

    /// Returns the `statement` extra as text, with whitespace collapsed.
    ///
    /// Runs of whitespace become one space, so a reflowed statement still
    /// compares equal. A non-string value is rendered as JSON rather than
    /// dropped, and a missing extra is the empty string.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::source::Evidence;
    ///
    /// let evidence: Evidence = serde_json::from_str(
    ///     r#"{ "claims": [{
    ///         "kind": "requirement",
    ///         "id": "orders.create",
    ///         "statement": "  Creates\n an order. "
    ///     }] }"#,
    /// )?;
    ///
    /// assert_eq!(evidence.claims[0].statement(), "Creates an order.");
    /// # Ok::<(), serde_json::Error>(())
    /// ```
    #[must_use]
    pub fn statement(&self) -> String {
        let normalise = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        match self.extras.get(Self::STATEMENT) {
            Some(serde_json::Value::String(text)) => normalise(text),
            Some(other) => normalise(&other.to_string()),
            None => String::new(),
        }
    }

    /// Returns whether the claim says only that a behaviour stays as it stands.
    ///
    /// `true` for a `requirement` whose [`KEEP_ONLY`](Self::KEEP_ONLY) extra
    /// is `true`. Such a claim states nothing new: the engine keeps the
    /// standing requirement it is matched to and never takes its
    /// `statement` as that requirement's wording.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::source::{Claim, ClaimKind};
    ///
    /// let claim = Claim::new(ClaimKind::Requirement)
    ///     .with_id("orders.export-permission")
    ///     .with_extra(Claim::STATEMENT, "The export's authorization stays as it is.")
    ///     .with_extra(Claim::KEEP_ONLY, true);
    /// assert!(claim.keeps_only());
    /// ```
    #[must_use]
    pub fn keeps_only(&self) -> bool {
        self.kind == ClaimKind::Requirement
            && self.extras.get(Self::KEEP_ONLY).and_then(serde_json::Value::as_bool) == Some(true)
    }

    /// Returns the `criterion` extra as text, a `criterion`'s condition.
    #[must_use]
    pub fn criterion(&self) -> Option<&str> {
        self.extra(Self::CRITERION)
    }

    /// Returns the `callee` extra as text, what a `call` reaches as `<package>:<member>`.
    #[must_use]
    pub fn callee(&self) -> Option<&str> {
        self.extra(Self::CALLEE)
    }

    /// Returns the `signature` extra as text, a `type`'s declaration.
    #[must_use]
    pub fn signature(&self) -> Option<&str> {
        self.extra(Self::SIGNATURE)
    }

    /// Returns the `name` extra as text, a `type`'s declared identifier.
    #[must_use]
    pub fn type_name(&self) -> Option<&str> {
        self.extra(Self::NAME)
    }

    /// Returns the `decision` extra as text, a `decision`'s directive.
    #[must_use]
    pub fn decision(&self) -> Option<&str> {
        self.extra(Self::DECISION)
    }

    /// Returns the `content` extra as text, a `contract`'s definition.
    #[must_use]
    pub fn content(&self) -> Option<&str> {
        self.extra(Self::CONTENT)
    }

    /// Returns the `requirements` extra, the requirement claim ids a `contract` applies to.
    ///
    /// `None` when the claim carries no such extra, or one that is not a
    /// list of strings. An empty list is a system-wide definition.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::source::{Claim, ClaimKind};
    /// use serde_json::json;
    ///
    /// let claim = Claim::new(ClaimKind::Contract)
    ///     .with_id("delivery.tariffs")
    ///     .with_extra(Claim::CONTENT, "| Zone | Charge |\n| A | 500 |\n")
    ///     .with_extra(Claim::REQUIREMENTS, json!(["delivery.quote"]));
    /// assert_eq!(claim.requirements(), Some(vec!["delivery.quote"]));
    /// ```
    #[must_use]
    pub fn requirements(&self) -> Option<Vec<&str>> {
        self.extras
            .get(Self::REQUIREMENTS)?
            .as_array()?
            .iter()
            .map(serde_json::Value::as_str)
            .collect()
    }

    /// Returns the design decisions a `retire` withdraws, each once in the order its statement names them.
    ///
    /// Only a decision that is the object of the withdrawal counts. Mentioning
    /// a standing decision beside a behavioural withdrawal does not withdraw it.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::source::{Claim, ClaimKind};
    ///
    /// let claim = Claim::new(ClaimKind::Retire)
    ///     .with_id("orders.export-response")
    ///     .with_extra("statement", "Withdraw ADR-001, the JSON order export response decision.");
    /// assert_eq!(claim.withdrawn_decisions(), ["ADR-001"]);
    /// ```
    #[must_use]
    pub fn withdrawn_decisions(&self) -> Vec<String> {
        self.withdrawn_records()
            .unwrap_or_default()
            .into_iter()
            .filter(|id| id.starts_with("ADR-"))
            .collect()
    }

    /// Returns the record IDs explicitly targeted by a withdrawal, excluding references in its explanation.
    ///
    /// A record ID is numbered, or the placeholder a change request's addition carries:
    ///
    /// - a requirement: `REQ-NNN` or `REQ-NEW-1`.
    /// - a decision: `ADR-NNN` or `ADR-NEW-1`.
    /// - a contract: `CON-NNN` or `CON-NEW-1`.
    /// - a scenario of a requirement: `REQ-NNN/SCN-NNN`, or `REQ-NEW-1/SCN-NNN`, which
    ///   the engine refuses.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_adapter::source::{Claim, ClaimKind, UnclearWithdrawal};
    ///
    /// let retire = |statement: &str| {
    ///     Claim::new(ClaimKind::Retire)
    ///         .with_id("orders.export-roles")
    ///         .with_extra("statement", statement)
    /// };
    /// let claim = retire("Withdraw the contract CON-001, under ADR-002.");
    /// assert_eq!(claim.withdrawn_records()?, ["CON-001"]);
    ///
    /// let claim = retire("Retire CSV order export. Withdraw CON-001.");
    /// let mixed = UnclearWithdrawal::Mixed(vec!["CON-001".to_owned()]);
    /// assert_eq!(claim.withdrawn_records(), Err(mixed));
    ///
    /// let claim = retire("Withdraw REQ-002/SCN-003, the CSV download.");
    /// assert_eq!(claim.withdrawn_records()?, ["REQ-002/SCN-003"]);
    ///
    /// let claim = retire("Withdraw SCN-003 of REQ-002.");
    /// let malformed = UnclearWithdrawal::Malformed("SCN-003".to_owned());
    /// assert_eq!(claim.withdrawn_records(), Err(malformed));
    /// # Ok::<(), UnclearWithdrawal>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`UnclearWithdrawal`] when the statement mentions a record it
    /// does not plainly withdraw, names a scenario outside the address grammar,
    /// or withdraws a decision, contract or scenario beside a clause whose own
    /// withdrawal names no record.
    #[expect(
        clippy::too_many_lines,
        reason = "one pass over each clause keeps the directive, object and citation state together"
    )]
    pub fn withdrawn_records(&self) -> Result<Vec<String>, UnclearWithdrawal> {
        if self.kind != ClaimKind::Retire {
            return Ok(Vec::new());
        }
        let statement = self.statement();
        let mut named = Vec::new();
        let mut directive = false;
        let mut incidental = None;
        // whether a directive leading its clause names no record, and
        // whether any directive, joined ones included, names none
        let (mut unnamed, mut loose) = (false, false);
        for clause in statement.split([';', ',', '.', '!', '?']) {
            let mut open: Option<Directive> = None;
            let words = withdrawal_words(clause);
            let mut object = Object::Unknown;
            let mut consumed = None;
            for (i, &word) in words.iter().enumerate() {
                if consumed.is_some_and(|end| i <= end) {
                    continue;
                }
                if let Some(cited) = Cited::at(&words, i)
                    && let Some(cites) =
                        object.cite(&cited, &named, words.get(cited.end + 1..cited.end + 3))
                {
                    (object, consumed) = (cites, Some(cited.end));
                    continue;
                }
                match word.to_ascii_lowercase().as_str() {
                    "retire" | "withdraw" | "remove" | "deprecate" | "drop" => {
                        let previous = i.checked_sub(1).map(|j| words[j].to_ascii_lowercase());
                        object = match previous.as_deref() {
                            // a verb chained to one that has not reached its
                            // object shares that object
                            Some("and" | "or")
                                if object == Object::Direct
                                    && open.is_some_and(|open| !open.named) =>
                            {
                                Object::Direct
                            }
                            None | Some("and" | "or" | "also" | "please") => {
                                directive = true;
                                unnamed |= open.is_some_and(Directive::unnamed);
                                loose |= open.is_some_and(|open| !open.named);
                                open = Some(Directive {
                                    named: false,
                                    leads: !matches!(previous.as_deref(), Some("and" | "or")),
                                });
                                Object::Direct
                            }
                            Some("not" | "never" | "don't" | "don’t") => Object::Reference,
                            _ => Object::Unknown,
                        };
                    }
                    "per" | "under" | "see" | "by" | "in" | "to" => {
                        let explicit = open.map_or(!named.is_empty(), |d| d.named);
                        object = object.reference(explicit);
                    }
                    "retain" | "keep" | "preserve" | "except" | "not" | "without" => {
                        object = Object::Reference;
                    }
                    "scenario" | "scenarios"
                        if words.get(i + 1).is_some_and(|w| scenario_address(w)) => {}
                    "decision" | "decisions" | "requirement" | "requirements" | "contract"
                    | "contracts" => {
                        if object == Object::Described {
                            object = Object::Direct;
                        }
                    }
                    w if conjunction(w) && object.explains() => object = object.join(),
                    "the" | "and" | "or" | "and/or" => {}
                    "it" | "them" if object == Object::Direct && !named.is_empty() => {
                        if let Some(open) = &mut open {
                            open.named = true;
                        }
                    }
                    _ if malformed_reference(word) => {
                        return Err(UnclearWithdrawal::Malformed(word.to_owned()));
                    }
                    _ if scenario_address(word) && object == Object::Reference => {
                        return Err(UnclearWithdrawal::Mention(word.to_owned()));
                    }
                    _ if addressed(word) && object == Object::Reference => incidental = Some(word),
                    _ if addressed(word) => {
                        if object != Object::Direct && !passive(words.get(i + 1..i + 3)) {
                            return Err(UnclearWithdrawal::Mention(word.to_owned()));
                        }
                        if let Some(open) = &mut open {
                            open.named = true;
                        }
                        if !named.iter().any(|id| id == word) {
                            named.push(word.to_owned());
                        }
                    }
                    _ if object == Object::Direct => object = Object::Described,
                    _ => {}
                }
            }
            unnamed |= open.is_some_and(Directive::unnamed);
            loose |= open.is_some_and(|open| !open.named);
        }
        if named.is_empty()
            && !directive
            && let Some(reference) = incidental
        {
            return Err(UnclearWithdrawal::Mention(reference.to_owned()));
        }
        // a requirement id names a behaviour itself, so only a decision, a
        // contract or a scenario beside a behaviour named by its words is
        // unclear; beside a scenario, even a joined directive is
        let scenario = named.iter().any(|id| id.contains('/'));
        if (unnamed && named.iter().any(|id| !id.starts_with("REQ-"))) || (loose && scenario) {
            return Err(UnclearWithdrawal::Mixed(named));
        }
        Ok(named)
    }

    fn findings(&self, index: usize) -> Vec<String> {
        let kind = self.kind;
        let mut findings = Vec::new();

        // the id rule
        match self.id.as_deref() {
            Some(id) if !is_claim_id(id) => {
                findings
                    .push(format!("- claim {index}: id `{id}` does not match `{CLAIM_ID_REGEX}`"));
            }
            None if kind.requires_id() => {
                findings.push(format!("- claim {index}: `{kind}` claims require an id"));
            }
            _ => {}
        }

        // the extras the kind requires
        let label = self.id.as_deref().unwrap_or("<unnamed>");
        for key in kind.required_extras() {
            if !self.extras.contains_key(*key) {
                findings
                    .push(format!("- claim {index}: `{kind}` `{label}` is missing extra `{key}`"));
            }
        }

        // the extras the kind refuses
        for key in kind.refused_extras() {
            if self.extras.contains_key(*key) {
                findings.push(format!(
                    "- claim {index}: `{kind}` `{label}` carries extra `{key}`, which belongs to \
                     another kind"
                ));
            }
        }

        // the anchor grammar
        if let Some(path) = self.path.as_deref()
            && let Err(bad) = Anchor::parse(path)
        {
            findings.push(format!("- claim {index}: path `{path}` {bad}"));
        }

        // kind-specific grammar
        match kind {
            ClaimKind::Contract => findings.extend(self.definition(index, label)),
            ClaimKind::Endpoint => findings.extend(self.endpoint_finding(index, label)),
            ClaimKind::Requirement => findings.extend(self.keep_finding(index, label)),
            _ => {}
        }

        findings
    }

    fn keep_finding(&self, index: usize, label: &str) -> Option<String> {
        match self.extras.get(Self::KEEP_ONLY) {
            None | Some(serde_json::Value::Bool(_)) => None,
            Some(_) => Some(format!(
                "- claim {index}: `requirement` `{label}` `keep-only` is not `true` or `false`"
            )),
        }
    }

    fn endpoint_finding(&self, index: usize, label: &str) -> Option<String> {
        let spelled =
            |key: &str| self.extras.get(key).map_or_else(String::new, ToString::to_string);
        match self.trigger() {
            Some(Ok(_)) => None,
            None => Some(format!(
                "- claim {index}: `endpoint` `{label}` requires a `route` or a `message`"
            )),
            Some(Err(bad)) => Some(match &bad {
                BadTrigger::Route(_) => {
                    format!("- claim {index}: route {} {bad}", spelled(Self::ROUTE))
                }
                BadTrigger::Message(_) => {
                    format!("- claim {index}: message {} {bad}", spelled(Self::MESSAGE))
                }
                BadTrigger::Both => format!("- claim {index}: {bad}"),
            }),
        }
    }

    // A missing extra is the required-extras finding already. A citation,
    // a URL, or blank text is no definition, so `content` must carry one.
    fn definition(&self, index: usize, label: &str) -> Vec<String> {
        let mut findings = Vec::new();
        match self.extras.get(Self::CONTENT) {
            Some(serde_json::Value::String(text)) if text.trim().is_empty() => {
                findings.push(format!("- claim {index}: `contract` `{label}` has blank `content`"));
            }
            Some(serde_json::Value::String(text)) if only_url(text) => {
                findings.push(format!(
                    "- claim {index}: `contract` `{label}` `content` is only a URL; carry the \
                     definition itself, verbatim"
                ));
            }
            None | Some(serde_json::Value::String(_)) => {}
            Some(_) => {
                findings
                    .push(format!("- claim {index}: `contract` `{label}` `content` is not text"));
            }
        }
        if self.extras.contains_key(Self::REQUIREMENTS) {
            match self.requirements() {
                None => findings.push(format!(
                    "- claim {index}: `contract` `{label}` `requirements` is not a list of claim ids"
                )),
                Some(ids) => {
                    let mut seen = BTreeSet::new();
                    for id in ids {
                        if !is_claim_id(id) {
                            findings.push(format!(
                                "- claim {index}: `contract` `{label}` requirement `{id}` does not \
                                 match `{CLAIM_ID_REGEX}`"
                            ));
                        } else if !seen.insert(id) {
                            findings.push(format!(
                                "- claim {index}: `contract` `{label}` names requirement `{id}` twice"
                            ));
                        }
                    }
                }
            }
        }
        findings
    }

    /// Returns the claim's `path` parsed as an [`Anchor`].
    ///
    /// `None` when the claim carries no path; `Some(Err(_))` when it carries
    /// one outside the grammar, which [`Evidence::findings`] reports.
    #[must_use]
    pub fn anchor(&self) -> Option<Result<Anchor<'_>, BadAnchor>> {
        self.path.as_deref().map(Anchor::parse)
    }

    /// Returns the claim's `route` or `message` extra parsed as a [`Trigger`].
    ///
    /// `None` when the claim carries neither; `Some(Err(_))` when it carries
    /// both, or one outside its grammar or that is not a string, which
    /// [`Evidence::findings`] reports for an `endpoint`.
    #[must_use]
    pub fn trigger(&self) -> Option<Result<Trigger, BadTrigger>> {
        let route = self.extras.get(Self::ROUTE);
        let message = self.extras.get(Self::MESSAGE);
        Some(match (route, message) {
            (None, None) => return None,
            (Some(_), Some(_)) => Err(BadTrigger::Both),
            (Some(serde_json::Value::String(text)), None) => {
                Trigger::http(text).map_err(Into::into)
            }
            (Some(_), None) => Err(BadRoute::Grammar.into()),
            (None, Some(serde_json::Value::String(text))) => {
                Trigger::message(text).map_err(Into::into)
            }
            (None, Some(_)) => Err(BadMessage::Empty.into()),
        })
    }
}

// A URL that names a resource: one with an authority (`https://host/…`) or
// under a scheme that names one without (`mailto:`). A compact definition
// such as `HH:mm:ss` parses as an IRI too, so parsing alone decides nothing.
fn only_url(text: &str) -> bool {
    const SCHEMES: [&str; 4] = ["mailto", "urn", "tel", "data"];
    Iri::parse(text.trim()).is_ok_and(|iri| {
        iri.has_authority()
            || SCHEMES.iter().any(|scheme| iri.scheme().as_str().eq_ignore_ascii_case(scheme))
    })
}

// `is_kebab` refuses the empty segment an empty value or a doubled dot
// leaves, so the split needs no further check.
fn is_claim_id(value: &str) -> bool {
    value.split('.').all(is_kebab)
}

fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).ok())
}

/// The supported kinds of extracted claims.
///
/// The taxonomy is closed. Unknown kinds are rejected during deserialisation.
#[derive(
    Clone,
    Copy,
    Debug,
    Deserialize,
    Serialize,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    JsonSchema,
    strum::Display,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum ClaimKind {
    /// Operator intent.
    Intent,
    /// Behavioural requirement.
    Requirement,
    /// Acceptance criterion.
    Criterion,
    /// Withdrawal of a behaviour.
    Retire,
    /// Recorded decision.
    Decision,
    /// Document section.
    Section,
    /// Diagram.
    Diagram,
    /// Exact definition the source requires a replacement to honour.
    Contract,
    /// Runtime capture.
    Example,
    /// Verbatim excerpt.
    Excerpt,
    /// Type declaration.
    Type,
    /// Inbound surface the source's code handles, observed and never binding.
    Endpoint,
    /// Call site.
    Call,
    /// Code region.
    Region,
    /// Container such as a module or package.
    Container,
    /// Leaf item.
    Leaf,
}

impl ClaimKind {
    /// Returns whether claims of this kind require an identifier.
    ///
    /// Requirements, criteria, retirements, contracts, and examples require
    /// one. Each names the subject it states, checks, or withdraws, the
    /// definition it carries, or the capture it records.
    #[must_use]
    pub const fn requires_id(self) -> bool {
        matches!(
            self,
            Self::Requirement | Self::Criterion | Self::Retire | Self::Contract | Self::Example
        )
    }

    /// Returns whether claims of this kind state, check, or withdraw a subject's behaviour.
    ///
    /// Requirements, criteria, and retirements carry a subject's `<stem>.<leaf>`
    /// identifier and a body stated by role. The SDK holds them to a seam's
    /// stems and lexicon.
    #[must_use]
    pub const fn is_subject(self) -> bool {
        matches!(self, Self::Requirement | Self::Criterion | Self::Retire)
    }

    /// Returns the extras a complete claim of this kind must carry.
    ///
    /// Requirements and retirements need [`Claim::STATEMENT`], criteria
    /// [`Claim::CRITERION`], contracts [`Claim::CONTENT`] and
    /// [`Claim::REQUIREMENTS`], examples [`Claim::REPLAY_DIGEST`], and
    /// other kinds none.
    #[must_use]
    pub const fn required_extras(self) -> &'static [&'static str] {
        match self {
            Self::Requirement | Self::Retire => &[Claim::STATEMENT],
            Self::Criterion => &[Claim::CRITERION],
            Self::Contract => &[Claim::CONTENT, Claim::REQUIREMENTS],
            Self::Example => &[Claim::REPLAY_DIGEST],
            _ => &[],
        }
    }

    /// Returns the extras a claim of this kind must not carry.
    ///
    /// A retirement withdraws a behaviour and carries its `statement` alone:
    /// a [`Claim::CRITERION`], [`Claim::CALLEE`], [`Claim::SIGNATURE`],
    /// [`Claim::ROUTE`], [`Claim::MESSAGE`], [`Claim::CONTENT`], or
    /// [`Claim::REQUIREMENTS`] extra on it is another kind's claim. A
    /// contract refuses [`Claim::ROUTE`] and [`Claim::MESSAGE`], which
    /// observe an `endpoint` rather than define one. Every kind but a
    /// requirement refuses [`Claim::KEEP_ONLY`].
    #[must_use]
    pub const fn refused_extras(self) -> &'static [&'static str] {
        match self {
            Self::Requirement => &[],
            Self::Retire => &[
                Claim::CRITERION,
                Claim::CALLEE,
                Claim::SIGNATURE,
                Claim::ROUTE,
                Claim::MESSAGE,
                Claim::CONTENT,
                Claim::REQUIREMENTS,
                Claim::KEEP_ONLY,
            ],
            Self::Contract => &[Claim::ROUTE, Claim::MESSAGE, Claim::KEEP_ONLY],
            _ => &[Claim::KEEP_ONLY],
        }
    }
}
