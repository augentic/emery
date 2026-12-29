//! Compares a proposed specification with the one it was drafted over, record by record.
//!
//! Requirements, decisions and contracts are each matched by id:
//!
//! - a record only the proposal holds is added;
//! - one both hold differently is changed;
//! - one only the baseline holds is retired.
//!
//! Each carries the whole record as each side holds it. A record both hold
//! equal is no change, and neither is the order the records stand in.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use emery_adapter::spec::{Contract, Decision, Requirement, Scenario, Specification};
use emery_adapter::target::{self, Item};
use serde::ser::{SerializeSeq as _, Serializer};
use serde::{Deserialize, Serialize};

use super::{Blueprint, Record, markdown};

/// What a proposal does to one requirement, decision, or contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Operation {
    /// The proposal states a record its baseline lacks.
    Add,
    /// The proposal and its baseline state the record differently.
    Change,
    /// The baseline states a record the proposal lacks.
    Retire,
}

/// One record a proposal adds, changes, or retires, named by its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Change {
    /// What the proposal does to the record.
    pub operation: Operation,
    /// The record's id: `REQ-NNN` for a requirement, `ADR-NNN` for a decision, `CON-NNN` for a contract.
    pub id: String,
}

impl Display for Change {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.operation, self.id)
    }
}

/// Every record a proposal adds, changes, or retires: requirements, then decisions, then contracts, each in id order.
///
/// It displays as one line, such as `3 changes: retire REQ-001, change
/// REQ-002, change ADR-001`, or `0 changes`, and serialises as the list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Summary(pub Vec<Change>);

impl Summary {
    // Every record `proposed` adds, changes, or retires against `base`. Either
    // side may hold some records alone, as a change request's affected sets
    // do. Each side must hold an ID once.
    #[must_use]
    pub(crate) fn between(base: &Specification, proposed: &Specification) -> Self {
        Self::of(
            &compare(&base.requirements, &proposed.requirements),
            &compare(&base.decisions, &proposed.decisions),
            &compare(&base.contracts, &proposed.contracts),
        )
    }

    fn of(
        requirements: &[Edit<Requirement>], decisions: &[Edit<Decision>],
        contracts: &[Edit<Contract>],
    ) -> Self {
        Self(
            requirements
                .iter()
                .map(Edit::change)
                .chain(decisions.iter().map(Edit::change))
                .chain(contracts.iter().map(Edit::change))
                .collect(),
        )
    }

    /// Returns whether the summary lists no change.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns whether the proposal adds, changes, or retires the record `id` names.
    #[must_use]
    pub fn names(&self, id: &str) -> bool {
        self.0.iter().any(|change| change.id == id)
    }
}

impl Display for Summary {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let count = self.0.len();
        write!(f, "{count} change{}", if count == 1 { "" } else { "s" })?;
        for (position, change) in self.0.iter().enumerate() {
            f.write_str(if position == 0 { ": " } else { ", " })?;
            write!(f, "{change}")?;
        }
        Ok(())
    }
}

// Only edits count as changes. A contract edit can also affect requirements
// the proposal leaves untouched. Both lists are derived, never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    requirements: Vec<Edit<Requirement>>,
    decisions: Vec<Edit<Decision>>,
    contracts: Vec<Edit<Contract>>,
    affected: Vec<String>,
}

impl Changes {
    pub fn between(base: &Blueprint, proposed: &Blueprint) -> Self {
        let contracts = compare(base.contracts(), proposed.contracts());
        Self {
            requirements: compare(base.requirements(), proposed.requirements()),
            decisions: compare(base.decisions(), proposed.decisions()),
            affected: affected(&contracts, base, proposed),
            contracts,
        }
    }

    pub fn summary(&self) -> Summary {
        Summary::of(&self.requirements, &self.decisions, &self.contracts)
    }

    // The requirements a contract edit reaches, in id order, whether or not
    // the proposal edits them.
    pub fn affected(&self) -> &[String] {
        &self.affected
    }

    // Whether the proposal edits a definition. A recorded example is none,
    // on every side an edit of it has.
    pub fn edits_contract(&self) -> bool {
        self.contracts.iter().any(|edit| {
            let (old, new) = edit.sides();
            old.into_iter().chain(new).any(|contract| !contract.is_example())
        })
    }

    // The same list as a target adapter is assigned it, each change and
    // retirement carrying the record as the base held it.
    pub fn operations(&self) -> Vec<target::Operation> {
        self.requirements
            .iter()
            .map(|edit| edit.operation(|old| Item::Requirement(old.clone())))
            .chain(
                self.decisions.iter().map(|edit| edit.operation(|old| Item::Decision(old.clone()))),
            )
            .chain(
                self.contracts.iter().map(|edit| edit.operation(|old| Item::Contract(old.clone()))),
            )
            .collect()
    }
}

impl Changes {
    // One entry per edit, requirements first, then decisions, then contracts,
    // each `{ operation, id, old, new }` with the side an add or a retire
    // lacks omitted, and its detail beside it where `detailed` asks for it.
    fn serialize_entries<S: Serializer>(
        &self, serializer: S, detailed: bool,
    ) -> Result<S::Ok, S::Error> {
        let mut list = serializer.serialize_seq(Some(
            self.requirements.len() + self.decisions.len() + self.contracts.len(),
        ))?;
        for edit in &self.requirements {
            list.serialize_element(&edit.entry(detailed))?;
        }
        for edit in &self.decisions {
            list.serialize_element(&edit.entry(detailed))?;
        }
        for edit in &self.contracts {
            list.serialize_element(&edit.entry(detailed))?;
        }
        list.end()
    }

    // `# Changes` and the summary line, then one `##` section per edit, with
    // one trailing newline.
    fn write_edits(&self, f: &mut Formatter<'_>, detailed: bool) -> fmt::Result {
        write!(f, "# Changes\n\n{}", self.summary())?;
        for edit in &self.requirements {
            f.write_str("\n\n")?;
            edit.write(f, detailed)?;
        }
        for edit in &self.decisions {
            f.write_str("\n\n")?;
            edit.write(f, detailed)?;
        }
        for edit in &self.contracts {
            f.write_str("\n\n")?;
            edit.write(f, detailed)?;
        }
        f.write_str("\n")
    }
}

impl Serialize for Changes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.serialize_entries(serializer, false)
    }
}

impl Display for Changes {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.write_edits(f, false)
    }
}

// The list as the review of a named change projects it. Each changed
// requirement also names its scenarios added, revised and withdrawn, and
// each changed contract whose content differs carries a line diff of it.
pub struct Detailed<'a>(&'a Changes);

impl Changes {
    pub const fn detailed(&self) -> Detailed<'_> {
        Detailed(self)
    }
}

impl Serialize for Detailed<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize_entries(serializer, true)
    }
}

impl Display for Detailed<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        self.0.write_edits(f, true)
    }
}

// A record as an edit projects it: whole in JSON, and in Markdown beneath
// the edit's heading.
trait Section: Record + Serialize {
    // The record as a section beneath an edit's `##` heading: its own
    // heading at `###`, its parts below it.
    fn write_nested(&self, f: &mut Formatter<'_>) -> fmt::Result;

    // What a detailed review shows of a change from `old` to `new`.
    fn detail(_old: &Self, _new: &Self) -> Option<Detail> {
        None
    }
}

impl Section for Requirement {
    // a requirement's projection already opens at `###`, as `show spec` has it
    fn write_nested(&self, f: &mut Formatter<'_>) -> fmt::Result {
        markdown::requirement(f, self)
    }

    // Scenarios are matched by id, so a reorder alone names none.
    fn detail(old: &Self, new: &Self) -> Option<Detail> {
        fn held<'a>(requirement: &'a Requirement, id: &str) -> Option<&'a Scenario> {
            requirement.scenarios.iter().find(|scenario| scenario.id == id)
        }
        let mut scenarios = Scenarios::default();
        for scenario in &new.scenarios {
            match held(old, &scenario.id) {
                None => scenarios.added.push(scenario.id.clone()),
                Some(before) if before != scenario => scenarios.revised.push(scenario.id.clone()),
                Some(_) => {}
            }
        }
        for scenario in &old.scenarios {
            if held(new, &scenario.id).is_none() {
                scenarios.withdrawn.push(scenario.id.clone());
            }
        }
        Some(Detail::Scenarios(scenarios))
    }
}

impl Section for Decision {
    fn write_nested(&self, f: &mut Formatter<'_>) -> fmt::Result {
        markdown::decision(f, self, 3)
    }
}

impl Section for Contract {
    fn write_nested(&self, f: &mut Formatter<'_>) -> fmt::Result {
        markdown::contract(f, self, 3)
    }

    fn detail(old: &Self, new: &Self) -> Option<Detail> {
        (old.content != new.content).then(|| Detail::Diff(diff(&old.content, &new.content)))
    }
}

// What a detailed review shows beside a changed record, under its own key.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Detail {
    Scenarios(Scenarios),
    // A line diff of a contract's content.
    Diff(String),
}

// A requirement's scenarios a change adds, revises and withdraws, by id.
#[derive(Default, Serialize)]
struct Scenarios {
    added: Vec<String>,
    revised: Vec<String>,
    withdrawn: Vec<String>,
}

// `Scenarios: add SCN-002; revise SCN-001`, naming only what changed, or
// nothing when no scenario did.
impl Display for Scenarios {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let parts =
            [("add", &self.added), ("revise", &self.revised), ("withdraw", &self.withdrawn)];
        let mut parts = parts.into_iter().filter(|(_, ids)| !ids.is_empty()).peekable();
        if parts.peek().is_none() {
            return Ok(());
        }
        f.write_str("Scenarios: ")?;
        for (position, (verb, ids)) in parts.enumerate() {
            if position > 0 {
                f.write_str("; ")?;
            }
            write!(f, "{verb} {}", ids.join(", "))?;
        }
        f.write_str("\n\n")
    }
}

impl Display for Detail {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scenarios(scenarios) => write!(f, "{scenarios}"),
            Self::Diff(diff) => {
                let fence = fence(diff);
                write!(f, "Content:\n\n{fence}diff\n{diff}{fence}\n\n")
            }
        }
    }
}

// The most lines of a diff's middle, the part between the lines both sides
// open and close with, compared line by line. A longer middle is shown as
// removed whole, then added whole.
const DIFF_CELLS: usize = 1 << 20;

// A line diff of `old` against `new`, each line opening with a space where
// both hold it, `-` where only `old` does, and `+` where only `new` does.
// Lines compare with their terminators, so a changed line ending or final
// newline shows: a carriage return stays in its line, and a line with no
// newline is followed by `\ No newline at end of file`, as Git writes it.
fn diff(old: &str, new: &str) -> String {
    let (old, new): (Vec<&str>, Vec<&str>) =
        (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    let head = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let tail =
        old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| a == b).count();
    let (a, b) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);

    // the longest common subsequence of each pair of suffixes
    let compared = a.len().saturating_mul(b.len()) <= DIFF_CELLS;
    let mut common = vec![vec![0_usize; b.len() + 1]; if compared { a.len() + 1 } else { 0 }];
    if compared {
        for i in (0..a.len()).rev() {
            for j in (0..b.len()).rev() {
                common[i][j] = if a[i] == b[j] {
                    common[i + 1][j + 1] + 1
                } else {
                    common[i + 1][j].max(common[i][j + 1])
                };
            }
        }
    }

    // the lines, removals before additions where either would do
    let mut out = String::new();
    let mut line = |mark: char, text: &str| {
        out.push(mark);
        if let Some(text) = text.strip_suffix('\n') {
            out.push_str(text);
        } else {
            out.push_str(text);
            out.push_str("\n\\ No newline at end of file");
        }
        out.push('\n');
    };
    old[..head].iter().for_each(|text| line(' ', text));
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if compared && i < a.len() && j < b.len() && a[i] == b[j] {
            line(' ', a[i]);
            (i, j) = (i + 1, j + 1);
        } else if i < a.len() && (j == b.len() || !compared || common[i + 1][j] >= common[i][j + 1])
        {
            line('-', a[i]);
            i += 1;
        } else {
            line('+', b[j]);
            j += 1;
        }
    }
    old[old.len() - tail..].iter().for_each(|text| line(' ', text));
    out
}

// A code fence longer than any run of backticks in `text`.
fn fence(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat(longest.max(2) + 1)
}

// What a proposal does to one record, with the whole record as each side
// holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Edit<R> {
    Add { new: R },
    Change { old: R, new: R },
    Retire { old: R },
}

impl<R: Section> Edit<R> {
    const fn sides(&self) -> Sides<'_, R> {
        match self {
            Self::Add { new } => (None, Some(new)),
            Self::Change { old, new } => (Some(old), Some(new)),
            Self::Retire { old } => (Some(old), None),
        }
    }

    fn operation(&self, item: impl Fn(&R) -> Item) -> target::Operation {
        match self {
            Self::Add { new } => target::Operation::Add {
                id: new.id().to_string(),
            },
            Self::Change { old, .. } => target::Operation::Change { old: item(old) },
            Self::Retire { old } => target::Operation::Retire { old: item(old) },
        }
    }

    fn change(&self) -> Change {
        let (operation, record) = match self {
            Self::Add { new } => (Operation::Add, new),
            Self::Change { new, .. } => (Operation::Change, new),
            Self::Retire { old } => (Operation::Retire, old),
        };
        Change {
            operation,
            id: record.id().to_string(),
        }
    }
}

impl<R: Section> Edit<R> {
    fn detail(&self, detailed: bool) -> Option<Detail> {
        match self {
            Self::Change { old, new } if detailed => R::detail(old, new),
            _ => None,
        }
    }

    fn entry(&self, detailed: bool) -> Entry<'_, R> {
        let (old, new) = self.sides();
        Entry {
            change: self.change(),
            old,
            new,
            detail: self.detail(detailed),
        }
    }

    fn write(&self, f: &mut Formatter<'_>, detailed: bool) -> fmt::Result {
        match self {
            Self::Add { new } => {
                write!(f, "## Add {}\n\n", new.id())?;
                new.write_nested(f)
            }
            Self::Change { old, new } => {
                write!(f, "## Change {}\n\n", new.id())?;
                if let Some(detail) = self.detail(detailed) {
                    write!(f, "{detail}")?;
                }
                f.write_str("**Before**\n\n")?;
                old.write_nested(f)?;
                f.write_str("\n\n**After**\n\n")?;
                new.write_nested(f)
            }
            Self::Retire { old } => {
                write!(f, "## Retire {}\n\n", old.id())?;
                old.write_nested(f)
            }
        }
    }
}

#[derive(Serialize)]
struct Entry<'a, R> {
    #[serde(flatten)]
    change: Change,
    #[serde(skip_serializing_if = "Option::is_none")]
    old: Option<&'a R>,
    #[serde(skip_serializing_if = "Option::is_none")]
    new: Option<&'a R>,
    #[serde(flatten)]
    detail: Option<Detail>,
}

// A record as the base and the proposal each hold it, either absent.
type Sides<'a, R> = (Option<&'a R>, Option<&'a R>);

// Canonical ids of one kind sort by number when compared by length first:
// `REQ-1000` follows `REQ-999`.
pub const fn key(id: &str) -> (usize, &str) {
    (id.len(), id)
}

// An empty scope covers every requirement on that side. An absent contract
// covers none.
fn affected(contracts: &[Edit<Contract>], base: &Blueprint, proposed: &Blueprint) -> Vec<String> {
    let mut ids = BTreeSet::new();
    for edit in contracts {
        let (old, new) = edit.sides();
        for (contract, side) in [(old, base), (new, proposed)] {
            let Some(contract) = contract else { continue };
            if contract.requirements.is_empty() {
                ids.extend(side.requirements().iter().map(|requirement| key(&requirement.id)));
            } else {
                ids.extend(contract.requirements.iter().map(|id| key(id)));
            }
        }
    }
    ids.into_iter().map(|(_, id)| id.to_owned()).collect()
}

// Each record of either side matched by its id, in id order. A valid
// specification holds each id once per document.
fn compare<R: Section>(base: &[R], proposed: &[R]) -> Vec<Edit<R>> {
    let mut sides: BTreeMap<(usize, &str), Sides<'_, R>> = BTreeMap::new();
    for record in base {
        sides.entry(key(record.id())).or_default().0 = Some(record);
    }
    for record in proposed {
        sides.entry(key(record.id())).or_default().1 = Some(record);
    }
    sides
        .into_values()
        .filter_map(|sides| match sides {
            (None, Some(new)) => Some(Edit::Add { new: new.clone() }),
            (Some(old), None) => Some(Edit::Retire { old: old.clone() }),
            (Some(old), Some(new)) if old != new => Some(Edit::Change {
                old: old.clone(),
                new: new.clone(),
            }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use emery_adapter::spec::{Contract, Decision, Requirement, Scenario};

    use super::{Changes, Edit};
    use crate::blueprint::Blueprint;

    fn requirement(id: &str, action: &str) -> Requirement {
        Requirement {
            id: id.to_owned(),
            subject: format!("delivery.{}", action.to_lowercase()),
            statement: format!("{action} a delivery."),
            scenarios: vec![Scenario {
                id: "SCN-001".to_owned(),
                name: action.to_owned(),
                given: Vec::new(),
                when: format!("The caller selects {action}"),
                then: vec![format!("{action} completes")],
            }],
        }
    }

    fn decision(id: &str) -> Decision {
        Decision {
            id: id.to_owned(),
            title: "JSON".to_owned(),
            context: "Clients read JSON.".to_owned(),
            decision: "Answer JSON.".to_owned(),
            consequences: Vec::new(),
        }
    }

    fn tariff(id: &str, requirements: &[&str], price: u32) -> Contract {
        Contract {
            id: id.to_owned(),
            name: "Delivery tariffs".to_owned(),
            description: "Charge in minor units for a 2 kg parcel.".to_owned(),
            requirements: requirements.iter().map(|id| (*id).to_owned()).collect(),
            content: format!("| Zone | Charge |\n| --- | --- |\n| A | {price} |\n"),
        }
    }

    fn delivery(id: &str, scope: &[&str], price: u32) -> Blueprint {
        let requirements = vec![
            requirement("REQ-001", "Quote"),
            requirement("REQ-999", "Charge"),
            requirement("REQ-1000", "Refund"),
            requirement("REQ-002", "Track"),
        ];
        let contracts = vec![tariff(id, scope, price), tariff("CON-003", &["REQ-002"], 100)];
        Blueprint::new(requirements, vec![decision("ADR-001")], contracts).expect("a specification")
    }

    #[test]
    fn tariff_consumers() {
        let priced = |price| delivery("CON-001", &["REQ-1000", "REQ-001", "REQ-999"], price);
        let (base, proposed) = (priced(500), priced(525));
        let changes = Changes::between(&base, &proposed);

        assert_eq!(changes.affected, ["REQ-001", "REQ-999", "REQ-1000"]);
        assert_eq!(changes.requirements, []);
        assert_eq!(changes.decisions, []);
        assert_eq!(
            changes.contracts,
            [Edit::Change {
                old: base.contracts()[0].clone(),
                new: proposed.contracts()[0].clone(),
            }]
        );
    }

    #[test]
    fn scope_changes() {
        let scoped = |ids: &[&str]| delivery("CON-001", ids, 500);
        let quote = scoped(&["REQ-001"]);
        let charge = scoped(&["REQ-999"]);
        let both = scoped(&["REQ-001", "REQ-999"]);
        for (base, proposed) in [(&quote, &charge), (&both, &quote), (&quote, &both)] {
            let changes = Changes::between(base, proposed);
            assert_eq!(changes.affected, ["REQ-001", "REQ-999"]);
        }
        assert_eq!(Changes::between(&both, &both).affected, [] as [&str; 0]);
    }

    #[test]
    fn overlapping_contracts() {
        let base = delivery("CON-001", &["REQ-001", "REQ-999"], 500);
        let proposed = delivery("CON-002", &["REQ-999", "REQ-1000"], 525);
        let changes = Changes::between(&base, &proposed);
        assert_eq!(changes.affected, ["REQ-001", "REQ-999", "REQ-1000"]);
    }

    #[test]
    fn system_wide_scope() {
        let system = |other, scope: &[&str]| {
            Blueprint::new(
                vec![requirement("REQ-001", "Quote"), other],
                Vec::new(),
                vec![tariff("CON-001", scope, 500)],
            )
            .expect("a specification")
        };
        let base = |scope: &[&str]| system(requirement("REQ-002", "Charge"), scope);
        let proposed = |scope: &[&str]| system(requirement("REQ-003", "Refund"), scope);

        let narrowed = Changes::between(&base(&[]), &proposed(&["REQ-001"]));
        assert_eq!(narrowed.affected, ["REQ-001", "REQ-002"]);
        let widened = Changes::between(&base(&["REQ-001"]), &proposed(&[]));
        assert_eq!(widened.affected, ["REQ-001", "REQ-003"]);
    }

    // `specify` carries records in the baseline's order, so a reorder alone
    // never reaches the CLI; the comparison must still read it as no change.
    #[test]
    fn reordered() {
        let records = |reverse: bool| {
            let mut requirements =
                vec![requirement("REQ-001", "Quote"), requirement("REQ-002", "Charge")];
            let mut decisions = vec![decision("ADR-001"), decision("ADR-002")];
            if reverse {
                requirements.reverse();
                decisions.reverse();
            }
            Blueprint::new(requirements, decisions, Vec::new()).expect("a specification")
        };
        let (base, proposed) = (records(false), records(true));

        assert_ne!(proposed, base, "the documents differ in order");
        let summary = Changes::between(&base, &proposed).summary();
        assert!(summary.0.is_empty(), "{summary:?}");
        assert_eq!(summary.to_string(), "0 changes");
    }
}
