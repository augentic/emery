//! Cuts one part's portion from a revision and renders it as Markdown.
//!
//! A [`Portion`] holds a [`Part`]'s plan entry, its [`Requirement`] records in
//! specification order, and the [`Design`](super::Design) signatures of the
//! types it owns and uses.

use std::fmt::{self, Display, Formatter};

use serde::{Deserialize, Serialize};

use crate::revision::{self, ID, Part, PartId, Requirement, Revision, TYPE};

const HEADING: &str = "# Part:";
const REQUIREMENTS_HEADING: &str = "## Requirements";
const TYPES_HEADING: &str = "## Types";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Portion {
    part: Part,
    // In the specification's order.
    requirements: Vec<Requirement>,
    // Owned types in key order, then used types in key order.
    types: Vec<PortionType>,
}

impl Portion {
    #[must_use]
    pub fn of(revision: &Revision, id: PartId) -> Option<Self> {
        let part = revision.plan.part(id)?.clone();
        let requirements = revision
            .spec
            .requirements
            .iter()
            .filter(|requirement| part.requirements.contains(&requirement.id))
            .cloned()
            .collect();
        let types = part
            .types
            .iter()
            .map(|key| (key, true))
            .chain(part.uses.iter().map(|key| (key, false)))
            .map(|(key, owned)| PortionType {
                key: key.clone(),
                signature: revision.design.signature(key).map(str::to_owned),
                owned,
            })
            .collect();
        Some(Self {
            part,
            requirements,
            types,
        })
    }
}

impl revision::Document for Portion {
    const NAME: &'static str = "part";
}

impl Display for Portion {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{HEADING} {}\n\n{ID} {}\n", self.part.name, self.part.id)?;
        self.part.write_lists(f)?;

        if !self.requirements.is_empty() {
            write!(f, "\n\n{REQUIREMENTS_HEADING}")?;
            for requirement in &self.requirements {
                write!(f, "\n\n{requirement}")?;
            }
        }

        if !self.types.is_empty() {
            write!(f, "\n\n{TYPES_HEADING}")?;
            for entry in &self.types {
                write!(f, "\n\n{entry}")?;
            }
        }

        f.write_str("\n")
    }
}

const UNKNOWN: &str = "[unknown]";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct PortionType {
    key: String,
    // `None` when the design holds no type block for `key`.
    signature: Option<String>,
    owned: bool,
}

impl Display for PortionType {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let kind = if self.owned { "owned" } else { "used" };
        writeln!(f, "{TYPE} {} ({kind})", self.key)?;
        match &self.signature {
            Some(signature) => write!(f, "```\n{signature}\n```"),
            None => f.write_str(UNKNOWN),
        }
    }
}
