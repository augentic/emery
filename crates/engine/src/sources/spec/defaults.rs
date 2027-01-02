//! Finds the defaults a claim states for an input left out, and whether a
//! scenario shows one.
//!
//! The reading is deliberately narrow: a sentence that says an input is
//! left out and that something defaults to a literal. A sentence in any
//! other shape, or a default with no literal, demands nothing, so no
//! default is ever inferred.

use std::fmt::{self, Display, Formatter};

use emery_adapter::source::ClaimKind;
use emery_lexicon::Lexicon;

use crate::sources::Extract;
use crate::sources::basis::Basis;

// The words that open a default's value.
const DEFAULTS: &[&str] = &["default", "defaults", "defaulting", "defaulted"];
const LINKS: &[&str] = &["to", "of"];

// Words that say an input is left out on their own.
const OMITTED: &[&str] = &["omitted", "absent", "missing", "unset", "unspecified"];
// Words that say it after `not`.
const SUPPLIED: &[&str] =
    &["supplied", "given", "provided", "set", "specified", "sent", "included"];
// Words that say it before the input they leave out.
const LEAVING: &[&str] = &["no", "without", "omitting", "lacking"];

// A value opening with one of these is a reference, not a literal.
const DETERMINERS: &[&str] = &[
    "a",
    "an",
    "the",
    "some",
    "any",
    "its",
    "their",
    "this",
    "that",
    "these",
    "those",
    "whatever",
    "whichever",
    "another",
];
const COPULAS: &[&str] = &["is", "are", "was", "were", "be", "been", "being"];
const MODALS: &[&str] = &[
    "would", "will", "can", "could", "should", "must", "may", "might", "shall", "do", "does", "did",
];
// Words that end an unquoted value.
const BOUNDARIES: &[&str] =
    &["when", "whenever", "if", "unless", "where", "while", "and", "or", "but", "for", "on"];
// Words that negate a value within `NEGATION_REACH` words before it.
const NEGATIONS: &[&str] = &["not", "no", "never", "none", "isn", "aren", "doesn", "don"];
const NEGATION_REACH: usize = 3;
// Words that deny a default stated after them; `no` is left out, since
// `with no tier defaults to` says the input is left out.
const DENIALS: &[&str] = &["not", "never", "isn", "aren", "doesn", "don", "cannot"];
// The longest unquoted value read; a longer run is ambiguous.
const VALUE_TOKENS: usize = 3;

// Words that carry no input's name, so none identifies one.
const GRAMMAR: &[&[&str]] = &[
    DETERMINERS,
    COPULAS,
    MODALS,
    BOUNDARIES,
    NEGATIONS,
    OMITTED,
    SUPPLIED,
    LEAVING,
    &["with", "of", "to", "in", "by", "at", "from", "it", "they", "them", "has", "have"],
    &["left", "out"],
];

// A default one claim states: its value, and the sentence it is stated in,
// whose words name the input.
//
// An input a scenario leaves out is named by a phrase of up to three words
// that carry a name, whichever way the scenario says it is left out. The
// phrase is this default's input when one of its words is a word of this
// sentence other than the value, and none is a word only another default's
// sentence holds. The outcome that shows the default names the input by
// every word of the phrase this sentence holds. Where another sentence of
// the same claim states the same value, the phrase also holds a word that
// sentence lacks, so a shared noun alone names neither input.
pub struct Stated<'a> {
    pub by: String,
    // The value exactly as the claim spells it, and its words.
    spelled: &'a str,
    value: Vec<&'a str>,
    sentence: Vec<&'a str>,
    // The sentence's leading name (`The billing currency defaults …`), or
    // none where the sentence opens otherwise.
    name: Vec<&'a str>,
}

impl<'a> Stated<'a> {
    // The defaults the requirement's covering criteria and winning run
    // claims state, each sentence's once. A default no scenario could show
    // is none: one whose sentence names no input (`If omitted, it defaults
    // to standard.`), or whose value is a technology no scenario line may
    // name.
    pub fn of(extracts: &'a [Extract], lexicon: &Lexicon, basis: &'a Basis<'a>) -> Vec<Self> {
        let criteria = basis.criteria.iter().filter_map(|cited| {
            let claim = extracts
                .iter()
                .filter(|extract| extract.source == cited.source)
                .flat_map(|extract| &extract.evidence.claims)
                .find(|claim| {
                    claim.kind == ClaimKind::Criterion
                        && claim.id.as_deref() == Some(cited.claim.as_str())
                })?;
            Some((cited.to_string(), claim.criterion()?))
        });
        let winners = basis.classes[0]
            .iter()
            .filter(|member| member.record.is_none())
            .map(|member| (format!("{}:{}", member.source, member.id), member.statement.as_str()));

        let mut stated: Vec<Self> = Vec::new();
        for (by, text) in criteria.chain(winners) {
            let showable = Self::read(&by, text).into_iter().filter(|found| {
                lexicon.names(found.spelled).is_empty()
                    && found.sentence.iter().any(|word| {
                        worded(word) && found.names(word) && !grammar(word) && !is(word, DEFAULTS)
                    })
            });
            for found in showable {
                let repeated = stated.iter().any(|known| {
                    known.spelled == found.spelled && same(&known.sentence, &found.sentence)
                });
                if !repeated {
                    stated.push(found);
                }
            }
        }
        stated
    }

    fn read(by: &str, text: &'a str) -> Vec<Self> {
        let mut stated = Vec::new();
        for sentence in sentences(text) {
            let words = tokens(sentence);
            if !omits(&words) {
                continue;
            }
            for (at, word) in words.iter().enumerate() {
                if !is(word, DEFAULTS)
                    || !words.get(at + 1).is_some_and(|next| is(next, LINKS))
                    || denied(&words, at)
                {
                    continue;
                }
                if let Some((value, spelled)) = literal(sentence, &words[at + 2..]) {
                    stated.push(Self {
                        by: by.to_owned(),
                        spelled,
                        value,
                        name: leading_name(&words, at),
                        sentence: words.clone(),
                    });
                }
            }
        }
        stated
    }

    // Whether a scenario's conditions or trigger leave out this default's
    // input, and one of its outcomes names that input with the value as
    // spelled, not negated.
    pub fn shown(&self, all: &[Self], given: &[&str], when: &str, then: &[&str]) -> bool {
        let phrases = given.iter().chain([&when]).flat_map(|line| left_out(&tokens(line)));
        phrases.into_iter().any(|phrase| {
            let named: Vec<&str> = phrase.iter().copied().filter(|word| self.names(word)).collect();
            !named.is_empty()
                && !self.foreign(all, &phrase)
                && self.qualified(all, &phrase)
                && then.iter().any(|outcome| {
                    let words = tokens(outcome);
                    named.iter().all(|input| words.iter().any(|w| w.eq_ignore_ascii_case(input)))
                        && self.carried(outcome)
                })
        })
    }

    // Whether `phrase` holds this default's qualifiers where another default
    // competes with it: one stating the same value whose leading name shares
    // its noun under other qualifiers (`billing currency`, `settlement
    // currency`). Only two clear leading names are evidence of two inputs.
    fn qualified(&self, all: &[Self], phrase: &[&str]) -> bool {
        let Some((noun, qualifiers)) = self.name.split_last() else {
            return true;
        };
        let competes = all.iter().any(|other| {
            other.spelled == self.spelled
                && other.name.split_last().is_some_and(|(other_noun, other_qualifiers)| {
                    other_noun.eq_ignore_ascii_case(noun)
                        && !qualifiers.is_empty()
                        && !other_qualifiers.is_empty()
                        && !same(qualifiers, other_qualifiers)
                })
        });
        !competes
            || qualifiers
                .iter()
                .all(|qualifier| phrase.iter().any(|w| w.eq_ignore_ascii_case(qualifier)))
    }

    // Whether one of `words` is held by another default's sentence and not
    // by this one, so the words speak of that default's input.
    fn foreign(&self, all: &[Self], words: &[&str]) -> bool {
        words
            .iter()
            .any(|word| !self.mentions(word) && all.iter().any(|other| other.mentions(word)))
    }

    fn mentions(&self, word: &str) -> bool {
        self.sentence.iter().any(|known| known.eq_ignore_ascii_case(word))
    }

    fn names(&self, input: &str) -> bool {
        !self.value.iter().any(|word| word.eq_ignore_ascii_case(input)) && self.mentions(input)
    }

    // Whether the value, spelled exactly and whole, stands in `outcome` with
    // no negation shortly before it.
    fn carried(&self, outcome: &str) -> bool {
        let whole =
            |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '-' || c == '_'));
        outcome.match_indices(self.spelled).any(|(at, found)| {
            whole(outcome[..at].chars().next_back())
                && whole(outcome[at + found.len()..].chars().next())
                && !negated(&tokens(&outcome[..at]))
        })
    }
}

impl Display for Stated<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(self.spelled)
    }
}

// Where `word`, a slice of `sentence`, starts in it.
fn offset(sentence: &str, word: &str) -> usize {
    word.as_ptr() as usize - sentence.as_ptr() as usize
}

fn is(word: &str, list: &[&str]) -> bool {
    list.iter().any(|known| word.eq_ignore_ascii_case(known))
}

fn same(left: &[&str], right: &[&str]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(l, r)| l.eq_ignore_ascii_case(r))
}

// Whether a word of `list` stands among the last `NEGATION_REACH` of `before`.
fn near(before: &[&str], list: &[&str]) -> bool {
    before[before.len().saturating_sub(NEGATION_REACH)..].iter().any(|word| is(word, list))
}

fn negated(before: &[&str]) -> bool {
    near(before, NEGATIONS)
}

// Whether a denial stands shortly before the word at `at`, other than the
// `not` of `not supplied`, which says the input is left out.
fn denied(words: &[&str], at: usize) -> bool {
    (at.saturating_sub(NEGATION_REACH)..at)
        .any(|near| is(words[near], DENIALS) && !unsupplied(words, near + 1))
}

// Sentences end at `.`, `;`, `!` or `?` before a space or the end.
fn sentences(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let bytes = rest.as_bytes();
        let end = (0..bytes.len())
            .find(|&at| {
                matches!(bytes[at], b'.' | b';' | b'!' | b'?')
                    && bytes.get(at + 1).is_none_or(u8::is_ascii_whitespace)
            })
            .map_or(rest.len(), |at| at + 1);
        let (sentence, tail) = rest.split_at(end);
        rest = tail;
        Some(sentence)
    })
}

// Words are runs of letters, digits, `-` and `_`; a quote, backtick or
// comma is a token of its own, so a value can be read to its boundary.
fn tokens(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices() {
        let word = c.is_alphanumeric() || c == '-' || c == '_';
        match (word, start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                words.push(&text[from..at]);
                start = None;
            }
            _ => {}
        }
        if matches!(c, '`' | '"' | ',' | ':' | '(' | ')') {
            words.push(&text[at..at + c.len_utf8()]);
        }
    }
    if let Some(from) = start {
        words.push(&text[from..]);
    }
    words
}

fn grammar(word: &str) -> bool {
    GRAMMAR.iter().any(|list| is(word, list))
}

// Whether the word at `at` is `supplied` or a synonym after `not`.
fn unsupplied(words: &[&str], at: usize) -> bool {
    at > 0
        && words.get(at).is_some_and(|word| is(word, SUPPLIED))
        && words[at - 1].eq_ignore_ascii_case("not")
}

// Whether a sentence says an input is left out.
fn omits(words: &[&str]) -> bool {
    words.iter().enumerate().any(|(at, word)| {
        is(word, OMITTED)
            || unsupplied(words, at)
            || word.eq_ignore_ascii_case("left")
                && words.get(at + 1).is_some_and(|next| next.eq_ignore_ascii_case("out"))
    })
}

// The literal opening `words`, slices of `sentence`, and its spelling: a
// quoted span's text between its delimiters, else a short run of words up
// to a boundary. A reference or a longer run is none.
fn literal<'a>(sentence: &'a str, words: &[&'a str]) -> Option<(Vec<&'a str>, &'a str)> {
    let first = *words.first()?;
    if first == "`" || first == "\"" {
        let close = 1 + words[1..].iter().position(|word| *word == first)?;
        let spelled = &sentence[offset(sentence, first) + 1..offset(sentence, words[close])];
        return (!spelled.trim().is_empty()).then(|| (words[1..close].to_vec(), spelled));
    }
    let value: Vec<&str> =
        words.iter().copied().take_while(worded).take_while(|word| !is(word, BOUNDARIES)).collect();
    let referenced = value.iter().any(|word| is(word, DETERMINERS));
    let (&start, &end) = (value.first()?, value.last()?);
    let spelled = &sentence[offset(sentence, start)..offset(sentence, end) + end.len()];
    (value.len() <= VALUE_TOKENS && !referenced).then_some((value, spelled))
}

fn worded(word: &&str) -> bool {
    word.chars().next().is_some_and(char::is_alphanumeric)
}

// The phrases that may name an input a scenario line leaves out: the words
// that carry a name after `no` or `without`, and those before `omitted`,
// `absent` or `not supplied`, each run at most `VALUE_TOKENS` long.
fn left_out<'a>(words: &[&'a str]) -> Vec<Vec<&'a str>> {
    let named = |word: &&&str| worded(word) && !grammar(word);
    let mut phrases = Vec::new();
    for (at, word) in words.iter().enumerate() {
        if is(word, LEAVING) {
            let after = words[at + 1..].iter().skip_while(|next| is(next, DETERMINERS));
            phrases.push(after.take_while(named).take(VALUE_TOKENS).copied().collect());
            continue;
        }
        let end = if is(word, OMITTED) {
            at
        } else if unsupplied(words, at) {
            at - 1
        } else {
            continue;
        };
        // a modal (`may be omitted`) says the input can be left out, not
        // that it is, so it ends the phrase before it starts
        let before = words[..end].iter().rev().skip_while(|prior| is(prior, COPULAS));
        let mut phrase: Vec<&str> = before.take_while(named).take(VALUE_TOKENS).copied().collect();
        phrase.reverse();
        phrases.push(phrase);
    }
    phrases
}

// The name a sentence opens with: the naming words after a leading
// determiner, at most `VALUE_TOKENS`, ended by a copula or a `default` verb
// with no comma between them and the default at `at`. Any other opening
// gives none.
fn leading_name<'a>(words: &[&'a str], at: usize) -> Vec<&'a str> {
    let named = |word: &&&str| worded(word) && !grammar(word) && !is(word, DEFAULTS);
    if !words.first().is_some_and(|first| is(first, DETERMINERS)) {
        return Vec::new();
    }
    let name: Vec<&str> = words[1..].iter().take_while(named).take(VALUE_TOKENS).copied().collect();
    let end = 1 + name.len();
    let predicate = words.get(end).is_some_and(|word| is(word, COPULAS) || is(word, DEFAULTS));
    if !predicate || end > at || words[end..at].contains(&",") {
        return Vec::new();
    }
    name
}
