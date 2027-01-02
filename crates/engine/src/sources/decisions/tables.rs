//! Reads the stored columns a code source's queries name, table by table, into decision evidence.
//!
//! Only a behaviour source's `call` is read, in two shapes whose `SELECT` and
//! `FROM`, or `INSERT` and `INTO`, are written in capitals, and only where
//! every name is certain:
//!
//! - a `SELECT` whose items are plain columns, each under the one table
//!   its `FROM` names or under the table its qualifier names, over plain
//!   tables, each under an alias or none, joined on a condition or listed;
//! - an `INSERT` with an explicit column list, whatever follows it.
//!
//! An alias, a computed item, a wildcard, a literal, a quoted name, a
//! reserved word, a subquery, a function in `FROM`, a list abbreviated,
//! and any query built from interpolation name no column.

use std::collections::BTreeSet;
use std::fmt::{self, Display, Formatter};

use emery_adapter::source::{Claim, ClaimKind, SourceKind};

use crate::sources::Extract;

// The clauses that end a `FROM` list.
const FROM_ENDS: &[&str] = &[
    "WHERE",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "FOR",
    "WINDOW",
    "RETURNING",
];

// The words opening a join; the `ON` or `USING` after one is skipped.
const JOINS: &[&str] = &["JOIN", "INNER", "LEFT", "RIGHT", "FULL", "CROSS", "OUTER", "NATURAL"];

// Words that are never an unquoted table, alias, or column: keywords, and
// values and functions spelled with no parentheses.
const RESERVED: &[&str] = &[
    "ALL",
    "AND",
    "AS",
    "CASE",
    "CAST",
    "CURRENT_CATALOG",
    "CURRENT_DATE",
    "CURRENT_ROLE",
    "CURRENT_SCHEMA",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "DEFAULT",
    "DISTINCT",
    "EXISTS",
    "FALSE",
    "FROM",
    "INTERVAL",
    "LATERAL",
    "LOCALTIME",
    "LOCALTIMESTAMP",
    "NOT",
    "NULL",
    "ON",
    "ONLY",
    "OR",
    "SELECT",
    "SESSION_USER",
    "SYSTEM_USER",
    "TABLE",
    "TRUE",
    "USER",
    "USING",
    "VALUES",
];

// One code claim's stored columns, as a decision claim at the call's path.
pub struct Observed<'a> {
    pub extract: &'a Extract,
    pub claim: Claim,
    pub stored: Stored,
}

impl<'a> Observed<'a> {
    // Each distinct call of `extracts` whose synopsis names stored
    // columns, in source order.
    pub fn all(extracts: &'a [Extract]) -> Vec<Self> {
        let mut observed: Vec<Self> = Vec::new();
        for extract in extracts.iter().filter(|e| e.kind == SourceKind::Behaviour) {
            for call in extract.evidence.claims.iter().filter(|c| c.kind == ClaimKind::Call) {
                let Some(stored) = call.synopsis.as_deref().and_then(Stored::read) else {
                    continue;
                };
                let mut claim = Claim::new(ClaimKind::Decision).with_extra(
                    Claim::DECISION,
                    format!(
                        "Where the service reads or writes these stored tables, it uses the names \
                         the source's queries give: {stored}. A column no query names is unknown."
                    ),
                );
                claim.id.clone_from(&call.id);
                claim.path.clone_from(&call.path);
                let seen =
                    observed.iter().any(|o| o.extract.source == extract.source && o.claim == claim);
                if !seen {
                    observed.push(Self {
                        extract,
                        claim,
                        stored,
                    });
                }
            }
        }
        observed
    }
}

// Each table a query names, in order, with the columns it names there.
#[derive(Default)]
pub struct Stored(Vec<(String, Vec<String>)>);

impl Stored {
    // The stored columns `synopsis` names, or `None` where it is no query
    // of a shape read here or names none for certain.
    fn read(synopsis: &str) -> Option<Self> {
        let tokens = tokens(synopsis)?;
        let mut stored = Self(Vec::new());
        match tokens.first() {
            Some(first) if first.capital("SELECT") => stored.select(&tokens[1..])?,
            Some(first) if first.capital("INSERT") => stored.insert(&tokens[1..])?,
            _ => return None,
        }
        (!stored.0.is_empty()).then_some(stored)
    }

    fn select(&mut self, tokens: &[Token]) -> Option<()> {
        if tokens.iter().any(|t| t.is("SELECT") || t.is("UNION")) {
            return None;
        }
        let (from, _) = top_level(tokens).find(|(_, t)| t.capital("FROM"))?;
        let (items, rest) = (&tokens[..from], &tokens[from + 1..]);
        if items.contains(&Token::Punct('…')) {
            return None;
        }
        let end = top_level(rest).find(|(_, t)| FROM_ENDS.iter().any(|w| t.is(w)));
        let scope = Scope::of(&rest[..end.map_or(rest.len(), |(i, _)| i)])?;
        for item in split(items) {
            let Some((qualifier, column)) = column(item) else { continue };
            if let Some(table) = scope.table(qualifier) {
                self.push(table, column);
            }
        }
        Some(())
    }

    fn insert(&mut self, tokens: &[Token]) -> Option<()> {
        let [into, rest @ ..] = tokens else { return None };
        if !into.capital("INTO") {
            return None;
        }
        let (table, rest) = table(rest)?;
        let [Token::Punct('('), rest @ ..] = rest else { return None };
        let close = rest.iter().position(|t| *t == Token::Punct(')'))?;
        for item in split(&rest[..close]) {
            let [Token::Word(column)] = item else { return None };
            self.push(&table, column);
        }
        Some(())
    }

    fn push(&mut self, table: &str, column: &str) {
        let at = self.0.iter().position(|(t, _)| t == table).unwrap_or_else(|| {
            self.0.push((table.to_owned(), Vec::new()));
            self.0.len() - 1
        });
        let columns = &mut self.0[at].1;
        if !columns.iter().any(|c| c == column) {
            columns.push(column.to_owned());
        }
    }

    // The stored columns `text` spells as this renders them: each
    // backticked name inside the parentheses that open right after a
    // backticked table, `` `table` (`column`, …) ``.
    pub fn spelled(text: &str) -> Self {
        let mut spelled = Self::default();

        // odd parts are backticked, even parts lie between them
        let parts: Vec<&str> = text.split('`').collect();
        let mut at = 1;
        while let Some(&table) = parts.get(at) {
            let opens = parts.get(at + 1).is_some_and(|p| p.starts_with(" (") && !p.contains(')'));
            at += 2;
            if !opens {
                continue;
            }
            while let Some(&column) = parts.get(at) {
                spelled.push(table, column);
                let closes = parts.get(at + 1).is_none_or(|p| p.contains(')'));
                at += 2;
                if closes {
                    break;
                }
            }
        }
        spelled
    }

    // This without each column named in `names`, or `None` for none left.
    pub fn except(self, names: &BTreeSet<&str>) -> Option<Self> {
        let mut left = Self::default();
        for (table, columns) in &self.0 {
            for column in columns.iter().filter(|c| !names.contains(c.as_str())) {
                left.push(table, column);
            }
        }
        (!left.0.is_empty()).then_some(left)
    }

    // Adds every table and column `other` holds.
    pub fn merge(&mut self, other: &Self) {
        for (table, columns) in &other.0 {
            for column in columns {
                self.push(table, column);
            }
        }
    }

    // The columns this holds and `other` does not, or `None` for none.
    pub fn without(&self, other: &Self) -> Option<Self> {
        let held: BTreeSet<(&str, &str)> = other
            .0
            .iter()
            .flat_map(|(t, columns)| columns.iter().map(move |c| (t.as_str(), c.as_str())))
            .collect();
        let mut left = Self::default();
        for (table, columns) in &self.0 {
            for column in columns.iter().filter(|c| !held.contains(&(table.as_str(), c.as_str()))) {
                left.push(table, column);
            }
        }
        (!left.0.is_empty()).then_some(left)
    }
}

impl Display for Stored {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (position, (table, columns)) in self.0.iter().enumerate() {
            if position > 0 {
                f.write_str(", ")?;
            }
            let columns: Vec<String> = columns.iter().map(|c| format!("`{c}`")).collect();
            write!(f, "`{table}` ({})", columns.join(", "))?;
        }
        Ok(())
    }
}

// The tables a `FROM` list names, by the name or alias a column is
// qualified with.
struct Scope(Vec<(String, String)>);

impl Scope {
    // `None` where a source is no plain table under an alias or none, such
    // as a subquery, a function, or a column alias list.
    fn of(mut tokens: &[Token]) -> Option<Self> {
        let mut scope = Self(Vec::new());
        let mut joined = false;
        loop {
            let (table, rest) = table(tokens)?;
            let (alias, mut rest) = match rest {
                [as_, Token::Word(alias), rest @ ..] if as_.is("AS") && !reserved(alias) => {
                    (alias.clone(), rest)
                }
                [Token::Word(alias), rest @ ..] if !reserved(alias) => (alias.clone(), rest),
                _ => (table.clone(), rest),
            };
            scope.0.push((alias, table));

            // a join's condition, up to the next source
            if joined && rest.first().is_some_and(|t| t.is("ON") || t.is("USING")) {
                let next = top_level(rest).find(|(_, t)| **t == Token::Punct(',') || t.is_join());
                rest = &rest[next.map_or(rest.len(), |(i, _)| i)..];
            }

            // the next source, after a comma or a join
            match rest {
                [] => return Some(scope),
                [Token::Punct(','), after @ ..] => {
                    (tokens, joined) = (after, false);
                }
                [first, ..] if first.is_join() => {
                    let words = rest.iter().take_while(|t| t.is_join()).count();
                    if !rest[words - 1].is("JOIN") {
                        return None;
                    }
                    (tokens, joined) = (&rest[words..], true);
                }
                _ => return None,
            }
        }
    }

    // The table `qualifier` names, or the one table in scope for none.
    fn table(&self, qualifier: Option<&str>) -> Option<&str> {
        match (qualifier, self.0.as_slice()) {
            (None, [(_, table)]) => Some(table),
            (None, _) => None,
            (Some(name), tables) => {
                let named = tables.iter().find(|(alias, _)| alias.eq_ignore_ascii_case(name));
                named.map(|(_, table)| table.as_str())
            }
        }
    }
}

fn reserved(word: &str) -> bool {
    [RESERVED, JOINS, FROM_ENDS].concat().iter().any(|w| word.eq_ignore_ascii_case(w))
}

// A table name, `schema.table` kept whole, and what follows it.
fn table(tokens: &[Token]) -> Option<(String, &[Token])> {
    match tokens {
        [Token::Word(schema), Token::Punct('.'), Token::Word(name), rest @ ..]
            if !reserved(schema) && !reserved(name) =>
        {
            Some((format!("{schema}.{name}"), rest))
        }
        [Token::Word(name), rest @ ..] if !reserved(name) => Some((name.clone(), rest)),
        _ => None,
    }
}

// The stored column a select item reads, and its qualifier: a plain or
// qualified column, alone or under `AS` and a name.
fn column(item: &[Token]) -> Option<(Option<&str>, &str)> {
    let (qualifier, column, rest) = match item {
        [Token::Word(q), Token::Punct('.'), Token::Word(c), rest @ ..] => {
            (Some(q.as_str()), c, rest)
        }
        [Token::Word(c), rest @ ..] => (None, c, rest),
        _ => return None,
    };
    let plain = match rest {
        [] => true,
        [as_, Token::Word(alias)] => as_.is("AS") && !reserved(alias),
        _ => false,
    };
    let names = !reserved(column) && !qualifier.is_some_and(reserved);
    (plain && names).then_some((qualifier, column.as_str()))
}

// The items of a list, split at its top-level commas.
fn split(tokens: &[Token]) -> impl Iterator<Item = &[Token]> {
    let mut depth = 0_usize;
    tokens.split(move |token| {
        match token {
            Token::Punct('(') => depth += 1,
            Token::Punct(')') => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && *token == Token::Punct(',')
    })
}

// The tokens outside any parentheses, with their positions.
fn top_level(tokens: &[Token]) -> impl Iterator<Item = (usize, &Token)> {
    let mut depth = 0_usize;
    tokens.iter().enumerate().filter(move |(_, token)| {
        match token {
            Token::Punct('(') => depth += 1,
            Token::Punct(')') => depth = depth.saturating_sub(1),
            _ => return depth == 0,
        }
        false
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    Punct(char),
    // a literal, a parameter, or an operator
    Other,
}

impl Token {
    fn is(&self, keyword: &str) -> bool {
        matches!(self, Self::Word(word) if word.eq_ignore_ascii_case(keyword))
    }

    // A statement's shape is read only where it is written in capitals, as
    // a query is quoted, never from a sentence that reads like one.
    fn capital(&self, keyword: &str) -> bool {
        matches!(self, Self::Word(word) if word == keyword)
    }

    fn is_join(&self) -> bool {
        JOINS.iter().any(|w| self.is(w))
    }
}

// The statement's tokens up to its end, a `;` or a `→` the synopsis
// reads a result after, or `None` where it is interpolated or leaves a
// quote open. An elision (`…` or `...`) is its own token, so only a list
// it cuts is refused. What a quote holds names nothing: no dialect tells a
// quoted name from a string.
fn tokens(synopsis: &str) -> Option<Vec<Token>> {
    let statement = synopsis.split([';', '→']).next().unwrap_or_default();
    if statement.contains(['{', '}']) {
        return None;
    }
    let statement = statement.replace("...", "…");
    let mut tokens = Vec::new();
    let mut chars = statement.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {}
            '.' | ',' | '(' | ')' | '*' | '…' => tokens.push(Token::Punct(c)),
            '"' | '`' | '\'' => {
                chars.by_ref().find(|&next| next == c)?;
                tokens.push(Token::Other);
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let mut word = c.to_string();
                while let Some(&next) =
                    chars.peek().filter(|n| n.is_ascii_alphanumeric() || **n == '_')
                {
                    word.push(next);
                    chars.next();
                }
                tokens.push(Token::Word(word));
            }
            c if c.is_ascii_alphanumeric() || c == '$' || c == ':' || c == '?' => {
                while chars.peek().is_some_and(|n| n.is_ascii_alphanumeric() || *n == '_') {
                    chars.next();
                }
                tokens.push(Token::Other);
            }
            _ => tokens.push(Token::Other),
        }
    }
    Some(tokens)
}
