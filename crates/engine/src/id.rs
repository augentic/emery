//! Defines the numbered identifiers specification records carry.
//!
//! [`ReqId`] numbers requirements, [`ScnId`] the scenarios of one
//! requirement, [`AdrId`] design decisions, and [`ConId`] contracts. Each is assigned from one
//! in the order the engine fixes, rendered behind its own prefix, and stored
//! as that rendering. A requirement's subject is a dotted claim id, and its
//! stem is the first segment.

use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::num::NonZeroU32;
use std::str::FromStr;

use omnia_sdk::server_error;
use serde::{Deserialize, Serialize};

/// The error of parsing a requirement, scenario, or decision id outside its grammar.
///
/// An id is well formed exactly when it renders back to itself: the prefix,
/// then a positive number padded to at least three digits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadId(String);

impl Display for BadId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "malformed id `{}`", self.0)
    }
}

impl Error for BadId {}

// Git holds only assigned identifiers, in the spelling their issuer uses.
pub fn numbered_id(text: &str, prefix: &str) -> Result<NonZeroU32, BadId> {
    let malformed = || BadId(text.to_owned());
    let digits = text.strip_prefix(prefix).ok_or_else(malformed)?;
    let number: NonZeroU32 = digits.parse().ok().ok_or_else(malformed)?;
    if format!("{number:03}") != digits {
        return Err(malformed());
    }
    Ok(number)
}

// Whether `text` is the placeholder an addition carries in a change request
// until resolution numbers it: the prefix, `NEW-`, then a positive integer with
// no leading zero. The integer is only a name, so it has no upper bound. No
// placeholder parses as a numbered id.
pub fn is_placeholder(text: &str, prefix: &str) -> bool {
    let Some(digits) = text.strip_prefix(prefix).and_then(|rest| rest.strip_prefix("NEW-")) else {
        return false;
    };
    digits.starts_with(|first: char| matches!(first, '1'..='9'))
        && digits.bytes().all(|byte| byte.is_ascii_digit())
}

// The id a record of a specification the engine read or built carries.
// Such a specification holds only canonical ids, so a malformed one is the
// engine's fault and is raised, never passed over.
pub fn held<T: FromStr<Err = BadId>>(text: &str) -> Result<T, omnia_sdk::Error> {
    text.parse().map_err(|bad: BadId| server_error!("the specification holds a {bad}"))
}

// A numbered id type whose records a change adds, permanently or under a
// placeholder.
pub trait Numbered: Copy + Ord + Display + FromStr<Err = BadId> {
    const PREFIX: &'static str;
    const FIRST: Self;

    fn next(self) -> Option<Self>;
}

// A record's key while a change is reconciled: the permanent id Git holds it
// under, or the placeholder an addition carries in a change request, which
// renders as `REQ-NEW-1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key<T> {
    Held(T),
    New(NonZeroU32),
}

impl<T: Numbered> Key<T> {
    const fn permanent(self) -> Option<T> {
        match self {
            Self::Held(id) => Some(id),
            Self::New(_) => None,
        }
    }

    const fn placeholder(self) -> Option<NonZeroU32> {
        match self {
            Self::Held(_) => None,
            Self::New(number) => Some(number),
        }
    }

    fn next(self) -> Option<Self> {
        match self {
            Self::Held(id) => id.next().map(Self::Held),
            Self::New(number) => number.checked_add(1).map(Self::New),
        }
    }
}

impl<T: Numbered> FromStr for Key<T> {
    type Err = BadId;

    fn from_str(text: &str) -> Result<Self, BadId> {
        if let Ok(id) = text.parse() {
            return Ok(Self::Held(id));
        }
        let number = text
            .strip_prefix(T::PREFIX)
            .and_then(|rest| rest.strip_prefix("NEW-"))
            .filter(|_| is_placeholder(text, T::PREFIX))
            .and_then(|digits| digits.parse().ok());
        number.map(Self::New).ok_or_else(|| BadId(text.to_owned()))
    }
}

impl<T: Numbered> Display for Key<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Held(id) => id.fmt(f),
            Self::New(number) => write!(f, "{}NEW-{number}", T::PREFIX),
        }
    }
}

// How a change numbers the records it adds.
#[derive(Debug, Clone, Copy)]
pub enum Numbering<T> {
    // Permanently, above every id the change holds and every id the target's
    // history held (`used`), so a retired id is never reused.
    Permanent(Option<T>),
    // Under placeholders, above every placeholder the change holds, so an
    // addition keeps its placeholder across refinements.
    Placeholder,
}

impl<T: Numbered> Numbering<T> {
    // The keys in order the change adds records under, beside the keys it
    // holds.
    pub fn free(self, held: impl IntoIterator<Item = Key<T>>) -> impl Iterator<Item = Key<T>> {
        let first = match self {
            Self::Permanent(used) => held
                .into_iter()
                .filter_map(Key::permanent)
                .chain(used)
                .max()
                .map_or(Some(T::FIRST), T::next)
                .map(Key::Held),
            Self::Placeholder => held
                .into_iter()
                .filter_map(Key::placeholder)
                .max()
                .map_or(Some(NonZeroU32::MIN), |number| number.checked_add(1))
                .map(Key::New),
        };
        std::iter::successors(first, |key| key.next())
    }
}

// One identifier type over a `NonZeroU32` behind a fixed prefix: rendered
// padded to three digits, parsed only from that rendering, and stored as the
// string.
macro_rules! numbered {
    ($(#[$doc:meta])* $name:ident, $prefix:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(NonZeroU32);

        impl $name {
            /// The first id, numbered one.
            pub const FIRST: Self = Self(NonZeroU32::MIN);

            /// Returns the id numbered `number`.
            #[must_use]
            pub const fn new(number: NonZeroU32) -> Self {
                Self(number)
            }

            /// Returns the id's number.
            #[must_use]
            pub const fn number(self) -> NonZeroU32 {
                self.0
            }

            /// Returns the id after this one, or `None` at [`u32::MAX`].
            #[must_use]
            pub const fn next(self) -> Option<Self> {
                match self.0.checked_add(1) {
                    Some(next) => Some(Self(next)),
                    None => None,
                }
            }

            /// Returns the ids in order from [`FIRST`](Self::FIRST), one per record.
            pub fn sequence() -> impl Iterator<Item = Self> {
                std::iter::successors(Some(Self::FIRST), |&id| id.next())
            }
        }

        impl FromStr for $name {
            type Err = BadId;

            fn from_str(text: &str) -> Result<Self, BadId> {
                numbered_id(text, Self::PREFIX).map(Self)
            }
        }

        impl TryFrom<String> for $name {
            type Error = BadId;

            fn try_from(text: String) -> Result<Self, BadId> {
                text.parse()
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> Self {
                id.to_string()
            }
        }

        impl Display for $name {
            fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
                write!(f, "{}{:03}", Self::PREFIX, self.0)
            }
        }

        impl Numbered for $name {
            const PREFIX: &'static str = $prefix;
            const FIRST: Self = Self::FIRST;

            fn next(self) -> Option<Self> {
                self.next()
            }
        }
    };
}

numbered! {
    /// A requirement identifier rendered as `REQ-NNN`.
    ///
    /// Parsing accepts positive numbers in canonical form, padded to at least
    /// three digits.
    ///
    /// # Examples
    ///
    /// ```
    /// use emery_engine::specify::ReqId;
    ///
    /// let seventh = ReqId::sequence().nth(6).expect("ids run on");
    /// assert_eq!(seventh.to_string(), "REQ-007");
    /// assert_eq!("REQ-007".parse::<ReqId>()?, seventh);
    /// assert_eq!(ReqId::FIRST.to_string(), "REQ-001");
    /// assert!("REQ-7".parse::<ReqId>().is_err());
    /// assert!("REQ-000".parse::<ReqId>().is_err());
    /// # Ok::<(), emery_engine::specify::BadId>(())
    /// ```
    ReqId, "REQ-"
}

// A scenario identifier rendered as `SCN-NNN`, unique within its
// requirement.
numbered! {
    ScnId, "SCN-"
}

// A design decision identifier rendered as `ADR-NNN`.
numbered! {
    AdrId, "ADR-"
}

// A contract identifier rendered as `CON-NNN`.
numbered! {
    ConId, "CON-"
}

// The ids in order above the highest id `used` holds, or from `FIRST` when
// `used` is empty, for an id type whose values an amendment never reuses.
macro_rules! permanent {
    ($($name:ident),+ $(,)?) => {
        $(
            impl $name {
                pub(crate) fn free_after(
                    used: impl IntoIterator<Item = Self>,
                ) -> impl Iterator<Item = Self> {
                    let first = used.into_iter().max().map_or(Some(Self::FIRST), Self::next);
                    std::iter::successors(first, |&id| id.next())
                }
            }
        )+
    };
}

permanent!(ReqId, ScnId, AdrId, ConId);

pub fn stem(id: &str) -> &str {
    id.split_once('.').map_or(id, |(stem, _)| stem)
}

// Whether `id` is `prefix` or a dotted child of it (`<prefix>.*`).
pub fn leads(prefix: &str, id: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}
