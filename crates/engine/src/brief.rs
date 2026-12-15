//! Defines the shared workflow for typed model questions.
//!
//! A [`Brief`] combines engine facts, prompt documents, an answer schema, and
//! fact-based validation to produce verified engine output.

use std::fmt::Display;

use emery_lexicon::Lexicon;
use omnia_sdk::model::{Findings, Question};
use omnia_sdk::{Error, server_error};
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::revision::RESERVED;
use crate::{RETRIES, is_retryable};

// A typed question to the model and the checks its answer must satisfy.
// `Sync`: the verify closure `Question::ask` takes is `Send`, and it
// borrows the brief.
pub trait Brief: Display + Sync + Sized {
    type Answer: JsonSchema + DeserializeOwned + Send;
    type Output;

    const NAME: &'static str;
    // Paths of prompt documents, in assembly order.
    const PROSE: &'static [&'static str];

    // `Self::NAME` unless a run puts the brief more than once, when each
    // question carries what tells it apart.
    fn label(&self) -> String {
        Self::NAME.to_owned()
    }

    // Schema changes guide generation; `Self::verify` remains the
    // authoritative check.
    fn tighten(&self, schema: &mut Value) -> Result<(), Error>;

    fn at<'s>(schema: &'s mut Value, pointer: &str) -> Result<&'s mut Map<String, Value>, Error> {
        schema
            .pointer_mut(pointer)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| server_error!("the `{}` answer schema has no `{pointer}`", Self::NAME))
    }

    fn verify(&self, answer: &Self::Answer, review: &mut Review);

    fn into_output(self, answer: Self::Answer) -> Result<Self::Output, Error>;

    #[tracing::instrument(skip_all, fields(question = %self.label()))]
    async fn judge(self) -> Result<Self::Output, Error> {
        tracing::info!("asking the model");
        let system = Self::PROSE
            .iter()
            .map(|path| {
                emery_prose::body(PROSE, path)
                    .ok_or_else(|| server_error!("synthesis prose `{path}` is not embedded"))
            })
            .collect::<Result<Vec<_>, _>>()?
            .join("\n\n---\n\n");
        let mut tightened = Ok(());
        let question = Question::<Self::Answer>::new(&self.label())
            .system(system)
            .schema(|schema| tightened = self.tighten(schema));
        tightened?;
        // a failure of the transport or the backend's time, not of the
        // answer, is put once more, fresh, before the run is given up
        let mut attempt = 0;
        let answer = loop {
            attempt += 1;
            let mut gaps = Vec::new();
            let outcome = question
                .ask(self.to_string(), None, |answer| {
                    let mut review = Review::default();
                    self.verify(answer, &mut review);
                    gaps = std::mem::take(&mut review.gaps);
                    review.verdict()
                })
                .await
                .and_then(|res| {
                    res.map_err(|exhausted| {
                        if !gaps.is_empty()
                            && exhausted.budget == omnia_sdk::model::Budget::Responses
                        {
                            crate::specify::unresolved_refusal(&gaps)
                        } else {
                            Error::from(exhausted)
                        }
                    })
                });
            match outcome {
                Ok(answer) => break answer,
                Err(error) if attempt < RETRIES && is_retryable(&error) => {
                    tracing::warn!(
                        attempt,
                        description = %error.description(),
                        "the model failed upstream or timed out; asking once more"
                    );
                }
                Err(error) => return Err(error),
            }
        };
        tracing::info!("answered");

        self.into_output(answer)
    }
}

static PROSE: &[emery_prose::Doc] = emery_prose::prose![
    "../prose/authority.md",
    "../prose/breakdown.md",
    "../prose/decisions.md",
    "../prose/feedback.md",
    "../prose/grouping.md",
    "../prose/refine.md",
    "../prose/scenarios.md",
];

// The findings a brief records against one candidate.
#[derive(Default)]
pub struct Review {
    findings: Findings,
    gaps: Vec<String>,
}

impl Review {
    // Each finding is a bullet: omnia joins them with newlines under
    // `## Findings`, so the list markup is the engine's.
    pub fn note(&mut self, finding: impl Display) {
        self.findings.push(format!("- {finding}"));
    }

    pub fn gap(&mut self, gap: String) {
        self.note(&gap);
        self.gaps.push(gap);
    }

    pub fn verdict(self) -> Result<(), Findings> {
        if self.findings.is_empty() {
            return Ok(());
        }
        tracing::debug!(findings = ?self.findings, "candidate rejected");
        Err(self.findings)
    }

    // A paragraph may not be blank or open a line with a reserved marker,
    // since the draft is placed into a document the engine renders.
    pub fn paragraph(&mut self, text: &str, label: impl Display) {
        if text.trim().is_empty() {
            self.note(format_args!("{label} has a blank paragraph"));
            return;
        }

        for line in text.lines() {
            let line = line.trim_start();
            if let Some(marker) = RESERVED.iter().copied().find(|marker| line.starts_with(marker)) {
                self.note(format_args!(
                    "{label}: a paragraph line opens with the reserved marker `{marker}`"
                ));
            }
        }
    }

    pub fn line(&mut self, text: &str, label: impl Display) {
        if text.trim().is_empty() {
            self.note(format_args!("{label} is blank"));
        } else if text.contains('\n') {
            self.note(format_args!("{label} spans more than one line"));
        }
    }

    // A specification states what the system reaches by its role; the
    // product, protocol, library, framework, or host behind it is the
    // design's.
    pub fn technology(&mut self, lexicon: &Lexicon, text: &str, label: impl Display) {
        let named = lexicon.names(text);
        if named.is_empty() {
            return;
        }
        let quoted = named.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ");
        self.note(format_args!(
            "{label} names the technology {quoted}; name what the system reaches by its role, \
             since the design holds the product"
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::Brief as _;
    use crate::roadmap::{BreakdownBrief, RefineBrief};
    use crate::specify::{DecisionBrief, GroupingBrief, SpecBrief};

    #[test]
    fn corpus() {
        let tree = Path::new(env!("CARGO_MANIFEST_DIR")).join("prose");
        let prompts = [
            GroupingBrief::PROSE,
            SpecBrief::PROSE,
            DecisionBrief::PROSE,
            BreakdownBrief::PROSE,
            RefineBrief::PROSE,
        ]
        .concat();
        let findings = emery_prose::check(super::PROSE, &tree, &prompts, &[]);
        assert!(findings.is_empty(), "{}", findings.join("\n"));
    }
}
