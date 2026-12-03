//! Scripted `emery:board` backend and bundle wrapper for CLI and runtime suites.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};

use emery_board::{Board, BoardClient, BoardRef, Card, Error, FutureResult};
use futures::FutureExt as _;
use omnia::{HostCtx, Provides};
use omnia_wasi_blobstore::WasiBlobStore;
use omnia_wasi_keyvalue::WasiKeyValue;
use omnia_wasi_model::WasiModel;
use omnia_wasi_otel::WasiOtel;
use omnia_wasi_vcs::WasiVcs;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Operation {
    Find,
    Create,
    Place,
    Rewrite,
    Stamp,
    Comment,
    Close,
    Archive,
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Find => "find",
            Self::Create => "create",
            Self::Place => "place",
            Self::Rewrite => "rewrite",
            Self::Stamp => "stamp",
            Self::Comment => "comment",
            Self::Close => "close",
            Self::Archive => "archive",
        };
        f.write_str(name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub number: u32,
    pub body: String,
}

impl Comment {
    #[must_use]
    pub fn new(number: u32, body: impl Into<String>) -> Self {
        Self {
            number,
            body: body.into(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct BoardScript {
    state: Arc<Mutex<State>>,
}

impl BoardScript {
    pub fn seed(&self, card: Card) {
        self.state.lock().expect("board").cards.push(card);
    }

    pub fn fail(&self, operation: Operation, error: Error) {
        self.state.lock().expect("board").failures.entry(operation).or_default().push_back(error);
    }

    pub fn calls(&self) -> Vec<String> {
        self.state.lock().expect("board").calls()
    }

    pub fn writes(&self) -> Vec<String> {
        self.state.lock().expect("board").writes()
    }

    pub fn cards(&self) -> Vec<Card> {
        self.state.lock().expect("board").cards.clone()
    }

    pub fn comments(&self) -> Vec<Comment> {
        self.state.lock().expect("board").comments.clone()
    }

    pub fn assert_exhausted(&self) {
        let left = self.state.lock().expect("board").unconsumed();
        assert!(left.is_empty(), "scripted board failures never consumed: {left:?}");
    }

    fn execute<T: Send + 'static>(
        &self, operation: Operation, summary: String,
        apply: impl FnOnce(&mut State) -> Result<T, Error>,
    ) -> FutureResult<T> {
        let result = self.state.lock().expect("board").apply(operation, summary, apply);
        futures::future::ready(result.map_err(Into::into)).boxed()
    }
}

impl BoardClient for BoardScript {
    fn find(&self, at: BoardRef, label: String) -> FutureResult<Vec<Card>> {
        let summary = format!("find {} {} {label}", at.repository, at.project);
        self.execute(Operation::Find, summary, |state| Ok(state.cards.clone()))
    }

    fn create(
        &self, _at: BoardRef, title: String, body: String, _label: String,
    ) -> FutureResult<Card> {
        let summary = format!("create {title}");
        self.execute(Operation::Create, summary, move |state| {
            let number = state.next_number();
            let card = Card {
                number,
                title,
                body,
                open: true,
                column: None,
                archived: false,
                key: None,
                revision: None,
            };
            state.cards.push(card.clone());
            Ok(card)
        })
    }

    fn place(
        &self, _at: BoardRef, number: u32, column: String, key: String, revision: String,
    ) -> FutureResult<()> {
        let summary = format!("place #{number} {column} {key} {revision}");
        self.execute(Operation::Place, summary, move |state| {
            let card = state.card_mut(number)?;
            card.column = Some(column);
            card.key = Some(key);
            card.revision = Some(revision);
            Ok(())
        })
    }

    fn rewrite(&self, _at: BoardRef, number: u32, title: String, body: String) -> FutureResult<()> {
        let summary = format!("rewrite #{number} {title}");
        self.execute(Operation::Rewrite, summary, move |state| {
            let card = state.card_mut(number)?;
            card.title = title;
            card.body = body;
            Ok(())
        })
    }

    fn stamp(
        &self, _at: BoardRef, number: u32, key: Option<String>, revision: String,
    ) -> FutureResult<()> {
        let key_label = key.as_deref().unwrap_or("-");
        let summary = format!("stamp #{number} {key_label} {revision}");
        self.execute(Operation::Stamp, summary, move |state| {
            let card = state.card_mut(number)?;
            card.key = key;
            card.revision = Some(revision);
            Ok(())
        })
    }

    fn comment(&self, _at: BoardRef, number: u32, body: String) -> FutureResult<()> {
        let first_line = body.lines().next().unwrap_or_default();
        let summary = format!("comment #{number} {first_line}");
        self.execute(Operation::Comment, summary, move |state| {
            state.ensure_card(number)?;
            state.comments.push(Comment::new(number, body));
            Ok(())
        })
    }

    fn close(&self, _at: BoardRef, number: u32) -> FutureResult<()> {
        let summary = format!("close #{number}");
        self.execute(Operation::Close, summary, move |state| {
            state.card_mut(number)?.open = false;
            Ok(())
        })
    }

    fn archive(&self, _at: BoardRef, number: u32) -> FutureResult<()> {
        let summary = format!("archive #{number}");
        self.execute(Operation::Archive, summary, move |state| {
            state.card_mut(number)?.archived = true;
            Ok(())
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct WithBoard<B> {
    pub inner: B,
    pub board: BoardScript,
}

impl<B> WithBoard<B> {
    #[must_use]
    pub fn new(inner: B) -> Self {
        Self {
            inner,
            board: BoardScript::default(),
        }
    }

    #[must_use]
    pub fn with_board(mut self, board: BoardScript) -> Self {
        self.board = board;
        self
    }
}

impl<B> From<B> for WithBoard<B> {
    fn from(inner: B) -> Self {
        Self::new(inner)
    }
}

impl<B: omnia::Backends> Provides<Board> for WithBoard<B> {
    fn borrow(&mut self) -> <Board as HostCtx>::Borrow<'_> {
        &mut self.board
    }
}

macro_rules! delegate_provides {
    ($($host:ty),* $(,)?) => {
        $(
            impl<B: Provides<$host>> Provides<$host> for WithBoard<B> {
                fn borrow(&mut self) -> <$host as HostCtx>::Borrow<'_> {
                    <B as Provides<$host>>::borrow(&mut self.inner)
                }
            }
        )*
    };
}

delegate_provides!(WasiModel, WasiKeyValue, WasiBlobStore, WasiOtel, WasiVcs);

#[derive(Debug)]
struct RecordedCall {
    operation: Operation,
    summary: String,
}

#[derive(Debug, Default)]
struct State {
    cards: Vec<Card>,
    failures: BTreeMap<Operation, VecDeque<Error>>,
    calls: Vec<RecordedCall>,
    comments: Vec<Comment>,
}

impl State {
    fn apply<T>(
        &mut self, operation: Operation, summary: String,
        f: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.calls.push(RecordedCall { operation, summary });
        let failure = self.failures.get_mut(&operation).and_then(VecDeque::pop_front);
        failure.map_or_else(|| f(self), Err)
    }

    fn next_number(&self) -> u32 {
        self.cards.iter().map(|card| card.number).max().unwrap_or(0) + 1
    }

    fn ensure_card(&self, number: u32) -> Result<(), Error> {
        self.cards
            .iter()
            .any(|card| card.number == number)
            .then_some(())
            .ok_or_else(|| Error::NotFound(format!("issue #{number}")))
    }

    fn card_mut(&mut self, number: u32) -> Result<&mut Card, Error> {
        self.cards
            .iter_mut()
            .find(|card| card.number == number)
            .ok_or_else(|| Error::NotFound(format!("issue #{number}")))
    }

    fn calls(&self) -> Vec<String> {
        self.calls.iter().map(|call| call.summary.clone()).collect()
    }

    fn writes(&self) -> Vec<String> {
        self.calls
            .iter()
            .filter(|call| call.operation != Operation::Find)
            .map(|call| call.summary.clone())
            .collect()
    }

    fn unconsumed(&self) -> Vec<String> {
        self.failures
            .iter()
            .filter(|(_, queue)| !queue.is_empty())
            .map(|(operation, queue)| format!("{operation} ({})", queue.len()))
            .collect()
    }
}
