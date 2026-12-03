//! Scripted `emery:board` backend and bundle wrapper for CLI and runtime suites.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use emery_board::{Board, BoardClient, BoardRef, Card, Error, FutureResult};
use futures::FutureExt as _;
use omnia::{HostCtx, Provides};
use omnia_wasi_blobstore::WasiBlobStore;
use omnia_wasi_keyvalue::WasiKeyValue;
use omnia_wasi_model::WasiModel;
use omnia_wasi_otel::WasiOtel;
use omnia_wasi_vcs::WasiVcs;

const OPS: &[&str] =
    &["find", "create", "place", "rewrite", "stamp", "comment", "close", "archive"];

pub type Comment = (u32, String);

#[derive(Debug, Default)]
struct State {
    cards: Vec<Card>,
    failures: BTreeMap<String, VecDeque<Error>>,
    calls: Vec<String>,
    comments: Vec<Comment>,
}

impl State {
    fn run<T>(
        &mut self, op: &str, call: String, apply: impl FnOnce(&mut Self) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.calls.push(call);
        let failure = self.failures.get_mut(op).and_then(VecDeque::pop_front);
        failure.map_or_else(|| apply(self), Err)
    }

    fn card_mut(&mut self, number: u32) -> Result<&mut Card, Error> {
        self.cards
            .iter_mut()
            .find(|card| card.number == number)
            .ok_or_else(|| Error::NotFound(format!("issue #{number}")))
    }

    fn unconsumed(&self) -> Vec<String> {
        self.failures
            .iter()
            .filter(|(_, queue)| !queue.is_empty())
            .map(|(op, queue)| format!("{op} ({})", queue.len()))
            .collect()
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

    pub fn fail(&self, op: &str, error: Error) {
        assert!(OPS.contains(&op), "unknown board operation `{op}`");
        self.state
            .lock()
            .expect("board")
            .failures
            .entry(op.to_owned())
            .or_default()
            .push_back(error);
    }

    pub fn calls(&self) -> Vec<String> {
        self.state.lock().expect("board").calls.clone()
    }

    pub fn writes(&self) -> Vec<String> {
        self.calls().into_iter().filter(|call| !call.starts_with("find ")).collect()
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

    fn run<T: Send + 'static>(
        &self, op: &str, call: String, apply: impl FnOnce(&mut State) -> Result<T, Error>,
    ) -> FutureResult<T> {
        let result = self.state.lock().expect("board").run(op, call, apply);
        futures::future::ready(result.map_err(Into::into)).boxed()
    }
}

impl BoardClient for BoardScript {
    fn find(&self, at: BoardRef, label: String) -> FutureResult<Vec<Card>> {
        let call = format!("find {} {} {label}", at.repository, at.project);
        self.run("find", call, |state| Ok(state.cards.clone()))
    }

    fn create(
        &self, _at: BoardRef, title: String, body: String, _label: String,
    ) -> FutureResult<Card> {
        let call = format!("create {title}");
        self.run("create", call, move |state| {
            let number = state.cards.iter().map(|card| card.number).max().unwrap_or(0) + 1;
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
        let call = format!("place #{number} {column} {key} {revision}");
        self.run("place", call, move |state| {
            let card = state.card_mut(number)?;
            card.column = Some(column);
            card.key = Some(key);
            card.revision = Some(revision);
            Ok(())
        })
    }

    fn rewrite(&self, _at: BoardRef, number: u32, title: String, body: String) -> FutureResult<()> {
        let call = format!("rewrite #{number} {title}");
        self.run("rewrite", call, move |state| {
            let card = state.card_mut(number)?;
            card.title = title;
            card.body = body;
            Ok(())
        })
    }

    fn stamp(
        &self, _at: BoardRef, number: u32, key: Option<String>, revision: String,
    ) -> FutureResult<()> {
        let call = format!("stamp #{number} {} {revision}", key.as_deref().unwrap_or("-"));
        self.run("stamp", call, move |state| {
            let card = state.card_mut(number)?;
            card.key = key;
            card.revision = Some(revision);
            Ok(())
        })
    }

    fn comment(&self, _at: BoardRef, number: u32, body: String) -> FutureResult<()> {
        let first = body.lines().next().unwrap_or_default();
        let call = format!("comment #{number} {first}");
        self.run("comment", call, move |state| {
            let _ = state.card_mut(number)?;
            state.comments.push((number, body));
            Ok(())
        })
    }

    fn close(&self, _at: BoardRef, number: u32) -> FutureResult<()> {
        let call = format!("close #{number}");
        self.run("close", call, move |state| {
            state.card_mut(number)?.open = false;
            Ok(())
        })
    }

    fn archive(&self, _at: BoardRef, number: u32) -> FutureResult<()> {
        let call = format!("archive #{number}");
        self.run("archive", call, move |state| {
            state.card_mut(number)?.archived = true;
            Ok(())
        })
    }
}

#[derive(Clone, Debug)]
pub struct WithBoard<B> {
    pub inner: B,
    pub board: BoardScript,
}

impl<B> WithBoard<B> {
    #[must_use]
    pub const fn new(inner: B, board: BoardScript) -> Self {
        Self { inner, board }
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
