//! Defines grammar 10 revisions, which `build` reads, and their Markdown projections.
//!
//! A [`Revision`] stores a typed specification, design, and plan as canonical
//! JSON. Its content digest is the revision identifier. Markdown is rendered
//! on demand and is never parsed back into revision data. The record ids and
//! the helpers that render them serve the grammar 11 pair as well.
//!
//! [`Document`] defines shared serialisation and rendering behaviour.

mod design;
mod id;
mod plan;
mod spec;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};

use anyhow::Context;
use omnia_sdk::{Error, bad_request, server_error};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub use self::design::{Design, TYPE};
pub use self::id::{AdrId, BadId, PartId, ReqId, SliceId, leads, stem, substem};
pub use self::plan::{DEPENDS_ON, Part, Plan, REQUIREMENTS, TYPES, USES, Waves, ranks};
pub use self::spec::{Cited, HEADING, ID, MESSAGE, ROUTE, Requirement, Spec, Status};
use self::spec::{NOTE, SOURCES, STATUS};

// The revision grammar written and accepted by this engine.
//
// A stored revision stamped with another grammar is outdated.
pub const EMERY: u32 = 10;

// Line prefixes reserved for engine-generated Markdown.
//
// `#`, so no draft line reads as a heading, and the engine's own line keys,
// so no draft line passes as provenance, a trigger, a note, a type label,
// or a part's lists.
pub const RESERVED: &[&str] =
    &["#", ID, SOURCES, STATUS, ROUTE, MESSAGE, NOTE, TYPE, REQUIREMENTS, TYPES, USES, DEPENDS_ON];

// A typed revision document stored as JSON and rendered as Markdown.
pub trait Document: Serialize + DeserializeOwned + Display {
    const NAME: &'static str;

    // The grammar stamp is checked before the shape, so another grammar's
    // document is named as such rather than as malformed.
    fn from_json(bytes: &[u8]) -> Result<Self, Error> {
        let value: Value = serde_json::from_slice(bytes)
            .with_context(|| format!("`{}` is not JSON", Self::NAME))?;

        // check the grammar stamp before the shape
        let stamp = &value["emery"];
        if *stamp != EMERY {
            return Err(bad_request!(
                "`{}` was written under emery grammar {stamp}; this engine reads {EMERY}",
                Self::NAME
            ));
        }

        Ok(serde_json::from_value(value)
            .with_context(|| format!("`{}` is not a revision", Self::NAME))?)
    }

    #[must_use]
    fn to_markdown(&self, id: &str) -> String {
        format!("---\nemery: {EMERY}\nrevision: {id}\n---\n\n{self}")
    }
}

// The specification, design, and plan committed as one unit.
#[derive(Debug, Clone)]
pub struct Revision {
    pub spec: Spec,
    pub design: Design,
    pub plan: Plan,
}

impl Revision {
    // The content digest is checked before any document is deserialised.
    pub fn read(id: &str, spec: &[u8], design: &[u8], plan: &[u8]) -> Result<Self, Error> {
        if Self::identify(spec, design, plan) != id {
            return Err(server_error!("revision `{id}` does not match its content"));
        }

        Ok(Self {
            spec: Spec::from_json(spec)?,
            design: Design::from_json(design)?,
            plan: Plan::from_json(plan)?,
        })
    }

    // The content identifier of the three documents as stored.
    #[must_use]
    pub fn identify(spec: &[u8], design: &[u8], plan: &[u8]) -> String {
        digest(&[spec, design, plan])
    }

    // What tells the three documents apart as one revision's: the plan
    // places each requirement of the specification in one part, owns each
    // data type of the design in one, and names nothing else. Every seal
    // satisfies it, so a finding names a mix of two revisions' documents,
    // which a merge resolved one file at a time leaves.
    #[must_use]
    pub fn findings(&self) -> Vec<String> {
        let mut findings = Vec::new();
        let stated: BTreeSet<ReqId> =
            self.spec.requirements.iter().map(|requirement| requirement.id).collect();
        let keys = self.design.data_types();
        let mut placed: BTreeMap<ReqId, PartId> = BTreeMap::new();
        let mut owned: BTreeMap<&str, PartId> = BTreeMap::new();
        for part in &self.plan.parts {
            for &id in &part.requirements {
                if !stated.contains(&id) {
                    findings.push(format!(
                        "`{id}` is placed by `{}` and is no requirement of the specification",
                        part.id
                    ));
                } else if let Some(other) = placed.insert(id, part.id) {
                    findings.push(format!("`{id}` is placed by `{other}` and `{}`", part.id));
                }
            }
            for key in &part.types {
                if !keys.contains(key) {
                    findings.push(format!(
                        "`{key}` is owned by `{}` and is no data type of the design",
                        part.id
                    ));
                } else if let Some(other) = owned.insert(key, part.id) {
                    findings.push(format!("`{key}` is owned by `{other}` and `{}`", part.id));
                }
            }
        }
        for id in stated.iter().filter(|id| !placed.contains_key(id)) {
            findings.push(format!("`{id}` is placed by no part"));
        }
        for key in keys.iter().filter(|key| !owned.contains_key(key.as_str())) {
            findings.push(format!("`{key}` is owned by no part"));
        }
        findings
    }
}

// The content id of one or more document bodies: SHA-256 over each body
// behind its length, so no boundary between bodies is ambiguous.
fn digest(bodies: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for body in bodies {
        hasher.update((body.len() as u64).to_be_bytes());
        hasher.update(body);
    }
    hex::encode(hasher.finalize())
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
pub fn write<T: Display>(
    f: &mut Formatter<'_>, title: &str, preamble: &[String], blocks: &[T],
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
