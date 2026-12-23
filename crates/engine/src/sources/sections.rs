//! Renders the shared requirement basis and claim sections for synthesis briefs.

use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::fmt::{self, Display, Formatter};

use emery_adapter::source::{Claim, ClaimKind};
use serde_json::Value;

use crate::sources::Extract;
use crate::sources::basis::{Basis, Status};

// The requirement outline of a document brief's turn, one entry per basis.
//
// Each entry carries the engine's facts about the requirement: its id,
// subject, status, sources, the criteria that cover it, every
// contributing claim with its role, and each standing scenario by id. The
// drafts run from it together, so none waits on another's answer. The bases
// are owned or borrowed, so a brief over a chunk of the run's bases lists
// them as one over all of them does.
pub struct BasesSection<'a, B>(pub &'a [B]);

impl<'a, B: Borrow<Basis<'a>>> Display for BasesSection<'a, B> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for basis in self.0 {
            let basis: &Basis<'a> = basis.borrow();
            write!(
                f,
                "- {id} `{subject}` — Status: {status} — Sources: [",
                id = basis.id,
                subject = basis.subject,
                status = basis.status,
            )?;
            for (position, member) in basis.contributors().enumerate() {
                if position > 0 {
                    f.write_str(", ")?;
                }
                write!(f, "{}:{}", member.source, member.id)?;
            }
            f.write_str("] — Criteria: ")?;
            if basis.covered() {
                for (position, criterion) in basis.criteria.iter().enumerate() {
                    if position > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}:{}", criterion.source, criterion.claim)?;
                }
                f.write_str("\n")?;
            } else {
                writeln!(
                    f,
                    "none — each `then` is an outcome the winning statement states, else \
                     `[unknown]`"
                )?;
            }

            for (position, class) in basis.classes.iter().enumerate() {
                let role = match (basis.status, position) {
                    (Status::Divergence, 0) => "winner",
                    (Status::Divergence, _) => "loser",
                    _ => "contributor",
                };

                for member in class {
                    writeln!(
                        f,
                        "  - {role}: {source} ({kind}, rank {rank}, `{claim}`): {statement}",
                        source = member.source,
                        kind = member.kind,
                        rank = member.rank,
                        claim = member.id,
                        statement = member.statement,
                    )?;
                }
            }
            for scenario in basis.scenarios {
                writeln!(f, "  - Standing scenario `{}`: {}", scenario.id, scenario.name)?;
                for condition in &scenario.given {
                    writeln!(f, "    - **GIVEN** {condition}")?;
                }
                writeln!(f, "    - **WHEN** {}", scenario.when)?;
                for outcome in &scenario.then {
                    writeln!(f, "    - **THEN** {outcome}")?;
                }
            }
        }

        Ok(())
    }
}

// Writes the `## Claims` section over the claims of `extracts` that `keep`
// admits, each under its source's name and kind; a source none of whose
// claims is kept is listed with none.
//
// Returns the formatter's error.
pub fn claims(
    f: &mut Formatter<'_>, extracts: &[Extract], keep: impl Fn(&Claim) -> bool,
) -> fmt::Result {
    f.write_str("## Claims\n")?;

    for extract in extracts {
        write!(
            f,
            "\n### source `{source}` ({kind})\n\n",
            source = extract.source,
            kind = extract.kind
        )?;

        for claim in extract.evidence.claims.iter().filter(|claim| keep(claim)) {
            let id = claim.id.as_deref().unwrap_or("-");
            let synopsis = claim.synopsis.as_deref().unwrap_or("");
            writeln!(
                f,
                "- {kind} `{id}` — {synopsis} — {extras}",
                kind = claim.kind,
                extras = Value::Object(claim.extras.clone()),
            )?;
        }
    }

    Ok(())
}

// The `call` claims of `extracts` by the package each reaches through: the
// part of its `callee` before the first `:`. A bare global (`fetch`) reaches
// through none, and a wrapper of the tree (`src/lib/http.ts:HttpClient.post`)
// spells a path the lexicon reads as a plain word and keeps nothing of. The
// specification is held from naming these and the design to naming them.
pub fn packages(extracts: &[Extract]) -> BTreeMap<&str, Vec<&Claim>> {
    let mut packages: BTreeMap<&str, Vec<&Claim>> = BTreeMap::new();
    let calls = extracts
        .iter()
        .flat_map(|extract| &extract.evidence.claims)
        .filter(|claim| claim.kind == ClaimKind::Call);
    for claim in calls {
        if let Some((package, _)) = claim.callee().and_then(|callee| callee.split_once(':')) {
            packages.entry(package).or_default().push(claim);
        }
    }
    packages
}
