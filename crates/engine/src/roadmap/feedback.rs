//! The operator's feedback on a breakdown, and the question asked in place of work when it cannot be applied.
//!
//! A first draft and a refinement share one rule: feedback that cannot be
//! grounded in the records is sent back to the operator to clarify, and
//! feedback that would change what a record obliges is sent to `specify`.
//! Either answer holds no work, so nothing of it is saved or published.

use std::fmt::{self, Display, Formatter};
use std::str::FromStr;

use omnia_sdk::{Error, bad_request};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::breakdown::Entry;
use crate::brief::Review;
use crate::secrets;

/// The phrase a `secret-detected` refusal of [`Feedback`] carries when the feedback holds a credential.
pub const FEEDBACK_LEAK: &str = "the feedback carries";

/// The operator's feedback on how a breakdown's work is grouped and described.
///
/// It holds at least one word, without surrounding whitespace, and no
/// credential. Parse one with [`str::parse`], which refuses with
/// [`omnia_sdk::ErrorKind::BadRequest`]:
///
/// - blank text;
/// - text carrying a credential, with code `secret-detected` and a
///   description holding [`FEEDBACK_LEAK`], so it never reaches the model
///   or a saved breakdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Feedback(String);

impl FromStr for Feedback {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let text = text.trim();
        if text.is_empty() {
            return Err(bad_request!("the feedback is blank"));
        }
        if let Some(credential) = secrets::carried(text.as_bytes()) {
            return Err(Error::bad_request(
                "secret-detected",
                format!("{FEEDBACK_LEAK} {credential}, so it is not sent to the model or saved"),
            ));
        }
        Ok(Self(text.to_owned()))
    }
}

impl Display for Feedback {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a breakdown's question needs of the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Ask {
    /// The feedback cannot be grounded in the records, so the operator clarifies it.
    Clarify,
    /// The feedback changes what a requirement or decision obliges, so it goes through `specify`.
    Specify,
}

/// A question a breakdown puts to the operator in place of work.
///
/// Serialises as `ask` and `text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// Whether the operator clarifies the feedback, or takes the change through `specify`.
    ask: Ask,
    /// What cannot be done and why, as a paragraph.
    text: String,
}

impl Question {
    /// Returns what the question needs of the operator.
    #[must_use]
    pub const fn ask(&self) -> Ask {
        self.ask
    }

    /// Returns the question's text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    // Holds an answer that asks this question to give no work beside it;
    // `gives_work` says whether it does.
    pub(crate) fn check(&self, gives_work: bool, review: &mut Review) {
        if gives_work {
            review.note("the answer both asks a question and gives work; give one or the other");
        }
        review.paragraph(&self.text, "`question` `text`");
    }

    pub(crate) fn trimmed(self) -> Self {
        Self {
            ask: self.ask,
            text: self.text.trim().to_owned(),
        }
    }
}

// What the model made of a breakdown request: the breakdown's items, or a
// question for the operator in place of any of them.
pub enum Answered {
    Work(Vec<Entry>),
    Asked(Question),
}
